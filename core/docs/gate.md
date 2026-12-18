# The gate: when `pacer` says stop

What today's Swift command line (`PacerCore/Sources/PacerPace/`) does, so the
Rust core can do the same (#691). It describes; it does not improve. Doubts are
questions at the end. Every rule has an id, and at least one vector in
`core/testdata/gate/`, whose expected answers the Swift code wrote.

Each rule is marked **now** (needed on headless Linux), **stage 4** (waits for
forecasts or the live estimate; until then the core says it runs without them)
or **Mac**. **Q** points at a question.

## The commands

| | 0 | 10 | 20 | 2 | 3 | 4 | 1 |
|---|---|---|---|---|---|---|---|
| `gate` | go | pause | | no Pacer, or no windows | | Pacer refused | bad argument |
| `status` | go | pause | | | unknown or stale | | bad argument |
| `wait` | room: resume | | reset too far off: stop | no Pacer | | Pacer refused | bad argument |
| `wait --until-pause` | no pause in `--max-wait` | the pause | | no Pacer | | Pacer refused | bad argument |
| `report`, `accounts`, `json`, `safecap` | printed | | | no Pacer, or no windows | | Pacer refused | bad argument |

`gate` reads the windows once and records a verdict. `status` reads the
verdict, for a hundred subagents at the price of one read. `wait` sleeps
through a pause. `report`, `accounts` and `json` answer the user's questions,
and `safecap` prints each binding window's limit.

Arguments (and their environment variables): `--model NAME|auto|all`
(`PACE_MODEL`), `--account ID|all` (`PACE_ACCOUNT`), `--window TEXT`,
`--cap N|safe`, `--margin N` (`PACE_MARGIN`), `--eta 90m|2h|45s|N`,
`--max-age S` (900), `--retries N` (3, `PACE_RETRIES`), `--state FILE`
(`PACE_STATE`, `PACE_RUN`), `--pacing gate|informed` (`PACER_PACING`); for
`status` `--no-refresh`; for `wait` `--interval S` (15, at least 5),
`--max-wait S` (21600), `--switch-grace S` (600), `--resume-headroom N|auto`
(`PACE_RESUME_HEADROOM`), `--until-pause`, `--through-next-pause`.

Scripts and agents match exit codes first, then these words at the start of
stdout: `pace: GO`, `pace: PAUSE`, `pace: no Pacer`; from `status`, `go`,
`paused:`, `unknown`, `stale:`; from `wait`, `Resume.` and `Checkpoint and
stop` at the end of its line. They also read `goUntil`, `status` and `switch`
in the state file. The vectors hold every line whole; keep them all.

## The rules

### Whose windows, and which

| | Rule | |
|---|---|---|
| W1 | The login is the first of: `--account` (a unique prefix will do), the login the session bills (`CLAUDE_CODE_SESSION_ID`), the login of the profile in `CLAUDE_CONFIG_DIR`, the active login, the only login. With several logins and none of these, all of them are judged. When the session is not identified and there are several logins, the line says whose windows it used. | now, Q3, Q7 |
| W2 | A session that was running when the login changed by hand may still bill the old one. It is judged on both, and the fuller decides. | now |
| W3 | Account-wide windows bind every model. A per-model window binds a model whose name contains, or is contained in, its own, ignoring case and punctuation. No model, or `all`: everything binds. | now |
| W4 | `auto` is the default in a session: the model it runs. Several in flight: only account-wide windows bind, and the line says so. Not seen yet: everything binds. | now |
| W5 | `--window` keeps the windows whose label or id contains the text. None: exit 1, so a typo is never a free pass. | now, Q6 |
| W6 | Windows are data, never a fixed set. No five-hour window, an unknown kind, no reset time: all are judged alike. A window with no reading is not judged. | now |
| W7 | A window whose reset is due is skipped. | now |

### The limit and the burn

| | Rule | |
|---|---|---|
| B1 | Burn is points per hour over the readings of the last 30 minutes, first to last, when they climb 2 points or more over at least 5 minutes. None when the newest is over 30 minutes old. | now |
| B2 | With a smaller climb it is measured between whole-point ticks, back to a tenth of the window (16.8 hours for a week), and is never more than one point over the time since the last tick. No tick at all is a burn of 0, which is not the same as none. | now |
| B3 | Separately, the 10 minutes up to the newest reading, when that is at most 10 minutes old and they climb 2 points over at least 5. | now |
| B4 | Only readings of one cycle count, with no gap over 30 minutes. A fall is a reset. Reset times that differ by less than half the window are the same cycle; the server's jitter. | now |
| L1 | With no burn known, the limit is 98%. | now |
| L2 | The gate takes the faster of B1/B2 and B3. A surge lowers the limit at once; a lull does not raise it. | now |
| L3 | The limit is 100 less the points the burn can add before anyone looks again: burn × (age of the reading + 300 s). Rounded up, at least 1. An unknown age counts as 300 s. | now, Q4 |
| L4 | `--margin N` takes N off. `--cap N` replaces the limit; with both, the lower counts. | now, Q5 |
| L5 | With a live estimate on a reading at most 900 s old, its whole points are judged instead, and the points kept are its error: 1 under 20%/h, 2 under 60, then 4 minutes of burn, at least 3. One more when the rates are not the login's own (and from 60%/h never fewer than L3 keeps). Beyond 60 s of age, the climb since. | stage 4 |
| L6 | With no B1/B2, the forecast's slope stands in for it. | stage 4 |

### The verdict

| | Rule | |
|---|---|---|
| V1 | PAUSE when any binding window is at or over its limit. | now |
| V2 | The pause names the window that resets soonest; no reset time counts as last, and a tie goes to the first listed. | now, Q1 |
| V3 | A GO ends when the first binding window would reach its limit at its burn, unless it resets before that: at least 60 s, at most `--max-age`. The line gives the time when it is sooner than `--max-age`. | now |
| V4 | `--eta D` also pauses when a window is forecast to fill within D, ends a GO at that point, and ends the pause when the forecast clears. | stage 4 |
| P1 | In a session no percentages are printed, only go, pause and what to do (agents planned with the numbers). `--pacing`, then `PACER_PACING`, then the session's mode file, then that default. An unusable setting warns on stderr and is skipped. | now |

### The state file

| | Rule | |
|---|---|---|
| S1 | One file per session under `~/.claude/pace/`: `state-<PACE_RUN>.json`, else `state-session-<first 8 of the session id>.json`, else `state.json`. `--state` and `PACE_STATE` name one outright. So one session's pause is not another's. | now |
| S2 | It holds the latest verdict whole, and one per model (and `--account`) under `verdicts`. `status` answers from the named model's, or with no model from the latest. | now |
| S3 | `status` gates again, by the verdict's own settings, when it is missing, older than `--max-age`, a GO at or past `goUntil`, or a pause whose reset has come. | now, Q2 |
| S4 | `status` refuses (3) a verdict for another model, `--margin` or `--account`. Model names are compared as text. | now, Q8 |
| S5 | One reader gates again: it holds an exclusive `flock` on `<file>.lock`, and the others look every 0.1 s for 3 s, then answer 3. A `gate` waits up to 1 s for the lock and then writes anyway. The kernel frees the lock with its process. | now |
| S6 | `--no-refresh` only ever reads the file. | now |
| S7 | One key to a line, written to a temporary file and renamed. Missing keys are tolerated: an older file has no `goUntil` or `verdicts`. Verdicts over 7 days old are dropped, and so are other sessions' files. | now, Q2 |

### Waiting

| | Rule | |
|---|---|---|
| T1 | A bare `wait` judges by the settings of the gate before it; its own arguments win. | now |
| T2 | It holds the gate's pause at the gate's limit. A limit that rises because everyone stopped is not room. | now |
| T3 | The pause ends when the reset is due, when a reading belongs to another cycle (B4), or when usage is under that limit. A window missing from a reading holds. Room at the first look: exit 0, nothing printed. | now |
| T4 | If another window is full by then, it waits for that one in turn. | now |
| T5 | A reset further off than `--max-wait`: exit 20 at once. | now |
| T6 | Pacer unreadable at the first look: 2 or 4. Later it holds for `--max-age`, then 2 (or 4); a refused token is 4 at once. | now, Q9 |
| T7 | `--through-next-pause` is silent until a pause, then waits it out. | now |
| T8 | `--until-pause` is silent until a pause, records it and exits 10. Several sessions on one login need nothing else: the level and the burn are the login's, so they include everyone, and each session's own watch sees the same reading. | now |

### The login changes

| | Rule | |
|---|---|---|
| A1 | A wait looks up the session's login at every look. On a new login it judges that one: room ends the pause, a full window becomes the pause. `--account` stays put. | now |
| A2 | Room after a switch means more than under the limit: the paused window must be below it by 20 minutes of the higher of the two logins' burns, at least 5 points (`--resume-headroom`). A login without that window has room. | now, Q10 |
| A3 | Pacer's windows can lag the login by a few seconds. A `gate` looks again every 0.5 s for 5 s, then gives a GO of one minute and says so; a `wait` judges nothing until they agree, for at most `--switch-grace`. Only for a login that changed in the last 60 s (in a `wait`, `--switch-grace`). | now |
| A4 | A verdict made on a login that is no longer the default one is stale, unless it was for `--account`. | now |
| A5 | A pause says what a switch would do. With no switcher running: `possible` when another login has room by A2, else `none`. | now |
| R1 | A switcher says it is running by a heartbeat in `~/.claude/pace/rotation.json` (`PACE_ROTATION`). With a target other than this login, a switch is `expected`, and a wait holds `--switch-grace` for it whatever the reset. | now |
| R2 | Holding, with `nextRoomAt` before this login's reset: `later`. A wait holds until 10 minutes past it, at most 7 days. | now |
| R3 | A heartbeat over 180 s old, or 180 s or more ahead, or unreadable, is no switcher. A wait tolerates 3 minutes of that before it lets go. | now |

### No signal, and the rest

| | Rule | |
|---|---|---|
| E1 | No answer, or no windows yet, is exit 2: no signal, not no budget. Work goes on ungated. Three tries, 1 s and 2 s apart. | now |
| E2 | An answer that is a refusal is exit 4, on stderr, not retried. The verdict on file becomes `unknown`. | now, Q11 |
| E3 | A bad argument is exit 1, on stderr, and writes nothing. | now |
| O1 | `report`: a row per window. `json`: the same for scripts. | now; estimates stage 4 |
| O2 | Other logins count as `with room` (by A2), `near` or `spent`, on account-wide windows only; with a switcher, room is among its targets. | now |
| O3 | `accounts` lists every login with its plan, its sessions and its windows. | now |

Only on the Mac: finding Pacer through its local API or its store (the core has
its own store), the App Group file that says the login changed (the core needs
its own way to know, A3 and A4), and the run log for telemetry.

## The vectors

`burn.json` goes from readings to B1–B4: `readings` are `[seconds ago, percent,
seconds to its reset]`. Every other file runs command lines:

- The clock starts at 2026-01-14 09:00:00 UTC, and the local zone is UTC. Times
  are seconds. `at` counts from the start; a time inside `world` counts from
  when that part of the world was set, and moves with the clock.
- `world` is what Pacer knows: `logins`, `readings` per login and window (with
  the burns already measured), the `session`, the `default_login` and when it
  changed, the `switcher`. `changes` replace parts of it at a time, also in the
  middle of a wait. `pacer` is `off`, `no windows` or an HTTP status.
- `steps` run in turn on one state folder. `expect` has the exit code, the
  lines of stdout (`out`) and stderr (`err`), how long it `took`, how often a
  `status` had to read the windows (`reads`), and the latest `verdict` on file.
- `needs` names what the Linux core does not have yet (`live`, `forecast`).
  `doubt` names a question below; the vector shows what happens today.
- `~` is the home folder.

After a change to the Swift rules, `PACER_GATE_VECTORS=write make test
FILTER=GateVectorTests` writes every `expect` again; without it the same suite
fails on any difference.

## Questions

The Swift code does these today, and the vectors hold them. Each looks like a
mistake, or at least worth a decision before it is copied.

- **Q1** With the five hours and the week both full, the pause names the five
  hours, and tells an agent "it resumes then". It does not: the wait moves on to
  the week and exits 20. Naming the one that resets last would be true.
- **Q2** Some verdicts never go stale. One whose time cannot be read stands for
  good; one from the future (the clock was set back) stands until that time
  comes; and after one failed gate `status` answers `unknown` for 15 minutes
  though Pacer is back.
- **Q3** `--account all` judges only the active login. The help and the skill say
  every login, which is what `PACE_ACCOUNT=all` does.
- **Q4** The limit has no floor. A jump of many points between two readings can
  put it under zero, and an empty window pauses.
- **Q5** A reading of 57 passes `--cap 57`, as do 29 and 58: percentages travel as
  ratios, and 0.57 × 100 is a hair under 57. `--cap high` is taken as 0 and
  always pauses, where a bad `--margin` is refused.
- **Q6** `--window fable --model opus` finds a window that does not bind, so it
  judges nothing and always says go, with an empty summary.
- **Q7** In a `CLAUDE_CONFIG_DIR` whose login Pacer does not know, all logins are
  judged; the skill says the active one. In one it does know, the line still
  calls the numbers "the active login's".
- **Q8** `status` compares models as text, so `claude-opus-5-5` is refused a
  verdict for `opus`, where the windows would match. `status --model all`
  accepts a verdict for any one model. `--cap` on `status` is ignored.
- **Q9** A wait that cannot read Pacer for 15 minutes ends with 2, "proceed", in
  the middle of a pause at 99%. It counts looks, not time, so it takes longer.
- **Q10** On a switch, exactly five points under the limit is room. Once a wait
  holds for more room, it takes six.
- **Q11** One HTTP 500 ends a first look with 4, where no answer at all gets three
  tries. `accounts` then says there are none, and exits 0.
- **Q12** Nothing is too old to judge. A reading from five hours ago, with no
  burn left to measure, is held against 98% and the GO does not say so. On a
  Linux box where readings come only from sessions that run, this is common.
- **Q13** For a reset days away the gate says stop; `status` then says "wait for
  the reset".

Two more without a vector, about the Linux core itself: the 300 s in L3 is how
long the Mac's poller may wait, longer than readings pushed by a running session
need; and L1's 98% is all that stands when the first readings of a fast climb
are under 5 minutes apart.
