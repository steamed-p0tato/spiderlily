<p align="center">
  <img src="assets/logo.png" alt="SpiderLily logo" width="400">
</p>

# SpiderLily

A fast, scalable, zero-LLM conversational rule engine in Rust.

**Status: v0.1.1** — deterministic engine, Claude-style TUI (`lily`), and
single-command installers for Linux, macOS, and Windows.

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
`lily` anywhere — that launches the interactive TUI (type a message and hit
Enter; `/help` lists commands, `/exit` quits). Prefer building from source?
See [Usage](#usage) below (`cargo run -p spiderlily-cli --bin lily`).

## Layout

```
spiderlily/
  Cargo.toml                    workspace (spiderlily-core + spiderlily-cli)
  ARCHITECTURE.md               Phase 1: pybot extraction (approved)
  assets/
    logo.png                    project logo (README header)
    demo.gif                    terminal demo (Usage section)
  schemas/
    rule_schema.json            JSON Schema (draft 2020-12) for rule packs
  examples/
    sample-pack.json            12-rule sample pack (safety, name/budget
                                slots, carried topic, no_repeat, fallback)
    evals.jsonl                 13 cases / 18 turns (single + multi-turn)
  crates/
    spiderlily-core/            engine: normalizer, matcher, SessionMemory,
                                calibrated arbiter (src/engine.rs,
                                src/normalizer.rs, types in src/lib.rs)
    spiderlily-cli/             TUI + REPL + --eval + lily login/deploy/stats (src/main.rs)
    spiderlily-server/          multi-tenant HTTP API: OpenAI-compatible proxy,
                                hot-swappable packs, escalation logs (src/)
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

Engine semantics:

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

## Usage

<p align="center">
  <img src="assets/demo.gif" alt="SpiderLily terminal demo" width="760">
</p>

```sh
# Interactive TUI (default on a TTY; `lily` = same binary, built-in pack)
cargo run -p spiderlily-cli --bin lily
#   bottom-docked input, auto-suggesting /, scrollable history,
#   /help /reset /slots /rules [filter] /threshold <0-1> /load <pack> /exit
#   --plain forces the old line REPL (also used automatically for pipes)
#   /load accepts JSON or compiled .lily packs; escalated turns are forwarded
#   to --upstream-url when set (env SPIDERLILY_UPSTREAM_URL)

# Single-shot query (no TUI)
cargo run -p spiderlily-cli --bin lily -- -p "track my order ord-123456" -v

# Compiled packs: pre-index once, cold-load ~2.5x faster (10 MB vs 5.8 MB for
# the 4880-rule bench pack — indexes included, replies bit-identical)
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
#   -> {"accuracy":..., "false_positive_rate":..., "abstention_rate":...,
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

## Build / test

```sh
cargo test --workspace     # 126 tests: core + CLI/TUI/cloud + server integration
cargo clippy --workspace --all-targets
```

### Python SDK + Rich TUI (`crates/spiderlily-py`)

Native in-process inference via PyO3/maturin (`.lily` + `.json`), plus a
stdlib-only hosted client and a Rich terminal UI (`spiderlily.tui`).
Deliberately excluded from the Cargo workspace so
`cargo test/clippy --workspace` and the release cross-builds never need
`libpython`. Full setup notes: [docs/RUNNING.md](docs/RUNNING.md).

```sh
python -m venv .venv            # from the repo root
source .venv/bin/activate       # bash/zsh — fish: . .venv/bin/activate.fish
pip install -U "maturin>=1" rich
maturin develop --release       # from crates/spiderlily-py — builds into .venv
python -m spiderlily.tui        # Rich WARL-styled REPL (no venv? use .venv/bin/python -m spiderlily.tui)
pytest crates/spiderlily-py/tests -q   # 30 tests: parity, slots, cascade, client, TUI
```

Running `python -m spiderlily.tui` with `No module named 'spiderlily'` means
you're on the system Python rather than the venv interpreter.

```python
import spiderlily
engine = spiderlily.load("domain-support-50.lily")
session = spiderlily.Session()
res = engine.respond("track my order ord-123456", session)  # GIL released
cascade = spiderlily.CascadeEngine(engine, upstream_url="https://api.example.com")
client = spiderlily.Client("https://api.example.com", api_key="sl_live_...")
```
