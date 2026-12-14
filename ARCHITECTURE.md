# SpiderLily — Phase 1: Architecture Extraction from `huggingface/pybot`

Status: **Phase 1 only. No Rust code written. Awaiting approval before Phase 2.**

## 0. Sampling scope (what was / was not inspected)

Per constraints, `pybot/bot/` was **not** read wholesale (~640k lines). Evidence below comes only from:

- Directory tree (depth 2) + file counts/sizes/line counts.
- Read in full / in targeted ranges: `pybot.py` (197 lines, CLI shell),
  `bot/runtime.py` (120 lines, the fixed module interface — small, not generated data),
  `bot/modules/arbiter.py` (head/docstring, `choose`, `_seed`, `_choose` 1014–1630,
  `_fit`, `_match`; function index of all 180 top-level `def`s via grep),
  `bot/understanding/__init__.py` (head, `understand()`, `_read_line()` opening),
  `bot/understanding/normalize.py` (head, `normalise()` opening; `def` index via grep).
- Small representative files (head/full where tiny), 2–3 per area:
  `understanding/{car_glass,confusion}.py`,
  `memory/{holds,quotes}.py` + `memory/__init__.py` docstring + `memory/facts.py` head,
  `compose/{judgement,whole}.py` + heads of `compose/{fit,fallback}.py`,
  `modules/{understand,intent,steps}.py` + head/`def` index of `modules/memory_store.py`,
  `PRIORITY` values across `modules/*.py` via grep.
- **Not inspected:** `bot/knowledge/` internals (22 MB), the large generated tables
  (`understanding/{kinds,topics,lexicon}.py`, most of `normalize.py` bodies,
  `compose/fallback_data.py`, etc.), and the bodies of most individual arbiter helpers.

Repo shape (verified by counting):

| Path | Files | Size | Role (per `README.md` + module docstrings) |
|---|---:|---:|---|
| `bot/modules/` | 110 | 4.8 MB | Candidate responders + observers + arbiter |
| `bot/understanding/` | 13 | 1.5 MB | One shared reading of the user's line |
| `bot/memory/` | 117 | 5.9 MB | Session state + fact extraction/recall readings |
| `bot/compose/` | 126 | 6.2 MB | Reply shaping, answer-shape checks, fallback pools |
| `bot/knowledge/` | 159 | 22 MB | Topic "cards"/entries (not sampled) |
| `bot/` total | 528 `.py` | 41 MB, **636,549 lines** | Pure Python, stdlib only, no weights |

Entry-point split is explicit: `pybot.py` "holds no chatbot logic of
its own" (its docstring); all logic is the `bot` package, entered via `bot/runtime.py`.

## 1. Data flow: user input → final reply

```
pybot.py CLI ──► runtime.turn(text, memory: dict) ──► one-line reply (+module, timing)
                      │
  Phase 1  observe(text, memory)      shared memory, priority order, failures swallowed
  Phase 2  respond(text, copy)        per-module deepcopy; non-empty str ⇒ candidate
  Phase 3  arbiter.choose(...)        returns an INDEX into candidates
           winner's memory copy replaces session memory (losers leave no trace)
  Phase 4  after(text, reply, memory) every module defining it, failures swallowed
           runtime appends {"user","bot","module"} to memory["turns"]
```

Details (`bot/runtime.py:82-116`, `pybot.py:59-71`):

1. **Module loading (once, at import).** `pkgutil.iter_modules(bot/modules)` imports every
   module; a module with a non-numeric/bool `PRIORITY` gets `0`. Modules are sorted by
   `(-PRIORITY, filename)`. Hooks are collected by attribute name: `observe`, `respond`,
   `after`, and the arbiter's `choose`. Import failures are silently skipped.
2. **Phase 1 — observe on the shared `memory` dict, in priority order.** This is where
   state is committed unconditionally, before anyone replies:
   - `modules/understand.py` (`PRIORITY=10000`): `memory["understood"] = understand(text, memory)`
     (plus a `looks_back` recall flag). Every later module reads this one reading instead
     of re-matching keywords.
   - `modules/intent.py` (`PRIORITY=9500`): derives `understood["wants"]` (answer shape)
     and `memory["intent_wants"]`.
   - `modules/memory_store.py` (`PRIORITY=7000`): extracts facts from the line into
     `memory["user"]`/`facts_log`/etc. (see §3). ~40 other observers do similar slot work.
3. **Phase 2 — respond on private copies.** Each `respond` module receives a
   `copy.deepcopy` of memory (`turns` is shared by reference — only the runtime writes it).
   Return a non-empty string ⇒ candidate `{"module", "priority", "reply"}` plus the
   module's own memory copy is retained. Exceptions/`None`/blank ⇒ no candidate.
   **Every module runs every turn** — there is no pre-filter/routing before responding.
4. **Phase 3 — arbiter picks an index** (§2). The winner's memory copy wholesale replaces
   the session memory (`memory.clear(); memory.update(winner_copy)`). Speculative writes
   by losers are discarded; observe-phase writes (Phase 1, shared dict) survive regardless.
5. **Phase 4 — after hooks, then the turn log.** `after(text, reply, memory)` runs for all
   definers (e.g. the memory store keeps a correction "whichever module gave the reply").
   The runtime then appends `{"user": text, "bot": reply, "module": name}` to `memory["turns"]`.
6. **No candidates ⇒ `"Hello!"`, module `None`** (still logged). The CLI layer additionally
   guarantees "a turn never raises": any exception ⇒ `"Hello!"`, reply forced to one line.
   CLI modes: interactive REPL (`/reset` ⇒ `memory = {}`, `/help`, `/exit`), `-p` one-shot,
   piped stdin (one reply/line, memory persists across lines), `-v` prints `[module | ms]`,
   `-s` seeds `random` (the fallback composer picks stock lines partly at random).

Cost profile (per README): seconds to import ~640k lines, ~1 s per reply — the opposite of
SpiderLily's target. The runtime is a clean interface; the blow-up is all *inside* the modules.

## 2. The arbiter (`bot/modules/arbiter.py`, 5,532 lines, 180 functions)

### 2.1 Contract

`choose(text, memory, candidates) -> int` (index). Candidates arrive pre-sorted by
`(-PRIORITY, filename)`. There is **no numeric score, confidence, margin, or abstention**:
the arbiter always returns some index, and the runtime defaults to index `0` on any
arbiter exception/invalid return. Fallback modules are just candidates with `PRIORITY < 0`.

### 2.2 The floor ("seed rule") and priority bands

`_seed()`: first candidate with `priority >= 0`, else index 0. Priority is a static,
hand-assigned integer per module (101/110 modules declare one). Observed bands:

| Band | Meaning |
|---:|---|
| 10000 / 9500 | Observers only: `understand`, `intent` (never reply) |
| **9000** | **Safety** (`SAFETY` constant) — never outvoted (see below) |
| 6900–8000 | Recall cluster: memory store (7000) + satellites (`steps` 7100, …) |
| 2000–2100 | Whole-line modules: loss, grief |
| 1000–1500 | General helpful modules |
| 250–500 | Small talk / said-back / doubt (e.g. `chat` 300) |
| 0 | `answers` — the knowledge-base entries (default) |
| <0 (−450…−1000) | Fallback pools; `greeting` −1000 is the last resort |

Modules may also declare metadata the arbiter reads: `ANSWERS` (topics it is good at,
e.g. `("cooking", "food")`), `ANSWERS_INSTEAD`, `TAKES_AS_IT_COMES(text, memory) -> bool`,
`CLAIMS_INSTEAD(...) -> bool`, `DEFERS_TO`, `ASKS_ABOUT_THE_CHAT(...) -> bool`.

### 2.3 `_choose()` — an ordered veto cascade, not a scoring function

`_choose` (lines 1014–1630, ~620 lines) starts from `best = real[0]`
(`real` = candidates with priority ≥ 0) and then applies a long sequence of
**early-return rules and pool filters**, each delegating to a helper that reads
`memory["understood"]` and/or compose/memory "reading" functions. In order (abridged):

1. **Safety first:** if the front candidate has `priority >= 9000`, return it immediately —
   before the never-repeat rule. Nothing ever outvotes the safety band.
2. News-vs-repeat, amended-detail promotion, no-earlier-turn filter (a reply that talks
   about the conversation is dropped on turn 1), check-on-the-answer, figure-asked-back,
   cause-asked-for, verdict, plainer-reading, answer-handed-back — a chain of
   "this specific situation ⇒ this specific candidate" rules.
3. **Claims:** `_as_it_comes` — a module whose declared `TAKES_AS_IT_COMES(text, memory)`
   predicate fires ("I read this whole line") takes the turn, subject to shape/figure
   checks and to a higher-priority `CLAIMS_INSTEAD` rival (`_claims_instead`).
4. **Shape pool:** `_the_candidates_that_give_the_shape` keeps candidates whose reply
   *gives the shape the line wants* (§4, `compose/fit.py`); then answering-the-ask,
   refused-food, and cut-the-line filters narrow the pool (`real`/`pool` are threaded
   through every step — a promotion that isn't added back to `pool` gets demoted later).
5. **Never-say-it-twice:** candidates that repeat/echo the last bot reply, are hedges
   (`fallback.is_a_hedge`), merely point back ("as I said above"), or reproduce a whole
   earlier answer are dropped **only if a fresh candidate exists**; explicit repeat asks
   ("say that again", same question twice) are exempt.
6. A tail of special situations (detail-added-to-news, leaving, sudden loss, about-the-bot,
   venue hours, judgement hand-back, advice-over-definition, figure-placing card, …).

`choose()` wraps this in try/except → `_seed`, then applies two post-passes that can
override the pick: `_a_past_that_is_not_there` (winner presupposes a chat that hasn't
happened) and `_an_answer_it_already_gave` (winner repeats an earlier answer).

### 2.4 The one real scoring function: specialist topic match

After the cascade, surviving candidates in pool order are compared by `_match`
(arbiter.py:5223), gated by `_fit` (arbiter.py:1980):

- `_about(text, memory)` yields the line's **own** topics (`understood["topics"]`, ranked,
  read from this line alone), the **carried** topic (`understood["topic"]` — on a follow-up
  this is inherited from the conversation), plus subject `words` and `clean` text.
- `_match(module, own, carried, words, clean)`: for each label in the module's declared
  `ANSWERS`: **+2** if the label is an own-topic id, **+1** if only carried/inherited,
  else **+1** if a multi-word label appears verbatim (space-padded) in the line, or a
  single-word label is among the line's subject words. Sum over labels — **not**
  normalised by the number of declared labels.
- A challenger replaces `best` only on a **strictly greater** score; ties keep the
  higher-priority (earlier) candidate. Extra vetoes can still block a higher scorer
  (reply says nothing about the line's subject, repeats a step already taken,
  doesn't carry the answer in hand, …).
- `_fit` **protects the recall band**: when the front candidate is at priority ≥ 7000
  (memory store) and the line names no topic of its own / asks about the chat itself /
  asks for a repeat, the carried (and sometimes own) topic sets are zeroed, so a topic
  entry that only matched by inheritance cannot lift over the store's recall answer.
  _Line topics are deliberately weaker than a topic-reading follow-up ("and how long?")._

So conflict resolution is: **safety (absolute) → specific situational claims → shape-fit
pool → never-repeat pool → specialist topic score → priority (tie-break) → seed/fallback.**
The arbiter imports ~15 compose/memory/knowledge readers, each in its own
`try/except ImportError → None` (a missing reader simply disables its rule), and keeps a
module-global `READ = {}` cache of readings ("so a turn costs one at most").

**Takeaway for SpiderLily:** pybot has no calibrated confidence/margin/abstention to copy —
that part (Phase 3 spec: coverage + priority + context + margin ⇒ `escalate`) is new
design. What *is* reusable: priority bands, the `ANSWERS`→domain idea, `_fit`'s
own-vs-carried topic distinction, `_match`'s 2/1/1 weighting, and `fit.py`'s
True/False/None shape check (§4) as a precedent for "cannot tell ⇒ don't guess".

## 3. Session state: what `memory/` tracks

Session state is **one untyped `dict`** threaded through every hook (created as `{}` by the
CLI; `/reset` discards it). `bot/memory/__init__.py` documents the shared keys:

| Key | Content |
|---|---|
| `turns` | Every earlier turn `{"user","bot","module"}` — **runtime-owned**, appended after Phase 4; during a turn it contains only *previous* turns |
| `understood` | This turn's reading (§4), written by the `understand` observer |
| `user` | Facts about the user: `name`, `city`, `job`, `allergies[]`, `pets[{animal,name}]`, `budget`, `diet`, `condition[]`, `age`, `birthday`, `weight`, `plans[]`, … (written via `remember()`) |
| `facts_log` | Every stated fact in order `{key, value, turn, text}` — enables "what did I say / which did I say first?" |
| `others` | Facts about *other* people mentioned (`{"who":"son","allergies":[…]}`), kept separate from `user` |
| `topic` / `topics` | Current conversation topic `{turn,text,words}` and every topic so far (oldest first) |
| `asked` | The slot the last recall question was about `{slot, turn}` — resolves elided asks ("…and what did I call him?") |
| `return_to`/`returned`, `night_out`, … | Return-to-earlier-topic markers; one-turn-only context like last night's place |

Beyond the documented keys there are **60+ ad-hoc keys** written across `bot/memory/` and
`modules/memory_store.py` (grep sample: `correction`, `retraction`, `reversal`, `denial`,
`fact_fixed`/`fact_moved`, `name_fixed`, `household`, `times`, `rates`, `steps`,
`plan_answer`, `limits`/`limit`, `favourite_*`, `moved_to_who`, `last_answer`, `pet_age`,
`their_age`, `intent_wants`, …). There is no schema or enum: everything is duck-typed
`memory.get(...)` with defensive `isinstance` checks, and corrections/retractions/renames
are explicit state transitions (a corrected fact must win over the original in recall).
`memory/facts.py:extract(text)` is the pure extractor (`{"name":"Jess","job":"nurse",…}` —
clearly-stated facts only); `memory_store.observe` merges it in and logs it, and its
`after` hook applies conversation-level corrections regardless of which module won.
Small helper modules encode recurring questions as named readings, e.g. `memory/holds.py`
("was this said before the current line?" — one home for the walk over `turns`),
`memory/recall.py`, `memory/plan.py` (step position inside an answer, used by `steps`),
`memory/quotes.py` (don't truncate inside an open quotation).

**Takeaway for SpiderLily:** the *concepts* map 1:1 to a typed `SessionMemory`
(`turns`, `slots`/`user`, `facts_log`, `others`, `active_topic`, `pending_ask`,
step index) — but pybot's key-soup should become a struct with an explicit slot enum.
The copy-commit semantics (respond on a clone, commit only the winner's clone) is the
one runtime behaviour worth preserving deliberately.

## 4. Normalization & understanding (`bot/understanding/`)

Two layers: `normalize.py` (7,093 lines, mostly positional typo rules + lexicon tables)
produces *word-level* repairs; `understanding/__init__.py` (2,379 lines) assembles the
full reading. One reading per turn, computed once, shared by all modules.

### 4.1 `normalise(text) -> {text, clean, words, plain, norm, norm_text, fixes, clauses, focus, asking, signals}`

In order (normalize.py head + `normalise()` at line 6687):

1. **Surface:** unaccent, collapse whitespace, lowercase `clean`; split glued openers
   ("isit"→"is it", except capitalised names), join space-spelled letters ("i d k"→"idk"),
   rejoin thousands ("1,500" / "1 500" stay one number), keep measures/names as single
   tokens ("1.5kg", "20%", "p60" via the `_MEASURE` token regex).
2. **Chat-speak & contractions** from `lexicon.CHAT`: "u/pls/idk/wanna" spelled out,
   missing apostrophes restored ("cant"→"can't"), contractions expanded in `norm`
   ("don't"→"do not"). Deliberate exceptions (`CHAT_KEPT_AS_TYPED`: "u, ur, y, r, n, k,
   cos, wif, wtf, …") stay as typed because the spelling is ambiguous — positional
   readers decide from context instead.
3. **Typo tolerance:** stretched letters collapsed ("sooo"→"so"); one-edit corrections
   against the common-word lexicon (`missing/extra vowel`, `dropped letter`, `swapped
   pair`, `doubled letter`, `-ing`/`-ed` forms, "`_bones`" consonant-skeleton matching,
   possessive/dropped-subject insertion, …) applied **only when unambiguous** — every
   applied fix is recorded in `fixes` as `(typed, meant)`. Narrow special paths exist
   (e.g. `respell_urgent` fixes only emergency-word misspellings, preserving the typed
   line for safety matching).
4. **Clause splitting:** run-ons split at sentence/discourse markers; `focus` = the clause
   carrying the ask, `norm_text` = the split/expanded form.

Three parallel wordings are kept because readers need different ones: `clean` ≈ as typed
(for quoting the user back), `plain` = as typed with repairs in place (same order/
punctuation), `norm` = fully expanded/split (for matching). `words` = tokens handed to
knowledge lookups.

### 4.2 `understand(text, memory) -> understood dict` (the shared reading)

`_read_line()` pipeline (`__init__.py:1891+`):

1. Idiom pre-passes (`without_the_figure_of_speech`, pain/blood-sugar rewrites), then
   `normalise()`, then `kinds.classify()` → `kind` (`question|statement|greeting|thanks|…`,
   the original four values are preserved for seed compatibility), `intent`, `asks[]`
   (question words), `emotion`, `polarity`, `about_bot`, etc.
2. **History-aware context (lookback = 4 user lines):** previous line normalised,
   its entities/topic detected; `references.resolve()` decides what "it/that/they/there"
   point at (`ref`, `followup`, `leans_on`), walking back past lines that named nothing.
3. **Topics & entities:** `topics.detect_entities()` → `entities`, `person_names`,
   `numbers` (with units); `topics.detect_topic()/rank_topics()` → `topic` (inherited from
   the conversation when the line is a follow-up or names no subject), `topics` (this
   line's own ranked topics), `topic_own`, `topic_from` (scored evidence),
   `topic_is_a_brush`, plus `subject`, `ask_subject`, `setting`, `keywords`
   (stopword-filtered, max 14), `tried[]`, `ruled_out[]`, `background[]`, `unsure[]`,
   `subject_unclear`, `senses`, `body`, and ~80 more boolean/derived flags.
4. **Second-chance rewrites in `understand()` itself:** if the first reading "reaches
   nothing" (no topic/subject), the line is re-read with a repair — search-frame stripping
   ("look up the train times"→"train times"), fault lending ("my back hurts" / "and my
   shoulder too"→shoulder hurts), noun lending ("the cold ones"→radiators), ask-again
   swapping ("what about 200c" spliced into the previous question), homophone swaps
   ("loose"→"lose"). A rewrite is kept only if it then reaches something. The small
   sampled files (`car_glass.py`, `confusion.py`) are exactly this pattern: narrow
   readings that stop a specific misroute.

Downstream, `compose/fit.py` turns `asks` into `wants` — the answer *shape* owed
(`time|amount|place|person|meaning|yesno|pick|compare|steps|options|reason`, plus
uncheckable `opinion|advice|comfort|answer`) — and `gives(reply)` checks a reply's opening
sentence against it, returning `True`/`False`/`None` (None = words cannot tell).
`compose/fallback.py` (16,939 lines, priority −1000) is the always-answer safety net:
pick a short stock reply fitted to the line's `kind`, never the one just used.

**Takeaway for SpiderLily:** keep the *shape* of this layer — one `Normalizer` producing
`{clean, words, fixes}` + one `Understanding` struct (`kind/intent`, `topics_own`,
`topic_carried`, `entities/numbers`, `subject`, `keywords`, `followup/ref`) — but only
the core steps: lowercase, punctuation/token cleanup, contraction+slang map, clause
focus, and *bounded* typo tolerance (1-edit, unambiguous-only, logged in `fixes`).
The thousands of positional exception rules are pybot's scar tissue; SpiderLily should
encode equivalent wins as data (confusable/homophone table) or leave them to `escalate`.

## 5. Summary: pybot pattern → SpiderLily mapping (for Phase 2/3 approval)

| pybot mechanism | SpiderLily counterpart (per handoff spec) |
|---|---|
| `runtime.turn` 3-phase (observe→respond-on-copies→choose→after) | `Engine::turn(&mut Session, &str) -> Response`; same copy/commit discipline, in-process |
| Module `PRIORITY` bands + `ANSWERS` topics | `Rule { priority, domain }` in the JSON pack |
| Understanding engine (one shared reading) | `Normalizer` + typed `Understanding` (own vs carried topic kept distinct) |
| `_match` 2/1/1 + `_fit` recall protection | Arbiter score: match coverage + priority + context-match, with own-topic ≫ carried-topic |
| Cascade of vetoes, always picks something, no confidence | **Replaced** by calibrated confidence + margin over runner-up; below threshold ⇒ `escalate: true, reply: None` |
| `compose/fit.gives()` True/False/None | Precedent for abstention; becomes part of coverage scoring |
| `memory` dict + 60 ad-hoc keys, `facts_log`, corrections | Typed `SessionMemory { turns, slots, facts_log, others, active_topic, … }` |
| Knowledge cards in code, fallback pools in code | External JSON rule packs (hot-loadable), templates with `{slot}` interpolation |
| ~1 s/turn, import-everything startup | Precompiled `aho-corasick` + `RegexSet` at startup; sub-millisecond target |

**Open items / limits of this extraction:** `topics.detect_topic` scoring weights and the
knowledge-card format were out of sampled scope; individual arbiter helper bodies beyond
`_choose`/`_fit`/`_match`/`_seed` were indexed but not all audited. Neither blocks Phase 2:
the schema in Phase 2 is designed from the handoff spec, using the interfaces above.

**Stopping here for approval, as instructed.** Next step on approval: Phase 2 —
Cargo workspace (`spiderlily-core` + `spiderlily-cli`) and `schemas/rule_schema.json`.
