"""Offline, closed-loop rulebook finetuning (`python -m spiderlily.finetune`).

Ingests `escalations.jsonl` logs (the format `spiderlily-server` writes),
clusters missed queries, asks any OpenAI-compatible LLM endpoint for strict
JSON-schema rule patches, and hill-climbs: every patch is verified in-process
with the native `spiderlily` SDK and committed only if the missed query is
resolved with zero regression (eval accuracy must not drop, OOD false
positives must not rise).

Runtime LLM dependency: none — `spiderlily-core` and `spiderlily-server`
stay 100% deterministic. This is strictly an offline build/update loop whose
output is a reviewed JSON pack (plus optional `.lily`) for `lily deploy`.

Stdlib only (+ the native `spiderlily` SDK).
"""

from __future__ import annotations

import argparse
import collections
import copy
import json
import re
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path

try:
    import spiderlily
except ImportError:  # pragma: no cover
    spiderlily = None  # type: ignore[assignment]

TOKEN_RE = re.compile(r"[a-z0-9]+")
MAX_LLM_ATTEMPTS = 3

PATCH_SCHEMA = {
    "type": "object",
    "additionalProperties": False,
    "required": ["action", "patch", "reason"],
    "properties": {
        "action": {"type": "string", "enum": ["update_rule", "add_rule", "add_avoid", "skip"]},
        "target_rule_id": {"type": "string"},
        "patch": {
            "type": "object",
            "additionalProperties": False,
            "properties": {
                "id": {"type": "string"},
                "domain": {"type": "string"},
                "priority": {"type": "integer"},
                "keywords": {"type": "array", "items": {"type": "string"}},
                "phrases": {"type": "array", "items": {"type": "string"}},
                "all_of": {"type": "array", "items": {"type": "array", "items": {"type": "string"}}},
                "avoid": {"type": "array", "items": {"type": "string"}},
                "responses": {"type": "array", "items": {"type": "string"}},
            },
        },
        "reason": {"type": "string"},
    },
}


# ---------------------------------------------------------------------------
# 1. Escalation ingestion & clustering.
# ---------------------------------------------------------------------------

def normalize_tokens(query: str) -> tuple[str, ...]:
    """Lowercase alphanumeric tokens (mirrors the pack normalizer's spirit)."""
    return tuple(TOKEN_RE.findall(query.lower()))


def load_escalations(path: Path) -> list[dict]:
    """Read `escalations.jsonl`; tolerate blank lines and `query`/`input` keys."""
    rows = []
    for lineno, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        line = line.strip()
        if not line:
            continue
        try:
            obj = json.loads(line)
        except json.JSONDecodeError as e:
            print(f"warning: {path}:{lineno}: skipping bad JSON: {e}", file=sys.stderr)
            continue
        query = obj.get("query", obj.get("input", ""))
        if isinstance(query, str) and query.strip():
            obj["query"] = query.strip()
            rows.append(obj)
    return rows


def cluster_queries(rows: list[dict], min_count: int = 1) -> list[dict]:
    """Deduplicate + union near-identical misses, ranked by frequency.

    Exact normalized duplicates merge first; then greedy union-find merges
    clusters whose token Jaccard similarity is >= 0.6 (catches "where is my
    order" vs "wheres my order"). Returns clusters sorted by descending
    frequency: `{query, count, tokens, samples, expected_reply}`.
    """
    groups: dict[tuple[str, ...], dict] = {}
    for row in rows:
        tokens = normalize_tokens(row["query"])
        if not tokens:
            continue
        g = groups.setdefault(tokens, {"count": 0, "samples": [], "expected": None})
        g["count"] += 1
        if len(g["samples"]) < 3:
            g["samples"].append(row["query"])
        for key in ("expected_reply", "upstream_reply"):
            if g["expected"] is None and row.get(key):
                g["expected"] = row[key]

    items = list(groups.items())
    parent = list(range(len(items)))

    def find(a: int) -> int:
        while parent[a] != a:
            parent[a] = parent[parent[a]]
            a = parent[a]
        return a

    def union(a: int, b: int) -> None:
        ra, rb = find(a), find(b)
        if ra != rb:
            parent[rb] = ra

    token_sets = [set(toks) for toks, _ in items]
    for i in range(len(items)):
        for j in range(i + 1, len(items)):
            a, b = token_sets[i], token_sets[j]
            union_size = len(a | b)
            if union_size and len(a & b) / union_size >= 0.6:
                union(i, j)

    merged: dict[int, dict] = {}
    for idx, (tokens, g) in enumerate(items):
        root = find(idx)
        m = merged.setdefault(root, {"count": 0, "samples": [], "expected": None, "tokens": set()})
        m["count"] += g["count"]
        m["samples"].extend(g["samples"])
        m["tokens"] |= set(tokens)
        if m["expected"] is None:
            m["expected"] = g["expected"]

    clusters = []
    for m in merged.values():
        if m["count"] < min_count:
            continue
        freq = collections.Counter(m["samples"])
        rep = freq.most_common(1)[0][0]
        clusters.append({
            "query": rep,
            "count": m["count"],
            "tokens": sorted(m["tokens"]),
            "samples": sorted(set(m["samples"]))[:5],
            "expected_reply": m["expected"],
        })
    clusters.sort(key=lambda c: (-c["count"], c["query"]))
    return clusters


# ---------------------------------------------------------------------------
# 2. Strict JSON-schema patch synthesis.
# ---------------------------------------------------------------------------

class LlmError(Exception):
    """LLM transport failure or unparseable output after retries."""


def _llm_post(url: str, payload: dict, api_key: str | None, timeout: float) -> tuple[dict, int]:
    data = json.dumps(payload).encode("utf-8")
    headers = {"Content-Type": "application/json"}
    if api_key:
        headers["Authorization"] = f"Bearer {api_key}"
    req = urllib.request.Request(url.rstrip("/") + "/v1/chat/completions", data=data, headers=headers)
    started = time.perf_counter()
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            body = json.loads(resp.read().decode("utf-8"))
    except urllib.error.HTTPError as e:
        raise LlmError(f"LLM HTTP {e.code}: {e.read().decode('utf-8', 'replace')[:300]}") from e
    except (urllib.error.URLError, TimeoutError, OSError) as e:
        raise LlmError(f"LLM request failed: {e}") from e
    latency_ms = int((time.perf_counter() - started) * 1000)
    try:
        content = body["choices"][0]["message"]["content"]
    except (KeyError, IndexError, TypeError) as e:
        raise LlmError("LLM response has no choices[0].message.content") from e
    usage = body.get("usage") or {}
    return {"content": content, "prompt_tokens": usage.get("prompt_tokens", 0),
            "completion_tokens": usage.get("completion_tokens", 0)}, latency_ms


def rule_trigger_tokens(rule: dict) -> set[str]:
    """Token bag for a rule's match surface (keywords + phrase words)."""
    toks: set[str] = set()
    triggers = rule.get("triggers", {})
    for kw in triggers.get("keywords", []):
        toks.update(normalize_tokens(str(kw)))
    for phrase in triggers.get("phrases", []):
        toks.update(normalize_tokens(str(phrase)))
    return toks


def colliding_rules(pack: dict, cluster_tokens: set[str], limit: int = 5) -> list[dict]:
    """Closest rules by token overlap (Jaccard); never the whole pack."""
    scored = []
    for rule in pack.get("rules", []):
        bag = rule_trigger_tokens(rule)
        if not bag or not cluster_tokens:
            continue
        overlap = len(bag & cluster_tokens) / len(bag | cluster_tokens)
        scored.append((overlap, rule["id"]))
    scored.sort(key=lambda t: (-t[0], t[1]))
    # Only rules that actually share a token are "colliding"; without any
    # overlap the LLM should synthesize a fresh rule instead of guessing.
    return [rid for s, rid in scored[:limit] if s > 0]


def build_prompt(cluster: dict, rules_by_id: dict, colliding_ids: list[str]) -> tuple[str, str]:
    system = (
        "You patch a deterministic rule-book (SpiderLily). Output ONLY the JSON patch object, "
        "no prose. Actions: update_rule (extend triggers of an existing rule), add_rule (new rule), "
        "add_avoid (add negative terms to a rule), skip (genuine out-of-domain query that MUST keep "
        "escalating — never invent rules for weather, chit-chat, or other uncovered domains)."
    )
    lines = [
        f"MISSED QUERY (frequency {cluster['count']}): {cluster['query']!r}",
        "NEAREST RULES (id | domain | keywords | phrases):",
    ]
    for rid in colliding_ids:
        rule = rules_by_id[rid]
        triggers = rule.get("triggers", {})
        lines.append(
            f"- {rid} | {rule.get('domain', '?')} | "
            f"keywords={triggers.get('keywords', [])} | phrases={triggers.get('phrases', [])}"
        )
    if not colliding_ids:
        lines.append("- (none overlap; use add_rule or skip)")
    lines.append(
        "Reply with a JSON object: {action, target_rule_id?, patch, reason}. "
        "patch for update_rule/add_avoid: {keywords?, phrases?, avoid?, responses?}. "
        "patch for add_rule: {id, domain, keywords?, phrases?, responses (required, 1-2 templates)}. "
        "Keep additions minimal and specific; never broaden unrelated rules."
    )
    return system, "\n".join(lines)


def request_patch(llm_url: str, model: str, api_key: str | None, system: str, user: str,
                  timeout: float, max_tokens: int = 1024) -> tuple[dict, dict]:
    """Ask the LLM for a patch; retry up to 3x on malformed JSON."""
    messages = [{"role": "system", "content": system}, {"role": "user", "content": user}]
    last_error = "no attempts made"
    stats = {"prompt_tokens": 0, "completion_tokens": 0, "latency_ms": 0, "attempts": 0}
    for _ in range(MAX_LLM_ATTEMPTS):
        stats["attempts"] += 1
        payload = {
            "model": model,
            "messages": messages,
            "temperature": 0.15,
            "max_tokens": max_tokens,
            "response_format": {"type": "json_schema",
                                "json_schema": {"name": "rule_patch", "strict": True, "schema": PATCH_SCHEMA}},
        }
        try:
            out, latency_ms = _llm_post(llm_url, payload, api_key, timeout)
        except LlmError as e:
            last_error = str(e)
            continue
        stats["prompt_tokens"] += out["prompt_tokens"]
        stats["completion_tokens"] += out["completion_tokens"]
        stats["latency_ms"] += latency_ms
        content = out["content"]
        if not isinstance(content, str):
            last_error = "LLM content is not a string"
            continue
        try:
            patch = json.loads(content)
        except json.JSONDecodeError as e:
            last_error = f"malformed JSON: {e}"
            messages = messages + [{"role": "assistant", "content": content},
                                   {"role": "user", "content": "That was not valid JSON. Reply with ONLY the JSON patch object."}]
            continue
        err = validate_patch_shape(patch)
        if err is not None:
            last_error = err
            messages = messages + [{"role": "assistant", "content": content},
                                   {"role": "user", "content": f"Invalid patch ({err}). Reply with ONLY a corrected JSON patch object."}]
            continue
        return patch, stats
    raise LlmError(f"unparseable LLM output after {MAX_LLM_ATTEMPTS} attempts: {last_error}")


def validate_patch_shape(patch: object) -> str | None:
    """Local shape check mirroring PATCH_SCHEMA (returns error or None)."""
    if not isinstance(patch, dict):
        return "patch is not an object"
    if patch.get("action") not in ("update_rule", "add_rule", "add_avoid", "skip"):
        return f"bad action: {patch.get('action')!r}"
    if not isinstance(patch.get("patch"), dict):
        return "patch.patch is not an object"
    if not isinstance(patch.get("reason"), str):
        return "patch.reason is not a string"
    if patch["action"] in ("update_rule", "add_avoid") and not patch.get("target_rule_id"):
        return "target_rule_id is required for update_rule/add_avoid"
    if patch["action"] == "add_rule":
        sub = patch["patch"]
        if not sub.get("id") or not sub.get("domain") or not sub.get("responses"):
            return "add_rule needs patch.id, patch.domain, patch.responses"
    return None


# ---------------------------------------------------------------------------
# 3. In-process eval & hill-climbing commit loop.
# ---------------------------------------------------------------------------

def merge_lists(base: list, extra: list) -> list:
    out = list(base)
    for item in extra:
        if item not in out:
            out.append(item)
    return out


def apply_patch(pack: dict, patch: dict) -> tuple[dict, str]:
    """Apply a validated patch to a deep copy; returns (new_pack, summary)."""
    new_pack = copy.deepcopy(pack)
    rules = new_pack.setdefault("rules", [])
    by_id = {r.get("id"): r for r in rules}
    action = patch["action"]
    sub = patch.get("patch", {})

    if action == "skip":
        return new_pack, "skip (confirmed OOD)"

    if action == "add_rule":
        rule = {
            "id": sub["id"],
            "domain": sub["domain"],
            "priority": sub.get("priority", 0),
            "triggers": {
                "keywords": list(sub.get("keywords", [])),
                "phrases": list(sub.get("phrases", [])),
                "all_of": list(sub.get("all_of", [])),
                "avoid": list(sub.get("avoid", [])),
            },
            "responses": list(sub["responses"]),
        }
        if rule["id"] in by_id:
            raise ValueError(f"add_rule id already exists: {rule['id']}")
        rules.append(rule)
        return new_pack, f"+ rule {rule['id']}"

    target_id = patch.get("target_rule_id", "")
    target = by_id.get(target_id)
    if target is None:
        raise ValueError(f"target rule not found: {target_id!r}")
    triggers = target.setdefault("triggers", {})
    if action == "update_rule":
        for key in ("keywords", "phrases", "avoid"):
            if sub.get(key):
                triggers[key] = merge_lists(triggers.get(key, []), [str(x) for x in sub[key]])
        for group in sub.get("all_of", []):
            if list(group) not in triggers.setdefault("all_of", []):
                triggers["all_of"].append(list(group))
        if sub.get("responses"):
            target["responses"] = merge_lists(target.get("responses", []), [str(x) for x in sub["responses"]])
        if "priority" in sub:
            target["priority"] = sub["priority"]
        return new_pack, f"~ rule {target_id}"
    if action == "add_avoid":
        terms = [str(x) for x in sub.get("avoid", sub.get("keywords", sub.get("phrases", [])))]
        if not terms:
            raise ValueError("add_avoid needs patch.avoid terms")
        triggers["avoid"] = merge_lists(triggers.get("avoid", []), terms)
        return new_pack, f"- avoid on {target_id}"
    raise ValueError(f"unknown action: {action}")


def load_eval_cases(path: Path) -> list[dict]:
    """Parse the CLI eval JSONL format (single-turn shorthand + turns arrays)."""
    cases = []
    for lineno, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        line = line.strip()
        if not line:
            continue
        try:
            cases.append(json.loads(line))
        except json.JSONDecodeError as e:
            raise ValueError(f"{path}:{lineno}: invalid eval case: {e}") from e
    return cases


def turn_passes(turn: dict, reply, rule_id, escalate) -> bool:
    if turn.get("expect_rule") is not None and rule_id != turn["expect_rule"]:
        return False
    if turn.get("expect_escalate") is not None and escalate != bool(turn["expect_escalate"]):
        return False
    if turn.get("expect_reply") is not None and reply != turn["expect_reply"]:
        return False
    needle = turn.get("expect_reply_contains")
    if needle is not None and not (reply is not None and needle in reply):
        return False
    return True


def run_eval(engine, cases: list[dict]) -> dict:
    """Full eval in-process. Accuracy = passing turns; FPR = answered OOD turns."""
    total = passed = 0
    ood_total = ood_answered = 0
    for case in cases:
        turns = list(case.get("turns", []))
        if case.get("input") is not None:
            turns.insert(0, {k: case[k] for k in
                             ("input", "expect_rule", "expect_escalate", "expect_reply",
                              "expect_reply_contains") if k in case})
        session = spiderlily.Session()
        for turn in turns:
            res = engine.respond(turn["input"], session)
            total += 1
            if turn_passes(turn, res.reply, res.rule_id, res.escalate):
                passed += 1
            if turn.get("expect_escalate") is True:
                ood_total += 1
                if not res.escalate:
                    ood_answered += 1
    return {
        "accuracy": passed / total if total else 0.0,
        "fpr": ood_answered / ood_total if ood_total else 0.0,
        "passed": passed,
        "total": total,
        "ood_answered": ood_answered,
        "ood_total": ood_total,
    }


def gate_decision(baseline: dict | None, metrics: dict) -> str | None:
    """Strict regression gate. Returns a revert reason, or None to commit."""
    if baseline is None:
        return None
    if metrics["accuracy"] < baseline["accuracy"]:
        return (f"acc {metrics['accuracy']:.4f} < baseline {baseline['accuracy']:.4f}")
    if metrics["fpr"] > baseline["fpr"]:
        return f"fpr {metrics['fpr']:.4f} > baseline {baseline['fpr']:.4f}"
    return None


def resolve_target(engine, query: str):
    """Does the missed query now match cleanly? Returns the Response."""
    return engine.respond(query, spiderlily.Session())


# ---------------------------------------------------------------------------
# 4. Driver.
# ---------------------------------------------------------------------------

def build_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(
        prog="spiderlily.finetune",
        description="Offline escalation-driven rulebook finetuning with zero-regression hill-climbing.",
    )
    p.add_argument("--pack", required=True, help="current rule pack JSON")
    p.add_argument("--escalations", required=True, help="escalations.jsonl (query/confidence[/expected_reply])")
    p.add_argument("--eval", default=None, help="regression eval suite (JSONL)")
    p.add_argument("--out", required=True, help="write improved pack JSON here")
    p.add_argument("--compile", default=None, help="also compile straight to this .lily path")
    p.add_argument("--llm-url", default="http://localhost:8080", help="OpenAI-compatible base URL")
    p.add_argument("--model", default="default", help="LLM model name")
    p.add_argument("--api-key", default=None, help="LLM bearer key (or $LLM_API_KEY)")
    p.add_argument("--max-clusters", type=int, default=10)
    p.add_argument("--min-count", type=int, default=1)
    p.add_argument("--timeout", type=float, default=120.0)
    p.add_argument("--dry-run", action="store_true", help="request patches but never write/commit")
    return p


def main(argv: list[str] | None = None) -> int:
    if spiderlily is None:
        print("error: native spiderlily SDK not installed (maturin develop --release)", file=sys.stderr)
        return 1
    args = build_parser().parse_args(argv)

    try:
        pack = json.loads(Path(args.pack).read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as e:
        print(f"error: cannot load pack {args.pack}: {e}", file=sys.stderr)
        return 1
    if not isinstance(pack.get("rules"), list):
        print(f"error: {args.pack} has no rules list", file=sys.stderr)
        return 1

    try:
        baseline_engine = spiderlily.Engine.from_json(json.dumps(pack))
    except ValueError as e:
        print(f"error: pack does not compile: {e}", file=sys.stderr)
        return 1

    eval_cases = load_eval_cases(Path(args.eval)) if args.eval else []
    baseline = run_eval(baseline_engine, eval_cases) if eval_cases else None
    if baseline is not None:
        print(f"baseline: acc={baseline['accuracy']:.4f} fpr={baseline['fpr']:.4f} "
              f"({baseline['passed']}/{baseline['total']} turns, OOD {baseline['ood_total']})")

    rows = load_escalations(Path(args.escalations))
    if not rows:
        print("error: no usable escalation queries found", file=sys.stderr)
        return 1
    clusters = cluster_queries(rows, min_count=args.min_count)[:args.max_clusters]
    print(f"clusters: {len(clusters)} from {len(rows)} escalations")

    import os
    api_key = args.api_key or os.environ.get("LLM_API_KEY")

    print(f"{'cluster':<28} {'freq':>4} {'action':<11} {'acc':>7} {'fpr':>7}  status")
    added = updated = skipped = 0
    committed_summaries: list[str] = []
    total_prompt_tokens = total_completion_tokens = 0
    for cluster in clusters:
        query = cluster["query"]
        try:
            outcome = process_cluster(args, pack, cluster, baseline, eval_cases, api_key)
        except LlmError as e:
            print(f"{query[:28]:<28} {cluster['count']:>4} {'?':<11} "
                  f"{'-':>7} {'-':>7}  llm-error: {e}")
            continue
        total_prompt_tokens += outcome["prompt_tokens"]
        total_completion_tokens += outcome["completion_tokens"]
        action = outcome["action"]
        if action == "skip":
            skipped += 1
        elif outcome.get("committed"):
            if action == "add_rule":
                added += 1
            else:
                updated += 1
        if outcome.get("committed"):
            committed_summaries.append(f"  {outcome['committed']}")
        print(f"{query[:28]:<28} {cluster['count']:>4} {action:<11} "
              f"{outcome['acc']:>7} {outcome['fpr']:>7}  {outcome['status']}")

    if args.dry_run:
        print("dry-run: pack unchanged")
        return 0
    out_path = Path(args.out)
    if out_path.parent != Path("."):
        out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(json.dumps(pack, indent=2) + "\n", encoding="utf-8")
    print(f"wrote {out_path} ({len(pack['rules'])} rules)")
    if args.compile:
        spiderlily.compile(args.out, args.compile)
        print(f"compiled {args.compile}")
    print(f"summary: +{added} rules added, ~{updated} rules updated, {skipped} clusters skipped as OOD")
    for line in committed_summaries:
        print(line)
    print(f"llm usage: {total_prompt_tokens} prompt + {total_completion_tokens} completion tokens")
    return 0


def rules_by_id(pack: dict) -> dict:
    return {r.get("id"): r for r in pack.get("rules", [])}


def process_cluster(args, pack: dict, cluster: dict,
                    baseline: dict | None, eval_cases: list,
                    api_key: str | None) -> dict:
    """One hill-climbing step. Mutates `pack` only on commit.

    Returns an outcome dict: action/status/acc/fpr display strings, token
    counts, and (on commit) a one-line `committed` summary for review.
    """
    query = cluster["query"]
    by_id = rules_by_id(pack)  # fresh every cluster: earlier commits mutate the pack
    colliding = colliding_rules(pack, set(cluster["tokens"]))
    system, user = build_prompt(cluster, by_id, colliding)
    outcome = {"action": "?", "status": "reverted", "acc": "-", "fpr": "-",
               "prompt_tokens": 0, "completion_tokens": 0}
    patch, stats = request_patch(args.llm_url, args.model, api_key, system, user, args.timeout)
    outcome["prompt_tokens"] = stats["prompt_tokens"]
    outcome["completion_tokens"] = stats["completion_tokens"]
    print(f"  llm: {stats['attempts']} attempt(s), {stats['latency_ms']} ms, "
          f"{stats['prompt_tokens']}+{stats['completion_tokens']} tokens", file=sys.stderr)
    action = patch["action"]
    outcome["action"] = action
    if action == "skip":
        if baseline is not None:
            outcome["acc"], outcome["fpr"] = f"{baseline['accuracy']:.4f}", f"{baseline['fpr']:.4f}"
        outcome["status"] = "confirmed OOD (untouched)"
        return outcome
    try:
        new_pack, summary = apply_patch(pack, patch)
    except ValueError as e:
        outcome["status"] = f"reverted (bad patch: {e})"
        return outcome
    try:
        candidate = spiderlily.Engine.from_json(json.dumps(new_pack))
    except ValueError as e:
        outcome["status"] = f"reverted (does not compile: {e})"
        return outcome
    target = resolve_target(candidate, query)
    if target.escalate:
        outcome["status"] = f"reverted (still escalates, conf={target.confidence:.3f})"
        return outcome
    if baseline is not None:
        metrics = run_eval(candidate, eval_cases)
        outcome["acc"], outcome["fpr"] = f"{metrics['accuracy']:.4f}", f"{metrics['fpr']:.4f}"
        reason = gate_decision(baseline, metrics)
        if reason is not None:
            outcome["status"] = f"reverted ({reason})"
            return outcome
    if args.dry_run:
        outcome["status"] = f"would commit ({target.rule_id}, conf={target.confidence:.3f})"
        return outcome
    pack["rules"] = new_pack["rules"]
    outcome["status"] = f"committed ({target.rule_id}, conf={target.confidence:.3f})"
    outcome["committed"] = f"{summary}: {patch.get('reason', '')} [{query[:60]}]"
    return outcome


if __name__ == "__main__":
    raise SystemExit(main())
