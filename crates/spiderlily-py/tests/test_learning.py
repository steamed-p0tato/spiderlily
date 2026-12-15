"""Layer 1 live-learning tests: LearningCascade escalation -> stored rule.

A mock OpenAI-compatible LLM (stdlib http.server) stands in for the upstream;
the tests verify the engine manages escalation and stores each answer as a
new rule, so a repeat question is answered locally with no second call.
"""

from __future__ import annotations

import http.server
import json
import threading
from pathlib import Path

import spiderlily
from spiderlily import LearningCascade, UpstreamError


def repo_root() -> Path:
    for parent in Path(__file__).resolve().parents:
        if (parent / "examples").is_dir():
            return parent
    raise AssertionError("repo root not found")


PACK_JSON = repo_root() / "examples" / "domain-support-50.json"


class MockLlm:
    """OpenAI-compatible endpoint returning canned replies, counting hits."""

    def __init__(self):
        self.replies = []
        self.hits: list[str] = []
        self._server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), self._handler())
        self.base = f"http://127.0.0.1:{self._server.server_address[1]}"
        self._thread = threading.Thread(target=self._server.serve_forever, daemon=True)
        self._thread.start()

    def add(self, reply: str) -> None:
        self.replies.append(reply)

    def _handler(self):
        mock = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def do_POST(self):  # noqa: N802
                length = int(self.headers.get("Content-Length") or 0)
                raw = self.rfile.read(length) if length else b""
                body = json.loads(raw.decode())
                question = body["messages"][-1]["content"]
                mock.hits.append(question)
                reply = mock.replies.pop(0) if mock.replies else "canned answer"
                payload = json.dumps({"choices": [{"message": {"content": reply}}],
                                      "usage": {"prompt_tokens": 3, "completion_tokens": 4}}).encode()
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(payload)))
                self.end_headers()
                self.wfile.write(payload)

            def log_message(self, *args):
                pass

        return Handler

    def close(self):
        self._server.shutdown()
        self._server.server_close()
        self._thread.join(timeout=5)


def test_escalation_stored_as_new_rule(tmp_path):
    llm = MockLlm()
    llm.add("The answer to 'what time is it' is: check a clock.")
    try:
        lc = LearningCascade.from_file(PACK_JSON, upstream_url=llm.base, timeout=5.0, learn=True)

        # First time: no local rule -> escalate upstream, then store a rule.
        first = lc.respond("what time is it")
        assert first["escalated"] is True and first["upstream"] is True
        assert first["learned"] is True, "first escalation must mint a rule"
        assert len(llm.hits) == 1
        assert lc.learned_count == 1
        rule = lc.learned_rules()[0]
        assert rule["domain"] == "learned"
        assert "what time is it" in json.dumps(rule["triggers"])
        assert rule["responses"][0].startswith("The answer to")

        # Second time: now answered LOCALLY by the minted rule (no upstream hit).
        second = lc.respond("what time is it")
        assert second["escalated"] is False, "repeat question must be a local hit"
        assert second["rule_id"] == rule["id"]
        assert second["upstream"] is False
        assert second["learned"] is False
        assert len(llm.hits) == 1, "second question must not reach the LLM"
        assert lc.engine.rule_count == 51, "pack grew by one learned rule"
    finally:
        llm.close()


def test_learned_rule_is_strict(tmp_path):
    """A learned rule fires on exact repeats but NOT on unrelated OOD."""
    llm = MockLlm()
    llm.add("tracked it.")
    try:
        lc = LearningCascade.from_file(PACK_JSON, upstream_url=llm.base, timeout=5.0, learn=True)
        lc.respond("track my package please")
        hits_before = len(llm.hits)

        # Exact repeat -> now local, no new LLM call.
        repeat = lc.engine.respond("track my package please")
        assert repeat.escalate is False and repeat.rule_id.startswith("learned.")
        assert len(llm.hits) == hits_before

        # A different OOD question still escalates (strict, no cross-matching).
        ood = lc.respond("how do I bake bread")
        assert ood["escalated"] is True and ood["upstream"] is True
    finally:
        llm.close()


def test_upstream_down_no_learn(tmp_path):
    # Nothing listens on this port: escalation fails, nothing is minted.
    lc = LearningCascade.from_file(PACK_JSON, upstream_url="http://127.0.0.1:1", timeout=2.0)
    out = lc.respond("zzqxj wobblefnord quux")
    assert out["escalated"] is True
    assert out["upstream"] is False, "upstream unreachable -> local escalation stands"
    assert out["learned"] is False
    assert lc.learned_count == 0
    assert lc.engine.rule_count == 50, "pack unchanged when upstream is down"


def test_learn_disabled_mints_nothing(tmp_path):
    llm = MockLlm()
    llm.add("hello")
    try:
        lc = LearningCascade.from_file(PACK_JSON, upstream_url=llm.base, timeout=5.0, learn=False)
        # Force an escalation (gibberish has no local rule) with learning off.
        out = lc.respond("zzqxj wobblefnord quux")
        assert out["escalated"] is True and out["upstream"] is True and out["learned"] is False
        assert lc.engine.rule_count == 50, "learn disabled -> pack untouched"
    finally:
        llm.close()


def test_max_learned_caps_rule_growth(tmp_path):
    llm = MockLlm()
    try:
        lc = LearningCascade.from_file(PACK_JSON, upstream_url=llm.base, timeout=5.0,
                                       learn=True, max_learned=2)
        llm.add("a")
        assert lc.respond("question one about apples")["learned"] is True
        llm.add("b")
        assert lc.respond("question two about bananas")["learned"] is True
        llm.add("c")
        # Third distinct OOD question: budget exhausted, escalates but mints nothing.
        assert lc.respond("question three about cherries")["learned"] is False, "budget exhausted"
        assert lc.learned_count == 2
        assert lc.engine.rule_count == 52
    finally:
        llm.close()


def test_export_lily_roundtrips_learned_rules(tmp_path):
    llm = MockLlm()
    llm.add("tracked it.")
    try:
        lc = LearningCascade.from_file(PACK_JSON, upstream_url=llm.base, timeout=5.0, learn=True)
        lc.respond("track my package please")
        out_lily = tmp_path / "learned.lily"
        lc.export_lily(out_lily)
        reloaded = spiderlily.Engine.from_file(out_lily)
        assert reloaded.rule_count == 51
        r = reloaded.respond("track my package please")
        assert r.escalate is False and (r.rule_id or "").startswith("learned.")
    finally:
        llm.close()
