"""Deterministic tool calling: Response.tool_call + CascadeEngine.register_tool."""

from __future__ import annotations

import json

import pytest

import spiderlily
from spiderlily import CascadeEngine


PACK = {
    "rules": [
        {
            "id": "orders.tool",
            "domain": "orders",
            "priority": 3000,
            "triggers": {
                "phrases": ["track my order"],
                "regex": [r"\bord\s*[0-9]{5}\b"],
            },
            "slot_extractors": [
                {"slot": "order_id", "pattern": r"(?:ord\s+)?([0-9]{5})", "group": 1}
            ],
            "responses": [],
            "tool_call": {
                "name": "get_order_status",
                "arguments": {"order_id": "{order_id}"},
                "required_slots": ["order_id"],
                "missing_slot_reply": "Which order id?",
            },
        }
    ]
}


def make_engine() -> spiderlily.Engine:
    return spiderlily.Engine.from_json(json.dumps(PACK))


def test_response_tool_call_inspection_multi_turn():
    engine = make_engine()
    session = spiderlily.Session()

    first = engine.respond("track my order", session)
    assert first.escalate is False
    assert first.reply == "Which order id?"
    assert first.tool_call is None
    assert "tool_call" not in first.to_dict()

    second = engine.respond("ORD-12345", session)
    assert second.escalate is False
    assert second.reply is None
    tc = second.tool_call
    assert tc is not None
    assert tc["id"].startswith("call_sl_")
    assert tc["name"] == "get_order_status"
    assert tc["arguments"] == {"order_id": "12345"}
    assert second.to_dict()["tool_call"] == tc


def test_lily_roundtrip_preserves_tool_call(tmp_path):
    engine = make_engine()
    lily = tmp_path / "tool.lily"
    engine.save_lily(lily)
    loaded = spiderlily.load(lily)
    s1, s2 = spiderlily.Session(), spiderlily.Session()
    for text in ("track my order", "ORD-12345"):
        a, b = engine.respond(text, s1), loaded.respond(text, s2)
        assert (a.reply, a.tool_call) == (b.reply, b.tool_call)


def test_cascade_register_tool_executes_in_process():
    engine = make_engine()
    cascade = CascadeEngine(engine)
    calls = []

    def get_order_status(order_id: str):
        calls.append(order_id)
        return {"order_id": order_id, "status": "shipped"}

    cascade.register_tool("get_order_status", get_order_status)
    session = spiderlily.Session()
    first = cascade.respond("track my order", session)
    assert first.get("tool_call") is None
    assert "tool_result" not in first
    assert calls == []

    second = cascade.respond("ORD-12345", session)
    assert second["escalated"] is False
    assert second["tool_call"]["name"] == "get_order_status"
    assert second["tool_result"] == {"order_id": "12345", "status": "shipped"}
    assert calls == ["12345"]


def test_cascade_unregistered_tool_call_returned_untouched():
    cascade = CascadeEngine(make_engine())
    session = spiderlily.Session()
    cascade.respond("track my order", session)
    out = cascade.respond("ORD-12345", session)
    assert out["tool_call"]["name"] == "get_order_status"
    assert out["tool_call"]["arguments"] == {"order_id": "12345"}
    assert "tool_result" not in out


def test_register_tool_validates_arguments():
    cascade = CascadeEngine(make_engine())
    with pytest.raises(ValueError):
        cascade.register_tool("", lambda: None)
    with pytest.raises(TypeError):
        cascade.register_tool("x", "not callable")
