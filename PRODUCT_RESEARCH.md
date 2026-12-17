# SpiderLily — product / use-case research (16 Dec 2026)

Question: what IS this beyond "rule engine", where does it fit, and which use cases
need high conversation throughput without LLM spend?

## 1. What it actually is (reframing)

Not a classic rule engine (no forward-chaining inference, no RETE, nothing like
Drools). The correct mental model: **a compiled conversational model**.

- The pack (`RulePack` JSON) is the **parameter file** — the "weights" are human/LLM
  authored rules: triggers (keywords/phrases/regex/all_of/avoid), required context,
  slot extractors, responses, memory writes, tool-call specs.
- `lily compile` is the **model build step**: JSON -> `.lily` binary (bincode + magic),
  compiled into an Aho-Corasick automaton + SymSpell 1-delete typo index + inverted
  keyword/phrase indexes. Same role as ONNX/TF-lite: frozen, versioned, portable artifact.
- `Engine::respond()` is **inference**: normalize -> retrieve (automaton) -> score
  (priority + margin) -> calibrated confidence -> answer (template interpolate) or
  **abstain** (below threshold 0.35). Deterministic, 2-20 us.
- `finetune.py` is a **training loop**: escalation logs -> cluster missed queries ->
  LLM proposes rule patches -> shape validation -> eval gate (fix the miss, zero
  regression) -> commit. Gradient descent replaced by hill-climbing over rule patches.
- `LearningCascade` is **online learning**: every LLM escalation can be frozen into a
  rule, so repeated questions permanently stop costing LLM calls.

So "model as code" is exactly right: the conversation policy lives in a repo, builds
in CI, diffs in review, deploys as an artifact, evals gate every change. The LLM's
role is authoring (training-time), never serving (inference-time).

## 2. Measured performance (from BENCHMARK.md, their machine)

1. Clean 50-rule domain pack: accuracy 1.000, OOD false-positive 0.0,
   latency p50 2 us / p99 26 us, startup 2 ms.
2. 4,880-rule converted pack: p50 20 us, p99 347 us, startup 200 ms, 55 MB RSS,
   16,467 QPS on ONE core.
3. 1k pack: 89k QPS single core. Clean pack: 384k QPS single core.
4. Adversarial gibberish probe: 17 us (down from 4.4 ms — the phase 3.6 rewrite).
5. PyBot baseline (Python-source rule bot, same knowledge): 327 ms p50, 163 MB RSS.
   SpiderLily is ~16,000x faster per turn and 8x lighter.
6. Eval false-positive rate 0.0 on all tested packs — abstention works: it does not
   guess. (This is the property that makes tier-0 safe.)

## 3. Market context (searches done 16 Dec, Zai)

1. LLM model cascade is an established production pattern (genaipatterns.dev, MLflow,
   OpenReview "Routing and Cascading", TrueFoundry): cheap tier first, escalate on
   confidence gate. SpiderLily is the extreme-left tier of that cascade — cheaper than
   any model because it is not a model at serving time.
2. Semantic caching cuts LLM cost 30-70% (GPTCache, Redis, academic results to 68.8%).
   But a vector cache is a blob: not auditable, not diffable, similarity-threshold
   false positives. SpiderLily's learning cascade is "cache that compiles": the LLM
   answer becomes an inspectable rule with an id, a domain, and an eval case.
3. Support economics: human ticket $6-13.50, LLM-handled $0.50-2.00 (Gartner/IBM via
   fin.ai), deterministic tier ~$0.000002. AI agents vs chatbots write-ups all agree:
   deterministic logic for the routine fraction, LLM only for the long tail.
4. Voice latency budget: human turn-taking gap 200-300 ms; voice agents target
   <500-800 ms end-to-end (Twilio, Hamming, Soniox). A 20 us tier consumes none of
   that budget; every LLM turn spends 300-2000 ms of it.
5. Rasa lineage: intent classification + slot filling + business logic is a proven
   category (LivePerson runs Rasa in production), but Rasa is a Python framework with
   ms-scale NLU and model training data requirements. SpiderLily is the same category
   with a compiled-artifact delivery model and no training data — rules authored
   directly (or by LLM patch proposals).

## 4. Use cases where it fits (ranked)

1. **Voice/phone tier-0 (IVR, voice agents).** The 200-300 ms turn gap makes every
   LLM call a UX liability. Scripted intents (order status, store hours, balance,
   reset) answered in microseconds locally; only genuine long-tail escalates.
   Pack loads in 2-200 ms and runs in 20-55 MB -> embeddable in the voice gateway
   itself, even on edge hardware.
2. **High-volume tier-1 text support with a cost-decay curve.** Deploy as front door:
   deterministic hit = free answer; abstain -> LLM; LearningCascade converts the LLM
   answer into a rule. Unlike a plain cache, hit rate GROWS over time and each hit is
   auditable + eval-gated. Economics: if 60-80% of traffic is repeated intents, the
   LLM bill decays toward the genuine long tail.
3. **Deterministic tool-call dispatch for agents.** The tool_call feature emits
   interpolated arguments from extracted slots (order_id etc.) with a deterministic
   id — an agent's intent->API mapping that never needs an LLM call and never
   hallucinates a tool name. Guards the agent: safety-band rules answer outright and
   never escalate.
4. **Regulated / auditable domains.** Every answer traces to a rule id + versioned
   pack + eval case. Compliance asks "why did the bot say that" -> the answer is a
   git diff, not a prompt. Banking, insurance, healthcare scripted flows, HR policy.
5. **Edge / offline / privacy.** No network at inference, 20 MB RSS, binary pack.
   Kiosks, on-prem, air-gapped support desks.
6. **Eval/benchmark harness for conversation policies.** `--eval` jsonl suites +
   false-positive + abstention metrics make the whole policy testable like code.

## 5. Honest gaps / risks

1. **Authoring is the bottleneck.** Converted legacy packs score 0.28-0.364 accuracy;
   the hand-written clean pack scores 1.000. Recall depends on trigger coverage;
   paraphrase gaps just abstain (safe, but the LLM keeps paying until learned).
2. **English/ASCII-centric normalizer.** strip_accents + ascii-alphabetic typo gates,
   English contractions/slang table. Indic-language deployments need normalizer work
   before any of the above applies there.
3. **No embeddings.** Keyword/phrase/regex matching means novel phrasings miss.
   Mitigation is the learning loop + avoid-lists, not semantic generalization.
4. **Serving scale story thin.** QPS numbers are in-process single-core; the axum
   server is real but unbenchmark multi-tenant at load; `cloud.rs` is a thin pack host.
5. **v0.1.1, bus factor ~1.** Recent heavy commit velocity (tool calling, TUI, finetune)
   — moving target, unstable pack schema beyond version 1 lock.

## 6. Recommended deployment patterns (how to actually use it)

1. **Front-door triage**: spiderlily server in front of any LLM API. `/v1/respond`
   locally first; escalate path = existing OpenAI-compatible endpoint. Zero app rewrite.
2. **Cost-decay cache**: enable LearningCascade; weekly, run finetune offline on
   escalation logs with the zero-regression gate; redeploy pack. Measure: escalation
   rate per 1k turns, should decay week over week.
3. **Policy-as-code CI**: packs in git; `lily compile` + `--eval` gates in CI; pack
   rollout = artifact release; every production answer carries rule_id for tracing.
4. **Agent tool-routing**: rules whose trigger = tool intent, tool_call spec = API
   mapping; LLM handles only out-of-domain turns.
5. **NOT for**: open-domain chat, paraphrase-heavy or multilingual (yet) frontends,
   anything needing generative diversity in replies.

## Sources
- Repo: BENCHMARK.md, EXPLORATION_NOTES.md, docs/RUNNING.md (all local, verified by run)
- Searches (Zai, 6 queries, 16 Dec): genaipatterns.dev cascade pattern; MLflow LLM
  routing; OpenReview 2602.09902; fin.ai support cost benchmarks; techsee deterministic
  vs probabilistic; Twilio/Hamming/Soniox voice latency budgets; GPTCache paper +
  spheron/premai semantic-cache cost data; DoorDash 98% cost-cut post; Rasa docs +
  LivePerson intent manager; arxiv Intent-Aware Caching 2611.09715.
