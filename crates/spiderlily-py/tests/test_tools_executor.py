"""TDD for spiderlily.tools executor (plan T5, E11-E13).

Honest strings only: not-found, bad pairs and HTTP failures return truthful
error text — never an invented answer.
"""
import io
import json
import urllib.error

from spiderlily import tools


class FakeResponse(io.BytesIO):
    def __init__(self, payload):
        super().__init__(json.dumps(payload).encode())
        self.status = 200


def fake_urlopen(responses):
    """responses: list of payloads or HTTPError; last one repeats."""
    calls = {"n": 0}

    def _urlopen(req, timeout=10):
        i = min(calls["n"], len(responses) - 1)
        calls["n"] += 1
        item = responses[i]
        if isinstance(item, urllib.error.HTTPError):
            raise item
        return FakeResponse(item)

    _urlopen.calls = calls
    return _urlopen


def test_weather_happy(monkeypatch):
    geocode = {"results": [{"latitude": 19.07, "longitude": 72.87, "name": "Mumbai"}]}
    forecast = {"current": {"temperature_2m": 30.1, "weather_code": 0}}
    urls = []

    def urlopen(req, timeout=10):
        urls.append(req.full_url)
        return FakeResponse(geocode if "geocoding" in req.full_url else forecast)

    monkeypatch.setattr(tools.urllib.request, "urlopen", urlopen)
    out = tools.execute("get_weather", {"city": "mumbai"})
    assert "Mumbai" in out and "30.1" in out
    assert any("geocoding-api" in u for u in urls)


def test_weather_unknown_city_honest(monkeypatch):
    monkeypatch.setattr(tools.urllib.request, "urlopen",
                        fake_urlopen([{"results": []}]))
    out = tools.execute("get_weather", {"city": "narnia"})
    assert "no city" in out.lower()


def test_weather_429_retries_once_then_honest(monkeypatch):
    err = urllib.error.HTTPError("http://fake", 429, "too many", {}, None)
    calls = {"n": 0}

    def urlopen(req, timeout=10):
        calls["n"] += 1
        if calls["n"] == 1:
            raise err
        return FakeResponse({"results": [{"latitude": 1.0, "longitude": 2.0,
                                          "name": "Mumbai"}]})

    monkeypatch.setattr(tools.urllib.request, "urlopen", urlopen)
    out = tools.execute("get_weather", {"city": "mumbai"})
    assert calls["n"] >= 2  # 429 retried once (E13), then the forecast call
    assert "Mumbai" in out  # recovered, not an invented answer


def test_weather_persistent_5xx_honest(monkeypatch):
    def urlopen(req, timeout=10):
        raise urllib.error.HTTPError("http://fake", 503, "down", {}, None)

    monkeypatch.setattr(tools.urllib.request, "urlopen", urlopen)
    out = tools.execute("get_weather", {"city": "mumbai"})
    assert "503" in out


def test_fx_happy(monkeypatch):
    monkeypatch.setattr(tools.urllib.request, "urlopen",
                        fake_urlopen([{"base": "USD", "rates": {"INR": 83.12}}]))
    out = tools.execute("fx_rate", {"base": "USD", "quote": "INR"})
    assert "83.12" in out and "USD" in out and "INR" in out


def test_fx_unknown_pair_honest(monkeypatch):
    monkeypatch.setattr(tools.urllib.request, "urlopen",
                        fake_urlopen([urllib.error.HTTPError(
                            "http://fake", 404, "not found", {}, None)]))
    out = tools.execute("fx_rate", {"base": "USD", "quote": "XYZ"})
    assert "not" in out.lower() and "xyz" in out.lower()


def test_define_happy(monkeypatch):
    payload = [{"word": "kernel",
                "meanings": [{"partOfSpeech": "noun",
                              "definitions": [{"definition": "the core of an OS"}]}]}]
    monkeypatch.setattr(tools.urllib.request, "urlopen",
                        fake_urlopen([payload]))
    out = tools.execute("define_word", {"word": "kernel"})
    assert "core of an OS" in out


def test_define_not_found_honest(monkeypatch):
    monkeypatch.setattr(tools.urllib.request, "urlopen",
                        fake_urlopen([urllib.error.HTTPError(
                            "http://fake", 404, "nope", {}, None)]))
    out = tools.execute("define_word", {"word": "zxqv"})
    assert "no definition" in out.lower()


def test_unknown_tool_honest():
    assert "unknown tool" in tools.execute("make_coffee", {}).lower()


def test_missing_argument_honest():
    out = tools.execute("fx_rate", {"base": "USD"})
    assert "missing" in out.lower() and "quote" in out.lower()
