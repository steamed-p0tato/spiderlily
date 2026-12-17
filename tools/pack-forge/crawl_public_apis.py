"""Crawl the public-apis README into packs/api-registry/apis.json.

Plan T1. Parse is TDD'd in test_crawl_public_apis.py (edge cases E4, E5, E6).
"""
import json
import re
import sys
import unicodedata
import urllib.request
from pathlib import Path

README_URL = "https://raw.githubusercontent.com/public-apis/public-apis/master/README.md"
OUT = Path(__file__).resolve().parents[2] / "packs" / "api-registry" / "apis.json"


def fold(text: str) -> str:
    """Fold accents to ASCII lowercase (the engine normalizer's behaviour)."""
    decomposed = unicodedata.normalize("NFD", text)
    return "".join(c for c in decomposed if not unicodedata.combining(c)).lower().strip()


def parse_table(md_text: str):
    """Parse the public-apis README into (rows, skipped_count).

    Rows: name, name_folded, desc, auth, https, cors, url, cat.
    Skips: header/separator rows, empty name or non-http url (E4),
    duplicate (name.lower(), url) keep-first (E5). Accents folded (E6).
    """
    rows, skipped, seen = [], 0, set()
    cat = ""
    for line in md_text.splitlines():
        if line.startswith("#") and not line.startswith("####"):
            cat = fold(line.lstrip("#").strip())
            continue
        if not line.strip().startswith("|"):
            continue
        cells = [c.strip() for c in line.strip().strip("|").split("|")]
        if len(cells) == 5:
            # public-apis format: [API](url) | desc | auth | https | cors
            m = re.match(r"\[(.+?)\]\((https?://[^)\s]+)\)", cells[0])
            if not m:
                if cells[0] and not set(cells[0]) <= set("-: "):
                    skipped += 1
                continue
            name, url = m.group(1), m.group(2)
            desc, auth, https, cors = cells[1:]
        elif len(cells) == 6:
            name, desc, auth, https, cors, url = cells
        else:
            continue
        name = name.strip("`").strip()
        if set(name) <= set("-: ") or name.lower() == "api":
            continue
        if not name or not url.lower().startswith("http"):
            skipped += 1
            continue
        key = (name.lower(), url)
        if key in seen:
            skipped += 1
            continue
        seen.add(key)
        rows.append({
            "name": name, "name_folded": fold(name), "desc": desc,
            "auth": auth.strip("`"), "https": https, "cors": cors, "url": url, "cat": cat,
        })
    return rows, skipped


def main() -> int:
    if OUT.exists():
        data = json.loads(OUT.read_text())
        print(f"already crawled: {len(data['apis'])} apis at {data['crawled_at']}")
        return 0
    req = urllib.request.Request(README_URL, headers={"User-Agent": "spiderlily-pack-forge"})
    md = urllib.request.urlopen(req, timeout=60).read().decode("utf-8")
    apis, skipped = parse_table(md)
    OUT.parent.mkdir(parents=True, exist_ok=True)
    OUT.write_text(json.dumps({
        "source": README_URL,
        "crawled_at": sys.argv[1] if len(sys.argv) > 1 else "",
        "apis": apis,
        "skipped": skipped,
    }, ensure_ascii=False, indent=1))
    print(f"kept {len(apis)} apis, skipped {skipped} rows -> {OUT}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
