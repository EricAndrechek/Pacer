<!-- Imported into a CLAUDE.md with:  @~/.claude/skills/pacer/pacing.md
     It ships inside Pacer.app and is replaced when Pacer updates. Keep it short:
     an import loads into context at the start of every session. Local edits are
     kept (Pacer will not overwrite a file you changed) but get no updates. The
     plugin loads it with a SessionStart hook (Skills/hooks/session-start.sh),
     minus this comment and with the command pointed at its own `pacer`. -->

## Claude Code usage pacing

Pacer runs on this machine. In your work it has one job: **stop it gracefully
at a rate limit.** It is not a budget to plan with.

- **Usage never picks the model, the fan-out width, the scope, or what to
  defer.** Decide those on the task's merits, and never cite usage as a reason.
- **Before each long step or subagent wave:**
  `~/.claude/skills/pacer/pacer gate --model <model>` (0 go, 10 pause), and give
  every subagent the `pacer status` clause from the **`pacer`** skill.
- **At session start and after each resume:** `pacer wait --through-next-pause`
  in the background: quiet until a pause, it exits when room is back. When
  sessions share a login, also `pacer wait --until-pause` (10: a pause; 0: re-arm).
- **On a pause, or that exit:** commit work in progress, update the resume
  manifest, dispatch CI that can run meanwhile, then a plain `pacer wait` in the
  background, even with one armed. Exit 0 (a reset, a switch up to 7 days off,
  or usage or forecast falling): resume. Exit 20: checkpoint, stop, tell the user.
- **Exit 2 is no signal, not no budget:** proceed ungated.
- Run `pacer report` or `accounts` only when the user asks about usage. If the
  gate says informed pacing is on, the skill's `planning.md` applies.
- Wrong verdict or a missing flag: `pacer feedback "<what you ran, what it
  printed>"`. Never save a workaround in memory.
