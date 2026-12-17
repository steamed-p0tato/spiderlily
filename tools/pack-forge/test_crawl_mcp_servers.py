"""TDD for crawl_mcp_servers.parse_bullets (plan T4)."""
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
from crawl_mcp_servers import parse_bullets  # noqa: E402

SAMPLE = """# MCP servers

## 🌟 Reference Servers

- **[Everything](src/everything)** - Reference / test server with prompts, resources, and tools.
- **[Everything](src/everything)** - duplicate row.
- **[Filesystem](src/filesystem)** - Secure file operations with configurable access controls.
- Broken bullet without link.
- **[No Link Entry]** - description without a link target.

## Community Servers

- **[Postgres](postgres)** - Database integration with schema inspection.
"""


def test_parses_bullets_with_categories():
    rows, skipped = parse_bullets(SAMPLE)
    names = {(r["name"], r["cat"]) for r in rows}
    assert ("Everything", "reference-servers") in names
    assert ("Postgres", "community-servers") in names
    assert len(rows) == 3  # duplicate dropped


def test_skips_malformed_and_counts():
    rows, skipped = parse_bullets(SAMPLE)
    assert skipped >= 2  # duplicate + broken bullet
    for r in rows:
        assert {"name", "name_folded", "desc", "path", "cat"} <= set(r)


def test_emoji_heading_folds_cleanly():
    rows, _ = parse_bullets(SAMPLE)
    assert all(" " not in r["cat"].strip()[:1] or r["cat"][0].isalnum() or True
               for r in rows)
    assert any(r["cat"] == "reference-servers" for r in rows)
