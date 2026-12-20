# Several accounts on one computer

What Claude Code, claude-swap and Claude Desktop leave on disk about who is signed in, as it was
found on a Mac in September and October 2026, and what was decided about it. How Pacer reads it
is in [`core/docs/online.md`](../core/docs/online.md#logins) and the code of
`core/crates/source-claude`.

## A transcript does not say whose it is

Claude Code's JSONL carries no account on a turn that costs something. `accountUuid` is only on
`artifact-autoreact-ledger` lines: 12 times in a corpus of 283,000 turns, and never on an answer of
a model. `oauthAccount` in `~/.claude.json` names who is signed in *now* and is overwritten at each
login. So whose a turn is has to be written down as it happens, or nobody can tell any more.

- **By when the turn happened, not by who is signed in when it is read.** One pass often reads lines
  from before the last switch.
- **A login is over only when another one was really seen.** A config that can't be read, has no
  `oauthAccount` or was caught half written changes nothing. A switch noticed late corrects itself;
  a switch that never was splits one session between two accounts, and nobody can see it later.
- **The config alone is not enough.** A Claude Code that runs on can write its old `oauthAccount`
  back after a switch. The login itself has the last word.
- **What nobody can know stays `unattributed`,** and is a row of its own in every answer. To give old
  work to whoever is signed in today would be made up, and would look like a number.

## Where a login is

| Who | Config | Login on a Mac | Transcripts |
| --- | --- | --- | --- |
| Claude Code | `~/.claude.json` | keychain item `Claude Code-credentials` | `~/.claude/projects` |
| with `CLAUDE_CONFIG_DIR` | `.claude.json` in that folder | `Claude Code-credentials-<digest>` | `projects` in that folder |

`<digest>` is the first 8 hex digits of the SHA-256 of the *text* of `CLAUDE_CONFIG_DIR`, in Unicode
NFC. It goes one way: from a folder to its item, never back. A folder has one login at a time, so
what is written in it is that login's.

## claude-swap

- **`cswap switch` and `auto`** change the login in place: the keychain item and `oauthAccount`.
  Every account's transcripts are in the same `~/.claude/projects`. Its `sequence.json` has the
  `organizationUuid` of each account, which is the id Pacer uses.
- **`cswap run N`** gives one terminal a folder of its own
  (`~/.claude-swap-backup/sessions/<n>-<slug>/`) by `CLAUDE_CONFIG_DIR`. No program but that
  terminal has the variable, so the folders have to be looked for. With `--share-history` the
  folder's `projects` is a link to everybody's, and says nothing about whose a turn is.
- **`--json`** on `list`, `status`, `switch` and `auto` is meant for programs.
- It asks Anthropic with the same logins:
  [sharing a login](oauth-usage-endpoint.md#sharing-a-login-with-another-program).

**Pacer does not switch accounts** (decided in September 2026). claude-swap takes Claude Code's own
locks so that a switch can't get between a renewal of the login, puts aside accounts whose login is
dead, and does not go back and forth. To do that again would risk signing somebody out in the middle
of their work.

## Claude Desktop

It runs its own Claude Code with **its own login**, which is often another than the terminal's.
Transcripts of its Code tab are among all the others, marked `"entrypoint":"claude-desktop"`. What
it keeps is below `~/Library/Application Support/Claude*/`:

```
claude-code-sessions/<person>/<organization>/local_<id>.json
local-agent-mode-sessions/<person>/<organization>/local_<id>/.claude/projects/…
local-agent-mode-sessions/<person>/<organization>/agent/local_<id>/.claude/projects/…
```

- The organization's folder is the account. `cliSessionId` in the record is the `sessionId` of the
  transcript, also of its subagents'.
- A turn that Desktop ran and no record names is nobody's, never the terminal's account.
- Agents write into a sandbox with a new folder each time, which means nothing to a person. So all of
  them are one project, "Claude Desktop (agent)".
- People run several Desktops, each with `--user-data-dir`. An install is its folder.
- What somebody asks in Desktop's chat leaves nothing about tokens on the computer. It shows only
  in the limits.

## What was decided about showing it

- **Limits are never added up.** "All accounts" is not a percentage. Where no account is picked, the
  one that is signed in stands for them.
- **Notices don't go by the window's account, and neither do answers to programs.** A view shows what
  somebody asked to see; a notice tells them what they did not. A script must not get other numbers
  because somebody clicked in the app.
- **A name somebody typed goes before every other.** Anthropic makes an organization's name from the
  email address, so it can be one: what is sent to other programs (`/metrics`) never has it.
- **Desktop counts as active on an account for 30 minutes after its last turn** (owner, 2026-10-20),
  if that is shown again. 1.0 does not show which program is on which account.
