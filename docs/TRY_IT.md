# Try It Yourself — SpiderLily live cheat sheet

Everything below was just run live end-to-end on this machine. Copy-paste
and go. All paths are absolute; use the repo's `.venv` (the native module
lives there).

Repo root: `/home/memecat/Documents/modelascode/spiderlily`

## 0. One-time build (if you pulled fresh / partner shipped new code)

```sh
cd /home/memecat/Documents/modelascode/spiderlily
cargo build --release -p spiderlily-server -p spiderlily-cli
(cd crates/spiderlily-py && \
  VIRTUAL_ENV=../../.venv PATH=../../.venv/bin:$PATH \
  ../../.venv/bin/python -m maturin develop --release)
```

## 1. Compile JSON → `.lily` v2 + QPS benchmark

```sh
cd /home/memecat/Documents/modelascode/spiderlily
./target/release/lily compile examples/domain-support-50.json
#   -> examples/domain-support-50.lily  (57 KB, LILY magic + u16 version=2)
xxd examples/domain-support-50.lily | head -n 1   # LILY.. 0200 = version 2
.venv/bin/python crates/spiderlily-py/bench_qps.py 10000
#   QPS ~11,000  p50 5µs
```

## 2. Rich TUI (`--shadow` + tool calls)

```sh
cd /home/memecat/Documents/modelascode/spiderlily
# Plain TUI (built-in pack):
.venv/bin/python -m spiderlily.tui

# TUI with a tool_call rule (the 51-rule pack from step 3) + shadow gate:
.venv/bin/python -m spiderlily.tui /tmp/smoke/support-tool.json --shadow
#   /shadow            -> inspect the parked shadow table
#   /shadow promote    -> push proven rules into the served pack
```

## 3. Local server + `curl` tests (the full pipeline)

```sh
cd /home/memecat/Documents/modelascode/spiderlily
rm -rf /tmp/smoke-data
./target/release/spiderlily-server create-tenant --name smoke --data-dir /tmp/smoke-data
#   tenant_id: tn_XXXX      <- note this
#   api_key:   sl_live_XXXX <- note this (shown ONCE; only the hash is kept)

# Start the server in the background:
./target/release/spiderlily-server serve --bind 127.0.0.1:37777 --data-dir /tmp/smoke-data &

# Point the CLI at it + deploy the .lily pack:
./target/release/lily login --url http://127.0.0.1:37777 --key sl_live_XXXX
./target/release/lily deploy examples/domain-support-50.lily
./target/release/lily stats
```

The four `/v1/chat/completions` scenarios (substitute your `sl_live_XXXX`):

```sh
URL=http://127.0.0.1:37777; KEY=sl_live_XXXX

# (a) normal rule hit -> X-Spiderlily-Hit: true
curl -s $URL/v1/chat/completions -H "Authorization: Bearer $KEY" \
  -H 'Content-Type: application/json' -H 'X-Session-Id: s1' \
  -d '{"messages":[{"role":"user","content":"track my order ord-123456"}]}' -D - \
  | grep -iE "x-spiderlily|\"finish_reason\"|\"content\""

# (b) safety override -> X-Spiderlily-Rule: safety.payment-fraud
curl -s $URL/v1/chat/completions -H "Authorization: Bearer $KEY" \
  -H 'Content-Type: application/json' \
  -d '{"messages":[{"role":"user","content":"there is a fraudulent charge on my card"}]}' -D - \
  | grep -iE "x-spiderlily|\"content\""

# (c) OOD miss -> clean escalation payload + a line in escalations/<tenant>.jsonl
curl -s $URL/v1/chat/completions -H "Authorization: Bearer $KEY" \
  -H 'Content-Type: application/json' \
  -d '{"messages":[{"role":"user","content":"zzqxj wobblefnord quux"}]}'
cat /tmp/smoke-data/escalations/tn_XXXX.jsonl   # <- your tenant id
```

Tool-call multi-turn (needs a pack that carries a tool rule — the 51-rule
`support-tool.json` from step 4):

```sh
# turn 1: slot missing -> missing_slot_reply, no tool call
curl -s $URL/v1/chat/completions -H "Authorization: Bearer $KEY" \
  -H 'Content-Type: application/json' -H 'X-Session-Id: s-tool' \
  -d '{"messages":[{"role":"user","content":"track my order"}]}' -D - | grep x-spiderlily
# turn 2: slot filled -> finish_reason "tool_calls", OpenAI tool_calls JSON
curl -s $URL/v1/chat/completions -H "Authorization: Bearer $KEY" \
  -H 'Content-Type: application/json' -H 'X-Session-Id: s-tool' \
  -d '{"messages":[{"role":"user","content":"ORD-123456"}]}' -D - \
  | grep -iE "x-spiderlily-tool|tool_calls|finish_reason"
```

## 4. Builder (doc → rules) + shadow gate + promote, then audit

```sh
cd /home/memecat/Documents/modelascode/spiderlily
# The builder needs an OpenAI-compatible LLM endpoint. For a fully-offline
# dry run, point --llm-url at any local mock; the command shape is:
.venv/bin/python -m spiderlily.builder \
  --input examples/policy.md \
  --text "If user asks for a refund, ask for order_id and call initiate_refund" \
  --attach examples/domain-support-50.json \
  --llm-url http://localhost:8080 --model gpt-4o-mini \
  --out /tmp/smoke/support-v2.json --compile /tmp/smoke/support-v2.lily \
  --shadow-gate --min-agree 2
```

## 5. `lily-audit` on the escalation log (text + SVG)

```sh
cd /home/memecat/Documents/modelascode/spiderlily
TENANT=tn_XXXX   # your tenant id from step 3
.venv/bin/lily-audit /tmp/smoke-data/escalations/$TENANT.jsonl --llm-cost 0.99
.venv/bin/lily-audit /tmp/smoke-data/escalations/$TENANT.jsonl --render /tmp/smoke/decay.svg
open /tmp/smoke/decay.svg   # macOS  (Linux: xdg-open /tmp/smoke/decay.svg)
```

## 6. Python SDK snippet with a registered tool (in-process)

```python
import spiderlily
from spiderlily import LearningCascade

# In-process: load a pack, register a local tool, run a turn.
engine = spiderlily.load("examples/domain-support-50.lily")
cascade = LearningCascade(engine)          # shadow=False for eager learning
cascade.register_tool("get_order_status",
                      lambda order_id: f"order {order_id} shipped")

session = spiderlily.Session()
out = cascade.respond("track my order ORD-123456", session)
print(out["reply"], "| tool_call:", out.get("tool_call"))
if "tool_result" in out:
    print("executed ->", out["tool_result"])
```
