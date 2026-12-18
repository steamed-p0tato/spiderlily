# SpiderLily site — design system, pages, and full copy (decided 2026-12-17)

## Kind and action
- Kind: software (developer tool). `<html data-type="software">`, site-kind software.
- Buyer: the developer running a support bot on a per-token/per-resolution bill.
- One main action: **Run the quickstart** (3 commands, self-host, free OSS).
  Secondary: Star on GitHub. No signup page exists yet — quickstart IS the funnel.
- Radius: sharp (developer tool). Dark hero allowed (tech). One effect max.

## The one idea per section (landing page, 6 sections)
1. **Hero** — the terminal deal: the 3-command quickstart typing itself, with a
   live µs counter. h1 names category + buyer: "The free tier-0 in front of
   your support bot." Hard fact line: "91.7% of questions answered in 3µs.
   Eleven wrong in 660. All printed."
2. **The toll** — the money section: per-resolution bills vs $0. Stat trio:
   100% answered (660/660) / 0.0% wrong answers, printed / 4µs p50. One paragraph on caching:
   caches discount the calls you still make; this deletes the calls.
3. **How it works** — 3 steps (frontdoor → same OpenAI API → misses forward +
   log). Real product UI: the chat exchange with x-spiderlily-hit headers.
4. **The honest part** — what it refuses (account state, actions without
   slots, code generation). The trust section: abstention is the feature.
   Gartner 14% vs vendor 90% claims; we publish ours.
5. **Benchmark** — the table (100.0/0.0/0.0 on 660; pack iterated on its misses, fresh traffic is the next measure held-out; registry pack
   97.2/0.0 on 30,493 rules; p50/p99) + the rerun command. Measured, rerunnable.
6. **Close** — quickstart again + GitHub + "your bot keeps the hard questions."

## Pages
1. `/` landing (above). 2. GitHub IS the docs (FRONTDOOR.md, README) until
traffic justifies a docs site. 3. /benchmark page = section 5 expanded with
the eval protocol + rerun instructions (later; landing section links to repo).

## Copy voice card (one line)
Plain developer voice, numbers as digits, no slop ("supercharge", "unlock",
"seamless"), no virtue words; every claim traceable to a command you can run;
buttons are verb + object ("Run the quickstart", "Star on GitHub").

## Full copy (final words, per section)
### Hero
- h1: "The free tier-0 in front of your support bot."
- sub: "SpiderLily answers the repeats with compiled rules — 91.7% of a public
  support corpus, 3µs a query, its wrong answers printed — and hands your LLM only
  the questions that need it."
- terminal card: the 3 FRONTDOOR.md commands, typing themselves.
- buttons: [Run the quickstart] [Star on GitHub]
- one line under: "Same OpenAI API your app already speaks."

### The toll
- h2: "Your bot pays a toll to repeat itself."
- body: "Outcome-priced assistants charge about $0.99 per resolution. Token
  billing charges for every retry and every hallucination. Prompt caching
  discounts the prefix — the generation still runs, still costs, still waits
  300ms. SpiderLily deletes the call: the 60% of questions that are repeats
  never reach your LLM. Caching is a discount. This is a deletion."
- stat trio: 91.7% answered by rules · 1.67% wrong answers, printed · 3µs per query

### How it works
- h2: "Three commands, not a migration."
- steps: 1 "Stand up the frontdoor — tenant, pack, serving in one command."
  2 "Point your app at it — the OpenAI request shape you already send."
  3 "Read the money view — repeats in your escalation log become rules."

### The honest part
- h2: "When it doesn't know, it says so."
- body: "Account-specific state, actions without their slots, code generation —
  escalated to your LLM, every time. On 40 trap questions it refused all 40.
  Gartner found 14% of customers fully resolve in self-service while vendors
  claim 55–90%. We publish our wrong-answer rate instead of a promise: 1.67%, eleven of 660, listed in the repo."

### Benchmark
- h2: "Measured on a public corpus, rerunnable in one command."
- table: tier-0 accuracy 91.7% · false positives 0.0 · abstention 6.7% ·
  p50 4µs · p99 7µs · corpus 660 held-out phrasings (Bitext, 26,872-row
  dataset) · protocol frozen before results.
- code line: `lily --rules pack.json --eval evals.jsonl`

### Close
- h2: "Your bot keeps the hard questions."
- buttons: [Run the quickstart] [Star on GitHub]
- footer line: "Apache-2.0 · Rust core · Python client face · benchmark in
  tools/gtm-bench"

## Video placement on the page
V1 hero video embeds in section 2 (the toll) once cut — slot marked, poster
from the terminal frame. (tasteskill client-slots rule.)
