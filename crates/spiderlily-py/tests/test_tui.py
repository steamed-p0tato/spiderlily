"""Rich TUI render tests (headless, no TTY). Render into a captured string
and assert the WARL idiom pieces are present."""

from __future__ import annotations

import io
from pathlib import Path

import pytest
from rich.console import Console

import spiderlily
from spiderlily import tui


def repo_root() -> Path:
    for parent in Path(__file__).resolve().parents:
        if (parent / "examples").is_dir():
            return parent
    raise AssertionError("repo root not found")


PACK = repo_root() / "examples" / "domain-support-50.json"


@pytest.fixture
def cap_console(monkeypatch):
    buf = io.StringIO()
    monkeypatch.setattr(tui, "console", Console(width=100, file=buf, force_terminal=False))
    yield buf


def test_render_welcome_shows_brand_and_readouts(cap_console):
    engine = spiderlily.load(PACK)
    tui.render_welcome(engine, "domain-support-50 (built-in)", 1.6, "0.1.1")
    out = cap_console.getvalue()
    assert "SPIDERLILY" in out
    assert "domain-support-50" in out
    assert "deterministic · rule-based" in out
    # load time is plain, not scientific notation.
    assert "1.6 ms" in out


def test_render_user_and_bot_lines(cap_console):
    engine = spiderlily.load(PACK)
    session = spiderlily.Session()
    res = engine.respond("track my order ord-123456", session)
    tui.render_user("track my order ord-123456")
    tui.render_bot(res.reply, res, engine.rule_priority(res.rule_id))
    out = cap_console.getvalue()
    assert "you" in out
    assert "orders.track-order" in out
    assert "conf" in out


def test_render_bot_escalate_and_safety(cap_console):
    engine = spiderlily.load(PACK)
    ood = engine.respond("zzqxj wobblefnord quux")
    tui.render_bot(None, ood, None)
    fraud = engine.respond("there is a fraudulent charge on my card")
    tui.render_bot(fraud.reply, fraud, engine.rule_priority(fraud.rule_id))
    out = cap_console.getvalue()
    assert "escalated" in out
    assert "SAFETY" in out  # safety band line


def test_rules_summary_filters(cap_console):
    engine = spiderlily.load(PACK)
    tui.render_rules_summary(engine, "domain-support-50", "greeting")
    assert "greeting" in cap_console.getvalue()
    tui.render_rules_summary(engine, "domain-support-50", "zzzznotarule")
    assert "no matching rules" in cap_console.getvalue()


def test_render_slots_empty_and_help(cap_console):
    tui.render_slots(spiderlily.Session())
    assert "no slots captured" in cap_console.getvalue()
    tui.render_help()
    assert "/help" in cap_console.getvalue()


def test_parse_slash():
    assert tui.parse_slash("/help") == ("help", None)
    assert tui.parse_slash("/rules bill") == ("rules", "bill")
    assert tui.parse_slash("/threshold 0.7") == ("threshold", "0.7")
    assert tui.parse_slash("/exit") == ("exit", None)
    assert tui.parse_slash("hello") is None


def test_fmt_latency():
    assert tui._fmt_latency(5) == "5µs"
    assert tui._fmt_latency(1500) == "1.5ms"

def test_shadow_table_and_help_hint(cap_console):
    import spiderlily.tui as t
    stats = [{"rule_id": "learned.refund", "agree": 2},
             {"rule_id": "learned.ship", "agree": 1}]
    table = t._shadow_table(stats)
    t.console.print(t.Padding(table, (0, 2, 0, 0)))
    out = cap_console.getvalue()
    assert "learned.refund" in out and "agreement" in out
    t._render_help_hint()
    assert "/help" in cap_console.getvalue()

def test_parse_slash_includes_shadow():
    assert tui.parse_slash("/shadow") == ("shadow", None)
    assert tui.parse_slash("/shadow promote") == ("shadow", "promote")
    # Unknown still unknown.
    assert tui.parse_slash("/nope") == ("unknown", "/nope")

def test_render_tool_call_and_missing_slot_hint(cap_console):
    import spiderlily.tui as t
    t._render_tool_call({"name": "get_order_status",
                         "arguments": {"order_id": "12345"}})
    out = cap_console.getvalue()
    assert "get_order_status" in out
    assert "order_id=12345" in out
