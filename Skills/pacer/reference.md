# Pacer reference — what every number means

The detail behind SKILL.md: what `report`, `accounts` and `sessions` print,
how the gate decides, and every flag. **None of it is for planning** unless
informed pacing is on ([planning.md](planning.md)); it is for answering the
user's questions about usage, and for debugging a verdict.

## `report`: every window, and the other logins

```
$ pacer report
5h         15.6% est · read 15% 1m ago · +33%/h now (+0 avg) · resets in 4h 48m  (Thu 6:39 PM)
7d           81% used · +7%/h now (+2 avg) · resets in 3d 16h  (Mon 5:59 AM)
Fable        99% used · +8%/h now (+2 avg) · full in 6h 24m · resets in 3d 16h
```

**A whole number is Anthropic's reading; a decimal is Pacer's estimate.**
Readings are whole points. Between them Pacer estimates the meter from the
spend since the last one (the live meter), and writes that with one decimal
and `est`, followed by the reading it started from and its age. A window
nothing has been spent on since its reading shows the reading, `used`.

**Two rates, and the difference is the point.** `now` is measured straight from the readings: over the last half hour, or, when the whole-point readings rose under 2 points in it (a weekly window at a few %/h usually does), between their last ticks, up to a tenth of the window back (16.8 hours on a weekly one), and never more than one point over the time since the last tick. `avg` is the engine's fitted slope over
a much longer lookback — 90 minutes on a session window, 24 hours on a weekly
one. It only appears when the two disagree by more than five points, and when
it does you are in a burst: the 5-hour row above is climbing at 33%/h while its
smoothed average still reads zero.

One row per window Pacer tracks for **your** login, with how fast it is
climbing and — when a window is projected to fill before it resets — when.
`json` gives the machine form, including each window's full identity.

**Whose windows?** The account this session is signed into — resolved from
`CLAUDE_CODE_SESSION_ID`, independent of `--model`. On a machine with more than
one login, a gate that cannot identify the session says so in its output rather
than quietly reporting the active login's numbers, because "GO at 0%" off an
idle account is the most expensive thing this tool can say. A session pinned to
its own profile (`CLAUDE_CONFIG_DIR`, which is how two accounts run at once)
gets that account's windows: the script hands Pacer the directory and Pacer
resolves it, because only Pacer knows which login is signed into it; a
profile whose login Pacer does not know is judged on every login. Otherwise
the active login. `--account all` shows every account, prefixed by id;
`--account <id>` picks one, and the 8-character id `accounts` prints is
enough. A `wait` looks the session's account up again on every poll, so a switch onto a login with headroom ends it. A `/login` run in another session does not move sessions already running: they keep their token. After a login change no switcher explains, such a session is judged on every login it may still be billing (the most constrained decides) and the verdict says so. Switching away and back with your account switcher moves every session and ends that.

`pacer report` prints this session's login's windows, then, when other logins exist, one line: `other logins: 1 with room (7d 4%), 1 near its limit, 2 spent until Sat`. "Spent" means an account-wide window is at or over its safe limit (the gate's rule). "With room" means room to resume onto: every account-wide window at least `--resume-headroom` points below its limit (by default 20 minutes at the higher of that login's burn and this one's, at least 5) — the bar `wait` applies to a switch and the one a rotation controller applies. "Near its limit" is under the limit by less than that. A window is account-wide, not machine-wide: one login's percentage is not the machine's capacity. The line is omitted with one login and under `--account all`. `pacer json` carries the same in `otherAccounts` (`withRoom`, `nearLimit`, `spent`, `spentUntilSeconds`, and per login its `state`: `room`, `near` or `spent`). Pacers before this one counted every login under its safe limit in `withRoom`, near ones included.

**With an account switcher running, "with room" means room to move to: among its targets.** While its heartbeat is fresh (see "Rotation" below), the line counts "with room" only among the logins the heartbeat lists as targets (or the login it is on), and names the others with room apart: `other logins: 1 with room outside the rotation (5h 0%)`. That is room a person could switch to by hand, not room the switcher will use, so it no longer reads as room beside `rotation: on, holding — no login has room to move to`. `json` adds `withRoomOutsideRotation` (how many of `withRoom` the switcher would not move to; `withRoom` still counts them all) and, per login, `inRotation`; both are absent without a fresh heartbeat. Any controller that writes the heartbeat gets this, by the same contract.

When an account switcher is running (see "Rotation" below), `report` adds `rotation: on — at this login's limit the account switcher moves sessions to a login with room`, or that it is holding, and a `full in` on an account-wide window reads `(rotation moves on)`: it is this login filling, not the machine. `report` may also print `note: N login changes today had no switch behind them — check the switcher's log`: the switcher's log is not being read, so sessions may be judged on the old login.

## `accounts` and `sessions`: every login, and who is on it

**A rate-limit window is account-wide.** Every session signed into an account
draws on the same percentage, so a burn rate already includes all of them.
`accounts` lists each login with its plan, how many sessions are drawing on it,
its windows, and (with more than one login) `room`, `near its limit` or
`spent until …`, plus `rotation target` where a running switcher would pick it.

```
$ pacer accounts
2 accounts

  a1b2c3d4   max · active login
    0 sessions drawing on it now
    5h 0%  7d 39%  Fable 57%
    room

  e5f6a7b8   max
    4 sessions drawing on it now
    5h 55%  7d 89%  Fable 100%
    room · rotation target
```

```
$ pacer sessions
active  e5f6a7b8  acme-api (main)         claude-opus-5     /Users/…/acme-api
active  e5f6a7b8  globex-web (feat/login) claude-opus-5     /Users/…/globex-web  ← git@github.com:…
recent  e5f6a7b8  core (main)             claude-fable-5-1  /Users/…/acme/core
```

- **The plan** reads `Max 20×` when Anthropic reports a tier and falls back to
  the coarse family (`Max`) when it does not; Pacer never guesses a multiplier.
- **Concurrency is already in the rate, not additive to it.** Four sessions
  producing 20%/h between them is 20%/h, not 80%.
- **Branches are read when you ask, never stored.** A branch changes without
  producing a turn for Pacer to observe, so a recorded one would be wrong more
  often than right. `sessions` runs `git rev-parse` against each live path at
  the moment you run it.

## The gating model (why it scales to hundreds of agents)

Pacer only recomputes every **~5 min**, and you must not have 200 subagents
each curling it. So it is **one poller, many cheap readers**:

- **One poller** — the orchestrator runs `pacer gate` once per
  fan-out *wave*. That is the single read of Pacer; it writes a shared
  **state file**.
- **Many cheap readers** — every subagent runs `pacer status`, a **file
  read**, and obeys it. When the verdict has gone stale (older than
  `--max-age`, a pause whose window has reset, or one gated before the login switched to another account) or there is none yet,
  `status` re-gates it by the verdict's own settings (an `--account` it was gated for included) — one reader takes a lock
  and reads Pacer, the rest wait up to ~3 s for its answer — so a lane that
  runs for an hour never goes blind, and a hundred lanes still cost one read
  per staleness period. `--no-refresh` keeps the pure file read.
- **A GO lasts only while there is room.** `gate` records when the soonest
  binding window reaches its limit at its burn (the faster of the half hour
  and the last 10 minutes, below; within `--max-age`),
  and `status` prints `go (until 22:41Z)` and re-gates after that: near a
  limit, every few minutes instead of every 15.

Exit codes:

| | 0 | 10 | 3 | 20 | 2 | 4 | 1 |
|---|---|---|---|---|---|---|---|
| `gate` | GO | PAUSE | — | — | no Pacer | misconfigured | bad `--window` |
| `status` | GO | PAUSE | unknown / stale | — | — | — | — |
| `wait` | resume | — | — | far-off reset, no other full window resetting within `--max-wait`, and no holding switcher's next room within 7 days → checkpoint & stop | no Pacer | misconfigured | bad `--window` |
| `wait --until-pause` | no pause within `--max-wait` → re-arm | the pause: checkpoint | — | — | no Pacer | misconfigured | bad `--window` |

Three of those are "no signal" rather than "no budget", and they are not the
same as each other:

- **2, no Pacer** — there is nothing to read: Pacer is not installed, or its
  command line could not be found or could not open Pacer's data. Not the
  local API being off: with it off, `pacer` reads Pacer's data directly. A
  server error (5xx) is tried again like silence and then counts as no answer,
  for `accounts`, `report` and `json` too.
  Proceed ungated; this is the ordinary case on a machine without Pacer.
- **4, misconfigured** — Pacer answered and rejected the request, almost always
  a token set in Pacer but not in `PACE_TOKEN`. Proceed if you must, but **tell
  the user**: the run is unpaced and one line of configuration would fix it.
- **3, unknown or stale** — the verdict is about another model, margin, cap or `--account`,
  Pacer could not be read to refresh it, or (with `--no-refresh`) no gate has
  run, the last verdict is older than `--max-age` (default 15 min; an `unknown`
  left by a failed gate, 1 min), has no readable time, it was a
  pause whose window has reset since, a GO past its projected expiry, or one gated before the login moved to another account. A verdict has a shelf life: an
  orchestrator that died an hour ago left its last word on disk, and obeying
  it is obeying a window that has since moved.

A bad `--window` (1) *does* stop you, because a selector that matches nothing
would otherwise report GO forever.

**Each session has its own state file.** In a Claude Code session the default
is `~/.claude/pace/state-session-<first 8 of CLAUDE_CODE_SESSION_ID>.json`;
subagents run under their parent's session id, so a session's lanes share one
verdict and no other session obeys it. Outside a session (a terminal) it is
`state.json`. Two orchestrations in one session still need two files — set
`PACE_RUN=<name>` (or `--state`) per orchestration.

## Say which model you are

**A per-model cap only gates work that uses that model.** A Fable weekly window
at 95% has nothing to say to an Opus agent, and pausing one for it is a pause
nobody needed. So pass the model your work will actually use:

```
$ pacer gate --model all              # every window binds
pace: PAUSE — Fable at 99% >= safe limit 98%, resets in 3d 17h.

$ pacer gate --model opus             # Fable is not this agent's problem
pace: GO — 5h 40%, 7d 32% (safe limit 5h 96%, 7d 99%).

$ pacer gate                          # in a session: what this session runs
pace: GO — 5h 40%, 7d 32% (safe limit 5h 96%, 7d 99%). (model auto: detected claude-opus-5)
```

**With no `--model`, a session gates as `--model auto`.** Claude Code exports
`CLAUDE_CODE_SESSION_ID` into every command it runs, and that id names the
transcript Pacer already parses — so Pacer can answer what model the session is
running, and which account its work is billed to. The verdict says
`(model auto: …)` so you can see what it was judged by. Outside a session
(no id) every window binds, as does `--model all`.

**Inside a fan-out, `auto` cannot tell you apart — so name your model.** A
subagent does *not* get its own session id; its turns are written under the
parent's, and nothing in the environment names a per-agent model. So when a
session has more than one model in flight, `auto` will not guess: it binds only
the account-wide windows and says so.

```
$ pacer gate --model auto              # Fable orchestrator, Sonnet builders
pace: GO — 5h 12%, 7d 32% (safe limit 5h 97%, 7d 99%). (model auto: ambiguous (claude-fable-5-1,
claude-sonnet-5) — account-wide windows only; pass --model to gate on yours)
```

That is deliberate, and it is the lesser of two wrong answers. Guessing used to
mean a Sonnet builder gated on its orchestrator's Fable cap — a window at 95%
that does not bind it and does not reset for three days, stalling the whole
fan-out. Binding only what certainly applies never does that. The cost is the
other direction: an orchestrator running `auto` mid-fan-out is no longer
stopped by its own per-model cap.

**So an orchestrator should pass `--model` explicitly and tell each subagent
its own** — it chose the model, so it is the one thing in the system that knows.
`auto` is the fallback for a session running one model, where it is exact.

It falls back to "every window binds" when Pacer has not yet seen a turn from
the session at all, which is the safe reading of "cannot tell".

Account-wide windows (5h, 7d) bind everything, always — those are never
skipped. Only per-model caps are filtered: by the model you name, or in a
session by `auto`. A caller with no session id and no `--model` might be using
anything, so every window binds it.

**A verdict belongs to the model it was gated for.** So gate once per model
your fan-out uses:

```
pacer gate --model opus
pacer gate --model fable
```

The state file keeps each model's latest verdict, each with its own expiry, so
`status --model opus` answers from the Opus gate and `status --model fable`
from the Fable one, and a stale one is re-gated by its own settings. A model
nobody gated is refused (exit 3, re-gate) rather than letting an Opus wave
inherit a Fable pause. A `status` or `wait` with no `--model` reads the latest
verdict. (An older `pacer` kept one verdict per file, so each model needed its
own `PACE_RUN`; that still works.)

## Parameters and policy

- `--cap N` (default: the **safe limit**): pause when any watched window is at
  or over N% (`90` or `90%`; over 100 is 100; a word or a negative number is
  exit 1). The safe limit is never
  under 50%. The default stops just before the limit, nothing earlier.
  When Pacer has a **live value** for a window (the last reading plus what
  the spend since it adds), the gate judges that, and the safe limit is 100%
  minus the live value's own error at the window's burn: 1 point under 20%/h,
  2 up to 40%/h, 3 up to 60%/h, and from 60%/h four minutes of the burn (4
  points at 60%/h, 6 at 90, 10 at 150), since a faster climb leaves the
  estimate further behind; one more when the live value does not rest on
  the login's own mature fit (a new login's first fits, or the rate of the
  other logins on its plan), and from 60%/h such a value also stops no
  later than the reading alone would. Otherwise (no fit yet, or a reading over 15 minutes
  old) it judges the reading: 100% minus the window's burn × (the
  reading's age + one worst-case 5-minute poll). Always at least 1 point.
  The burn is the faster of the half-hour rate and the climb over the last
  10 minutes of readings, when those resolve one (at least 2 points over at
  least 5 minutes; `report` shows it as `(+134 last 10m)` when it is the
  faster, `json` as `shortBurnPercentPerHour`). The half hour lags a surge:
  on one login shared by a dozen sessions a 5-hour window went from 73% to
  100% in 16 minutes, and padded for the half hour's 76%/h the gate let them
  run on at 88% and 91% while the last minutes climbed at 134%/h. A surge now
  pulls the stop point down within a reading or two; a lull never lifts it
  above what the half hour allows.
  Heavy use stops near 94–96% with a live value and near 90% without; light
  use near 99%. The gate judges the estimate's whole points (`15.6% est` is 15).
  `report` shows the estimate with the reading beside it, `json` gives
  `usedPercent` (the reading), `livePercent` (one decimal when
  `liveIsEstimate`), `liveWholePercent` (what the gate judged) and the
  `safeLimit` it was judged against, and `pacer safecap` prints the limit
  `gate` would apply to each binding window, one per line, for scripts.
  **Pass `--cap` only when the user, or the task, decides to keep part of a
  window in reserve.** How much to spend is their call, not a default's.
- `--margin N` (default 0; `PACE_MARGIN`): stop N points below each window's
  safe limit, so the reserve tracks the burn instead of being a fixed number.
  With `--cap`, each window takes the lower of the two. `status` refuses a
  verdict gated with a different margin or cap, and a model by the name the gate
  matches it by (`opus` is `claude-opus-5-5`: `status --model claude-opus-5-5`
  answers from the `opus` verdict, the most recent that is not stale); `--model all` takes only a verdict
  gated for all models.
- `--model NAME|auto|all` (default: `auto` in a Claude Code session, else
  `all`): only gate on windows that constrain this model. `auto` asks Pacer
  what this session is running. Account-wide windows always bind; per-model
  caps bind only when the name matches theirs, compared loosely so `opus`,
  `claude-opus-5` and `Opus 5` all mean the same window.
- `--eta DURATION` (default off): also pause when a binding window is projected
  to fill within that horizon — `90m`, `2h`, or plain seconds. It pauses with
  room left (planning.md); an option, not a default.
- `--window SEL` (default all): case-insensitive substring of a window's label
  or identity — `5h`, `7d`, `fable`. Use it to ignore a window you do not care
  about; a selector matching nothing is an error, not a free pass. `--window`
  is about what you *watch*; `--model` is about what *binds you*.
- `--account ID|all` (default: the active login): whose windows to read.
- `--interval S` (default 15, floor 5): how often `wait` looks. Readings
  change about every 5 minutes, but a login switch shows up within seconds,
  and each look is a request to this machine.
- `--through-next-pause` (`wait` only): a wait armed before any pause. While
  the gate's rules say GO it re-gates every `--interval`, prints nothing and
  writes no verdict; once they trip it is `wait`: it records the pause and
  holds it until the reset or a switch with room, within `--max-wait` and
  `--switch-grace`, or a holding switcher's next room (see "Rotation"
  below). It exits 0 when room is back, 20 beyond `--max-wait`,
  2 with no Pacer, printing one line, which on a resume says to arm the next
  one. Run it in the background at session start and after each resume: a
  session that reaches the real limit mid-step cannot start a wait of its
  own, and the armed one is what wakes it.
- `--until-pause` (`wait` only): the other end of a pause. While the gate's
  rules say GO it re-gates every `--interval` (default 15 seconds, about how
  often Pacer's API rebuilds its answer), prints nothing and writes no
  verdict. The moment they would say PAUSE it does what `gate` does (writes
  the pause, so every `status` reader sees it at once) and exits 10 with the
  gate's PAUSE line: in informed pacing the window, its level, the safe
  limit and the reset; in gate-only pacing what ends the pause, no
  percentage. Room already short when it starts: 10 at once. It judges by
  the gate's settings as any `wait` does (its own `--account`, `--window`,
  `--cap`, `--margin`, `--model` and `--eta` win), on the login the session
  is on at each look, so a switch onto a login with room keeps it watching
  that one. It exits 0 when `--max-wait` passes with no pause (re-arm it),
  2 with no Pacer (it holds through a Pacer restart for `--max-age`
  first). It cannot be combined with `--through-next-pause`;
  run them as two background waits.
  **Why:** the gate is pull-only, and a session gates once per wave, not
  per turn. With several sessions on one login, the others' work can fill
  it between two gates, and each session then meets the hard limit
  mid-turn with nothing checkpointed. So with several sessions on one
  login, keep `pacer wait --until-pause` armed in the background in each
  one. Its exit is the moment to checkpoint; then run a plain `pacer wait`
  in the background, even with an armed `--through-next-pause` still
  running. A plain wait exits 0 at once if there is room again, and
  otherwise holds this pause until it ends. A fresh `--through-next-pause`
  is the wrong wait here: started after the pause, one that first sees room
  (a switch landed, the window reset) waits for the *next* pause to begin
  and end, and the session sits stopped with room. An armed one can miss a
  pause that ends between two of its looks the same way. Re-arm both after
  the resume.
- `--max-wait S` (default 21600 = 6h): auto-sleep only if the reset is within
  this. A further-out reset returns exit 20 so you checkpoint and stop instead
  of sleeping for days; so does a reset nobody knows, after this long. If
  another window is full too and resets within `--max-wait` (the week and the 5
  hours, say), `wait` holds until that reset first, in case the login is
  switched meanwhile, and then exits 20. And if a running account switcher that is holding
  names its next room sooner (`nextRoomAt`, see "Rotation" below): then `wait`
  holds until 10 minutes past that room, which is before the paused window's
  own reset (the 7-day cap on it rarely binds). For `--until-pause`, how long
  it watches.
- `--max-age S` (default 900 = 15 min): how old a state file may be before
  `status` re-gates it (or, with `--no-refresh`, calls it stale). A GO's own
  projected expiry (`goUntil` in the state file) can only shorten it. It is
  also how long `wait` holds a pause while Pacer cannot be read (exit 2, or 4
  when Pacer refuses the request). Only when Pacer does not answer at all, and
  the pause's reset is known and within `--max-wait`, does it hold until that
  reset instead, and then resumes, or holds the same way for another window that
  was full and has not reset. It keeps asking; any answer decides.
- `--resume-headroom N|auto` (default auto; `PACE_RESUME_HEADROOM`): the points
  `wait` needs below the paused window's limit on a newly switched-to login
  before it resumes onto it. `auto` is 20 minutes at the higher of the old
  and new login's recent burn (the sessions move with the work), at least 5;
  `0` resumes on any room.
- `--pacing gate|informed` (`PACER_PACING`; `pacer mode` for a session): what
  agent-facing output says. Gate-only (the default in a Claude Code session)
  prints go / pause / resume and what ends a pause, no percentages; informed
  (the default in a terminal) prints the numbers. Precedence: the flag, then
  `PACER_PACING` (the user's setting, so an agent's `pacer mode` cannot
  override a repo's choice), then `pacer mode`, then the default. An unusable
  `PACER_PACING` or mode file is skipped with a warning on stderr, never an
  exit 1; only a bad `--pacing` is an error.
- `--switch-grace S` (default 600): how long `wait` holds a pause whose window
  resets beyond `--max-wait` while a running account switcher has a target with
  room, before it gives up and exits 20. Also the longest `wait` holds after a
  login switch for Pacer's data to show the new login: it judges the new
  login, never the old one's reading.
- **Short windows vs long ones:** a 5-hour window is the one you actually wait
  out. A weekly cap on one login is a switch away when another login has room
  (see "Rotation" below); with no other login, it is stop-and-notify. An Ultra account
  has no 5-hour window at all: its report and gate show the weekly and
  per-model windows only.
- Env: `PACER_API` (default `http://127.0.0.1:7223`), `PACE_TOKEN` (if Pacer
  requires a bearer), `PACE_MODEL`, `PACE_MARGIN`, `PACE_RESUME_HEADROOM`, `PACE_ACCOUNT`, `PACE_RUN`
  (names a per-run state file), `PACE_STATE` (default this session's
  `~/.claude/pace/state-session-<id>.json`, or `state.json` outside a session).
  `CLAUDE_CONFIG_DIR` is read if the session has one, to pick the right
  account. `PACER_PACING` (gate|informed), `PACE_ROTATION` (the switcher's
  heartbeat; default `~/.claude/pace/rotation.json`).

## `plugin`: how Claude Code gets this skill

`pacer plugin status` prints `skill: plugin`, `copied` (Pacer's copy in
`~/.claude/skills`), `both` (Claude Code loads the skill twice until the copy
is removed in Pacer's Settings) or `none`, then the plugin's version and
whether it is on, and the copy's state. `pacer plugin install` runs Claude
Code's own installer (`claude plugin install pacer --marketplace
EricAndrechek/Pacer`), which adds the Pacer marketplace and plugin to Claude
Code's user settings. It prints that first and asks y/N at a terminal;
anywhere else it needs `--yes`. Run it only when the user asks for it.
`PACER_CLAUDE` names the `claude` to run; `CLAUDE_CONFIG_DIR` is honoured.

## Rotation: when another login ends a pause

A PAUSE on a machine with several logins says what ends it, and stores it in
the state file as `switch`:

- **expected** — an account switcher is running and has a login with room to
  move to. `wait` resumes on the switch, and holds for it (`--switch-grace`)
  even when the paused window resets days away.
- **possible** — no switcher is running, but another login has room. Switching
  to it ends the pause; tell the user, who decides.
- **later** — an account switcher is running and holding, with no login to
  move to now, and names its next room (`nextRoomAt`, below) sooner than the
  paused window's reset. `wait` holds for that switch, even when the window
  resets beyond `--max-wait`: until 10 minutes past that time, at most 7 days.
- **none** — no other login has room: wait for the reset, or stop if it is
  beyond `--max-wait`. A switcher's next room further off than 7 days is
  named in the line, as the time to tell the user, but not waited for.

Pacer cannot see a switcher on its own. A controller tells it by writing a
heartbeat every loop to `~/.claude/pace/rotation.json` (`PACE_ROTATION`
overrides the path):

```json
{"v": 1, "updatedAt": "2026-11-17T15:06:33Z", "active": "a1b2c3d4",
 "holding": false, "targets": ["e5f6a7b8"],
 "nextRoomAt": "2026-11-18T05:00:00Z"}
```

`targets` are the accounts it would switch to now, by its own bar (an id, or
its first 8 characters); `holding` means it has nowhere to go and counts the
active account as spent. `nextRoomAt` (optional) is the earliest time it
expects any account other than the active one to pass that bar, as an ISO-8601
UTC instant, or `null` when it does not know; absent is `null`, and so is
anything that is not an instant. It is a switch to wait for only while
`holding`: a controller that is not counts the active account as having room,
and does not move off it when another account's room comes. A heartbeat
older than three minutes is a stopped controller and is ignored. While one is
fresh, its word wins over Pacer's own reading of the other logins: it knows its
exclusions and caps.

**A wait with a running switcher holds until the switcher's next room.** When
every login it moves to is spent, a pause whose window resets beyond
`--max-wait` (a weekly one) used to end the wait with exit 20 on that reset,
days off, while another login in the rotation had room the next morning and
the switcher moved to it, with nothing left to wake the session. Now, while
the heartbeat is fresh, says `holding`, and its `nextRoomAt` is sooner than
the paused window's reset, `wait` holds: its effective `--max-wait` is the
longer of `--max-wait` and the time to `nextRoomAt` plus 10 minutes, that
capped at 7 days. In practice the ceiling is the paused window's own reset: a
next room is held for only when it is sooner than that, so the 7-day cap binds
only on a window that resets further off than a week. A switcher that is not
holding counts this login as having room by its own bar (Pacer paused on a
per-model cap, or a `--cap` below its bar) and will not move off it, so its
next room is not held for: the wait stops as it always has.

It reads the heartbeat again at every look, and resumes on the switch as any
wait does. While the switcher holds, a next room that moves earlier (a login
renewed), or later before it comes due, is followed. A room is due once its
time passes, or once it is within 3 minutes of the heartbeat's own
`updatedAt`; from the first look that finds it due, the wait gives the switch
10 minutes (a switcher with room now writes it as about now on every loop,
and no later value moves that on). A look whose heartbeat drops the room the
wait holds for (no `nextRoomAt`, one past this login's reset, a switcher no
longer holding) or, once that room came due, names a later one, does not end
the hold: the room held for is kept, as a stale heartbeat is, across the
wait's own looks for 3 minutes (a login's reading goes missing for a loop and
the switcher skips it). If the switcher is then still holding and names a
later room sooner than this login's reset, that is followed as a new room,
with its own 10 minutes from when it comes due; otherwise the wait stops.

Its lines name `nextRoomAt` (`another login in the rotation should have room
Tue 5:00 AM (switcher)`) beside the paused window's reset. It exits 20 when
the next room is further off than 7 days (the line names it, as the time to
tell the user); when 10 minutes pass with no switch after the room came due;
when a switcher that has a login with room does not switch within
`--switch-grace` (no hold for its next room follows: it is not moving on its
own bar; the pause is recorded as `possible` when another login has room, a
switch by hand); when,
for 3 minutes of the wait's own looks, the switcher stops holding, or its
next room is gone or past the paused window's reset; or when the heartbeat
stays stale across the wait's own looks for 3 minutes (the switcher stopped;
one stale look, as on the first look after the Mac wakes, is not enough). A
gap in the wait's looks longer than its interval plus a minute (the Mac
asleep) starts either 3 minutes over. After a hold, that line names the
far-off reset as before, the soonest reset Pacer knows of on any other login,
and why the hold ended. With no heartbeat, or no `nextRoomAt`, nothing
changes.

## The shape of a window over time

`GET /v1/limits/history?hours=24&bucket=15m` gives every window's utilization
as a series, so a consumer can see whether the last hour was a steady climb or
one enormous step, and fit its own slope. Each point carries a `cycle` index
that increments on a rollover — segment on that, never on `resetsAt`, which
drifts by milliseconds between polls. Fitting a line across a reset produces a
number that means nothing.

## How fresh a percentage can be

Pacer polls Anthropic no faster than once
  per five minutes *per token*, which is what keeps it off the ~30-minute
  throttle. An account with several tokens is read proportionally more often;
  an account with one is read every 5 minutes while you are active and every
  10 when you are not. So a half-hour `now` rate rests on six readings in the
  first case and two in the second, and drops to `null` rather than guessing
  when it has fewer than two, or when the newest reading is over half an hour old. Readings are whole points: a window that rose under 2 points in the half hour is measured from its last ticks instead, so a weekly window climbing 1–4%/h does not read 0 between ticks. Nothing can make the *percentage* finer than the
  poll — it is the server's number — but `/v1/limits/history?bucket=5m` gives
  you every reading Pacer has, to fit whatever you like.
