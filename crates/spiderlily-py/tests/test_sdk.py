"""SDK tests: native engine/session, cascade escalation, hosted client.

Stdlib only (+ pytest). The mock servers use `http.server`, mirroring the
Rust integration tests' mock-upstream pattern.
"""

from __future__ import annotations

import http.server
import json
import threading
from pathlib import Path

import pytest

import spiderlily
from spiderlily import CascadeEngine, Client, ClientError, UpstreamError


def repo_root() -> Path:
    for parent in Path(__file__).resolve().parents:
        if (parent / "examples").is_dir():
            return parent
    raise AssertionError("repo root (with examples/) not found")


PACK_JSON = repo_root() / "examples" / "domain-support-50.json"
EVALS = repo_root() / "examples" / "domain-support-evals.jsonl"

SAMPLE_INPUTS = [
    "hello there",
    "track my order ord-123456",
    "i want a refund",
    "cheap plan switch",
    "zzzznotaword",
]


def sig(res) -> tuple:
    return (res.rule_id, round(res.confidence, 6), res.reply, res.escalate)


def test_load_json_and_rule_count():
    engine = spiderlily.load(PACK_JSON)
    assert engine.rule_count == 50
    assert repr(engine) == "Engine(rules=50)"
    summary = engine.rules_summary()
    assert len(summary) == 50
    assert set(summary[0]) == {"id", "domain"}


def test_compile_reload_identical(tmp_path):
    out = tmp_path / "pack.lily"
    spiderlily.compile(PACK_JSON, out)
    assert out.stat().st_size > 0
    raw = out.read_bytes()
    assert raw[:4] == b"LILY"

    from_json = spiderlily.Engine.from_file(PACK_JSON)
    from_lily = spiderlily.Engine.from_file(out)
    from_bytes = spiderlily.Engine.from_lily_bytes(raw)
    assert from_lily.rule_count == from_json.rule_count == 50

    for text in SAMPLE_INPUTS:
        a, b, c = (e.respond(text) for e in (from_json, from_lily, from_bytes))
        assert sig(a) == sig(b) == sig(c), text
    # to_lily_bytes round-trips through from_lily_bytes.
    again = spiderlily.Engine.from_lily_bytes(from_json.to_lily_bytes())
    assert again.respond("hello there").reply == from_json.respond("hello there").reply


def test_eval_suite_parity_json_vs_lily(tmp_path):
    out = tmp_path / "eval.lily"
    spiderlily.compile(PACK_JSON, out)
    json_engine = spiderlily.load(PACK_JSON)
    lily_engine = spiderlily.load(out)
    turns = 0
    for line in EVALS.read_text().splitlines():
        if not line.strip():
            continue
        case = json.loads(line)
        inputs = [t["input"] for t in case.get("turns", [])] or [case["input"]]
        s_json, s_lily = spiderlily.Session(), spiderlily.Session()
        for text in inputs:
            assert sig(json_engine.respond(text, s_json)) == sig(lily_engine.respond(text, s_lily)), text
            turns += 1
    assert turns >= 100


def test_session_slots_and_reset():
    engine = spiderlily.load(PACK_JSON)
    session = spiderlily.Session()
    res = engine.respond("order id is ord-654321", session)
    assert not res.escalate
    assert session.slots.get("order_id") == "654321"
    assert len(session) == 1

    res = engine.respond("where is my order", session)
    assert not res.escalate
    assert res.reply is not None and "654321" in res.reply
    assert len(session) == 2

    session.reset()
    assert session.slots == {}
    assert len(session) == 0


def test_safety_override_and_ood_escalation():
    engine = spiderlily.load(PACK_JSON)
    safety = engine.respond("there is a fraudulent charge on my card")
    assert not safety.escalate
    assert safety.is_safety is True
    assert safety.domain == "safety"
    assert safety.rule_id == "safety.payment-fraud"
    assert "fraud team" in (safety.reply or "")
    assert "safety" in repr(safety)

    ood = engine.respond("zzqxj wobblefnord quux")
    assert ood.escalate is True
    assert ood.reply is None
    assert ood.rule_id is None
    assert ood.is_safety is False
    assert set(ood.to_dict()) == {"reply", "confidence", "rule_id", "escalate", "latency_us", "domain", "is_safety"}


def test_per_call_threshold_override():
    engine = spiderlily.load(PACK_JSON)
    hit = engine.respond("hello there")
    assert not hit.escalate
    forced = engine.respond("hello there", threshold=0.99)
    assert forced.escalate is True
    # The override is per-call: the stored engine is untouched.
    assert not engine.respond("hello there").escalate
    with pytest.raises(ValueError):
        engine.respond("hello there", threshold=2.0)


def test_load_errors_are_value_errors(tmp_path):
    with pytest.raises(ValueError):
        spiderlily.load(tmp_path / "missing.json")
    with pytest.raises(ValueError):
        spiderlily.Engine.from_json("{not json")
    with pytest.raises(ValueError):
        spiderlily.Engine.from_lily_bytes(b"LILYbogus")
    with pytest.raises(ValueError):
        spiderlily.compile(tmp_path / "missing.json", tmp_path / "out.lily")


# ---------------------------------------------------------------------------
# Mock servers (stdlib http.server).
# ---------------------------------------------------------------------------

class _ThreadedServer:
    def __init__(self, handler):
        self._server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
        self.base = f"http://127.0.0.1:{self._server.server_address[1]}"
        self._thread = threading.Thread(target=self._server.serve_forever, daemon=True)
        self._thread.start()

    def close(self):
        self._server.shutdown()
        self._server.server_close()
        self._thread.join(timeout=5)


def _read_json(handler: http.server.BaseHTTPRequestHandler):
    length = int(handler.headers.get("Content-Length") or 0)
    raw = handler.rfile.read(length) if length else b""
    return json.loads(raw.decode("utf-8")) if raw else {}


def _send_json(handler: http.server.BaseHTTPRequestHandler, payload, status: int = 200):
    body = json.dumps(payload).encode("utf-8")
    handler.send_response(status)
    handler.send_header("Content-Type", "application/json")
    handler.send_header("Content-Length", str(len(body)))
    handler.end_headers()
    handler.wfile.write(body)


def make_upstream_mock(seen: list):
    class Handler(http.server.BaseHTTPRequestHandler):
        def do_POST(self):  # noqa: N802
            body = _read_json(self)
            seen.append(body)
            _send_json(self, {
                "id": "chatcmpl-mock", "object": "chat.completion", "created": 1,
                "model": "mock-1",
                "choices": [{"index": 0, "message": {"role": "assistant", "content": "upstream says hi"},
                             "finish_reason": "stop"}],
                "usage": {"prompt_tokens": 1, "completion_tokens": 3, "total_tokens": 4},
            })

        def log_message(self, *args):
            pass

    return Handler


def test_cascade_forwards_only_on_escalation():
    seen: list = []
    srv = _ThreadedServer(make_upstream_mock(seen))
    try:
        engine = spiderlily.load(PACK_JSON)
        cascade = CascadeEngine(engine, upstream_url=srv.base)

        hit = cascade.respond("hello there")
        assert hit["escalated"] is False and hit["upstream"] is False
        assert hit["reply"] and not hit["escalate"]
        assert seen == [], "hits must not forward"

        miss = cascade.respond("zzqxj wobblefnord quux")
        assert miss["escalated"] is True and miss["upstream"] is True
        assert miss["reply"] == "upstream says hi"
        assert miss["escalate"] is True and miss["rule_id"] is None
        assert len(seen) == 1
        assert seen[0]["messages"][-1]["content"] == "zzqxj wobblefnord quux"

        # No upstream configured: local escalation stands, nothing forwarded.
        local = CascadeEngine(engine).respond("zzqxj wobblefnord quux")
        assert local["escalated"] is True and local["upstream"] is False
        assert local["reply"] is None
        assert len(seen) == 1
    finally:
        srv.close()


def test_cascade_upstream_failure_raises():
    engine = spiderlily.load(PACK_JSON)
    # Nothing listens on this port: transport failure -> UpstreamError.
    cascade = CascadeEngine(engine, upstream_url="http://127.0.0.1:1", timeout=2.0)
    with pytest.raises(UpstreamError):
        cascade.respond("zzqxj wobblefnord quux")


def test_concurrent_respond_across_threads():
    """Matching releases the GIL: threads scale and sessions stay isolated."""
    import concurrent.futures

    engine = spiderlily.load(PACK_JSON)

    def turn(n: int) -> tuple:
        session = spiderlily.Session()
        res = engine.respond(f"hello there {n}", session)
        return (res.rule_id, session.slots, len(session))

    with concurrent.futures.ThreadPoolExecutor(max_workers=8) as pool:
        results = list(pool.map(turn, range(64)))
    assert len(results) == 64
    assert all(rule == "greeting.hello" for rule, _, _ in results)
    assert all(slots == {} and turns == 1 for _, slots, turns in results)


def make_api_mock(state: dict):
    class Handler(http.server.BaseHTTPRequestHandler):
        def _auth_ok(self) -> bool:
            return self.headers.get("Authorization") == "Bearer sl_live_test"

        def _guard(self) -> bool:
            if not self._auth_ok():
                _send_json(self, {"error": "invalid API key"}, status=401)
                return False
            return True

        def do_POST(self):  # noqa: N802
            if self.path == "/v1/respond":
                if not self._guard():
                    return
                body = _read_json(self)
                text = body.get("input", "")
                escalate = "quux" in text
                _send_json(self, {"reply": None if escalate else f"echo:{text}",
                                  "confidence": 0.0 if escalate else 0.9,
                                  "rule_id": None if escalate else "mock.rule",
                                  "escalate": escalate, "latency_us": 7})
            elif self.path == "/v1/chat/completions":
                if not self._guard():
                    return
                _send_json(self, {"object": "chat.completion",
                                  "choices": [{"message": {"role": "assistant", "content": "mock chat"}}]})
            else:
                _send_json(self, {"error": "not found"}, status=404)

        def do_PUT(self):  # noqa: N802
            if not self._guard():
                return
            length = int(self.headers.get("Content-Length") or 0)
            raw = self.rfile.read(length)
            if self.path == "/v1/packs":
                state["content_type"] = self.headers.get("Content-Type")
                state["bytes"] = raw
                is_lily = raw[:4] == b"LILY"
                _send_json(self, {"status": "deployed", "rules": 50 if is_lily else 2, "load_ms": 1.0})
            elif self.path == "/v1/routes":
                state["routes"] = json.loads(raw.decode("utf-8"))
                _send_json(self, {"status": "ok", "routes": 1})
            else:
                _send_json(self, {"error": "not found"}, status=404)

        def do_GET(self):  # noqa: N802
            if not self._guard():
                return
            if self.path == "/v1/stats":
                _send_json(self, {"tenant_id": "tn_test", "rules": 2, "hits": 1,
                                  "escalations": 0, "safety_overrides": 0, "hit_rate": 1.0})
            elif self.path == "/v1/routes":
                _send_json(self, {"routes": {}, "default_route": None, "upstream_url": None})
            else:
                _send_json(self, {"error": "not found"}, status=404)

        def log_message(self, *args):
            pass

    return Handler


def test_client_against_mock_server(tmp_path):
    state: dict = {}
    srv = _ThreadedServer(make_api_mock(state))
    try:
        client = Client(srv.base, api_key="sl_live_test")
        assert client.stats()["tenant_id"] == "tn_test"

        hit = client.respond("hello")
        assert hit["reply"] == "echo:hello" and hit["escalate"] is False
        miss = client.respond("zzqxj quux", session_id="s1", threshold=0.5)
        assert miss["escalate"] is True and miss["reply"] is None

        chat = client.chat([{"role": "user", "content": "hi"}])
        assert chat["choices"][0]["message"]["content"] == "mock chat"

        # JSON deploy sends JSON; .lily deploy sends octet-stream.
        pack_json = tmp_path / "p.json"
        pack_json.write_text('{"version":1,"rules":[]}')
        assert client.deploy(pack_json)["status"] == "deployed"
        assert state["content_type"] == "application/json"

        engine = spiderlily.load(PACK_JSON)
        pack_lily = tmp_path / "p.lily"
        engine.save_lily(pack_lily)
        assert client.deploy(pack_lily)["rules"] == 50
        assert state["content_type"] == "application/octet-stream"
        assert state["bytes"][:4] == b"LILY"

        # Auth failures surface as ClientError with the HTTP status.
        bad = Client(srv.base, api_key="sl_live_wrong")
        with pytest.raises(ClientError) as exc:
            bad.stats()
        assert exc.value.status == 401
    finally:
        srv.close()
