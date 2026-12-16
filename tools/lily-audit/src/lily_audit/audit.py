"""Cost-decay audit: what share of an escalation log is repeatable traffic."""
from __future__ import annotations

from pathlib import Path

from spiderlily.finetune import cluster_queries, load_escalations


def audit_log(path: Path, llm_cost: float, local_cost: float) -> dict:
    rows = load_escalations(Path(path))
    clusters = cluster_queries(rows, min_count=1)
    repeatable = sum(c["count"] for c in clusters if c["count"] >= 2)
    total = len(rows)
    return {
        "total_escalations": total,
        "clusters": len(clusters),
        "repeatable_escalations": repeatable,
        "repeatable_pct": round(100.0 * repeatable / total, 2) if total else 0.0,
        "monthly_saving": repeatable * (llm_cost - local_cost),
    }


def decay_table(path: Path, llm_cost: float, local_cost: float, months: int = 6) -> list[dict]:
    """Month-by-month projection assuming repeatable questions get learned.

    Month m saves the share of repeatable traffic learned so far, ramping
    40% of the remaining repeatable traffic per month. Deterministic, no
    randomness. The ramp is a projection assumption, not a measurement.
    """
    r = audit_log(path, llm_cost=llm_cost, local_cost=local_cost)
    full = r["monthly_saving"]
    rows, learned = [], 0.0
    for m in range(1, months + 1):
        learned += (1 - learned) * 0.4
        rows.append({
            "month": m,
            "saving": round(full * learned, 4),
            "remaining_llm_cost": round(full - full * learned, 4),
        })
    return rows


def render_svg(rows: list[dict], out: Path) -> None:
    """Plain hand-written SVG line chart: savings per month."""
    w, h, pad = 640, 320, 48
    ymax = max((r["saving"] for r in rows), default=1.0) or 1.0
    pts = [
        (pad + i * (w - 2 * pad) / max(len(rows) - 1, 1),
         h - pad - (r["saving"] / ymax) * (h - 2 * pad))
        for i, r in enumerate(rows)
    ]
    poly = " ".join(f"{x:.1f},{y:.1f}" for x, y in pts)
    parts = [f'<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}">',
             f'<rect width="{w}" height="{h}" fill="white"/>',
             f'<polyline points="{poly}" fill="none" stroke="#0a7d32" stroke-width="3"/>']
    for x, y in pts:
        parts.append(f'<circle cx="{x:.1f}" cy="{y:.1f}" r="4" fill="#0a7d32"/>')
    parts.append(f'<text x="{pad}" y="24" font-size="16">Projected monthly savings after learning (USD)</text>')
    parts.append("</svg>")
    Path(out).write_text("\n".join(parts), encoding="utf-8")
