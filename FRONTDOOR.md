# SpiderLily Frontdoor

Put a measured, free tier-0 in front of the chatbot you already have.
Same API shape your app speaks today (OpenAI-compatible). Hits are answered
locally in microseconds at zero marginal cost. Misses forward to your LLM
and are logged, so the money view can tell you exactly what the tier-0
saves you — and the learning loop turns those misses into rules.

## Quickstart (3 commands)

```bash
# 1. Stand up the frontdoor (creates tenant, deploys a pack, serves)
spiderlily-server frontdoor --name acme \
  --upstream-url https://your-current-llm.example/v1 \
  --pack examples/support-starter-pack.json \
  --bind 0.0.0.0:8080

# 2. Point your app at it (same request/response shape as before)
curl -X POST http://127.0.0.1:8080/v1/chat/completions \
  -H "Authorization: Bearer sl_live_..." -H "Content-Type: application/json" \
  -d '{"model":"x","messages":[{"role":"user","content":"I want to cancel order 123"}]}'

# 3. The money view (from the repo root, with the python SDK venv active)
.venv/bin/python -m spiderlily.report --url http://127.0.0.1:8080 \
  --key sl_live_... --llm-cost 0.99 --svg decay.svg
```

Every response carries `x-spiderlily-hit: true|false` — true means the
tier-0 answered it and your LLM was never called.

## What you get

1. `/v1/chat/completions` — hit: local answer (`x-spiderlily-hit: true`,
   rule id + latency headers); miss: forwarded to `--upstream-url`, logged.
2. `/v1/stats` — hits, escalations, latency per tenant.
3. `/v1/report` — the raw truth: of your escalated misses, what share is
   re-asks of something already asked.
4. `python -m spiderlily.report` — that truth in dollars: repeatable
   share, monthly saving at your current per-resolution price, and the
   decay curve as SVG.

## Why the bill shrinks every month

Every escalation is logged. Repeats prove which questions deserve rules;
the learning loop (shadow-gated: `LearningCascade(shadow=True)`) promotes
only the rules that answer correctly on repeated live traffic. The
measured baseline on a public corpus: 91.7% tier-0 accuracy with a 0.0
false-positive rate at p99 10 µs (`tools/gtm-bench/`, rerun with one
command). The decay projection in the report is labeled as a projection.

## Safety property

The tier-0 never guesses: below its confidence threshold it abstains and
forwards. On the benchmark its false-positive rate was 0.0 — a wrong
answer from SpiderLily is a wrong answer it refused to give.
