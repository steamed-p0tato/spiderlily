# Changelog

## 0.3.0 — 2026-12-17

- feat(frontdoor): `spiderlily-server frontdoor` — one command: create tenant,
  deploy a pack, serve an OpenAI-compatible tier-0 (hit = free local answer,
  miss = forwarded + logged).
- feat(server): GET /v1/report — the repeatable share of a tenant's escalation
  log (report.rs, engine-side truth).
- feat(py): `spiderlily.report` — the money view (savings, decay projection,
  SVG) as a CLI: `python -m spiderlily.report --url --key --svg`.
- feat: examples/support-starter-pack.json — the benchmarked 11-category pack.
- FRONTDOOR.md — product quickstart.

## 0.2.0 — 2026-12-17

- ci: GitHub Actions on every PR — cargo test + clippy (-D warnings) and the
  full python suite (maturin build + pytest), rust and python jobs.
- feat(audit): `lily-audit` CLI (`tools/lily-audit/`) — reads an escalation log
  (JSONL, `query`/`input` keys), reports the repeatable share of traffic and
  projected monthly savings, renders the bill-decay curve as a plain SVG.
  stdlib-only; reuses `spiderlily.finetune` clustering.
- feat(shadow): `LearningCascade(shadow=True)` — the efficacy gate. Learned
  rules park in a shadow table and are served only after `promote(min_agree)`
  proves them on repeated live traffic (`shadow_stats()` for the table).
  Default behavior unchanged.
- fix(server): escalation log appends are flushed before the response returns
  (a buffered tokio File write could silently lose the last line).
