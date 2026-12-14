#!/usr/bin/env python3
"""Release-scale benchmark: SpiderLily vs PyBot (Phase 3.5).

Builds spiderlily-cli --release, converts a 1,000-rule slice and the full
PyBot knowledge base with tools/convert_pybot.py, then measures on this
machine:
  * cold startup (load pack / import bot + answer 1 prompt),
  * peak RSS (via /usr/bin/time -v when present, else /proc/<pid> VmHWM
    polling — documented in the report),
  * per-turn latency p50/p95/p99 (SpiderLily: release --eval `latency_us`;
    PyBot: timed turns in one warm piped process),
  * SpiderLily --eval accuracy / false-positive / abstention rates on the
    generated bench evals.

Writes bench/results.json (raw measurements) and BENCHMARK.md (summary
table + bottleneck flags). This script does not modify spiderlily-core.
"""

import argparse
import json
import os
import platform
import statistics
import subprocess
import sys
import threading
import time
from pathlib import Path

SPIDERLILY_ROOT = Path(__file__).resolve().parents[1]
PYBOT_ROOT = Path(__file__).resolve().parents[2] / "pybot"
GNU_TIME = Path("/usr/bin/time")


def log(msg):
    print(f"[benchmark] {msg}", file=sys.stderr, flush=True)


def percentile(sorted_values, p):
    if not sorted_values:
        return 0
    # nearest-rank
    import math
    rank = max(1, math.ceil(p / 100.0 * len(sorted_values)))
    return sorted_values[min(rank, len(sorted_values)) - 1]


def run_converter(limit, out_path, evals_path):
    cmd = [sys.executable, str(SPIDERLILY_ROOT / "tools" / "convert_pybot.py"),
           "--out", str(out_path), "--evals-out", str(evals_path)]
    if limit is not None:
        cmd += ["--limit", str(limit)]
    log(f"converting (limit={limit}) -> {out_path}")
    done = subprocess.run(cmd, cwd=SPIDERLILY_ROOT, capture_output=True, text=True)
    if done.returncode != 0:
        raise RuntimeError(f"converter failed:\n{done.stderr[-2000:]}")
    return json.loads(done.stdout)


def _read_peak_kb(pid):
    try:
        with open(f"/proc/{pid}/status") as fh:
            for line in fh:
                if line.startswith("VmHWM:"):
                    return int(line.split()[1])
    except (OSError, ValueError, IndexError):
        pass
    return 0


def run_once(argv, input_text, cwd, timeout=300):
    """Run once; return (elapsed_ms, peak_rss_mb, returncode, stdout, stderr)."""
    started = time.perf_counter()
    if GNU_TIME.exists():
        done = subprocess.run([str(GNU_TIME), "-v", *argv], input=input_text,
                              capture_output=True, text=True, cwd=cwd, timeout=timeout)
        elapsed_ms = (time.perf_counter() - started) * 1000
        rss_mb = None
        for line in done.stderr.splitlines():
            if "Maximum resident set size" in line:
                rss_mb = int(line.split()[-1]) / 1024.0
        return elapsed_ms, rss_mb, done.returncode, done.stdout, done.stderr
    # Fallback: poll the child's peak RSS (VmHWM) from /proc.
    proc = subprocess.Popen(argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                            stderr=subprocess.PIPE, text=True, cwd=cwd)
    peak = [0]
    stop = threading.Event()

    def poll():
        while not stop.is_set():
            peak[0] = max(peak[0], _read_peak_kb(proc.pid))
            time.sleep(0.002)

    thread = threading.Thread(target=poll, daemon=True)
    thread.start()
    try:
        stdout, stderr = proc.communicate(input=input_text, timeout=timeout)
    finally:
        stop.set()
        thread.join(timeout=2)
    elapsed_ms = (time.perf_counter() - started) * 1000
    return elapsed_ms, peak[0] / 1024.0, proc.returncode, stdout, stderr


def measure_startup(label, argv, input_text, cwd, repeats):
    runs = []
    for _ in range(repeats):
        elapsed_ms, rss_mb, code, _out, _err = run_once(argv, input_text, cwd)
        runs.append({"ms": elapsed_ms, "rss_mb": rss_mb, "returncode": code})
        log(f"{label} startup run: {elapsed_ms:.1f} ms, RSS {rss_mb:.1f} MB (rc={code})")
    return {
        "median_ms": statistics.median(r["ms"] for r in runs),
        "max_ms": max(r["ms"] for r in runs),
        "median_rss_mb": statistics.median(r["rss_mb"] for r in runs if r["rss_mb"] is not None),
        "max_rss_mb": max(r["rss_mb"] for r in runs if r["rss_mb"] is not None),
        "runs": runs,
        "returncodes": [r["returncode"] for r in runs],
    }


def rust_eval(binary, pack, evals):
    done = subprocess.run([str(binary), "--rules", str(pack), "--eval", str(evals)],
                          capture_output=True, text=True, cwd=SPIDERLILY_ROOT, timeout=600)
    if done.returncode != 0:
        raise RuntimeError(f"spiderlily --eval failed:\n{done.stderr[-2000:]}")
    return json.loads(done.stdout)


def pybot_latencies(queries):
    proc = subprocess.Popen([sys.executable, "-m", "pybot"], cwd=PYBOT_ROOT,
                            stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                            text=True, bufsize=1)
    latencies = []
    try:
        proc.stdin.write("hello\n")
        proc.stdin.flush()
        proc.stdout.readline()  # warmup (also pays any lazy import cost)
        for query in queries:
            if proc.poll() is not None:
                break
            t0 = time.perf_counter()
            proc.stdin.write(query.replace("\n", " ") + "\n")
            proc.stdin.flush()
            line = proc.stdout.readline()
            if not line:
                break
            latencies.append((time.perf_counter() - t0) * 1e6)
    finally:
        try:
            if proc.stdin:
                proc.stdin.close()
        except BrokenPipeError:
            pass
        try:
            proc.wait(timeout=15)
        except subprocess.TimeoutExpired:
            proc.kill()
    latencies.sort()
    return latencies


def fmt(v, digits=1):
    return "n/a" if v is None else f"{v:.{digits}f}"


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--workdir", default=str(SPIDERLILY_ROOT / "bench"))
    parser.add_argument("--report", default=str(SPIDERLILY_ROOT / "BENCHMARK.md"))
    parser.add_argument("--startup-repeats", type=int, default=3)
    parser.add_argument("--pybot-turns", type=int, default=30)
    parser.add_argument("--skip-build", action="store_true")
    args = parser.parse_args()

    work = Path(args.workdir)
    work.mkdir(parents=True, exist_ok=True)
    report_path = Path(args.report)
    rss_method = "GNU /usr/bin/time -v (Maximum resident set size)" if GNU_TIME.exists() \
        else "/proc/<pid>/status VmHWM polling (2 ms) — /usr/bin/time not present on this machine"

    if not args.skip_build:
        log("building spiderlily-cli --release ...")
        t0 = time.time()
        subprocess.run(["cargo", "build", "--release", "-p", "spiderlily-cli"],
                       cwd=SPIDERLILY_ROOT, check=True, capture_output=True, text=True)
        log(f"release build took {time.time() - t0:.1f}s")
    binary = SPIDERLILY_ROOT / "target" / "release" / "spiderlily"
    if not binary.exists():
        raise RuntimeError(f"release binary missing: {binary}")

    pack1k = work / "pack-1000.json"
    evals1k = work / "evals-1000.jsonl"
    pack_full = work / "pack-full.json"
    evals_full = work / "bench_evals.jsonl"
    conv1k = run_converter(1000, pack1k, evals1k)
    conv_full = run_converter(None, pack_full, evals_full)

    # --- cold startup + peak RSS -------------------------------------------
    log("measuring cold startup ...")
    pybot_start = measure_startup(
        "pybot", [sys.executable, "-m", "pybot", "-p", "hello"], "", PYBOT_ROOT, args.startup_repeats)
    rust1k_start = measure_startup(
        "rust-1k", [str(binary), "--rules", str(pack1k)], "hello\n", SPIDERLILY_ROOT, args.startup_repeats)
    rust_full_start = measure_startup(
        "rust-full", [str(binary), "--rules", str(pack_full)], "hello\n", SPIDERLILY_ROOT, args.startup_repeats)

    # --- SpiderLily eval metrics + latencies (release) -------------------------
    log("running spiderlily --eval (1k and full) ...")
    eval1k = rust_eval(binary, pack1k, evals1k)
    eval_full = rust_eval(binary, pack_full, evals_full)

    # --- PyBot per-turn latencies (warm piped process, sampled turns) -------
    queries = []
    for line in evals_full.read_text(encoding="utf-8").splitlines():
        if not line.strip():
            continue
        case = json.loads(line)
        if "input" in case:
            queries.append(case["input"])
        for turn in case.get("turns", []):
            queries.append(turn["input"])
    log(f"measuring {args.pybot_turns} pybot turns (piped, warm) ...")
    py_lat = pybot_latencies(queries[: args.pybot_turns])

    knowledge_bytes = sum(p.stat().st_size for p in (PYBOT_ROOT / "bot" / "knowledge").glob("*.py"))
    results = {
        "environment": {
            "platform": platform.platform(),
            "python": sys.version.split()[0],
            "rustc": subprocess.run(["rustc", "--version"], capture_output=True, text=True).stdout.strip(),
            "rss_method": rss_method,
        },
        "converter_1k": conv1k,
        "converter_full": conv_full,
        "startup": {"pybot": pybot_start, "rust_1k": rust1k_start, "rust_full": rust_full_start},
        "rust_eval_1k": eval1k,
        "rust_eval_full": eval_full,
        "pybot_turn_latency_us": {
            "n": len(py_lat),
            "p50": percentile(py_lat, 50),
            "p95": percentile(py_lat, 95),
            "p99": percentile(py_lat, 99),
        },
        "counts": {
            "rust_1k_rules": conv1k["rules_written"],
            "rust_full_rules": conv_full["rules_written"],
            "rust_1k_pack_mb": pack1k.stat().st_size / 1_000_000,
            "rust_full_pack_mb": pack_full.stat().st_size / 1_000_000,
            "pybot_knowledge_mb": knowledge_bytes / 1_000_000,
        },
    }
    (work / "results.json").write_text(json.dumps(results, indent=2), encoding="utf-8")

    full_ms = rust_full_start["median_ms"]
    full_p99 = eval_full.get("p99_latency_us", 0)
    flags = []
    if full_ms > 500:
        flags.append(
            f"- **Cold startup (full pack) = {full_ms:.0f} ms exceeds the 500 ms threshold.** "
            "Prime suspects to profile first: JSON parse of the multi-MB pack, aho-corasick "
            "automaton construction over all phrases, and per-rule RegexSet/Regex compilation "
            "at load (in that order).")
    if full_p99 > 1000:
        flags.append(
            f"- **p99 per-turn latency (full pack) = {full_p99} µs exceeds the 1000 µs threshold.** "
            "Prime suspects: the normalizer's typo scan iterating the full trigger vocabulary "
            "for every non-vocabulary token, and the linear per-rule keyword/regex iteration "
            "over every rule on every turn.")
    if not flags:
        flags.append("- SpiderLily full-pack startup and p99 latency are both within the Phase 3.5 thresholds "
                     "(≤500 ms startup, ≤1000 µs p99) on this machine.")

    def lat_row(label):
        return (f"| {label} latency p50 | {fmt(percentile(py_lat, 50), 0)} µs "
                f"({fmt(percentile(py_lat, 50) / 1000 if py_lat else None, 2)} ms, n={len(py_lat)}) "
                f"| {eval1k.get('p50_latency_us')} µs | {eval_full.get('p50_latency_us')} µs |")

    lines = [
        "# Phase 3.6 Benchmark — SpiderLily (release) vs PyBot",
        "",
        f"Generated by `tools/benchmark.py` on {platform.node()} "
        f"({platform.platform()}); Python {sys.version.split()[0]}; "
        f"{subprocess.run(['rustc', '--version'], capture_output=True, text=True).stdout.strip()}.",
        f"RSS method: {rss_method}. Startup = median of {args.startup_repeats} cold runs "
        "(load pack / import `bot/` + answer one `hello` prompt). PyBot per-turn = "
        f"warm piped process, first {args.pybot_turns} bench queries. SpiderLily per-turn = "
        "release `--eval` internal `latency_us`. Raw data: `bench/results.json`.",
        "",
        "| Metric | PyBot (`python -m pybot`) | SpiderLily 1k rules | SpiderLily full pack |",
        "|---|---:|---:|---:|",
        f"| Rules / pack size | `bot/knowledge/` {results['counts']['pybot_knowledge_mb']:.1f} MB (Python source) | "
        f"{conv1k['rules_written']} rules, {results['counts']['rust_1k_pack_mb']:.2f} MB | "
        f"{conv_full['rules_written']} rules, {results['counts']['rust_full_pack_mb']:.2f} MB |",
        f"| Cold startup (median) | {fmt(pybot_start['median_ms'], 0)} ms | {fmt(rust1k_start['median_ms'], 0)} ms | {fmt(full_ms, 0)} ms |",
        f"| Peak RSS (median) | {fmt(pybot_start['median_rss_mb'])} MB | {fmt(rust1k_start['median_rss_mb'])} MB | {fmt(rust_full_start['median_rss_mb'])} MB |",
        lat_row("Per-turn"),
        f"| Per-turn latency p95 | {fmt(percentile(py_lat, 95), 0)} µs | {eval1k.get('p95_latency_us')} µs | {eval_full.get('p95_latency_us')} µs |",
        f"| Per-turn latency p99 | {fmt(percentile(py_lat, 99), 0)} µs | {eval1k.get('p99_latency_us')} µs | {eval_full.get('p99_latency_us')} µs |",
        f"| Eval accuracy | n/a (not scored on converted expectations) | {eval1k.get('accuracy')} | {eval_full.get('accuracy')} |",
        f"| Eval false-positive rate | n/a | {eval1k.get('false_positive_rate')} | {eval_full.get('false_positive_rate')} |",
        f"| Eval abstention rate | n/a | {eval1k.get('abstention_rate')} | {eval_full.get('abstention_rate')} |",
        "",
        "## Conversion summary (full pack)",
        "",
        f"- Knowledge files parsed: {conv_full['files_parsed']}/{conv_full['files_seen']}; "
        f"entry records found: {conv_full['entries_found']}; rules written: {conv_full['rules_written']} "
        f"(skipped: {conv_full['skipped']}, reasons: {conv_full['skip_reasons']}; "
        f"duplicate ids adjusted: {conv_full['dedup_adjusted']}).",
        f"- Unsupported PyBot features dropped in conversion (counts): {conv_full['unsupported_features']}.",
        f"- Evaluator unresolved items (full): {conv_full['evaluator']}.",
        "",
        "## Bottleneck flags",
        "",
        *flags,
        "",
        "_Per instructions, `spiderlily-core` was not refactored in this phase; "
        "optimizations follow once the bottleneck above is approved._",
        "",
    ]
    report_path.write_text("\n".join(lines), encoding="utf-8")
    log(f"wrote {report_path} and {work / 'results.json'}")
    print("\n".join(lines))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
