"""TDD for crawl_public_apis.parse_table (plan T1)."""
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
from crawl_public_apis import parse_table  # noqa: E402

SAMPLE = """## Animals

| API | Description | Auth | HTTPS | CORS | Link |
|---|---|---|---|---|---|
| Dogs | dog pics | apiKey | Yes | Yes | https://dogs.com |
| Dogs | dog pics dup | apiKey | Yes | Yes | https://dogs.com |
| Broken API | no link | No | Yes | No |  |
| César API | quotes | No | Yes | Unknown | https://cesar.example |

## Fun

| API | Description | Auth | HTTPS | CORS | Link |
|---|---|---|---|---|---|
| NotADuck | rubber duck facts | No | Yes | Yes | https://ducks.example |
| DuckBot | duck bot | `apiKey` | Yes | Yes | https://duckbot.example |
"""


def test_keeps_good_rows_with_category():
    rows, skipped = parse_table(SAMPLE)
    names = {(r["name"], r["cat"]) for r in rows}
    assert ("Dogs", "animals") in names
    assert ("César API", "animals") in names
    assert ("NotADuck", "fun") in names
    assert ("DuckBot", "fun") in names
    assert len(rows) == 4
    duckbot = [r for r in rows if r["name"] == "DuckBot"][0]
    assert duckbot["url"] == "https://duckbot.example"  # 5-col link extraction
    assert duckbot["auth"] == "apiKey"  # backticks stripped


def test_skips_duplicate_and_empty_link():
    rows, skipped = parse_table(SAMPLE)
    assert skipped >= 2  # duplicate (name,url) + empty link
    urls = [r["url"] for r in rows]
    assert urls.count("https://dogs.com") == 1
    assert all(r["url"].startswith("http") for r in rows)


def test_folded_name_available():
    rows, _ = parse_table(SAMPLE)
    cesar = [r for r in rows if r["name"] == "César API"][0]
    assert cesar["name_folded"] == "cesar api"
    dogs = [r for r in rows if r["name"] == "Dogs"][0]
    assert dogs["name_folded"] == "dogs"


def test_fields_complete():
    rows, _ = parse_table(SAMPLE)
    for r in rows:
        assert {"name", "name_folded", "desc", "auth", "https", "cors", "url", "cat"} <= set(r)
