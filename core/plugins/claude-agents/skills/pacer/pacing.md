<!-- For a copy of this skill in ~/.claude/skills. A CLAUDE.md loads it with:
     @~/.claude/skills/pacer/pacing.md
     Keep it short: it is in the context of every session. Pacer.app renews the copy
     when Pacer is updated. A file that you changed stays as it is, with the rest.
     With Pacer's plugin nothing has to load this. -->

## Claude Code usage pacing

Pacer runs on this computer. In your work it has one job: **stop it cleanly
at a rate limit.** It is not a budget to plan with.

- **Usage never picks the model, the fan-out width, the scope, or what to
  defer.** Decide those on the task's merits, and never cite usage as a reason.
- **A message that begins with `Pacer:`** comes from its plugin (skill `pacer-agents:pacer`
  or `pacer:pacer`): do what it says. In a session that gets them, the next three points
  are done for you. With the plugin, a `claude -p` run is not ended for a pause: it waits.
- **Before each long step or wave of subagents:**
  `~/.claude/skills/pacer/pacer gate --model <model>` (0 go, 10 pause), and give
  every subagent the `pacer status` clause from the **`pacer`** skill.
- **At the start of a session and after each resume:** `pacer wait --through-next-pause`
  in the background: silent until a pause, it ends when there is room again. When
  sessions share a login, also `pacer wait --until-pause` (10: a pause; 0: arm it again).
- **On a pause, or that end:** commit work in progress, write down what is left,
  start CI that can run meanwhile, then a plain `pacer wait` in the background,
  even with one armed. Exit 0: resume. Exit 20: checkpoint, stop, tell the user.
- **Exit 2 is no signal, not no budget:** go on ungated.
- Run `pacer report` or `pacer accounts` only when the user asks about usage. If
  the gate says that informed pacing is on, the skill's `planning.md` applies.
- A wrong verdict or a missing option: `pacer feedback "<what you ran, what it
  printed>"`. Never save a way around it in memory.
