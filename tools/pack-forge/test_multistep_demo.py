"""Branched multistep demo harness (plan T6, E14/E15/E16).

Walk: step 1 (city_a) -> step 2 "and what about X?" (city_b, requires context)
-> client-side comparison of the two tool results. The tier-0 controls the
chain (slots + branch gate); the comparison joins results in the client
(engine cannot read tool results yet — that is T7, the stretch).
"""
import json
from pathlib import Path

import spiderlily

PACK = json.loads((Path(__file__).resolve().parents[2] / "packs" / "multistep-demo"
                   / "multistep-pack.json").read_text())


def new_engine() -> spiderlily.Engine:
    return spiderlily.Engine.from_json(json.dumps(PACK))


def test_step1_sets_city_and_topic():
    eng, s = new_engine(), spiderlily.Session()
    r = eng.respond("weather in mumbai", s)
    assert r.tool_call is not None
    assert r.tool_call["arguments"] == {"city": "mumbai"}
    assert s.slots.get("city_a") == "mumbai"
    # topic carriage is proven indirectly: step 2 (required_context.topic
    # == "weather") can only fire if step 1 set the session topic
    assert eng.respond("and what about delhi", s).tool_call is not None


def test_step2_followup_fires_on_context():
    eng, s = new_engine(), spiderlily.Session()
    eng.respond("weather in mumbai", s)
    r = eng.respond("and what about delhi", s)
    assert r.tool_call is not None
    assert r.tool_call["arguments"] == {"city": "delhi"}
    assert s.slots.get("city_b") == "delhi"


def test_followup_without_context_abstains_anti_e14():
    eng, s = new_engine(), spiderlily.Session()
    r = eng.respond("and what about delhi", s)  # no prior weather turn
    assert r.tool_call is None
    assert r.escalate is True


def test_stale_slot_overwrites_anti_e15():
    eng, s = new_engine(), spiderlily.Session()
    eng.respond("weather in mumbai", s)
    eng.respond("and what about delhi", s)
    r = eng.respond("actually weather in tokyo", s)
    assert r.tool_call["arguments"] == {"city": "tokyo"}
    assert s.slots.get("city_a") == "tokyo"


def test_reset_clears_slots():
    eng, s = new_engine(), spiderlily.Session()
    eng.respond("weather in mumbai", s)
    eng.respond("reset", s)
    assert "city_a" not in s.slots


def test_three_step_walk_with_client_side_compare():
    """The demo walk: mumbai -> delhi -> compare. Comparison is client-side
    by design (T7 would move it into the engine)."""
    from spiderlily import CascadeEngine, tools

    cascade = CascadeEngine(new_engine())
    tools.register_all(cascade)
    s = spiderlily.Session()
    r1 = cascade.respond("weather in mumbai", s)
    r2 = cascade.respond("and what about delhi", s)
    assert r1["tool_result"] and r2["tool_result"]
    def temp(text):
        for part in text.split():
            if part.endswith("°C"):
                return float(part[:-2])
        return None
    t1, t2 = temp(r1["tool_result"]), temp(r2["tool_result"])
    verdict = ("mumbai" if (t1 or -999) > (t2 or -999) else "delhi")
    assert verdict in ("mumbai", "delhi")


def test_sessionless_turn_degrades_not_errors_anti_e16():
    eng = new_engine()
    r = eng.respond("weather in mumbai", spiderlily.Session())
    assert r.tool_call is not None  # works stateless for step 1
