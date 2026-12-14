//! The SpiderLily engine: startup compilation, the per-turn pipeline, and the
//! calibrated arbiter.
//!
//! Pipeline per turn (`Engine::respond`):
//! 1. Normalize the input (see [`crate::normalizer`]).
//! 2. Match compiled triggers (aho-corasick phrases, `RegexSet` regexes,
//!    exact keyword tokens); run slot extractors on matched candidates.
//! 3. Arbiter: the safety band (`priority >= SAFETY_PRIORITY_MIN`) wins
//!    outright if any safety rule is eligible; otherwise candidates are
//!    scored (trigger coverage, confidence weight, priority band, own- vs
//!    carried-topic, required-context) and the top score is adjusted by its
//!    margin over the runner-up. Below the threshold the engine abstains
//!    (`escalate: true`, no reply, no memory writes).
//! 4. Only the winning rule's `memory_writes` are applied, then the chosen
//!    response template is interpolated with `{slot}` placeholders.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;
use std::time::Instant;

use aho_corasick::{AhoCorasick, MatchKind};
use regex::{Regex, RegexSet};

use crate::normalizer::{normalize_term, normalize_with_index, TypoIndex};
use crate::{MemoryWrite, Rule, RulePack, Triggers};

/// Default abstention threshold: below this confidence, escalate.
pub const DEFAULT_THRESHOLD: f32 = 0.35;

/// Maximum phrase length (in words) handled by the per-turn n-gram set for
/// `avoid`/`all_of` phrase terms. Longer terms fall back to substring
/// search (and longer `all_of` terms make their rule always-evaluated).
const MAX_NGRAM_WORDS: usize = 16;

/// Errors that reject a rule pack at load time (`Engine::from_pack`).
#[derive(Debug, Clone, PartialEq)]
pub enum EngineError {
    /// The pack JSON could not be parsed.
    Parse(String),
    /// `version` is not the supported format version (1).
    UnsupportedVersion(u32),
    /// The pack contains no rules.
    EmptyPack,
    /// Two rules share the same `id`.
    DuplicateRuleId(String),
    /// A rule has no responses to pick from.
    EmptyResponses(String),
    /// `confidence_weight` outside `(0, 10]`.
    InvalidConfidenceWeight(String),
    /// `priority` outside the schema range `-1000..=10000`.
    InvalidPriority(String),
    /// A trigger regex failed to compile.
    InvalidRegex { rule_id: String, pattern: String, message: String },
    /// A slot-extractor regex failed to compile or references a capture
    /// group the pattern does not have.
    InvalidSlotExtractor { rule_id: String, pattern: String, message: String },
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EngineError::Parse(m) => write!(f, "rule pack parse error: {m}"),
            EngineError::UnsupportedVersion(v) => write!(f, "unsupported pack version {v} (expected 1)"),
            EngineError::EmptyPack => write!(f, "rule pack contains no rules"),
            EngineError::DuplicateRuleId(id) => write!(f, "duplicate rule id: {id}"),
            EngineError::EmptyResponses(id) => write!(f, "rule {id} has no responses"),
            EngineError::InvalidConfidenceWeight(id) => {
                write!(f, "rule {id} has confidence_weight outside (0, 10]")
            }
            EngineError::InvalidPriority(id) => write!(f, "rule {id} has priority outside -1000..=10000"),
            EngineError::InvalidRegex { rule_id, pattern, message } => {
                write!(f, "rule {rule_id}: invalid trigger regex {pattern:?}: {message}")
            }
            EngineError::InvalidSlotExtractor { rule_id, pattern, message } => {
                write!(f, "rule {rule_id}: invalid slot extractor {pattern:?}: {message}")
            }
        }
    }
}

impl std::error::Error for EngineError {}

/// Per-session state. Cheap to clone (the engine never clones it per
/// candidate; declarative `memory_writes` replace PyBot's deepcopy dance).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SessionMemory {
    /// Captured entity slots, e.g. `user_name -> "sam"`.
    pub slots: HashMap<String, String>,
    /// Carried topic from earlier turns (`memory_writes` `set_topic`).
    pub active_topic: Option<String>,
    /// Domain of the previous winning rule.
    pub previous_domain: Option<String>,
    /// Last reply actually sent (for `no_repeat` checks).
    pub last_bot_reply: Option<String>,
    /// Every turn in this session, in order.
    pub turns: Vec<Turn>,
}

/// One recorded turn.
#[derive(Debug, Clone, PartialEq)]
pub struct Turn {
    pub user: String,
    pub bot: Option<String>,
    pub rule_id: Option<String>,
    pub escalate: bool,
}

impl SessionMemory {
    pub fn new() -> Self {
        Self::default()
    }

    /// Look up a slot (empty string counts as absent).
    pub fn slot(&self, name: &str) -> Option<&str> {
        self.slots.get(name).map(String::as_str).filter(|v| !v.is_empty())
    }
}

/// The outcome of one turn.
#[derive(Debug, Clone, PartialEq)]
pub struct Response {
    /// The rendered reply, or `None` when escalating.
    pub reply: Option<String>,
    /// Calibrated confidence in `[0, 1]` (1.0 for the safety band).
    pub confidence: f32,
    /// Winning rule id, or `None` when escalating / no candidate.
    pub rule_id: Option<String>,
    /// True when confidence was below threshold (human handoff needed).
    pub escalate: bool,
    /// Wall-clock cost of the turn, in microseconds.
    pub latency_us: u128,
}

#[derive(Clone)]
struct CompiledExtractor {
    slot: String,
    regex: Regex,
    group: usize,
}

#[derive(Clone)]
struct CompiledRule {
    rule: Rule,
    regex_set: Option<RegexSet>,
    extractors: Vec<CompiledExtractor>,
    /// Normalized `all_of` groups (every term in a group must be present).
    all_of_groups: Vec<Vec<String>>,
    /// `avoid` terms longer than `MAX_NGRAM_WORDS` (rare; checked by
    /// substring search). Shorter avoid terms live in the engine's
    /// inverted avoid indexes, not per rule.
    avoid_long_terms: Vec<String>,
    /// Total defined triggers (keywords + phrases + regexes + all_of terms).
    /// Stored because the original trigger strings are dropped after compile.
    trigger_count: usize,
}

impl CompiledRule {
    fn defined_trigger_count(&self) -> usize {
        self.trigger_count
    }
}

/// A rule that matched this turn and passed its required context.
#[derive(Clone)]
struct Candidate {
    idx: usize,
    hits: usize,
    extracted: HashMap<String, String>,
    context_score: f32,
}

/// A candidate with its arbiter score (before margin adjustment).
#[derive(Clone)]
struct Scored {
    cand: Candidate,
    score: f32,
    reply_preview: String,
}

/// A compiled, ready-to-serve rule pack. Build with [`Engine::from_pack`].
/// Cheap to clone (shares nothing per request; clones are explicit).
#[derive(Clone)]
pub struct Engine {
    rules: Vec<CompiledRule>,
    phrase_automaton: Option<AhoCorasick>,
    /// Owner rule indices per unique aho-corasick pattern id (phrases are
    /// deduplicated globally at load; one pattern may serve many rules).
    phrase_owners: Vec<Vec<usize>>,
    /// Inverted keyword index: token -> rules declaring it as a keyword.
    keyword_index: HashMap<String, Vec<usize>>,
    /// Inverted single-token `all_of` index: token -> rules requiring it.
    allof_token_index: HashMap<String, Vec<usize>>,
    /// Rules with regex triggers (only these run a `RegexSet` per turn).
    regex_rule_indices: Vec<usize>,
    /// Rules with no triggers at all (eligible via context only).
    context_only_indices: Vec<usize>,
    /// Inverted avoid indexes: term -> rules disqualified when it appears.
    avoid_token_index: HashMap<String, Vec<usize>>,
    avoid_phrase_index: HashMap<String, Vec<usize>>,
    /// Inverted multi-word `all_of` index: phrase -> rules requiring it.
    allof_phrase_index: HashMap<String, Vec<usize>>,
    /// Rules with an `all_of` term longer than `MAX_NGRAM_WORDS`
    /// (always evaluated for `all_of`).
    long_allof_rule_indices: Vec<usize>,
    /// Longest avoid / all_of phrase term (words), for n-gram generation.
    max_avoid_phrase_words: usize,
    max_allof_phrase_words: usize,
    /// SymSpell 1-delete index over the trigger vocabulary.
    typo_index: TypoIndex,
    threshold: f32,
    seed: Option<u64>,
}

impl Engine {
    /// Compile a pack: reject duplicate ids and invalid regexes, build the
    /// aho-corasick automaton over all phrases, one `RegexSet` per rule with
    /// regex triggers, and compiled slot extractors.
    pub fn from_pack(pack: RulePack) -> Result<Self, EngineError> {
        if pack.version != 1 {
            return Err(EngineError::UnsupportedVersion(pack.version));
        }
        if pack.rules.is_empty() {
            return Err(EngineError::EmptyPack);
        }
        let mut seen: HashSet<&str> = HashSet::new();
        for rule in &pack.rules {
            if !seen.insert(rule.id.as_str()) {
                return Err(EngineError::DuplicateRuleId(rule.id.clone()));
            }
            if rule.responses.is_empty() {
                return Err(EngineError::EmptyResponses(rule.id.clone()));
            }
            let w = rule.confidence_weight;
            if !w.is_finite() || w <= 0.0 || w > 10.0 {
                return Err(EngineError::InvalidConfidenceWeight(rule.id.clone()));
            }
            if !(-1000..=10000).contains(&rule.priority) {
                return Err(EngineError::InvalidPriority(rule.id.clone()));
            }
        }

        let mut rules = Vec::with_capacity(pack.rules.len());
        // Global phrase dedup: unique normalized phrase -> pattern id -> owners.
        let mut phrase_patterns: Vec<String> = Vec::new();
        let mut phrase_owners: Vec<Vec<usize>> = Vec::new();
        let mut phrase_ids: HashMap<String, usize> = HashMap::new();
        let mut keyword_index: HashMap<String, Vec<usize>> = HashMap::new();
        let mut allof_token_index: HashMap<String, Vec<usize>> = HashMap::new();
        let mut regex_rule_indices: Vec<usize> = Vec::new();
        let mut context_only_indices: Vec<usize> = Vec::new();
        let mut avoid_token_index: HashMap<String, Vec<usize>> = HashMap::new();
        let mut avoid_phrase_index: HashMap<String, Vec<usize>> = HashMap::new();
        let mut allof_phrase_index: HashMap<String, Vec<usize>> = HashMap::new();
        let mut long_allof_rule_indices: Vec<usize> = Vec::new();
        let mut max_avoid_phrase_words = 0usize;
        let mut max_allof_phrase_words = 0usize;
        let mut vocab: HashSet<String> = HashSet::new();

        for (index, rule) in pack.rules.into_iter().enumerate() {
            // Keywords: normalize exactly like inputs, token by token.
            let mut keywords: HashSet<String> = HashSet::new();
            for kw in &rule.triggers.keywords {
                let normalized_kw = normalize_term(kw);
                for token in normalized_kw.split_whitespace() {
                    keywords.insert(token.to_string());
                }
            }
            vocab.extend(keywords.iter().cloned());
            for token in &keywords {
                keyword_index.entry(token.clone()).or_default().push(index);
            }
            let keyword_count = keywords.len();

            // Phrases: normalize, skip empties, deduplicate per rule and
            // globally (one automaton pattern serves every owner rule).
            let mut rule_phrases: HashSet<String> = HashSet::new();
            for phrase in &rule.triggers.phrases {
                let normalized = normalize_term(phrase);
                if normalized.is_empty() || !rule_phrases.insert(normalized.clone()) {
                    continue;
                }
                vocab.extend(normalized.split_whitespace().map(str::to_string));
                match phrase_ids.get(&normalized) {
                    Some(&pid) => phrase_owners[pid].push(index),
                    None => {
                        phrase_ids.insert(normalized.clone(), phrase_patterns.len());
                        phrase_patterns.push(normalized);
                        phrase_owners.push(vec![index]);
                    }
                }
            }
            let phrase_count = rule_phrases.len();

            // Regex triggers: validate each pattern for a precise error,
            // then compile the set the matcher will run per turn.
            for pattern in &rule.triggers.regex_patterns {
                Regex::new(pattern).map_err(|e| EngineError::InvalidRegex {
                    rule_id: rule.id.clone(),
                    pattern: pattern.clone(),
                    message: e.to_string(),
                })?;
            }
            let regex_set = if rule.triggers.regex_patterns.is_empty() {
                None
            } else {
                Some(RegexSet::new(&rule.triggers.regex_patterns).map_err(|e| {
                    EngineError::InvalidRegex {
                        rule_id: rule.id.clone(),
                        pattern: rule.triggers.regex_patterns.join(" | "),
                        message: e.to_string(),
                    }
                })?)
            };

            // Slot extractors.
            let mut extractors = Vec::with_capacity(rule.slot_extractors.len());
            for ex in &rule.slot_extractors {
                let regex = Regex::new(&ex.pattern).map_err(|e| EngineError::InvalidSlotExtractor {
                    rule_id: rule.id.clone(),
                    pattern: ex.pattern.clone(),
                    message: e.to_string(),
                })?;
                if ex.capture_group >= regex.captures_len() {
                    return Err(EngineError::InvalidSlotExtractor {
                        rule_id: rule.id.clone(),
                        pattern: ex.pattern.clone(),
                        message: format!(
                            "capture group {} does not exist (pattern has {} group(s))",
                            ex.capture_group,
                            regex.captures_len() - 1
                        ),
                    });
                }
                extractors.push(CompiledExtractor {
                    slot: ex.slot.clone(),
                    regex,
                    group: ex.capture_group,
                });
            }

            // avoid: normalize terms exactly like inputs, then index them
            // (distinct terms only — per-rule copies are not retained,
            // except over-long terms checked by substring search).
            let mut avoid_long_terms: Vec<String> = Vec::new();
            let mut avoid_seen: HashSet<String> = HashSet::new();
            for term in &rule.triggers.avoid {
                let normalized = normalize_term(term);
                if normalized.is_empty() || !avoid_seen.insert(normalized.clone()) {
                    continue;
                }
                vocab.extend(normalized.split_whitespace().map(str::to_string));
                let words = normalized.split_whitespace().count();
                max_avoid_phrase_words = max_avoid_phrase_words.max(words);
                if words > MAX_NGRAM_WORDS {
                    avoid_long_terms.push(normalized);
                } else if words > 1 {
                    avoid_phrase_index.entry(normalized).or_default().push(index);
                } else {
                    avoid_token_index.entry(normalized).or_default().push(index);
                }
            }
            // all_of groups: normalized terms retained per rule (needed
            // for group evaluation); distinct terms also go into indexes.
            let mut all_of_groups: Vec<Vec<String>> = Vec::new();
            let mut allof_distinct: HashSet<String> = HashSet::new();
            for group in &rule.triggers.all_of {
                let mut terms: Vec<String> = Vec::new();
                for term in group {
                    let normalized = normalize_term(term);
                    if normalized.is_empty() || terms.contains(&normalized) {
                        continue;
                    }
                    vocab.extend(normalized.split_whitespace().map(str::to_string));
                    allof_distinct.insert(normalized.clone());
                    terms.push(normalized);
                }
                if !terms.is_empty() {
                    all_of_groups.push(terms);
                }
            }
            let all_of_term_count = allof_distinct.len();
            let mut has_long_allof = false;
            for term in &allof_distinct {
                let words = term.split_whitespace().count();
                max_allof_phrase_words = max_allof_phrase_words.max(words);
                if words > MAX_NGRAM_WORDS {
                    has_long_allof = true;
                } else if words > 1 {
                    allof_phrase_index.entry(term.clone()).or_default().push(index);
                } else {
                    allof_token_index.entry(term.clone()).or_default().push(index);
                }
            }
            if has_long_allof {
                long_allof_rule_indices.push(index);
            }
            let has_regex = regex_set.is_some();
            if has_regex {
                regex_rule_indices.push(index);
            }
            let defined = keyword_count
                + phrase_count
                + rule.triggers.regex_patterns.len()
                + all_of_term_count;
            if defined == 0 {
                context_only_indices.push(index);
            }

            // Original trigger strings are now compiled/indexed; drop them
            // so the retained Rule doesn't duplicate every term/phrase.
            let mut rule = rule;
            rule.triggers = Triggers::default();
            rules.push(CompiledRule {
                rule,
                regex_set,
                extractors,
                all_of_groups,
                avoid_long_terms,
                trigger_count: defined,
            });
        }

        let phrase_automaton = if phrase_patterns.is_empty() {
            None
        } else {
            Some(
                AhoCorasick::builder()
                    .match_kind(MatchKind::Standard)
                    .build(&phrase_patterns)
                    .map_err(|e| EngineError::Parse(format!("phrase automaton: {e}")))?,
            )
        };

        Ok(Engine {
            rules,
            phrase_automaton,
            phrase_owners,
            keyword_index,
            allof_token_index,
            regex_rule_indices,
            context_only_indices,
            avoid_token_index,
            avoid_phrase_index,
            allof_phrase_index,
            long_allof_rule_indices,
            max_avoid_phrase_words,
            max_allof_phrase_words,
            typo_index: TypoIndex::new(vocab.iter().map(String::as_str)),
            threshold: DEFAULT_THRESHOLD,
            seed: None,
        })
    }

    /// Parse a pack from JSON text and compile it.
    pub fn from_pack_json(json: &str) -> Result<Self, EngineError> {
        let pack: RulePack = serde_json::from_str(json).map_err(|e| EngineError::Parse(e.to_string()))?;
        Self::from_pack(pack)
    }

    /// Set the abstention threshold (clamped to `0.0..=1.0`). Returns `self`.
    pub fn with_threshold(mut self, threshold: f32) -> Self {
        self.threshold = threshold.clamp(0.0, 1.0);
        self
    }

    /// Set the deterministic response-selection seed. Returns `self`.
    pub fn with_seed(mut self, seed: Option<u64>) -> Self {
        self.seed = seed;
        self
    }

    pub fn threshold(&self) -> f32 {
        self.threshold
    }

    pub fn rule_count(&self) -> usize {
        self.rules.len()
    }

    /// Read-only introspection: priority of the rule with this id, if any.
    /// Used for UI badges only; matching and scoring are untouched.
    pub fn rule_priority(&self, id: &str) -> Option<i32> {
        self.rules.iter().find(|r| r.rule.id == id).map(|r| r.rule.priority)
    }

    /// Run one turn. See the module docs for the pipeline.
    pub fn respond(&self, session: &mut SessionMemory, input: &str) -> Response {
        let started = Instant::now();
        let normalized = normalize_with_index(input, &self.typo_index);
        let token_set: HashSet<&str> = normalized.tokens.iter().map(String::as_str).collect();

        // Per-turn phrase n-grams (once) drive avoid/all_of phrase indexes
        // and multi-word term checks — no per-rule substring scans.
        let max_gram_words = self
            .max_avoid_phrase_words
            .max(self.max_allof_phrase_words)
            .min(MAX_NGRAM_WORDS);
        let ngram_set: HashSet<String> = token_ngrams(&normalized.tokens, max_gram_words);
        let mut disqualified: HashSet<usize> = HashSet::new();
        for token in &token_set {
            if let Some(idxs) = self.avoid_token_index.get(*token) {
                disqualified.extend(idxs.iter().copied());
            }
        }
        if self.max_avoid_phrase_words >= 2 {
            for gram in &ngram_set {
                if let Some(idxs) = self.avoid_phrase_index.get(gram.as_str()) {
                    disqualified.extend(idxs.iter().copied());
                }
            }
        }
        let mut allof_phrase_hits: HashSet<usize> = HashSet::new();
        if self.max_allof_phrase_words >= 2 {
            for gram in &ngram_set {
                if let Some(idxs) = self.allof_phrase_index.get(gram.as_str()) {
                    allof_phrase_hits.extend(idxs.iter().copied());
                }
            }
        }

        // --- Match via inverted indexes (only rules that hit a trigger are
        //     considered) + one aho-corasick pass over unique phrases +
        //     RegexSets for regex-bearing rules only. ---
        let mut keyword_hits: HashMap<usize, HashSet<String>> = HashMap::new();
        for token in &token_set {
            if let Some(idxs) = self.keyword_index.get(*token) {
                for &idx in idxs {
                    keyword_hits.entry(idx).or_default().insert((*token).to_string());
                }
            }
        }
        let mut allof_token_hits: HashSet<usize> = HashSet::new();
        for token in &token_set {
            if let Some(idxs) = self.allof_token_index.get(*token) {
                allof_token_hits.extend(idxs.iter().copied());
            }
        }

        let mut phrase_hits: HashMap<usize, HashSet<usize>> = HashMap::new();
        if let Some(ac) = &self.phrase_automaton {
            for m in ac.find_iter(&normalized.text) {
                // Word-boundary check: phrases must not match inside a word.
                let (start, end) = (m.start(), m.end());
                let before_ok = normalized.text[..start].chars().last().map_or(true, |c| c == ' ');
                let after_ok = normalized.text[end..].chars().next().map_or(true, |c| c == ' ');
                if before_ok && after_ok {
                    let pid = m.pattern().as_usize();
                    for &owner in &self.phrase_owners[pid] {
                        phrase_hits.entry(owner).or_default().insert(pid);
                    }
                }
            }
        }

        let mut regex_hits_map: HashMap<usize, usize> = HashMap::new();
        for &idx in &self.regex_rule_indices {
            if let Some(set) = &self.rules[idx].regex_set {
                let count = set.matches(&normalized.text).iter().count();
                if count > 0 {
                    regex_hits_map.insert(idx, count);
                }
            }
        }

        let turn_index = session.turns.len();

        // Candidate rule indices: trigger hits, plus context-only rules and
        // rules whose all_of contains a multi-word term (always evaluated).
        let mut matched_indices: BTreeSet<usize> = BTreeSet::new();
        matched_indices.extend(keyword_hits.keys().copied());
        matched_indices.extend(phrase_hits.keys().copied());
        matched_indices.extend(regex_hits_map.keys().copied());
        matched_indices.extend(allof_token_hits.iter().copied());
        matched_indices.extend(allof_phrase_hits.iter().copied());
        matched_indices.extend(self.context_only_indices.iter().copied());
        matched_indices.extend(self.long_allof_rule_indices.iter().copied());

        // --- Candidates: avoid/all_of gates, slot extraction,
        //     required-context eligibility. ---
        let raw_lower = input.to_lowercase();
        let mut candidates: Vec<Candidate> = Vec::new();
        for idx in matched_indices {
            let compiled = &self.rules[idx];
            if disqualified.contains(&idx) || is_avoided_long(compiled, &normalized.text) {
                continue;
            }
            let (allof_satisfied, allof_hits) =
                eval_all_of(compiled, &normalized.text, &token_set, &ngram_set);
            if !allof_satisfied {
                continue;
            }
            let hits = keyword_hits.get(&idx).map_or(0, HashSet::len)
                + phrase_hits.get(&idx).map_or(0, HashSet::len)
                + regex_hits_map.get(&idx).copied().unwrap_or(0)
                + allof_hits;
            let defined = compiled.defined_trigger_count();
            let has_triggers = defined > 0;
            if has_triggers && hits == 0 {
                continue;
            }
            // Slot extraction runs on matched candidates (and on triggerless
            // rules that might become eligible through context alone).
            let extracted = extract_slots(compiled, &normalized.text, &raw_lower);
            let (satisfied, context_score) = eval_context(&compiled.rule, session, &extracted);
            if !satisfied {
                continue;
            }
            if !has_triggers && compiled.rule.required_context.is_none() {
                continue; // unconditional rules would match every line
            }
            candidates.push(Candidate { idx, hits, extracted, context_score });
        }

        if candidates.is_empty() {
            return self.finish_escalate(session, input, 0.0, started);
        }

        // --- Safety band: highest priority wins outright, never escalates. ---
        let mut best_safety: Option<&Candidate> = None;
        for cand in &candidates {
            let rule = &self.rules[cand.idx].rule;
            if !rule.is_safety() {
                continue;
            }
            let better = match best_safety {
                None => true,
                Some(b) => {
                    let br = &self.rules[b.idx].rule;
                    (rule.priority, cand.hits) > (br.priority, b.hits)
                }
            };
            if better {
                best_safety = Some(cand);
            }
        }
        if let Some(safety) = best_safety {
            let cand = safety.clone();
            return self.finish_win(session, input, &cand, 1.0, turn_index, started);
        }

        // --- Own topic: topic of the strongest trigger-matched rule this turn. ---
        let mut own_topic: Option<String> = None;
        {
            let mut best: Option<(&Candidate, usize, i32)> = None;
            for cand in &candidates {
                if cand.hits == 0 {
                    continue;
                }
                let key = (cand.hits, self.rules[cand.idx].rule.priority);
                let better = match best {
                    None => true,
                    Some((_, h, p)) => key > (h, p),
                };
                if better {
                    best = Some((cand, key.0, key.1));
                }
            }
            if let Some((cand, _, _)) = best {
                own_topic = self.rules[cand.idx].rule.topic.clone();
            }
        }
        let carried_topic = session.active_topic.clone();

        // --- Score every remaining candidate. ---
        let mut scored: Vec<Scored> = candidates
            .into_iter()
            .map(|cand| {
                let compiled = &self.rules[cand.idx];
                let rule = &compiled.rule;
                let defined = compiled.defined_trigger_count();
                let (cov_sat, cov_ratio) = if defined == 0 {
                    (0.5, 0.5) // context is the only evidence
                } else {
                    let h = cand.hits as f32;
                    (h / (h + 1.5), (cand.hits as f32 / defined as f32).min(1.0))
                };
                let topic_score = match &rule.topic {
                    None => 0.25,
                    Some(t) if own_topic.as_deref() == Some(t.as_str()) => 1.0,
                    Some(t) if carried_topic.as_deref() == Some(t.as_str()) => 0.6,
                    Some(_) => 0.0,
                };
                let raw = 0.40 * cov_sat
                    + 0.15 * cov_ratio
                    + 0.15 * cand.context_score
                    + 0.15 * topic_score
                    + 0.15 * priority_score(rule.priority);
                let score = (raw * rule.confidence_weight).clamp(0.0, 1.0);
                // Reply previews are only needed for the no_repeat pool
                // filter; rendering every candidate's reply (interpolation
                // over the whole template) is wasted work when hundreds of
                // rules match one line.
                let reply_preview = if rule.no_repeat && session.last_bot_reply.is_some() {
                    let mut merged = session.slots.clone();
                    merged.extend(cand.extracted.iter().map(|(k, v)| (k.clone(), v.clone())));
                    self.render(cand.idx, &merged, turn_index)
                } else {
                    String::new()
                };
                Scored { cand, score, reply_preview }
            })
            .collect();

        // --- no_repeat pool filter (never empties the pool). ---
        if session.last_bot_reply.is_some() {
            let last = normalize_term(session.last_bot_reply.as_deref().unwrap_or(""));
            let filtered: Vec<Scored> = scored
                .iter()
                .filter(|s| {
                    !(self.rules[s.cand.idx].rule.no_repeat
                        && normalize_term(&s.reply_preview) == last)
                })
                .cloned()
                .collect();
            if !filtered.is_empty() {
                scored = filtered;
            }
        }

        // Deterministic order: score desc, priority desc, pack order asc.
        scored.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| {
                    self.rules[b.cand.idx].rule.priority.cmp(&self.rules[a.cand.idx].rule.priority)
                })
                .then_with(|| a.cand.idx.cmp(&b.cand.idx))
        });

        let top = scored[0].score;
        let relative_margin = if scored.len() == 1 {
            1.0
        } else if top > 0.0 {
            ((top - scored[1].score) / top).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let confidence = (top * (0.8 + 0.2 * relative_margin)).clamp(0.0, 1.0);

        if confidence < self.threshold {
            return self.finish_escalate(session, input, confidence, started);
        }
        let winner = scored[0].cand.clone();
        self.finish_win(session, input, &winner, confidence, turn_index, started)
    }

    /// Pick the response template for a rule at a given turn index.
    fn response_index(&self, rule_idx: usize, len: usize, turn_index: usize) -> usize {
        if len <= 1 {
            return 0;
        }
        let Some(seed) = self.seed else { return 0 };
        let mut z = seed
            ^ (turn_index as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
            ^ ((rule_idx as u64) + 1).wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
        // splitmix64 finalizer — fully deterministic across platforms.
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) % len as u64) as usize
    }

    fn render(&self, rule_idx: usize, slots: &HashMap<String, String>, turn_index: usize) -> String {
        let responses = &self.rules[rule_idx].rule.responses;
        let i = self.response_index(rule_idx, responses.len(), turn_index);
        interpolate(&responses[i], slots)
    }
}

impl Engine {
    fn finish_escalate(
        &self,
        session: &mut SessionMemory,
        input: &str,
        confidence: f32,
        started: Instant,
    ) -> Response {
        session.turns.push(Turn {
            user: input.to_string(),
            bot: None,
            rule_id: None,
            escalate: true,
        });
        Response {
            reply: None,
            confidence,
            rule_id: None,
            escalate: true,
            latency_us: started.elapsed().as_micros(),
        }
    }

    fn finish_win(
        &self,
        session: &mut SessionMemory,
        input: &str,
        cand: &Candidate,
        confidence: f32,
        turn_index: usize,
        started: Instant,
    ) -> Response {
        let compiled = &self.rules[cand.idx];
        let rule = &compiled.rule;
        // Interpolation context: session slots overlaid with this turn's
        // extracted slots (extracted wins), updated as writes apply.
        let mut merged = session.slots.clone();
        merged.extend(cand.extracted.iter().map(|(k, v)| (k.clone(), v.clone())));
        apply_memory_writes(&rule.memory_writes, session, &mut merged);
        let reply = self.render(cand.idx, &merged, turn_index);
        session.previous_domain = Some(rule.domain.clone());
        session.last_bot_reply = Some(reply.clone());
        session.turns.push(Turn {
            user: input.to_string(),
            bot: Some(reply.clone()),
            rule_id: Some(rule.id.clone()),
            escalate: false,
        });
        Response {
            reply: Some(reply),
            confidence,
            rule_id: Some(rule.id.clone()),
            escalate: false,
            latency_us: started.elapsed().as_micros(),
        }
    }
}

/// Priority band score in `[0, 1]` for priorities below the safety band.
/// Bucketed (like PyBot's bands) so band differences actually move the score.
fn priority_score(priority: i32) -> f32 {
    if priority >= 8000 {
        1.0
    } else if priority >= 7000 {
        0.9
    } else if priority >= 1000 {
        0.7
    } else if priority >= 300 {
        0.55
    } else if priority >= 0 {
        0.4
    } else if priority >= -450 {
        0.2
    } else {
        0.05
    }
}

fn extract_slots(
    compiled: &CompiledRule,
    normalized_text: &str,
    raw_lower: &str,
) -> HashMap<String, String> {
    let mut slots = HashMap::new();
    for ex in &compiled.extractors {
        // Normalized text first (the documented contract); fall back to
        // the lowercased raw line per extractor — some values (emails)
        // cannot survive normalization, where `@`/`.` are delimiters.
        let captured = ex
            .regex
            .captures(normalized_text)
            .and_then(|caps| caps.get(ex.group))
            .or_else(|| ex.regex.captures(raw_lower).and_then(|caps| caps.get(ex.group)));
        if let Some(m) = captured {
            let value = m.as_str().trim();
            if !value.is_empty() {
                slots.insert(ex.slot.clone(), value.to_string());
            }
        }
    }
    slots
}

/// All token n-grams of 2..=max_words words in the normalized input.
fn token_ngrams(tokens: &[String], max_words: usize) -> HashSet<String> {
    let mut out: HashSet<String> = HashSet::new();
    if max_words < 2 || tokens.len() < 2 {
        return out;
    }
    let cap = max_words.min(MAX_NGRAM_WORDS);
    for n in 2..=cap {
        if n > tokens.len() {
            break;
        }
        for i in 0..=(tokens.len() - n) {
            out.insert(tokens[i..i + n].join(" "));
        }
    }
    out
}

/// True if a normalized term (single token, or a space-delimited phrase)
/// is present in the normalized input. Multi-word terms up to the n-gram
/// cap resolve against the per-turn n-gram set; longer ones fall back to
/// a boundary-checked substring search.
fn term_present(
    term: &str,
    normalized_text: &str,
    token_set: &HashSet<&str>,
    ngram_set: &HashSet<String>,
) -> bool {
    if term.contains(' ') {
        if term.split_whitespace().count() <= MAX_NGRAM_WORDS {
            ngram_set.contains(term)
        } else {
            phrase_in_text(normalized_text, term)
        }
    } else {
        token_set.contains(term)
    }
}

fn phrase_in_text(text: &str, phrase: &str) -> bool {
    for (start, _) in text.match_indices(phrase) {
        let end = start + phrase.len();
        let before_ok = text[..start].chars().last().map_or(true, |c| c == ' ');
        let after_ok = text[end..].chars().next().map_or(true, |c| c == ' ');
        if before_ok && after_ok {
            return true;
        }
    }
    false
}

/// True if any over-long `avoid` term matches — the rule is disqualified
/// this turn. (Shorter avoid terms are handled by the inverted indexes
/// and the per-turn `disqualified` set.)
fn is_avoided_long(compiled: &CompiledRule, text: &str) -> bool {
    compiled.avoid_long_terms.iter().any(|t| phrase_in_text(text, t))
}

/// Evaluate `all_of` groups: every group must have every term present.
/// Returns `(satisfied, distinct_present_term_count)` for coverage scoring.
fn eval_all_of(
    compiled: &CompiledRule,
    text: &str,
    token_set: &HashSet<&str>,
    ngram_set: &HashSet<String>,
) -> (bool, usize) {
    let mut present_terms: HashSet<&str> = HashSet::new();
    for group in &compiled.all_of_groups {
        for term in group {
            if term_present(term, text, token_set, ngram_set) {
                present_terms.insert(term.as_str());
            } else {
                // Early exit: a failed group disqualifies the rule, and
                // its coverage count is irrelevant.
                return (false, 0);
            }
        }
    }
    (true, present_terms.len())
}

/// Evaluate `required_context` against the session (plus this turn's
/// extracted slots for the `slots` conditions). Returns `(satisfied, score)`.
fn eval_context(
    rule: &Rule,
    session: &SessionMemory,
    extracted: &HashMap<String, String>,
) -> (bool, f32) {
    let Some(required) = &rule.required_context else {
        return (true, 0.5); // neutral: no context required, no bonus
    };
    let mut conditions: Vec<bool> = Vec::new();
    for slot in &required.slots {
        let present = extracted.get(slot).is_some_and(|v| !v.is_empty())
            || session.slot(slot).is_some();
        conditions.push(present);
    }
    if let Some(topic) = &required.topic {
        conditions.push(session.active_topic.as_deref() == Some(topic.as_str()));
    }
    if let Some(domain) = &required.previous_domain {
        conditions.push(session.previous_domain.as_deref() == Some(domain.as_str()));
    }
    if conditions.is_empty() {
        return (true, 0.5);
    }
    let met = conditions.iter().filter(|c| **c).count();
    (met == conditions.len(), met as f32 / conditions.len() as f32)
}

/// Apply declarative writes to the session, threading an interpolation
/// context (session + extracted slots, updated as writes land).
fn apply_memory_writes(
    writes: &[MemoryWrite],
    session: &mut SessionMemory,
    context: &mut HashMap<String, String>,
) {
    for write in writes {
        match write {
            MemoryWrite::SetSlot { slot, value } => {
                let v = interpolate(value, context);
                context.insert(slot.clone(), v.clone());
                session.slots.insert(slot.clone(), v);
            }
            MemoryWrite::SetSlotFrom { slot, from_slot } => {
                if let Some(v) = context.get(from_slot).cloned() {
                    context.insert(slot.clone(), v.clone());
                    session.slots.insert(slot.clone(), v);
                }
            }
            MemoryWrite::SetTopic { topic } => {
                session.active_topic = topic.clone();
            }
            MemoryWrite::ClearSlot { slot } => {
                context.remove(slot);
                session.slots.remove(slot);
            }
            MemoryWrite::ClearTopic => {
                session.active_topic = None;
            }
        }
    }
}

/// Replace `{slot}` placeholders from `slots`. Unknown placeholders are
/// left untouched so a missing slot is visible rather than silently blank.
pub fn interpolate(template: &str, slots: &HashMap<String, String>) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let Some(close_rel) = rest[open..].find('}') else {
            out.push_str(&rest[open..]);
            return out;
        };
        let name = &rest[open + 1..open + close_rel];
        if let Some(value) = slots.get(name) {
            out.push_str(value);
        } else {
            out.push_str(&rest[open..=open + close_rel]);
        }
        rest = &rest[open + close_rel + 1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine(json: &str) -> Engine {
        Engine::from_pack_json(json).expect("pack compiles")
    }

    fn sample() -> Engine {
        Engine::from_pack_json(include_str!("../../../examples/sample-pack.json"))
            .expect("sample pack compiles")
    }

    #[test]
    fn duplicate_ids_are_rejected_at_load() {
        let err = Engine::from_pack_json(
            r#"{"rules":[
              {"id":"a.b","domain":"x","responses":["one"]},
              {"id":"a.b","domain":"x","responses":["two"]}
            ]}"#,
        )
        .err()
        .expect("duplicate rejected");
        assert_eq!(err, EngineError::DuplicateRuleId("a.b".to_string()));
    }

    #[test]
    fn invalid_regexes_are_rejected_at_load() {
        let bad_trigger = Engine::from_pack_json(
            r#"{"rules":[{"id":"r","domain":"x","triggers":{"regex":["(["]},"responses":["hi"]}]}"#,
        );
        assert!(matches!(bad_trigger, Err(EngineError::InvalidRegex { .. })));

        let bad_extractor = Engine::from_pack_json(
            r#"{"rules":[{"id":"r","domain":"x","slot_extractors":[{"slot":"s","pattern":"(["}],"responses":["hi"]}]}"#,
        );
        assert!(matches!(bad_extractor, Err(EngineError::InvalidSlotExtractor { .. })));

        let bad_group = Engine::from_pack_json(
            r#"{"rules":[{"id":"r","domain":"x","slot_extractors":[{"slot":"s","pattern":"(a)","group":2}],"responses":["hi"]}]}"#,
        );
        assert!(matches!(bad_group, Err(EngineError::InvalidSlotExtractor { .. })));
    }

    #[test]
    fn safety_band_wins_outright_and_never_escalates() {
        let e = engine(
            r#"{"rules":[
              {"id":"safety.fire","domain":"safety","priority":9300,
               "triggers":{"keywords":["fire"]},"responses":["Get out now."]},
              {"id":"safety.smoke","domain":"safety","priority":9100,
               "triggers":{"phrases":["smoke alarm"]},"responses":["Check the alarm."]},
              {"id":"chat.fire","domain":"chat","priority":300,
               "triggers":{"keywords":["fire"]},"responses":["Nice campfire chat."]}
            ]}"#,
        )
        .with_threshold(0.99); // even an impossible threshold cannot stop safety
        let mut s = SessionMemory::new();
        let r = e.respond(&mut s, "fire fire fire");
        assert_eq!(r.rule_id.as_deref(), Some("safety.fire"), "highest-priority safety wins");
        assert_eq!(r.reply.as_deref(), Some("Get out now."));
        assert!(!r.escalate);
        assert_eq!(r.confidence, 1.0);
    }

    #[test]
    fn multi_turn_name_memory_and_slot_interpolation() {
        let e = sample();
        let mut s = SessionMemory::new();
        let r1 = e.respond(&mut s, "my name is sam");
        assert_eq!(r1.reply.as_deref(), Some("Nice to meet you, sam."));
        assert_eq!(s.slot("user_name"), Some("sam"));
        let r2 = e.respond(&mut s, "what is my name");
        assert_eq!(r2.rule_id.as_deref(), Some("identity.recall-name"));
        assert_eq!(r2.reply.as_deref(), Some("Your name is sam."));
    }

    #[test]
    fn budget_slot_round_trip() {
        let e = sample();
        let mut s = SessionMemory::new();
        assert_eq!(
            e.respond(&mut s, "my budget is 500").reply.as_deref(),
            Some("Budget noted: 500.")
        );
        assert_eq!(
            e.respond(&mut s, "what is my budget").reply.as_deref(),
            Some("Your budget is 500.")
        );
    }

    #[test]
    fn carried_topic_followup_requires_session_topic() {
        let e = sample();
        // Fresh session: the follow-up rule's required_context fails.
        let mut fresh = SessionMemory::new();
        let r = e.respond(&mut fresh, "how long does it take");
        assert!(r.escalate, "no carried topic, no answer: {:?}", r);

        // After a cooking turn sets the topic, the same line resolves.
        let mut s = SessionMemory::new();
        e.respond(&mut s, "how do i cook rice");
        assert_eq!(s.active_topic.as_deref(), Some("cooking"));
        let r2 = e.respond(&mut s, "how long does it take");
        assert_eq!(r2.rule_id.as_deref(), Some("cooking.how-long-rice"));
        assert!(r2.reply.unwrap().contains("12 minutes"));
    }

    #[test]
    fn no_repeat_pools_out_the_repeated_reply() {
        let e = sample();
        let mut s = SessionMemory::new();
        assert_eq!(e.respond(&mut s, "hello").reply.as_deref(), Some("Hello!"));
        // Same greeting again: greeting.hello would repeat verbatim, so the
        // runner-up (chat.hey-alt) takes this turn.
        let r2 = e.respond(&mut s, "hello");
        assert_eq!(r2.rule_id.as_deref(), Some("chat.hey-alt"));
        assert_eq!(r2.reply.as_deref(), Some("Hey there."));
        // Third time: "Hello!" is fresh again relative to the last reply.
        assert_eq!(e.respond(&mut s, "hello").reply.as_deref(), Some("Hello!"));
    }

    #[test]
    fn out_of_domain_escalates_without_writes() {
        let e = sample();
        let mut s = SessionMemory::new();
        let r = e.respond(&mut s, "quantum flux capacitor");
        assert!(r.escalate);
        assert_eq!(r.reply, None);
        assert_eq!(r.rule_id, None);
        assert_eq!(r.confidence, 0.0);
        assert!(s.slots.is_empty() && s.active_topic.is_none());
    }

    #[test]
    fn below_threshold_escalation_applies_no_memory_writes() {
        let e = engine(
            r#"{"rules":[
              {"id":"x.y","domain":"x","priority":7000,"topic":"x",
               "triggers":{"keywords":["zebra"]},"responses":["stripes"],
               "memory_writes":[{"op":"set_slot","slot":"seen","value":"yes"},
                                {"op":"set_topic","topic":"x"}]}
            ]}"#,
        )
        .with_threshold(0.99);
        let mut s = SessionMemory::new();
        let r = e.respond(&mut s, "zebra");
        assert!(r.escalate);
        assert!(r.confidence < 0.99);
        assert!(s.slots.is_empty(), "loser/escalated writes must not land");
        assert_eq!(s.active_topic, None);
        assert_eq!(s.previous_domain, None);
        assert_eq!(s.turns.len(), 1);
        assert!(s.turns[0].escalate);
    }

    #[test]
    fn ambiguous_tie_escalates_via_margin() {
        // Two identical rules: top score is decent but the margin is zero,
        // which pulls confidence below the default threshold.
        let rule = |id: &str| {
            format!(
                r#"{{"id":"{id}","domain":"x","triggers":{{"keywords":["alpha","bravo","charlie","delta"]}},"responses":["same"],"memory_writes":[{{"op":"set_slot","slot":"seen","value":"{id}"}}]}}"#
            )
        };
        let e = engine(&format!(r##"{{"rules":[{},{}]}}"##, rule("a.one"), rule("a.two")));
        let mut s = SessionMemory::new();
        let r = e.respond(&mut s, "alpha");
        assert!(r.escalate, "tied candidates must abstain, got {:?}", r);
        assert!(s.slots.is_empty());
    }

    #[test]
    fn typo_tolerance_matches_hello() {
        let e = sample();
        let mut s = SessionMemory::new();
        let r = e.respond(&mut s, "helo");
        assert_eq!(r.rule_id.as_deref(), Some("greeting.hello"));
    }

    #[test]
    fn seeded_response_choice_is_deterministic() {
        let pack = r#"{"rules":[{"id":"x.y","domain":"x",
            "triggers":{"keywords":["hello"]},
            "responses":["one","two","three"]}]}"#;
        let reply_for = |seed: Option<u64>| {
            let e = engine(pack).with_seed(seed);
            let mut s = SessionMemory::new();
            e.respond(&mut s, "hello").reply.expect("reply")
        };
        assert_eq!(reply_for(None), "one", "unseeded picks the first template");
        let a = reply_for(Some(42));
        let b = reply_for(Some(42));
        assert_eq!(a, b, "same seed + same history = same reply");
        assert!(["one", "two", "three"].contains(&a.as_str()));
    }

    #[test]
    fn interpolation_leaves_unknown_slots_visible() {
        let mut slots = HashMap::new();
        slots.insert("name".to_string(), "sam".to_string());
        assert_eq!(interpolate("hi {name}, {missing}!", &slots), "hi sam, {missing}!");
        assert_eq!(interpolate("no placeholders", &slots), "no placeholders");
        assert_eq!(interpolate("open {", &slots), "open {");
    }

    #[test]
    fn phrase_dedup_shares_one_pattern_across_owners() {
        let e = engine(
            r#"{"rules":[
              {"id":"a.one","domain":"x","priority":100,
               "triggers":{"phrases":["good morning","good morning"]},"responses":["one"]},
              {"id":"a.two","domain":"x","priority":0,
               "triggers":{"phrases":["good morning"]},"responses":["two"]}
            ]}"#,
        );
        assert_eq!(e.phrase_owners.len(), 1, "duplicate phrases compile once");
        assert_eq!(e.phrase_owners[0].len(), 2, "both rules own the shared pattern");
        let mut s = SessionMemory::new();
        let r = e.respond(&mut s, "good morning");
        assert_eq!(r.rule_id.as_deref(), Some("a.one"));
    }

    #[test]
    fn all_of_requires_every_term_and_avoid_disqualifies() {
        let e = engine(
            r#"{"rules":[
              {"id":"river.bank","domain":"geo",
               "triggers":{"keywords":["bank"],"all_of":[["river","bank"]],"avoid":["fishing"]},
               "responses":["riverbank"]},
              {"id":"bank.only","domain":"geo",
               "triggers":{"keywords":["bank"]},"responses":["bank"]}
            ]}"#,
        );
        let mut s = SessionMemory::new();
        let r = e.respond(&mut s, "river bank");
        assert_eq!(r.rule_id.as_deref(), Some("river.bank"), "all_of satisfied: {r:?}");

        let mut s = SessionMemory::new();
        let r = e.respond(&mut s, "bank account");
        assert_eq!(r.rule_id.as_deref(), Some("bank.only"), "all_of unsatisfied (no river)");

        let mut s = SessionMemory::new();
        let r = e.respond(&mut s, "river bank fishing");
        assert_eq!(r.rule_id.as_deref(), Some("bank.only"), "avoid disqualifies river.bank");
    }

    #[test]
    fn all_of_only_rules_match_via_terms_and_phrases() {
        // Single-token terms arrive via the inverted all_of token index.
        let e = engine(
            r#"{"rules":[{"id":"dur","domain":"x",
               "triggers":{"all_of":[["how","long"]]},"responses":["a while"]}]}"#,
        );
        let mut s = SessionMemory::new();
        assert_eq!(e.respond(&mut s, "how long does it take").reply.as_deref(), Some("a while"));
        let mut s = SessionMemory::new();
        assert!(e.respond(&mut s, "how much is it").escalate);

        // A multi-word term arrives via the always-evaluated phrase rules.
        let e = engine(
            r#"{"rules":[{"id":"dur2","domain":"x",
               "triggers":{"all_of":[["how long"]]},"responses":["a bit"]}]}"#,
        );
        let mut s = SessionMemory::new();
        assert_eq!(e.respond(&mut s, "how long does it take").reply.as_deref(), Some("a bit"));
        let mut s = SessionMemory::new();
        assert!(e.respond(&mut s, "how much is it").escalate);
    }

    #[test]
    fn email_extractor_falls_back_to_raw_line() {
        // "@"/"." are delimiters in the normalized line, so an email can
        // only be captured from the raw (lowercased) input.
        let e = engine(
            r#"{"rules":[{"id":"account.set-email","domain":"account",
               "triggers":{"phrases":["my email is"]},
               "slot_extractors":[{"slot":"email","pattern":"([a-z0-9._%+-]+@[a-z0-9.-]+\\.[a-z]{2,})"}],
               "responses":["Email noted: {email}"],
               "memory_writes":[{"op":"set_slot_from","slot":"email","from_slot":"email"}]}]}"#,
        );
        let mut s = SessionMemory::new();
        let r = e.respond(&mut s, "my email is John.Doe@Example.COM");
        assert_eq!(r.reply.as_deref(), Some("Email noted: john.doe@example.com"));
        assert_eq!(s.slot("email"), Some("john.doe@example.com"));
    }

    #[test]
    fn latency_is_recorded() {
        let e = sample();
        let mut s = SessionMemory::new();
        let r = e.respond(&mut s, "hello");
        assert!(r.latency_us > 0, "latency_us should be measured, got {}", r.latency_us);
    }

    #[test]
    fn rule_priority_is_read_only_introspection() {
        let e = engine(
            r#"{"rules":[
                {"id":"safety.x","domain":"safety","priority":9600,"responses":["stop"]},
                {"id":"chat.y","domain":"chat","responses":["hey"]}
            ]}"#,
        );
        assert_eq!(e.rule_priority("safety.x"), Some(9600));
        assert_eq!(e.rule_priority("chat.y"), Some(0));
        assert_eq!(e.rule_priority("missing"), None);
    }
}
