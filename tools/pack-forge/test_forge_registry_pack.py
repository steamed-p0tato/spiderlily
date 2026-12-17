"""TDD for forge_registry_pack.forge_rule + forge_pack (plan T2, E1/E2/E3).

Engine semantics: triggers.all_of is a full AND (every term of every group).
So each intent synonym term becomes its own rule.
"""
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
from forge_registry_pack import forge_rule, slug  # noqa: E402

API = {
    "name": "Open Weather Map", "name_folded": "open weather map",
    "desc": "weather data", "auth": "apiKey", "https": "Yes",
    "cors": "Yes", "url": "https://openweathermap.org", "cat": "weather",
}
SIBLINGS = ["accuweather", "climacell", "weatherbit"]


def test_id_is_schema_safe():
    rid = forge_rule(API, "needs_key", "key", SIBLINGS)["id"]
    assert rid == "apis.needs-key.key.open-weather-map"
    assert rid[0].isalnum() and all(c.isalnum() or c in "_.-" for c in rid)


def test_all_of_is_name_group_plus_single_intent_term():
    trig = forge_rule(API, "needs_key", "key", SIBLINGS)["triggers"]
    assert trig["all_of"][0] == ["open", "weather", "map"]  # E1: order-free tokens
    assert trig["all_of"][1] == ["key"]  # single term: AND semantics


def test_needs_key_avoids_only_unique_sibling_tokens():
    """E3 refined: shared tokens (covid/for/the) must NOT become avoids."""
    import forge_registry_pack as m

    a = dict(API, cat="weather")  # open weather map -> own tokens open/weather/map
    b = {"name": "Open Sky", "name_folded": "open sky", "desc": "", "auth": "No",
         "https": "Yes", "cors": "Yes", "url": "https://sky.example", "cat": "weather"}
    c = {"name": "Mapbox", "name_folded": "mapbox", "desc": "", "auth": "apiKey",
         "https": "Yes", "cors": "Yes", "url": "https://mapbox.example", "cat": "weather"}
    pack = m.forge_pack([a, b, c])
    rule = [r for r in pack["rules"] if r["id"] == "apis.needs-key.key.open-weather-map"][0]
    avoid = rule["triggers"]["avoid"]
    assert "mapbox" not in avoid  # prefix of own 'map': prefix-guard drops it
    assert "sky" not in avoid  # <5 chars: too collision-prone, dropped
    assert "open" not in avoid and "map" not in avoid  # shared tokens dropped


def test_prefix_overlap_sibling_token_dropped():
    """'covid' (from sibling 'Covid Tracking Project') must not avoid-block
    the rule whose own name contains 'covid-19'."""
    import forge_registry_pack as m

    a = {"name": "COVID-19 Tracker Canada", "name_folded": "covid-19 tracker canada",
         "desc": "", "auth": "No", "https": "Yes", "cors": "Yes",
         "url": "https://covid.example", "cat": "health"}
    b = {"name": "Covid Tracking Project", "name_folded": "covid tracking project",
         "desc": "", "auth": "No", "https": "Yes", "cors": "Yes",
         "url": "https://ctp.example", "cat": "health"}
    pack = m.forge_pack([a, b])
    rule = [r for r in pack["rules"]
            if r["id"] == "apis.no-key.key.covid-19-tracker-canada"][0]
    assert "covid" not in rule["triggers"]["avoid"]


def test_intent_vocabulary_never_becomes_avoid():
    """A sibling named e.g. 'Bible API' must not put 'api' into avoids —
    'api' appears in almost every question and would disqualify the rule."""
    import forge_registry_pack as m

    a = dict(API, cat="weather")
    b = {"name": "Bible API", "name_folded": "bible api", "desc": "", "auth": "No",
         "https": "Yes", "cors": "Yes", "url": "https://bible.example", "cat": "weather"}
    pack = m.forge_pack([a, b])
    rule = [r for r in pack["rules"] if r["id"] == "apis.needs-key.key.open-weather-map"][0]
    assert "api" not in rule["triggers"]["avoid"]


def test_reply_contains_auth_and_name():
    reply = forge_rule(API, "needs_key", "key", SIBLINGS)["responses"][0]
    assert "Open Weather Map" in reply and "apiKey" in reply


def test_cors_intent_reads_field():
    reply = forge_rule(API, "supports_cors", "cors", SIBLINGS)["responses"][0]
    assert "CORS" in reply and "yes" in reply.lower()


def test_docs_intent_carries_url():
    reply = forge_rule(API, "how_to_use", "docs", SIBLINGS)["responses"][0]
    assert "https://openweathermap.org" in reply


def test_single_token_name_gets_single_token_group():
    one = dict(API, name="Cats", name_folded="cats")
    trig = forge_rule(one, "needs_key", "key", SIBLINGS)["triggers"]
    assert trig["all_of"][0] == ["cats"]


def test_rule_shape_matches_engine_schema():
    r = forge_rule(API, "needs_key", "key", SIBLINGS)
    for field in ("id", "domain", "priority", "topic", "triggers", "responses"):
        assert field in r
    assert isinstance(r["responses"], list) and r["responses"]


def test_slug():
    assert slug("A B's API!") == "a-b-s-api"


def test_duplicate_names_get_unique_ids():
    """E5-real: the same folded name in two categories must not collide."""
    import forge_registry_pack as m

    a = dict(API, cat="weather")
    b = dict(API, cat="travel")
    pack = m.forge_pack([a, b])
    ids = [r["id"] for r in pack["rules"]]
    assert len(ids) == len(set(ids)), ids


def test_keyless_api_gets_no_key_variant_only():
    import forge_registry_pack as m

    free = dict(API, auth="No")
    pairs = m.intents_for(free)
    intents = {i for i, _ in pairs}
    assert "needs_key" not in intents
    assert "no_key" in intents


def test_keyed_api_terms_expand():
    import forge_registry_pack as m

    pairs = m.intents_for(API)
    intents = {i for i, _ in pairs}
    assert {"needs_key", "is_free", "supports_cors"} <= intents
    terms = [t for i, t in pairs if i == "needs_key"]
    assert len(terms) >= 3  # synonym expansion
