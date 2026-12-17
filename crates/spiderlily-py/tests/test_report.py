"""Client-side money view: report fetch, savings, decay, SVG.

The engine (Rust) owns the raw truth (GET /v1/report); this module is the
user-facing presentation. Anti-tests m2/m3/m4 assert wrong copies fail.
"""
import json
from urllib import error as urllib_error

import pytest

from spiderlily import Client
from spiderlily.report import decay_table, savings, write_svg, report_for


REPORT = {"tenant_id": "tn_x", "total": 660, "repeatable": 44, "share_pct": 6.67}


class FakeClient:
    """Stands in for spiderlily.Client; records the GET path."""

    def __init__(self, payload):
        self.payload = payload
        self.paths = []

    def _request(self, method, path, body=None, content_type="application/json",
                 extra_headers=None):
        self.paths.append((method, path))
        if method != "GET":
            raise AssertionError("report fetch must be a GET")
        return self.payload


def test_fetch_uses_report_endpoint(monkeypatch):
    fake = FakeClient(REPORT)
    monkeypatch.setattr("spiderlily.report.Client", lambda url, api_key, timeout=30.0: fake)
    got = report_for("http://x", "sl_live_k")
    assert got == REPORT
    assert fake.paths == [("GET", "/v1/report")]


def test_t2_savings_exact():
    # 44 repeatable escalations at $0.99, local cost ~0
    assert abs(savings(44, 0.99, 0.000002) - 44 * (0.99 - 0.000002)) < 1e-9


def test_t3_decay_shapes():
    rows = decay_table(43.56, 6)
    assert [r["month"] for r in rows] == [1, 2, 3, 4, 5, 6]
    saved = [r["saving"] for r in rows]
    assert saved == sorted(saved)                      # cumulative saving grows
    rem = [r["remaining_llm_cost"] for r in rows]
    assert rem == sorted(rem, reverse=True)            # LLM cost decays
    # promoting 40% of what remains each month: tail = 0.6^6 = 4.67% of the bill
    assert rem[-1] == pytest.approx(43.56 * 0.6 ** 6, rel=0.01)


def test_t4_svg_written_and_valid(tmp_path):
    p = tmp_path / "decay.svg"
    write_svg(decay_table(43.56, 6), p)
    text = p.read_text()
    assert text.startswith("<svg")
    assert "<polyline" in text
    assert text.count("<circle") == 6


def test_m2_escalation_count_as_savings_fails():
    # WRONG: bills every escalation (660) as saved; must differ from the truth
    wrong = 660 * 0.99
    right = savings(REPORT["repeatable"], 0.99, 0.000002)
    assert abs(wrong - right) > 100.0


def test_m3_growing_decay_fails():
    wrong = [{"month": m, "saving": 43.56 * m / 6.0} for m in range(1, 7)]
    rem_wrong = [43.56 - r["saving"] for r in wrong]          # falls too...
    # ...but savings here are LINEAR, not the 40% ramp: rows must differ
    rows = decay_table(43.56, 6)
    assert [r["saving"] for r in rows] != [r["saving"] for r in wrong]
    assert rem_wrong[-1] == pytest.approx(0.0)
    assert rem_wrong != [r["remaining_llm_cost"] for r in rows]


def test_m4_svg_without_polyline_fails():
    bad = "<svg xmlns='x'></svg>"
    assert "<polyline" not in bad
    good = None
    import io
    buf = io.StringIO()
    # the real writer must always include a polyline for non-empty rows
    import tempfile, pathlib
    p = pathlib.Path(tempfile.mkdtemp()) / "d.svg"
    write_svg(decay_table(1.0, 3), p)
    good = p.read_text()
    assert "<polyline" in good and bad != good


def test_report_404_raises_useful_error(monkeypatch):
    class NotFound:
        def _request(self, *a, **k):
            raise urllib_error.HTTPError("url", 404, "no log", None, None)
    monkeypatch.setattr("spiderlily.report.Client", lambda url, api_key, timeout=30.0: NotFound())
    with pytest.raises(urllib_error.HTTPError):
        report_for("http://x", "k")
