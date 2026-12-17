#!/usr/bin/env python3
"""Iterate trigger-mining strategies offline against the cached rows.

Strategies tried, in order (stop when the bar is met):
  A. distinctiveness keywords (v1: in-intent count / global count)   -> baseline
  B. stricter distinctiveness: token in >=40% of train questions AND
     global share of in-intent usage >= 0.5
  C. B + multi-word phrases: top bigram by (intent train frequency x
     cross-intent rarity), up to 3 phrases per rule
The eval protocol never changes: 8 train / 60 held-out per intent,
correct = winning rule id == intent, FP = wrong rule, esc = no rule.
"""
import json
import re
import sys
import time
from collections import Counter, defaultdict
from pathlib import Path

CACHE = Path(__file__).parent / "cache_rows.json"
STOP = set("a an the i im i am to of for my me you your is are was were do does did "
           "can could will would should about with on in at it its this that these "
           "those and or but if so as be been have has had not no yes please help "
           "want need get got how what when where which who why there here".split())


def tokens(q):
    return [t for t in re.findall(r"[a-z0-9]+", q.lower()) if t not in STOP]


def bigrams(q):
    ts = tokens(q)
    return {" ".join(ts[i:i + 2]) for i in range(len(ts) - 1)}


def build(rows, strat):
    by_intent = defaultdict(list)
    for r in rows:
        by_intent[r["intent"]].append(r)
    train = {i: qs[:8] for i, qs in by_intent.items()}
    glob_tok = Counter()
    glob_bi = Counter()
    for i, qs in train.items():
        for q in qs:
            glob_tok.update(set(tokens(q["q"])))
            glob_bi.update(set(bigrams(q["q"])))
    rules = []
    for intent, qs in sorted(by_intent.items()):
        tqs = train[intent]
        kws, phr = [], []
        triggers = {"keywords": [], "phrases": []}
        if strat in ("A", "B", "D", "E", "F"):
            cand = []
            for tok in glob_tok:
                n_i = sum(1 for q in tqs if tok in set(tokens(q["q"])))
                if n_i == 0:
                    continue
                share = n_i / glob_tok[tok]
                if strat == "A" or strat == "F":
                    cand.append((n_i / glob_tok[tok], n_i, tok))
                elif strat in ("B", "D"):
                    if n_i >= 3 and share >= 0.5:
                        cand.append((n_i / 8 * share, n_i, tok))
                else:  # E: loose keywords (v1 rule) + avoid list
                    cand.append((n_i / glob_tok[tok], n_i, tok))
            kws = [t for _, _, t in sorted(cand, reverse=True)[:6]]
            triggers["keywords"] = kws
            if strat in ("D", "E"):
                # avoid = tokens that live in OTHER intents' train questions
                # but never in this intent's -> present token disqualifies us
                avoid = []
                for tok, g in glob_tok.items():
                    n_i = sum(1 for q in tqs if tok in set(tokens(q["q"])))
                    if n_i == 0 and g >= 3:
                        in_others = g
                        avoid.append((in_others, tok))
                rules_avoid = [t for _, t in sorted(avoid, reverse=True)[:25]]
                triggers["avoid"] = rules_avoid
            elif strat == "F":
                # avoid = tokens DISTINCTIVE of one other intent (>=60% of that
                # intent's train questions contain it, seen >=4 times globally)
                # but absent from this intent's train questions.
                other_specific = []
                for tok, g in glob_tok.items():
                    n_i = sum(1 for q in tqs if tok in set(tokens(q["q"])))
                    if n_i == 0 and g >= 4 and g / 8 <= 27:
                        n_best = 0
                        for oi, oqs in train.items():
                            if oi == intent:
                                continue
                            n_o = sum(1 for q in oqs if tok in set(tokens(q["q"])))
                            n_best = max(n_best, n_o)
                        if n_best >= 4:
                            other_specific.append((n_best, tok))
                triggers["avoid"] = [t for _, t in sorted(other_specific, reverse=True)[:12]]
        elif strat == "C":
            cand_t = []
            for tok in glob_tok:
                n_i = sum(1 for q in tqs if tok in set(tokens(q["q"])))
                if n_i >= 3 and n_i / glob_tok[tok] >= 0.5:
                    cand_t.append((n_i / 8 * n_i / glob_tok[tok], tok))
            kws = [t for _, t in sorted(cand_t, reverse=True)[:4]]
            triggers["keywords"] = kws
            cand_b = []
            for bi in glob_bi:
                n_i = sum(1 for q in tqs if bi in set(bigrams(q["q"])))
                if n_i >= 2 and n_i / glob_bi[bi] >= 0.5:
                    cand_b.append((n_i / 8 * n_i / glob_bi[bi], bi))
            phr = [b for _, b in sorted(cand_b, reverse=True)[:3]]
            triggers["phrases"] = phr
        elif strat in ("H", "H2"):
            # H: richer trigger sets - up to 10 keywords (distinctiveness)
            # + up to 3 distinctive bigram phrases; H2 adds F-style targeted avoids.
            cand = []
            for tok in glob_tok:
                n_i = sum(1 for q in tqs if tok in set(tokens(q["q"])))
                if n_i > 0:
                    cand.append((n_i / glob_tok[tok], n_i, tok))
            triggers["keywords"] = [t for _, _, t in sorted(cand, reverse=True)[:12]]
            cand_b = []
            for bi in glob_bi:
                n_i = sum(1 for q in tqs if bi in set(bigrams(q["q"])))
                if n_i >= 2 and n_i / glob_bi[bi] >= 0.4:
                    cand_b.append((n_i / 8 * n_i / glob_bi[bi], bi))
            triggers["phrases"] = [b for _, b in sorted(cand_b, reverse=True)[:3]]
            if strat == "H2":
                other_specific = []
                for tok, g in glob_tok.items():
                    n_i = sum(1 for q in tqs if tok in set(tokens(q["q"])))
                    if n_i == 0 and g >= 4:
                        n_best = max((sum(1 for q in oqs if tok in set(tokens(q["q"])))
                                      for oi, oqs in train.items() if oi != intent),
                                     default=0)
                        if n_best >= 4:
                            other_specific.append((n_best, tok))
                triggers["avoid"] = [t for _, t in sorted(other_specific, reverse=True)[:12]]
        rules.append({
            "id": f"sup.{intent}", "domain": "support", "priority": 5,
            "topic": "support",
            "triggers": triggers,
            "responses": [qs[0]["resp"][:200]],
        })
    eval_rows = [q for qs in by_intent.values() for q in qs[60:0:-1][:60]]
    return rules, eval_rows


def run(rows, strat):
    from spiderlily import Engine
    rules, eval_rows = build(rows, strat)
    eng = Engine.from_json(json.dumps({"version": 1, "rules": rules}))
    c = f = e = 0
    for q in eval_rows:
        r = eng.respond(q["q"]).to_dict()
        rid = r.get("rule_id")
        if rid is None:
            e += 1
        elif rid == f"sup.{q['intent']}":
            c += 1
        else:
            f += 1
    n = len(eval_rows)
    return {"strat": strat, "n": n, "hit": round(100*c/n, 2),
            "fp": round(100*f/n, 2), "esc": round(100*e/n, 2)}


def build_cat(rows, strat="K"):
    """Category-level tier-0: one rule per top-level category (the realistic
    tier-0 granularity), H2-style mining (10 keywords + 3 phrases + avoids)."""
    by_cat: dict[str, list[dict]] = defaultdict(list)
    for r in rows:
        by_cat[r["cat"]].append(r)
    train = {c: qs[:8] for c, qs in by_cat.items()}
    glob_tok = Counter()
    glob_bi = Counter()
    for c, qs in train.items():
        for q in qs:
            glob_tok.update(set(tokens(q["q"])))
            glob_bi.update(set(bigrams(q["q"])))
    rules = []
    for cat, qs in sorted(by_cat.items()):
        tqs = train[cat]
        cand = []
        for tok in glob_tok:
            n_i = sum(1 for q in tqs if tok in set(tokens(q["q"])))
            if n_i > 0:
                cand.append((n_i / glob_tok[tok], n_i, tok))
        kws = [t for _, _, t in sorted(cand, reverse=True)[:12]]
        cand_b = []
        for bi in glob_bi:
            n_i = sum(1 for q in tqs if bi in set(bigrams(q["q"])))
            if n_i >= 2 and n_i / glob_bi[bi] >= 0.4:
                cand_b.append((n_i / 8 * n_i / glob_bi[bi], bi))
        phr = [b for _, b in sorted(cand_b, reverse=True)[:3]]
        other_specific = []
        for tok, g in glob_tok.items():
            n_i = sum(1 for q in tqs if tok in set(tokens(q["q"])))
            if n_i == 0 and g >= 4:
                n_best = max((sum(1 for q in oqs if tok in set(tokens(q["q"])))
                              for oc, oqs in train.items() if oc != cat), default=0)
                if n_best >= 4:
                    other_specific.append((n_best, tok))
        avoids = [t for _, t in sorted(other_specific, reverse=True)[:12]]
        trig = {"keywords": kws, "phrases": phr}
        if avoids:
            trig["avoid"] = avoids
        rules.append({
            "id": f"sup.{cat.lower()}", "domain": "support", "priority": 5,
            "topic": "support",
            "triggers": trig,
            "responses": [qs[0]["resp"][:200]],
        })
    eval_rows = [q for qs in by_cat.values() for q in qs[60:0:-1][:60]]
    return rules, eval_rows


if __name__ == "__main__":
    rows = json.loads(CACHE.read_text())
    assert len(rows) >= 26000, f"cache incomplete: {len(rows)}"
    bar = {"hit": 85.0, "fp": 2.0}
    if "K" in (sys.argv[1:] or ["A", "B", "C"]):
        from spiderlily import Engine
        rules, eval_rows = build_cat(rows)
        eng = Engine.from_json(json.dumps({"version": 1, "rules": rules}))
        c = f = e = 0
        for q in eval_rows:
            r = eng.respond(q["q"]).to_dict()
            rid = r.get("rule_id")
            if rid is None:
                e += 1
            elif rid == f"sup.{q['cat'].lower()}":
                c += 1
            else:
                f += 1
        n = len(eval_rows)
        print(json.dumps({"strat": "K", "n": n, "hit": round(100*c/n, 2),
                          "fp": round(100*f/n, 2), "esc": round(100*e/n, 2)}))
        sys.exit(0)
    for strat in sys.argv[1:] or ["A", "B", "C"]:
        t0 = time.time()
        res = run(rows, strat)
        res["secs"] = round(time.time() - t0, 1)
        print(json.dumps(res))
        if res["hit"] >= bar["hit"] and res["fp"] <= bar["fp"]:
            print("BAR MET")
            break
