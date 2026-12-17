"""Live-API tool executor — the client face of SpiderLily tool rules (plan T5).

Honest answers only: unknown cities, bad currency pairs, missing words and
HTTP failures return truthful error strings, never an invented answer
(E11-E13). One retry after 1s on transient HTTP failures (E13).
"""
from __future__ import annotations

import json
import time
import urllib.error
import urllib.parse
import urllib.request

TIMEOUT_S = 10

WEATHER_CODES = {0: "clear sky", 1: "mainly clear", 2: "partly cloudy",
                 3: "overcast", 45: "fog", 51: "light drizzle", 61: "light rain",
                 63: "rain", 65: "heavy rain", 71: "light snow", 80: "showers",
                 95: "thunderstorm"}


def _get_json(url: str):
    """GET JSON with one retry on transient failures. Raises HTTPError on 4xx."""
    last_err: Exception | None = None
    for attempt in range(2):
        try:
            req = urllib.request.Request(
                url, headers={"User-Agent": "spiderlily-tools/0.1"})
            with urllib.request.urlopen(req, timeout=TIMEOUT_S) as resp:
                return json.loads(resp.read().decode("utf-8"))
        except urllib.error.HTTPError as e:
            if 400 <= e.code < 500 and e.code != 429:  # real client error: no retry
                raise
            last_err = e
        except (urllib.error.URLError, TimeoutError, OSError) as e:
            last_err = e
        if attempt == 0:
            time.sleep(1.0)
    raise last_err  # type: ignore[misc]


def _weather(city: str) -> str:
    geo_url = ("https://geocoding-api.open-meteo.com/v1/search?name="
               + urllib.parse.quote(city) + "&count=1")
    geo = _get_json(geo_url)
    results = geo.get("results") or []
    if not results:
        return f"no city named '{city}' found in the geocoder"
    hit = results[0]
    url = ("https://api.open-meteo.com/v1/forecast?latitude="
           f"{hit['latitude']}&longitude={hit['longitude']}&current=temperature_2m,"
           "weather_code")
    cur = _get_json(url).get("current", {})
    code = WEATHER_CODES.get(cur.get("weather_code"), "unknown conditions")
    return (f"Weather in {hit['name']}: {cur.get('temperature_2m')}°C, {code} "
            f"(open-meteo, measured now)")


def _fx(base: str, quote: str) -> str:
    url = (f"https://api.frankfurter.app/latest?from={urllib.parse.quote(base)}"
           f"&to={urllib.parse.quote(quote)}")
    try:
        data = _get_json(url)
    except urllib.error.HTTPError as e:
        return f"exchange rate for {base}->{quote} not found (HTTP {e.code})"
    rate = (data.get("rates") or {}).get(quote.upper())
    if rate is None:
        return f"exchange rate for {base}->{quote} not found"
    return f"1 {base.upper()} = {rate} {quote.upper()} (frankfurter, ECB reference)"


def _define(word: str) -> str:
    url = ("https://api.dictionaryapi.dev/api/v2/entries/en/"
           + urllib.parse.quote(word))
    try:
        entries = _get_json(url)
    except urllib.error.HTTPError as e:
        if e.code == 404:
            return f"no definition found for '{word}'"
        return f"dictionary lookup failed (HTTP {e.code})"
    if not entries:
        return f"no definition found for '{word}'"
    for meaning in entries[0].get("meanings", []):
        defs = meaning.get("definitions") or []
        if defs:
            pos = meaning.get("partOfSpeech", "")
            return f"{word} ({pos}): {defs[0]['definition']}"
    return f"no definition found for '{word}'"


REQUIRED = {"get_weather": ["city"], "fx_rate": ["base", "quote"],
            "define_word": ["word"]}


def execute(name: str, arguments: dict) -> str:
    """Execute a tool by name with slot arguments. Returns an honest string."""
    args = {k: (v or "").strip() for k, v in (arguments or {}).items()}
    missing = [k for k in REQUIRED.get(name, []) if not args.get(k)]
    if name not in REQUIRED:
        return f"unknown tool: {name}"
    if missing:
        return f"missing argument(s): {', '.join(missing)}"
    try:
        if name == "get_weather":
            return _weather(args["city"])
        if name == "fx_rate":
            return _fx(args["base"], args["quote"])
        if name == "define_word":
            return _define(args["word"])
    except urllib.error.HTTPError as e:
        return f"lookup failed (HTTP {e.code})"
    except (urllib.error.URLError, TimeoutError, OSError) as e:
        return f"lookup failed ({type(e).__name__})"
    return f"unknown tool: {name}"


TOOL_FNS = {"get_weather": lambda city: _weather(city),
            "fx_rate": lambda base, quote: _fx(base, quote),
            "define_word": lambda word: _define(word)}


def register_all(cascade) -> None:
    """Register the three tools on a CascadeEngine so tool calls execute
    in-process and tool_result comes back with the response."""
    cascade.register_tool("get_weather", TOOL_FNS["get_weather"])
    cascade.register_tool("fx_rate", TOOL_FNS["fx_rate"])
    cascade.register_tool("define_word", TOOL_FNS["define_word"])
