# Changelog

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
