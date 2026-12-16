import json
from pathlib import Path

from lily_audit.audit import audit_log, decay_table

LOG = [
    {"query": "where is my order"},
    {"query": "where is my order"},
    {"query": "wherre is my order"},   # typo cluster, same tokens
    {"query": "how do I return an item"},
    {"query": "reset my password"},
]


def write_log(tmp_path: Path) -> Path:
    p = tmp_path / "escalations.jsonl"
    p.write_text("\n".join(json.dumps(r) for r in LOG), encoding="utf-8")
    return p


def test_repeatable_share(tmp_path):
    r = audit_log(write_log(tmp_path), llm_cost=0.99, local_cost=0.000002)
    # "where is my order" + typo = 3 escalations in one cluster -> 3/5 repeatable
    assert r["total_escalations"] == 5
    assert r["clusters"] == 3
    assert r["repeatable_escalations"] == 3
    assert abs(r["repeatable_pct"] - 60.0) < 0.01


def test_savings_money(tmp_path):
    r = audit_log(write_log(tmp_path), llm_cost=0.99, local_cost=0.000002)
    assert abs(r["monthly_saving"] - 3 * (0.99 - 0.000002)) < 0.001


def test_decay_monotone(tmp_path):
    rows = decay_table(write_log(tmp_path), llm_cost=0.99, local_cost=0.000002, months=6)
    assert rows[0]["month"] == 1
    saved = [row["saving"] for row in rows]               # cumulative saving grows
    assert saved == sorted(saved)
    remaining = [row["remaining_llm_cost"] for row in rows]  # LLM cost decays, never grows
    assert remaining == sorted(remaining, reverse=True)
    assert len(rows) == 6
