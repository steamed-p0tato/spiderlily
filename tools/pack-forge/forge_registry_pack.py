"""Forge SpiderLily registry rules from crawled API records (plan T2).

Engine semantics (verified in engine.rs): triggers.all_of is a full AND —
every term of every group must be present. So synonym intent terms cannot
share one rule: we forge one rule per (api, intent, intent-term) with
all_of [[name terms], [term]]. Multi-word terms match as space-delimited
phrases. Sibling name tokens feed avoid (E3).
"""
import json
import re
from pathlib import Path

PACK_DIR = Path(__file__).resolve().parents[2] / "packs" / "api-registry"
VERIFIED = "2026-12-17"

# intent -> (list of intent trigger terms (AND-split into separate rules), reply template)
INTENTS = {
    "needs_key": (
        ["key", "api key", "auth", "authenticate", "sign up", "register", "token",
         "authentication", "keys", "signup"],
        "{name} requires an API key (auth: {auth}). Docs: {url} (registry, last verified "
        + VERIFIED + ")",
    ),
    "no_key": (
        ["key", "api key", "auth", "authenticate", "sign up", "register", "token",
         "authentication", "keys", "signup"],
        "{name} needs no API key. Docs: {url} (registry, last verified " + VERIFIED + ")",
    ),
    "is_free": (
        ["free", "pricing", "price", "paid", "cost", "paying", "without paying"],
        "{name} is listed in the public-apis registry as free to use: {desc}. Docs: {url}",
    ),
    "supports_cors": (
        ["cors", "browser", "frontend"],
        "{name} CORS support: {cors}. Docs: {url}",
    ),
    "how_to_use": (
        ["use", "docs", "documentation", "integrate", "getting started", "usage"],
        "{name} documentation and getting-started: {url}",
    ),
}


def slug(text: str) -> str:
    s = re.sub(r"[^a-z0-9]+", "-", text.lower()).strip("-")
    return s or "x"


def make_rule(rule_id: str, domain: str, topic: str, name_terms: list,
              term: str, avoid: list, reply: str) -> dict:
    """Shared rule assembler: all_of [name-terms AND term], avoid, one reply."""
    return {
        "id": rule_id,
        "domain": domain,
        "priority": 5,
        "topic": topic,
        "triggers": {
            "all_of": [name_terms, [term]],
            "avoid": [a for a in avoid if a not in name_terms][:12],
        },
        "responses": [reply],
    }


def forge_rule(api: dict, intent: str, term: str, sibling_avoids: list) -> dict:
    name = api["name"]
    name_terms = api["name_folded"].split()
    _, reply_tpl = INTENTS[intent]
    reply = reply_tpl.format(
        name=name, auth=api["auth"], url=api["url"], desc=api["desc"], cors=api["cors"],
    )
    return make_rule(
        f"apis.{slug(intent)}.{slug(term)}.{slug(api['name_folded'])}",
        "apis", slug(api["cat"]), name_terms, term, sibling_avoids, reply)


def intents_for(api: dict) -> list:
    all_intents = list(INTENTS)
    all_intents.remove("no_key")
    if api["auth"].lower() in ("no", "", "none"):
        return [("no_key", t) for t in INTENTS["no_key"][0]]
    out = []
    for intent in all_intents[:3]:  # needs_key, is_free, supports_cors
        for term in INTENTS[intent][0][:5]:  # top synonym terms per intent
            out.append((intent, term))
    return out


def intent_vocab() -> set:
    """Tokens that appear in questions themselves — never legal avoids."""
    words = set()
    for terms, _ in INTENTS.values():
        for term in terms:
            words.update(term.split())
    return words


def forge_pack(apis: list) -> dict:
    by_cat = {}
    for api in apis:
        by_cat.setdefault(api["cat"], []).append(api["name_folded"])
    forbidden_avoids = intent_vocab()
    rules, seen = [], set()
    for api in apis:
        own = set(api["name_folded"].split())
        sibling_tokens = []
        for other in by_cat.get(api["cat"], []):
            if other != api["name_folded"]:
                sibling_tokens.extend(other.split())
        # E3 refined: avoid only tokens UNIQUE to one sibling (count==1), not
        # part of this API's own name, and never question-vocabulary ("api",
        # "key", ...) — those appear in the queries themselves and would
        # disqualify the right rule on almost every input.
        freq = {}
        for t in sibling_tokens:
            freq[t] = freq.get(t, 0) + 1
        avoid = [t for t, c in freq.items()
                 if c == 1 and t not in own and t not in forbidden_avoids
                 and len(t) >= 5 and t.isalpha()
                 and not any(t.startswith(o) or o.startswith(t) for o in own)]
        for intent, term in intents_for(api):
            rule = forge_rule(api, intent, term, avoid)
            if rule["id"] in seen:  # same folded name, different category/url
                rule["id"] = f"{rule['id']}.{slug(api['cat'])}"
            if rule["id"] in seen:
                continue
            seen.add(rule["id"])
            rules.append(rule)
    return {"version": 1, "rules": rules}


def main() -> int:
    apis = json.loads((PACK_DIR / "apis.json").read_text())["apis"]
    pack = forge_pack(apis)
    out = PACK_DIR / "pack.json"
    out.write_text(json.dumps(pack, ensure_ascii=False))
    print(f"forged {len(pack['rules'])} rules -> {out}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
