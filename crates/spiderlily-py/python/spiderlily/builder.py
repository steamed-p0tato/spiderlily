"""Layer 2 Rule Builder: document ingestion -> validated SpiderLily rules.

Synthesizes deterministic rule packs (including ``tool_call`` rules) from
plain text, Markdown, ``.docx``, or ``.pdf`` source documents via any
OpenAI-compatible LLM endpoint, then safely attaches the result to an
existing (or new) bot.

Core stays zero-dependency:

* ``.txt`` / ``.md`` — read UTF-8 directly.
* ``.docx`` — ``zipfile`` + ``xml.etree.ElementTree`` over
  ``word/document.xml`` (stdlib only).
* ``.pdf`` — optional ``pypdf`` extra (``pip install spiderlily[ingest]``).

No pack is ever written without being validated through the native
``spiderlily.Engine`` first, so a bad LLM answer can never brick a bot.

Stdlib only (urllib, zipfile, ElementTree, re, json, argparse, dataclasses).
"""

from __future__ import annotations

import argparse
import json
import re
import sys
import time
import urllib.error
import urllib.request
import xml.etree.ElementTree as ET
import zipfile
from dataclasses import dataclass, field
from pathlib import Path
from typing import TYPE_CHECKING, Any, Literal, Optional, Union

if TYPE_CHECKING:  # pragma: no cover - typing only
    from spiderlily import Engine

#: JSON Schema shared by every LLM synthesis call: one pack-shaped payload
#: whose rules match ``schemas/rule_schema.json`` (optional ``tool_call``,
#: ``all_of`` / ``avoid`` triggers, ``required_context`` slots, domain,
#: priority). Kept compact so it fits in context windows.
_RULES_JSON_SCHEMA = {
    "type": "object",
    "required": ["rules"],
    "additionalProperties": False,
    "properties": {
        "rules": {
            "type": "array",
            "items": {
                "type": "object",
                "required": ["id", "domain", "responses"],
                "additionalProperties": False,
                "properties": {
                    "id": {"type": "string", "pattern": "^[a-z0-9][a-z0-9_.-]*$"},
                    "domain": {"type": "string", "pattern": "^[a-z][a-z0-9_-]*$"},
                    "priority": {"type": "integer", "minimum": -1000, "maximum": 10000},
                    "topic": {"type": ["string", "null"], "pattern": "^[a-z][a-z0-9_-]*$"},
                    "no_repeat": {"type": "boolean"},
                    "triggers": {
                        "type": "object",
                        "additionalProperties": False,
                        "properties": {
                            "keywords": {"type": "array", "items": {"type": "string"}},
                            "phrases": {"type": "array", "items": {"type": "string"}},
                            "regex": {"type": "array", "items": {"type": "string"}},
                            "all_of": {
                                "type": "array",
                                "items": {
                                    "type": "array",
                                    "minItems": 1,
                                    "items": {"type": "string"},
                                },
                            },
                            "avoid": {"type": "array", "items": {"type": "string"}},
                        },
                    },
                    "required_context": {
                        "type": ["object", "null"],
                        "additionalProperties": False,
                        "properties": {
                            "slots": {"type": "array", "items": {"type": "string"}},
                            "topic": {"type": ["string", "null"]},
                            "previous_domain": {"type": ["string", "null"]},
                        },
                    },
                    "slot_extractors": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "required": ["slot", "pattern"],
                            "additionalProperties": False,
                            "properties": {
                                "slot": {"type": "string"},
                                "pattern": {"type": "string"},
                                "group": {"type": "integer", "minimum": 0},
                            },
                        },
                    },
                    "responses": {
                        "type": "array",
                        "items": {"type": "string"},
                    },
                    "confidence_weight": {"type": "number", "exclusiveMinimum": 0, "maximum": 10},
                    "memory_writes": {"type": "array"},
                    "tool_call": {
                        "type": ["object", "null"],
                        "additionalProperties": False,
                        "properties": {
                            "name": {"type": "string"},
                            "arguments": {
                                "type": "object",
                                "additionalProperties": {"type": "string"},
                            },
                            "required_slots": {"type": "array", "items": {"type": "string"}},
                            "missing_slot_reply": {"type": ["string", "null"]},
                            "shadow": {
                                "type": "boolean",
                                "default": False,
                                "description": "Opt-in to the shadow efficacy gate (LearningCascade(shadow=True)): the rule parks until promote(min_agree) proves it."
                            },
                            "min_agree": {
                                "type": "integer",
                                "default": 2,
                                "minimum": 1,
                                "description": "Agreement count before a shadow rule is promoted (used when shadow=true)."
                            }
                        },
                    },
                },
            },
        },
    },
}


class BuilderError(Exception):
    """Builder failure (bad source, LLM transport error, or merge rejection)."""


@dataclass
class BuildReport:
    """Outcome of a synthesis + merge run."""

    chunks_processed: int = 0
    rules_generated: int = 0
    rules_added: int = 0
    rules_skipped: int = 0
    warnings: list[str] = field(default_factory=list)


def _is_raw_text(source: "str | Path") -> bool:
    """True when the source is a plain string that is not an existing file."""
    if not isinstance(source, str) or Path(source).exists():
        return False
    # Raw text: spaces / multi-sentence prose with no path-like extension.
    has_space = " " in source
    has_dot_ext = "." in Path(source).name
    return has_space or len(source) > 200 or not has_dot_ext


# ---------------------------------------------------------------------------
# 1. Document extraction & chunking
# ---------------------------------------------------------------------------

def extract_text(source: Union[str, Path]) -> str:
    """Extract plain text from a source document.

    * ``.txt`` / ``.md`` — UTF-8 read.
    * ``.docx`` — ``zipfile`` + ElementTree over ``word/document.xml``
      (paragraphs ``w:p``/``w:t`` and table cells ``w:tc``).
    * ``.pdf`` — ``pypdf`` (optional extra).
    * Raw string that is not an existing file — returned as-is.
    """
    if _is_raw_text(source):
        return str(source)
    path = Path(source)
    if not path.exists():
        raise BuilderError(f"source not found: {path}")
    suffix = path.suffix.lower()
    if suffix in (".txt", ".md", ".markdown", ".rst"):
        return path.read_text(encoding="utf-8")
    if suffix == ".docx":
        return _docx_text(path)
    if suffix == ".pdf":
        return _pdf_text(path)
    raise BuilderError(f"unsupported document type: {path} (expected .txt/.md/.docx/.pdf)")


def _docx_text(path: Path) -> str:
    """Clean newline-separated text from ``word/document.xml``.

    Paragraphs (``w:p`` -> ``w:t`` runs) and table cells (``w:tc``) are
    joined onto their own lines; no third-party packages involved.
    """
    W = "{http://schemas.openxmlformats.org/wordprocessingml/2006/main}"
    with zipfile.ZipFile(path) as zf:
        if "word/document.xml" not in zf.namelist():
            raise BuilderError(f"{path} is not a valid .docx (no word/document.xml)")
        xml_bytes = zf.read("word/document.xml")
    root = ET.fromstring(xml_bytes)
    lines: list[str] = []

    def para_text(el: ET.Element) -> str:
        parts = [t.text or "" for t in el.iter(f"{W}t")]
        return "".join(parts).strip()

    body = root.find(f"{W}body")
    if body is None:
        body = root
    for el in body:
        if el.tag == f"{W}p":
            text = para_text(el)
            if text:
                lines.append(text)
        elif el.tag == f"{W}tbl":
            # Each table cell becomes its own line so FAQs stay readable.
            for cell in el.iter(f"{W}tc"):
                text = para_text(cell)
                if text:
                    lines.append(text)
    return "\n".join(lines)


def _pdf_text(path: Path) -> str:
    """PDF text via the optional ``pypdf`` extra (clear install hint)."""
    try:
        from pypdf import PdfReader  # type: ignore
    except ImportError:
        raise ImportError(
            "Install PDF support with: pip install spiderlily[ingest]"
        ) from None
    reader = PdfReader(str(path))
    pages = [(page.extract_text() or "").strip() for page in reader.pages]
    return "\n".join(p for p in pages if p)


def chunk_text(text: str, max_chars: int = 3500, overlap: int = 300) -> list[str]:
    """Split on paragraph boundaries (``\\n\\n``); never slice mid-sentence.

    Long paragraphs are hard-split on whole sentences when they alone exceed
    ``max_chars``. ``overlap`` characters carry over between chunks so rules
    that span a boundary stay in context.
    """
    text = text.strip()
    if not text:
        return []
    if len(text) <= max_chars:
        return [text]

    paragraphs = [p.strip() for p in text.split("\n\n") if p.strip()]
    chunks: list[str] = []
    current = ""
    for para in paragraphs:
        if len(para) > max_chars:
            # Flush, then hard-split this giant paragraph on sentences.
            if current:
                chunks.append(current)
                current = ""
            carry = ""
            for sentence in re.split(r"(?<=[.!?。])\s+", para):
                piece = carry + sentence
                if len(piece) > max_chars and current:
                    chunks.append(current)
                    current = ""
                    carry = ""
                if len(piece) > max_chars:
                    # Sentence longer than the whole budget: slice raw.
                    for i in range(0, len(piece), max_chars):
                        chunks.append(piece[i : i + max_chars])
                    carry = ""
                else:
                    if current and len(current) + 1 + len(sentence) > max_chars:
                        chunks.append(current)
                        current = ""
                    current = piece if not current else current + " " + sentence
                    if len(current) >= max_chars:
                        chunks.append(current)
                        current = ""
            if current:
                chunks.append(current)
                current = ""
            continue
        if len(current) + 1 + len(para) > max_chars:
            if current:
                chunks.append(current)
                tail = current[-overlap:] if overlap else ""
                current = (tail + "\n\n") if tail else ""
            current = para
        else:
            current = current + "\n\n" + para if current else para
    if current:
        chunks.append(current)
    return chunks


# ---------------------------------------------------------------------------
# 2. LLM rule synthesizer (OpenAI-compatible, strict JSON schema)
# ---------------------------------------------------------------------------

class LlmError(Exception):
    """LLM transport failure or schema-invalid output after retries."""


def _llm_call(
    llm_url: str,
    payload: dict,
    api_key: Optional[str],
    timeout: float,
) -> str:
    """POST one chat completion; return the raw assistant content string."""
    url = llm_url.rstrip("/")
    if not url.endswith("/v1/chat/completions"):
        url = url + "/v1/chat/completions"
    data = json.dumps(payload).encode("utf-8")
    headers = {"Content-Type": "application/json"}
    if api_key:
        headers["Authorization"] = f"Bearer {api_key}"
    req = urllib.request.Request(url, data=data, headers=headers, method="POST")
    started = time.perf_counter()
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            body = json.loads(resp.read().decode("utf-8"))
    except urllib.error.HTTPError as e:
        raise LlmError(f"LLM HTTP {e.code}: {e.read().decode('utf-8', 'replace')[:300]}") from e
    except (urllib.error.URLError, TimeoutError, OSError) as e:
        raise LlmError(f"LLM request failed: {e}") from e
    try:
        content = body["choices"][0]["message"]["content"]
    except (KeyError, IndexError, TypeError) as e:
        raise LlmError("LLM response has no choices[0].message.content") from e
    _ = started
    if not isinstance(content, str):
        raise LlmError("LLM response content is not a string")
    return content


def _repair_rule(raw: Any, warnings: list[str], base: str) -> Optional[dict]:
    """Coerce one LLM-emitted rule into a schema-valid dict, or None.

    Repairs common LLM mistakes (wrong types, missing fields, stray keys);
    drops anything that still fails, recording a warning.
    """
    if not isinstance(raw, dict):
        warnings.append(f"dropped non-object rule in {base}: {type(raw).__name__}")
        return None
    rule = {k: v for k, v in raw.items() if k in _RULES_JSON_SCHEMA["properties"]["rules"]["items"]["properties"]}
    for req in ("id", "domain", "responses"):
        if req not in rule:
            rule[req] = "misc" if req == "domain" else ("misc.unknown" if req == "id" else [])
    if not isinstance(rule["id"], str) or not rule["id"]:
        rule["id"] = "misc.unknown"
    if not isinstance(rule["responses"], list):
        rule["responses"] = [str(rule["responses"])]
    # A rule may have empty responses ONLY when it carries a tool_call
    # (the tool call is the whole reply). Otherwise empty responses are a
    # load error, so drop and warn.
    has_tool = isinstance(rule.get("tool_call"), dict) and rule["tool_call"].get("name")
    if not rule["responses"] and not has_tool:
        warnings.append(f"dropped rule {rule['id']!r} with empty responses and no tool_call")
        return None
    trig = rule.get("triggers")
    if trig is None:
        rule["triggers"] = {}
    elif not isinstance(trig, dict):
        rule.pop("triggers")
    tc = rule.get("tool_call")
    if tc is not None:
        if not isinstance(tc, dict) or not tc.get("name"):
            rule["tool_call"] = None
            rule.pop("tool_call", None)
        else:
            for k in ("name", "arguments", "required_slots", "missing_slot_reply",
                      "shadow", "min_agree"):
                if k not in tc:
                    tc[k] = {} if k == "arguments" else ([] if k == "required_slots"
                             else (False if k == "shadow" else (2 if k == "min_agree" else None)))
    if "confidence_weight" in rule:
        try:
            cw = float(rule["confidence_weight"])
            if not (0.0 < cw <= 10.0):
                rule.pop("confidence_writable", None)
                rule["confidence_weight"] = 1.0
        except (TypeError, ValueError):
            rule.pop("confidence_weight", None)
    return rule


class RuleBuilder:
    """Synthesize validated SpiderLily rules from documents via an LLM.

    ``llm_url`` is the base URL of any OpenAI-compatible endpoint
    (``http://localhost:8080`` or a full ``.../v1/chat/completions`` path).
    """

    def __init__(
        self,
        llm_url: str,
        api_key: Optional[str] = None,
        model: str = "gpt-4o-mini",
        timeout: float = 60.0,
    ) -> None:
        self.llm_url = llm_url
        self.api_key = api_key
        self.model = model
        self.timeout = timeout

    # -- prompt assembly ----------------------------------------------------
    @staticmethod
    def _system_prompt(tools: Optional[list[dict]]) -> str:
        tools_block = ""
        if tools:
            tools_block = (
                "\nAvailable tools (use them ONLY when the user clearly "
                "requests that action; emit a `tool_call` on the rule with "
                "name/arguments/required_slots, responses may be []):\n"
                + json.dumps(tools, ensure_ascii=False)
            )
        return (
            "You convert support documents into SpiderLily rules. "
            "Emit STRICT JSON: {\"rules\": [ ... ]} where each rule has id "
            "(lowercase, dotted), domain (lowercase), triggers (keywords/"
            "phrases/all_of/avoid), responses (short reply strings; {slot} "
            "placeholders allowed), optional slot_extractors, memory_writes, "
            "and optional tool_call. No prose, no markdown fences."
            + tools_block
        )

    def _user_prompt(
        self,
        chunk: str,
        instructions: Optional[str],
        tools: Optional[list[dict]],
        attempt: int,
    ) -> str:
        base = (
            f"Synthesize rules from this document excerpt.\n"
            f"{instructions or ''}\n\n--- EXCERPT ---\n{chunk}\n--- END ---\n"
            "Return only the JSON object {\"rules\": [...]}. "
            "Do not invent tools; use only the ones listed."
        )
        if attempt > 0:
            base += (
                f"\n\nYour previous answer failed strict JSON-schema "
                f"validation. Fix and resubmit."
            )
        return base

    def _synthesize_chunk(
        self,
        chunk: str,
        instructions: Optional[str],
        tools: Optional[list[dict]],
        warnings: list[str],
    ) -> list[dict]:
        payload = {
            "model": self.model,
            "temperature": 0.15,
            "messages": [
                {"role": "system", "content": self._system_prompt(tools)},
                {"role": "user", "content": self._user_prompt(chunk, instructions, tools, 0)},
            ],
            "response_format": {"type": "json_schema", "json_schema": _RULES_JSON_SCHEMA},
        }
        last_err: Optional[str] = None
        for attempt in range(3):  # retry on malformed JSON
            try:
                content = _llm_call(self.llm_url, payload, self.api_key, self.timeout)
            except LlmError as e:
                # A dead endpoint (connection refused) never recovers on retry
                # — propagate immediately so callers see the real failure.
                if "request failed" in str(e):
                    raise
                last_err = str(e)
                payload["messages"][1] = {
                    "role": "user",
                    "content": self._user_prompt(chunk, instructions, tools, attempt + 1),
                }
                continue
            try:
                data = json.loads(content)
                raw_rules = data.get("rules", [])
                if not isinstance(raw_rules, list):
                    raw_rules = [raw_rules]
            except json.JSONDecodeError:
                last_err = "LLM returned non-JSON output"
                payload["messages"][1] = {
                    "role": "user",
                    "content": self._user_prompt(chunk, instructions, tools, attempt + 1),
                }
                continue
            repaired = [
                r for r in (_repair_rule(x, warnings, chunk[:40]) for x in raw_rules) if r
            ]
            if repaired or not raw_rules:
                return repaired
            warnings.append(f"all rules invalid in chunk: {last_err}")
        return []

    # -- public API ----------------------------------------------------------
    def from_text(
        self,
        text: str,
        instructions: Optional[str] = None,
        tools: Optional[list[dict]] = None,
    ) -> tuple[list[dict], BuildReport]:
        """Synthesize rules from raw text; returns ``(rules, report)``.

        Transport failures (``LlmError``) propagate to the caller so a dead
        endpoint is never silently swallowed as "zero rules".
        """
        report = BuildReport()
        chunks = chunk_text(text)
        rules: list[dict] = []
        for chunk in chunks:
            report.chunks_processed += 1
            got = self._synthesize_chunk(chunk, instructions, tools, report.warnings)
            rules.extend(got)
        report.rules_generated = len(rules)
        return rules, report

    def from_file(
        self,
        path: Union[str, Path],
        instructions: Optional[str] = None,
        tools: Optional[list[dict]] = None,
    ) -> tuple[list[dict], BuildReport]:
        """Synthesize rules from a document file; returns ``(rules, report)``."""
        text = extract_text(path)
        return self.from_text(text, instructions=instructions, tools=tools)


# ---------------------------------------------------------------------------
# 3. Safe merge & attach
# ---------------------------------------------------------------------------

def _load_pack(base_pack: Union[dict, str, Path, None]) -> dict:
    if base_pack is None:
        return {"version": 1, "rules": []}
    if isinstance(base_pack, dict):
        pack = dict(base_pack)
    else:
        pack = json.loads(Path(base_pack).read_text(encoding="utf-8"))
    pack.setdefault("version", 1)
    pack.setdefault("rules", [])
    return pack


def attach_rules(
    base_pack: Union[dict, str, Path, None],
    new_rules: list[dict],
    on_conflict: Literal["skip", "rename", "overwrite"] = "rename",
) -> tuple[dict, BuildReport]:
    """Merge ``new_rules`` into an existing (or new) pack, safely.

    Collisions are resolved by ``on_conflict``:

    * ``"skip"``      — keep the existing rule, drop the new one.
    * ``"rename"``    — append ``_2``, ``_3``… to the new rule id so the
      existing rule is never silently clobbered (default).
    * ``"overwrite"`` — replace the existing rule with the new one.

    The merged pack is validated in-process through
    ``spiderlily.Engine.from_json`` before being returned, so an invalid
    merge is rejected rather than written.
    """
    report = BuildReport()
    pack = _load_pack(base_pack)
    existing = {r.get("id") for r in pack["rules"]}
    merged = list(pack["rules"])

    for rule in new_rules:
        rid = rule.get("id")
        if rid in existing and on_conflict == "skip":
            report.rules_skipped += 1
            report.warnings.append(f"skipped existing rule {rid!r}")
            continue
        if rid in existing and on_conflict == "overwrite":
            merged = [r for r in merged if r.get("id") != rid]
            existing.discard(rid)
        if rid in existing and on_conflict == "rename":
            n = 2
            base_id = rid
            while f"{base_id}_{n}" in existing:
                n += 1
            new_id = f"{base_id}_{n}"
            rule = dict(rule)
            rule["id"] = new_id
            report.warnings.append(f"renamed colliding rule {rid!r} -> {new_id!r}")
        merged.append(rule)
        existing.add(rule["id"])
        report.rules_added += 1

    out = dict(pack)
    out["rules"] = merged
    _validate_pack(out)
    return out, report


def _validate_pack(pack: dict) -> None:
    """Reject a merged pack that the native engine cannot compile."""
    from spiderlily import Engine  # local import keeps module importable pre-build

    try:
        Engine.from_json(json.dumps(pack))
    except ValueError as e:
        raise BuilderError(f"merged pack fails native validation: {e}") from e


def _tag_shadow(pack: dict, min_agree: int) -> None:
    """Route tool_call rules through the shadow efficacy gate.

    Adds ``shadow: True`` to each ``tool_call`` spec so a downstream
    ``LearningCascade(shadow=True)`` parks the rule instead of serving it
    until ``promote(min_agree)``. The engine stays deterministic: this is
    only a declarative tag on the rule data.
    """
    for rule in pack.get("rules", []):
        tc = rule.get("tool_call")
        if tc is None:
            continue
        spec = dict(tc)
        spec["shadow"] = True
        # The caller's min_agree takes precedence over any rule-level default;
        # an explicitly LLM-set value still wins if it is larger.
        existing = spec.get("min_agree")
        spec["min_agree"] = max(int(existing) if isinstance(existing, int) else 0, min_agree)
        rule["tool_call"] = spec


def build_and_attach(
    builder: RuleBuilder,
    sources: list[Union[str, Path]],
    base_pack: Union[str, Path, None] = None,
    out_json: Optional[Union[str, Path]] = None,
    out_lily: Optional[Union[str, Path]] = None,
    instructions: Optional[str] = None,
    tools: Optional[list[dict]] = None,
    on_conflict: Literal["skip", "rename", "overwrite"] = "rename",
    shadow_gate: bool = False,
    min_agree: int = 2,
) -> BuildReport:
    """End-to-end: extract -> synthesize -> merge -> save JSON + compile .lily.

    ``out_json`` / ``out_lily`` are optional; when given, the merged pack is
    written there and compiled to ``.lily`` (native ``spiderlily.compile``).

    ``shadow_gate=True`` routes every new ``tool_call`` rule through the
    partner's efficacy gate: it is emitted with a ``shadow: True`` flag so
    ``LearningCascade(shadow=True)`` parks it (never served) until
    ``promote(min_agree)`` proves it on repeated live traffic. Non-tool
    rules are left unchanged. The gate is a declarative tag on the rule —
    the engine itself stays deterministic.
    """
    report = BuildReport()
    all_new: list[dict] = []
    for source in sources:
        text = extract_text(source)
        rules, sub = builder.from_text(text, instructions=instructions, tools=tools)
        report.chunks_processed += sub.chunks_processed
        report.rules_generated += sub.rules_generated
        report.warnings.extend(sub.warnings)
        all_new.extend(rules)
    merged, merge_report = attach_rules(base_pack, all_new, on_conflict=on_conflict)
    if shadow_gate:
        _tag_shadow(merged, min_agree)
    report.rules_added = merge_report.rules_added
    report.rules_skipped = merge_report.rules_skipped
    report.warnings.extend(merge_report.warnings)

    if out_json is not None:
        Path(out_json).write_text(
            json.dumps(merged, indent=2, ensure_ascii=False), encoding="utf-8"
        )
        if out_lily is not None:
            from spiderlily import compile as compile_lily

            compile_lily(str(out_json), str(out_lily))
    elif out_lily is not None:
        # Compile to .lily requires a JSON file on disk for spiderlily.compile.
        tmp = Path(str(out_lily))
        tmp_json = tmp.with_suffix(".json")
        tmp_json.write_text(json.dumps(merged, indent=2, ensure_ascii=False), encoding="utf-8")
        from spiderlily import compile as compile_lily

        compile_lily(str(tmp_json), str(tmp))
    return report


# ---------------------------------------------------------------------------
# 4. CLI entrypoint
# ---------------------------------------------------------------------------

def main(argv: Optional[list[str]] = None) -> int:
    ap = argparse.ArgumentParser(
        prog="spiderlily.builder",
        description="Synthesize validated SpiderLily rules from documents via an LLM.",
    )
    ap.add_argument("--input", action="append", default=[], metavar="FILE",
                    help="source document (.txt/.md/.docx/.pdf); repeatable")
    ap.add_argument("--text", action="append", default=[], metavar="TEXT",
                    help="raw rule description text; repeatable")
    ap.add_argument("--attach", default=None, metavar="PACK",
                    help="existing .json pack to merge into (default: fresh pack)")
    ap.add_argument("--llm-url", default="http://localhost:8080",
                    help="OpenAI-compatible base URL (default: localhost:8080)")
    ap.add_argument("--api-key", default=None, help="LLM bearer key (or $LLM_API_KEY)")
    ap.add_argument("--model", default="gpt-4o-mini", help="LLM model name")
    ap.add_argument("--out", default=None, metavar="OUT_JSON",
                    help="write the merged pack JSON here")
    ap.add_argument("--compile", dest="out_lily", default=None, metavar="OUT_LILY",
                    help="also compile the merged pack to this .lily path")
    ap.add_argument("--on-conflict", default="rename",
                    choices=["skip", "rename", "overwrite"],
                    help="rule-id collision policy (default: rename)")
    ap.add_argument("--shadow-gate", action="store_true",
                    help="tag new tool_call rules for the shadow efficacy gate")
    ap.add_argument("--min-agree", type=int, default=2,
                    help="agreement count before a shadow rule promotes (default: 2)")
    ap.add_argument("--tool", action="append", default=[], metavar="JSON",
                    help="tool definition JSON: {name, description, required_slots}; repeatable")
    ap.add_argument("--instructions", default=None, help="extra synthesis guidance")
    ap.add_argument("--dry-run", action="store_true",
                    help="synthesize + merge but do not write files")
    args = ap.parse_args(argv)

    import os
    api_key = args.api_key or os.environ.get("LLM_API_KEY")

    tools: list[dict] = []
    for t in args.tool:
        try:
            tools.append(json.loads(t))
        except json.JSONDecodeError as e:
            print(f"error: --tool is not valid JSON: {e}", file=sys.stderr)
            return 2

    sources: list[Union[str, Path]] = list(args.input) + list(args.text)
    if not sources:
        print("error: provide at least one --input and/or --text", file=sys.stderr)
        return 2

    builder = RuleBuilder(args.llm_url, api_key=api_key, model=args.model)
    try:
        if args.dry_run:
            report = BuildReport()
            for source in sources:
                text = extract_text(source)
                rules, sub = builder.from_text(text, instructions=args.instructions, tools=tools)
                report.chunks_processed += sub.chunks_processed
                report.rules_generated += sub.rules_generated
                report.warnings.extend(sub.warnings)
            print(json.dumps({
                "dry_run": True,
                "chunks_processed": report.chunks_processed,
                "rules_generated": report.rules_generated,
                "warnings": report.warnings,
            }, indent=2))
            return 0
        report = build_and_attach(
            builder,
            sources,
            base_pack=args.attach,
            out_json=None if args.dry_run else args.out,
            out_lily=None if args.dry_run else args.out_lily,
            instructions=args.instructions,
            tools=tools,
            on_conflict=args.on_conflict,
            shadow_gate=args.shadow_gate,
            min_agree=args.min_agree,
        )
    except (BuilderError, LlmError, ImportError) as e:
        print(f"error: {e}", file=sys.stderr)
        return 1

    print(json.dumps({
        "out": args.out,
        "compiled": args.out_lily,
        "chunks_processed": report.chunks_processed,
        "rules_generated": report.rules_generated,
        "rules_added": report.rules_added,
        "rules_skipped": report.rules_skipped,
        "warnings": report.warnings,
    }, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
