//! SpiderLily CLI.
//!
//! Interactive TUI (default on a TTY):
//!   `spiderlily [--rules <pack.json|.lily>] [-v] [--seed <u64>] [--threshold <f32>]`
//!   `lily` is the same binary under the product name (built-in default pack).
//!   Commands: `/help`, `/reset`, `/slots`, `/rules [filter]`,
//!   `/threshold <0.0-1.0>`, `/load <path.json|.lily>`, `/exit`.
//!
//! Compiled packs:
//!   `lily compile <pack.json> [-o <out.lily>]` writes the pre-indexed binary
//!   format; `--rules` and the TUI `/load` accept JSON or `.lily`.
//!
//! Escalated turns can be forwarded to an upstream server with
//! `--upstream-url` (env `SPIDERLILY_UPSTREAM_URL`).
//!
//! Plain line REPL (pipes or `--plain`):
//!   Commands: `/reset` clears session memory, `/exit` quits.
//!
//! Single-shot:
//!   `spiderlily -p "your message"` (prints one reply, then exits)
//!
//! Batch evaluation:
//!   `spiderlily --rules <pack.json> --eval <evals.jsonl>`
//!   Prints one JSON object with accuracy, false-positive rate, abstention
//!   rate, p50/p99 `latency_us`, and the top failing cases. Exit code 0 on a
//!   successful evaluation (inspect `accuracy` for pass/fail), 1 on
//!   load/parse errors, 2 on bad arguments.

use std::io::{BufRead, IsTerminal, Write};
use std::path::Path;
use std::process::ExitCode;

use spiderlily_core::{Engine, SessionMemory};
use serde::{Deserialize, Serialize};

mod tui;
mod cloud;

/// Built-in default rule pack: `examples/domain-support-50.json` at build time.
const DEFAULT_PACK_JSON: &str = include_str!("../../../examples/domain-support-50.json");
const DEFAULT_PACK_LABEL: &str = "domain-support-50 (built-in)";

const USAGE: &str = "\
Usage:
  spiderlily [--rules <pack.json|.lily>] [-v|--verbose] [--seed <u64>] [--threshold <f32>] [--plain]
  spiderlily -p|--prompt <TEXT> [--rules <pack.json|.lily>] [-v]
  spiderlily --rules <pack.json|.lily> --eval <evals.jsonl>
  spiderlily --rules <pack.json|.lily> --eval <evals.jsonl> --bench-qps [N]
  lily                                   same as spiderlily (built-in default pack)
  lily compile <pack.json> [-o <out.lily>]

Hosted server (spiderlily-server) cloud commands:
  lily login --url <https://...> --key <sl_live_...>
  lily deploy <pack.json|.lily>
  lily stats

Options:
  --rules <pack>         Rule pack: JSON (see schemas/rule_schema.json) or a
                         compiled `.lily` file (see `lily compile`).
                         Omit to use the built-in default pack.
  --upstream-url <url>   Forward escalated turns to this server's
                         `/v1/chat/completions` (env: SPIDERLILY_UPSTREAM_URL).
                         Applies to `-p`, `--plain`, and the TUI.
  --upstream-key <key>   Bearer key for the upstream (env: SPIDERLILY_UPSTREAM_KEY).
  -p, --prompt <TEXT>    Single-shot non-TUI query: print one reply and exit
  --plain                Force the line-based REPL instead of the TUI
  --eval <evals.jsonl>   Batch-evaluate JSONL cases instead of the REPL
  --bench-qps [N]        In-process single-thread QPS benchmark over the eval
                         queries (warmup 1000 turns, then N measured turns,
                         default 50000); prints JSON metrics. Requires --eval.
  -v, --verbose          Print rule_id, confidence, escalate, latency_us per turn
                         (line REPL and single-shot modes; the TUI always shows it)
  --seed <u64>           Deterministic response-selection seed
  --threshold <f32>      Abstention threshold, 0.0..=1.0 (default 0.35)
  -h, --help             Show this help

REPL commands: /reset (clear session memory), /exit (quit), /help";

#[derive(Debug, Clone, PartialEq)]
struct Config {
    rules: Option<String>,
    eval: Option<String>,
    verbose: bool,
    seed: Option<u64>,
    threshold: Option<f32>,
    bench_qps: Option<u64>,
    prompt: Option<String>,
    plain: bool,
    upstream_url: Option<String>,
    upstream_key: Option<String>,
}

/// `Ok(None)` means help was requested.
fn parse_args(args: &[String]) -> Result<Option<Config>, String> {
    let mut cfg = Config { rules: None, eval: None, verbose: false, seed: None, threshold: None, bench_qps: None, prompt: None, plain: false, upstream_url: None, upstream_key: None };
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let (flag, inline_val): (String, Option<String>) = match arg.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f.to_string(), Some(v.to_string())),
            _ => (arg.clone(), None),
        };
        macro_rules! value {
            ($name:expr) => {
                match &inline_val {
                    Some(v) => v.clone(),
                    None => it
                        .next()
                        .cloned()
                        .ok_or_else(|| format!("missing value for {}", $name))?,
                }
            };
        }
        match flag.as_str() {
            "-h" | "--help" => return Ok(None),
            "-v" | "--verbose" => cfg.verbose = true,
            "--plain" => cfg.plain = true,
            "-p" | "--prompt" => cfg.prompt = Some(value!("--prompt")),
            "--rules" => cfg.rules = Some(value!("--rules")),
            "--eval" => cfg.eval = Some(value!("--eval")),
            "--upstream-url" => cfg.upstream_url = Some(value!("--upstream-url")),
            "--upstream-key" => cfg.upstream_key = Some(value!("--upstream-key")),
            "--seed" => {
                let v = value!("--seed");
                cfg.seed = Some(v.parse::<u64>().map_err(|_| format!("--seed expects a u64, got {v:?}"))?);
            }
            "--bench-qps" => {
                if let Some(v) = &inline_val {
                    cfg.bench_qps = Some(
                        v.parse::<u64>()
                            .map_err(|_| format!("--bench-qps expects a u64 count, got {v:?}"))?,
                    );
                } else {
                    // Optional value: consume the next arg only if it parses as u64.
                    let next_val = it.clone().next().cloned();
                    match next_val.as_deref().and_then(|s| s.parse::<u64>().ok()) {
                        Some(n) => {
                            it.next();
                            cfg.bench_qps = Some(n);
                        }
                        None => cfg.bench_qps = Some(50_000),
                    }
                }
            }
            "--threshold" => {
                let v = value!("--threshold");
                let t: f32 = v.parse().map_err(|_| format!("--threshold expects a number, got {v:?}"))?;
                if !t.is_finite() || !(0.0..=1.0).contains(&t) {
                    return Err(format!("--threshold must be within 0.0..=1.0, got {t}"));
                }
                cfg.threshold = Some(t);
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    // Flags win; env is the fallback so scripts can set a default upstream.
    if cfg.upstream_url.is_none() {
        cfg.upstream_url = std::env::var("SPIDERLILY_UPSTREAM_URL")
            .or_else(|_| std::env::var("LILY_UPSTREAM_URL"))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
    }
    if cfg.upstream_key.is_none() {
        cfg.upstream_key = std::env::var("SPIDERLILY_UPSTREAM_KEY")
            .or_else(|_| std::env::var("LILY_UPSTREAM_KEY"))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
    }
    Ok(Some(cfg))
}

/// Loaded pack plus where it came from (for the TUI header/status bar).
struct LoadedPack {
    engine: Engine,
    label: String,
    /// Filesystem path the pack was loaded from, if any. `None` means the
    /// built-in default pack. The TUI uses it for `/load` context only; the
    /// live engine is the source of truth (JSON text is not retained, so
    /// compiled `.lily` packs reload through [`Engine::from_file`]).
    source: Option<String>,
    load_ms: f64,
}

fn load_engine(cfg: &Config) -> Result<LoadedPack, String> {
    let started = std::time::Instant::now();
    let (label, source, engine) = match &cfg.rules {
        Some(path) => {
            let engine = Engine::from_file(Path::new(path))
                .map_err(|e| format!("cannot load rules {path}: {e}"))?;
            (path.clone(), Some(path.clone()), engine)
        }
        None => (
            DEFAULT_PACK_LABEL.to_string(),
            None,
            Engine::from_pack_json(DEFAULT_PACK_JSON)
                .map_err(|e| format!("cannot load rules {DEFAULT_PACK_LABEL}: {e}"))?,
        ),
    };
    let load_ms = started.elapsed().as_secs_f64() * 1000.0;
    let mut engine = engine;
    if let Some(t) = cfg.threshold {
        engine = engine.with_threshold(t);
    }
    if cfg.seed.is_some() {
        engine = engine.with_seed(cfg.seed);
    }
    Ok(LoadedPack { engine, label, source, load_ms })
}

/// `lily compile <pack.json> [-o <out.lily>]`: validate a pack and write the
/// compiled `.lily` binary. Returns `None` when `args` is not a compile
/// invocation (caller falls through to flag parsing).
fn dispatch_compile(args: &[String]) -> Option<ExitCode> {
    let (cmd, rest) = args.split_first()?;
    if *cmd != "compile" {
        return None;
    }
    Some(ExitCode::from(cmd_compile(rest) as u8))
}

fn cmd_compile(rest: &[String]) -> i32 {
    let mut input: Option<String> = None;
    let mut output: Option<String> = None;
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "-h" | "--help" => {
                println!("Usage: lily compile <pack.json> [-o <out.lily>]");
                return 0;
            }
            "-o" | "--output" => {
                i += 1;
                match rest.get(i) {
                    Some(v) => output = Some(v.clone()),
                    None => {
                        eprintln!("error: missing value for -o");
                        return 2;
                    }
                }
            }
            other if other.starts_with('-') => {
                eprintln!("error: unknown argument for compile: {other}");
                return 2;
            }
            other => {
                if input.is_some() {
                    eprintln!("error: `lily compile` takes exactly one input pack");
                    return 2;
                }
                input = Some(other.to_string());
            }
        }
        i += 1;
    }
    let input = match input {
        Some(p) => p,
        None => {
            eprintln!("error: usage: lily compile <pack.json> [-o <out.lily>]");
            return 2;
        }
    };
    let output = match output {
        Some(o) => o,
        None => {
            let p = Path::new(&input);
            match p.extension().and_then(|e| e.to_str()) {
                Some(ext) if !ext.eq_ignore_ascii_case("lily") => {
                    p.with_extension("lily").to_string_lossy().into_owned()
                }
                _ => {
                    eprintln!("error: refusing to overwrite {input}: pass -o <out.lily> explicitly");
                    return 2;
                }
            }
        }
    };
    let engine = match Engine::from_file(Path::new(&input)) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("error: cannot load pack {input}: {e}");
            return 1;
        }
    };
    let bytes = match engine.to_lily_bytes() {
        Ok(b) => b,
        Err(e) => {
            eprintln!("error: cannot compile pack: {e}");
            return 1;
        }
    };
    if let Some(parent) = Path::new(&output).parent() {
        if !parent.as_os_str().is_empty() {
            if let Err(e) = std::fs::create_dir_all(parent) {
                eprintln!("error: cannot create {}: {e}", parent.display());
                return 1;
            }
        }
    }
    if let Err(e) = std::fs::write(&output, &bytes) {
        eprintln!("error: cannot write {output}: {e}");
        return 1;
    }
    println!(
        "compiled {} rule(s): {input} -> {output} ({} bytes)",
        engine.rule_count(),
        bytes.len()
    );
    0
}

fn run_prompt(
    engine: &Engine,
    input: &str,
    verbose: bool,
    upstream_url: Option<&str>,
    upstream_key: Option<&str>,
) -> i32 {
    let mut session = SessionMemory::new();
    let resp = engine.respond(&mut session, input);
    match &resp.reply {
        Some(reply) => println!("{reply}"),
        None => {
            // Escalated locally: try the upstream before giving up.
            match forward_if_configured(upstream_url, upstream_key, input) {
                Some(Ok(reply)) => println!("{reply}"),
                Some(Err(e)) => {
                    eprintln!("warning: upstream forward failed: {e}");
                    println!("(escalated: no confident rule matched)");
                }
                None => println!("(escalated: no confident rule matched)"),
            }
        }
    }
    if verbose {
        println!(
            "[rule_id={} confidence={:.3} escalate={} latency_us={}]",
            resp.rule_id.as_deref().unwrap_or("-"),
            resp.confidence,
            resp.escalate,
            resp.latency_us
        );
    }
    0
}

/// Forward one escalated turn when an upstream is configured.
/// Returns `None` when no upstream URL is set (caller keeps the local
/// escalation path).
fn forward_if_configured(
    upstream_url: Option<&str>,
    upstream_key: Option<&str>,
    input: &str,
) -> Option<Result<String, String>> {
    let url = upstream_url.filter(|u| !u.trim().is_empty())?;
    Some(cloud::forward_chat_blocking(url, upstream_key, input))
}

fn repl(
    engine: Engine,
    verbose: bool,
    upstream_url: Option<String>,
    upstream_key: Option<String>,
) -> i32 {
    let mut session = SessionMemory::new();
    let stdin = std::io::stdin();
    let mut reader = stdin.lock();
    loop {
        print!("you> ");
        let _ = std::io::stdout().flush();
        let mut line = String::new();
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => break, // EOF
            Ok(_) => {}
        }
        let input = line.trim();
        match input {
            "" => continue,
            "/exit" | "/quit" => break,
            "/reset" => {
                session = SessionMemory::new();
                println!("session reset");
                continue;
            }
            "/help" => {
                println!("Commands: /reset clears session memory, /exit quits, /help shows this text.");
                continue;
            }
            _ => {}
        }
        let resp = engine.respond(&mut session, input);
        match &resp.reply {
            Some(reply) => println!("bot> {reply}"),
            None => match forward_if_configured(upstream_url.as_deref(), upstream_key.as_deref(), input) {
                Some(Ok(reply)) => println!("bot> {reply}"),
                Some(Err(e)) => {
                    eprintln!("warning: upstream forward failed: {e}");
                    println!("bot> (escalated: no confident rule matched)");
                }
                None => println!("bot> (escalated: no confident rule matched)"),
            },
        }
        if verbose {
            println!(
                "[rule_id={} confidence={:.3} escalate={} latency_us={}]",
                resp.rule_id.as_deref().unwrap_or("-"),
                resp.confidence,
                resp.escalate,
                resp.latency_us
            );
        }
    }
    0
}

// ---------------------------------------------------------------------------
// Batch evaluation
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
struct EvalTurn {
    input: String,
    #[serde(default)]
    expect_rule: Option<String>,
    #[serde(default)]
    expect_escalate: Option<bool>,
    #[serde(default)]
    expect_reply: Option<String>,
    #[serde(default)]
    expect_reply_contains: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct EvalCase {
    #[serde(default)]
    id: Option<String>,
    // Single-turn shorthand (case-level input + expectations).
    #[serde(default)]
    input: Option<String>,
    #[serde(default)]
    expect_rule: Option<String>,
    #[serde(default)]
    expect_escalate: Option<bool>,
    #[serde(default)]
    expect_reply: Option<String>,
    #[serde(default)]
    expect_reply_contains: Option<String>,
    #[serde(default)]
    turns: Option<Vec<EvalTurn>>,
}

impl EvalCase {
    fn turns(&self) -> Vec<EvalTurn> {
        let mut out = Vec::new();
        if let Some(input) = &self.input {
            out.push(EvalTurn {
                input: input.clone(),
                expect_rule: self.expect_rule.clone(),
                expect_escalate: self.expect_escalate,
                expect_reply: self.expect_reply.clone(),
                expect_reply_contains: self.expect_reply_contains.clone(),
            });
        }
        if let Some(turns) = &self.turns {
            out.extend(turns.iter().cloned());
        }
        out
    }
}

#[derive(Debug, Serialize)]
struct FailingCase {
    id: String,
    turn_index: usize,
    input: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    expect_rule: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    actual_rule_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    expect_escalate: Option<bool>,
    actual_escalate: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    expect_reply: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    expect_reply_contains: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    actual_reply: Option<String>,
}

#[derive(Debug, Serialize)]
struct EvalReport {
    accuracy: f64,
    false_positive_rate: f64,
    false_positives: usize,
    wrong_rule_hits: usize,
    abstention_rate: f64,
    p50_latency_us: u128,
    p95_latency_us: u128,
    p99_latency_us: u128,
    top_failing_cases: Vec<FailingCase>,
    total_cases: usize,
    total_turns: usize,
    passed_cases: usize,
    passed_turns: usize,
}

/// Nearest-rank percentile over ascending-sorted latencies.
fn percentile(sorted: &[u128], p: f64) -> u128 {
    if sorted.is_empty() {
        return 0;
    }
    let rank = ((p / 100.0) * sorted.len() as f64).ceil() as usize;
    sorted[rank.clamp(1, sorted.len()) - 1]
}

fn turn_passes(turn: &EvalTurn, resp: &spiderlily_core::Response) -> bool {
    if let Some(expected) = &turn.expect_rule {
        if resp.rule_id.as_deref() != Some(expected.as_str()) {
            return false;
        }
    }
    if let Some(expected) = turn.expect_escalate {
        if resp.escalate != expected {
            return false;
        }
    }
    if let Some(expected) = &turn.expect_reply {
        if resp.reply.as_deref() != Some(expected.as_str()) {
            return false;
        }
    }
    if let Some(needle) = &turn.expect_reply_contains {
        if !resp.reply.as_deref().is_some_and(|r| r.contains(needle.as_str())) {
            return false;
        }
    }
    true
}

/// A false positive is a turn the engine *answered* but should not have:
/// either a bait turn (`expect_escalate: true`) that got an answer, or a
/// rule-expecting turn that got a different rule. Abstaining on a turn that
/// expected a rule is a miss, not a false positive.
fn is_false_positive(turn: &EvalTurn, resp: &spiderlily_core::Response) -> bool {
    if resp.escalate {
        return false;
    }
    if turn.expect_escalate == Some(true) {
        return true;
    }
    turn.expect_rule
        .as_deref()
        .is_some_and(|expected| resp.rule_id.as_deref() != Some(expected))
}

fn run_eval(engine: &Engine, path: &str) -> Result<EvalReport, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read evals {path}: {e}"))?;
    let mut report = EvalReport {
        accuracy: 0.0,
        false_positive_rate: 0.0,
        false_positives: 0,
        wrong_rule_hits: 0,
        abstention_rate: 0.0,
        p50_latency_us: 0,
        p95_latency_us: 0,
        p99_latency_us: 0,
        top_failing_cases: Vec::new(),
        total_cases: 0,
        total_turns: 0,
        passed_cases: 0,
        passed_turns: 0,
    };
    let mut latencies: Vec<u128> = Vec::new();
    let mut escalated_turns = 0usize;
    let mut false_positives = 0usize;
    let mut wrong_rule_hits = 0usize;
    let mut failures: Vec<FailingCase> = Vec::new();

    for (lineno, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let case: EvalCase = serde_json::from_str(line)
            .map_err(|e| format!("{path}:{}: invalid eval case: {e}", lineno + 1))?;
        let id = case.id.clone().unwrap_or_else(|| format!("case-{}", lineno + 1));
        let turns = case.turns();
        report.total_cases += 1;
        let mut session = SessionMemory::new(); // reset per case
        let mut case_passed = true;
        for (turn_index, turn) in turns.iter().enumerate() {
            let resp = engine.respond(&mut session, &turn.input);
            report.total_turns += 1;
            latencies.push(resp.latency_us);
            if resp.escalate {
                escalated_turns += 1;
            }
            if is_false_positive(turn, &resp) {
                false_positives += 1;
            }
            if !resp.escalate
                && turn
                    .expect_rule
                    .as_deref()
                    .is_some_and(|expected| resp.rule_id.as_deref() != Some(expected))
            {
                wrong_rule_hits += 1;
            }
            if turn_passes(turn, &resp) {
                report.passed_turns += 1;
            } else {
                case_passed = false;
                failures.push(FailingCase {
                    id: id.clone(),
                    turn_index,
                    input: turn.input.clone(),
                    expect_rule: turn.expect_rule.clone(),
                    actual_rule_id: resp.rule_id.clone(),
                    expect_escalate: turn.expect_escalate,
                    actual_escalate: resp.escalate,
                    expect_reply: turn.expect_reply.clone(),
                    expect_reply_contains: turn.expect_reply_contains.clone(),
                    actual_reply: resp.reply.clone(),
                });
            }
        }
        if case_passed {
            report.passed_cases += 1;
        }
    }

    latencies.sort_unstable();
    let total = report.total_turns as f64;
    report.accuracy = if report.total_turns == 0 { 0.0 } else { report.passed_turns as f64 / total };
    report.false_positive_rate = if report.total_turns == 0 {
        0.0
    } else {
        false_positives as f64 / total
    };
    report.false_positives = false_positives;
    report.wrong_rule_hits = wrong_rule_hits;
    report.abstention_rate = if report.total_turns == 0 { 0.0 } else { escalated_turns as f64 / total };
    report.p50_latency_us = percentile(&latencies, 50.0);
    report.p95_latency_us = percentile(&latencies, 95.0);
    report.p99_latency_us = percentile(&latencies, 99.0);
    failures.truncate(5);
    report.top_failing_cases = failures;
    Ok(report)
}

#[derive(Debug, Serialize)]
struct BenchReport {
    total_turns: u64,
    elapsed_ms: f64,
    qps: f64,
    p50_us: u128,
    p95_us: u128,
    p99_us: u128,
}

/// In-process single-thread throughput: warm up 1,000 turns, then run
/// `measured` turns cycling through eval cases (session reset per case,
/// exactly as in --eval), with no printing in the hot loop.
fn run_bench_qps(engine: &Engine, path: &str, measured: u64) -> Result<BenchReport, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read evals {path}: {e}"))?;
    let mut cases: Vec<Vec<EvalTurn>> = Vec::new();
    for (lineno, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let case: EvalCase = serde_json::from_str(line)
            .map_err(|e| format!("{path}:{}: invalid eval case: {e}", lineno + 1))?;
        let turns = case.turns();
        if !turns.is_empty() {
            cases.push(turns);
        }
    }
    if cases.is_empty() {
        return Err(format!("{path}: no eval cases found"));
    }

    let run_turns = |count: u64, latencies: Option<&mut Vec<u128>>| {
        let mut latencies = latencies;
        let mut done: u64 = 0;
        let mut case_idx = 0usize;
        while done < count {
            let turns = &cases[case_idx % cases.len()];
            case_idx += 1;
            let mut session = SessionMemory::new();
            for turn in turns {
                if done >= count {
                    break;
                }
                let resp = engine.respond(&mut session, &turn.input);
                std::hint::black_box(&resp);
                if let Some(lats) = latencies.as_deref_mut() {
                    lats.push(resp.latency_us);
                }
                done += 1;
            }
        }
    };

    run_turns(1_000, None); // warm-up (JIT-free, but warms caches/allocators)
    let mut latencies: Vec<u128> = Vec::with_capacity(measured as usize);
    let started = std::time::Instant::now();
    run_turns(measured, Some(&mut latencies));
    let elapsed = started.elapsed();
    latencies.sort_unstable();
    Ok(BenchReport {
        total_turns: measured,
        elapsed_ms: elapsed.as_secs_f64() * 1000.0,
        qps: measured as f64 / elapsed.as_secs_f64(),
        p50_us: percentile(&latencies, 50.0),
        p95_us: percentile(&latencies, 95.0),
        p99_us: percentile(&latencies, 99.0),
    })
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Local subcommands bypass flag parsing entirely.
    if let Some(code) = dispatch_compile(&args) {
        return code;
    }
    // Cloud subcommands bypass flag parsing entirely.
    if let Some(code) = cloud::dispatch(&args) {
        return ExitCode::from(code as u8);
    }
    let cfg = match parse_args(&args) {
        Ok(Some(cfg)) => cfg,
        Ok(None) => {
            println!("{USAGE}");
            return ExitCode::from(0);
        }
        Err(msg) => {
            eprintln!("error: {msg}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let loaded = match load_engine(&cfg) {
        Ok(pack) => pack,
        Err(msg) => {
            eprintln!("error: {msg}");
            return ExitCode::from(1);
        }
    };
    let engine = loaded.engine;
    if let Some(n) = cfg.bench_qps {
        return match &cfg.eval {
            Some(path) => match run_bench_qps(&engine, path, n) {
                Ok(report) => {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&report).unwrap_or_else(|_| "{}".to_string())
                    );
                    ExitCode::from(0)
                }
                Err(msg) => {
                    eprintln!("error: {msg}");
                    ExitCode::from(1)
                }
            },
            None => {
                eprintln!("error: --bench-qps requires --eval <evals.jsonl>\n\n{USAGE}");
                ExitCode::from(2)
            }
        };
    }
    if let Some(path) = &cfg.eval {
        return match run_eval(&engine, path) {
            Ok(report) => {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report).unwrap_or_else(|_| "{}".to_string())
                );
                ExitCode::from(0)
            }
            Err(msg) => {
                eprintln!("error: {msg}");
                ExitCode::from(1)
            }
        };
    }
    if let Some(prompt) = &cfg.prompt {
        return ExitCode::from(
            run_prompt(
                &engine,
                prompt,
                cfg.verbose,
                cfg.upstream_url.as_deref(),
                cfg.upstream_key.as_deref(),
            ) as u8,
        );
    }
    // Interactive TTY (and no --plain) gets the TUI; pipes keep the line REPL.
    if !cfg.plain && std::io::stdin().is_terminal() {
        let meta = tui::PackMeta { label: loaded.label, source: loaded.source };
        return ExitCode::from(
            tui::run(
                engine,
                cfg.seed,
                meta,
                loaded.load_ms,
                cfg.upstream_url,
                cfg.upstream_key,
            ) as u8,
        );
    }
    ExitCode::from(repl(engine, cfg.verbose, cfg.upstream_url, cfg.upstream_key) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;
    use spiderlily_core::Response;

    fn resp(rule: Option<&str>, reply: Option<&str>, escalate: bool) -> Response {
        Response {
            reply: reply.map(str::to_string),
            confidence: 0.9,
            rule_id: rule.map(str::to_string),
            escalate,
            latency_us: 1,
            tool_call: None,
        }
    }

    #[test]
    fn percentile_nearest_rank() {
        let v = vec![10, 20, 30, 40];
        assert_eq!(percentile(&v, 50.0), 20);
        assert_eq!(percentile(&v, 95.0), 40);
        assert_eq!(percentile(&v, 99.0), 40);
        assert_eq!(percentile(&[7], 50.0), 7);
        assert_eq!(percentile(&[], 50.0), 0);
    }

    #[test]
    fn parses_single_turn_case() {
        let case: EvalCase =
            serde_json::from_str(r#"{"id":"a","input":"hi","expect_rule":"greeting.hello"}"#).unwrap();
        let turns = case.turns();
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].input, "hi");
        assert_eq!(turns[0].expect_rule.as_deref(), Some("greeting.hello"));
    }

    #[test]
    fn parses_multi_turn_case() {
        let case: EvalCase = serde_json::from_str(
            r#"{"id":"b","turns":[{"input":"one"},{"input":"two","expect_escalate":true}]}"#,
        )
        .unwrap();
        let turns = case.turns();
        assert_eq!(turns.len(), 2);
        assert_eq!(turns[1].expect_escalate, Some(true));
    }

    #[test]
    fn turn_passes_checks_all_expectations() {
        let turn = EvalTurn {
            input: "hi".into(),
            expect_rule: Some("greeting.hello".into()),
            expect_escalate: Some(false),
            expect_reply: None,
            expect_reply_contains: Some("ell".into()),
        };
        assert!(turn_passes(&turn, &resp(Some("greeting.hello"), Some("Hello!"), false)));
        assert!(!turn_passes(&turn, &resp(Some("chat.hey-alt"), Some("Hey there."), false)));
        assert!(!turn_passes(&turn, &resp(None, None, true)));
    }

    #[test]
    fn false_positive_counts_bait_and_wrong_rule() {
        let bait = EvalTurn {
            input: "write a poem".into(),
            expect_rule: None,
            expect_escalate: Some(true),
            expect_reply: None,
            expect_reply_contains: None,
        };
        assert!(is_false_positive(
            &bait,
            &resp(Some("chat.poem"), Some("Roses"), false)
        ));
        assert!(!is_false_positive(&bait, &resp(None, None, true)));

        let want = EvalTurn {
            input: "hi".into(),
            expect_rule: Some("greeting.hello".into()),
            expect_escalate: None,
            expect_reply: None,
            expect_reply_contains: None,
        };
        assert!(!is_false_positive(
            &want,
            &resp(Some("greeting.hello"), Some("Hello!"), false)
        ));
        assert!(is_false_positive(
            &want,
            &resp(Some("chat.hey-alt"), Some("Hey"), false)
        ));
        // Abstaining on a rule-expecting turn is a miss, not a false positive.
        assert!(!is_false_positive(&want, &resp(None, None, true)));
    }

    #[test]
    fn arg_parsing() {
        let cfg = parse_args(&[
            "--rules".into(),
            "pack.json".into(),
            "-v".into(),
            "--seed=7".into(),
            "--threshold".into(),
            "0.5".into(),
        ])
        .unwrap()
        .expect("config");
        assert_eq!(cfg.rules.as_deref(), Some("pack.json"));
        assert!(cfg.verbose);
        assert_eq!(cfg.seed, Some(7));
        assert_eq!(cfg.threshold, Some(0.5));
        assert_eq!(cfg.prompt, None);
        assert!(!cfg.plain);

        assert!(parse_args(&["-h".into()]).unwrap().is_none(), "help sentinel");
        assert!(parse_args(&["--nope".into()]).is_err());
        // --rules is optional now (built-in default pack enables zero-arg launch).
        let bare = parse_args(&[]).unwrap().expect("config");
        assert_eq!(bare.rules, None);
        assert_eq!(bare.prompt, None);
        assert!(!bare.plain);
        assert!(parse_args(&["--rules".into(), "p".into(), "--threshold".into(), "2".into()]).is_err());
    }

    #[test]
    fn prompt_and_plain_arg_parsing() {
        let cfg = parse_args(&["-p".into(), "hi there".into()])
            .unwrap()
            .expect("config");
        assert_eq!(cfg.prompt.as_deref(), Some("hi there"));
        assert_eq!(cfg.rules, None);

        let cfg = parse_args(&["--prompt=hello".into(), "--plain".into(), "-v".into()])
            .unwrap()
            .expect("config");
        assert_eq!(cfg.prompt.as_deref(), Some("hello"));
        assert!(cfg.plain);
        assert!(cfg.verbose);

        assert!(parse_args(&["-p".into()]).is_err(), "-p needs a value");
        assert!(parse_args(&["--rules".into()]).is_err(), "--rules needs a value");
    }

    #[test]
    fn bench_qps_arg_parsing() {
        let base = |extra: &[&str]| {
            let mut args: Vec<String> = vec!["--rules".into(), "p.json".into(), "--eval".into(), "e.jsonl".into()];
            args.extend(extra.iter().map(|s| s.to_string()));
            parse_args(&args).unwrap().expect("config")
        };
        assert_eq!(base(&["--bench-qps", "2000"]).bench_qps, Some(2000));
        assert_eq!(base(&["--bench-qps=3000"]).bench_qps, Some(3000));
        assert_eq!(base(&["--bench-qps"]).bench_qps, Some(50_000), "bare flag defaults to 50k");
        assert_eq!(base(&[]).bench_qps, None);
    }

    #[test]
    fn upstream_flag_parsing() {
        let cfg = parse_args(&[
            "--upstream-url".into(),
            "http://up.test".into(),
            "--upstream-key=secret".into(),
        ])
        .unwrap()
        .expect("config");
        assert_eq!(cfg.upstream_url.as_deref(), Some("http://up.test"));
        assert_eq!(cfg.upstream_key.as_deref(), Some("secret"));

        assert!(parse_args(&["--upstream-url".into()]).is_err(), "--upstream-url needs a value");
        assert!(parse_args(&["--upstream-key".into()]).is_err(), "--upstream-key needs a value");
    }

    #[test]
    fn forward_helper_is_none_without_url() {
        assert!(forward_if_configured(None, None, "hi").is_none());
        assert!(forward_if_configured(Some(""), None, "hi").is_none());
        assert!(forward_if_configured(Some("   "), Some("k"), "hi").is_none());
    }

    fn compile_strs(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|s| s.to_string()).collect()
    }

    fn compile_pack_json() -> &'static str {
        r#"{"rules":[{"id":"a.b","domain":"a","triggers":{"keywords":["hello"]},"responses":["hi"]}]}"#
    }

    fn compile_tmp(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "spiderlily-compile-test-{name}-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    #[test]
    fn dispatch_compile_ignores_other_commands() {
        assert_eq!(dispatch_compile(&[]), None);
        assert_eq!(dispatch_compile(&compile_strs(&["--rules"])), None);
        assert_eq!(dispatch_compile(&compile_strs(&["-p", "hi"])), None);
        // `compile --help` is a compile invocation (exit 0).
        let code = dispatch_compile(&compile_strs(&["compile", "--help"])).expect("compile dispatch");
        assert_eq!(code, ExitCode::from(0));
    }

    #[test]
    fn compile_writes_lily_pack() {
        let dir = compile_tmp("ok");
        let input = dir.join("pack.json");
        let output = dir.join("out.lily");
        std::fs::write(&input, compile_pack_json()).expect("write pack");
        let args = compile_strs(&[input.to_str().unwrap(), "-o", output.to_str().unwrap()]);
        assert_eq!(cmd_compile(&args), 0);
        let bytes = std::fs::read(&output).expect("read .lily");
        assert!(spiderlily_core::is_lily_bytes(&bytes), "must start with LILY magic");
        let engine = spiderlily_core::Engine::from_file(&output).expect("reload compiled pack");
        assert_eq!(engine.rule_count(), 1);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn compile_defaults_extension_to_lily() {
        let dir = compile_tmp("ext");
        let input = dir.join("pack.json");
        std::fs::write(&input, compile_pack_json()).expect("write pack");
        assert_eq!(cmd_compile(&compile_strs(&[input.to_str().unwrap()])), 0);
        assert!(dir.join("pack.lily").is_file(), "sibling .lily written by default");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn compile_rejects_bad_usage() {
        assert_eq!(cmd_compile(&[]), 2, "input is required");
        assert_eq!(cmd_compile(&compile_strs(&["a.json", "b.json"])), 2, "exactly one input");
        assert_eq!(cmd_compile(&compile_strs(&["--nope"])), 2, "unknown flag");
        assert_eq!(cmd_compile(&compile_strs(&["-o"])), 2, "-o needs a value");
        assert_eq!(
            cmd_compile(&compile_strs(&["/nonexistent-dir-xyz/pack.json"])),
            1,
            "missing input is a load error, not usage"
        );
    }

    #[test]
    fn compile_refuses_implicit_lily_overwrite() {
        let dir = compile_tmp("overwrite");
        let input = dir.join("pack.lily");
        let engine = spiderlily_core::Engine::from_pack_json(compile_pack_json()).expect("pack compiles");
        engine.save_lily(&input).expect("save .lily");
        // No -o and an input that already ends in .lily: refuse to overwrite.
        assert_eq!(cmd_compile(&compile_strs(&[input.to_str().unwrap()])), 2);
        // Explicit -o re-compiles fine.
        let output = dir.join("again.lily");
        let args = compile_strs(&[input.to_str().unwrap(), "-o", output.to_str().unwrap()]);
        assert_eq!(cmd_compile(&args), 0);
        std::fs::remove_dir_all(&dir).ok();
    }
}
