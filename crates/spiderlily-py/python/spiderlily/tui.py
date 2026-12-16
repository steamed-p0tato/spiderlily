"""SpiderLily terminal UI, built on Rich (the Python layer; inference stays Rust).

Run it with::

    python -m spiderlily.tui [pack.json|.lily] [--upstream-url URL] [--learn]

Inference runs in-process through the native ``spiderlily`` SDK (Rust
``spiderlily-core`` via PyO3); this module only renders the interface in the
stark WARL idiom — a ``▌`` block sigil for titles, uppercase labels, dotted
leader readouts, square panels, and a cold-steel palette with a few semantic
accents (moss = hit, amber = escalate, blood = safety/err). Rich handles the
color, panels, spinner, and input box properly, so it looks correct in a real
terminal.

Dependencies: ``rich`` (install with ``pip install rich``). The SDK's native
core and stdlib layer are unchanged.
"""

from __future__ import annotations

import argparse
import re
import sys
import time
from pathlib import Path

try:
    from rich import box
    from rich.console import Console, Group
    from rich.panel import Panel
    from rich.padding import Padding
    from rich.prompt import Prompt
    from rich.table import Table
    from rich.text import Text
    from rich.theme import Theme
except ImportError as e:  # pragma: no cover
    print("Rich is required for the TUI:  pip install rich", file=sys.stderr)
    raise SystemExit(1) from e

try:
    import spiderlily
    from spiderlily import LearningCascade, Session
except ImportError as e:  # pragma: no cover
    print("native spiderlily SDK not installed (maturin develop --release)", file=sys.stderr)
    raise SystemExit(1) from e

# --- WARL palette -----------------------------------------------------------
THEME = Theme(
    {
        "brand": "bold #c4c4c4",   # ash white
        "accent": "#6f8f8f",       # cold steel-cyan
        "muted": "#858a91",        # concrete grey
        "ghost": "#4c5056",       # separators / low-priority
        "frame": "#5c6168",       # steel structure
        "ok": "#7c8a66",          # dull moss (hits)
        "warn": "#a8794a",       # oxidized amber (escalations / spinner)
        "err": "#9a4a4a",        # muted blood (errors / safety)
        "tool": "#8a9595",       # pale steel
        "user": "#a6a6a6",       # ash (user prompt)
    }
)

console = Console(theme=THEME)


def _fmt_latency(us: int) -> str:
    if us >= 1000:
        return f"{us / 1000:.1f}ms"
    return f"{us}µs"


# --- Welcome / header -------------------------------------------------------
def render_welcome(engine, pack_label: str, load_ms: float, version: str) -> None:
    """A clean bordered welcome panel. Grid of plain-text readouts — no block
    sigils or dotted leaders, so it can't misalign against a wide-glyph font."""
    grid = Table.grid(padding=(0, 1))
    grid.add_column(justify="left")
    grid.add_column(justify="left")
    grid.add_row(
        Text.assemble(("PACK", "muted"), (f"  {pack_label}", "accent")),
        Text.assemble(("RULES", "muted"), (f"  {engine.rule_count}", "accent")),
    )
    grid.add_row(
        Text.assemble(("LOADED", "muted"), (f"  {load_ms:.1f} ms", "accent")),
        Text.assemble(("ENGINE", "muted"), ("  deterministic · rule-based", "accent")),
    )
    body = Group(
        Text.assemble(("SPIDERLILY ", "brand"), (f"v{version}", "muted"),
                      ("   /help for commands", "ghost")),
        grid,
    )
    console.print()
    console.print(Padding(Panel(body, box=box.SQUARE, border_style="frame",
                                padding=(1, 2)), (0, 0, 0, 0)))
    console.print()


# --- Chat rendering ---------------------------------------------------------
def render_user(text: str) -> None:
    console.print(Text.assemble(
        ("▌ ", "user"), ("you  ", "user"), (text, "brand")
    ))


def render_bot(reply, resp, priority) -> None:
    """One bot turn: metadata sigil line (moss/amber/blood) + the reply text."""
    lat = _fmt_latency(resp.latency_us)
    if resp.escalate:
        console.print(Text.assemble(
            ("▌ ", "warn"), ("escalated · ", "warn"), (f"{lat} · below threshold", "muted")
        ))
        return
    is_safety = priority is not None and priority >= spiderlily.SAFETY_PRIORITY_MIN
    if is_safety:
        console.print(Text.assemble(
            ("▌ SAFETY ", "err"), (f"{resp.rule_id} · {lat}", "muted")
        ))
    else:
        console.print(Text.assemble(
            ("▌ ", "ok"), (f"{resp.rule_id} · ", "ok"),
            (f"{lat} · conf {resp.confidence:.2f}", "muted")
        ))
    if resp.reply is not None:
        console.print(Text(f"  {resp.reply}", style="brand"))
    tc = getattr(resp, "tool_call", None)
    if tc:
        _render_tool_call(tc)


def render_forwarded(reply: str, latency_us: int, learned: bool) -> None:
    """A live-escalation (upstream LLM) result in the WARL idiom."""
    tag = "learned" if learned else "forwarded"
    console.print(Text.assemble(
        ("▌ ", "warn"), (f"upstream {tag} · ", "warn"),
        (f"{_fmt_latency(latency_us)}", "muted")
    ))
    if reply:
        console.print(Text(f"  {reply}", style="brand"))


def _render_tool_call(tool_call: dict) -> None:
    """A deterministic tool call in the WARL idiom: steel sigil + args."""
    name = tool_call.get("name", "?")
    args = tool_call.get("arguments") or {}
    arg_str = ", ".join(f"{k}={v}" for k, v in args.items())
    console.print(Text.assemble(
        ("▌ ", "accent"), ("tool ", "accent"),
        (f"{name}({arg_str})", "brand"),
    ))


def render_rules_summary(engine, pack_label: str, filter_: str | None) -> None:
    rows = engine.rules_summary()
    if filter_:
        f = filter_.lower()
        rows = [r for r in rows if f in r["id"].lower() or f in r["domain"].lower()]
    if not rows:
        console.print(Text(f"(no matching rules in {pack_label})", style="ghost"))
        return
    table = Table(box=box.SQUARE, expand=False, padding=(0, 1))
    table.add_column("rule", style="#6f8f8f")
    table.add_column("domain", style="#858a91")
    for r in rows[:40]:
        table.add_row(r["id"], r["domain"])
    more = f" …(+{len(rows) - 40})" if len(rows) > 40 else ""
    console.print(Padding(table, (0, 2, 0, 0)))
    console.print(Text(f"{len(rows)} rule(s){more}", style="ghost"))


def render_slots(session: Session) -> None:
    slots = session.slots
    if not slots:
        console.print(Text("(no slots captured yet)", style="ghost"))
        return
    table = Table(box=box.SQUARE, expand=False, padding=(0, 1))
    table.add_column("slot", style="#6f8f8f")
    table.add_column("value", style="#c4c4c4")
    for k, v in slots.items():
        table.add_row(k, v)
    console.print(Padding(table, (0, 2, 0, 0)))


def _shadow_table(stats: list[dict]) -> Table:
    """WARL-styled square table of the shadow agreement gate."""
    table = Table(box=box.SQUARE, expand=False, padding=(0, 1))
    table.add_column("rule", style="#6f8f8f")
    table.add_column("agreement", style="#858a91")
    table.add_column("status", style="#858a91")
    for s in stats:
        agree = s.get("agree", 0)
        status = "promote-ready" if agree >= 2 else "parked"
        style = "#7c8a66" if agree >= 2 else "#a8794a"
        table.add_row(s.get("rule_id", s.get("id", "?")), str(agree), Text(status, style=style))
    return table


def _render_help_hint() -> None:
    console.print(Text("(type /help to list commands)", style="ghost"))


def render_help() -> None:
    lines = [
        ("/help", "show this help"),
        ("/reset", "clear session memory"),
        ("/slots", "list captured slots"),
        ("/rules [filter]", "list compiled rules"),
        ("/shadow [promote]", "shadow table / promote proven rules (--shadow mode)"),
        ("/threshold <0.0–1.0>", "set the abstention threshold"),
        ("/exit", "quit (Ctrl+C / Ctrl+D work too)"),
    ]
    table = Table(box=None, expand=False, padding=(0, 1), show_edge=False)
    table.add_column(style="#6f8f8f")
    table.add_column(style="#858a91")
    for cmd, desc in lines:
        table.add_row(cmd, desc)
    console.print(Padding(table, (0, 2, 0, 0)))


# --- Slash commands ---------------------------------------------------------
_SLASH_RE = re.compile(r"^/(?P<cmd>\w+)(?:\s+(?P<arg>.*))?$")


def parse_slash(text: str) -> tuple[str, str | None] | None:
    m = _SLASH_RE.match(text.strip())
    if not m:
        return None
    cmd = m.group("cmd").lower()
    arg = (m.group("arg") or "").strip() or None
    known = {"help", "reset", "slots", "rules", "shadow", "threshold", "exit", "quit"}
    if cmd not in known:
        return ("unknown", text.strip())
    return (cmd, arg)


# --- REPL loop --------------------------------------------------------------
def repl(engine, pack_label: str, version: str, load_ms: float,
         session: Session, cascade: LearningCascade | None = None) -> None:
    render_welcome(engine, pack_label, load_ms, version)
    turns = escalated = 0
    latencies: list[int] = []

    while True:
        try:
            raw = Prompt.ask(Text.assemble(("▌ ", "user")),
                             show_default=False)
        except (EOFError, KeyboardInterrupt):
            console.print()
            console.print(Text("bye", style="ghost"))
            break
        text = raw.strip()
        if not text:
            continue

        slash = parse_slash(text)
        if slash:
            cmd, arg = slash
            if cmd == "help":
                render_help()
            elif cmd == "reset":
                session.reset()
                console.print(Text("(session cleared)", style="ghost"))
            elif cmd == "slots":
                render_slots(session)
            elif cmd == "rules":
                render_rules_summary(engine, pack_label, arg)
            elif cmd == "shadow":
                if cascade is None or not getattr(cascade, "shadow", False):
                    console.print(Text(
                        "(shadow learning off — run with --shadow to gate rules behind agreement)",
                        style="ghost"))
                elif arg == "promote":
                    n = cascade.promote()
                    console.print(Text(f"{n} shadow rule(s) promoted to the served pack", style="ok"))
                else:
                    stats = cascade.shadow_stats()
                    if not stats:
                        console.print(Text("(no shadow rules parked yet)", style="ghost"))
                    else:
                        console.print(Padding(_shadow_table(stats), (0, 2, 0, 0)))
            elif cmd == "threshold":
                try:
                    val = float(arg)
                except (TypeError, ValueError):
                    console.print(Text(f"invalid threshold: {arg!r}", style="err"))
                    continue
                if not (0.0 <= val <= 1.0):
                    console.print(Text("threshold must be within 0.0–1.0", style="err"))
                    continue
                engine.set_threshold(val)
                console.print(Text(f"threshold → {val:.2f}", style="muted"))
            elif cmd in ("exit", "quit"):
                break
            else:
                console.print(Text(f"unknown command: /{text}", style="err"))
                _render_help_hint()
            _footer(engine, pack_label, turns, escalated, len(session.slots), latencies)
            continue

        # A user turn.
        render_user(text)
        if cascade is not None:
            out = cascade.respond(text, session)
            if out["escalated"]:
                escalated += 1
                latencies.append(out.get("latency_us", 0))
                render_forwarded(out.get("reply"), out.get("latency_us", 0), out.get("learned", False))
            else:
                turns += 1
                latencies.append(out.get("latency_us", 0))
                priority = out.get("rule_id") and engine.rule_priority(out["rule_id"])
                console.print(Text.assemble(
                    ("▌ ", "ok"), (f"{out.get('rule_id')} · ", "ok"),
                    (f"{_fmt_latency(out.get('latency_us',0))} · conf {out.get('confidence',0):.2f}", "muted")
                ))
                if out.get("reply"):
                    console.print(Text(f"  {out['reply']}", style="brand"))
                tc = out.get("tool_call")
                if tc:
                    _render_tool_call(tc)
                    if "tool_result" in out:
                        res = out["tool_result"]
                        import json as _json
                        console.print(Text(f"  result: {_json.dumps(res)}", style="ghost"))
        else:
            resp = engine.respond(text, session)
            turns += 1
            latencies.append(resp.latency_us)
            if resp.escalate:
                escalated += 1
            priority = resp.rule_id and engine.rule_priority(resp.rule_id)
            render_bot(resp.reply, resp, priority)
        _footer(engine, pack_label, turns, escalated, len(session.slots), latencies)


def _footer(engine, pack_label, turns, escalated, slots, latencies) -> None:
    p50 = sorted(latencies)[len(latencies) // 2] if latencies else None
    p50s = _fmt_latency(p50) if p50 is not None else "—"
    console.print(Text.assemble(
        (f"pack: {pack_label} ({engine.rule_count} rules) ", "ghost"),
        (f"│ threshold: {engine.threshold:.2f} ", "ghost"),
        (f"│ turns: {turns} │ escalated: {escalated} │ slots: {slots} │ p50: {p50s}", "ghost"),
    ))
    console.print()


# --- Entrypoint -------------------------------------------------------------
def _load(path: str | None, label: str | None):
    if path is None:
        candidate = Path("examples/domain-support-50.json")
        if not candidate.exists():
            # Fall back to a repo-relative path (running from anywhere).
            candidate = Path(__file__).resolve().parents[3] / "examples" / "domain-support-50.json"
        if not candidate.exists():
            raise SystemExit("no pack given and examples/domain-support-50.json not found")
        path, label = str(candidate), label or "domain-support-50 (built-in)"
    else:
        label = label or Path(path).name
    p = Path(path)
    if not p.exists():
        raise SystemExit(f"pack not found: {p}")
    t0 = time.perf_counter()
    engine = spiderlily.load(str(p))
    ms = (time.perf_counter() - t0) * 1000.0
    return engine, label, ms


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(prog="spiderlily.tui", description="SpiderLily Rich terminal UI")
    ap.add_argument("pack", nargs="?", help="pack (.json or .lily); defaults to examples/domain-support-50.json")
    ap.add_argument("--pack-label", default=None)
    ap.add_argument("--upstream-url", default=None, help="enable live LLM escalation")
    ap.add_argument("--upstream-key", default=None)
    ap.add_argument("--learn", action="store_true", help="store escalated answers as new rules")
    ap.add_argument("--shadow", action="store_true",
                    help="shadow-gate learned rules: park them until agreement proves them")
    args = ap.parse_args(argv)

    engine, label, load_ms = _load(args.pack, args.pack_label)
    version = spiderlily.__version__
    session = spiderlily.Session()

    cascade = None
    if args.upstream_url:
        cascade = _make_cascade(args, engine)

    repl(engine, label, version, load_ms, session, cascade=cascade)
    return 0


def _make_cascade(args, engine) -> LearningCascade:
    """Live-learning needs an editable JSON pack; .lily → forward-only."""
    import pathlib
    src = pathlib.Path(args.pack)
    is_json = bool(args.pack) and src.suffix.lower() == ".json" and src.exists()
    if is_json:
        return LearningCascade.from_file(
            str(src), upstream_url=args.upstream_url,
            upstream_key=args.upstream_key, learn=args.learn,
            shadow=args.shadow,
        )
    return LearningCascade(
        engine, upstream_url=args.upstream_url,
        upstream_key=args.upstream_key, learn=False,
        shadow=args.shadow,
    )


if __name__ == "__main__":
    raise SystemExit(main())
