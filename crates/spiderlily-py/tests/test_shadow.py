"""Shadow-mode learning: rules park, prove themselves on repeats, then promote.

The efficacy gate: with shadow=True a learned rule NEVER enters the served
pack at mint time. It sits in _shadow, counting how often the same question
re-escalates (hits) and whether the upstream repeats the same answer (agree).
promote(min_agree) is the only path into the served pack.
"""
import json

import pytest

from spiderlily import Engine
from spiderlily.cascade import LearningCascade

PACK = json.dumps({
    "version": 1,
    "rules": [{
        "id": "base.ping",
        "domain": "base",
        "priority": 5,
        "topic": "base",
        "triggers": {"keywords": ["ping"]},
        "responses": ["pong"],
    }],
})

Q = "what is a wibble"          # not in the pack -> escalates
UPSTREAM_ANSWER = "a wibble is a small grommet"


@pytest.fixture
def make_cascade(monkeypatch):
    def factory(replies):
        calls = {"n": 0}

        def fake_post(url, text, upstream_key=None, model=None, timeout=None):
            reply = replies[min(calls["n"], len(replies) - 1)]
            calls["n"] += 1
            return reply, 100

        monkeypatch.setattr("spiderlily.cascade._post_chat_completions", fake_post)
        c = LearningCascade(Engine.from_json(PACK), upstream_url="http://fake",
                            shadow=True, max_learned=10)
        c.load_pack(PACK)
        return c
    return factory


def test_shadow_rule_not_served(make_cascade):
    c = make_cascade([UPSTREAM_ANSWER])
    r1 = c.respond(Q)
    assert r1["upstream"] is True
    assert c.learned_count == 0                     # nothing entered the pack
    r2 = c.respond(Q)
    assert r2["upstream"] is True                   # still escalates: rule NOT served


def test_agreement_counts(make_cascade):
    c = make_cascade([UPSTREAM_ANSWER])
    c.respond(Q)
    c.respond(Q)
    stats = c.shadow_stats()
    assert len(stats) == 1
    assert stats[0]["hits"] == 2
    assert stats[0]["agree"] == 2


def test_disagreement_counts(make_cascade):
    c = make_cascade([UPSTREAM_ANSWER, "a wibble is a gadget"])
    c.respond(Q)
    c.respond(Q)
    stats = c.shadow_stats()
    assert stats[0]["hits"] == 2
    assert stats[0]["agree"] == 1                   # answers differed once


def test_promote_gates_on_agreement(make_cascade):
    c = make_cascade([UPSTREAM_ANSWER])
    c.respond(Q)
    assert c.promote(min_agree=2) == 0              # not proven yet
    c.respond(Q)                                    # second agreeing repeat
    assert c.promote(min_agree=2) == 1              # now promoted
    r = c.respond(Q)
    assert r["upstream"] is False                   # served locally at last
    assert r["reply"] == UPSTREAM_ANSWER
    assert c.learned_count == 1


def test_shadow_load_pack_parks_tagged_tool_rules():
    """A shadow-tagged tool_call rule is parked, not served, at load time."""
    from spiderlily.cascade import LearningCascade
    from spiderlily import Engine

    pack = json.dumps({
        "version": 1,
        "rules": [
            {"id": "base.ping", "domain": "base", "priority": 5,
             "triggers": {"keywords": ["ping"]}, "responses": ["pong"]},
            {"id": "orders.tool", "domain": "orders", "priority": 3000,
             "triggers": {"phrases": ["track my order"]},
             "slot_extractors": [{"slot": "order_id", "pattern": "([0-9]{5})", "group": 1}],
             "responses": [],
             "tool_call": {"name": "get_order_status",
                           "arguments": {"order_id": "{order_id}"},
                           "required_slots": ["order_id"],
                           "shadow": True, "min_agree": 3}},
        ],
    })
    c = LearningCascade(Engine.from_json(pack), shadow=True)
    c.load_pack(pack)
    r = c.engine.respond("track my order 12345")
    assert r.rule_id != "orders.tool", "shadow tool rule must not be served"
    assert "orders.tool" in [k for k in c._shadow], "rule parked in shadow table"

    # Non-shadow cascade serves it normally.
    c2 = LearningCascade(Engine.from_json(pack), shadow=False)
    c2.load_pack(pack)
    assert c2.engine.respond("track my order 12345").rule_id == "orders.tool"
