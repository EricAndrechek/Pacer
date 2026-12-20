# Research archive

What Pacer's forecasting research left behind, where each piece lives now, and
how to get it back. Nothing here ships in the app; what shipped is linked.

**"Ships" below means Pacer 0.9.** Its engine was in Swift; the last state is
the tag `v0.9.23`. Pacer 1.0 has no forecasts until they are written in Rust,
and this folder is what they will be written from.

**The rule (owner, 2026-12-04).** Everything worth keeping lives in `main`:

- **Public-safe material is committed:** code, configs, the models agents
  wrote, findings, aggregate error metrics (percentage points, skill scores).
  Never usage series, account or org ids, e-mails, names, home paths, or
  spend in dollars.
- **Private data lives in the main checkout, gitignored, under
  `research/private/`:** real usage snapshots, the pseudonymization salt,
  store copies, agent transcripts. It never leaves this Mac and is never
  copied into worktrees: `.worktreeinclude` must not list it.
- **Everything is indexed here.** A new research round adds a section.

`research/private/` carries its own `.gitignore` (`*`) as well as the root
entry, so nothing in it can be staged even from an old checkout. It is not
backed up by git: `git clean -x` (or `-X`) in the main checkout deletes it.

## Index

| Item | When | Public, in git | Status | Private data (`research/private/`) |
|---|---|---|---|---|
| [Replay harness](harness/README.md) | Oct 2026 onward | `research/harness/` | for sweeps; the weekly check was retired 2026-12-04 | none: reads a clone of 0.9's store |
| [Prediction lab](#prediction-lab-researchlab) | 20–24 Oct 2026 | `research/lab/` | parked; its findings shipped through the live meter and the arena | none kept (snapshot dropped); branch history in `git-bundles/` |
| [Forecast arena, rounds 1 and 1b](#forecast-arena-researcharena) | 24–26 Oct 2026 | `research/arena/` | contenders shipped on-device (#356); prospective re-run open | `pacer-arena/` (937 MB) |
| [Agent fleet, generations 1 and 2](#agent-fleet-generations-1-and-2) | 24–26 Oct 2026 | `research/arena/models/g1-*`, `g2-*`, `research/arena/fleet/generations/` | models imported and scored | `arena-fleet/` (193 MB) |
| [Store backup](#store-backup) | 23 Oct 2026 | none | reference copy | `store-backups/` (1.1 GB) |
| [Allowance per point](allowance/FINDINGS.md) | 4 Dec 2026 | `research/allowance/` | phase 1 done (#227); a silent detector proposed | `allowance/` (per-day data, charts, dollar figures) |
| [Price history](price-history/REPORT.md) | Oct 2026 | `research/price-history/` | shipped with the price ledger (#319) | none |

## Prediction lab (`research/lab/`)

**What.** A walk-forward lab for the rate-limit forecasts: one frozen snapshot
of the store, one case table (each completed 5-hour or weekly cycle seen at
cuts 20 % … 90 % of the way through), one prediction format, one scorer
(`lab.py`, `score.py`). Every candidate was scored on the same 4,205 cases
(3,929 five-hour, 276 weekly), against the engine's shipping rule replayed
through the harness's ports (`baselines.py`):

- `foundation/`: zero-shot time-series models (Timestral 5M–209M, Chronos-2
  and Chronos-Bolt, TimesFM 2.5, Moirai 2, TiRex, Toto) on issue #271's
  cumulative-burn formulation, one uv project per family. The Moirai and Toto
  environments pin old PyTorch / Lightning releases with published
  vulnerabilities, and the root, Chronos, TimesFM and TiRex environments carry a
  `filelock` with 25 advisories (2026-12-04), so all six environments'
  (`foundation/`, `chronos/`, `timesfm/`, `tirex/`, `moirai/`, `toto/`)
  `pyproject.toml` and `uv.lock` are kept as
  `*.frozen`: an exact record of what was run, which GitHub's dependency graph
  (and Dependabot) does not treat as a live dependency. To re-run one, copy the
  directory somewhere private, drop the `.frozen` suffixes and `uv sync`;
  nothing in Pacer installs or imports them;
- `ml/`: LightGBM, linear quantile regression and kNN analogs, retrained
  walk-forward, with conformal `-cal` twins (`ml/leaderboard.txt`);
- `tokens/`: what moves the meter (`tokens/FINDINGS.md`), and forecasters that
  convert spend since the last reading into meter points (`tok-*`, `tokc-*`,
  `tokm-*`), plus a replay of the live meter on real readings;
- `afm/`: Apple's on-device Foundation Models as a forecaster and as a router;
- `layer2/`, `layer3/`: combiners, pickers and a picker of pickers;
- `report_*.py`: the benchmark pages (summary and layered details);
- `helper/`: a local server that fed Python forecasters to a dev build as
  extra engine models.

**When and where it came from.** Branch `exp/prediction-lab` (tip `e45b7a91`,
20–21 Oct 2026; its app commits were superseded by what merged in #311), then
branch `research/live-meter-forecasts` (tip `a2e42057`, 24 Oct 2026), which
brought the lab onto main (`1060e5aa`) and added the `tokm-*` forecasters
(`7913659b`) and Pacer's own pricing plus a live-meter baseline (`a2e42057`).
This folder is `a2e42057`'s `research/lab/` unchanged, and the harness gained
that branch's `Partial.live_used` (default `None`: every existing replay is
unchanged) so `baselines.py --live` runs.

**Findings** (median error at reset in pp on 5-hour windows, mean on weekly;
shipping rule 3.56 / 8.18 at the time):

- Spend explains the meter: hourly out-of-sample R² 0.96–0.98, with a
  points-per-dollar factor that drifts about ±30 % over months
  (`tokens/FINDINGS.md`). This became the live meter (#316, #318, shipped in
  #348).
- Spend-based forecasters were the best single candidates: `tokc-decay-30m`
  2.87 (4/4 folds), `tokm-decay-30m` 2.75; weekly `tokc-rate-1d-cal` 7.59.
  The arena's spend-decay family continues them, and it ships (#356).
- Zero-shot foundation models: Timestral 28M with 6 h of context 2.90 on
  5-hour windows; size barely mattered; nothing beat the rule weekly (#271,
  closed). Timestral ships through the arena (#356).
- Machine learning: 5-hour 3.51 vs 3.56 (noise); weekly 6.27, but on 2 of 4
  folds and best of about 170 tries, so fragile. Not shipped.
- Picking: on 5-hour windows the per-account best strategy in hindsight is
  the median of six forecasters (2.77); online pickers converge to it. Weekly
  history (~34 cycles) is too short for a picker.
- Apple Foundation Models: 5–9× worse than the rule as a forecaster, no better
  than a track-record picker as a router. Dropped.
- With the live meter, the rule to beat became `rule-current-live`: 3.51 /
  8.74.

**Regenerate.** `cd research/lab && uv run build_cases.py` freezes `data/` from
the live store (read only, through an APFS clone), `uv run build_tokens.py`
adds the turns, each candidate writes `preds/`, and `uv run score.py` ranks
them. Each sub-folder's README has its own steps. A re-run reads today's
store, so its numbers will differ from the ones above.

**Not on main.** The dev build's side of `helper/` (the app's client in
`PacerCore/Sources/PacerCore/Forecast/Lab/`, `bin/lab-helper.sh` and the
`make lab-helper*` targets that `helper/README.md` mentions) exists only on
`exp/prediction-lab` (`05f249d0`). Both branches are kept as bundles (below).

**Dropped.** The lab snapshots (`data/`, the dirty `data-2026-10-20/` on the
live-meter worktree), `preds/`, `reports/`, the `ml/` feature files and every
venv. They held real usage and were rebuildable from a store. The original
snapshots themselves are not: the nearest store state is the 23 Oct backup.

## Forecast arena (`research/arena/`)

**What, when, how.** Documented in place: [`README.md`](arena/README.md),
[`RESULTS.md`](arena/RESULTS.md), [`docs/history.md`](arena/docs/history.md),
[`RUNBOOK.md`](arena/RUNBOOK.md). Round 1 (#354) and round 1b (#355) ran
24–26 Oct 2026 on the frozen snapshot `frozen-2026-10-24`.

**Status.** The contenders were ported to Swift and ship: every Mac
back-scores them on its own history and picks per meter (#356). Open: score
the frozen models on data that did not exist yet (`--tier prospective`,
RUNBOOK.md).

**Private data: `research/private/pacer-arena/`** is the round's `ARENA_HOME`
(was `~/.local/share/pacer-arena/`), minus its rebuildable caches:

| Path | Size | Holds |
|---|---|---|
| `salt` | 32 B | the pseudonymization salt the snapshots were made with |
| `snapshots/` | 332 MB | `frozen-2026-10-24` (the round's snapshot), `working-2026-10-24`, `synth-default`, `port-fixtures` |
| `visible/` | 16 MB | the agents' train-only copy of `frozen-2026-10-24` |
| `results/` | 584 MB | `arena.duckdb` (every run, episode and score), its copies before two run merges, the per-round databases (`final-gen1`, `final-gen2`, `r1b-5h`, `r1b-7d`, `r1b-5h-calib`, `calib-*`), `forecasts/` (the forecast archive per run id) and `parity/` |
| `reports/` | 5.4 MB | drafts of the results page and their renders |

Use it in place, read-only by preference:
`export ARENA_HOME="$(git rev-parse --show-toplevel)/research/private/pacer-arena"`
from the main checkout, then `uv run arena board` in `research/arena`.

**Dropped:** `envs/` (93 GB: the model environments `arena build` makes and
remakes, given Docker and internet access for the weights) and `cache/`
(11 GB: memoized child forecasts, rebuilt on demand).

## Agent fleet, generations 1 and 2

**What, when.** 18 headless Claude Code agents, 10 in generation 1 (24–25 Oct
2026) and 8 in generation 2 (25–26 Oct), each in a sandboxed clone of the
arena template, wrote 89 models. The launcher is `research/arena/fleet/`, the
sandbox is described in `docs/fleet-verification.md`.

**In git.** The models (`research/arena/models/g1-*`, `g2-*`, via
`arena provenance import`, which leaves out agents' `dev/` and `tools/`
scratch), their attribution (`models/PROVENANCE.toml`), and per generation in
`research/arena/fleet/generations/gen<N>/`: the plan, `agents.toml`,
`SUMMARIES.md`, and `SCORES.md`, the leaderboard scores of earlier models each
agent was handed (identical for every agent of a generation). `SCORES.md`
keeps the meter, account-split and next-cycle-start rows and leaves out
`spend.hourly` (dollars) and `tokens.hourly`, which put a scale on one
person's usage.

**Private data: `research/private/arena-fleet/`** is the fleet root (was
`~/arena-fleet/`) minus its bulk:

| Path | Holds |
|---|---|
| `gen<N>/fleet.json`, `collect.json`, `plan-*` | the launcher's own record: agents, settings hashes, sessions, results, hand-back commits |
| `gen<N>/collect.git` | the bare repo the agents' hand-back commits went to (a nested git repo, so it stays here) |
| `gen<N>/collected/` | the exports `arena provenance import` read |
| `gen<N>/.runs/<agent>/` | each agent session's full stream log |
| `gen<N>/<agent>/` | the agent's working clone: `REPORT.md` (its hand-back notes, with absolute figures), `BRIEF.md`, the unedited `SCORES.md`, `models/` with the scratch the import left out, its own git history and logs |
| `state/` | the eval gate's per-agent budget and call logs |
| `reviews/`, `templates/`, `settings/`, `inbox/`, `bin/` | the review of each handed-back model (with transcripts), the generation templates, per-agent Claude Code settings, the agents' hand-back notes, the `arena-eval` wrappers |
| `selftest*`, `smoke/`, `sbtest/`, `review-dryrun/` | the sandbox's self-test runs and evidence |

Left out as rebuildable: each agent's `.venv`, `.uv-cache`, `.hf-cache`
(weights), `.tmp` and `.arena-home` (its child-forecast cache), generation 1's
stray `venv/`, `state/gen<N>/runner-env` (a venv), `gen<N>/allmodels/`
(symlinks into `collected/`) and the root `cache/` (uv caches).

## Store backup

`research/private/store-backups/2026-10-23-live-meter/` holds `pacer.sqlite`
(1.1 GB, with its `-shm` and empty `-wal`), taken on 23 Oct 2026 for the
live-meter work: the newest of six pre-change backups from 21–23 Oct
(was `~/Library/Application Support/Pacer-backups/`; the other five were
dropped). Real usage: accounts, projects, spend. Read it only through tools
that open a copy, e.g. `uv run pacer_replay.py --store <path>` in
`research/harness`. Never point the app at it: a current Pacer would migrate it
in place.

## Branch bundles

`research/private/git-bundles/` holds `exp-prediction-lab.bundle` (tip
`e45b7a91`) and `research-live-meter-forecasts.bundle` (tip `a2e42057`): each
branch's commits beyond `origin/main` as of 2026-12-04, so the branches can be
deleted. Restore one with
`git fetch research/private/git-bundles/exp-prediction-lab.bundle exp/prediction-lab:exp/prediction-lab`.

## Lesson: what the October rounds cost in disk

About 190 GB of the leftovers were copies of the same few things:

- **Model environments, 93 GB.** `arena build` made one env per (image tag,
  deps, weights) key: 68 non-empty envs of up to 2.9 GB, each with its own
  copy of the Python libraries (`UV_LINK_MODE=copy` in the build container)
  and its own copy of the Hugging Face weights it needed (`/env/hf`). Any
  edit to `kit/` or `arena/` changes the image tag and re-keys every env.
- **Per-agent caches, about 95 GB counted by `du`.** Every agent got its own
  Hugging Face cache (up to 5.7 GB, 13 agents) and venv (0.6–1.2 GB, 18
  agents). These were made as APFS clones, so they shared blocks at first,
  but `du` counts each in full and any rewrite breaks the sharing.

Next time: one shared, read-only weights cache mounted into every container
(with `HF_HUB_OFFLINE=1`) instead of weights inside each env or agent folder;
one env per identical lockfile, keyed on the resolved dependencies alone; a
clone or hardlink link mode wherever the filesystem allows; and a cleanup step
at the end of a round that removes envs no current image uses.
