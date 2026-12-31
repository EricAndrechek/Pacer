---
name: pacer
description: Stop long or parallel work cleanly before a Claude Code rate limit, and go on when there is room again, with Pacer. Use before and during long autonomous runs or when fanning out many subagents, when a message that begins with "Pacer:" says that work is paused, and when the user asks how much usage is left, when a limit resets, or "will I hit my limit". Without Pacer on this computer nothing is gated and work proceeds.
---

# Pacer: stop cleanly at a rate limit

## 1. The rule

**Pacer is a stop signal, not a budget.** It tells you when to stop and when
to start again. It does not tell you what to take on.

- **Usage never picks the model, the fan-out width, the scope, or what to
  defer.** Decide those on the task's merits, as if usage were unlimited, and
  never cite usage as a reason for any of them.
- **One login's numbers are not the machine's capacity.** Many machines change
  between several logins, and a login at its limit is often minutes from a
  switch to one with room. A pause is a pause, not a verdict on the run.
- **Do not read `pacer report` or `pacer accounts` to plan.** Run them when the
  user asks about usage, or when informed pacing is on (both in section 6).

All commands are `${CLAUDE_SKILL_DIR}/pacer <command>`: the `pacer` beside this
file finds Pacer's program. Where `pacer` is on the PATH, plain
`pacer <command>` is the same. `pacer <command> --help` has every option.

**If Pacer gives a wrong verdict, takes you for another model, or lacks an
option you need, report it** with `pacer feedback "<what you ran, what it
printed>"`. Never save a way around it in memory or in a brief: it outlives the
fix. The text goes to `~/.claude/pace/feedback.jsonl` and, where Pacer may send
reports, to its makers, without names, home folders and keys; `--local` keeps it
on this computer.

## 2. Who watches the limit

**Where Pacer's plugin runs, it does.** It looks before each request. At a
prompt, near a limit you get a message that begins with `Pacer:`. Do what it
says and end your turn: another message starts you again when there is room. A
subagent is told to end with a report, which starts its parent again. In a
`claude -p` run, the next request waits for room, six hours at the most, and
then goes on with room or without (for spare capacity, below, it waits until
there is some): do not end the run for a pause. You need
nothing of sections 3 to 5: no gate before a wave, no clause in a prompt, and no
`pacer wait`, neither at the start nor on a pause. Where Pacer's daemon runs,
the plugin waits inside Claude Code, with no `pacer wait` (a request that it
holds in a `claude -p` run runs a `sleep`, four minutes at a time); elsewhere it
runs a `pacer wait` for you.

The plugin runs if this skill is called `pacer-agents:pacer` or `pacer:pacer`.
`pacer doctor` says whether it works here.

**Everywhere else you do,** with sections 3 to 5: if this skill is a copy in
`~/.claude/skills`, in a script, and in other programs than Claude Code. If a
message that begins with `Pacer:` comes all the same, it counts.

## 3. Without the plugin: gate, checkpoint, wait

**One looks, and many read.** The orchestrator runs `pacer gate` once per wave:
it looks at the limits and leaves its verdict in a file. Every subagent runs
`pacer status`, which reads that file, and obeys it. If the verdict is old, one
reader looks again for all of them, so a hundred lanes cost one look.

0. **At the start of a session, and again after each resume, arm a wake-up:** run
   `${CLAUDE_SKILL_DIR}/pacer wait --through-next-pause` with
   `run_in_background: true`. While there is room it watches and says nothing.
   When a pause begins it waits for its end, and then ends with one line:
   `… Resume. Re-arm …`. Why: a step that runs past its GO, or other sessions of
   the same login, can reach the real limit in the middle of a step. A session
   that was stopped there cannot run anything, and only a wait that runs already
   wakes it.

   **When other sessions share this login,** run
   `${CLAUDE_SKILL_DIR}/pacer wait --until-pause` in the background as well. It
   ends with exit 10 the moment a pause begins: you gate once per wave, and the
   others can fill the login between two gates. Then do steps 2 and 3. Exit 0 is
   that no pause began within `--max-wait`: arm it again.
1. **Before each wave or long step:** `pacer gate --model <the model it runs>`.
   - Exit 0 (`pace: GO`): start the wave, as wide as the task calls for, and
     give every subagent the clause in section 4.
   - Exit 10 (`pace: PAUSE`): start nothing new, and go to step 2. The line says
     what ends the pause: a switch that an account switcher is about to make, a
     switch to another login with room (tell the user), the reset, or spare
     capacity on another login.
2. **On a pause, checkpoint,** so that a crash loses nothing:
   - commit what is open in each worktree that you work in, never on the default
     branch: `git add -A && git commit -m "pace-checkpoint"`;
   - write down what is done, in flight and left (section 5);
   - push, and start any CI that can run while you wait: it does not use the
     limit;
   - tell the user what the line said.
3. **Wait without using turns:** run `${CLAUDE_SKILL_DIR}/pacer wait` with
   `run_in_background: true`, even if the wait of step 0 still runs. It judges as
   the gate did and **ends when there is room again, which starts you again**:
   `… Resume.` A switch to a login with room ends it within seconds. It goes by the
   model that the gate was given. If neither names one, it follows your main
   thread's, also after `/model`. Then read what you wrote down, start what was in
   flight and what was left, arm step 0 again, and go on.
   - Not another `--through-next-pause`: one that is started after the pause and
     sees room first waits for the *next* pause.
   - **Exit 20:** the reset is too far off to wait for (`--max-wait`, six hours),
     and no switch to another login is coming. Do not sleep. Tell the user when
     there will be room, which the line says, and stop.

Exit codes:

| | 0 | 10 | 3 | 20 | 2 | 4 | 1 |
|---|---|---|---|---|---|---|---|
| `gate` | go | pause | | | no Pacer | refused | wrong option |
| `status` | go | pause | unknown or stale | | | | wrong option |
| `wait` | there is room: resume | | | too far off: checkpoint and stop | no Pacer | refused | wrong option |
| `wait --until-pause` | no pause yet: arm it again | pause | | | no Pacer | refused | wrong option |

- **2, no Pacer:** there is nothing to read. That is no signal, and not no
  budget: go on ungated.
- **3, unknown or stale:** the verdict is for another model, margin, cap or
  login, or too old, and a new look was not possible. Go on, and say so.
- **4, refused:** Pacer could not answer what was asked, as with an `--account`
  that it does not know. Nothing is gated: **tell the user** what the message
  says.

**Each session has its own file** (`~/.claude/pace/state-session-<id>.json`),
and subagents share their parent's. Two orchestrations in one session each set
`PACE_RUN=<name>` and give it to their subagents.

**In a Workflow script:** gate *between stages*. Before each `parallel()` or
`pipeline()` wave, run an `agent()` that calls `pacer gate` and returns its
verdict. On a pause start nothing more, return what there is, and **end the
workflow cleanly**, so that it resumes with `resumeFromRunId`. Do not hold one
open for hours.

## 4. Without the plugin: the clause for EVERY subagent prompt

> **Usage gating:** before you start, and before any expensive step, run
> `${CLAUDE_SKILL_DIR}/pacer status --model <MODEL>`
> (with the same `PACE_RUN` the orchestrator used). If it prints `paused`
> (exit 10): commit your work in progress in this worktree at once
> (`git add -A && git commit -m "pace-checkpoint"`), append one line to
> `<MANIFEST_PATH>` that says where you stopped and what is left, and
> return `RESUME-NEEDED: <that line>`. Begin no new expensive work. If it
> prints `go` (or `go (until …)`), proceed. If it prints `unknown` or `stale`,
> proceed, and say so in your final message: nobody is pacing this. It reads a
> local file, so call it freely. Pacing only stops work: it never changes
> how you do the task.

**Put the model that you gave that subagent in place of `<MODEL>`** (`sonnet`,
`opus`, `haiku`, `fable`). Some limits are of one model only, and stop only work
with that model. A subagent asks in the name of its parent's session, so without
`--model` it is judged by the model of its parent. An orchestrator passes `--model`
too. Without one, `pacer` takes the model that the session's main thread asked last.

A verdict belongs to the model it was asked for: gate once per model that the
wave uses. The file keeps each one's, so `status --model sonnet` answers from
the gate for Sonnet.

## 5. What to write down

One JSON file per run: `~/.claude/pace/resume-<run>.json`, or
`.pace/resume.json` in the repository (ignored by git). At least:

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

Keep it current as items are done. A crash in the pause then costs nothing: read
it and go on.

Write nothing else into `~/.claude/pace/`. It is where `pacer` keeps its files:
verdicts (`state*.json`), a session's `pacer mode` (`mode-session-*.json`), an
account switcher's word (`rotation.json`) and `feedback.jsonl`.

## 6. When the user asks, and informed pacing

**When the user asks about usage**, answer: `pacer report` (each limit of this
session's login, then how the other logins stand), `pacer accounts` (every login
with its limits, its sessions and whether it has room), `pacer sessions` (where
the last hour's sessions work), `pacer usage` (tokens and cost, by day, project,
model and more). Answer the question, and do not make a plan of it.
[`reference.md`](reference.md) says what each number means. Pacer does not
forecast yet: to "will I hit my limit", say how much is used, how fast it grows
and when it resets, and that this is no forecast.

**In a session, `gate`, `status` and `wait` name no percentages**, only go, pause
and what ends a pause. **Informed pacing** adds them, for a user who wants agents
to plan with them. The line of a GO then says so, and
[`planning.md`](planning.md) applies. The user turns it on, and the first of
these counts:

1. `--pacing gate` or `--pacing informed`, for one command;
2. `PACER_PACING`, the user's own setting: `"env": {"PACER_PACING": "informed"}`
   in a repository's `.claude/settings.json` or `.claude/settings.local.json`;
3. `pacer mode informed`, for this session (`gate` and `clear` undo it). **Run it
   only when the user asks.** `pacer mode` alone says which one holds.

## 7. If the user wants this without being asked

- **The plugin** does it by itself. `pacer setup --agents` in a terminal adds it,
  and so does Pacer's Settings in the Mac app. Both show first what they write
  into `~/.claude/settings.json`. That is the user's to decide, so do it only
  when they ask.
- **A copy in `~/.claude/skills`** needs one line in a `CLAUDE.md`, which is
  loaded into every session: `@~/.claude/skills/pacer/pacing.md`

## Worth knowing

- **A pause for want of spare capacity** is no limit: the user named this folder
  as work that runs only while another login has some to spare
  (`spare.folders`). Stop as for any pause, and `pacer wait` as for any: it ends
  when there is some, which can take days, and never with exit 20. Do not change
  that setting, the login or the folder to get around it.
- A session cannot `sleep` through a long pause, as its commands are ended after
  some minutes. So the wait runs in the background, and its end wakes you.
- A wait in the background can end when the computer sleeps or restarts. What you
  wrote down makes it safe to go on.
- A restart of Pacer does not end a pause. A wait holds through it.
- A script can wait before it starts a run: `pacer wait; [ $? -eq 20 ] || claude
  -p "…"`. It starts unless the reset is too far off.
