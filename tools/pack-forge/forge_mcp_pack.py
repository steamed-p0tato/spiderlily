"""Forge MCP-registry rules from crawled server records (plan T4).

Reuses make_rule from forge_registry_pack (DRY). Intents: exists ("is there an
mcp server for X"), connect ("how do I connect X to claude"), what_is.
"""
import json
from pathlib import Path

from forge_registry_pack import PACK_DIR, make_rule, slug

VERIFIED = "2026-12-17"
REPO = "https://github.com/modelcontextprotocol/servers/tree/main"

# intent -> (terms, reply template). {name}/{desc}/{path} fields.
MCP_INTENTS = {
    "exists": (
        ["available", "there", "exist", "is there", "any"],
        "Yes — there is an official MCP server for {name}: {desc}. Source: {repo}/{path}",
    ),
    "connect": (
        ["connect", "claude", "install", "setup", "set up", "add", "wire"],
        "Connect the {name} MCP server: follow {repo}/{path} — add it to your MCP client "
        "config (claude_desktop_config.json) and restart. (registry, last verified "
        + VERIFIED + ")",
    ),
    "what_is": (
        ["what", "about", "tell", "describe"],
        "{name} is an MCP server: {desc}. Source: {repo}/{path}",
    ),
}
TERM_CAP = 3  # terms per intent (rules per server)


def mcp_avoid(servers: list, server: dict) -> list:
    own = set(server["name_folded"].split())
    freq = {}
    for other in servers:
        if other["name_folded"] != server["name_folded"]:
            for t in other["name_folded"].split():
                freq[t] = freq.get(t, 0) + 1
    return [t for t, c in freq.items()
            if c == 1 and t not in own and len(t) >= 5 and t.isalpha()
            and not any(t.startswith(o) or o.startswith(t) for o in own)][:12]


def forge_mcp_rule(server: dict, intent: str, term: str, avoid: list) -> dict:
    _, reply_tpl = MCP_INTENTS[intent]
    reply = reply_tpl.format(name=server["name"], desc=server["desc"],
                             path=server["path"], repo=REPO)
    return make_rule(
        f"mcp.{slug(intent)}.{slug(term)}.{slug(server['name_folded'])}",
        "mcp", slug(server["cat"]), server["name_folded"].split(), term, avoid, reply)


def forge_mcp_pack(servers: list) -> dict:
    rules, seen = [], set()
    for server in servers:
        avoid = mcp_avoid(servers, server)
        for intent, terms in MCP_INTENTS.items():
            for term in terms[0][:TERM_CAP]:
                rule = forge_mcp_rule(server, intent, term, avoid)
                if rule["id"] in seen:
                    rule["id"] = f"{rule['id']}.{slug(server['cat'])}"
                if rule["id"] in seen:
                    continue
                seen.add(rule["id"])
                rules.append(rule)
    return {"version": 1, "rules": rules}


def main() -> int:
    servers = json.loads((PACK_DIR / "mcp.json").read_text())["servers"]
    pack = forge_mcp_pack(servers)
    out = PACK_DIR / "mcp-pack.json"
    out.write_text(json.dumps(pack, ensure_ascii=False))
    print(f"forged {len(pack['rules'])} mcp rules -> {out}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
