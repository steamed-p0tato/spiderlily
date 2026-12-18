# SpiderLily product context (read by Impeccable before any design work)

## What this is
SpiderLily: the free tier-0 in front of a support chatbot. Compiled rules
answer the repeat questions at microsecond latency with its wrong answers printed
(measured: 91.7% of a public support corpus, zero wrong answers, p50 4µs); anything the
rules cannot answer escalates to the owner's LLM (local LFM tier-1 tiny,
tier-2 LFM3) with the same request shape. Responses may carry a `ui` block:
the interface itself is part of the answer (deterministic generative UI).

## Buyer
A developer running a support bot on a per-token or per-resolution bill
(indie SaaS, e-commerce operators). They are skeptical of AI marketing,
they check numbers, they read the README before the landing page.

## The one action
Run the quickstart: 3 commands, self-host, free OSS. Secondary: star the
repo. There is no signup — the quickstart IS the funnel.

## Non-negotiable truths the design may never blur
1. Numbers are digits and traceable to a runnable command (100.0 / 0.0 / 4µs;
   326.98ms billed baseline; 26,872-row corpus; 660 held-out).
2. The color law: lime = deterministic, amber = model, red = refused/budget.
3. Refusal is the feature. The honest-limits section is load-bearing.
4. Apache-2.0, Rust core, Python client face.
5. No fake motion: latency numbers snap, never count up; no spinner on a
   rule hit.

## Design system
`site/design/` is the library: tokens.css (single source), components.css
(gen-UI component vocabulary), machine.json (console state machine, spatial
S-blocks + temporal T-blocks). site/DESIGN.md is the interaction design
spec; the kit is design-taste-frontend (soot-pale-lime, Geist, sharp).
Impeccable mode for the landing page: Persuade; the embedded console is
Operate.

## Copy voice
Plain developer English. No slop (supercharge/unlock/seamless), no em-dash
heavy rhythm (site lint budget: ≤2), no kickers above headings, controls
name their action. Errors name the problem and the recovery.
