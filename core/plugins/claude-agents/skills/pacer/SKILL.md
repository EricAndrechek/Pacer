---
name: pacer
description: Check Claude Code usage limits with Pacer before long or parallel work, and stop cleanly when a limit is nearly used up. Use before starting subagents or a long run, when a Pacer note says the work is paused, or when the user asks how much usage is left or when a limit resets.
---

# Pacer on Linux

Pacer reads the usage limits of the Claude account this machine is signed in to. The
`pacer` command is on the PATH; if it is not, there is nothing to check, so go on.

## Before long work

```
pacer gate
```

It prints one line, and the exit code says the same:

| Exit | Meaning | What to do |
|---|---|---|
| 0 | `pace: GO` | Go on. |
| 10 | `pace: PAUSE` | A limit is nearly used up. Stop (see below). |
| 2 | `pace: no Pacer` | Pacer is not running or has read no limits. Go on without it. |
| 4 | Pacer refused to answer | Tell the user what the message says. Go on. |
| 20 | (from `pacer wait`) the reset is too far off to wait for | Stop and tell the user. |

`pacer status` gives the answer `pacer gate` left on file, so many agents can share one
look. Use it for checks inside a loop, and `pacer gate` to start.

## When it is a pause

If a message that begins with `Pacer:` already told you that work is paused, do what it says
and end your turn. A message starts you again, and `pacer wait` is not needed.
If `pacer gate` told you:

1. Finish the edit you are in, and write down where you are and what is left.
2. Commit only if you already commit this work as you go, and never on the default
   branch unless the user said to.
3. Start no new subagents.
4. Run `pacer wait` in the background. It ends when the limit resets or another login
   has room, and its end tells you to go on.
5. If the line says the reset is too far off to wait for, stop and tell the user when
   it resets.

## Questions about usage

`pacer report` shows each limit, how much is used and when it resets. `pacer accounts`
lists each login. Use them to answer the user. Do not use the numbers to choose a
model, to decide how many agents to start, or to leave work out: `pacer gate` says when
to stop, and nothing else does.

`pacer <command> --help` says what each command takes.
