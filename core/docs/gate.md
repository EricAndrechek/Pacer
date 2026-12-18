# The gate: when `pacer` says stop

What today's Swift command line (`PacerCore/Sources/PacerPace/`) does, so the
Rust core can do the same (#691). It describes and does not improve; doubts are
questions at the end. Every rule has an id and at least one vector in
`core/testdata/gate/`, whose expected answers the Swift code wrote.

A rule is marked **now** (needed on headless Linux) or **stage 4** (waits for
forecasts or the live estimate; until then the core says it runs without them).
**Q** points at a question. What only the Mac needs is listed after the rules.

## The commands

| | 0 | 10 | 20 | 2 | 3 | 4 |
|---|---|---|---|---|---|---|
| `gate` | go | pause | | no Pacer, or no windows | | Pacer refused |
| `status` | go | pause | | | unknown or stale | |
| `wait` | room: resume | | reset too far off: stop | no Pacer, or no windows | | Pacer refused |
| `wait --until-pause` | no pause in `--max-wait` | the pause | | no Pacer, or no windows | | Pacer refused |
| `report`, `accounts`, `json`, `safecap` | printed | | | no Pacer, or no windows | | Pacer refused |

A bad argument is 1 everywhere. `gate` reads the windows once and records a
verdict. `status` reads the verdict: a hundred subagents for the price of one
read. `wait` sleeps through a pause. `report`, `accounts` and `json` answer the
user's questions; `safecap` prints each binding window's limit.

Arguments, with their environment variables: `--model NAME|auto|all`
(`PACE_MODEL`), `--account ID|all` (`PACE_ACCOUNT`), `--window TEXT`,
`--cap N|safe`, `--margin N` (`PACE_MARGIN`), `--eta 90m|2h|45s|N`,
`--max-age S` (900), `--retries N` (3; `PACE_RETRIES`), `--state FILE`
(`PACE_STATE`, `PACE_RUN`), `--pacing gate|informed` (`PACER_PACING`). For
`status`, `--no-refresh`. For `wait`, `--interval S` (15, at least 5),
`--max-wait S` (21600), `--switch-grace S` (600), `--resume-headroom N|auto`
(`PACE_RESUME_HEADROOM`), `--until-pause`, `--through-next-pause`.

Scripts and agents match the exit code first, then words on stdout: `pace: GO`,
`pace: PAUSE`, `pace: no Pacer`; from `status`, a first word of `go`, `paused:`,
`unknown` or `stale:`; from `wait`, `Resume.` or `Checkpoint and stop`. The
vectors hold every line whole.

## The rules

### Whose windows, and which

| | Rule | |
|---|---|---|
| W1 | The login is the first of these: `--account` (a unique prefix will do), the one the session bills (`CLAUDE_CODE_SESSION_ID`), the one signed into `CLAUDE_CONFIG_DIR`, the active one, the only one. Several logins and none of these: all are judged. A GO that had to guess says so. | now, Q3, Q7 |
| W2 | A session already running when the login was changed by hand may still bill the old one. It is judged on both, and the fuller decides. | now |
| W3 | Account-wide windows bind every model. A model's own window binds when either name contains the other, ignoring case and punctuation. With no model, or `all`, everything binds. | now |
| W4 | In a session the default is `auto`: the model it runs. Several in flight: only account-wide windows bind, and the line says so. None seen yet: everything binds. | now |
| W5 | `--window` keeps the windows whose label or id contains the text. None is exit 1: a typo is no free pass. | now, Q6 |
| W6 | Windows are data, not a fixed set: no five hours, an unknown kind and no reset time are all judged alike. A window with no reading is not judged. | now |
| W7 | A window whose reset is due is skipped. | now |

### The burn and the limit

| | Rule | |
|---|---|---|
| B1 | Burn is points per hour from the first to the last reading of the past 30 minutes, if they climb 2 points over at least 5. None when the newest is over 30 minutes old. | now |
| B2 | With a smaller climb it is measured between whole-point ticks, back to a tenth of the window (16.8 hours for a week), and is at most one point over the time since the last tick. No tick is a burn of 0, which is not the same as none. | now |
| B3 | A second rate covers the 10 minutes up to the newest reading, if that is at most 10 minutes old and they climb 2 points over at least 5. | now |
| B4 | Only readings of one cycle count, with no gap over 30 minutes. A fall is a reset. Reset times less than half a window apart are one cycle: the server's jitter. | now |
| L1 | With no burn, the limit is 98%. | now, Q12 |
| L2 | The burn is the faster of B1/B2 and B3: a surge lowers the limit at once, a lull does not raise it. | now |
| L3 | The limit is 100 less what the burn can add before the next reading: burn × (age of this one + 300 s), rounded up, at least 1. An unknown age is 300 s. | now, Q4 |
| L4 | `--margin N` takes N off. `--cap N` replaces the limit. With both, the lower counts. | now, Q5 |
| L5 | A live estimate, on a reading at most 900 s old, is judged instead, in whole points. It keeps its own error: 1 point under 20%/h, 2 under 60, then 4 minutes of burn; 1 more when the rates are not the login's own (and from 60%/h at least L3's margin); and the climb since, past 60 s of age. | stage 4 |
| L6 | With no B1/B2, the forecast's slope stands in. | stage 4 |

### The verdict

| | Rule | |
|---|---|---|
| V1 | PAUSE when any binding window is at or over its limit. | now |
| V2 | The pause names the window that resets soonest. No reset time is last; a tie goes to the first listed. | now, Q1 |
| V3 | A GO ends when the first binding window would reach its limit at its burn, unless it resets before: at least 60 s, at most `--max-age`. | now |
| V4 | `--eta D` also pauses when a window is forecast to fill within D, ends a GO when one would be, and ends that pause when the forecast clears. | stage 4 |
| P1 | In a session no percentages are printed, only go, pause and what to do: agents planned with the numbers. `--pacing` beats `PACER_PACING`, the session's mode file and that default, in this order. An unusable setting warns on stderr and is skipped. | now, Q13 |

### The state file

| | Rule | |
|---|---|---|
| S1 | In `~/.claude/pace/`: `state-<PACE_RUN>.json`, else `state-session-<first 8 of the session id>.json`, else `state.json`. `--state`, then `PACE_STATE`, name one outright. One session's pause is not another's. | now |
| S2 | It holds the latest verdict, and the latest per model (and `--account`) under `verdicts`. `status` answers from the named model's; with no model, from the latest. | now |
| S3 | `status` gates again, by the verdict's own settings, when there is none, it is older than `--max-age`, a GO has reached `goUntil`, or a pause its reset. | now, Q2 |
| S4 | `status` refuses (3) a verdict for another model, `--margin` or `--account`. | now, Q8 |
| S5 | One reader gates again, under an exclusive `flock` on `<file>.lock`. The others look every 0.1 s for 3 s, then answer 3. A `gate` waits 1 s for the lock, then writes anyway. A dead process frees it. | now |
| S6 | `--no-refresh` only reads the file. | now |
| S7 | One key to a line, written beside and renamed. Missing keys are tolerated: older files have no `goUntil` or `verdicts`. After 7 days a verdict is dropped, and so is another session's file. | now, Q2 |

### Waiting

| | Rule | |
|---|---|---|
| T1 | A bare `wait` judges by the settings of the gate before it. Its own arguments win. | now |
| T2 | It holds the gate's pause at the gate's limit. A limit that rises because everyone stopped is not room. | now |
| T3 | The pause ends when the reset is due, when the readings move to another cycle (B4), or when usage falls under that limit. A window missing from the readings holds. Room at the first look is exit 0, nothing printed. | now |
| T4 | If another window is full by then, it waits for that one in turn. | now |
| T5 | A reset further off than `--max-wait` is exit 20, at once. | now |
| T6 | Pacer unreadable at the first look is 2 or 4. Later it holds for `--max-age` first, except for a refused token. | now, Q9 |
| T7 | `--through-next-pause` is silent until a pause, then waits it out. | now |
| T8 | `--until-pause` is silent until a pause, records it and exits 10. This is how several sessions on one login stop together: the level and the burn are the login's, so they include everyone, and every session's watch sees the same reading. | now |

### The login changes

| | Rule | |
|---|---|---|
| A1 | A wait looks up the session's login every time. It judges the new one: room ends the pause, a full window becomes the pause. With `--account` it stays. | now |
| A2 | Room after a switch is more than being under the limit: the window that paused must be below it by 20 minutes of the higher of both logins' burns, at least 5 points (`--resume-headroom`). A login without that window has room. | now, Q10 |
| A3 | Pacer's windows can lag a login that changed in the last 60 s. `gate` looks again every 0.5 s for 5 s, then gives a GO of one minute and says so. `wait` judges nothing until they agree, for at most `--switch-grace`. | now |
| A4 | A verdict from before the default login moved is stale, unless it was for `--account`. | now |
| A5 | A pause records what a switch would do. With no switcher running: `possible` when another login has room, else `none`. | now |
| R1 | A switcher says it runs by a heartbeat, `~/.claude/pace/rotation.json` (`PACE_ROTATION`). If it has a target, a switch is `expected`, and a wait holds `--switch-grace` for it whatever the reset. | now |
| R2 | If it is holding, with a `nextRoomAt` before this login's reset and within 7 days: `later`. A wait holds until 10 minutes past it. | now |
| R3 | A heartbeat over 180 s old, 180 s or more ahead, or unreadable is no switcher. A wait tolerates that for 3 minutes. | now |

### No signal, and the rest

| | Rule | |
|---|---|---|
| E1 | No answer (three tries, 1 s and 2 s apart) or no windows yet is exit 2. No signal is not no budget: work goes on ungated. | now |
| E2 | A refusal is exit 4, on stderr, at once. The verdict on file becomes `unknown`. | now, Q11 |
| E3 | A bad argument is exit 1, on stderr, and writes nothing. | now |
| O1 | `report` prints a row per window; `json` the same for scripts. | now; estimates stage 4 |
| O2 | Other logins are `with room` (A2's points, on every account-wide window), `near` or `spent`. With a switcher, room is among its targets. | now |
| O3 | `accounts` lists every login with its plan, sessions and windows. | now |

Only on the Mac: reaching Pacer through its local API or its store, the App
Group file that says when the login changed (the core needs its own source for
A3 and A4), and the run log for telemetry.

## The vectors

In `burn.json`, `readings` are `[seconds ago, percent, seconds to its reset]`,
and burns are rounded to six places. The other files run command lines:

- The clock starts at 2026-01-14 09:00:00 UTC, and UTC is the local zone. `at`
  is in seconds from the start. A time inside `world` counts from when that part
  was set, and moves with the clock. `~` is the home folder.
- `world` is what Pacer knows: `logins`, `readings` (with their burns), the
  `session`, the `default_login` and its last change, the `switcher`; `pacer` is
  `off`, `no windows` or an HTTP status. `changes` replace parts of it, also in
  the middle of a wait.
- `steps` run in turn on one state folder. `expect` is the exit code, the lines
  of stdout (`out`) and stderr (`err`), the seconds it `took`, how often `status`
  read the windows (`reads`), and the latest `verdict` on file.
- `needs` names what the core lacks before stage 4 (`live`, `forecast`).
  `doubt` names a question: the vector shows what happens today.

After a change to the Swift rules, `PACER_GATE_VECTORS=write make test
FILTER=GateVectorTests` writes every `expect` again. Without the variable the
suite fails on any difference.

## Questions

The Swift code does these today. Each looks like a mistake, or worth a decision
before it is copied.

- **Q1** With the five hours and the week both full, the pause names the five
  hours and tells an agent "it resumes then". It does not: the wait moves on to
  the week and exits 20. Naming the last one to reset would be true.
- **Q2** Some verdicts do not go stale. One with no readable time stands for
  good. One from the future (the clock was set back) stands until that time
  comes. After one failed gate `status` says `unknown` for 15 minutes, though
  Pacer is back.
- **Q3** `--account all` judges only the active login. The help and the skill
  say every login, which is what `PACE_ACCOUNT=all` does.
- **Q4** The limit has no floor. A big jump between two readings can put it
  under zero, and an empty window pauses.
- **Q5** 57% passes `--cap 57`, as do 29 and 58: percentages travel as ratios,
  and 0.57 × 100 is a hair under 57. `--cap high` is taken as 0 and always
  pauses, where a bad `--margin` is refused.
- **Q6** `--window fable --model opus` finds a window that does not bind, judges
  nothing, and always says go.
- **Q7** In a `CLAUDE_CONFIG_DIR` whose login Pacer does not know, every login is
  judged; the skill says the active one. In one it knows, a GO still calls the
  numbers "the active login's".
- **Q8** `status` compares model names as text, so `claude-opus-5-5` is refused
  a verdict for `opus`. `status --model all` accepts any one model's verdict.
  `status --cap` is ignored.
- **Q9** A wait that cannot read Pacer for 15 minutes exits 2, "proceed", in the
  middle of a pause at 99%.
- **Q10** At the switch, exactly five points is room. Once a wait holds for more
  room, it takes six.
- **Q11** An HTTP 500 gets no second try, where silence gets three. `accounts`
  then says there are none, and exits 0.
- **Q12** No reading is too old to judge. One from five hours ago has no burn, is
  held against 98%, and the GO does not say how old it is. Where readings come
  only from sessions that run, as on Linux, this will be common.
- **Q13** For a reset days away the gate says stop, and `status` then says "wait
  for the reset".
- **Q14** (no vector) The 300 s in L3 is the Mac poller's slowest pace. A running
  session pushes readings faster, so on Linux it may stop earlier than needed.
