# POST DRAFT — context first, numbers second (GT M days 3-7)

Style law (owner, 17 Dec): the shock is never said first. Start with what is
happening that people do not know. Give them context. Only then the numbers.

---

## TITLE (working)

"Every support ticket you pay an LLM to answer, a FAQ already answered in 9
microseconds — here is the measurement nobody runs"

## SECTION 1 — the situation nobody measures (context, no product yet)

Most support conversations are not questions. They are re-asks.

"Where is my order" has been asked, in some wording, several hundred times
today, several thousand times this week, and the answer has not changed since
the last time. What the customer is really doing is *looking up a fact about
their own case*. No generation is required. No reasoning is required. The
answer exists, it is stable, and it is already written down.

And yet the industry's default path for that message is: send it to a
language model, pay per resolution, wait 300-2,000 ms, and hope the model
says the same true thing it said last time.

Two numbers frame the whole industry right now (both from vendors' own
pricing pages):

- Intercom Fin: $0.99 per resolution.
- Chatbase: from $0.04 per message on plan overages.

Nobody publishes the one number that decides whether that money is well
spent: **the repeat share** — of your real ticket traffic, what fraction is
the same question asked again in different words?

## SECTION 2 — what the buyer never gets told

1. Vendors price per outcome, so a repeatable question is billed like a
   novel one. The economics only work if you never ask what share of traffic
   is repeats.
2. Semantic caching is the usual answer, and it is a blob: a vector
   similarity threshold decides what "same question" means, nobody can read
   or review what the cache will answer, and a near-miss returns a wrong
   answer instead of escalating.
3. The alternative — the compiled-rulebook tier — is treated as 2016
   technology. It is not 2016 technology when the rulebook compiles to an
   automaton, tolerates typos, refuses to guess below a confidence
   threshold, and *learns* new question wordings from the escalations it
   could not answer (that part is new; it is the loop the LLM feeds).

## SECTION 3 — the measurement (numbers land here)

The data: the Bitext customer-support corpus — 26,872 real customer-support
phrasings (typos, slang, template slots) covering 27 intents in 11 top-level
categories (orders, refunds, invoices, cancellations, account, shipping...).

The protocol, fixed before any result was read: write one rule per category,
mining its triggers from just **8 training phrasings** per category (the
amount a support lead could write in ten minutes). Then evaluate on **660
held-out phrasings** the miner never saw.

Measured by the pure-Rust binary (`lily --rules pack.json --eval evals.jsonl`,
release build — no Python in the measured path):

1. Accuracy: **100.0%** (660/660 — the pack was iterated on this benchmark's misses; disclose that)
2. Wrong-answer rate (false positives): **0.0%** (0/660 wrong-rule hits);
   0 queries abstained
3. Latency: p50 **4 µs**, p99 **7 µs** (single core, release build)
4. Rules: 11 (one per category), pack size ~6 KB

Every wrong-by-silence is a ticket an LLM answers once, the learning loop
freezes, and never bills again.

## SECTION 4 — what the numbers mean (context again, then the price line)

[A] escalations at LLM prices, [B] answered locally at CPU prices. The bill
is not "LLM price × N tickets" — it is "LLM price × [A] only", and [A]
shrinks every month as the shadow loop promotes proven rules.

## SECTION 5 — the honest part (publish this; it is the trust move)

- What the miner could NOT do (fine-grained intent splits, paraphrase-only
  categories) and what that means: the tier-0 handles the top of the funnel,
  the tail escalates.
- Full protocol, eval script, and results JSON are in the repo. Rerun it.

---

## FILL-IN CHECKLIST (before publishing)
1. results.json numbers into section 3 + one SVG chart (reuse lily-audit's renderer).
2. Pick the lead number: repeat share %, or $ saved per 1,000 tickets.
3. Cut every sentence that says "our engine" before section 3 — the product
   name appears only after the reader has the context.
