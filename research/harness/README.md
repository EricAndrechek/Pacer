# Pacer prediction replay harness

Python (uv) port of the rate-limit prediction pipeline, replayed **walk-forward**
over the real store: every prediction is made with only the data that existed
at prediction time, then scored against what actually happened. This is where
model/parameter changes earn their way into the app.

**What it replays.** The engine of Pacer 0.9, which was in Swift and is gone
from the tree: its last state is the tag `v0.9.23`
(`PacerCore/Sources/PacerCore/Forecast/`), and the Swift names below are from
there. Pacer 1.0 has no forecasts until they are written in Rust, and it keeps
its history in another store. So the harness reads the store of a 0.9
(`--store <copy>`, or the one that 1.0 leaves where it was until a person frees
its space).

```
uv run pacer_replay.py            # score the shipping configuration (fixed 5h/7d)
uv run pacer_replay.py --conformal-mode cuts   # calibration experiments
uv run pacer_replay.py --source usagelimit      # scoped per-model windows (ZUSAGELIMITSAMPLE)
uv run pacer_replay.py --source usagelimit --identity "weekly_scoped|Fable|"
uv run sweep.py                   # grid-sweep the EngineParams knobs
uv run sweep.py --full --json     # bigger grid, machine-readable
uv run sweep.py --selection        # rate-limit selection knobs (#305), harness-only until adopted
uv run selection_strategies.py    # rules vs a rule-picker vs combining models (~25 s)
uv run gap_rules.py               # the reading-gap grading rule (#424), on and off, same cases
```

`baselines.json` has the scores of the last engine that shipped, which a new
one has to beat. `fixtures/rl_displayed_parity.json` (from
`pacer_replay.py --emit-parity-fixture`) has invented cycles and the scores both
engines gave them: a port to another language can be held to it.

The store (`pacer.sqlite` in the app group) is cloned (APFS `cp -c`, else
copied) to a temp dir, opened read-only, and the copy is removed when the run
exits — the live app is never touched. A full-history replay takes ~1s,
which is why the sweep is a plain deterministic grid: no need for random
search, and every run is reproducible.

## Scores

| metric | meaning | healthy |
|---|---|---|
| `medianAbsErrorPP` | end-at-reset point error (pp) | lower |
| `coverage80` | how often truth landed inside the stated 80% band | ≈ 0.80 |
| `meanPinball` | q10/q90 quantile quality | lower |
| `brier` | "hits the limit before reset" probability quality | lower |
| `bandStatedShare` | how often the residual gate allowed a band at all | context |

`coverage80` is the one to watch: > 0.9 means the bands are wastefully wide
(the old "5 min–32 hr" failure mode), < 0.7 means they're overconfident.

## Adoption protocol (the hysteresis)

`sweep.py` recommends a parameter change **only** when the candidate beats the
shipping baseline in ≥ 3 of 4 contiguous time folds, improves the overall
median by ≥ 5%, and keeps coverage inside [0.70, 0.92]. A "no recommendation"
result is the hysteresis working — noise doesn't move parameters.

Winners land in the engine as a reviewed code change. The `Params` dataclass
here mirrors `EngineParams` of 0.9 exactly, including the canonical string and
FNV version tag, so the tag the sweep prints is the one that 0.9 recorded with
its predictions (`PredictionSnapshot.paramsVersion`).

## Reading gaps

A gap is two consecutive polls more than 30 minutes apart (`ReadingCoverage.maxGap`).
`GapRules` holds the grading rule the app applies, as its default: no grade at a cut
whose last reading is more than 30 minutes before it (#424). `censor` (no truth on a
cycle whose readings stopped before its reset) is what #424 first asked for; it measured
worse and is off. `EVAL_CLEAN` scores only the cases the readings show, whatever the
rules, so a comparison with a rule off scores the same cases. `gap_rules.py` prints the
comparison.

## What it does / doesn't replay

Replayed **per account**, each on its own record and activity prior, the way the
app fits them since #303 (a rate-limit window belongs to one account; pooling
them was the all-accounts engine's bug): cycle segmentation, all seven burn-trajectory models, record-driven
selection (one floor for every model), live-value anchoring, stratified additive conformal bands with the
gated quantiles. Not replayed (yet): the EOD/month cost surfaces and their
pool selection — extend `Params` + `replay_window` when those knobs need
sweeping.
