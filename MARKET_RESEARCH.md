# SpiderLily — market research (browser + live pages, 16 Dec 2026)

Research question: who buys this, what do they pay for, and what is the
monetization lane? Buyers don't care about tech — they buy outcomes: lower cost
per resolution, same or better quality.

## 0. Method note

Product Hunt direct was bot-walled (Cloudflare turnstile; UA override, Wayback,
archive.today all failed — honest negative). Substitutes used: live competitor
pricing pages in a real browser, HN Algolia launch data, earlier Zai searches.

## 1. What the market charges today (live pages, browsed 16 Dec)

| Vendor | Model | Number seen live |
|---|---|---|
| Intercom Fin | per outcome | **$0.99 per resolution** + helpdesk seats |
| Sierra | outcome-based | "pay for a job well done" (enterprise, premium price) |
| Zendesk | per seat | $19-115/agent/mo + $50/agent Copilot add-on |
| Botpress | per conversation | $0.65/convo (Plus) -> $0.50/convo (Team); $150/mo for 250 |
| Chatbase | per message credit | $40-500/mo plans; **$40 per 1,000 msgs overage (~$0.04)** |
| Voiceflow | agency/enterprise | contact sales |
| Rasa | freemium OSS | free dev (1,000 convos/mo), enterprise contact sales |

Market structure = three lanes:
1. **Seat suites** (Zendesk, Intercom helpdesk): AI is a priced add-on per seat.
2. **Outcome-priced AI agents** (Fin $0.99/resolution, Sierra): the direction of
   travel — HN evidence: Skope (YC S25) builds outcome-based pricing as a product;
   Wonderchat (HN, Nov 2026) attacks Zendesk specifically on "doesn't charge per seat".
3. **Platform/tooling** (Rasa, Botpress, Voiceflow, Chatbase): charge for the
   building/running, $0.04-0.65 per conversation-class unit.

## 2. The buyer's actual math

Human ticket: $6-13.50. LLM agent: $0.50-2.00 per resolution (vendor's price
= ~$0.99 where published). LLM raw API cost behind that: a few cents. The
deterministic tier's cost: ~$0.000002 in compute. The margin pool is the gap
between $0.99 and a few cents.

The buyer's quality metric is the industry-standard **resolution rate** +
zero-hallucination on scripted intents + auditability. SpiderLily's 0.0
false-positive + abstain-then-escalate is exactly a "quality guarantee" story:
it never guesses.

## 3. Product hypothesis (sharpened by the price data)

**"Your support bill shrinks every month."** SpiderLily is not another chatbot
platform — it is the cost-decay layer that sits in front of ANY chatbot/LLM.

Pitch per buyer (no tech words):
1. Answers the repeated 60-80% of questions instantly, at zero marginal cost.
2. Anything it is not sure about, it hands to your existing AI/humans — it
   never makes things up (0.0 false positives measured).
3. Every time your current AI answers something new, the answer is learned as
   a verified rule — that question never costs money again.
4. Every answer is traceable to a versioned rule — compliance reads a diff.

## 4. Monetization lanes (ranked)

1. **Outcome-priced front door** (strongest): charge $0.05-0.15 per resolution
   for deterministic hits (5-20x undercut of Fin's $0.99), escalate-free tier.
   Buyer switches to a cheaper outcome price for the same outcome. Margin near
   100% because serving cost is microseconds of CPU.
2. **Cost-decay SaaS**: flat monthly fee per workspace + "escalation reduction"
   as the reported metric. Sell the curve, not the seat: month 1 the LLM pays,
   month 6 the rules pay. Chatbase-style $40-500/mo self-serve bands fit.
3. **Voice tier-0 SDK** (B2B2B): sell to voice-agent platforms (they fight for
   every 100ms). Our 2-20us tier is free latency. Per-tenant license.
4. **Policy-as-code OSS** (Rasa playbook): free dev edition builds trust +
   funnel; paid = hosted packs, eval CI, learning-loop management, enterprise
   support. Slow lane, credible moat.
5. **Regulated/audit vertical**: sell "every answer is a git diff" to banking/
   insurance/healthcare. Priced per deployment, high ACV.

## 5. Wedge sequence (what to build first)

1. Self-serve site: "paste your OpenAI-compatible endpoint, keep your bot, cut
   your bill" — the server already speaks /v1/chat/completions. Lowest work,
   direct to lane 1/2.
2. Publish the benchmark as the ad: "same questions, 0.99$ vs 0.06$" + the
   0.0 false-positive number. Outcome language only.
3. Voice SDK pilot with one voice platform (lane 3) — tiny integration, they
   feel the latency immediately.
4. Multilingual/Indic normalizer: no competitor at any price has a good Indic
   tier-0; the normalizer work is the unlock for this market.

## 6. Risks to the hypothesis

1. Buyers may not believe rules answer real queries — needs a benchmark on a
   real ticket log (the 0.28 converted-pack number says authoring is the work).
2. Fin/Sierra could add a deterministic tier themselves — speed matters.
3. Semantic-cache incumbents (Redis, GPTCache) sit in the same budget line.
4. PH launch untested (bot-walled today; retry from a real profile later).

## 7. GTM under zero budget (added 16 Dec night, after the Botpress question)

Botpress origin (verified): founded 2016/17 Quebec, open-source-first, grew a dev
community (Discord ~29.7k members today), monetized later, VC after community.
Correction to the analogy: Botpress did not win by undercutting price; it won by
giving developers CONTROL (self-host, open code) while everyone else was closed
SaaS. Community was the GTM, price came years later.

License position: spiderlily core is Apache-2.0 (workspace Cargo.toml) - commercial
product on top is legal. But the core is steamed-p0tato's, who is the owner's
brother (16 Dec): so the core and the company stay in the family - no hostile-
upstream risk, clean stewardship, two-founder team from day one if he joins.
VC diligence still asks who owns/maintains the core; the answer is simply yes.

### Forcing efficacy high - the honest mechanism
You do not force efficacy, you GATE it:
1. Shadow mode: auto-learned rules run in parallel with the LLM on live traffic;
   promoted to serving only when they match the reference answer on held-out
   traffic for N days. The zero-regression eval gate already exists in finetune.py.
2. Narrow scope first: single-domain packs (one product's docs). The clean 50-rule
   pack scored 1.000; the 0.28 was a messy 4,880-rule legacy conversion. Depth
   beats breadth.
3. Publish the evals: every pack ships its eval jsonl, resolution rate, FP rate.
   Radical benchmark transparency is both the efficacy control and the marketing.

### The 21-day, zero-budget plan
1. Days 1-3: name + fork position; build lily-audit (free CLI/site): paste an
   escalation log or transcript export -> "bill decay curve" image + "X% of your
   questions are repeatable". The output image is the shareable object.
2. Days 3-7: shock benchmark post on real public ticket datasets (Kaggle support
   sets): SpiderLily tier-0 vs a real LLM API - cost, accuracy, FP rate, latency
   in one table. Show HN + Twitter + r/LocalLLaMA + LangChain/LlamaIndex discords.
3. Days 7-14: Discord = "deterministic agents, stop paying per resolution".
   Weekly pack challenge with a public leaderboard (pack registry in-repo).
4. Days 14-21: Product Hunt launch (real profile; PH was bot-walled to our tools
   on 16 Dec), GitHub-trending push, 20 outbound pilots to voice-agent and
   LLM-gateway startups (Vapi, Retell, Portkey, Helicone class) - they feel the
   latency and cost pain directly; tier-0 SDK pilot is a 1-day integration.
5. Realistic first money: 1-2 pilot deals ($500-2k), not virality. VC talk needs
   3-6 months of traction evidence (stars, Discord, benchmark adoption, pilots).

## 8. Launch audience, question forecast, and the cache defense (researched 17 Dec)

### 8.1 Audience (ranked, with why)
1. **Indie/SaaS developers running LLM support on token bills** — the HN/Twitter/
   Discord crowd. They feel per-token and per-resolution costs personally, deploy
   self-hosted in minutes, and are the demo's first users. Wedge audience.
2. **Small e-commerce support teams** — order/return/refund/invoice questions are
   the highest-volume tier-1 traffic (Bitext's exact domains). The paying segment
   reached AFTER the demo proves the numbers.
3. **Agencies building bots for clients** — the server's multi-tenant model
   (tenant per client) maps directly to their business.
4. **Not yet**: enterprise (procurement, SOC2, SSO) — explicitly out of scope.

### 8.2 What users actually ask (grounded in the Bitext structure + support lit)
Volume order: order status ("where is my order", "track my package", "any update
on delivery?", "whr is ordr 123" — typos, slang, template slots) > returns and
refunds ("how do I return", "money back", "refund my last order") >
cancellations > invoices/billing > account (password reset, login) > shipping
costs/delivery times > "talk to a human".
Variation classes the tier-0 must survive: typos, slang, politeness variants,
slot values (order numbers), multi-intent ("cancel AND refund my last order"),
and out-of-domain bait ("write me a poem").
MUST-ESCALATE list (never answer): account-specific state ("what is MY balance"),
actions without slots ("cancel my order" with no order id -> tool_call/abstain),
angry/safety turns (priority band already refuses escalation).

### 8.3 The defense against "just use caching" (vendors' own published prices)
1. **Prompt caching** (Anthropic: 1.25x write 5-min TTL, 0.1x read; OpenAI:
   cached input ~50% off): caches only the PREFIX — system prompt and docs.
   Every user message is fresh tokens; the GENERATION (output tokens, which
   dominate chat cost) is never cached. Latency stays 300-2000 ms, hallucination
   risk unchanged, and outcome-priced vendors ($0.99/resolution) are untouched —
   they bill per outcome, not per token. Best case prompt caching shaves part of
   the input bill; the frontdoor deletes 60-90% of the CALLS.
2. **KV caching** (vLLM prefix reuse, TensorRT-LLM): identical-prefix reuse
   within one model instance. It does not cross users, does not survive
   paraphrase (different tokens = no reuse), and is invisible to API buyers
   except as the prompt-cache discount above. It optimizes the vendor's GPU;
   it does not remove the call, the latency, or the wrong-answer risk.
3. **Semantic caching** (GPTCache-class): the closest real competitor — and the
   one to attack. Similarity threshold decides what "same question" means:
   near-miss returns a WRONG answer, there is nothing to read or review, and
   no abstention. The frontdoor is exact compiled rules + avoid lists +
   confidence abstention: FP 0.0 measured, every answer traceable to a rule id,
   eval-gated learning instead of a blob.
4. **They compose, and that is the pitch**: frontdoor (tier-0, free) ->
   prompt-cached LLM (tier-1, cheaper than today) -> human. Caches optimize
   the calls you still make; the frontdoor deletes the calls you should
   never have made.
5. The honest industry number to quote: Gartner found only 14% of customers
   fully resolve in self-service, while vendors claim 55-90% deflection. Our
   answer is to MEASURE: /v1/report publishes the repeatable share and the
   abstention rate instead of a marketing number.

### 8.4 Demo question pack (pre-bake these, in volume order)
1. order status x 50 phrasings (typos, slang, slots)  2. returns/refunds x 30
3. cancellations x 20  4. invoices/billing x 20  5. account x 15
6. shipping times/costs x 15  7. human-handoff x 10  8. OOD bait x 40
(expect: escalate every one of the 40 — the demo's trust moment is showing
the frontdoor refuse to answer a poem request)
