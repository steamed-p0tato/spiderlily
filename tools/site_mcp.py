#!/usr/bin/env python3
"""site_mcp.py — the landing-page funnel, served to the agent over MCP.

Reads the SAME SQLite file lily-site writes (crates/lily-site): events and leads.
Run it next to the site server (VPS or localhost) and point the agent at it:

    stdio (local):    uv run --with 'mcp<2' tools/site_mcp.py --db lily-site.db
    streamable HTTP:  uv run --with 'mcp<2' tools/site_mcp.py --db lily-site.db --http --port 8765
                      (then add http://127.0.0.1:8765/mcp as a remote MCP server;
                       from off-box, reach it through the VPS via ssh -L or Caddy)

Tools:
    funnel_summary(days)   views, demo runs, copies, console states, leads + the
                           view -> demo_run -> copy_command -> lead conversion chain
    recent_events(e, limit) raw event rows, newest first, optional name filter
    leads(limit)           captured emails, newest first
"""

from __future__ import annotations

import argparse
import json
import sqlite3
import time

from mcp.server.fastmcp import FastMCP

mcp = FastMCP("spiderlily-funnel")
_DB = "lily-site.db"


def _conn() -> sqlite3.Connection:
    conn = sqlite3.connect(f"file:{_DB}?mode=ro", uri=True)
    conn.row_factory = sqlite3.Row
    return conn


@mcp.tool()
def funnel_summary(days: int = 7) -> str:
    """Funnel counts for the last N days: views, demo runs, copies, leads, and the
    conversion chain view -> demo_run -> copy_command -> lead."""
    since = int((time.time() - days * 86400) * 1000)
    with _conn() as c:
        rows = c.execute(
            "SELECT e, COUNT(*) n FROM events WHERE ts >= ? GROUP BY e ORDER BY n DESC",
            (since,),
        ).fetchall()
        counts = {r["e"]: r["n"] for r in rows}
        leads = c.execute("SELECT COUNT(*) n FROM leads WHERE ts >= ?", (since,)).fetchone()["n"]
    chain = {
        "view": counts.get("view", 0),
        "demo_run": counts.get("demo_run", 0),
        "demo_auto": counts.get("demo_auto", 0),
        "copy_command": counts.get("copy_command", 0),
        "lead": leads,
    }
    def pct(a: int, b: int) -> str:
        return f"{(100 * b / a):.1f}%" if a else "n/a"
    summary = {
        "window_days": days,
        "chain": chain,
        "view_to_demo_run": pct(chain["view"], chain["demo_run"]),
        "demo_run_to_copy": pct(chain["demo_run"], chain["copy_command"]),
        "view_to_lead": pct(chain["view"], chain["lead"]),
        "all_events": counts,
    }
    return json.dumps(summary, indent=2)


@mcp.tool()
def recent_events(e: str | None = None, limit: int = 50) -> str:
    """Raw event rows, newest first. Optional filter by event name (e.g. copy_command)."""
    with _conn() as c:
        if e:
            rows = c.execute(
                "SELECT ts, e, session, page, meta FROM events WHERE e = ? ORDER BY ts DESC LIMIT ?",
                (e, limit),
            ).fetchall()
        else:
            rows = c.execute(
                "SELECT ts, e, session, page, meta FROM events ORDER BY ts DESC LIMIT ?",
                (limit,),
            ).fetchall()
    out = [dict(r) for r in rows]
    return json.dumps(out, indent=2)


@mcp.tool()
def leads(limit: int = 50) -> str:
    """Captured emails, newest first (ts is ms since epoch)."""
    with _conn() as c:
        rows = c.execute(
            "SELECT ts, email, source FROM leads ORDER BY ts DESC LIMIT ?", (limit,)
        ).fetchall()
    return json.dumps([dict(r) for r in rows], indent=2)


def main() -> None:
    global _DB
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--db", default="lily-site.db", help="path to the lily-site SQLite file")
    ap.add_argument("--http", action="store_true", help="serve streamable-http instead of stdio")
    ap.add_argument("--port", type=int, default=8765)
    ap.add_argument("--host", default="127.0.0.1")
    args = ap.parse_args()
    _DB = args.db
    if args.http:
        mcp.settings.host = args.host
        mcp.settings.port = args.port
        mcp.run(transport="streamable-http")
    else:
        mcp.run(transport="stdio")


if __name__ == "__main__":
    main()
