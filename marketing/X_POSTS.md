# X marketing: the stress-test demo pattern (Nazeem post, 17 Dec)

## The pattern, extracted
1. A REAL, CHAOTIC input thrown at the model live (a YouTube Shorts feed —
   fast cuts, voices, music) — not a clean benchmark file.
2. Tiny stats in the copy, digits only: 9.9M params, one CPU thread, in the
   browser, no inference server.
3. The honest flaw as the punchline: "Still makes mistakes, but it keeps up."
4. A screenshot/video of the live run IS the post — the proof needs no words.

## SpiderLily's version of that post
The chaotic input: a real support-comment firehose. The live proof: rules
fire at microseconds, the LLM (LFM3, one CPU) only wakes for the hard ones,
the cost counter stays at $0.00 for the hits.

### Post 1 — the stress test (fires after the VPS demo endpoint is live)
- Body: "I pointed my support-bot frontdoor at 10,000 real YouTube comments
  asking for support."
- (new line) "3 rules. One CPU thread. 4µs a query, p50. The LLM woke for 61
  of them. Zero wrong answers - it refused the rest."
- (new line) "Not a benchmark file. A live feed. Here is the rerun command:"
- (new line) the one-line eval command in a code block.
- Media: 45-60s screen recording - comments streaming in a terminal, each
  line colored: green HIT (rule_id + µs), amber ESCALATE (LLM, tokens, ms),
  grey REFUSE. A $ counter pinned top-right that never moves on hits.

### Post 2 — the honest one (the "keeps up" punchline, ours is "refuses")
- "My 1.7B fallback model on one CPU answers 'where is my order' in 2
  seconds. My 11-rule frontdoor answers it in 4 microseconds."
- (new line) "The model is not the product. Knowing when to NOT call it is."

### Post 3 — the bake-down proof (fires when llm_share drops)
- "Week 1: 38% of questions needed the LLM. Week 4: 6%."
- (new line) "Every escalation became a compiled rule. The bill falls while
  the coverage grows. False positives the whole month: 0."

## Production spec for the Post 1 recording
1. Source feed: a public YouTube video's comment dump (support-phrased
   subset) replayed through the demo endpoint at ~20/sec - real phrasing,
   real chaos, deterministic replay (a script, not luck).
2. Terminal renderer: the existing terminal aesthetic (soot/pale-lime, Geist
   Mono) - same as the landing hero, so the post and the site read as one
   brand.
3. Every number on screen comes from the run's own JSONL log - never typed
   by hand. The recording must be reproducible: one command replays it.
4. Honesty line rendered ON screen: refused queries shown, counted - the
   refusal is the feature, per the site's honest-limits section.
5. Captions: no captions. The screen speaks. (Tiny-eco captions are Nazeem's
   product; ours is the ledger.)

## Posting rules (POST LAW applies)
- No post fires until its measured finding exists: Post 1 needs the live VPS
  endpoint, Post 3 needs two weeks of llm_share history.
- Each post carries the rerun command - the claim is checkable.
- Owner approves each draft in marketing/drafts/ before it goes out
  (social-posting-pipeline skill handles the mechanics).
