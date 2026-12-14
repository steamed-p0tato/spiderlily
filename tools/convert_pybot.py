#!/usr/bin/env python3
"""Convert PyBot's knowledge base (`bot/knowledge/`) into a SpiderLily rule pack.

Stdlib-only. The knowledge files are parsed with `ast` (never imported or
executed): a small sequential evaluator walks each module's top-level
statements, resolving literal data, string concatenation/formatting, simple
comprehensions/loops, and local helper calls well enough to recover the
`entry(...)` records that make up each file's `ENTRIES`. Anything it cannot
resolve statically is skipped and counted in the JSON summary printed to
stdout (per-file problems go to stderr).

Mapping (PyBot Entry -> SpiderLily rule, see schemas/rule_schema.json):
  Entry.id                     -> rule.id        (sanitized, deduplicated)
  file stem                    -> rule.domain
  first ANSWERS topic          -> rule.topic     (else stem topic alias)
  Entry.key (flattened)        -> triggers.keywords (1 word) / .phrases (multi-word)
  Entry.key plain top-level subject term(s) (1-2) -> triggers.all_of (one AND-group)
  Entry.avoid                  -> triggers.avoid
  Entry.slips                  -> merged into triggers keywords/phrases
  Entry.reply                  -> rule.responses[0]  (list/tuple -> all of them)
  Entry.bias                   -> confidence_weight = clamp(1 + 0.1*bias, 0.5, 2.0)
  (fixed)                      -> priority = 0

Not representable in the current SpiderLily schema (counted in the summary's
`unsupported_features`, and dropped): `guard`, `shape`, `lead`,
`outcomes`, `report`, `fault`, `explain`. (`avoid` and grouped AND-keys are
preserved since Phase 3.6 via `triggers.avoid` / `triggers.all_of`.) This is
a measurement conversion, not a semantic port: absolute accuracy on the
generated evals is expected to be well below the hand-written sample pack's.

Also generates a matching bench eval file (default: `bench_evals.jsonl` next
to the pack): up to `--eval-count` in-domain queries built from converted
rules' longest phrase/keyword trigger (expecting that rule), plus
`--ood-count` out-of-domain queries that should escalate.

Usage:
  python3 tools/convert_pybot.py --out bench/pack-full.json
  python3 tools/convert_pybot.py --limit 1000 --out bench/pack-1000.json \
      --evals-out bench/evals-1000.jsonl
"""

import argparse
import ast
import json
import random
import re
import sys
import time
from collections import Counter
from pathlib import Path

# Module-name -> topic id aliases (mirrors bot/knowledge/__init__.py TOPIC_ALIASES).
TOPIC_ALIASES = {
    "home": "home-and-diy",
    "travel": "geography-and-travel",
    "nature": "nature-and-weather",
    "garden": "garden-and-plants",
    "food": "food-and-drink",
    "food_and_drink": "food-and-drink",
    "maths": "maths-and-numbers",
    "school": "school-and-study",
    "language": "language-and-writing",
}

ID_CLEAN = re.compile(r"[^a-z0-9_.-]+")
TOPIC_CLEAN = re.compile(r"[^a-z0-9_-]+")


class Unknown(Exception):
    """An AST node the static evaluator cannot resolve."""


class ReturnSignal(Exception):
    def __init__(self, value):
        self.value = value


def sanitize_id(raw):
    s = ID_CLEAN.sub("-", str(raw).strip().lower()).strip("-.")
    s = re.sub(r"-{2,}", "-", s)
    if not s or not s[0].isalnum():
        s = ("rule-" + s) if s else "rule"
    return s


def sanitize_topic(raw, fallback):
    s = TOPIC_CLEAN.sub("-", str(raw).strip().lower()).strip("-")
    s = re.sub(r"-{2,}", "-", s)
    if not s or not s[0].isalpha():
        return fallback
    return s


def flatten_strings(value, out=None):
    if out is None:
        out = []
    if isinstance(value, str):
        out.append(value)
    elif isinstance(value, (list, tuple, set, frozenset)):
        for item in value:
            if isinstance(item, dict) and item.get("_entry"):
                continue
            flatten_strings(item, out)
    return out


def clean_text(s):
    return re.sub(r"\s+", " ", str(s)).strip()


def split_key(key):
    """Split a PyBot entry key into (mandatory_terms, or_alternatives).

    PyBot keys are tuples of signals: plain string elements are the
    subject terms (the lookup matcher needs them plus one more signal),
    nested tuples/lists are alternatives for one signal. Plain terms are
    preserved as an AND-group (`triggers.all_of`); everything flattens
    into OR triggers as before (Phase 3.6).
    """
    if isinstance(key, str):
        return [], [key]
    if isinstance(key, (list, tuple, set, frozenset)):
        mandatory, alternatives = [], []
        for elt in key:
            if isinstance(elt, str):
                mandatory.append(elt)
                alternatives.append(elt)
            elif isinstance(elt, (list, tuple, set, frozenset)):
                alternatives.extend(flatten_strings(elt))
        # Only a small number of plain top-level terms are subjects that
        # must appear (e.g. ("chicken", ("roast", ...))). Larger plain
        # lists are flat alternatives (synonym tuples), and PyBot `ask=`
        # lists are alternatives too — neither belongs in an AND-group.
        if len(mandatory) > 2:
            mandatory = []
        return mandatory, alternatives
    return [], flatten_strings(key)


def dedupe_clean(strings):
    out, seen = [], set()
    for s in strings:
        text = clean_text(s)
        if text and text.lower() not in seen:
            seen.add(text.lower())
            out.append(text)
    return out


class Evaluator:
    """Sequential top-level evaluator for one knowledge module."""

    def __init__(self, stats):
        self.env = {}
        self.funcs = {}
        self.created = []  # entry records, in creation order
        self.stats = stats
        self.depth = 0

    # -- statements ---------------------------------------------------------
    def process(self, statements, scope=None):
        if scope is None:
            scope = self.env
        for stmt in statements:
            try:
                self.exec_stmt(stmt, scope)
            except ReturnSignal:
                raise
            except Unknown:
                self.stats["unresolved_statement"] += 1
            except Exception:  # evaluator must never abort a file wholesale
                self.stats["evaluator_error_statement"] += 1

    def exec_stmt(self, stmt, scope):
        if isinstance(stmt, ast.Assign):
            value = self.eval(stmt.value, scope)
            for target in stmt.targets:
                self.assign(target, value, scope)
        elif isinstance(stmt, ast.AnnAssign):
            if stmt.value is not None:
                self.assign(stmt.target, self.eval(stmt.value, scope), scope)
        elif isinstance(stmt, ast.AugAssign):
            current = self.eval(stmt.target, scope)
            value = self.eval(stmt.value, scope)
            self.assign(stmt.target, self.eval_binop(stmt.op, current, value), scope)
        elif isinstance(stmt, ast.Expr):
            self.eval(stmt.value, scope)
        elif isinstance(stmt, ast.For):
            iterable = self.eval(stmt.iter, scope)
            for item in self.as_iterable(iterable):
                self.assign(stmt.target, item, scope)
                self.process(stmt.body, scope)
        elif isinstance(stmt, ast.If):
            try:
                cond = bool(self.eval(stmt.test, scope))
                self.process(stmt.body if cond else stmt.orelse, scope)
            except Unknown:
                self.stats["ambiguous_if"] += 1
                self.process(stmt.body, scope)
        elif isinstance(stmt, ast.Try):
            self.process(stmt.body, scope)
        elif isinstance(stmt, ast.FunctionDef):
            self.funcs[stmt.name] = stmt
        elif isinstance(stmt, ast.Return):
            raise ReturnSignal(self.eval(stmt.value, scope) if stmt.value else None)
        elif isinstance(stmt, (ast.Import, ast.ImportFrom, ast.ClassDef, ast.Pass)):
            pass
        else:
            self.stats["unhandled_statement:" + type(stmt).__name__] += 1

    def assign(self, target, value, scope):
        if isinstance(target, ast.Name):
            scope[target.id] = value
        elif isinstance(target, (ast.Tuple, ast.List)):
            values = list(self.as_iterable(value))
            for elt, val in zip(target.elts, values):
                self.assign(elt, val, scope)
        elif isinstance(target, ast.Starred):
            self.assign(target.value, value, scope)
        elif isinstance(target, ast.Subscript):
            container = self.eval(target.value, scope)
            index = self.eval_slice(target.slice, scope)
            try:
                container[index] = value
            except Exception:
                raise Unknown(f"subscript assign into {type(container).__name__}")
        else:
            raise Unknown(f"assign target {type(target).__name__}")

    @staticmethod
    def as_iterable(value):
        if isinstance(value, (str, bytes)):
            raise Unknown("string is not an iterable of entries here")
        try:
            return list(value)
        except TypeError:
            raise Unknown(f"not iterable: {type(value).__name__}")

    # -- expressions --------------------------------------------------------
    def lookup(self, name, scope):
        if name in scope:
            return scope[name]
        if scope is not self.env and name in self.env:
            return self.env[name]
        raise Unknown(f"name {name!r}")

    def eval(self, node, scope):
        if isinstance(node, ast.Constant):
            return node.value
        if isinstance(node, ast.Name):
            return self.lookup(node.id, scope)
        if isinstance(node, ast.List):
            return [self.eval_elt(e, scope) for e in node.elts]
        if isinstance(node, ast.Tuple):
            return tuple(self.eval_elt(e, scope) for e in node.elts)
        if isinstance(node, ast.Set):
            return {self.eval_elt(e, scope) for e in node.elts}
        if isinstance(node, ast.Dict):
            out = {}
            for k_node, v_node in zip(node.keys, node.values):
                if k_node is None:
                    out.update(self.eval(v_node, scope))
                else:
                    out[self.eval(k_node, scope)] = self.eval(v_node, scope)
            return out
        if isinstance(node, ast.BinOp):
            return self.eval_binop(node.op, self.eval(node.left, scope), self.eval(node.right, scope))
        if isinstance(node, ast.UnaryOp):
            val = self.eval(node.operand, scope)
            if isinstance(node.op, ast.USub):
                return -val
            if isinstance(node.op, ast.UAdd):
                return +val
            if isinstance(node.op, ast.Not):
                return not val
            raise Unknown("unary op")
        if isinstance(node, ast.BoolOp):
            result = None
            for sub in node.values:
                result = self.eval(sub, scope)
                if isinstance(node.op, ast.And) and not result:
                    return result
                if isinstance(node.op, ast.Or) and result:
                    return result
            return result
        if isinstance(node, ast.IfExp):
            return self.eval(node.body if self.eval(node.test, scope) else node.orelse, scope)
        if isinstance(node, ast.JoinedStr):
            parts = []
            for part in node.values:
                if isinstance(part, ast.Constant):
                    parts.append(str(part.value))
                elif isinstance(part, ast.FormattedValue):
                    val = self.eval(part.value, scope)
                    spec = ""
                    if part.format_spec is not None:
                        spec = self.eval(part.format_spec, scope)
                    parts.append(format(val, spec) if spec else str(val))
            return "".join(parts)
        if isinstance(node, (ast.ListComp, ast.SetComp, ast.GeneratorExp)):
            results = []
            self.eval_comp(node.generators, 0, node.elt, scope, results, None)
            return results if isinstance(node, ast.ListComp) else (set(results) if isinstance(node, ast.SetComp) else results)
        if isinstance(node, ast.DictComp):
            results = []
            pairs = []
            self.eval_comp(node.generators, 0, node.value, scope, results, (node.key, pairs))
            return {self.eval(k, scope): v for k, v in pairs} if False else dict(pairs)
        if isinstance(node, ast.Subscript):
            container = self.eval(node.value, scope)
            return container[self.eval_slice(node.slice, scope)]
        if isinstance(node, ast.Starred):
            return self.eval(node.value, scope)
        if isinstance(node, ast.Attribute):
            receiver = self.eval(node.value, scope)
            if isinstance(receiver, str) and node.attr == "__class__":
                raise Unknown("attribute")
            if isinstance(receiver, dict) and node.attr in receiver:
                return receiver[node.attr]
            raise Unknown(f"attribute {node.attr}")
        if isinstance(node, ast.Lambda):
            return ("__lambda__",)
        if isinstance(node, ast.Call):
            return self.eval_call(node, scope)
        raise Unknown(type(node).__name__)

    def eval_elt(self, elt, scope):
        # Starred elements are flattened by callers only where safe; here we
        # keep the evaluated value and let append-style handling catch lists.
        return self.eval(elt, scope)

    def eval_slice(self, node, scope):
        if isinstance(node, ast.Slice):
            lo = self.eval(node.lower, scope) if node.lower else None
            hi = self.eval(node.upper, scope) if node.upper else None
            step = self.eval(node.step, scope) if node.step else None
            return slice(lo, hi, step)
        return self.eval(node, scope)

    def eval_binop(self, op, left, right):
        try:
            if isinstance(op, ast.Add):
                return left + right
            if isinstance(op, ast.Sub):
                return left - right
            if isinstance(op, ast.Mult):
                return left * right
            if isinstance(op, ast.Mod):
                return left % right
            if isinstance(op, ast.FloorDiv):
                return left // right
            if isinstance(op, ast.Div):
                return left / right
        except Exception as e:
            raise Unknown(f"binop: {e}")
        raise Unknown("binop type")

    def eval_comp(self, generators, depth, elt, scope, results, key_pair):
        if depth >= len(generators):
            if key_pair is not None:
                key_node, pairs = key_pair
                pairs.append((self.eval(key_node, scope), self.eval(elt, scope)))
            else:
                results.append(self.eval(elt, scope))
            return
        gen = generators[depth]
        for item in self.as_iterable(self.eval(gen.iter, scope)):
            local = dict(scope)
            self.assign(gen.target, item, local)
            ok = True
            for cond in gen.ifs:
                try:
                    if not self.eval(cond, local):
                        ok = False
                        break
                except Unknown:
                    ok = False
                    break
            if ok:
                self.eval_comp(generators, depth + 1, elt, local, results, key_pair)

    # -- calls --------------------------------------------------------------
    def eval_call(self, node, scope):
        func = node.func
        # entry(...) factory (lookup.entry and local variants share the name)
        if (isinstance(func, ast.Name) and func.id == "entry") or (
            isinstance(func, ast.Attribute) and func.attr == "entry"
        ):
            return self.make_entry(node, scope)
        if isinstance(func, ast.Name):
            name = func.id
            if name in self.funcs:
                return self.call_local(self.funcs[name], node, scope)
            args = [self.eval(a, scope) for a in node.args]
            if name == "range":
                return list(range(*[int(a) for a in args]))
            if name == "enumerate":
                start = args[1] if len(args) > 1 else 0
                return list(enumerate(args[0], start))
            if name == "zip":
                return list(zip(*args))
            if name == "len":
                return len(args[0])
            if name in ("list", "tuple", "set"):
                return {"list": list, "tuple": tuple, "set": set}[name](args[0]) if args else []
            if name == "str":
                return str(args[0]) if args else ""
            if name == "int":
                return int(args[0])
            if name == "sorted":
                return sorted(args[0])
            raise Unknown(f"call {name}")
        if isinstance(func, ast.Attribute):
            receiver = self.eval(func.value, scope)
            args = [self.eval(a, scope) for a in node.args]
            kwargs = {kw.arg: self.eval(kw.value, scope) for kw in node.keywords if kw.arg}
            attr = func.attr
            if attr == "append" and isinstance(receiver, list):
                receiver.append(args[0])
                return None
            if attr == "extend" and isinstance(receiver, list):
                receiver.extend(args[0])
                return None
            if attr == "join" and isinstance(receiver, str) and args:
                return receiver.join(str(x) for x in args[0])
            if attr == "format" and isinstance(receiver, str):
                return receiver.format(*args, **kwargs)
            if attr == "get" and isinstance(receiver, dict):
                return receiver.get(*args)
            if attr in ("keys", "values", "items") and isinstance(receiver, dict):
                return list(getattr(receiver, attr)())
            if isinstance(receiver, (str, list, dict, tuple)) and not attr.startswith("_"):
                try:
                    return getattr(receiver, attr)(*args, **kwargs)
                except Exception as e:
                    raise Unknown(f"method {attr}: {e}")
            raise Unknown(f"method call {attr}")
        raise Unknown("call target")

    def call_local(self, fn_node, node, scope):
        if self.depth >= 6:
            raise Unknown("local call depth")
        args = [self.eval(a, scope) for a in node.args]
        kwargs = {kw.arg: self.eval(kw.value, scope) for kw in node.keywords if kw.arg}
        params = [a.arg for a in fn_node.args.posonlyargs + fn_node.args.args]
        local = {}
        defaults = fn_node.args.defaults
        first_default = len(params) - len(defaults)
        for i, name in enumerate(params):
            if i < len(args):
                local[name] = args[i]
            elif name in kwargs:
                local[name] = kwargs.pop(name)
            elif i >= first_default:
                local[name] = self.eval(defaults[i - first_default], self.env)
            else:
                raise Unknown(f"missing arg {name}")
        self.depth += 1
        try:
            self.process(fn_node.body, local)
            return None
        except ReturnSignal as ret:
            return ret.value
        finally:
            self.depth -= 1

    def make_entry(self, node, scope):
        def get_arg(index, kw_name):
            if index is not None and index < len(node.args):
                return self.eval(node.args[index], scope)
            for kw in node.keywords:
                if kw.arg == kw_name:
                    return self.eval(kw.value, scope)
            raise Unknown(f"entry arg {kw_name}")

        def get_kw(name, default):
            for kw in node.keywords:
                if kw.arg == name:
                    try:
                        return self.eval(kw.value, scope)
                    except Unknown:
                        self.stats["unresolved_entry_kwarg:" + name] += 1
                        return default
            return default

        try:
            raw_id = get_arg(0, "id")
            key = get_arg(1, "key")
            reply = get_arg(2, "reply")
        except Unknown:
            self.stats["malformed_entry:unresolved_args"] += 1
            return ("__bad_entry__",)
        bias = get_kw("bias", 0)
        ask = get_kw("ask", ())
        slips = get_kw("slips", ())
        avoid = get_kw("avoid", ())
        unsupported = []
        # `avoid` is preserved into triggers.avoid since Phase 3.6 (not unsupported).
        for name in ("guard", "shape", "lead", "outcomes", "report", "fault", "explain"):
            present = any(kw.arg == name for kw in node.keywords)
            if present:
                val = get_kw(name, None)
                if val:
                    unsupported.append(name)
        record = {
            "_entry": True,
            "raw_id": raw_id,
            "key": key,
            "reply": reply,
            "bias": bias,
            "ask": ask,
            "slips": slips,
            "avoid": avoid,
            "unsupported": unsupported,
        }
        self.created.append(record)
        return record


def flatten_records(value, out=None):
    if out is None:
        out = []
    if isinstance(value, dict) and value.get("_entry"):
        out.append(value)
    elif isinstance(value, (list, tuple, set, frozenset)):
        for item in value:
            flatten_records(item, out)
    return out


def convert_record(rec, domain, topic, stats):
    raw_id = rec.get("raw_id")
    if not isinstance(raw_id, str) or not raw_id.strip():
        stats["skip:bad_id"] += 1
        return None
    mandatory_terms, or_alternatives = split_key(rec.get("key"))
    ask_strings = flatten_strings(rec.get("ask"))
    key_strings = or_alternatives + ask_strings + flatten_strings(rec.get("slips"))
    # Plain top-level key terms (1-2, see split_key) are the subject that
    # must appear: one AND-group. `ask` alternatives stay OR triggers only.
    all_of_group = dedupe_clean(mandatory_terms)
    avoid_strings = dedupe_clean(flatten_strings(rec.get("avoid")))
    key_strings = [clean_text(s) for s in key_strings]
    key_strings = [s for s in key_strings if s]
    if not key_strings:
        stats["skip:no_key_strings"] += 1
        return None
    reply = rec.get("reply")
    if isinstance(reply, str):
        responses = [clean_text(reply)] if clean_text(reply) else []
    elif isinstance(reply, (list, tuple)):
        responses = [clean_text(r) for r in flatten_strings(reply)]
        responses = [r for r in responses if r]
    else:
        responses = []
    if not responses:
        stats["skip:empty_reply"] += 1
        return None

    keywords, phrases, seen_kw, seen_ph = [], [], set(), set()
    for text in key_strings:
        if " " in text:
            if text.lower() not in seen_ph:
                seen_ph.add(text.lower())
                phrases.append(text)
        elif text.lower() not in seen_kw:
            seen_kw.add(text.lower())
            keywords.append(text)
    if not keywords and not phrases:
        stats["skip:no_triggers"] += 1
        return None

    triggers = {}
    if keywords:
        triggers["keywords"] = keywords
    if phrases:
        triggers["phrases"] = phrases
    if all_of_group:
        triggers["all_of"] = [all_of_group]
    if avoid_strings:
        triggers["avoid"] = avoid_strings

    bias = rec.get("bias", 0)
    if isinstance(bias, bool) or not isinstance(bias, (int, float)):
        bias = 0
    weight = round(min(2.0, max(0.5, 1.0 + 0.1 * float(bias))), 3)

    for name in rec.get("unsupported", []):
        stats["unsupported:" + name] += 1

    return {
        "id": sanitize_id(raw_id),
        "domain": domain,
        "priority": 0,
        "topic": topic,
        "triggers": triggers,
        "responses": responses,
        "confidence_weight": weight,
    }


def gen_evals(rules, eval_count, ood_count, seed, out_path):
    rng = random.Random(seed)
    pool = list(rules)
    rng.shuffle(pool)
    lines = []
    made = 0
    for rule in pool:
        if made >= eval_count:
            break
        triggers = rule["triggers"]
        phrases = triggers.get("phrases", [])
        keywords = triggers.get("keywords", [])
        if phrases:
            core = max(phrases, key=len)
        elif keywords:
            core = max(keywords, key=len)
        else:
            continue
        # Satisfy every all_of term (Phase 3.6) plus the core trigger.
        required = [term for group in triggers.get("all_of", []) for term in group]
        parts = required + ([] if core in required else [core])
        query = " ".join(parts)
        made += 1
        lines.append({
            "id": f"conv-{made:04d}-{rule['id']}",
            "input": query,
            "expect_rule": rule["id"],
            "expect_reply_contains": rule["responses"][0][:48],
        })
    ood_templates = [
        "zqx{i} vjk{i} plugh{i}",
        "quux{i} zorblax{i} fnord{i}",
        "wob{q} snizzle{q} thrumb{q}",
        "kxt{i} brap{i} vloot{i}",
    ]
    for i in range(ood_count):
        template = ood_templates[i % len(ood_templates)]
        query = template.format(i=i, q=i * 7 + 3)
        lines.append({"id": f"ood-{i+1:03d}", "input": query, "expect_escalate": True})
    out_path.parent.mkdir(parents=True, exist_ok=True)
    with out_path.open("w", encoding="utf-8") as fh:
        for obj in lines:
            fh.write(json.dumps(obj, ensure_ascii=False, separators=(",", ":")) + "\n")
    return made, ood_count


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    default_knowledge = Path(__file__).resolve().parents[2] / "pybot" / "bot" / "knowledge"
    parser.add_argument("--knowledge-dir", default=str(default_knowledge))
    parser.add_argument("--out", required=True, help="output rule pack JSON path")
    parser.add_argument("--evals-out", default=None, help="bench evals JSONL (default: bench_evals.jsonl next to --out)")
    parser.add_argument("--limit", type=int, default=None, help="stop after N converted rules")
    parser.add_argument("--eval-count", type=int, default=450)
    parser.add_argument("--ood-count", type=int, default=50)
    parser.add_argument("--seed", type=int, default=12345)
    args = parser.parse_args()

    started = time.time()
    knowledge_dir = Path(args.knowledge_dir)
    stats = Counter()
    rules = []
    used_ids = {}
    files_seen = files_parsed = 0
    entries_found = 0

    for path in sorted(knowledge_dir.glob("*.py")):
        files_seen += 1
        stem = path.stem
        domain = sanitize_topic(stem, "knowledge")
        try:
            tree = ast.parse(path.read_text(encoding="utf-8"), filename=str(path))
        except SyntaxError as e:
            stats["skip:parse_error"] += 1
            print(f"warning: skipping {path.name}: {e}", file=sys.stderr)
            continue
        files_parsed += 1
        evaluator = Evaluator(stats)
        try:
            evaluator.process(tree.body)
        except RecursionError:
            stats["skip:recursion_error"] += 1
            print(f"warning: recursion limit in {path.name}; using records so far", file=sys.stderr)

        answers = evaluator.env.get("ANSWERS")
        topic_raw = None
        if isinstance(answers, (list, tuple)):
            topic_raw = next((a for a in answers if isinstance(a, str) and a.strip()), None)
        elif isinstance(answers, str):
            topic_raw = answers
        topic = sanitize_topic(topic_raw, TOPIC_ALIASES.get(stem, domain)) if topic_raw else TOPIC_ALIASES.get(stem, domain)

        records = flatten_records(evaluator.env.get("ENTRIES")) or evaluator.created
        # Dedupe identical record objects while preserving order.
        seen_obj, unique_records = set(), []
        for rec in records:
            if id(rec) not in seen_obj:
                seen_obj.add(id(rec))
                unique_records.append(rec)
        entries_found += len(unique_records)
        if unique_records:
            stats["files_with_entries"] += 1

        for rec in unique_records:
            rule = convert_record(rec, domain, topic, stats)
            if rule is None:
                continue
            base = rule["id"]
            candidate = base
            if candidate in used_ids:
                candidate = sanitize_id(f"{base}--{domain}")
                n = 2
                while candidate in used_ids:
                    candidate = sanitize_id(f"{base}--{domain}-{n}")
                    n += 1
                stats["dedup_adjusted"] += 1
            used_ids[candidate] = True
            rule["id"] = candidate
            rules.append(rule)
            if args.limit is not None and len(rules) >= args.limit:
                break
        if args.limit is not None and len(rules) >= args.limit:
            break

    out_path = Path(args.out)
    out_path.parent.mkdir(parents=True, exist_ok=True)
    with out_path.open("w", encoding="utf-8") as fh:
        json.dump({"version": 1, "rules": rules}, fh, ensure_ascii=False, separators=(",", ":"))
        fh.write("\n")

    evals_path = Path(args.evals_out) if args.evals_out else out_path.parent / "bench_evals.jsonl"
    in_domain_made, ood_made = gen_evals(rules, args.eval_count, args.ood_count, args.seed, evals_path)

    skipped = sum(v for k, v in stats.items() if k.startswith("skip:"))
    summary = {
        "knowledge_dir": str(knowledge_dir),
        "files_seen": files_seen,
        "files_parsed": files_parsed,
        "entries_found": entries_found,
        "rules_written": len(rules),
        "skipped": skipped,
        "skip_reasons": {k[5:]: v for k, v in sorted(stats.items()) if k.startswith("skip:")},
        "dedup_adjusted": stats.get("dedup_adjusted", 0),
        "unsupported_features": {
            k.split(":", 1)[1]: v for k, v in sorted(stats.items()) if k.startswith("unsupported:")
        },
        "evaluator": {
            k: v for k, v in sorted(stats.items())
            if not k.startswith(("skip:", "unsupported:", "dedup_adjusted"))
        },
        "limit": args.limit,
        "out": str(out_path),
        "out_bytes": out_path.stat().st_size,
        "evals_out": str(evals_path),
        "in_domain_evals": in_domain_made,
        "ood_evals": ood_made,
        "elapsed_sec": round(time.time() - started, 3),
    }
    print(json.dumps(summary, ensure_ascii=False, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
