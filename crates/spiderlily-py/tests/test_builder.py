"""Layer 2 Rule Builder tests.

Document extraction + chunking + safe merge (stdlib only, zero network).
The LLM synthesizer is exercised against a canned OpenAI-compatible mock
(``http.server``) so no external service is required.
"""

from __future__ import annotations

import json
import zipfile
import threading
import http.server
from pathlib import Path

import pytest

import spiderlily
from spiderlily import (
    BuildReport,
    LlmError,
    RuleBuilder,
    attach_rules,
    build_and_attach,
    chunk_text,
    extract_text,
)


def repo_root() -> Path:
    for parent in Path(__file__).resolve().parents:
        if (parent / "examples").is_dir():
            return parent
    raise AssertionError("repo root not found")


BASE_PACK = {"version": 1, "rules": [
    {"id": "greeting.hello", "domain": "greeting",
     "triggers": {"keywords": ["hi", "hello"]}, "responses": ["Hello!"]}
]}


# ---------------------------------------------------------------------------
# 1. extraction & chunking
# ---------------------------------------------------------------------------

def test_extract_plain_text(tmp_path):
    p = tmp_path / "a.txt"
    p.write_text("line one\nline two\n", encoding="utf-8")
    assert extract_text(p) == "line one\nline two\n"
    # raw string passthrough (a string that is not a file path).
    assert extract_text("my raw rule description text that is clearly not a path") == \
        "my raw rule description text that is clearly not a path"


def test_extract_docx(tmp_path):
    # A minimal valid docx: word/document.xml with a paragraph + a table.
    doc_xml = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">'
        "<w:body>"
        "<w:p><w:r><w:t>Heading paragraph</w:t></w:r></w:p>"
        "<w:tbl>"
        "<w:tr><w:tc><w:p><w:r><w:t>Cell one</w:t></w:r></w:p></w:tc></w:tr>"
        "</w:tbl>"
        "</w:body></w:document>"
    )
    p = tmp_path / "doc.docx"
    with zipfile.ZipFile(p, "w") as zf:
        zf.writestr("[Content_Types].xml", "<Types/>")
        zf.writestr("word/document.xml", doc_xml)
    text = extract_text(p)
    assert "Heading paragraph" in text
    assert "Cell one" in text


def test_extract_pdf_missing_pypdf_gives_clear_hint(tmp_path, monkeypatch):
    p = tmp_path / "x.pdf"
    p.write_bytes(b"%PDF-1.4 fake")
    # Ensure pypdf is absent for this test path (uninstall via patching import).
    import builtins
    real_import = builtins.__import__

    def fake(name, *a, **kw):
        if name == "pypdf":
            raise ImportError("no pypdf")
        return real_import(name, *a, **kw)

    monkeypatch.setattr(builtins, "__import__", fake)
    with pytest.raises(ImportError) as ei:
        extract_text(p)
    assert "pip install spiderlily[ingest]" in str(ei.value)


def test_chunk_text_keeps_paragraphs_and_short_passthrough():
    short = "a short text"
    assert chunk_text(short) == [short]

    # Two big paragraphs with a small budget: must not slice mid-paragraph.
    para = "word " * 300  # ~1500 chars
    big = para + "\n\n" + para
    chunks = chunk_text(big, max_chars=1200, overlap=0)
    assert all(len(c) <= 1200 for c in chunks)
    joined = "\n".join(chunks)
    assert len(joined) >= len(big) * 0.9, "no paragraph lost wholesale"


def test_chunk_text_empty():
    assert chunk_text("") == []
    assert chunk_text("   \n\n ") == []


# ---------------------------------------------------------------------------
# 2. LLM synthesizer against a canned mock
# ---------------------------------------------------------------------------

class MockLlm:
    """OpenAI-compatible endpoint returning a canned strict-JSON rules payload."""

    def __init__(self, payload: dict, malformed_first: int = 0):
        self.payload = payload
        self.calls = 0
        self.malformed_first = malformed_first
        self._server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), self._handler())
        self.base = f"http://127.0.0.1:{self._server.server_address[1]}"
        self._thread = threading.Thread(target=self._server.serve_forever, daemon=True)
        self._thread.start()

    def _handler(self):
        self_ref = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def do_POST(self):  # noqa: N802
                length = int(self.headers.get("Content-Length") or 0)
                raw = self.rfile.read(length) if length else b""
                body = json.loads(raw.decode("utf-8"))
                self_ref.calls += 1
                content = json.dumps(self_ref.payload)
                if self_ref.calls <= self_ref.malformed_first:
                    content = "{not json"
                resp = {"choices": [{"message": {"role": "assistant", "content": content}}]}
                out = json.dumps(resp).encode()
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(out)))
                self.end_headers()
                self.wfile.write(out)

            def log_message(self, *args):
                pass

        return Handler

    def close(self):
        self._server.shutdown()
        self._server.server_close()


def test_rule_builder_from_text_uses_mock_and_validates(tmp_path):
    payload = {"rules": [
        {"id": "refund.request", "domain": "billing",
         "triggers": {"keywords": ["refund"]},
         "responses": ["I can help with that."],
         "tool_call": {"name": "initiate_refund",
                        "arguments": {"order_id": "{order_id}"},
                        "required_slots": ["order_id"],
                        "missing_slot_reply": "Which order?"}}
    ]}
    mock = MockLlm(payload)
    builder = RuleBuilder(mock.base, model="mock-model")
    try:
        rules, report = builder.from_text(
            "Refund policy: users may request a refund within 30 days."
        )
        assert len(rules) == 1
        rule = rules[0]
        assert rule["id"] == "refund.request"
        assert rule["tool_call"]["name"] == "initiate_refund"
        assert mock.calls >= 1
    finally:
        mock.close()
    # Every returned rule must pass native compilation when attached.
    merged, _ = attach_rules(BASE_PACK, rules)
    assert {r["id"] for r in merged["rules"]} == {"greeting.hello", "refund.request"}


def test_rule_builder_retries_malformed_json():
    payload = {"rules": [{"id": "a.b", "domain": "x", "responses": ["hi"]},
                         {"id": "a.c", "domain": "x", "responses": ["yo"]}]}
    mock = MockLlm(payload, malformed_first=2)  # 2 bad, then good
    builder = RuleBuilder(mock.base, model="m")
    try:
        rules, _ = builder.from_text("some text")
        assert {r["id"] for r in rules} == {"a.b", "a.c"}, "retry recovers the payload"
        assert mock.calls == 3
    finally:
        mock.close()


def test_rule_builder_llm_error_raises():
    # Nothing listens on this port: transport failure -> LlmError.
    builder = RuleBuilder("http://127.0.0.1:1", model="m", timeout=1.0)
    with pytest.raises(LlmError):
        builder.from_text("a plain text description with no path extension", instructions="x")


# ---------------------------------------------------------------------------
# 3. safe merge & attach
# ---------------------------------------------------------------------------

def test_attach_rules_renames_collisions_by_default():
    new = [{"id": "greeting.hello", "domain": "greeting", "responses": ["New!"]}]
    merged, report = attach_rules(BASE_PACK, new, on_conflict="rename")
    ids = {r["id"] for r in merged["rules"]}
    assert "greeting.hello" in ids          # original preserved
    assert "greeting.hello_2" in ids         # new one renamed
    assert any("renamed" in w for w in report.warnings)
    _validate(merged)


def test_attach_rules_skip_keeps_original():
    new = [{"id": "greeting.hello", "domain": "greeting", "responses": ["New!"]}]
    merged, report = attach_rules(BASE_PACK, new, on_conflict="skip")
    assert len(merged["rules"]) == 1
    assert merged["rules"][0]["responses"] == ["Hello!"]
    assert report.rules_skipped == 1


def test_attach_rules_overwrite_replaces():
    new = [{"id": "greeting.hello", "domain": "greeting", "responses": ["Replaced!"]}]
    merged, _ = attach_rules(BASE_PACK, new, on_conflict="overwrite")
    assert len(merged["rules"]) == 1
    assert merged["rules"][0]["responses"] == ["Replaced!"]


def test_attach_none_creates_fresh_pack():
    new = [{"id": "x.y", "domain": "misc", "responses": ["ok"]}]
    merged, _ = attach_rules(None, new)
    assert merged["version"] == 1
    assert [r["id"] for r in merged["rules"]] == ["x.y"]


def test_attach_invalid_new_rule_rejected_not_bricked(tmp_path):
    # A rule that can't compile (invalid regex trigger) must be rejected.
    new = [{"id": "bad.rx", "domain": "misc",
            "triggers": {"regex": ["(["]}, "responses": ["hi"]}]
    with pytest.raises(Exception):
        attach_rules(BASE_PACK, new)


def _validate(pack: dict) -> None:
    spiderlily.Engine.from_json(json.dumps(pack))


def test_build_and_attach_writes_json_and_lily(tmp_path):
    payload = {"rules": [{"id": "refund.request", "domain": "billing",
                          "triggers": {"keywords": ["refund"]},
                          "responses": ["ok"]}]}
    mock = MockLlm(payload)
    builder = RuleBuilder(mock.base, model="m")
    base = tmp_path / "base.json"
    base.write_text(json.dumps(BASE_PACK))
    out_json = tmp_path / "merged.json"
    out_lily = tmp_path / "merged.lily"
    try:
        report = build_and_attach(
            builder,
            sources=["A refund policy: request a refund within 30 days."],
            base_pack=base,
            out_json=out_json,
            out_lily=out_lily,
        )
    finally:
        mock.close()
    assert out_json.exists()
    assert out_lily.exists()
    loaded = spiderlily.load(out_lily)
    assert loaded.rule_count == 2
    assert report.rules_added >= 1


def test_extract_text_unsupported_type():
    import tempfile
    with tempfile.NamedTemporaryFile(suffix=".xyz") as tf:
        with pytest.raises(Exception):
            extract_text(tf.name)

def test_build_and_attach_shadow_gate_tags_tool_rules(tmp_path, monkeypatch):
    payload = {"rules": [
        {"id": "refund.request", "domain": "billing",
         "triggers": {"keywords": ["refund"]}, "responses": ["ok"],
         "tool_call": {"name": "initiate_refund",
                        "arguments": {"order_id": "{order_id}"},
                        "required_slots": ["order_id"]}},
        {"id": "faq.ship", "domain": "orders",
         "triggers": {"keywords": ["ship"]}, "responses": ["via carrier"]},
    ]}
    mock = MockLlm(payload)
    builder = RuleBuilder(mock.base, model="m")
    base = tmp_path / "base.json"
    base.write_text(json.dumps(BASE_PACK))
    out = tmp_path / "merged.json"
    try:
        build_and_attach(
            builder,
            sources=["A refund policy: request a refund within 30 days."],
            base_pack=base,
            out_json=out,
            shadow_gate=True,
            min_agree=3,
        )
    finally:
        mock.close()
    merged = json.loads(out.read_text())
    by_id = {r["id"]: r for r in merged["rules"]}
    # Tool rule got tagged for the shadow gate.
    assert by_id["refund.request"]["tool_call"]["shadow"] is True
    assert by_id["refund.request"]["tool_call"]["min_agree"] == 3
    # Non-tool rule untouched.
    assert "tool_call" not in by_id["faq.ship"]
    # Merged pack still compiles through the native engine (no bricked bot).
    spiderlily.Engine.from_json(json.dumps(merged))
