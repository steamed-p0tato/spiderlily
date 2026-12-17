# SpiderLily site — interaction design (DESIGN.md)

Library: this file is the SPEC; `design/` is the IMPLEMENTATION SOURCE.
- `design/tokens.css` — every token (ground, ink, state colors, type, space,
  motion durations/easings, focus, browser surfaces). One source; the page
  and the console read it.
- `design/components.css` — the gen-UI component library (Card, Form, Input,
  Button, Table, Chart, StatusBadge, Picker) with full states. This is what
  the engine's `ui` trees render INTO — React/MUI-grade output, our palette.
- `design/machine.json` — the console state machine, machine-readable:
  spatial S-blocks, temporal T-blocks, transitions, beacon contract,
  reduced-motion collapse list. gen-ui.js reads THIS file; this document
  explains it. When they disagree, machine.json wins and this file is
  corrected (impeccable co-update law: doc and library move together).
- `../PRODUCT.md` — product context Impeccable loads before any design run.

State: the static landing page (kit build, soot-pale-lime + Geist + sharp)
is DONE as a poster. This document plans it as an INSTRUMENT: a state
machine with spatial blocks (where things live and what they contain) and
temporal blocks (what moves, when, how long). Mode: Persuade — but the
console inside it is Operate (a real tool the visitor drives).

## 1. The world (fixed, do not drift)
- Ground `#0f0f0f`, surface `#1a1a1a`, ink `#fff`, muted `#8f8f8f`,
  accent `#dafa9c` (lime = "the engine answered"), amber `#e8b34b` (=
  "the model answered"), red `#ff6b5e` (= "refused/budget").
- Geist for text, Geist Mono for numbers, code, latencies, machine state.
  Mono NEVER appears as body copy (craft floor).
- Radius sharp everywhere; shadows only offset+blurred, never halos.
- Lime means deterministic. Amber means model. This color law IS the
  product story; the visitor learns it in one scenario.

## 2. Page as state machine (visitor journey)
States and the spatial block each renders:
- `LANDING` — hero terminal auto-plays. Exit: scroll or "Run the quickstart".
- `CONSOLE` — the interactive twin of the hero (section 2, unlabeled — the
  console speaks for itself). The page's ONE authored moment lives here.
- `EVIDENCE` — toll stats → how → honest → benchmark. Calm, no motion
  beyond enter-on-scroll fades. Exit: copy buttons, GitHub.
- `CONVICTION` — letters-assemble moment → close. 
Transitions: scroll-driven; nothing auto-plays below the fold. No modals
anywhere. Nav: Product / Benchmark / The honest part / Console + GitHub.
`Console` is new in the nav; it scrolls to the console block.

## 3. The console — spatial blocks (S-blocks)
Fixed min-height stage (no layout jump between states):
- **S1 status strip** (top of console, mono, 28px): left = engine state
  word (IDLE / ROUTING / RULE / MODEL / REFUSED / BUDGET), right = the
  running latency ledger: last three responses as `4.1µs · 312ms · refused`.
- **S2 stage** (the generated UI renders here, min-height 320px): the
  component tree — Card / Form / Table / Chart / StatusBadge / Button —
  Material-grade spacing and states inside our palette. This is the proof
  that "generated UI" looks like real product UI, not wireframe boxes.
- **S3 artifact rail** (collapsible, default closed): the emitted tree as
  pretty-printed JSON, mono, with the `ui.op` highlighted. The toggle's
  label: "show the artifact" / "hide the artifact". This is where a
  developer goes from awe to understanding.
- **S4 input dock** (bottom): text input + four scenario chips
  (cancel an order / weather in mumbai / convert 100 usd / write me a poem).
  Chips are real buttons; input takes anything. Submit = Enter or the arrow
  button (drawn SVG, not a glyph).

## 4. The console — temporal blocks (T-blocks)
The motion budget of the whole page is spent here. Everything else on the
page gets enter-fades only.
- **T0 idle**: status strip shows `IDLE` with a 2s-breathing dot (opacity
  0.4→1). Stage holds an empty-state line: "Type anything. The panel will
  rebuild itself." — copy that teaches the interaction without a label.
- **T1 submit → ROUTING**: input locks; strip word flips to `ROUTING`;
  a 1px lime scan-line sweeps the stage edge once (clip-path, 120ms,
  ease-out). No spinner — a spinner would say "slow LLM" even on a hit.
- **T2 resolve → RULE or MODEL**: exit animation of the old tree: opacity +
  8px down + clip-path collapse, 120ms. New tree staggers in: container
  frame first, then 3 children at 40ms intervals, exponential ease-out.
- **T3 counter snap**: the latency number appears INSTANTLY (no count-up —
  a count-up would lie about the speed), color-coded by the color law, then
  holds ≥ 2.5s. The pause after the snap is the joke; nothing else moves.
- **T4 ledger append**: the ledger's oldest entry slides out, the new one
  slides in from the right, 160ms.
- **T5 escalate path**: strip flips amber `MODEL` BEFORE the tree arrives
  (state truth first, decoration second); tree enters on arrival (~300ms-
  2s real time); badge shows real ms. Refused: red `REFUSED`, stage shows
  the honest-limit line and the escalate arrow.
- **prefers-reduced-motion**: T1/T2/T4 collapse to instant swaps; T3 keeps
  the hold (the hold is information, not motion).

## 5. Machine states (the console is literally a state machine)
`IDLE → LISTENING(input focus) → ROUTING(submit) → {RULE | MODEL | REFUSED
| BUDGET} → IDLE`. Budget state (post-deploy): red `BUDGET`, stage shows
the honest queued-for-mining line — the degradation is a designed state,
not an error toast. Every state change appends to the beacon funnel
(`console_state` events) — the interaction design and the analytics are
the same code path.

## 6. Copy pass (page-wide, after the console)
- Hero lead unchanged (numbers carry it).
- Console section gets NO heading above it — the working instrument breaks
  the scroll rhythm; a label would re-cover it (craft floor: no kickers;
  here even a heading is declined).
- "How it works" step 2 gains one sentence: "Responses can carry a ui block:
  the interface itself is part of the answer." — plants generative UI.
- Benchmark section gains the rerun output snippet as its second code line.
- Close unchanged.

## 7. Craft-floor sweep (page-wide, one batch)
- Theme the browser surfaces we never drew: `::selection` (lime ink on soot),
  focus-visible rings (1.5px lime, 2px offset), custom scrollbar (4px thumb,
  surface color), input caret (lime). Cheapest "built, not assembled" signal.
- Contrast audit: muted `#8f8f8f` on `#0f0f0f` = 5.9:1 ok; amber on soot =
  8.1:1 ok; verify chart axis labels ≥ 4.5:1.
- Body measure: paragraphs 65–75ch (the honest-section paragraph is long —
  split at two sentences).
- No cards-of-icon-heading-text anywhere (current "how" cards are text-only
  panels — correct; keep them text-only).
- Mobile: stage min-height 260px; chips scroll horizontally with edge fade;
  ledger shows ONE entry; artifact rail becomes a full-width sheet below
  the stage.

## 8. Data path (unchanged truth)
Console first tries `/v1/demo` (VPS live) and falls back to the embedded
fixture (`site/assets/ui-pack-fixture.js`, mirrors the pack's rules + ui
blocks exactly). Escalation scenarios in the fixture carry a scripted
600ms/1.4s delay so the temporal blocks rehearse the real timings today.

## 9. Verification gates
1. Kit copy-lint 0 FAIL; kit gate rounds pass.
2. Screenshots at 1440 and 390 in the Hermes browser: every console state
   (IDLE, ROUTING, RULE, MODEL, REFUSED) captured and looked at.
3. Impeccable mechanical detector run over the changed files once, at the
   end (not earlier).
4. Beacon: `console_state` events visible on the test endpoint for a full
   scenario walk (submit → rule → escalate → refuse).
5. Reduced-motion: with the flag on, no animated transitions remain, states
   still correct.
