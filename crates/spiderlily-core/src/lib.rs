//! SpiderLily core (Phase 3).
//!
//! Declarative rule-pack schema types (`serde` structs mirroring
//! `schemas/rule_schema.json` field for field) plus the engine:
//! [`normalizer`] (lowercase, punctuation cleanup, contraction/slang map,
//! conservative 1-edit typo tolerance), [`engine`] (startup compilation to
//! aho-corasick + `RegexSet`, `SessionMemory`, and the calibrated arbiter
//! with safety-band hard override and abstention via `escalate`).
//!
//! Phase 2 adjustments baked into the schema:
//!
//! 1. **Declarative memory writes.** [`Rule::memory_writes`] are applied by
//!    the engine only for the winning rule, so `SessionMemory` never needs
//!    PyBot-style per-candidate deepcopying.
//! 2. **Safety band.** Rules with `priority >= SAFETY_PRIORITY_MIN` bypass
//!    normal confidence/margin scoring and are never outvoted by lower bands.
//! 3. **Topic tracking.** [`Rule::topic`] lets the arbiter weight own-topic
//!    matches (detected in the current turn) above carried-topic matches,
//!    and [`Rule::no_repeat`] mirrors PyBot's anti-repetition pool.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

pub mod engine;
pub mod normalizer;

pub use engine::{Engine, EngineError, Response, SessionMemory, ToolCall, Turn, DEFAULT_THRESHOLD, is_lily_bytes};

/// Minimum priority of the hard-override safety band (PyBot's `SAFETY = 9000`).
pub const SAFETY_PRIORITY_MIN: i32 = 9000;

/// A whole rule pack: one JSON file, as described by `schemas/rule_schema.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RulePack {
    /// Pack format version. Only `1` is defined.
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub rules: Vec<Rule>,
}

fn default_version() -> u32 {
    1
}

fn default_confidence_weight() -> f32 {
    1.0
}

fn default_capture_group() -> usize {
    1
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// Optional deterministic tool call attached to a rule.
///
/// When the rule wins and every slot in `required_slots` is present, the
/// engine emits a [`crate::ToolCall`] with `name` and interpolated
/// `arguments` (`{slot}` placeholders are resolved like response templates).
/// When a required slot is missing, no tool call is emitted and
/// `missing_slot_reply` (falling back to the rule's normal `responses`) is
/// returned so the user can supply the slot on the next turn.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ToolCallSpec {
    pub name: String,
    /// Argument templates, e.g. `{"order_id": "{order_id}"}`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub arguments: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub required_slots: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missing_slot_reply: Option<String>,
}

/// One declarative rule.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    /// Stable unique rule id, echoed as `Response.rule_id` (Phase 3).
    pub id: String,
    /// Coarse domain, e.g. `greeting`, `cooking`, `safety`.
    pub domain: String,
    /// Static priority band. `>= 9000`: safety hard override (see
    /// [`SAFETY_PRIORITY_MIN`]); below that it feeds confidence scoring.
    #[serde(default)]
    pub priority: i32,
    /// Optional topic this rule answers. Own-topic matches (current turn)
    /// outweight carried-topic matches (session) in the Phase 3 arbiter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    /// Anti-repetition: pass this candidate over while a fresh candidate
    /// remains if its rendered reply repeats the last bot reply.
    #[serde(default, skip_serializing_if = "is_false")]
    pub no_repeat: bool,
    #[serde(default)]
    pub triggers: Triggers,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required_context: Option<RequiredContext>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub slot_extractors: Vec<SlotExtractor>,
    /// Response templates; `{slot}` placeholders interpolate extracted
    /// slots over session slots. Non-empty for ordinary rules; a rule with
    /// `tool_call` may leave this empty when the tool call is the whole reply.
    #[serde(default)]
    pub responses: Vec<String>,
    /// Positive multiplier on this rule's calibrated confidence.
    #[serde(default = "default_confidence_weight")]
    pub confidence_weight: f32,
    /// Session mutations applied only if this rule wins the turn.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub memory_writes: Vec<MemoryWrite>,
    /// Optional deterministic tool call emitted after this rule wins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call: Option<ToolCallSpec>,
}

impl Rule {
    /// True if this rule is in the hard-override safety band.
    pub fn is_safety(&self) -> bool {
        self.priority >= SAFETY_PRIORITY_MIN
    }
}

/// Match triggers, compiled once at startup in Phase 3
/// (`keywords` → token equality, `phrases` → aho-corasick, `regex` → RegexSet).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Triggers {
    /// Exact keywords matched against normalized word tokens.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keywords: Vec<String>,
    /// Multi-word phrases for a single aho-corasick pass.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub phrases: Vec<String>,
    /// Optional regex patterns (JSON key: `regex`).
    #[serde(default, rename = "regex", skip_serializing_if = "Vec::is_empty")]
    pub regex_patterns: Vec<String>,
    /// AND-groups: a group matches only if every term in it is present in
    /// the normalized input. The rule is eligible only if every group
    /// matches. (Phase 3.6; defaults to empty = no requirement.)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub all_of: Vec<Vec<String>>,
    /// Negative triggers: if any term/phrase matches the input, the rule
    /// is disqualified for this turn. (Phase 3.6; defaults to empty.)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub avoid: Vec<String>,
}

/// Optional session preconditions for a rule to be eligible.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RequiredContext {
    /// Session slots that must be present and non-empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub slots: Vec<String>,
    /// Required `SessionMemory.active_topic` (previous/carried topic).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    /// Required domain of the previous winning rule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_domain: Option<String>,
}

/// A lightweight pattern capturing an entity into a same-turn slot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SlotExtractor {
    /// Slot name to fill, e.g. `user_name`.
    pub slot: String,
    /// Regex run against the normalized current line, falling back to the
    /// lowercased raw line (values like emails cannot survive normalization).
    pub pattern: String,
    /// Capture group to store (JSON key: `group`). `0` = whole match.
    #[serde(default = "default_capture_group", rename = "group")]
    pub capture_group: usize,
}

/// One declarative session mutation, applied only when its rule wins.
///
/// Serialized as a tagged object, e.g.
/// `{"op":"set_slot","slot":"user_name","value":"{user_name}"}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum MemoryWrite {
    /// Set a session slot to a literal/template value (interpolated first).
    SetSlot {
        slot: String,
        value: String,
    },
    /// Copy another slot's current value (extracted slots win) into a slot.
    SetSlotFrom {
        slot: String,
        from_slot: String,
    },
    /// Set the session's active/carried topic (`null` clears it).
    SetTopic {
        topic: Option<String>,
    },
    /// Remove a session slot.
    ClearSlot { slot: String },
    /// Clear the session's active topic.
    ClearTopic,
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL_PACK: &str = r#"{
      "version": 1,
      "rules": [
        {
          "id": "safety.chest-pain",
          "domain": "safety",
          "priority": 9000,
          "topic": "health",
          "triggers": { "phrases": ["chest pain", "cant breathe"], "regex": ["\\bchest\\s+pain\\b"] },
          "responses": ["Call emergency services now."],
          "confidence_weight": 1.0,
          "memory_writes": [{ "op": "set_topic", "topic": "health" }]
        },
        {
          "id": "greeting.hello",
          "domain": "greeting",
          "priority": 300,
          "topic": "greeting",
          "no_repeat": true,
          "triggers": { "keywords": ["hi", "hello", "hey"], "phrases": ["good morning"] },
          "responses": ["Hello, {user_name}!", "Hi there!"],
          "confidence_weight": 2.5,
          "memory_writes": [
            { "op": "set_topic", "topic": "greeting" },
            { "op": "clear_slot", "slot": "stale_slot" }
          ]
        },
        {
          "id": "identity.set-name",
          "domain": "identity",
          "priority": 7000,
          "topic": "identity",
          "triggers": { "phrases": ["my name is"] },
          "required_context": { "slots": [], "topic": "identity", "previous_domain": "greeting" },
          "slot_extractors": [
            { "slot": "user_name", "pattern": "(?i)\\bmy name is\\s+([a-z]+)", "group": 1 }
          ],
          "responses": ["Nice to meet you, {user_name}."],
          "memory_writes": [
            { "op": "set_slot_from", "slot": "user_name", "from_slot": "user_name" },
            { "op": "set_slot", "slot": "greeted_as", "value": "{user_name}" },
            { "op": "set_topic", "topic": null },
            { "op": "clear_topic" }
          ]
        }
      ]
    }"#;

    #[test]
    fn parses_full_pack_with_phase2_adjustments() {
        let pack: RulePack = serde_json::from_str(FULL_PACK).expect("full pack parses");
        assert_eq!(pack.version, 1);
        assert_eq!(pack.rules.len(), 3);

        let safety = &pack.rules[0];
        assert!(safety.is_safety(), "priority 9000 is the safety band");
        assert_eq!(safety.topic.as_deref(), Some("health"));
        assert_eq!(safety.triggers.regex_patterns.len(), 1);
        assert_eq!(
            safety.memory_writes,
            vec![MemoryWrite::SetTopic { topic: Some("health".to_string()) }]
        );

        let greeting = &pack.rules[1];
        assert!(!greeting.is_safety());
        assert!(greeting.no_repeat);
        assert_eq!(greeting.confidence_weight, 2.5);

        let identity = &pack.rules[2];
        assert_eq!(identity.slot_extractors[0].capture_group, 1);
        assert_eq!(
            identity.memory_writes[0],
            MemoryWrite::SetSlotFrom {
                slot: "user_name".to_string(),
                from_slot: "user_name".to_string(),
            }
        );
        assert_eq!(
            identity.memory_writes[2],
            MemoryWrite::SetTopic { topic: None },
            "set_topic with null clears the topic"
        );
        assert_eq!(identity.required_context.as_ref().unwrap().previous_domain.as_deref(), Some("greeting"));
    }

    #[test]
    fn minimal_rule_gets_documented_defaults() {
        let pack: RulePack = serde_json::from_str(
            r#"{ "rules": [{ "id": "x.y", "domain": "misc", "responses": ["hi"] }] }"#,
        )
        .expect("minimal pack parses");
        let rule = &pack.rules[0];
        assert_eq!(pack.version, 1);
        assert_eq!(rule.priority, 0);
        assert_eq!(rule.topic, None);
        assert!(!rule.no_repeat);
        assert_eq!(rule.confidence_weight, 1.0);
        assert!(rule.triggers.keywords.is_empty());
        assert!(rule.triggers.phrases.is_empty());
        assert!(rule.triggers.regex_patterns.is_empty());
        assert!(rule.triggers.all_of.is_empty());
        assert!(rule.triggers.avoid.is_empty());
        assert_eq!(rule.required_context, None);
        assert!(rule.slot_extractors.is_empty());
        assert!(rule.memory_writes.is_empty());
    }

    #[test]
    fn triggers_all_of_and_avoid_parse() {
        let rule: Rule = serde_json::from_str(
            r#"{"id":"x.y","domain":"misc","triggers":{
                 "keywords":["bank"],
                 "all_of":[["river","bank"],["quick"]],
                 "avoid":["fishing","word"]
               },"responses":["hi"]}"#,
        )
        .expect("rule with all_of/avoid parses");
        assert_eq!(rule.triggers.all_of, vec![vec!["river", "bank"], vec!["quick"]]);
        assert_eq!(rule.triggers.avoid, vec!["fishing", "word"]);
    }

    #[test]
    fn slot_extractor_group_defaults_to_one() {
        let ex: SlotExtractor =
            serde_json::from_str(r#"{ "slot": "x", "pattern": "\\b(id:\\s*\\d+)" }"#).unwrap();
        assert_eq!(ex.capture_group, 1);
    }

    #[test]
    fn safety_band_boundary() {
        let mk = |priority: i32| Rule {
            id: "r".into(),
            domain: "d".into(),
            priority,
            topic: None,
            no_repeat: false,
            triggers: Triggers::default(),
            required_context: None,
            slot_extractors: vec![],
            responses: vec!["x".into()],
            confidence_weight: 1.0,
            memory_writes: vec![],
            tool_call: None,
        };
        assert!(!mk(8999).is_safety());
        assert!(mk(9000).is_safety());
        assert!(mk(10000).is_safety());
    }

    #[test]
    fn memory_write_op_tags_round_trip() {
        let writes = vec![
            MemoryWrite::SetSlot { slot: "a".into(), value: "{a}".into() },
            MemoryWrite::SetSlotFrom { slot: "a".into(), from_slot: "b".into() },
            MemoryWrite::SetTopic { topic: Some("cooking".into()) },
            MemoryWrite::ClearSlot { slot: "a".into() },
            MemoryWrite::ClearTopic,
        ];
        let json = serde_json::to_string(&writes).unwrap();
        for op in ["set_slot", "set_slot_from", "set_topic", "clear_slot", "clear_topic"] {
            assert!(json.contains(&format!(r#""op":"{op}""#)), "missing {op} in {json}");
        }
        let back: Vec<MemoryWrite> = serde_json::from_str(&json).unwrap();
        assert_eq!(back, writes);
    }

    #[test]
    fn unknown_memory_write_op_is_rejected() {
        let bad = r#"{ "op": "explode", "slot": "a" }"#;
        assert!(serde_json::from_str::<MemoryWrite>(bad).is_err());
    }

    #[test]
    fn tool_call_spec_parses_and_defaults() {
        let rule: Rule = serde_json::from_str(
            r#"{"id":"orders.tool","domain":"orders","responses":[],
                "tool_call":{"name":"get_order_status",
                             "arguments":{"order_id":"{order_id}"},
                             "required_slots":["order_id"],
                             "missing_slot_reply":"Which order?"}}"#,
        )
        .expect("tool rule parses");
        let tc = rule.tool_call.expect("tool_call present");
        assert_eq!(tc.name, "get_order_status");
        assert_eq!(tc.arguments.get("order_id").map(String::as_str), Some("{order_id}"));
        assert_eq!(tc.required_slots, vec!["order_id"]);
        assert_eq!(tc.missing_slot_reply.as_deref(), Some("Which order?"));

        // Minimal tool_call: only `name` is required.
        let minimal: Rule = serde_json::from_str(
            r#"{"id":"x.y","domain":"x","responses":["ok"],"tool_call":{"name":"ping"}}"#,
        )
        .expect("minimal tool rule parses");
        let tc = minimal.tool_call.unwrap();
        assert_eq!(tc.name, "ping");
        assert!(tc.arguments.is_empty());
        assert!(tc.required_slots.is_empty());
        assert_eq!(tc.missing_slot_reply, None);
    }
}
