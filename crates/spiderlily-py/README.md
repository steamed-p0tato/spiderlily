# SpiderLily Python SDK

Native in-process inference for SpiderLily rule packs (`.lily` / `.json`) via
PyO3, plus a zero-dependency stdlib client for `spiderlily-server`.

```python
import spiderlily

engine = spiderlily.load("domain-support-50.lily")  # or .json
session = spiderlily.Session()
res = engine.respond("track my order ord-123456", session)
print(res.reply, res.confidence, res.rule_id)

# Tiered local -> hosted escalation:
cascade = spiderlily.CascadeEngine(engine, upstream_url="https://api.example.com")
out = cascade.respond("something out of distribution", session)

# Hosted API:
client = spiderlily.Client("https://api.example.com", api_key="sl_live_...")
client.respond("hello", session_id="s1")
client.deploy("domain-support-50.lily")
```

Build (from this directory, with the repo `.venv` active):

```sh
maturin develop --release
pytest
```

`Engine.respond` releases the GIL during matching, so multi-threaded Python
apps scale across cores. The pure-Python layer (`CascadeEngine`, `Client`)
uses only the standard library (`urllib.request`).
