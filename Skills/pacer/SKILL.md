---
name: pacer
description: Gate long autonomous runs and fan-outs of subagents/workflow agents against Claude Code's rate limits with Pacer, so hitting a limit costs a resumable pause (checkpoint, wait, resume — including when another login takes over) rather than the whole run. Use before and during long autonomous work or when fanning out many subagents, and when the user asks how much usage is left, when limits reset, or "will I hit my limit". Reads Pacer on this machine, through its local API when that is on and its data directly when it is off; without Pacer, gating is skipped and work proceeds.
---

# Pacer — stop gracefully at a rate limit

## 0. The rule

**Pacer is a stop signal, not a budget.** It tells you when to stop and when
to start again. It does not tell you what to take on.

- **Usage never picks the model, the fan-out width, the scope, or what to
  defer.** Decide those on the task's merits, as if usage were unlimited, and
  never cite usage as a reason for any of them.
- **One login's numbers are not the machine's capacity.** Many machines rotate
  between several logins; a login at its limit is often minutes from a switch
  onto one with room. A pause is a pause, not a verdict on the run.
- **Do not read `pacer report` or `accounts` to plan.** Run them when the user
  asks about usage, or when informed pacing is on (both §5).

All commands are `${CLAUDE_SKILL_DIR}/pacer <cmd>`: the `pacer` beside this
file, which runs the command line inside Pacer.app, whether this skill came as
Pacer's Claude Code plugin or was copied into `~/.claude/skills` by Pacer's
Settings. Where `pacer` is on the PATH, plain `pacer <cmd>` is the same
command. There is nothing to install. It reads Pacer's local API when that is
on and Pacer's data directly when not.

**If Pacer gives a wrong verdict, mis-detects your model, or lacks a flag you
need, report it** with `pacer feedback "<what you ran, what it printed>"` —
never save a workaround in memory or a brief; it outlives the fix. The report
goes to `~/.claude/pace/feedback.jsonl` and, scrubbed of paths and names, to
Pacer's issue tracker; `--local` (or `PACER_FEEDBACK=local`) keeps it on the
machine.

## 1. The protocol

**One poller, many cheap readers.** The orchestrator runs `pacer gate` once
per wave: the one read of Pacer, which writes a state file. Every subagent runs
`pacer status`, a file read, and obeys it. A stale verdict is re-gated by one
reader for all of them, so a hundred lanes cost one read.

0. **At session start, and again after each resume, arm a wake-up:** run
   `${CLAUDE_SKILL_DIR}/pacer wait --through-next-pause` with
   `run_in_background: true`. While there is room it only watches, quietly,
   re-gating every `--interval`. Once the gate trips it holds the pause exactly
   as `wait` does, and exits when room is back with one line:
   `… Resume. Re-arm …`. Why: a step that runs past its GO, or a burst from
   other sessions on the same login, can reach the real limit mid-step, and a
   session stopped there cannot run anything, so nothing would wake it. The
   armed wait already running is what does. Its exit codes are `wait`'s.
   **When other sessions share this login,** also run
   `${CLAUDE_SKILL_DIR}/pacer wait --until-pause` in the background. It is
   silent while there is room and exits 10 the moment the gate would pause,
   with the gate's PAUSE line: a session gates once per wave, and the others'
   work can fill the login between two gates. Its exit is the moment to
   checkpoint (step 2), then run a plain `wait` (step 3). Not a fresh
   `--through-next-pause`: started after the pause, one that first sees room
   (a switch landed, the window reset) waits for the *next* pause to begin
   and end. Re-arm both after each resume. Exit 0 means it watched for
   `--max-wait` with no pause: re-arm it.
1. **Before each wave or long step:** `pacer gate --model <the model it runs>`.
   - exit 0 (`pace: GO.`) → dispatch the wave, as wide as the task calls for,
     and give every subagent the clause in §2.
   - exit 10 (`pace: PAUSE — …`) → dispatch nothing new; step 2. The line says
     what ends the pause: a login switch the account switcher is making, or
     one it expects when its next login has room, a switch to another login
     with room (tell the user), or the reset.
2. **On PAUSE, checkpoint** (crash-safe, never on the default branch):
   - in each active worktree, `git add -A && git commit -m "pace-checkpoint"`
     (or `git stash push -u`);
   - write or refresh the resume manifest (§3);
   - push the checkpoints and **dispatch any CI that can run while you
     wait** — it does not draw on the limit, and its results are ready when
     you resume;
   - tell the user what the pause line said.

3. **Wait without burning turns:** run `${CLAUDE_SKILL_DIR}/pacer wait`
   with `run_in_background: true`, a plain one, even with the armed wait from
   step 0 still running: that one can miss a pause that ends between two of
   its looks, and then waits for the next. It judges by the gate's own settings,
   blocks across turns, and **exits when there is room again — which
   re-invokes you**: `pace: room is back — … Resume.` A switch to a login with
   room ends it within seconds. Then read the manifest, re-dispatch the
   in-flight and pending items (in-flight ones resume from their checkpoint
   commits), re-arm step 0, and carry on.
   - **Exit 20:** the limit resets further out than a wait sleeps through
     (`--max-wait`, 6 h), or nothing says when it resets and it did not in that
     time, and no switch is coming. Do not sleep: leave the
     manifest, tell the user when room is back (the line says when; after a
     hold for a switcher, the soonest reset it knows), and stop. With the weekly
     and the 5-hour limit both full, it comes only once the 5-hour one has
     reset: until then `wait` watches for a login switch. When an
     account switcher is running and has a login with room, `wait` holds for
     the switch first (`--switch-grace`, 10 min) rather than stopping. When
     every login it moves to is spent (it is holding) and it names its next
     room, `wait` holds until then, at most 7 days, and follows that room
     while the switcher holds. A switcher that is not holding is not moving
     off this login, so nothing is held for it. The hold stops when 10 min
     pass with no switch once the room is due; when, for 3 min, the switcher
     stops holding or its next room is gone or past this login's reset (one
     look is not enough); or when the switcher stops.

Exit codes:

| | 0 | 10 | 3 | 20 | 2 | 4 | 1 |
|---|---|---|---|---|---|---|---|
| `gate` | go | pause | — | — | no Pacer | misconfigured | bad `--window` |
| `status` | go | pause | unknown / stale | — | — | — | — |
| `wait` | resume | — | — | checkpoint & stop: no room within `--max-wait`, nor a holding switcher's next room within 7 days | no Pacer | misconfigured | bad `--window` |
| `wait --until-pause` | no pause in `--max-wait`: re-arm | pause | — | — | no Pacer | misconfigured | bad `--window` |

- **2, no Pacer** — nothing to read. No signal, not no budget: proceed ungated.
- **4, misconfigured** — Pacer rejected the request, almost always a token set
  in Pacer but not in `PACE_TOKEN`. Proceed if you must, and **tell the user**:
  the run is unpaced.
- **3, unknown or stale** — the verdict is about another model, margin, cap or
  account, or too old and could not be refreshed. Proceed, and say so.

**Each session has its own state file** (`~/.claude/pace/state-session-<id>.json`;
subagents share their parent's). Two orchestrations in one session each set
`PACE_RUN=<name>`, and give the same `PACE_RUN` to their subagents.

**In a Workflow script:** gate *between stages* — before each
`parallel()`/`pipeline()` wave, run an `agent()` that calls `pacer gate` and
returns its verdict; if paused, stop enqueuing, return the partial results and
the manifest, and **end the workflow cleanly** so it resumes with
`resumeFromRunId`. Do not hold a workflow open for hours.

## 2. The clause to paste into EVERY subagent prompt

> **Usage gating:** before you start, and before any expensive step, run
> `${CLAUDE_SKILL_DIR}/pacer status --model <MODEL>`
> (with the same `PACE_RUN` the orchestrator used). If it prints `paused`
> (exit 10): immediately commit your work-in-progress in this worktree
> (`git add -A && git commit -m "pace-checkpoint"`), append one line to
> `<MANIFEST_PATH>` saying exactly where you stopped and what is left, and
> return `RESUME-NEEDED: <that line>`. Do not begin new expensive work. If it
> prints `go` (or `go (until …)`), proceed. If it prints `unknown` or `stale`,
> proceed but say so in your final message — nobody is pacing this. It is a
> local file read — call it freely. Pacing only stops work: it never changes
> how you do the task.

**Substitute `<MODEL>`** with the model you gave that subagent (`sonnet`,
`opus`, `haiku`, `fable`). A subagent's turns are recorded under its parent's
session id, so `auto` inside a fan-out cannot tell builder from orchestrator.

## 3. Resume manifest

One JSON file per run: `~/.claude/pace/resume-<run>.json`, or
`.pace/resume.json` in the repo (gitignored). Minimum shape:

```json
{
  "run": "big-refactor",
  "pausedAt": "2026-07-03T01:10:00Z",
  "queue": {
    "done":     ["fileA", "fileB"],
    "inflight": [{ "item": "fileC", "worktree": "wt/fileC", "branch": "fileC" }],
    "pending":  ["fileD", "fileE"]
  }
}
```

It is on disk, so a crash during the pause is recoverable: on restart, re-read
it and continue. Keep it current as items complete.

**`~/.claude/pace/` is `pacer`'s store**, and it holds only: the state files
`gate` writes (`state*.json`, each with its `.lock`), `pacer mode`'s
per-session choice (`mode-session-*.json`), an account switcher's heartbeat
(`rotation.json`), resume manifests (`resume-<run>.json`) and
`feedback.jsonl`. Write nothing else there.

## 4. Say which model you are

A per-model cap (a Fable weekly window, say) only gates work that uses that
model, so pass the model your work will use: `pacer gate --model opus`. In a
session with no `--model`, `pacer` gates as `--model auto`: what the session
runs. With several models in flight `auto` binds only the account-wide windows
and says so, so **an orchestrator passes `--model` explicitly and tells each
subagent its own**. A verdict belongs to the model it was gated for: gate once
per model your fan-out uses (`pacer gate --model sonnet`, then
`pacer gate --model opus`). The state file keeps each model's verdict, so
`status --model sonnet` answers from the Sonnet gate.

## 5. Pacing modes, and answering the user

**Gate-only** is the default inside a Claude Code session: `gate`, `status`
and `wait` say go, pause or resume and what ends a pause, with no
percentages. **Informed** adds the numbers, for a session or repo whose owner
wants agents to plan with them; the gate's GO line then says so, and
[`planning.md`](planning.md) applies. A terminal (no session) is a person and
gets the numbers.

The user switches it; the first of these that is set wins:

1. one command: `--pacing gate|informed`;
2. `PACER_PACING`, the user's own setting: for a repo,
   `"env": {"PACER_PACING": "informed"}` in `.claude/settings.json` (shared)
   or `.claude/settings.local.json` (personal); for one launch,
   `PACER_PACING=informed claude`;
3. this session, when `PACER_PACING` is unset: `pacer mode informed` (or
   `gate`, or `clear`) — **run it only when the user asks**; `pacer mode`
   alone prints the mode and where it came from.

An unusable value (a typo in `PACER_PACING`, a damaged mode file) is skipped
with a warning on stderr; it never changes an exit code.

**When the user asks about usage** — how much is left, when it resets, will
they hit a limit — answer in either mode: `pacer report` (every window for
this session's login, then the other logins), `pacer accounts` (every login:
plan, sessions on it, windows, whether it has room), `pacer sessions` (where
the live sessions are). In gate-only mode they open with a line saying what the
numbers are not for. Answer the question; do not turn it into a plan.
[`reference.md`](reference.md) explains every number they print.

## 6. Making this the default without being asked

The moment pacing matters is a long autonomous run, when nothing is thinking
about usage. So `pacing.md` sits beside this file: a few lines that load into
every session.

- **The Pacer plugin** loads it by itself, at the start of every session.
  Nothing to add.
- **A copy in `~/.claude/skills`** needs one line in a `CLAUDE.md`:

  ```
  @~/.claude/skills/pacer/pacing.md
  ```

  Paste that one line, not the prose: the file ships inside Pacer.app and is
  replaced when Pacer updates. Settings → Integrations has a copy button.

If a user asks how to make pacing automatic, that is the answer: the plugin,
or the line. The plugin installs from Pacer's Settings → Integrations, with
`pacer plugin install` in their terminal, or with
`claude plugin install pacer --marketplace EricAndrechek/Pacer`. It changes
Claude Code's settings, so install it only when the user asks.
`pacer plugin status` says which one this Mac has.

## 7. External supervisor (no agent involved)

`pace-guard.sh [claude args…]` blocks until there is room, then execs
`claude`. It pauses at each window's safe limit, like `gate`;
`PACE_THRESHOLD=N` pauses at N% instead. Good for wrapping an unattended run
from your own terminal.

## Caveats

- A single session **cannot `sleep` out a long reset** (the Bash tool caps out
  around 10 minutes) — hence the background `wait` whose exit wakes you.
- The background waiter dies if the machine sleeps; on wake, re-run the
  orchestrator — the manifest makes that safe.
- **Pacer restarting does not end a pause.** It installs its own updates, so a
  long wait will meet a minute where nothing answers; `wait` holds through it.
  If nothing answers for longer, it holds until the reset it already knows, when
  that is within `--max-wait`, and then resumes; any other pause ends with exit 2
  after 15 minutes of silence.
- `pacing.md` is skipped in Cowork sessions on the desktop, which do not load
  user-scope imports from outside the working directory; the skill still works.
