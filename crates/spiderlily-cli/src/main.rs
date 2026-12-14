//! SpiderLily CLI.
//!
//! Interactive REPL (default):
//!   `spiderlily --rules <pack.json> [-v] [--seed <u64>] [--threshold <f32>]`
//!   Commands: `/reset` clears session memory, `/exit` quits.
//!
//! Batch evaluation:
//!   `spiderlily --rules <pack.json> --eval <evals.jsonl>`
//!   Prints one JSON object with accuracy, false-positive rate, abstention
//!   rate, p50/p99 `latency_us`, and the top failing cases. Exit code 0 on a
//!   successful evaluation (inspect `accuracy` for pass/fail), 1 on
//!   load/parse errors, 2 on bad arguments.

use std::io::{BufRead, Write};
use std::process::ExitCode;

use spiderlily_core::{Engine, SessionMemory};
use serde::{Deserialize, Serialize};

const USAGE: &str = "\
Usage:
  spiderlily --rules <pack.json> [-v|--verbose] [--seed <u64>] [--threshold <f32>]
  spiderlily --rules <pack.json> --eval <evals.jsonl>
  spiderlily --rules <pack.json> --eval <evals.jsonl> --bench-qps [N]

Options:
  --rules <pack.json>    Rule pack JSON (see schemas/rule_schema.json) [required]
  --eval <evals.jsonl>   Batch-evaluate JSONL cases instead of the REPL
  --bench-qps [N]        In-process single-thread QPS benchmark over the eval
                         queries (warmup 1000 turns, then N measured turns,
                         default 50000); prints JSON metrics. Requires --eval.
  -v, --verbose          Print rule_id, confidence, escalate, latency_us per turn
  --seed <u64>           Deterministic response-selection seed
  --threshold <f32>      Abstention threshold, 0.0..=1.0 (default 0.35)
  -h, --help             Show this help

REPL commands: /reset (clear session memory), /exit (quit), /help";

#[derive(Debug, Clone, PartialEq)]
struct Config {
    rules: String,
    eval: Option<String>,
    verbose: bool,
    seed: Option<u64>,
    threshold: Option<f32>,
    bench_qps: Option<u64>,
}

/// `Ok(None)` means help was requested.
fn parse_args(args: &[String]) -> Result<Option<Config>, String> {
    let mut cfg = Config { rules: String::new(), eval: None, verbose: false, seed: None, threshold: None, bench_qps: None };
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
            "--rules" => cfg.rules = value!("--rules"),
            "--eval" => cfg.eval = Some(value!("--eval")),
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
    if cfg.rules.is_empty() {
        return Err("--rules <pack.json> is required".to_string());
    }
    Ok(Some(cfg))
}

fn load_engine(cfg: &Config) -> Result<Engine, String> {
    let text = std::fs::read_to_string(&cfg.rules)
        .map_err(|e| format!("cannot read rules {}: {e}", cfg.rules))?;
    let mut engine = Engine::from_pack_json(&text)
        .map_err(|e| format!("cannot load rules {}: {e}", cfg.rules))?;
    if let Some(t) = cfg.threshold {
        engine = engine.with_threshold(t);
    }
    if cfg.seed.is_some() {
        engine = engine.with_seed(cfg.seed);
    }
    Ok(engine)
}

fn repl(engine: Engine, verbose: bool) -> i32 {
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
            None => println!("bot> (escalated: no confident rule matched)"),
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

fn run_eval(engine: &Engine, path: &str) -> Result<EvalReport, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read evals {path}: {e}"))?;
    let mut report = EvalReport {
        accuracy: 0.0,
        false_positive_rate: 0.0,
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
    let mut expected_escalations = 0usize;
    let mut false_positives = 0usize;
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
            if turn.expect_escalate == Some(true) {
                expected_escalations += 1;
                if !resp.escalate {
                    false_positives += 1;
                }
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
    report.false_positive_rate = if expected_escalations == 0 {
        0.0
    } else {
        false_positives as f64 / expected_escalations as f64
    };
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
    let engine = match load_engine(&cfg) {
        Ok(e) => e,
        Err(msg) => {
            eprintln!("error: {msg}");
            return ExitCode::from(1);
        }
    };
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
    match &cfg.eval {
        Some(path) => match run_eval(&engine, path) {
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
        None => ExitCode::from(repl(engine, cfg.verbose) as u8),
    }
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
        assert_eq!(cfg.rules, "pack.json");
        assert!(cfg.verbose);
        assert_eq!(cfg.seed, Some(7));
        assert_eq!(cfg.threshold, Some(0.5));

        assert!(parse_args(&["-h".into()]).unwrap().is_none(), "help sentinel");
        assert!(parse_args(&["--nope".into()]).is_err());
        assert!(parse_args(&[]).is_err(), "rules required");
        assert!(parse_args(&["--rules".into(), "p".into(), "--threshold".into(), "2".into()]).is_err());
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
}
