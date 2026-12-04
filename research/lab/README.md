# Prediction lab (archived)

The October 2026 walk-forward lab for Pacer's rate-limit forecasts: one frozen
snapshot of the store, one case table, one prediction format, one scorer, and
every candidate judged on the same cases. The contract is in
[`lab.py`](lab.py); what it found, where it came from and what shipped is in
[`../ARCHIVE.md`](../ARCHIVE.md#prediction-lab-researchlab).

| Folder or file | What |
|---|---|
| `build_cases.py`, `build_tokens.py` | freeze the snapshot (`data/`, gitignored) from a clone of the live store |
| `lab.py`, `score.py` | the case table, the no-peeking history, the scorer |
| `baselines.py` | the shipping models and rule replayed through `../harness` (`--live`: from the live meter) |
| [`foundation/`](foundation/README.md) | zero-shot time-series models, one uv project per family |
| [`ml/`](ml/README.md) | walk-forward machine-learning forecasters |
| [`tokens/`](tokens/FINDINGS.md) | what moves the meter, and the spend-based forecasters |
| [`afm/`](afm/README.md) | Apple Foundation Models as forecaster and router |
| `layer2/`, `layer3/` | combiners and pickers |
| `report_*.py` | the benchmark pages (`reports/`, gitignored) |
| [`helper/`](helper/README.md) | the server that fed lab forecasters to a dev build; that build's client is not on main |

```sh
cd research/lab
uv run build_cases.py && uv run build_tokens.py   # reads today's store, read only
uv run baselines.py                               # then any candidate writes preds/
uv run score.py
```

No data is in git. A re-run reads today's store, so it will not reproduce the
October numbers.
