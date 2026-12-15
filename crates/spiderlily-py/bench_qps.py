"""10k-turn in-process QPS benchmark on the compiled domain pack.

Usage: `python bench_qps.py [turns]` (default 10_000). Single session,
cycling representative inputs — a sustained-conversation profile.
"""

from __future__ import annotations

import statistics
import sys
import tempfile
from pathlib import Path

import spiderlily

INPUTS = [
    "hello there",
    "track my order ord-123456",
    "i want a refund",
    "cheap plan switch",
    "my order number is 654321",
    "where is my order",
    "zzzznotaword",
]


def main() -> None:
    turns = int(sys.argv[1]) if len(sys.argv) > 1 else 10_000
    root = Path(__file__).resolve().parents[2]
    with tempfile.TemporaryDirectory(prefix="spiderlily-bench-") as tmp:
        lily = Path(tmp) / "domain-support-50.lily"
        spiderlily.compile(root / "examples" / "domain-support-50.json", lily)
        engine = spiderlily.load(lily)

    session = spiderlily.Session()
    for i in range(1_000):  # warm-up
        engine.respond(INPUTS[i % len(INPUTS)], session)
    session.reset()

    latencies: list[int] = []
    import time

    start = time.perf_counter()
    for i in range(turns):
        res = engine.respond(INPUTS[i % len(INPUTS)], session)
        assert res.reply is not None or res.escalate
        latencies.append(res.latency_us)
    elapsed = time.perf_counter() - start

    latencies.sort()
    p50 = latencies[len(latencies) // 2]
    print(f"turns:        {turns}")
    print(f"elapsed:      {elapsed * 1000:.1f} ms")
    print(f"QPS:          {turns / elapsed:,.0f}")
    print(f"p50 latency:  {p50} us")
    print(f"mean latency: {statistics.mean(latencies):.1f} us")


if __name__ == "__main__":
    main()
