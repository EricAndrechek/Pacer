# The inbox

How what Claude Code shows of the limits gets to Pacer. Two small programs run inside Claude
Code's own work and leave what they see in a folder: the plugin (`core/plugins/claude-readings`)
and the statusline step (`core/crates/statusline`). The daemon watches the folder; without one,
every `pacer` command that answers about use or limits takes in what is there first.

Neither program understands what it passes on, waits for Pacer, or ever says anything. What it
means is in `core/crates/source-claude/src/readings`.

## Where

`inbox/` in Pacer's data folder: `$PACER_DATA_DIR`, else `$XDG_DATA_HOME/pacer`, else
`~/.local/share/pacer`, and on a Mac `~/Library/Application Support/pacer-core`. The plugin looks
for it there; the step is given the folder by setup. Folders are 700, files 600.

**Setup makes `inbox/`, and nothing else does.** Without it, nothing is written: there is no Pacer.

## Writing

A file has one message and needs no lock. Most names come round again, so what nobody took in is
written over and the inbox cannot grow.

| Name | Holds | At most |
| --- | --- | --- |
| `plugin-<slot>-<account>-<model>.json` | the last of five minutes | 288 for each pair, a day |
| `plugin-<session>-<ms>.json` | a session's first, and its first after it changed account: whose its requests are | none is added once 2,000 files wait |
| `usage-<slot>-<group>.json` | the same, from a plugin that the answers are kept from | 768, an hour |
| `statusline-<slot>-<group>.json` | the last of five minutes for one of 64 groups of sessions | 768, an hour |

`slot` counts five minutes from 1970 and starts again at its maximum. Limits reset on multiples of
five minutes, so the first reading after a reset does not write over the last one before it.

- **Both write when the limits moved, else once a minute.** So nothing that moved is lost, the
  last level before a reset or a refusal included; a level that stays can be a minute older than
  when it was last shown.
- **The plugin** writes `{"v":1,"at":<ms>,"session":…,"client":<Claude Code's version>,`
  `"account":<organization>,"model":…,"status":<HTTP>,`
  `"limits":{<header without "anthropic-ratelimit-">:<value>}}`. Its files can be seen half written.
- **Where the answers are kept from the plugin,** it writes `{"v":1,"at":<ms>,"session":…,"client":…,`
  `"usage":[{"kind":<window>,"percentUsed":41,"resetsAt":"2026-…Z"},…]}`: what Claude Code gives to
  every plugin after each answer (`session.measure`). Next section.
- **The step** writes what Claude Code gave the statusline, byte for byte, under a name with a dot
  in front, and renames it. The file's time is when, in whole seconds; the nanoseconds are
  FNV-1a of the `"rate_limits"` object, modulo 10⁹, so that one `stat` tells the next redraw
  whether there is anything to write.
- **Another source** takes a prefix of its own. Pacer leaves names it does not know.

## Where the answers are kept from the plugin

For a Team or Enterprise login, and with any managed setting, Claude Code does not show a person's
own plugins what the model answers: `http.fetch` is not raised for it (2.1.321, 2.1.353).
Pacer leaves it at that, and looks for neither the answers nor whose they are in another way. What is
given to every plugin is what the statusline has: the limits that all models share, and no account.

- It is told only if no answer was heard in the last hour, so never both for one answer. An hour,
  because somebody can sign in to another account under a running session.
- Only when the cost or a limit changed, which is after each answer and each refusal. An idle session
  and one just continued raise nothing.
- Only once a turn has begun. At a terminal Claude Code asks for the limits as it starts
  (`quota_check`), and no plugin hears that answer, whoever's login it is. Passed on, it would look
  as if this login's answers were kept.
- The plugin waits until it is written, and so does the end of a `claude -p`.
- The source is `plugin-usage`. The readings have a session and no account, as a statusline's, and find
  it by their session if anything names it.
- A model's own weekly limit is missing. `pacer doctor` and `pacer setup` say so, and setup does not
  offer the statusline step, which knows no more.

## Taking in

`Inbox` in `source-claude` does this. A process makes one and keeps it, as it remembers what it
stored. The daemon runs it at the start, when the folder changes, and every few minutes. Where
setup has not made the folder yet, the daemon has it within five seconds of that. A long history
that the daemon reads meanwhile, as at a first start, stops for it between two batches, at most once
in five seconds, and goes on from there.

1. Move each file to `inbox/taken/`, under a name of its own. Only one Pacer can, and a writer
   that uses the name again starts a new file. A statusline's file younger than a minute stays,
   for the next redraw to look at.
2. Read all of `taken/`, also what an earlier Pacer did not finish, and the files that stayed.
3. Store it, and wait until the disk has it, as from then on the store has the only copy
   (`Batch::only_copy`). Then delete what is in `taken/`.

Whoever does this holds the store's right to write, so there are never two at it. The others do
not wait: `pacer gate` and the commands around it read `inbox/` and then `taken/` without moving
anything (`Inbox::waiting`), and then the store. That is all there is, as a file goes from the
first to the second to the store. With a daemon that answers they only ever do that: it
remembers what it stored, and one that others store behind its back it would not repeat.

A level that stays is stored every five minutes. A daemon remembers the times in between, and every
answer says the last of them (`Inbox::said_again`). It is no news, so nobody who shows a limit is
told to ask again for it. `pacer gate` and the commands around it ask the daemon for it
(`/v1/limits`). How fast a limit fills is worked out from what is stored. After a restart, what is
stored is all that is known.

A file from a later time than now was written while the clock was ahead. Those are read first,
whatever they say of when, and what they say of the limits counts as a level without a date. A
reading that is ten minutes older than the one before it came after the clock was set back, and is
stored like the first.

Ended at any moment, the next one does it again, and a fact stored twice is one fact. A file that
cannot be read is left for a minute, as its writer may be in the middle of it, then counted as
skipped and deleted. While 2,000 files in `taken/` cannot be stored, no more are moved.

**A message of a newer form** than this Pacer knows goes to `inbox/newer-than-<form>/`, named
after the form that this Pacer does know. The first Pacer that knows a newer one takes it in from
there. It waits for 30 days, and of more than 2,000 the oldest go. Until then every answer says
that Pacer is older than its plugin.

## What a doctor must check

Both programs are silent, so only Pacer can notice that nothing comes. The sign is an answer in
the transcripts, with a subscription, and no reading of its session within two minutes of it.
Then, in this order:

| Cause | How to see it |
| --- | --- |
| Claude Code is too old for the plugin | `version` in the transcript is below 2.1.321. Setup does not turn the plugin on there: 2.1.280 prints a line about it at every start |
| the plugin or the line is gone | Claude Code's settings. An organization's can turn plugins off, and come and go with the account |
| they look elsewhere | `PACER_DATA_DIR` or `XDG_DATA_HOME` differs between Claude Code's settings or shell and Pacer, or the step's line names another folder |
| the inbox cannot be written | make, rename and delete a file there |
| the step does not start | run it with a message on a socket and an inbox of its own |
| **the statusline's input is no socket any more** | all of the above is well, and there is no `statusline-*` file. The step can look only into a socket without taking what is in it |
| the disk keeps no nanoseconds | set them on a file and read them back. Nothing is lost, but each redraw writes |
