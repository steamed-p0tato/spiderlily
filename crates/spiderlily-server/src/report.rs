//! Engine-side escalation report: the raw truth about repeat traffic.
//!
//! Reads `escalations/<tenant>.jsonl` and computes the repeatable share of
//! traffic: queries that normalize to a token tuple already seen in the log.
//! This is the number the money view is built on; presentation (savings,
//! decay curve, SVG) lives client-side in `spiderlily.report`.

use std::collections::HashSet;
use std::io::{BufRead, BufReader};
use std::path::Path;

use serde::Serialize;

/// One logged escalation line (subset of what `state::EscalationEntry` writes).
#[derive(Debug, Serialize)]
pub struct LogEntry {
    pub query: String,
}

/// The repeat-traffic verdict for one tenant's escalation log.
#[derive(Debug, Serialize, PartialEq)]
pub struct Share {
    pub total: usize,
    pub repeatable: usize,
    pub share_pct: f64,
}

/// Normalize a query to its token tuple (same spirit as the pack normalizer).
fn normalized_tokens(query: &str) -> Vec<String> {
    spiderlily_core::normalizer::normalize_basic(query)
        .into_iter()
        .filter(|t| t.chars().all(|c| c.is_ascii_alphanumeric()))
        .filter(|t| !is_stopword(t))
        .collect()
}

fn is_stopword(t: &str) -> bool {
    matches!(
        t,
        "a" | "an"
            | "the"
            | "i"
            | "im"
            | "am"
            | "to"
            | "of"
            | "for"
            | "my"
            | "me"
            | "you"
            | "your"
            | "is"
            | "are"
            | "was"
            | "were"
            | "do"
            | "does"
            | "did"
            | "can"
            | "could"
            | "will"
            | "would"
            | "should"
            | "about"
            | "with"
            | "on"
            | "in"
            | "at"
            | "it"
            | "its"
            | "this"
            | "that"
            | "and"
            | "or"
            | "but"
            | "if"
            | "so"
            | "as"
            | "be"
            | "been"
            | "have"
            | "has"
            | "had"
            | "not"
            | "no"
            | "yes"
            | "please"
            | "help"
            | "want"
            | "need"
            | "get"
            | "got"
            | "how"
            | "what"
            | "when"
            | "where"
            | "which"
            | "who"
            | "why"
            | "there"
            | "here"
    )
}

fn read_queries(path: &Path) -> std::io::Result<Vec<String>> {
    let f = std::fs::File::open(path)?;
    let mut out = Vec::new();
    for line in BufReader::new(f).lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        // Tolerate both shapes: {"query": ...} (server log) and
        // {"input": ...} (hand-made logs).
        let v: serde_json::Value = serde_json::from_str(&line)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        let q = v
            .get("query")
            .or_else(|| v.get("input"))
            .and_then(|s| s.as_str())
            .unwrap_or("");
        if !q.trim().is_empty() {
            out.push(q.to_string());
        }
    }
    Ok(out)
}

/// Share of the escalation log that is a repeat of something already asked.
/// Empty log -> share 0.0 (never NaN, never a panic).
pub fn repeatable_share_from_path(path: &Path) -> std::io::Result<Share> {
    let queries = read_queries(path)?;
    Ok(repeatable_share(&queries))
}

pub fn repeatable_share(queries: &[String]) -> Share {
    let total = queries.len();
    if total == 0 {
        return Share {
            total: 0,
            repeatable: 0,
            share_pct: 0.0,
        };
    }
    let mut seen: HashSet<Vec<String>> = HashSet::new();
    let mut repeatable = 0usize;
    for q in queries {
        let key = normalized_tokens(q);
        if key.is_empty() {
            continue; // unparseable asks are neither hits nor repeats
        }
        if !seen.insert(key) {
            repeatable += 1;
        }
    }
    Share {
        total,
        repeatable,
        share_pct: (100.0 * repeatable as f64 / total as f64 * 100.0).round() / 100.0,
    }
}
