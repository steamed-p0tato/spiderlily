"""Shadow efficacy gate: same answer N times on the same question promotes.

Complements ``test_shadow.py`` (partner's, which asserts the ``agree``
count). This file pins the promote threshold: a question must re-escalate
with the *same* answer enough times before ``promote`` moves it into the
served pack.
"""

from __future__ import annotations

import json

from spiderlily import Engine
from spiderlily.cascade import LearningCascade

PACK = json.dumps({
    "version": 1,
    "rules": [
        {"id": "base.ping", "domain": "base", "priority": 5,
         "triggers": {"keywords": ["ping"]}, "responses": ["pong"]}
    ],
})
Q = "what is a wibble"
ANSWER = "a wibble is a small grommet"


def make_cascade(monkeypatch, replies, max_learned=10):
    calls = {"n": 0}

    def fake_post(url, text, upstream_key=None, model=None, timeout=None):
        reply = replies[min(calls["n"], len(replies) - 1)]
        calls["n"] += 1
        return reply, 100

    monkeypatch.setattr("spiderlily.cascade._post_chat_completions", fake_post)
    c = LearningCascade(Engine.from_json(PACK), upstream_url="http://fake",
                       shadow=True, max_learned=max_learned)
    c.load_pack(PACK)
    return c


def test_two_agrees_promote_to_served_pack(monkeypatch):
    c = make_cascade(monkeypatch, [ANSWER])
    c.respond(Q)
    assert c.promote(min_agree=2) == 0, "first occurrence: not proven"
    c.respond(Q)
    assert c.promote(min_agree=2) == 1, "two agreeing repeats: promoted"
    # After promotion the question is served locally, no upstream call.
    r = c.respond(Q)
    assert r["upstream"] is False
    assert r["reply"] == ANSWER
    assert c.learned_count == 1


def test_disagree_blocks_promotion(monkeypatch):
    c = make_cascade(monkeypatch, [ANSWER, "a different answer"])
    c.respond(Q)
    c.respond(Q)  # different answer: agree stays at 1
    assert c.promote(min_agree=2) == 0, "disagreement must block promotion"
    # Upstream is still consulted.
    assert c.respond(Q)["upstream"] is True


def test_three_agrees_with_min_agree_three(monkeypatch):
    c = make_cascade(monkeypatch, [ANSWER])
    for _ in range(3):
        c.respond(Q)
    stats = c.shadow_stats()
    assert len(stats) == 1
    assert stats[0]["hits"] == 3
    assert stats[0]["agree"] == 3
    assert c.promote(min_agree=3) == 1
    assert c.respond(Q)["upstream"] is False


def test_promote_caps_at_max_learned(monkeypatch):
    # Two distinct questions, each agreed twice -> two would-be promotions,
    # but max_learned=1 caps how many enter the served pack.
    c = make_cascade(monkeypatch, [ANSWER, "second answer"], max_learned=1)
    c.respond(Q)
    c.respond("another question")
    c.respond(Q)
    c.respond("another question")
    phrases = {s["phrase"] for s in c.shadow_stats()}
    assert len(phrases) == 2, "both distinct questions parked"
    promoted = c.promote(min_agree=2)
    assert promoted == 1, "only one rule may enter the pack (cap)"
    assert c.learned_count == 1


def test_min_agree_one_promotes_after_first_repeat(monkeypatch):
    c = make_cascade(monkeypatch, [ANSWER])
    c.respond(Q)
    # One agreeing repeat already proves it at min_agree=1.
    assert c.promote(min_agree=1) == 1
    assert c.respond(Q)["upstream"] is False
