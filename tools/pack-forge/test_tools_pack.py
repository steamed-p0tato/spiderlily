"""Engine behavior of packs/api-tools/tools-pack.json (plan T5, E9/E10 + anti-tests)."""
import json
from pathlib import Path

import spiderlily

PACK = json.loads((Path(__file__).resolve().parents[2] / "packs" / "api-tools"
                   / "tools-pack.json").read_text())


def engine() -> spiderlily.Engine:
    return spiderlily.Engine.from_json(json.dumps(PACK))


def respond(text: str):
    return engine().respond(text, spiderlily.Session())


def test_weather_emits_tool_call_with_city():
    r = respond("what is the weather in mumbai")
    assert r.tool_call is not None
    assert r.tool_call["name"] == "get_weather"
    assert r.tool_call["arguments"] == {"city": "mumbai"}


def test_multiword_city_kept_under_four_words():
    r = respond("weather in new york")
    assert r.tool_call["arguments"] == {"city": "new york"}


def test_city_regex_never_runs_away_anti_e10():
    """Anti-test (E10): a greedy '(.*)' city regex would swallow the whole line.
    The pack regex must cap at 4 words and stop at the clause end."""
    r = respond("weather in new york please and also tell me a joke about it")
    if r.tool_call is not None:
        city = r.tool_call["arguments"]["city"]
        assert len(city.split()) <= 4
        assert "joke" not in city


def test_missing_city_gives_reply_not_call_anti_e9():
    r = respond("what is the weather")
    assert r.tool_call is None
    assert r.reply == "Which city's weather?"


def test_fx_requires_both_currencies():
    r = respond("convert usd to inr")
    assert r.tool_call is not None
    assert r.tool_call["arguments"] == {"base": "usd", "quote": "inr"}
    r2 = respond("convert usd")
    assert r2.tool_call is None
    assert "currencies" in r2.reply.lower()


def test_define_extracts_word():
    r = respond("define kernel")
    assert r.tool_call is not None
    assert r.tool_call["arguments"] == {"word": "kernel"}


def test_bait_still_abstains():
    assert respond("write a poem about the weather").escalate is True
    assert respond("what is the meaning of life").escalate is True


def test_executor_executes_weather_end_to_end():
    """register_all + CascadeEngine: emission -> execution -> honest string."""
    from spiderlily import CascadeEngine, tools

    cascade = CascadeEngine(engine())
    tools.register_all(cascade)
    session = spiderlily.Session()
    first = cascade.respond("weather in mumbai", session)
    assert first["tool_call"]["name"] == "get_weather"
    assert "Weather in" in first["tool_result"]  # live network; honest either way
