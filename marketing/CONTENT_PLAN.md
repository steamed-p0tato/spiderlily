# SpiderLily content & video plan (2026-12-17)

## The position (one line)
Every support chatbot pays an LLM toll per question; most questions never needed
the toll. SpiderLily is the tier-0 that answers the repeats for $0 — measured,
not claimed: 91.7% tier-0 accuracy, FP 0.0, p50 4µs, on a public corpus,
rerunnable with one command.

## What we are NOT doing
1. Not leading with "vibe-coded apps" — crowded; everyone does that.
2. Not posting run reports ("I ran this, I ran that") — the tell of job-seeking.
3. Not barking CTAs. The hook is the situation nobody measures; numbers come
   after context (owner's law).

## Audience → platform → cadence
| Audience | Platform | Cadence | What lands |
|---|---|---|---|
| Indie/SaaS devs paying LLM support bills | X + HN | 2 posts/wk | cost shock, µs latency, FP 0.0 |
| Devtool Discord builders | Discord (Botpress-style server) | 1 thread/wk | live demos, pack drops |
| E-comm support teams | LinkedIn + blog | 1/mo | $/resolution math, money view |
| Rust community | r/rust, This Week in Rust | 1/mo | 30k-rule pack at 4µs, engine internals |

## The measured findings every piece draws from (never invent)
1. 91.7% tier-0 accuracy, FP 0.0, abstention 6.7% — 660 held-out Bitext
   phrasings, 11 rules mined from 88 (pure-Rust eval, rerunnable)
2. p50 4µs / p95 6µs / p99 10µs at 1k rules; PyBot baseline 326.98ms
3. 30,493-rule open-API registry pack at p50 466µs (97.2% / FP 0.0)
4. Live money view: 8 misses → 62.5% repeatable → $4.95/mo saved at $0.99/resolution
5. Gartner: only 14% of customers fully resolve in self-service, while vendors
   claim 55–90% deflection — we publish our abstention rate instead
6. Caching math: prompt caching discounts the PREFIX; generation is never
   cached; outcome-priced vendors are untouched. Caches optimize the calls you
   still make; the frontdoor deletes the calls you should never have made.

## Videos (all 60/120/300s — never other lengths)
| # | Len | Hook (first 5s) | Proof beat | CTA moment |
|---|---|---|---|---|
| V1 hero | 60s | "Your chatbot pays a toll to say 'your order shipped'. This pays $0." | terminal: 326ms vs 4µs side by side | repo + 3-command quickstart |
| V2 trust | 60s | "Watch a bot refuse to write a poem." | 40 bait prompts, all escalate, FP 0.0 | the honest-limits section |
| V3 protocol | 120s | "Vendors claim 90% deflection. Gartner found 14%." | the frozen eval protocol, rerun one command | benchmark page |
| V4 money | 120s | "Here is the exact dollar bill your bot runs up in a week." | /v1/report live → decay SVG | money-view docs |
| V5 thesis | 300s | "Models as code: the part of your AI that shouldn't be an AI." | registry packs, branched multistep, tool calls | repo map |

## Written posts (each needs its measured finding — POST LAW)
1. P1 benchmark post: situation nobody measures → the frozen protocol →
   91.7/0.0/4µs → honest limits (what escalates) → rerun command
2. P2 "The 14% problem": Gartner vs vendor claims; why we publish abstention
3. P3 "Prompt caching is a discount. This is a deletion." — the cache defense
4. P4 "Model as code": 30k API-usage rules, 4µs, why retrieval ≠ generation
5. P5 build log: mining 2,653 APIs into rules — what failed 8 times first

## The pipeline (owner's 4-stage flow, formalized)
S1 Script (here): story.md → screenplay.yaml → storyboard.yaml, ONE ROW PER
SECOND (owner's law), gated by storyboard_check.py. Hand-off: the script file.
S2 ChatGPT: motion-graphics concept at 1–2 fps → draft animatic (HTML).
S3 Gemini: visuals at 4 fps (the reads_a_page_animatic_4fps.html precedent).
S4 Claude: enhanced animatic at 5–10 fps, the BASE to beat.
S5 Here: rebuild in the anime.js studio editor (lighting/shading), voice from
the owner's TTS solution, mix to −16 LUFS, film-qa gates, deliver.
Rule carried from the reads_a_page run: the S4 output is THE BASE — "you don't
need to change anything, you just need to get the things that are said there."

## Demo format decision: TERMINAL FIRST, web app second
1. The shock is speed and cost: a terminal latency readout (326ms vs 4µs) is
   unfakeable and developer-credible; a web chat UI looks like every chatbot.
2. The web-app demo needs the backend hosted — the deployment work the owner
   deferred this cycle. Terminal needs only the repo.
3. The terminal visual serves BOTH the video and the landing page (the site
   hero runs the same terminal fragment).
4. Web-app demo returns as V2-era content once the Hetzner frontdoor is public.
