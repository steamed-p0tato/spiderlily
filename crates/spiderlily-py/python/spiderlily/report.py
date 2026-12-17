"""The money view: what share of your escalations is repeatable traffic.

The Rust server owns the raw truth (GET /v1/report). This module is the
client-facing presentation: savings in USD, a month-by-month decay
projection, and the shareable SVG curve.
"""
from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path
from typing import Optional

from .client import Client

__all__ = ["report_for", "savings", "decay_table", "write_svg", "main"]


def report_for(url: str, api_key: str, timeout: float = 30.0) -> dict:
    """Fetch the tenant's repeat-traffic truth from GET /v1/report."""
    c = Client(url, api_key, timeout=timeout)
    return c._request("GET", "/v1/report")


def savings(repeatable: int, llm_cost: float, local_cost: float = 0.0) -> float:
    """USD saved per period: only REPEATABLE escalations stop being billed."""
    return repeatable * (llm_cost - local_cost)


def decay_table(full_saving: float, months: int = 6, ramp: float = 0.4) -> list[dict]:
    """Month-by-month projection of the learning loop (labeled assumption).

    Each month promotes `ramp` of what is still missed into proven rules:
    cumulative saving grows, the remaining LLM cost decays to ~0.
    """
    rows: list[dict] = []
    learned = 0.0
    for m in range(1, months + 1):
        learned += (1 - learned) * ramp
        rows.append({
            "month": m,
            "saving": round(full_saving * learned, 4),
            "remaining_llm_cost": round(full_saving * (1 - learned), 4),
        })
    return rows


def write_svg(rows: list[dict], out: Path) -> None:
    """Plain hand-written SVG: cumulative saving per month."""
    w, h, pad = 640, 320, 48
    ymax = max((r["saving"] for r in rows), default=1.0) or 1.0
    n = max(len(rows) - 1, 1)
    pts = [(pad + i * (w - 2 * pad) / n,
            h - pad - (r["saving"] / ymax) * (h - 2 * pad))
           for i, r in enumerate(rows)]
    poly = " ".join(f"{x:.1f},{y:.1f}" for x, y in pts)
    parts = [f'<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}">',
             f'<rect width="{w}" height="{h}" fill="white"/>',
             f'<polyline points="{poly}" fill="none" stroke="#0a7d32" stroke-width="3"/>']
    for x, y in pts:
        parts.append(f'<circle cx="{x:.1f}" cy="{y:.1f}" r="4" fill="#0a7d32"/>')
    parts.append(f'<text x="{pad}" y="24" font-size="16">Projected monthly savings after learning (USD)</text>')
    parts.append("</svg>")
    Path(out).write_text("\n".join(parts), encoding="utf-8")


def main(argv: Optional[list[str]] = None) -> int:
    p = argparse.ArgumentParser(prog="python -m spiderlily.report",
                                description="Your support bill's decay curve under SpiderLily")
    p.add_argument("--url", required=True, help="frontdoor base URL, e.g. http://127.0.0.1:8080")
    p.add_argument("--key", required=True, help="tenant API key (sl_live_...)")
    p.add_argument("--llm-cost", type=float, default=0.99, help="USD per resolution you pay today")
    p.add_argument("--local-cost", type=float, default=0.000002, help="USD per local hit")
    p.add_argument("--months", type=int, default=6)
    p.add_argument("--svg", metavar="FILE", help="write the decay curve SVG here")
    p.add_argument("--json", action="store_true", dest="as_json")
    a = p.parse_args(argv)

    rep = report_for(a.url, a.key)
    save = savings(rep["repeatable"], a.llm_cost, a.local_cost)
    if a.as_json:
        out = dict(rep)
        out["monthly_saving"] = round(save, 4)
        out["decay"] = decay_table(save, a.months)
        print(json.dumps(out, indent=2))
    else:
        print(f"escalated misses:      {rep['total']}")
        print(f"repeatable (re-asks):  {rep['repeatable']} ({rep['share_pct']}%)")
        print(f"monthly saving:        ${save:.2f} at ${a.llm_cost}/resolution")
    if a.svg:
        rows = decay_table(save, a.months)
        write_svg(rows, Path(a.svg))
        print(f"wrote {a.svg}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
