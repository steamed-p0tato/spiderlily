"""Finetune harness tests: mock-LLM hill-climbing (stdlib http.server)."""

from __future__ import annotations

import http.server
import json
import threading
from pathlib import Path

import spiderlily
from spiderlily import finetune


def repo_root() -> Path:
    for parent in Path(__file__).resolve().parents:
        if (parent / "examples").is_dir():
            return parent
    raise AssertionError("repo root not found")


PACK_JSON = repo_root() / "examples" / "domain-support-50.json"
EVALS = repo_root() / "examples" / "domain-support-evals.jsonl"


class MockLlm:
    """Scripted OpenAI-compatible endpoint; pops one script item per request."""

    def __init__(self, script: list):
        self.script = list(script)
        self.requests: list[dict] = []
        self._server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), self._handler())
        self.base = f"http://127.0.0.1:{self._server.server_address[1]}"
        self._thread = threading.Thread(target=self._server.serve_forever, daemon=True)
        self._thread.start()

    def _handler(mock):
        class Handler(http.server.BaseHTTPRequestHandler):
            def do_POST(self):  # noqa: N802
                length = int(self.headers.get("Content-Length") or 0)
                raw = self.rfile.read(length) if length else b""
                mock.requests.append(json.loads(raw.decode()))
                item = mock.script.pop(0) if mock.script else {"action": "skip", "patch": {}, "reason": "drained"}
                content = item if isinstance(item, str) else json.dumps(item)
                payload = json.dumps({
                    "choices": [{"message": {"content": content}}],
                    "usage": {"prompt_tokens": 10, "completion_tokens": 5},
                }).encode()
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


def run_finetune(mock: MockLlm, tmp_path: Path, queries: list[str]) -> tuple[int, Path, Path]:
    esc = tmp_path / "escalations.jsonl"
    esc.write_text("\n".join(
        json.dumps({"timestamp": 1, "query": q, "confidence": 0.1, "escalated": True}) for q in queries
    ) + "\n")
    out, lily = tmp_path / "pack_opt.json", tmp_path / "pack_opt.lily"
    code = finetune.main(["--pack", str(PACK_JSON), "--escalations", str(esc),
                          "--eval", str(EVALS), "--out", str(out), "--compile", str(lily),
                          "--llm-url", mock.base, "--max-clusters", "1"])
    return code, out, lily


def test_update_rule_commits_and_compiles(tmp_path, capsys):
    mock = MockLlm([
        "not json{{{",  # malformed first attempt exercises the retry path
        {"action": "update_rule", "target_rule_id": "greeting.hello",
         "patch": {"keywords": ["wassup"]}, "reason": "cover informal greeting"},
    ])
    try:
        code, out, lily = run_finetune(mock, tmp_path, ["wassup yo", "wassup yo"])
        assert code == 0
        assert len(mock.requests) == 2, "malformed output must be retried"
        assert mock.requests[0].get("temperature") == 0.15
        assert mock.requests[0]["response_format"]["type"] == "json_schema"

        improved = json.loads(out.read_text())
        assert len(improved["rules"]) == 50
        hello = next(r for r in improved["rules"] if r["id"] == "greeting.hello")
        assert "wassup" in hello["triggers"]["keywords"]

        engine = spiderlily.load(lily)  # compiled .lily output loads
        assert engine.rule_count == 50
        res = engine.respond("wassup yo")
        assert res.escalate is False and res.rule_id == "greeting.hello"

        printed = capsys.readouterr().out
        assert "committed (greeting.hello" in printed
        assert "+0 rules added, ~1 rules updated, 0 clusters skipped as OOD" in printed
    finally:
        mock.close()


def test_fpr_increase_reverts_bad_patch(tmp_path, capsys):
    mock = MockLlm([
        {"action": "add_rule", "patch": {"id": "weather.report", "domain": "weather",
                                        "keywords": ["weather"], "responses": ["sunny"]},
         "reason": "cover weather question"},
    ])
    try:
        code, out, _ = run_finetune(mock, tmp_path, ["what is the weather like today"])
        assert code == 0
        improved = json.loads(out.read_text())
        assert [r["id"] for r in improved["rules"]] == \
            [r["id"] for r in json.loads(PACK_JSON.read_text())["rules"]], "bad patch must revert byte-identically"
        printed = capsys.readouterr().out
        assert "reverted (acc" in printed or "reverted (fpr" in printed
    finally:
        mock.close()


def test_skip_leaves_genuine_ood_untouched(tmp_path, capsys):
    mock = MockLlm([
        {"action": "skip", "patch": {}, "reason": "weather is out of domain"},
    ])
    try:
        code, out, _ = run_finetune(mock, tmp_path, ["will it rain tomorrow in paris"])
        assert code == 0
        improved = json.loads(out.read_text())
        assert len(improved["rules"]) == 50
        printed = capsys.readouterr().out
        assert "confirmed OOD (untouched)" in printed
        assert "1 clusters skipped as OOD" in printed
    finally:
        mock.close()


def test_clustering_dedups_and_ranks():
    rows = [{"query": q, "confidence": 0.1, "escalated": True} for q in
            ["Where is my order?", "where is my order", "WHERE IS MY ORDER?",
             "will it rain tomorrow", "will it rain tomorrow"]]
    clusters = finetune.cluster_queries(rows)
    assert clusters[0]["query"] == "Where is my order?" and clusters[0]["count"] == 3
    assert clusters[1]["count"] == 2
    assert finetune.cluster_queries(rows, min_count=3) == [clusters[0]]


def test_gate_decision_strict_regression():
    base = {"accuracy": 0.9, "fpr": 0.1}
    assert finetune.gate_decision(base, {"accuracy": 0.9, "fpr": 0.1}) is None
    assert finetune.gate_decision(base, {"accuracy": 0.95, "fpr": 0.05}) is None
    acc = finetune.gate_decision(base, {"accuracy": 0.89, "fpr": 0.05})
    assert acc is not None and acc.startswith("acc")
    fpr = finetune.gate_decision(base, {"accuracy": 0.9, "fpr": 0.11})
    assert fpr is not None and fpr.startswith("fpr")
    # Fixing a miss (+acc) while answering an OOD (-fpr) still reverts.
    both = finetune.gate_decision(base, {"accuracy": 0.95, "fpr": 0.11})
    assert both is not None and both.startswith("fpr")
    assert finetune.gate_decision(None, {"accuracy": 0.0, "fpr": 1.0}) is None


def test_out_dir_created_when_missing(tmp_path):
    """--out in a not-yet-existing directory must be created, not crash."""
    import http.server
    import threading

    class H(http.server.BaseHTTPRequestHandler):
        def do_POST(self):  # noqa: N802
            content = json.dumps({"action": "update_rule", "target_rule_id": "greeting.hello",
                                  "patch": {"keywords": ["wassup"]}, "reason": "x"})
            payload = json.dumps({"choices": [{"message": {"content": content}}]}).encode()
            self.send_response(200)
            self.send_header("Content-Length", str(len(payload)))
            self.end_headers()
            self.wfile.write(payload)

        def log_message(self, *args):
            pass

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    base = f"http://127.0.0.1:{server.server_address[1]}"
    try:
        esc = tmp_path / "e.jsonl"
        esc.write_text(json.dumps({"query": "wassup", "confidence": 0.1, "escalated": True}))
        out = tmp_path / "deep" / "nested" / "pack_opt.json"
        code = finetune.main(["--pack", str(PACK_JSON), "--escalations", str(esc),
                              "--out", str(out), "--llm-url", base])
        assert code == 0
        assert out.exists(), "--out parent directories must be created"
        improved = json.loads(out.read_text())
        hello = next(r for r in improved["rules"] if r["id"] == "greeting.hello")
        assert "wassup" in hello["triggers"]["keywords"]
    finally:
        server.shutdown()
        server.server_close()
