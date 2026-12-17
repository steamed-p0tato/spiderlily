<p align="center">
  <img src="assets/logo.png" alt="SpiderLily logo" width="400">
</p>

# SpiderLily

A fast, scalable, zero-LLM conversational rule engine in Rust.

**Status: v0.1.1** — deterministic Rust engine (`core` / `cli` / `server`),
native Python SDK (`spiderlily-py`, PyO3) with a Rich terminal UI
(`python -m spiderlily.tui`), live escalation→rule learning, offline rulebook
finetuning, and single-command installers for Linux, macOS, and Windows.

## How it works (at a glance)

1. **Answer deterministically.** Every turn is normalized and matched against
   pre-compiled triggers in-process — microseconds, no network, no LLM.
2. **Abstain when unsure.** If confidence falls below the threshold
   (default `0.35`), the engine escalates instead of guessing.
3. **Escalate as a managed step.** `CascadeEngine` forwards escalations to an
   upstream LLM only when configured and needed; local hits never leave the
   process.
4. **Learn live (optional).** `LearningCascade` asks the upstream LLM and
   stores the answer as a deterministic rule, so repeats are answered locally
   next time.
5. **Finetune offline (optional).** `spiderlily.finetune` ingests escalation
   logs and hill-climbs rule patches against an OpenAI-compatible LLM,
   committing only patches that fix the missed query with zero regression.

Runtime LLM dependency: **none.** `spiderlily-core` and `spiderlily-server`
are 100% deterministic; LLMs are only an offline authoring/upstream-escalation
tool.

## Install

One line — installs `lily` (Linux/macOS to `~/.local/bin`):

```sh
curl -fsSL https://raw.githubusercontent.com/steamed-p0tato/spiderlily/main/install.sh | sh
lily
```

(Windows to `%LOCALAPPDATA%\spiderlily\bin`)

```powershell
irm https://raw.githubusercontent.com/steamed-p0tato/spiderlily/main/install.ps1 | iex
```

If the install dir isn't on your `PATH` yet (`~/.local/bin` on Unix,
`%LOCALAPPDATA%\spiderlily\bin` on Windows — the installer tells you and, on
Windows, updates it for you), add it and restart your terminal, then run
`lily` anywhere — that launches the Rust binary's interactive TUI (type a
message and hit Enter; `/help` lists commands, `/exit` quits). Prefer building
from source? See [Usage](#usage) below (`cargo run -p spiderlily-cli --bin lily`).

For the Python-powered Rich TUI and SDK, see [Rich TUI](#rich-tui) and
[Python SDK](#python-sdk).

## Layout

```
spiderlily/
  Cargo.toml                    workspace (spiderlily-core + spiderlily-cli + spiderlily-server;
                                crates/spiderlily-py is deliberately excluded)
  ARCHITECTURE.md               Phase 1: architecture extraction
  BENCHMARK.md                  benchmark results (PyBot vs SpiderLily)
  FRONTDOOR.md                  one-command tier-0 in front of any LLM endpoint
  install.sh / install.ps1      one-line release installers (install `lily`)
  assets/
    logo.png                    project logo (README header)
    demo.gif                    terminal demo (Usage section)
  bench/                        benchmark packs, eval suites, raw results
  docs/
    RUNNING.md                  fresh-clone setup, bash/fish activation, test gates
    TRY_IT.md                   copy-paste live walkthrough (server, tools, builder, audit)
    flowchart.png               architecture flow diagram
  schemas/
    rule_schema.json            JSON Schema (draft 2020-12) for rule packs
  examples/
    sample-pack.json            12-rule sample pack (safety, name/budget
                                slots, carried topic, no_repeat, fallback)
    evals.jsonl                 13 cases / 18 turns (single + multi-turn)
    domain-support-50.json      50-rule support pack (default for the Rich TUI)
    domain-support-evals.jsonl  eval suite for the support pack
  crates/
    spiderlily-core/            engine: normalizer, matcher, SessionMemory,
                                calibrated arbiter (src/engine.rs,
                                src/normalizer.rs, types in src/lib.rs)
    spiderlily-cli/             Rust binaries `lily` / `spiderlily`: TUI + REPL
                                + --eval + compile + login/deploy/stats
    spiderlily-server/          multi-tenant HTTP API: OpenAI-compatible proxy,
                                hot-swappable packs, escalation logs
    spiderlily-py/              Python SDK:
      src/                        PyO3 native extension (Rust)
      python/spiderlily/
        _spiderlily.*.so          native Engine / Session / Response (editable install)
        _spiderlily.pyi           type stubs
        cascade.py                CascadeEngine, LearningCascade, UpstreamError
        client.py                 Client, ClientError (stdlib hosted client)
        finetune.py               python -m spiderlily.finetune (offline finetune)
        tui.py                    python -m spiderlily.tui (Rich WARL-styled TUI)
        builder.py                python -m spiderlily.builder (Layer 2 doc->rules)
        __main__.py               python -m spiderlily (dispatches to the builder CLI)
      tests/                      pytest suite (SDK, learning, finetune, TUI)
      bench_qps.py                in-process QPS benchmark
      pyproject.toml              maturin build config
```

## Rule packs

A pack is a JSON object `{"version": 1, "rules": [ ... ]}` validated by
[`schemas/rule_schema.json`](schemas/rule_schema.json) and mirrored by the
`serde` structs in `spiderlily-core` (`RulePack`, `Rule`, `Triggers`,
`RequiredContext`, `SlotExtractor`, `MemoryWrite`). `Engine::from_pack`
rejects duplicate ids, invalid regexes (triggers and slot extractors),
empty `responses`, and out-of-range `priority`/`confidence_weight`, then
pre-compiles phrases into one aho-corasick automaton, regexes into
per-rule `RegexSet`s, and slot extractors into compiled `Regex`es.

### Compiled `.lily` packs

`lily compile <pack.json>` writes a `LILY` binary: `LILY` magic + `u16`
version (`2`) + `u32` payload length + `u32` FNV-1a checksum (14-byte
header), then a bincode payload. Compilation pre-indexes triggers so cold
loads are ~2.5× faster (10 MB vs 5.8 MB for the 4880-rule bench pack —
indexes included). Replies are bit-identical to the JSON pack (excluding
`latency_us`). Loaders sniff the full 14-byte header (`is_lily_bytes`), so
`.json` and `.lily` paths are interchangeable anywhere a pack is accepted.
Version 2 adds `ToolCallSpec`; older version 1 `.lily` files are rejected
with an "unsupported .lily version … please recompile" error — recompile
them from JSON.

### Engine semantics

- **Safety band:** matching rules with `priority >= 9000` win outright
  (highest priority first), confidence 1.0, never escalate. Everything
  below is scored on trigger coverage × `confidence_weight`, priority band,
  own-topic (this turn) vs carried-topic (session `active_topic`) weighting,
  and required-context match; final confidence folds in the margin over the
  runner-up. Below `--threshold` (default 0.35) the engine abstains:
  `reply: None, escalate: true`, and no `memory_writes` are applied.
- **Declarative memory writes:** `memory_writes` (e.g.
  `{"op":"set_slot_from","slot":"user_name","from_slot":"user_name"}`,
  `{"op":"set_topic","topic":"cooking"}`) apply only when the rule wins —
  no per-candidate session cloning. `{slot}` response templates then
  interpolate session slots overlaid with this turn's extracted slots.
- **Normalizer:** lowercase, punctuation cleanup, contraction/slang map,
  and 1-edit typo correction only when unambiguous against the trigger
  vocabulary (corrections recorded in `Normalized.fixes`).
- **Topics / no_repeat:** own-topic matches outweigh carried-topic matches;
  `no_repeat: true` pools a candidate out while a fresh alternative exists
  if it would repeat the last bot reply verbatim.

### Deterministic tool calling

A rule may attach an optional `tool_call`; tool-call emission happens only
*after* the rule wins scoring (or the safety band), so matching and scoring
are unchanged.

```json
{
  "id": "orders.tool",
  "domain": "orders",
  "priority": 3000,
  "triggers": { "phrases": ["track my order"], "regex": ["\\bord\\s*[0-9]{5}\\b"] },
  "slot_extractors": [
    { "slot": "order_id", "pattern": "(?:ord\\s+)?([0-9]{5})", "group": 1 }
  ],
  "responses": [],
  "tool_call": {
    "name": "get_order_status",
    "arguments": { "order_id": "{order_id}" },
    "required_slots": ["order_id"],
    "missing_slot_reply": "Which order id?"
  }
}
```

- **Missing required slot:** no `tool_call` is emitted; the engine returns
  `missing_slot_reply` (falling back to normal `responses`) with
  `escalate: false`, so the user can supply the slot next turn.
- **All required slots present:** every `{slot}` in `arguments` is
  interpolated from merged slots (session + this turn's extracts + memory
  writes), and `Response.tool_call = Some(ToolCall { id, name, arguments })`
  is emitted with `escalate: false`. `id` is deterministic
  (`call_sl_<hex>`). `reply` is `None` unless the rule provides a non-empty
  response.
- **Server (`spiderlily-server`):** `POST /v1/chat/completions` returns a
  standard OpenAI `chat.completion` with `finish_reason: "tool_calls"` and
  `message.tool_calls` (`id`, `type: "function"`, `function.name`,
  JSON-string `function.arguments`) plus `X-Spiderlily-Hit`,
  `X-Spiderlily-Rule`, `X-Spiderlily-Tool`, `X-Spiderlily-Latency-Us`
  headers. A request whose last message has `role: "tool"` is treated as a
  tool-result continuation and forwarded directly to the configured
  upstream LLM (or returns a clean `spiderlily.escalation` payload) without
  pattern-matching tool output. `POST /v1/respond` includes `tool_call`
  when present (omitted when `None`).
- **Python SDK:** `Response.tool_call` returns
  `{"id", "name", "arguments"}` or `None` (also included in `to_dict()`
  when present). `CascadeEngine.register_tool(name, fn)` registers a local
  callable; on a local tool call, `respond()` executes
  `fn(**arguments)` in-process and exposes the return value as
  `tool_result` on the result dict. Unregistered tool calls are returned
  untouched for the caller to handle.

## Rich TUI

`python -m spiderlily.tui` is the Rich-based terminal UI (UI in Python +
Rich; inference runs in-process through the native Rust SDK). It renders:

- a bordered welcome panel with plain `PACK` / `RULES` / `LOADED` / `ENGINE`
  readouts,
- chat turns with `▌` sigils and semantic colors — moss = rule hit,
  amber = escalated, blood = `SAFETY` override,
- bordered `/rules [filter]` and `/slots` tables, `/help`, and a footer with
  pack, threshold, turns, escalations, slots, and p50 latency.

### Setup and run

From the repo root (bash/zsh shown; fish instructions in
[docs/RUNNING.md](docs/RUNNING.md)):

```sh
python -m venv .venv
source .venv/bin/activate          # fish: . .venv/bin/activate.fish
pip install -U "maturin>=1" rich
(cd crates/spiderlily-py && maturin develop --release)  # editable install into .venv
python -m spiderlily.tui           # defaults to examples/domain-support-50.json
# or without activating the venv:
.venv/bin/python -m spiderlily.tui [pack.json|.lily]
```

If `python -m spiderlily.tui` says `No module named 'spiderlily'`, you're on
the system Python rather than the venv interpreter — activate the venv (or
use `.venv/bin/python`); the package is on `sys.path` only through the
editable install.

### Commands and flags

| Input | Effect |
|---|---|
| `/help` | Show command help |
| `/reset` | Clear session memory (slots and carried topic) |
| `/slots` | List captured session slots |
| `/rules [filter]` | List compiled rules, optionally filtered by id/domain |
| `/threshold <0.0–1.0>` | Set the abstention threshold live |
| `/exit` / `/quit` | Quit (Ctrl+C / Ctrl+D also work) |

```sh
python -m spiderlily.tui [pack] [--pack-label LABEL]
    [--upstream-url URL] [--upstream-key KEY] [--learn]
```

- `pack` — `.json` or `.lily`; defaults to `examples/domain-support-50.json`.
- `--upstream-url URL` — enables live LLM escalation via `LearningCascade`.
  Local hits are still answered deterministically; only escalated turns are
  forwarded to the upstream `/v1/chat/completions` endpoint.
- `--upstream-key KEY` — bearer key for the upstream LLM endpoint.
- `--learn` — store escalated answers as new rules. Requires an editable
  **JSON** pack (`.lily` packs are compiled and therefore forward-only: the
  TUI disables learning when the pack is `.lily`).

## Usage (Rust CLI)

<p align="center">
  <img src="assets/demo.gif" alt="SpiderLily terminal demo" width="760">
</p>

```sh
# Rust binary's interactive TUI (secondary alt-screen front-end; `lily` = same
# binary, built-in pack). The Rich TUI above is the primary UI.
cargo run -p spiderlily-cli --bin lily
#   bottom-docked input, auto-suggesting /, scrollable history,
#   /help /reset /slots /rules [filter] /threshold <0-1> /load <pack> /exit
#   --plain forces the old line REPL (also used automatically for pipes)
#   /load accepts JSON or compiled .lily packs; escalated turns are forwarded
#   to --upstream-url when set (env SPIDERLILY_UPSTREAM_URL)

# Single-shot query (no TUI)
cargo run -p spiderlily-cli --bin lily -- -p "track my order ord-123456" -v

# Compiled packs: pre-index once, cold-load ~2.5x faster; replies bit-identical
cargo run -p spiderlily-cli --bin lily -- compile examples/domain-support-50.json
cargo run -p spiderlily-cli -- --rules examples/domain-support-50.lily --eval examples/domain-support-evals.jsonl

# Classic line REPL
cargo run -p spiderlily-cli -- --rules examples/sample-pack.json [-v]
#   -v prints [rule_id=... confidence=... escalate=... latency_us=...]
#   /reset clears session memory, /exit quits
#   --seed <u64> makes response-template choice deterministic per turn history
#   --threshold <f32> sets the abstention threshold (default 0.35)

# Batch evaluation (JSONL: single-turn {input,...} or multi-turn {turns:[...]},
# session reset per case; expect_rule/expect_escalate/expect_reply/
# expect_reply_contains per turn)
cargo run -p spiderlily-cli -- --rules examples/sample-pack.json --eval examples/evals.jsonl
#   -> {"accuracy":..., "false_positive_rate":..., "false_positives":...,
#       "wrong_rule_hits":..., "abstention_rate":...,
#       "p50_latency_us":..., "p99_latency_us":..., "top_failing_cases":[...], ...}

# Install from a release (single curl):
#   curl -fsSL https://raw.githubusercontent.com/steamed-p0tato/spiderlily/main/install.sh | sh
```

### Hosted API (`spiderlily-server` + cloud commands)

One binary serves many tenants, each with its own hot-swappable rule pack,
plus an OpenAI-compatible endpoint with upstream escalation forwarding:

```sh
# Mint a tenant (prints the raw key once; only its hash is stored)
cargo run -p spiderlily-server -- create-tenant --name acme
#   optional escalation routing at creation:
#   --upstream-url <url> (legacy catch-all) --route <domain>=<url> (repeatable)
#   --default-route <url> (catch-all when no domain route matches)

# Serve (tenants, packs, escalation logs under ./data, single binary, no DB)
cargo run -p spiderlily-server -- serve --bind 0.0.0.0:3000

# From anywhere: point lily at it, deploy a pack, check stats
lily login --url https://api.example.com --key <sl_live_...>
lily deploy examples/domain-support-50.json   # or a compiled .lily file
lily stats                                    # rules · hits · escalations · hit rate
```

Key endpoints (all `Authorization: Bearer <key>` except `/health`):
`POST /v1/respond`, `POST /v1/chat/completions` (OpenAI shape +
`X-Spiderlily-Hit/Rule` headers; misses forward to the tenant upstream or
return a clean escalation payload), `PUT /v1/packs` (accepts JSON or compiled
`.lily`, sniffed via magic bytes; validate → compile → persist in its own
format → atomic swap), `PUT /v1/routes` + `GET /v1/routes` (per-domain
escalation routing), `GET /v1/stats`.

Escalation routing precedence for `/v1/chat/completions` misses:
per-request `X-Upstream-URL` header → per-domain route (best-match rule
domain, scored on a scratch session) → tenant `default_route` → legacy
`--upstream-url` → clean `spiderlily.escalation` payload. `PUT /v1/routes`
takes `{"routes": {domain: url}, "default_route": url}` (absent fields are
kept; `""` clears the default); domains are matched case-insensitively.

For the one-command frontdoor (tenant + pack + serve + money view), see
[FRONTDOOR.md](FRONTDOOR.md). For a copy-paste live walkthrough of every
surface (TUI, server, tool calls, builder, shadow gate, audit), see
[docs/TRY_IT.md](docs/TRY_IT.md).

## Python SDK

Native in-process inference via PyO3/maturin (`.lily` + `.json`), plus a
stdlib-only hosted client, tiered cascade/learning, offline finetuning, and
the Rich TUI. `crates/spiderlily-py` is deliberately excluded from the Cargo
workspace so `cargo test/clippy --workspace` and the release cross-builds
never need `libpython`.

### Setup

```sh
python -m venv .venv
source .venv/bin/activate          # fish: . .venv/bin/activate.fish
pip install -U "maturin>=1" rich
(cd crates/spiderlily-py && maturin develop --release)  # builds native .so into .venv
```

`maturin develop` installs the repo's `crates/spiderlily-py/python/spiderlily`
package *editable*, so edits to `.py` files take effect immediately. Full
setup notes: [docs/RUNNING.md](docs/RUNNING.md).

### Native engine

```python
import spiderlily

engine = spiderlily.load("examples/domain-support-50.lily")  # or .json
session = spiderlily.Session()
res = engine.respond("track my order ord-123456", session)   # GIL released
print(res.reply, res.confidence, res.rule_id, res.latency_us)
```

- `spiderlily.load(path)` — load `.json` or `.lily` (header sniffed).
- `spiderlily.compile(input_json, output_lily)` — compile JSON → `.lily`.
- `spiderlily.is_lily_bytes(data)` — true iff `data` carries the full
  14-byte `LILY` header.
- `spiderlily.SAFETY_PRIORITY_MIN` — `9000` (safety-band priority threshold).
- `Engine`: `from_file`, `from_json`, `from_lily_bytes`, `respond(text,
  session=None, threshold=None)`, `save_lily(path)`, `to_lily_bytes()`,
  `rule_count` (property), `rules_summary()`, `rule_priority(rule_id)`,
  `threshold` (property), `set_threshold(value)`.
- `Response`: `reply`, `confidence`, `rule_id`, `escalate`, `latency_us`,
  `domain`, `is_safety`, `tool_call`, `to_dict()`.
- `Session`: `slots` (dict), `reset()`, `len(session)`.
- `Engine.respond` releases the GIL during matching, so multi-threaded
  Python apps scale across cores.

### Escalation: `CascadeEngine`

Local hits are answered in-process; an escalated turn is forwarded to the
upstream `/v1/chat/completions` endpoint when configured (otherwise the local
escalation stands). Returned dicts carry the native response fields plus
`escalated: bool` and `upstream: bool`.

```python
cascade = spiderlily.CascadeEngine(
    engine,
    upstream_url="https://api.example.com",
    upstream_key="sk-...",          # optional
    model="spiderlily",             # optional
    timeout=30.0,
)
out = cascade.respond("something out of distribution", session)
# out["reply"], out["escalated"], out["upstream"], out["latency_us"], ...
```

`CascadeEngine.from_file(path, upstream_url=..., ...)` loads a `.json` or
`.lily` pack and wraps it in one call. Transport/HTTP failures raise
`spiderlily.UpstreamError`.

### Live learning: `LearningCascade` (Layer 1)

Extends `CascadeEngine` with "store the escalation as a new rule." When a
turn escalates and the upstream LLM answers it, the engine mints a
deterministic rule from that exchange and re-compiles the pack in memory, so
the next time a similar question arrives it is answered locally with no
second upstream call.

Minted rule shape (all stdlib, no LLM involved in the mint):

- `id` — `learned.<slug>` (unique, regenerated on collision)
- `domain` — `learned`
- `triggers` — the whole normalized question as an exact-match phrase
  (aho-corasick multi-word match; **no bare keywords**, so it cannot swallow
  unrelated questions that merely share a word)
- `responses` — the upstream LLM answer, verbatim
- `topic` — `learned`; `priority` — `0`

```python
learn = spiderlily.LearningCascade.from_file(
    "examples/domain-support-50.json",     # must be editable JSON; raises on .lily
    upstream_url="https://api.example.com",
    upstream_key="sk-...",
    learn=True,                            # False = forward-only
    max_learned=200,                       # cap minted rules per process
)
out = learn.respond("a previously unseen question", session)
# out["learned"] is True when the answer was stored as a rule
print(learn.learned_count, learn.learned_rules())
learn.to_pack()                            # current (learned) pack as dict
learn.export_lily("learned-pack.lily")     # compiled pack for redeploy
```

Failure behavior: upstream failure keeps the local escalation and mints
nothing; `learn=False` forwards without storing; `max_learned` caps growth.

### Hosted client: `Client`

Stdlib-only client for `spiderlily-server` (`urllib.request`):

```python
client = spiderlily.Client("https://api.example.com", api_key="sl_live_...")
client.respond("hello", session_id="s1")
client.chat([{"role": "user", "content": "hi"}])
client.deploy("examples/domain-support-50.lily")  # .lily as octet-stream, .json as JSON
client.stats()
client.get_routes()
client.set_routes(routes={"billing": "https://llm.example"}, default_route="https://fallback.example")
```

Errors raise `spiderlily.ClientError` (with `.status` when an HTTP code is
known).

#### Changelog (this repo)

- **0.2.0** (2026-12-17) — Partner's release batch: GitHub Actions CI,
  `lily-audit` CLI (escalation-log → repeatable-traffic + bill-decay SVG),
  `LearningCascade(shadow=True)` efficacy gate, escalation-log flush fix.
  See `CHANGELOG.md`.
- **0.2.1-dev** (this branch) — Layer 2 Rule Builder (`spiderlily.builder`:
  doc → rules via any OpenAI-compatible LLM, safe attach/merge), deterministic
  tool calling end-to-end (core `tool_call` → OpenAI `tool_calls` wire →
  `CascadeEngine.register_tool`), Rich TUI wired to the shadow gate,
  `__version__ = "0.2.0"` + TUI shadow commands.

### Shadow-gated learning (`LearningCascade(shadow=True)`)

Learned rules do **not** ship the moment an LLM answers an escalation —
with `shadow=True` each minted rule parks in a shadow table and is served
only after `promote(min_agree=2)` proves it on repeated live traffic
(`shadow_stats()` lists parked rules with their agreement counts). This is
the efficacy gate: the bot keeps escalating (and staying correct) until a
learned answer has been seen and agreed enough to trust it locally.

```python
c = spiderlily.LearningCascade(engine, upstream_url=..., shadow=True)
c.respond("never-seen question", session)      # parks in the shadow table
c.shadow_stats()                                 # [{rule_id, agree, ...}]
n = c.promote(min_agree=2)                       # promote proven rules
```

The Rich TUI exposes it: run with `--shadow` and use `/shadow` to inspect
the table or `/shadow promote` to promote proven rules. The gate keys on the
normalized question phrase: `agree` counts repetitions where the upstream
repeats the **same** answer, so `promote(min_agree=2)` needs the same
question to re-escalate twice with matching answers (third occurrence).

### Audit tooling (`tools/lily-audit`)

`lily-audit` reads a `spiderlily-server` escalation log (JSONL) and reports
the repeatable share of traffic plus projected monthly cost savings,
rendering the bill-decay curve as plain SVG. Stdlib-only; reuses the
`spiderlily.finetune` clustering.

```sh
pip install -e tools/lily-audit
lily-audit data/escalations/<tenant>.jsonl --out decay.svg
```

### Layer 2 rule builder: `python -m spiderlily.builder`

Synthesize new deterministic rules (including `tool_call` rules) from
plain-text / Markdown / `.docx` / `.pdf` source documents through any
OpenAI-compatible LLM endpoint, then safely attach them to an existing (or
new) bot.

- **Zero-dependency ingestion:** `.txt`/`.md` read directly, `.docx` via
  stdlib `zipfile` + `xml.etree.ElementTree` over `word/document.xml`.
  `.pdf` uses the optional `pypdf` extra (`pip install spiderlily[ingest]`);
  a `.pdf` passed without it raises a clear `ImportError` with that hint.
- **Strict JSON-schema synthesis:** each chunk is sent with
  `response_format: json_schema` enforcing a `{ "rules": [...] }` payload
  matching `schemas/rule_schema.json` (optional `tool_call`, `all_of`,
  `avoid`, `slots`, `domain`, `priority`). Malformed JSON is retried up to 3
  times; invalid rules are dropped with a warning.
- **No bricked bots:** the merged pack is validated in-process via
  `spiderlily.Engine.from_json(...)` before any file is written.

```python
from spiderlily import RuleBuilder, attach_rules, build_and_attach

builder = RuleBuilder("http://localhost:8080", api_key="sk-...")
rules = builder.from_text(open("policy.md").read(),
                          tools=[{"name": "initiate_refund",
                                  "required_slots": ["order_id"]}])[0]
merged = attach_rules("examples/domain-support-50.json", rules)[0]
build_and_attach(builder, ["policy.pdf", "faq.docx"],
                 base_pack="examples/domain-support-50.json",
                 out_json="support-v2.json", out_lily="support-v2.lily")
```

CLI:

```sh
python -m spiderlily.builder \
  --input policy.pdf --input faq.docx \
  --text "If user asks for a refund, ask for order_id and call initiate_refund" \
  --attach examples/domain-support-50.json \
  --llm-url http://localhost:8080 --model gpt-4o-mini \
  --out support-v2.json --compile support-v2.lily

# Route every new tool_call rule through the shadow efficacy gate:
python -m spiderlily.builder --input policy.md --attach base.json \
  --out support-v2.json --shadow-gate --min-agree 3
```

`--shadow-gate` tags each new `tool_call` rule with `shadow: true` +
`min_agree` so a downstream `LearningCascade(shadow=True)` parks it
instead of serving it until `promote(min_agree)` proves it on live traffic.
Non-tool rules are untouched; the engine stays deterministic.

### Offline rulebook finetuning: `python -m spiderlily.finetune`

Closed-loop, escalation-driven rulebook improvement. It ingests
`escalations.jsonl` logs (the format `spiderlily-server` writes — entries
carry `query`, `confidence`, optional `expected_reply`), clusters missed
queries, asks any OpenAI-compatible LLM endpoint for strict JSON-schema rule
patches, then hill-climbs: **every patch is verified in-process with the
native SDK and committed only if the missed query is resolved with zero
regression** (eval accuracy must not drop; OOD false positives must not
rise). Output is a reviewed JSON pack (plus optional compiled `.lily`) for
`lily deploy`.

```sh
python -m spiderlily.finetune \
  --pack examples/domain-support-50.json \
  --escalations data/escalations.jsonl \
  --eval examples/domain-support-evals.jsonl \
  --out improved-pack.json \
  --compile improved-pack.lily \
  --llm-url http://localhost:8080 --model default \
  [--api-key "$LLM_API_KEY"] [--max-clusters 10] [--min-count 1] \
  [--timeout 120] [--dry-run]
```

The `--pack` must be an editable JSON pack. `--dry-run` requests patches
without writing/committing anything. Runtime LLM dependency remains zero —
this is strictly an offline build/update loop.

## Build / test

```sh
cargo test --workspace     # 132 tests: core + CLI/TUI/cloud + server integration
cargo clippy --workspace --all-targets
```

### Python tests and benchmark

```sh
.venv/bin/python -m pytest crates/spiderlily-py/tests -q
#   63 tests: 11 SDK/parity/cascade/client, 6 learning, 6 finetune, 10 TUI,
#              5 tools, 16 builder, 4 shadow, 5 shadow-promote

cd crates/spiderlily-py
python bench_qps.py                # venv active; in-process QPS benchmark on the compiled pack
```

The Cargo workspace intentionally excludes `crates/spiderlily-py`; the
release workflow (`.github/workflows/release.yml`) and workspace
`cargo test/clippy` need no `libpython`. See [docs/RUNNING.md](docs/RUNNING.md)
for fresh-clone setup and the fish-vs-bash activation note.
