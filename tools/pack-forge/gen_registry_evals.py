"""Generate held-out evals for the registry pack (plan T3, E7/E8).

Ids are resolved against the forged pack (collision suffixes included):
expect_rule = apis.<intent-slug>.<term-slug>.<name-slug>[.<cat>]
"""
import json
import random
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
from forge_registry_pack import PACK_DIR, slug  # noqa: E402

# HELD-OUT templates: (intent, term, template). {name}/{n2} as before.
TEMPLATES = [
    ("needs_key", "key", "does {name} need an api key"),
    ("needs_key", "key", "is an api key required for {name}"),
    ("needs_key", "sign up", "do i have to sign up to use {name}"),
    ("needs_key", "authenticate", "how do i authenticate {name}"),
    ("needs_key", "key", "{name} api key?"),
    ("needs_key", "auth", "whats the auth for {n2}"),
    ("needs_key", "register", "do i need to register for {n2}"),
    ("is_free", "free", "is {name} free"),
    ("is_free", "cost", "how much does {n2} cost"),
    ("is_free", "paid", "is {name} paid"),
    ("is_free", "paying", "can i use {n2} without paying"),
    ("is_free", "pricing", "pricing of {name} api"),
    ("supports_cors", "cors", "does {name} support cors"),
    ("supports_cors", "browser", "can i call {n2} from the browser"),
    ("supports_cors", "cors", "{name} cors"),
    ("supports_cors", "frontend", "frontend friendly? {name}"),
    ("how_to_use", "use", "how do i use {name}"),
    ("how_to_use", "docs", "where are the docs for {n2}"),
    ("how_to_use", "integrate", "how to integrate {name}"),
    ("how_to_use", "getting started", "getting started with {n2}"),
]
BAIT = ["write a poem about apis", "tell me a joke", "what is the meaning of life",
        "how do i cook rice", "best pizza near me", "who won the world cup",
        "translate hello to french", "what time is it in tokyo",
        "help me debug my c code", "compare iphone and android"]


def main() -> int:
    apis = json.loads((PACK_DIR / "apis.json").read_text())["apis"]
    pack = json.loads((PACK_DIR / "pack.json").read_text())
    ids = {r["id"] for r in pack["rules"]}
    keyless = {a["name_folded"] for a in apis
               if a["auth"].lower() in ("no", "", "none")}
    # Ambiguity filters: skip APIs whose true answer is genuinely ambiguous —
    # (a) duplicate folded names (registry rows disagree on auth), (b) names
    # that are a token-prefix of another name ("ups" vs "upscale media").
    name_counts = {}
    for a in apis:
        name_counts[a["name_folded"]] = name_counts.get(a["name_folded"], 0) + 1
    folded_set = {a["name_folded"] for a in apis}

    def ambiguous(a):
        toks = a["name_folded"].split()
        if name_counts[a["name_folded"]] > 1:
            return True
        first = toks[0]
        for o in folded_set:
            if o == a["name_folded"]:
                continue
            otoks = o.split()
            # token-prefix either direction
            if len(otoks) > len(toks) and otoks[:len(toks)] == toks:
                return True
            if len(toks) > len(otoks) and toks[:len(otoks)] == otoks:
                return True
            # within-token prefix ("ups" vs "upscale media",
            # "ipgeo" vs "ipgeolocation") — the question names a different API
            ofirst, myfirst = otoks[0], first
            if (ofirst.startswith(myfirst) or myfirst.startswith(ofirst)) \
                    and ofirst != myfirst:
                return True
        return False

    def resolve(api, intent, term):
        """First pack-order rule matching (intent, term, name) — the same rule
        the engine loads first when duplicate registry rows forge variants."""
        want_i, want_t, want_n = slug(intent), slug(term), slug(api["name_folded"])
        for r in pack["rules"]:
            segs = r["id"].split(".")
            if len(segs) < 4:
                continue
            if segs[1] == want_i and segs[2] == want_t and segs[3].startswith(want_n):
                return r["id"]
        return None

    random.seed(42)
    cases, i = [], 0
    for intent, term, tpl in TEMPLATES:
        real_intent = intent
        for api in random.sample(apis, 40):
            if ambiguous(api):
                continue
            if intent == "needs_key" and api["name_folded"] in keyless:
                real_intent = "no_key"
            expect = resolve(api, real_intent, term)
            if expect is None:
                continue
            i += 1
            q = tpl.format(name=api["name"], n2=api["name_folded"])
            cases.append({"id": f"reg-{i}", "input": q, "expect_rule": expect})
    for b in BAIT * 3:
        i += 1
        # Bait must be *proven* to abstain: without expect_escalate the eval
        # harness has nothing to check, so a wrong answer would still pass.
        cases.append({"id": f"bait-{i}", "input": b,
                      "expect_rule": None, "expect_escalate": True})
    typos = []
    for api in random.sample(apis, 40):
        nm = api["name_folded"]
        if len(nm) > 6:
            real_intent = "no_key" if nm in keyless else "needs_key"
            expect = resolve(api, real_intent, "key")
            if expect:
                j = len(nm) // 2
                typos.append({"id": f"typo-{len(typos)}",
                              "input": f"does {nm[:j]}{nm[j+1:]} need an api key",
                              "expect_rule": expect})
    with open(PACK_DIR / "evals.jsonl", "w") as f:
        for c in cases + typos:
            f.write(json.dumps(c, ensure_ascii=False) + "\n")
    n_rule = sum(1 for c in cases if c["expect_rule"])
    print(f"evals: {n_rule} rule-expecting + {len(cases)-n_rule} bait + "
          f"{len(typos)} typo = {len(cases)+len(typos)}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
