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

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;
use std::path::Path;
use std::time::Instant;

use serde::{Deserialize, Serialize};

use aho_corasick::{AhoCorasick, MatchKind};
use regex::{Regex, RegexSet};

use crate::normalizer::{normalize_term, normalize_with_context, Cooc, TypoIndex};
use crate::{MemoryWrite, Rule, RulePack, SlotExtractor, ToolCallSpec, Triggers};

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
    /// A rule's `tool_call` specification is invalid (e.g. empty name).
    InvalidToolCall(String),
    /// A `.lily` binary pack could not be encoded.
    Encode(String),
    /// A `.lily` binary pack failed validation (bad magic, version, checksum, or payload).
    Decode(String),
    /// Filesystem error reading or writing a pack file.
    Io(String),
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
            EngineError::InvalidToolCall(id) => {
                write!(f, "rule {id} has an invalid tool_call (name must not be empty)")
            }
            EngineError::Encode(m) => write!(f, "cannot encode .lily pack: {m}"),
            EngineError::Decode(m) => write!(f, "invalid .lily pack: {m}"),
            EngineError::Io(m) => write!(f, "{m}"),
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

/// A deterministic, structured tool call emitted by a winning rule.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    /// Deterministic id derived from rule, turn, input and arguments.
    pub id: String,
    /// Tool/function name from the rule's `tool_call.name`.
    pub name: String,
    /// Interpolated arguments (templates resolved from merged slots).
    pub arguments: BTreeMap<String, String>,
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
    /// Deterministic tool call emitted when the winning rule has `tool_call`
    /// and all its `required_slots` are present; otherwise `None`.
    pub tool_call: Option<ToolCall>,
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
    /// Source regex patterns (retained: `rule.triggers` is stripped after
    /// compile, and the `.lily` writer needs them to re-emit the pack).
    regex_patterns: Vec<String>,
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
    /// Dedup phrase table in pattern-id order (index `i` fed automaton
    /// pattern `i`). Retained so `.lily` saves can re-emit it; the live
    /// automaton owns matching.
    phrases: Vec<String>,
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
    /// Neighbor co-occurrence pairs from the pack's own term groups
    /// (all_of groups + phrase neighbors). Not serialized — rebuilt from the
    /// retained groups at every load. Powers the context-aware ambiguity
    /// tiebreak; consulted only when a token is genuinely ambiguous.
    cooc: Cooc,
    /// Vocabulary words the pack itself vouches for: members of multi-word
    /// groups/phrases (the cooc pairs) plus words >=2 rules declare. Gates
    /// typo correction (issue #12): a LONE keyword — a mined misspelling like
    /// "nneed" — is never a correction target, so "need" is never inverted
    /// into it. Empty = pack has no such structure: gate off. Not serialized.
    support: HashSet<Box<str>>,
    threshold: f32,
    seed: Option<u64>,
}

/// Magic bytes identifying `.lily` binary packs.
const LILY_MAGIC: &[u8; 4] = b"LILY";

/// True when `bytes` look like a `.lily` pack (magic-byte sniffing).
/// Used by loaders to pick the binary path without trusting file extensions.
///
/// Requires at least the full 14-byte header (magic + version + payload
/// length + FNV-1a checksum): a JSON pack that merely *starts* with the
/// `LILY` characters is still JSON, and 13 bytes can never be a complete
/// envelope.
pub fn is_lily_bytes(bytes: &[u8]) -> bool {
    bytes.len() >= 4 + 2 + 4 + 4 && &bytes[..LILY_MAGIC.len()] == LILY_MAGIC
}
/// Current `.lily` container format version (v2 adds `ToolCallSpec`).
const LILY_FORMAT_VERSION: u16 = 2;
/// Header size: magic(4) + version u16le(2) + payload len u32le(4) + FNV-1a u32le(4).
const LILY_HEADER_LEN: usize = 4 + 2 + 4 + 4;

/// FNV-1a 32-bit checksum (integrity check for the payload; no extra deps).
fn fnv1a32(bytes: &[u8]) -> u32 {
    let mut hash: u32 = 0x811c_9dc5;
    for &b in bytes {
        hash ^= b as u32;
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

/// Serializable snapshot of a compiled engine: all rule data plus every
/// precomputed index. The live automaton/`RegexSet`s/`Regex`es are rebuilt
/// from the stored patterns on load (same builder settings as `from_pack`,
/// so matching behavior is identical).
/// Bincode-friendly mirror of [`Rule`] with no `skip_serializing_if`
/// attributes (bincode's derived `Deserialize` unconditionally expects every
/// field, so conditionally-skipped fields desync the stream). The public
/// JSON format in `lib.rs` is untouched.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredRule {
    id: String,
    domain: String,
    priority: i32,
    topic: Option<String>,
    no_repeat: bool,
    required_context: Option<StoredRequiredContext>,
    slot_extractors: Vec<SlotExtractor>,
    responses: Vec<String>,
    confidence_weight: f32,
    tool_call: Option<StoredToolCall>,
}

/// Bincode-friendly mirror of [`ToolCallSpec`] (see [`StoredRule`]).
#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredToolCall {
    name: String,
    arguments: BTreeMap<String, String>,
    required_slots: Vec<String>,
    missing_slot_reply: Option<String>,
}

/// Bincode-friendly mirror of [`RequiredContext`] (see [`StoredRule`]).
#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredRequiredContext {
    slots: Vec<String>,
    topic: Option<String>,
    previous_domain: Option<String>,
}

impl StoredRule {
    fn from_rule(rule: &Rule) -> Self {
        Self {
            id: rule.id.clone(),
            domain: rule.domain.clone(),
            priority: rule.priority,
            topic: rule.topic.clone(),
            no_repeat: rule.no_repeat,
            required_context: rule.required_context.as_ref().map(|c| StoredRequiredContext {
                slots: c.slots.clone(),
                topic: c.topic.clone(),
                previous_domain: c.previous_domain.clone(),
            }),
            slot_extractors: rule.slot_extractors.clone(),
            responses: rule.responses.clone(),
            confidence_weight: rule.confidence_weight,
            tool_call: rule.tool_call.as_ref().map(|t| StoredToolCall {
                name: t.name.clone(),
                arguments: t.arguments.clone(),
                required_slots: t.required_slots.clone(),
                missing_slot_reply: t.missing_slot_reply.clone(),
            }),
        }
    }

    fn into_rule(self, memory_writes: Vec<crate::MemoryWrite>) -> Rule {
        Rule {
            id: self.id,
            domain: self.domain,
            priority: self.priority,
            topic: self.topic,
            no_repeat: self.no_repeat,
            triggers: Triggers::default(),
            required_context: self.required_context.map(|c| crate::RequiredContext {
                slots: c.slots,
                topic: c.topic,
                previous_domain: c.previous_domain,
            }),
            slot_extractors: self.slot_extractors,
            responses: self.responses,
            confidence_weight: self.confidence_weight,
            memory_writes,
            tool_call: self.tool_call.map(|t| ToolCallSpec {
                name: t.name,
                arguments: t.arguments,
                required_slots: t.required_slots,
                missing_slot_reply: t.missing_slot_reply,
            }),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CompiledPack {
    format_version: u16,
    // NOTE: `memory_writes` and rules live apart (see `StoredRule`):
    // bincode 1.x cannot deserialize serde's internally-tagged enums or
    // structs with `skip_serializing_if` fields, so plain always-present
    // mirror types are used here. The public JSON format is untouched.
    // public `Rule`/`Triggers`/`RequiredContext` types use
    // `skip_serializing_if`, which bincode's derived `Deserialize`
    // unconditionally expects (skipped fields desync the stream).
    rules: Vec<StoredRule>,
    /// Per-rule memory writes as compact JSON arrays (parsed back into
    /// `MemoryWrite` on load; avoids a bincode limitation with
    /// internally-tagged enums).
    memory_writes_json: Vec<String>,
    trigger_counts: Vec<usize>,
    all_of_groups: Vec<Vec<Vec<String>>>,
    avoid_long_terms: Vec<Vec<String>>,
    regex_patterns: Vec<Vec<String>>,
    phrases: Vec<String>,
    phrase_owners: Vec<Vec<usize>>,
    keyword_index: HashMap<String, Vec<usize>>,
    allof_token_index: HashMap<String, Vec<usize>>,
    regex_rule_indices: Vec<usize>,
    context_only_indices: Vec<usize>,
    avoid_token_index: HashMap<String, Vec<usize>>,
    avoid_phrase_index: HashMap<String, Vec<usize>>,
    allof_phrase_index: HashMap<String, Vec<usize>>,
    long_allof_rule_indices: Vec<usize>,
    max_avoid_phrase_words: usize,
    max_allof_phrase_words: usize,
    typo_index: TypoIndex,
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
            // Ordinary rules still need at least one response. Rules that
            // emit a tool call may leave `responses` empty (no text reply).
            if rule.responses.is_empty() && rule.tool_call.is_none() {
                return Err(EngineError::EmptyResponses(rule.id.clone()));
            }
            if let Some(tc) = &rule.tool_call {
                if tc.name.trim().is_empty() {
                    return Err(EngineError::InvalidToolCall(rule.id.clone()));
                }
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
            // Regex patterns are retained separately: the `.lily` writer
            // needs them to re-emit the pack (triggers are stripped below).
            let mut rule = rule;
            let regex_patterns = rule.triggers.regex_patterns.clone();
            rule.triggers = Triggers::default();
            rules.push(CompiledRule {
                rule,
                regex_set,
                extractors,
                regex_patterns,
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

        let mut engine = Engine {
            rules,
            phrase_automaton,
            phrase_owners,
            phrases: phrase_patterns,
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
            cooc: Cooc::new(),
            support: HashSet::new(),
            threshold: DEFAULT_THRESHOLD,
            seed: None,
        };
        engine.cooc = Self::build_cooc(&engine.rules, &engine.phrases);
        engine.support = Self::build_support(&engine.keyword_index, &engine.allof_token_index, &engine.cooc);
        Ok(engine)
    }

    /// Neighbor co-occurrence pairs for the context-aware ambiguity
    /// tiebreak: every pair of words inside one `all_of` group, plus adjacent
    /// words of every phrase. Cheap to rebuild — consulted only when a token
    /// is one edit from several vocabulary words.
    fn build_cooc(rules: &[CompiledRule], phrases: &[String]) -> Cooc {
        let mut cooc = Cooc::new();
        let add = |a: &str, b: &str, cooc: &mut Cooc| {
            if a != b {
                cooc.insert((
                    a.to_string().into_boxed_str(),
                    b.to_string().into_boxed_str(),
                ));
                cooc.insert((
                    b.to_string().into_boxed_str(),
                    a.to_string().into_boxed_str(),
                ));
            }
        };
        for rule in rules {
            for group in &rule.all_of_groups {
                for i in 0..group.len() {
                    for term_b in group.iter().skip(i + 1) {
                        for wa in group[i].split_whitespace() {
                            for wb in term_b.split_whitespace() {
                                add(wa, wb, &mut cooc);
                            }
                        }
                    }
                }
            }
        }
        for phrase in phrases {
            let words: Vec<&str> = phrase.split_whitespace().collect();
            for pair in words.windows(2) {
                add(pair[0], pair[1], &mut cooc);
            }
        }
        cooc
    }

    /// Words the pack itself vouches for (issue #12 support gate): every
    /// member of a cooc pair, plus every keyword/all_of token that >=2 rules
    /// declare. A lone keyword — a mined misspelling like "nneed" — is absent
    /// and therefore never a correction target.
    fn build_support(
        keyword_index: &HashMap<String, Vec<usize>>,
        allof_token_index: &HashMap<String, Vec<usize>>,
        cooc: &Cooc,
    ) -> HashSet<Box<str>> {
        let mut support: HashSet<Box<str>> = HashSet::new();
        for (a, b) in cooc {
            support.insert(a.clone());
            support.insert(b.clone());
        }
        for index in [keyword_index, allof_token_index] {
            for (token, owners) in index {
                if owners.len() >= 2 {
                    support.insert(token.clone().into_boxed_str());
                }
            }
        }
        support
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

    /// Read-only introspection: `(id, domain)` pairs for every rule, in
    /// pack order. Used for `/rules` listings without needing the pack JSON.
    pub fn rules_summary(&self) -> Vec<(String, String)> {
        self.rules
            .iter()
            .map(|r| (r.rule.id.clone(), r.rule.domain.clone()))
            .collect()
    }

    /// Read-only introspection: priority of the rule with this id, if any.
    /// Used for UI badges only; matching and scoring are untouched.
    pub fn rule_priority(&self, id: &str) -> Option<i32> {
        self.rules.iter().find(|r| r.rule.id == id).map(|r| r.rule.priority)
    }

    /// Read-only introspection: domain of the rule with this id, if any.
    /// Used for per-domain escalation routing (the server picks the upstream
    /// route by the best-match rule's domain).
    pub fn rule_domain(&self, id: &str) -> Option<&str> {
        self.rules.iter().find(|r| r.rule.id == id).map(|r| r.rule.domain.as_str())
    }

    /// Best-match rule domain for `input`, without touching `session`.
    ///
    /// Used for per-domain escalation routing: an escalated [`Response`]
    /// carries no `rule_id`, so the server re-scores the turn with the
    /// threshold floored to `0.0` on a cloned session to find the domain the
    /// turn *would* have matched. The scratch session is discarded, so the
    /// real session (slots, topic, history) is untouched. Deterministic for a
    /// fixed seed; `None` when no rule matches at all. Only call this when
    /// domain routes are configured — it costs a second scoring pass.
    pub fn candidate_domain(&self, session: &SessionMemory, input: &str) -> Option<String> {
        let probe = self.clone().with_threshold(0.0);
        let mut scratch = session.clone();
        let resp = probe.respond(&mut scratch, input);
        resp.rule_id.and_then(|id| self.rule_domain(&id).map(str::to_string))
    }

    /// Serialize this engine to the `.lily` binary format (pre-indexed,
    /// ready to load without re-running normalization repairs, typo-index
    /// construction, or inverted-index construction).
    pub fn to_lily_bytes(&self) -> Result<Vec<u8>, EngineError> {
        // Mirror rules into the bincode-safe shadow type and keep
        // memory_writes as compact JSON arrays alongside (bincode 1.x
        // cannot round-trip serde's internally-tagged enums, and the
        // public Rule/Triggers types use skip_serializing_if, which
        // bincode's derived Deserialize mishandles).
        let mut rules = Vec::with_capacity(self.rules.len());
        let mut memory_writes_json = Vec::with_capacity(self.rules.len());
        for r in &self.rules {
            let mw = serde_json::to_string(&r.rule.memory_writes)
                .map_err(|e| EngineError::Encode(format!("memory_writes JSON: {e}")))?;
            rules.push(StoredRule::from_rule(&r.rule));
            memory_writes_json.push(mw);
        }
        let pack = CompiledPack {
            format_version: LILY_FORMAT_VERSION,
            rules,
            memory_writes_json,
            trigger_counts: self.rules.iter().map(|r| r.trigger_count).collect(),
            all_of_groups: self.rules.iter().map(|r| r.all_of_groups.clone()).collect(),
            avoid_long_terms: self.rules.iter().map(|r| r.avoid_long_terms.clone()).collect(),
            regex_patterns: self.rules.iter().map(|r| r.regex_patterns.clone()).collect(),
            phrases: self.phrases.clone(),
            phrase_owners: self.phrase_owners.clone(),
            keyword_index: self.keyword_index.clone(),
            allof_token_index: self.allof_token_index.clone(),
            regex_rule_indices: self.regex_rule_indices.clone(),
            context_only_indices: self.context_only_indices.clone(),
            avoid_token_index: self.avoid_token_index.clone(),
            avoid_phrase_index: self.avoid_phrase_index.clone(),
            allof_phrase_index: self.allof_phrase_index.clone(),
            long_allof_rule_indices: self.long_allof_rule_indices.clone(),
            max_avoid_phrase_words: self.max_avoid_phrase_words,
            max_allof_phrase_words: self.max_allof_phrase_words,
            typo_index: self.typo_index.clone(),
        };
        let payload =
            bincode::serialize(&pack).map_err(|e| EngineError::Encode(format!("bincode: {e}")))?;
        if payload.len() > u32::MAX as usize - LILY_HEADER_LEN {
            return Err(EngineError::Encode("pack too large".to_string()));
        }
        let mut out = Vec::with_capacity(LILY_HEADER_LEN + payload.len());
        out.extend_from_slice(LILY_MAGIC);
        out.extend_from_slice(&LILY_FORMAT_VERSION.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&fnv1a32(&payload).to_le_bytes());
        out.extend_from_slice(&payload);
        Ok(out)
    }

    /// Load an engine from `.lily` bytes. Rebuilds the aho-corasick
    /// automaton, per-rule `RegexSet`s and slot regexes from the stored
    /// patterns; everything else is used as-is (no revalidation beyond
    /// structural checks, since the pack was validated at compile time).
    pub fn from_lily_bytes(bytes: &[u8]) -> Result<Self, EngineError> {
        let bad = |msg: String| EngineError::Decode(msg);
        if bytes.len() < LILY_HEADER_LEN {
            return Err(bad(format!("too short ({} bytes)", bytes.len())));
        }
        if &bytes[..4] != LILY_MAGIC {
            return Err(bad("bad magic (not a .lily file)".to_string()));
        }
        let version = u16::from_le_bytes([bytes[4], bytes[5]]);
        if version != LILY_FORMAT_VERSION {
            return Err(bad(format!(
                "unsupported .lily version, please recompile the pack (file version {version}, expected {LILY_FORMAT_VERSION})"
            )));
        }
        let len = u32::from_le_bytes([bytes[6], bytes[7], bytes[8], bytes[9]]) as usize;
        let expected = u32::from_le_bytes([bytes[10], bytes[11], bytes[12], bytes[13]]);
        let payload = bytes.get(LILY_HEADER_LEN..).ok_or_else(|| bad("truncated header".to_string()))?;
        if payload.len() != len {
            return Err(bad(format!(
                "payload length mismatch (header says {len}, file has {})",
                payload.len()
            )));
        }
        if fnv1a32(payload) != expected {
            return Err(bad("checksum mismatch (file is corrupt)".to_string()));
        }
        let pack: CompiledPack =
            bincode::deserialize(payload).map_err(|e| bad(format!("payload decode: {e}")))?;
        if pack.format_version != LILY_FORMAT_VERSION {
            return Err(bad(format!("unsupported payload version {}", pack.format_version)));
        }
        if pack.rules.is_empty() {
            return Err(EngineError::EmptyPack);
        }
        let n = pack.rules.len();
        let lens_ok = pack.trigger_counts.len() == n
            && pack.all_of_groups.len() == n
            && pack.avoid_long_terms.len() == n
            && pack.regex_patterns.len() == n
            && pack.memory_writes_json.len() == n;
        if !lens_ok {
            return Err(bad("per-rule arrays disagree in length".to_string()));
        }
        // Rebuild the automaton deterministically from the stored table.
        let phrase_automaton = if pack.phrases.is_empty() {
            None
        } else {
            Some(
                AhoCorasick::builder()
                    .match_kind(MatchKind::Standard)
                    .build(&pack.phrases)
                    .map_err(|e| bad(format!("phrase automaton: {e}")))?,
            )
        };
        // Rebuild per-rule compiled state.
        let mut rules = Vec::with_capacity(n);
        for i in 0..n {
            let patterns = &pack.regex_patterns[i];
            for pattern in patterns {
                Regex::new(pattern).map_err(|e| {
                    bad(format!("rule {} has invalid regex {pattern:?}: {e}", pack.rules[i].id))
                })?;
            }
            let regex_set = if patterns.is_empty() {
                None
            } else {
                Some(RegexSet::new(patterns).map_err(|e| bad(format!("regex set: {e}")))?)
            };
            let mut extractors = Vec::with_capacity(pack.rules[i].slot_extractors.len());
            for ex in &pack.rules[i].slot_extractors {
                let regex = Regex::new(&ex.pattern).map_err(|e| {
                    bad(format!(
                        "rule {} has invalid extractor {:?}: {e}",
                        pack.rules[i].id, ex.pattern
                    ))
                })?;
                if ex.capture_group >= regex.captures_len() {
                    return Err(bad(format!(
                        "rule {} extractor {:?}: capture group {} out of range",
                        pack.rules[i].id, ex.pattern, ex.capture_group
                    )));
                }
                extractors.push(CompiledExtractor {
                    slot: ex.slot.clone(),
                    regex,
                    group: ex.capture_group,
                });
            }
            let memory_writes: Vec<crate::MemoryWrite> =
                serde_json::from_str(&pack.memory_writes_json[i]).map_err(|e| {
                    bad(format!("rule {} has invalid memory writes: {e}", pack.rules[i].id))
                })?;
            rules.push(CompiledRule {
                rule: pack.rules[i].clone().into_rule(memory_writes),
                regex_set,
                extractors,
                regex_patterns: patterns.clone(),
                all_of_groups: pack.all_of_groups[i].clone(),
                avoid_long_terms: pack.avoid_long_terms[i].clone(),
                trigger_count: pack.trigger_counts[i],
            });
        }
        let mut engine = Engine {
            rules,
            phrase_automaton,
            phrase_owners: pack.phrase_owners,
            phrases: pack.phrases,
            keyword_index: pack.keyword_index,
            allof_token_index: pack.allof_token_index,
            regex_rule_indices: pack.regex_rule_indices,
            context_only_indices: pack.context_only_indices,
            avoid_token_index: pack.avoid_token_index,
            avoid_phrase_index: pack.avoid_phrase_index,
            allof_phrase_index: pack.allof_phrase_index,
            long_allof_rule_indices: pack.long_allof_rule_indices,
            max_avoid_phrase_words: pack.max_avoid_phrase_words,
            max_allof_phrase_words: pack.max_allof_phrase_words,
            typo_index: pack.typo_index,
            cooc: Cooc::new(),
            support: HashSet::new(),
            threshold: DEFAULT_THRESHOLD,
            seed: None,
        };
        engine.cooc = Self::build_cooc(&engine.rules, &engine.phrases);
        engine.support = Self::build_support(&engine.keyword_index, &engine.allof_token_index, &engine.cooc);
        Ok(engine)
    }

    /// Write this engine to `path` in `.lily` binary format.
    pub fn save_lily(&self, path: &Path) -> Result<(), EngineError> {
        let bytes = self.to_lily_bytes()?;
        std::fs::write(path, bytes).map_err(|e| EngineError::Io(format!("cannot write {}: {e}", path.display())))?;
        Ok(())
    }

    /// Load a rule pack from `path`, auto-detecting the format: files
    /// starting with the `LILY` magic bytes load as binary `.lily`,
    /// anything else parses as JSON.
    pub fn from_file(path: &Path) -> Result<Self, EngineError> {
        let bytes = std::fs::read(path).map_err(|e| EngineError::Io(format!("cannot read {}: {e}", path.display())))?;
        if is_lily_bytes(&bytes) {
            Self::from_lily_bytes(&bytes)
        } else {
            let text = std::str::from_utf8(&bytes)
                .map_err(|e| EngineError::Parse(format!("pack is not valid UTF-8 JSON: {e}")))?;
            Self::from_pack_json(text)
        }
    }

    /// Run one turn. See the module docs for the pipeline.
    pub fn respond(&self, session: &mut SessionMemory, input: &str) -> Response {
        let started = Instant::now();
        let normalized = normalize_with_context(input, &self.typo_index, &self.cooc, &self.support);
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
            tool_call: None,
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

        // Tool-call emission happens only after the rule has won (scoring,
        // safety band, threshold) — matching/scoring above is untouched.
        let mut tool_call: Option<ToolCall> = None;
        let reply: Option<String>;
        if let Some(spec) = &rule.tool_call {
            let missing = spec
                .required_slots
                .iter()
                .any(|slot| merged.get(slot).map_or(true, |v| v.is_empty()));
            if missing {
                // Do not emit the tool call: ask for the missing slot instead
                // and keep the turn a normal non-escalating hit so the user
                // can supply it next turn.
                let text = spec
                    .missing_slot_reply
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .map(|tpl| interpolate(tpl, &merged))
                    .unwrap_or_else(|| self.render(cand.idx, &merged, turn_index));
                reply = Some(text);
            } else {
                let arguments = spec
                    .arguments
                    .iter()
                    .map(|(k, tpl)| (k.clone(), interpolate(tpl, &merged)))
                    .collect::<BTreeMap<_, _>>();
                let id = tool_call_id(&rule.id, turn_index, input, &arguments);
                tool_call = Some(ToolCall {
                    id,
                    name: spec.name.clone(),
                    arguments,
                });
                // A tool rule may omit `responses` (reply: None); when it
                // explicitly provides non-empty text, include it as content.
                let rendered = if rule.responses.is_empty() {
                    String::new()
                } else {
                    self.render(cand.idx, &merged, turn_index)
                };
                reply = if rendered.is_empty() { None } else { Some(rendered) };
            }
        } else {
            reply = Some(self.render(cand.idx, &merged, turn_index));
        }

        session.previous_domain = Some(rule.domain.clone());
        session.last_bot_reply = reply.clone();
        session.turns.push(Turn {
            user: input.to_string(),
            bot: reply.clone(),
            rule_id: Some(rule.id.clone()),
            escalate: false,
        });
        Response {
            reply,
            confidence,
            rule_id: Some(rule.id.clone()),
            escalate: false,
            latency_us: started.elapsed().as_micros(),
            tool_call,
        }
    }
}

/// Deterministic tool-call id: FNV-1a 64 over rule id, turn, input, and
/// resolved arguments, formatted as `call_sl_<16 hex>`.
fn tool_call_id(
    rule_id: &str,
    turn_index: usize,
    input: &str,
    arguments: &BTreeMap<String, String>,
) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut feed = |bytes: &[u8]| {
        for &b in bytes {
            hash ^= b as u64;
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    feed(rule_id.as_bytes());
    feed(b"\0");
    feed(&(turn_index as u64).to_le_bytes());
    feed(b"\0");
    feed(input.as_bytes());
    for (k, v) in arguments {
        feed(b"\0");
        feed(k.as_bytes());
        feed(b"=");
        feed(v.as_bytes());
    }
    format!("call_sl_{hash:016x}")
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

    /// Issue #12: a mined misspelling is a LONE keyword; the corrector must
    /// never invert the correct word into it. Pre-fix, "assistance" was
    /// corrected to "assikstance" and a safe abstain became a wrong answer.
    #[test]
    fn lone_misspelled_keyword_is_not_a_correction_target() {
        // two rules so the pack has structure; the misspelling is declared by
        // exactly one rule and pairs with nothing
        let pack = r#"{"rules":[
            {"id":"pay.methods","domain":"pay",
             "triggers":{"keywords":["nneed","payment"],"phrases":["payment methods"]},
             "responses":["methods"]},
            {"id":"ship.track","domain":"ship",
             "triggers":{"keywords":["track","parcel"],"phrases":["track parcel"]},
             "responses":["track"]} ]}"#;
        let e = engine(pack);
        // the misspelling typed AS the misspelling still hits (it is in vocab)
        let mut s1 = SessionMemory::new();
        assert_eq!(e.respond(&mut s1, "i nneed payment").rule_id.as_deref(), Some("pay.methods"));
        // the CORRECT word is never inverted into the lone misspelling
        let mut s2 = SessionMemory::new();
        let r = e.respond(&mut s2, "i need to track my parcel");
        assert_eq!(r.rule_id.as_deref(), Some("ship.track"), "need must not become nneed");
        // and with no other evidence the turn stays a safe abstain
        let mut s3 = SessionMemory::new();
        let r = e.respond(&mut s3, "i need help");
        assert!(r.escalate, "no rule owns 'need' — abstain, don't guess");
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

    #[test]
    fn rule_domain_is_read_only_introspection() {
        let e = engine(
            r#"{"rules":[
                {"id":"billing.invoice","domain":"billing","responses":["inv"]}
            ]}"#,
        );
        assert_eq!(e.rule_domain("billing.invoice"), Some("billing"));
        assert_eq!(e.rule_domain("missing"), None);
    }

    #[test]
    fn candidate_domain_matches_escalated_turn_without_side_effects() {
        // `confidence_weight` 0.5 keeps the billing rule a live candidate
        // that can never clear the 0.99 bar: the turn escalates with
        // `rule_id: None`, but the domain probe still finds "billing".
        let e = engine(
            r#"{"rules":[
                {"id":"billing.invoice","domain":"billing",
                 "triggers":{"keywords":["invoice"]},"confidence_weight":0.5,
                 "responses":["Invoice noted."]},
                {"id":"chat.hi","domain":"chat",
                 "triggers":{"keywords":["hello"]},"responses":["hi"]}
            ]}"#,
        )
        .with_threshold(0.99);
        let mut s = SessionMemory::new();
        let r = e.respond(&mut s, "where is my invoice");
        assert!(r.escalate, "expected an escalated turn, got {r:?}");
        assert_eq!(r.rule_id, None, "escalated responses carry no rule id");

        let before = s.clone();
        let first = e.candidate_domain(&s, "where is my invoice");
        let second = e.candidate_domain(&s, "where is my invoice");
        assert_eq!(first, Some("billing".to_string()));
        assert_eq!(first, second, "domain probe must be deterministic");
        assert_eq!(s, before, "domain probe must not mutate the session");

        // A clean hit resolves to its own domain, gibberish to nothing.
        let easy = e.clone().with_threshold(0.0);
        assert_eq!(easy.candidate_domain(&s, "hello there"), Some("chat".to_string()));
        assert_eq!(easy.candidate_domain(&s, "zzqxj wobblefnord quux"), None);
    }

    fn lily_roundtrip(json: &str) -> Engine {
        let e = Engine::from_pack_json(json).expect("pack compiles");
        let bytes = e.to_lily_bytes().expect("lily encode");
        assert!(bytes.starts_with(b"LILY"), "magic header");
        Engine::from_lily_bytes(&bytes).expect("lily decode")
    }

    fn lily_err(bytes: &[u8]) -> EngineError {
        match Engine::from_lily_bytes(bytes) {
            Ok(_) => panic!("expected decode error"),
            Err(e) => e,
        }
    }

    fn response_sig(r: &super::Response) -> (Option<String>, f32, Option<String>, bool) {
        (r.rule_id.clone(), r.confidence, r.reply.clone(), r.escalate)
    }

    #[test]
    fn lily_rejects_bad_magic() {
        let err = lily_err(b"JSON{\"rules\":[]}");
        assert!(matches!(err, EngineError::Decode(_)), "got {err:?}");
    }

    #[test]
    fn lily_rejects_truncated_input() {
        assert!(matches!(Engine::from_lily_bytes(b"LIL"), Err(EngineError::Decode(_))));
        assert!(matches!(Engine::from_lily_bytes(b"LILY"), Err(EngineError::Decode(_))));
        assert!(matches!(Engine::from_lily_bytes(&[0u8; 13]), Err(EngineError::Decode(_))));
    }

    #[test]
    fn lily_prefix_does_not_misfire_on_json_or_short_bytes() {
        // JSON packs must start with `{`/`[` (serde_json enforces this), so
        // no *valid* pack can begin with `LILY`. What the sniff still has to
        // do: route short `LILY…` fragments to the binary decoder, which
        // rejects them with a clear "too short" error rather than a
        // misleading parse error.
        assert!(!super::is_lily_bytes(b"LILY{\"rules\""));
        assert!(!super::is_lily_bytes(b"LILY{\"rules\""));
        assert!(matches!(
            Engine::from_lily_bytes(b"LILY{\"rules\""),
            Err(EngineError::Decode(_))
        ));
    }

    #[test]
    fn lily_rejects_wrong_version() {
        let e = sample();
        let mut bytes = e.to_lily_bytes().expect("encode");
        bytes[4] = 0xFF;
        bytes[5] = 0xFF;
        let err = lily_err(&bytes);
        assert!(matches!(err, EngineError::Decode(_)), "got {err:?}");
    }

    #[test]
    fn lily_rejects_corrupt_payload() {
        let e = sample();
        let mut bytes = e.to_lily_bytes().expect("encode");
        let last = bytes.len() - 1;
        bytes[last] ^= 0xFF;
        let err = lily_err(&bytes);
        assert!(matches!(err, EngineError::Decode(_)), "got {err:?}");
    }

    #[test]
    fn lily_rejects_truncated_payload() {
        let e = sample();
        let mut bytes = e.to_lily_bytes().expect("encode");
        bytes.truncate(bytes.len() - 1);
        let err = lily_err(&bytes);
        assert!(matches!(err, EngineError::Decode(_)), "got {err:?}");
    }

    #[test]
    fn lily_rejects_empty_pack() {
        // An empty-rules pack can never come out of from_pack (rejected at
        // compile), so hand-build the envelope to prove the loader refuses it.
        let pack = CompiledPack {
            format_version: super::LILY_FORMAT_VERSION,
            rules: vec![],
            memory_writes_json: vec![],
            trigger_counts: vec![],
            all_of_groups: vec![],
            avoid_long_terms: vec![],
            regex_patterns: vec![],
            phrases: vec![],
            phrase_owners: vec![],
            keyword_index: Default::default(),
            allof_token_index: Default::default(),
            regex_rule_indices: vec![],
            context_only_indices: vec![],
            avoid_token_index: Default::default(),
            avoid_phrase_index: Default::default(),
            allof_phrase_index: Default::default(),
            long_allof_rule_indices: vec![],
            max_avoid_phrase_words: 0,
            max_allof_phrase_words: 0,
            typo_index: super::TypoIndex::new(Vec::<&str>::new()),
        };
        let payload = bincode::serialize(&pack).expect("encode test pack");
        let mut bytes = Vec::new();
        bytes.extend_from_slice(super::LILY_MAGIC);
        bytes.extend_from_slice(&super::LILY_FORMAT_VERSION.to_le_bytes());
        bytes.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&super::fnv1a32(&payload).to_le_bytes());
        bytes.extend_from_slice(&payload);
        let err = lily_err(&bytes);
        assert!(matches!(err, EngineError::EmptyPack), "got {err:?}");
    }

    /// Hand-written pack exercising every trigger/index kind the format
    /// must preserve: keywords, multi-word phrases (aho-corasick),
    /// regexes, slot extractors, all_of groups, avoid lists, priority
    /// bands, no_repeat, and required context.
    const LILY_FEATURE_PACK: &str = r#"{"rules":[
        {"id":"safety.fire","domain":"safety","priority":9300,
         "triggers":{"keywords":["fire"],"phrases":["house fire"]},
         "responses":["Get out now."]},
        {"id":"greet.hello","domain":"greet","priority":100,
         "triggers":{"keywords":["hi","hello"],"phrases":["good morning"]},
         "responses":["Hello!","Hi there!"]},
        {"id":"orders.track","domain":"orders","priority":500,
         "triggers":{"phrases":["track my order"],"regex":["order\\s+[A-Z0-9-]+"]},
         "slot_extractors":[{"slot":"order_id","pattern":"\\b([a-z]+-\\d+)\\b","group":1}],
         "memory_writes":[{"op":"set_slot_from","slot":"order_id","from_slot":"order_id"}],
         "responses":["Order {order_id} is on its way."]},
        {"id":"billing.paid","domain":"billing","priority":400,
         "triggers":{"keywords":["paid"],"phrases":["i already paid","already paid"]},
         "avoid":["refund"],
         "responses":["Noted as paid."]},
        {"id":"plan.cheap","domain":"plan","priority":200,
         "triggers":{"keywords":["plan"]},
         "all_of":[["cheap","plan"],["switch","plan"]],
         "responses":["The cheap plan is $5."]},
        {"id":"chat.fallback","domain":"chat",
         "triggers":{"keywords":["blah"]},
         "responses":["Hmm."]}
    ]}"#;

    #[test]
    fn lily_feature_pack_roundtrip_identical() {
        let json_engine = Engine::from_pack_json(LILY_FEATURE_PACK).expect("pack compiles");
        let lily_engine = lily_roundtrip(LILY_FEATURE_PACK);
        assert_eq!(lily_engine.rule_count(), json_engine.rule_count());

        let script = [
            "fire fire",                    // safety band wins outright
            "hi there",                     // greeting (first template)
            "track my order XY-99",               // slot extraction + interpolation
            "i already paid in full",       // avoid[] does not trigger here
            "i want a refund",              // avoid[] kills billing.paid
            "cheap plan switch",            // all_of group
            "zzzznotaword",                 // escalate: true
            "hello again",                  // still fine after escalation
        ];
        let mut sj = SessionMemory::new();
        let mut sl = SessionMemory::new();
        for input in script {
            let a = json_engine.respond(&mut sj, input);
            let b = lily_engine.respond(&mut sl, input);
            assert_eq!(response_sig(&a), response_sig(&b), "input: {input:?}");
        }
        // Slots captured identically on both sides.
        assert_eq!(sj.slot("order_id"), Some("xy-99"));
        assert_eq!(sl.slot("order_id"), Some("xy-99"));
    }

    #[test]
    fn lily_domain_pack_parity_across_eval_suite() {
        let json_text = include_str!("../../../examples/domain-support-50.json");
        let json_engine = Engine::from_pack_json(json_text).expect("domain pack compiles");
        let bytes = json_engine.to_lily_bytes().expect("lily encode");
        let lily_engine = Engine::from_lily_bytes(&bytes).expect("lily decode");

        let evals = include_str!("../../../examples/domain-support-evals.jsonl");
        let mut turns = 0usize;
        for (lineno, line) in evals.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let case: serde_json::Value =
                serde_json::from_str(line).unwrap_or_else(|e| panic!("evals line {}: {e}", lineno + 1));
            let inputs: Vec<String> = match case.get("turns") {
                Some(serde_json::Value::Array(turns)) => turns
                    .iter()
                    .map(|t| t.get("input").and_then(|v| v.as_str()).unwrap_or("").to_string())
                    .collect(),
                _ => vec![case
                    .get("input")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string()],
            };
            let mut sj = SessionMemory::new();
            let mut sl = SessionMemory::new();
            for input in inputs {
                let a = json_engine.respond(&mut sj, &input);
                let b = lily_engine.respond(&mut sl, &input);
                assert_eq!(response_sig(&a), response_sig(&b), "line {} input {input:?}", lineno + 1);
                turns += 1;
            }
        }
        assert!(turns >= 100, "eval suite should cover many turns, saw {turns}");
    }

    #[test]
    fn lily_save_load_roundtrip_and_from_file_autodetect() {
        let dir = std::env::temp_dir().join(format!("spiderlily-lily-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let lily_path = dir.join("pack.lily");
        let json_path = dir.join("pack.json");

        let engine = sample();
        engine.save_lily(&lily_path).expect("lily save");

        // from_file auto-detects .lily via magic bytes.
        let loaded = Engine::from_file(&lily_path).expect("lily load");
        let mut s1 = SessionMemory::new();
        let mut s2 = SessionMemory::new();
        for input in ["hello", "my name is sam", "what is my name", "zzz-no-match"] {
            let a = engine.respond(&mut s1, input);
            let b = loaded.respond(&mut s2, input);
            assert_eq!(response_sig(&a), response_sig(&b), "input: {input:?}");
        }

        // from_file still parses plain JSON packs.
        std::fs::write(&json_path, r#"{"rules":[{"id":"a.b","domain":"x","responses":["hi"]}]}"#)
            .expect("write json");
        let from_json = Engine::from_file(&json_path).expect("json load");
        assert_eq!(from_json.rule_count(), 1);

        std::fs::remove_dir_all(&dir).ok();
    }

    const TOOL_CALL_PACK: &str = r#"{"rules":[
        {"id":"orders.tool","domain":"orders","priority":3000,
         "triggers":{"phrases":["track my order"],"regex":["\\bord\\s*[0-9]{5}\\b"]},
         "slot_extractors":[{"slot":"order_id","pattern":"(?:ord\\s+)?([0-9]{5})","group":1}],
         "responses":[],
         "tool_call":{"name":"get_order_status",
                      "arguments":{"order_id":"{order_id}","channel":"web"},
                      "required_slots":["order_id"],
                      "missing_slot_reply":"Which order id?"}}
    ]}"#;

    fn tool_response_sig(r: &Response) -> (Option<String>, f32, Option<String>, bool, Option<ToolCall>) {
        (r.rule_id.clone(), r.confidence, r.reply.clone(), r.escalate, r.tool_call.clone())
    }

    #[test]
    fn tool_call_requires_slots_then_emits_interpolated_arguments() {
        let e = engine(TOOL_CALL_PACK);
        let mut s = SessionMemory::new();

        // Turn 1: no order id captured -> missing_slot_reply, no tool call.
        let first = e.respond(&mut s, "track my order");
        assert_eq!(first.rule_id.as_deref(), Some("orders.tool"));
        assert!(!first.escalate);
        assert!(first.tool_call.is_none(), "missing slot must not emit tool_call");
        assert_eq!(first.reply.as_deref(), Some("Which order id?"));

        // Turn 2: slot extracted -> emit the tool call, no reply (responses empty).
        let second = e.respond(&mut s, "ORD-12345");
        assert_eq!(second.rule_id.as_deref(), Some("orders.tool"));
        assert!(!second.escalate);
        assert_eq!(second.reply, None);
        let tc = second.tool_call.expect("tool call emitted");
        assert!(tc.id.starts_with("call_sl_"), "id was {}", tc.id);
        assert_eq!(tc.name, "get_order_status");
        assert_eq!(tc.arguments.get("order_id").map(String::as_str), Some("12345"));
        assert_eq!(tc.arguments.get("channel").map(String::as_str), Some("web"));

        // Deterministic: replaying the same turns yields the same call id.
        let mut s2 = SessionMemory::new();
        let _ = e.respond(&mut s2, "track my order");
        let again = e.respond(&mut s2, "ORD-12345");
        assert_eq!(again.tool_call.expect("tool call").id, tc.id);
    }

    #[test]
    fn tool_call_explicit_reply_and_missing_fallback() {
        let json = r#"{"rules":[
            {"id":"orders.tool","domain":"orders","priority":3000,
             "triggers":{"phrases":["track my order"],"regex":["\\bord\\s*[0-9]{5}\\b"]},
             "slot_extractors":[{"slot":"order_id","pattern":"(?:ord\\s+)?([0-9]{5})","group":1}],
             "responses":["Looking up order {order_id}."],
             "tool_call":{"name":"get_order_status",
                          "arguments":{"order_id":"{order_id}"},
                          "required_slots":["order_id"]}}
        ]}"#;
        let e = engine(json);
        let mut s = SessionMemory::new();
        // No missing_slot_reply configured -> fall back to the normal response.
        let first = e.respond(&mut s, "track my order");
        assert!(first.tool_call.is_none());
        assert!(first.reply.as_deref().is_some_and(|r| r.starts_with("Looking up order")));
        // Explicit reply accompanies the emitted tool call.
        let second = e.respond(&mut s, "ORD-12345");
        assert_eq!(second.reply.as_deref(), Some("Looking up order 12345."));
        assert_eq!(second.tool_call.as_ref().map(|t| t.name.as_str()), Some("get_order_status"));
    }

    #[test]
    fn lily_roundtrips_tool_call_and_rejects_v1_with_recompile_hint() {
        let e = engine(TOOL_CALL_PACK);
        let bytes = e.to_lily_bytes().expect("encode");
        let loaded = Engine::from_lily_bytes(&bytes).expect("decode");
        let mut s1 = SessionMemory::new();
        let mut s2 = SessionMemory::new();
        for input in ["track my order", "ORD-12345"] {
            let a = e.respond(&mut s1, input);
            let b = loaded.respond(&mut s2, input);
            assert_eq!(tool_response_sig(&a), tool_response_sig(&b), "input: {input:?}");
        }
        // A v1 file is rejected with a clear recompile message.
        let mut old = bytes.clone();
        old[4] = 1;
        old[5] = 0;
        match lily_err(&old) {
            EngineError::Decode(m) => {
                assert!(m.contains("unsupported .lily version, please recompile"), "{m}");
                assert!(m.contains("file version 1"), "{m}");
            }
            other => panic!("expected decode error, got {other:?}"),
        }
    }
}
