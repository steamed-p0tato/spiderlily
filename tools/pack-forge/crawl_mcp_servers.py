"""Crawl the modelcontextprotocol/servers README into packs/api-registry/mcp.json.

Plan T4. Format: `- **[Name](path)** - description` bullets under `## ` headings.
Parse TDD'd in test_crawl_mcp_servers.py; dedupe + skip mirror T1's edge cases.
"""
import json
import re
import unicodedata
import urllib.request
from pathlib import Path

README_URL = "https://raw.githubusercontent.com/modelcontextprotocol/servers/main/README.md"
OUT = Path(__file__).resolve().parents[2] / "packs" / "api-registry" / "mcp.json"
BULLET = re.compile(r"^- \*\*\[(.+?)\]\((\S+?)\)\*\*\s*-\s*(.+?)\s*$")


def fold(text: str) -> str:
    decomposed = unicodedata.normalize("NFD", text)
    return "".join(c for c in decomposed if not unicodedata.combining(c)).lower().strip()


def slug(text: str) -> str:
    return re.sub(r"[^a-z0-9]+", "-", fold(text)).strip("-") or "misc"


def parse_bullets(md_text: str):
    rows, skipped, seen = [], 0, set()
    cat = ""
    for line in md_text.splitlines():
        if line.startswith("## ") and not line.startswith("###"):
            cat = slug(line[3:].strip())
            continue
        stripped = line.strip()
        m = BULLET.match(stripped)
        if not m:
            if stripped.startswith("- ") and "**[" in stripped:
                skipped += 1  # looks like a server entry but malformed
            continue
        name, path, desc = m.group(1), m.group(2), m.group(3)
        key = (name.lower(), path)
        if key in seen:
            skipped += 1
            continue
        seen.add(key)
        rows.append({"name": name, "name_folded": fold(name), "desc": desc,
                     "path": path, "cat": cat})
    return rows, skipped


def main() -> int:
    if OUT.exists():
        print(f"already crawled: {len(json.loads(OUT.read_text())['servers'])} servers")
        return 0
    req = urllib.request.Request(README_URL, headers={"User-Agent": "spiderlily-pack-forge"})
    md = urllib.request.urlopen(req, timeout=60).read().decode("utf-8")
    servers, skipped = parse_bullets(md)
    OUT.parent.mkdir(parents=True, exist_ok=True)
    OUT.write_text(json.dumps({"source": README_URL, "servers": servers,
                               "skipped": skipped}, ensure_ascii=False, indent=1))
    print(f"kept {len(servers)} mcp servers, skipped {skipped} -> {OUT}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
