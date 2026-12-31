# The gate: when `pacer` says stop

What today's Swift command line (`PacerCore/Sources/PacerPace/`) does, so the
Rust core can do the same (#691). It describes what the Swift code does after the
fixes decided in #691; where the core differs on purpose, it is listed at the end. Every rule has an id and at least one vector in
`core/testdata/gate/`, whose expected answers the Swift code wrote.

A rule is marked **now** (needed on headless Linux) or **stage 4** (waits for
forecasts or the live estimate; until then the core says it runs without them).
What only the Mac needs is listed after the rules.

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
`gate`, `--hold`: a pause on file is judged as a wait holds it ("A wait with no process",
below). For `status`, `--no-refresh`. For `wait`, `--interval S` (15, at least 5),
`--max-wait S` (21600), `--switch-grace S` (600), `--resume-headroom N|auto`
(`PACE_RESUME_HEADROOM`), `--until-pause`, `--through-next-pause`, `--end-with-parent`
(`PACE_END_WITH_PARENT`): it ends with exit 30 when the program that started it has
ended. The plugin for agents asks for it, because a Claude Code that was killed
leaves a wait nobody will read.

`pacer accounts` counts a login's sessions over the last 15 minutes; the API's
`activeSessions` counts 5, and `recentSessions` an hour. A session counts once, for the
login that its last request is counted for, as in `pacer usage --by account`, with the
plugin or without. If no account is known for that, it counts for the login that it was
told limits of.

Scripts and agents match the exit code first, then words on stdout: `pace: GO`,
`pace: PAUSE`, `pace: no Pacer`; from `status`, a first word of `go`, `paused:`,
`unknown` or `stale:`; from `wait`, `Resume.` or `Checkpoint and stop`. The
vectors hold every line whole.

### The commands beside them

- `pacer mode [gate|informed|clear]` says which pacing holds in a session (P1) and who said so, and
  writes `mode-session-<first 8 of the session id>.json`, the session's own choice. In a terminal
  there is no session to set it for: exit 1.
- `pacer sessions` has a line for each session of the last hour: `active` (five minutes) or
  `recent`, its login, its project with the branch that is checked out there at this moment, its
  model, its folder and its repository. `--account` takes the start of an id. Exit 0 with none.
- `pacer feedback [--local] [--] TEXT` adds a line to `feedback.jsonl`: `ts`, `text`, `version`,
  `cwd`, `stateFile`, `sessionId` and `lastVerdict`, what that file holds. Only its first words can
  be options. Where [reports](reports.md) are sent, the text is sent too, and otherwise the answer
  has a link that files it as an issue on GitHub. Everybody can read that, so its text is cleaned
  like the one that is sent, and a build without that code leaves it out. Exit 0 also when nothing
  was sent, 1 without a text.
- `pacer` alone is `pacer report` once there is a store, and the list of commands before.

What agents are told of all this is the skill in `core/plugins/claude-agents/skills/pacer`, and
`crates/pacer/tests/skill.rs` holds it to what the program has.

### The small program

Agents run a gate before every long step and a status more often, and beside a daemon most of what
one cost was the start of the whole program: about 40 M of a gate's 47 M instructions
([cost](cost.md#the-gate)). So beside `pacer` there is `pacer-gate` (`crates/gate`), which links
the C library alone, not even Rust's standard library (as the statusline step), and runs nothing
itself. It hands its words to the daemon at its socket ([`POST /v1/run`](api.md#post-v1run)),
which runs the command in its own process with the code that `pacer` runs (`judge` in
`gate/terminal.rs`, `gate/handed.rs`), and writes what it is given to stdout and stderr, in the
order the command wrote it, and ends with its exit code. The skill's `pacer` script asks it for a
gate and a status, and the plugin's hook for its gate, where it is beside the program they found;
people type `pacer`, which stays the whole program.

What it hands on: its words; the variables that a gate and a status read, whether each is set and
what it is (`NAMES` in `crates/gate/src/main.rs`; `handed_on_is_all_that_a_gate_reads` holds the
list to every name the gate's code reads, and to the daemon's copy); where the links of the two
that name the session's folder lead (`PACE_FOLDER`, `CLAUDE_PROJECT_DIR`: H1), which the asker
looks up itself, as the daemon opens no folder for it; the `PACER_TEST_` variables of
a test build; the folder it was started in; its process and the one that started it; and the
device and inode of the whole program beside it. The daemon runs the command with those variables,
the command's own clock, process and parent, and a terminal of its own that keeps what is written.
It reads the limits as the daemon's own `/v1/look` answers them, at once; where others keep the
daemon busy for longer than a command waits at the socket (400 ms), it reads the store itself, as
the whole program does then.

**The daemon runs it only where that comes out as the whole program would, and does nothing
that whoever asked could not do.** The daemon runs as the same user, but not in whatever sandbox
the asker is in: a session that may write only its own folders must not have the daemon write
anywhere else for it. So it runs a command only where every file that the command would read or
write is one that the daemon would pick itself, from its own variables. Otherwise it answers 409,
and the small program starts the whole one, which then reads and writes with the asker's own
rights:

- a `gate` or a `status` with only the options that both of them take, each with its value: `wait`,
  `--help`, `--end-with-parent` (a wait's) and anything unknown are the whole program's. The small
  program decides this before it asks;
- the whole program beside the small one is the very file the daemon runs (device and inode), as
  for a look: another build, or the one from before an update, may read otherwise;
- the person at the other end is the user the daemon runs as, by what the system says of the
  socket (`getpeereid`, `SO_PEERCRED`), and not root (403);
- every place the program reads from is the daemon's: `HOME`, `PACER_DATA_DIR`, `PACER_CONFIG_DIR`,
  `XDG_CONFIG_HOME`, `XDG_DATA_HOME`, as `platform-native`'s `Locations` finds them, and
  `CLAUDE_CONFIG_DIR`, set or not as the daemon's is: which login is judged, and the login a
  session began with, are read from it. Compared as paths (`/a/` is `/a`), never through links: a
  link, or `/b/../a`, names a place that the daemon did not pick, and is refused;
- the verdict file is one of the daemon's pace folder (`~/.claude/pace` of its `HOME`), named in
  the words as that folder and the plain name of a verdict: `state.json`, or `state-` and letters,
  digits, `-`, `_` and `.` (never two together), ending `.json`. No other file there is one: a
  switcher's heartbeat, a session's pacing mode (`mode-session-…`), and what others keep in that
  folder are not the daemon's to write a verdict in. That is so of the files that S1 names by default, of
  `PACE_RUN` that is a plain name, and of the one that the plugin's hook names for each session
  and model. `--state`, `PACE_STATE` (also where `--state` is given) and `PACE_RUN` are each held to
  it, so a path elsewhere, a relative one, `--state=` and `PACE_RUN=a/../..` are all refused. The
  pace folder is a folder, or not there yet; a link in its place is refused;
- the switcher's heartbeat (`PACE_ROTATION`) is the one the daemon would read;
- the same zone (`TZ`) and the same test variables, and a zone that the daemon still has: glibc
  and a Mac's C library read `/etc/localtime` again at `tzset`, which the daemon calls each time
  it works a zone out; musl, which the Linux builds link, reads it once, so there a daemon whose
  `/etc/localtime` is another than when it first read it (the computer moved) runs nothing, and
  its own days stay those of the zone it started in until it is started again;
- tries to read the limits that sleep for 20 s at most (`--retries`, `PACE_RETRIES`: six), so that
  the command ends within the small program's 30 s.

Words that the command only says are wrong, and help, are run wherever: they read and write
nothing. Inside the pace folder the files are opened as the whole program opens them, which is
also safe in the daemon: the verdict, the session's pacing mode and the heartbeat are read only
where each is a file (`O_NOFOLLOW`, and never a pipe, which would keep it waiting); the lock is
opened the same way; and a verdict is written beside the file under a name of the writing process's
own that nothing has yet (`O_CREAT | O_EXCL | O_NOFOLLOW`, its own process number and a count, never
the asker's) and renamed into place, which replaces a link and follows none. A model or a window is
any words, and what a shell would do something with inside double quotes (`$`, a backquote) is not
written. One thing stays as it was: between the daemon's look at the pace folder and its write
something with the right to change `~/.claude` could put a link in the folder's place. That needs
the right to write in `~/.claude` already, and nothing else the daemon writes is named by the asker.

**It starts the whole program in its own place** (`exec`: the same process, words, variables,
folder and input), which then does what it always did, also where there is no daemon, where none
takes the connection and answers within 400 ms (connecting included: on Linux a daemon with more
connections waiting than it takes keeps the next one waiting for as long as its sender says, so
the small program says), where the whole answer is not there 30 s after it asked (each read waits
for what is left of that, by the clock that only goes on; a gate can wait some seconds of its own:
for the lock of its file, for limits not there yet, for those of a login just switched to or the
request that tells what a quiet session runs, and run again it would wait as long once more), where its data folder is not a whole path, where what it
would send is more than the daemon takes (256 KiB), where the answer is longer than it reads
(1 MiB: the daemon then sends none), and where the answer is cut short. A command that goes wrong
in the daemon is answered as one it does not run (503); the daemon goes on, and tells of it nowhere,
as the whole program does if it goes wrong there too. The whole program is `pacerd` beside it in
Pacer.app and `pacer` elsewhere, found by the small program's own file with every link followed;
it never runs itself. Where the system does not say where its file is (Linux with no `/proc`, or
its file replaced since it started) the path that it was started by does, which the plugin's hook
and the skill's script give whole. Where that does not tell either, it runs the `pacer` in `PATH`,
once: one there that starts it again is told so by `PACER_GATE_FROM_PATH`. Without one it says `pace: no Pacer to ask` and ends with 2, as a
gate without Pacer does. Where it is put: [setup](setup.md#the-small-program-beside-it). Every case
comes out the same: the 162 recorded cases through it, step by step, to the byte
(`recorded_cases_come_out_the_same_through_the_small_program`; the two that name a folder of
Claude's, and the one that names its verdict file `flag.json`, are run by the whole program), and each case above in `crates/pacer/tests/handed.rs` and
`crates/gate/tests/whole.rs`.

**A connection that ends after the daemon began** (the daemon was stopped, or the command fell
over in it) leaves nothing written: the small program writes only a whole answer, which ends with
the code. The whole program then runs the command again. That is safe. A status writes nothing. A
gate writes its verdict whole, under the state file's lock and by a rename, about the moment it
judged, which is what a gate started then would leave; what it prunes of old files is pruned once.
With `--hold` the second holds the pause that the first one wrote, as a gate started then would
hold it: the same answer, unless room came in between, and then the newer one. A go, a pause and a
pause held each come out the same (`a_connection_that_ends_after_the_daemon_began_is_run_again_whole`).
A daemon that is slow to end it writes nothing of its own after the small program gave up on it:
it looks whether the small program is still there before it writes, and it keeps a verdict on
file that was written since the command began and after the moment it judged (by a clock not more
than a minute ahead, as S3 reads), of its model and as the one written last. It replaces one that
was there when the command began, whatever its time says (a clock that was set back dates it ahead
of now), one with no time that can be read, and an `unknown`, which says nothing of the limits. A
gate that could not read the limits is about the moment it began.
Either is enough on its own: `a_daemon_that_ends_late_writes_nothing_after_the_whole_program`
fails only without both, the tests in `gate/file.rs` hold the second, and
`a_guest_whose_other_end_was_closed_is_gone` (`daemon/src/hall.rs`) the connection that the first
asks. The whole program writes as it always did. It is counted once in the
[reports](reports.md): the daemon notes a run only once it has told all of it.

A command that is handed on renews nothing of setup: an update's refresh of the copies
([setup](setup.md#one-file)) is the whole program's, at its start, and the daemon's
(`a_command_that_is_handed_on_renews_nothing_of_setup`).

## The rules

### Whose windows, and which

| | Rule | |
|---|---|---|
| W1 | The login is the first of these: `--account` (a unique prefix will do, or `all`), the one the session bills (`CLAUDE_CODE_SESSION_ID`), the one signed into `CLAUDE_CONFIG_DIR`, the active one, the only one. `--account all` (or `PACE_ACCOUNT=all`) judges every login, whatever else is known. When all are judged, a pause names the login that is full, and says `this login` only for the session's own. With none of these and several logins, none active: all are judged. A profile (`CLAUDE_CONFIG_DIR`) whose login Pacer does not know also judges every login. A GO that had to guess says so, and says whose numbers they were: the active login's only when they are. | now |
| W2 | A session already running when the login was changed by hand may still bill the old one. It is judged on both, and the fuller decides. So is one whose last answer was of the old login and came at most 15 minutes after the computer left that: its request can have been on its way, and one that is paused makes no other that could tell. After a switch by an account switcher, which takes its sessions along, it is judged on the new login alone, unless that answer was a refusal: then on both until twice as long after the switch as the refusal was, and at least a minute after it. A later answer of the old login says that the session stayed there. At each switch after that it is judged on the new login again until its next answer. Of several switches the last login counts, if the one of the answer was left in those 15 minutes before it. A switcher says where it went and not from where, so before the first switch that Pacer hears of, or after more than 15 minutes in which nobody knew who was signed in, the login was any that a session was heard on. A shorter time without a name is the switch itself, seen in the login file before anybody could say whose it is. A login of its own (`CLAUDE_CONFIG_DIR`, a token that the plugin tells of, a program that signs in by itself) goes with no switch. | now |
| W3 | Account-wide windows bind every model. A model's own window binds when either name contains the other, ignoring case and punctuation. With no model, or `all`, everything binds. | now |
| W4 | In a session the default is `auto`: the model that its own thread asked last. What its subagents and workflows run does not count, whoever asks: they name theirs with `--model`. Where nothing tells which requests are the thread's own (no transcript says it, or more than 8,192 of its helpers came since), it is what anybody asked in it lately. Several in flight: only account-wide windows bind, and the line says so. None seen yet: everything binds. Where that request is not of now for a `gate` (the session was quiet or waits for its helpers, or the daemon has just begun), it goes by that model as the one the session was last seen on, and the line says that. Where the answer hangs on it (a model's own window is full, and no account-wide one), it looks every 0.5 s for 6 s for the request that asks, in one time with A3's five seconds, and goes by what that tells; when Pacer answers no more, by what is known. A go by the model last seen is for one minute. A `status` that gates again (S3) does the same without that look, as others wait for it (S5). `gate --hold`, a gate with `--window` and one without a daemon go by what the session runs now, or else everything binds. So does a wait, once, as it begins, where nothing tells what the thread itself asked last. Where that is known, a wait goes by that model, however long ago it was asked, and finds it anew at each look ("Which model a wait goes by"). | now |
| W5 | `--window` keeps the windows whose label or id contains the text. None is exit 1: a typo is no free pass. So is a window that the `--model` leaves unbound, so nothing is judged. | now |
| W6 | Windows are data, not a fixed set: no short window, an unknown kind and no reset time are all judged alike. A window with no reading is not judged. | now |
| W7 | A window whose reset is due is skipped. | now |

### The burn and the limit

| | Rule | |
|---|---|---|
| B1 | Burn is points per hour from the first to the last reading of the past 30 minutes, if they climb 2 points over at least 5. None when the newest is over 30 minutes old. | now |
| B2 | With a smaller climb it is measured between whole-point ticks, back to a tenth of the window (16.8 hours for a week), and is at most one point over the time since the last tick. No tick is a burn of 0, which is not the same as none. | now |
| B3 | A second rate covers the 10 minutes up to the newest reading, if that is at most 10 minutes old and they climb 2 points over at least 5. | now |
| B4 | Only readings of one cycle count, with no gap over 30 minutes. A fall is a reset, unless the readings on both sides of it name the same reset: then some of the limit was given back, and the burn goes on across it, as fast as before and after, never from the step itself. A higher reading between two falls less than ten minutes apart is an answer that came late, and climbs nothing. Reset times less than half a window apart are one cycle: the server's jitter. | now |
| L1 | With no burn, the limit is 98%. A GO from a reading older than `--max-age` says how old it is; it stays a GO. | now |
| L2 | The burn is the faster of B1/B2 and B3: a surge lowers the limit at once, a lull does not raise it. | now |
| L3 | The limit is 100 less what the burn can add before the next reading: burn × (age of this one + 300 s), rounded up, at least 1, and the limit is never under 50. An unknown age is 300 s. | now |
| L4 | `--margin N` takes N off. `--cap N` replaces the limit; it is `safe` or a number, with or without a `%` at its end, and over 100 is 100. A word, a negative number or nothing is exit 1. With both, the lower counts. Percentages are the ratio × 100 rounded to six places, so 57% is not under `--cap 57`. | now |
| L5 | A live estimate, on a reading at most 900 s old, is judged instead, in whole points. It keeps its own error: 1 point under 20%/h, 2 under 40, 3 under 60 (2 until the [live estimate's replay](live-estimate.md#the-replay) found it a point short there), then 4 minutes of burn; 1 more when the rates are not the login's own (and from 60%/h at least L3's margin); and the climb since, past 60 s of age. | now, on the daemon's estimate |
| L6 | With no B1/B2, the forecast's slope stands in. | stage 4 |

L5's padding is what the [live estimate's replay](live-estimate.md#the-build-replayed) found the
next reading over the estimate 95 times in 100, at most 15 minutes after a reading, on the busiest
short window (October's, the last month most accounts had one) and the week, on a copy of the
owner's store of 2026-12-24:

| Burn | Short window: moments | 95 in 100 | over the pad | The week: moments | 95 in 100 | L5 pads |
| --- | --- | --- | --- | --- | --- | --- |
| under 20%/h | 8,827 | 1 | 2.3% | 20,099 | 1 | 1 |
| 20–40%/h | 2,124 | 2 | 1.9% | 499 | 1 | 2 |
| 40–60%/h | 698 | 2 | 1.3% | 12 | 1 | 3 |
| 60%/h and more | 225 | 4 | | 2 | 0 | 4 minutes of burn |

Each estimate there is scored at its own moment, as the gate judges it. Scored with only what was
spent by the age, which reads low by what was spent while the next reading was still to come, the
short window takes 2 points from 20%/h (4.8% over), 3 from 40%/h (3.3% over) and 5 from 60%/h.
3 from 40%/h is the prototype's finding (the owner's, 2026-12-23). An estimate on rates that are
not the login's own gets the point more: on the account used elsewhere, all `young`, 3 points from
20 to 40%/h covered 95 in 100 (152 moments; 4 by the age).

### The verdict

| | Rule | |
|---|---|---|
| V1 | PAUSE when any binding window is at or over its limit. | now |
| V2 | The pause names the window that resets last among those at their limit: that is when work can resume. A window with no known reset is named only when none of those at its limit has one; when one is also full, the text says another window has no known reset and does not promise a resume. A tie goes to the first listed. | now |
| V3 | A GO ends when the first binding window would reach its limit at its burn, unless it resets before: at least 60 s, at most `--max-age`. | now |
| V4 | `--eta D` also pauses when a window is forecast to fill within D, ends a GO when one would be, and ends that pause when the forecast clears. | stage 4 |
| P1 | In a session no percentages are printed, only go, pause and what to do: agents planned with the numbers. `--pacing` beats `PACER_PACING`, the session's mode file and that default, in this order. An unusable setting warns on stderr and is skipped. For a reset further off than `--max-wait`, `status` says stop like `gate`. | now |

### The state file

| | Rule | |
|---|---|---|
| S1 | In `~/.claude/pace/`: `state-<PACE_RUN>.json`, else `state-session-<first 8 of the session id>.json`, else `state.json`. `--state`, then `PACE_STATE`, name one outright. One session's pause is not another's. | now |
| S2 | It holds the latest verdict, and the latest per model (and `--account`) under `verdicts`. `status` answers from the named model's; with no model, from the latest. | now |
| S3 | `status` gates again, by the verdict's own settings, when there is none, it has no readable time or one more than 60 s ahead of the clock, it is older than `--max-age` (an `unknown`, left by a failed gate: older than 60 s), a GO has reached `goUntil`, or a pause its reset. A pause from before the login moved (A4), however old it is, is judged on the new login as `gate --hold` judges it (A2), and is unknown (3), and stays on file, while nothing of that login is read (A3). | now |
| S4 | `status` refuses (3) a verdict for another model, `--margin`, `--cap` or `--account`. Models match as in W3: `status --model X` takes the verdict under the exact name, else the most recent not-stale one under any name that matches (whichever was gated last) and was gated with the same `--margin`, `--cap` and `--account`; with none, the one under the exact name is gated again (S3) or refused. `--model all` takes only a verdict gated for all models, and a verdict that judged all models answers for no named model. | now |
| S5 | One reader gates again, under an exclusive `flock` on `<file>.lock`. The others look every 0.1 s for 3 s, then answer 3. A `gate` waits 1 s for the lock, then writes anyway. A dead process frees it. | now |
| S6 | `--no-refresh` only reads the file. | now |
| S7 | One key to a line, written beside and renamed. Missing keys are tolerated, except the time: older files have no `goUntil` or `verdicts`. After 7 days a verdict is dropped, and so is another session's file. | now |

### Waiting

| | Rule | |
|---|---|---|
| T1 | A bare `wait` judges by the settings of the gate before it. Its own arguments win. | now |
| T2 | It holds the gate's pause at the gate's limit. A limit that rises because everyone stopped is not room. | now |
| T3 | The pause ends when the reset is due, when the readings move to another cycle (B4), or when usage falls under that limit. A window missing from the readings holds until its reset. One that never had a reset is over when it is missing beside others of its login: it was a refusal and no more. Room at the first look is exit 0, nothing printed. | now |
| T4 | If another window is full by then, it waits for that one in turn. | now |
| T5 | A reset further off than `--max-wait` is exit 20. At once, unless another full window (of those judged) resets within `--max-wait`: until that one has, the wait holds and judges every look as usual, because the login may be switched, or a session in doubt (W2) turn out to be on the other one. Of several such windows, the one that resets last; never past `--max-wait` from the first such look. Nor for a login that the computer left and that only may still count (W2): while it refused a request that was on its way, and for two minutes in which nobody has said which login it is now, or whether the sessions went along. A pause with no known reset ends with 20 too, after `--max-wait` of it. | now |
| T6 | Pacer unreadable at the first look is 2 or 4. Later, a wait holds for `--max-age`, then exits with that code; a refused token ends it at once. Only silence (E1's no answer) is held through for longer: in a pause whose known reset was at most `--max-wait` away when the silence began, until that reset, which then resumes (0). If another window was full at the last answer and has not reset by then, that one is held for in turn (T4), the same way; with no known reset it has `--max-age`. It asks all the while, and the first answer decides, an empty or refused one too: that has `--max-age` of its own. | now |
| T7 | `--through-next-pause` is silent until a pause, then waits it out. | now |
| T8 | `--until-pause` is silent until a pause, records it and exits 10. This is how several sessions on one login stop together: the level and the burn are the login's, so they include everyone, and every session's watch sees the same reading. | now |

### The login changes

| | Rule | |
|---|---|---|
| A1 | A wait looks up the session's login every time. It judges the new one: room ends the pause, a full window becomes the pause. With `--account` it stays. | now |
| A2 | Room after a switch is more than being under the limit: the window that paused (of several that were full, the one that resets soonest) must be below it by 20 minutes of the higher of both logins' burns, at least 5 points (`--resume-headroom`); exactly that is room, at the switch and while holding. A login without that window has room. The points are asked only where that window of the new login resets within 6 hours (whatever `--max-wait`): work that can go on soon anyway is not woken for one or two. With a later reset, or none known, being under the limit is room, as a bare `gate` has it. So with a `--max-wait` under 6 hours a wait can still end with 20 on a login where a bare `gate` says go: whoever asks for a short wait gets one. Points that were given are asked for whatever the reset, and none of a window that has ended (W7). | now |
| A3 | Pacer's windows can lag a login that changed in the last 60 s. `gate` looks again every 0.5 s for 5 s, then gives a GO of one minute and says so. `wait` judges nothing until they agree, for at most `--switch-grace`. | now |
| A4 | A verdict from before the default login moved is stale, unless it was for `--account`. | now |
| A5 | A pause records what a switch would do. With no switcher running: `possible` when another login has room, else `none`. | now |
| R1 | A switcher says it runs by a heartbeat, `~/.claude/pace/rotation.json` (`PACE_ROTATION`). If it has a target, a switch is `expected`, and a wait holds `--switch-grace` for it whatever the reset. | now |
| R2 | If it is holding, with a `nextRoomAt` before this login's reset and within 7 days: `later`. A wait holds until 10 minutes past it. | now |
| R3 | A heartbeat over 180 s old, 180 s or more ahead, or unreadable is no switcher. A wait tolerates that for 3 minutes. | now |
| R4 | If it is still on the login that paused, neither holding nor with a target, it has not answered that limit yet: Pacer can read a limit minutes before a switcher looks again. `pending`, and the gate says to wait. A wait holds 10 minutes from its first such look for a switch, or for R2, whatever the reset; then T5, saying that it did not answer. A sleep or a switcher that answers and goes back starts no new 10 minutes. On a login with room, or on another login than the one that paused, it changes nothing. | now |

### Work that waits for spare capacity

Somebody with several logins can name folders whose work runs only while another login still has a
real reserve ([`spare.folders`](settings.md#sparefolders-work-that-waits-for-spare-capacity)): large
work that can wait, so that what cannot always finds room. The program that switches the logins
says so in its heartbeat (R1), in two more fields:

- `"spare": true` or `false`: another login in its rotation holds a reserve. Of the login in use it
  says nothing: that one Pacer judges itself, by every rule above.
- `"nextSpareAt"`: when it expects that to be so, or `null`. It is shown, and nothing else.

Where nobody named a folder none of this is read, written or said. Of work that is in none, neither.

| | Rule | |
|---|---|---|
| H1 | Work is named when any of these is in a named folder, or is one: `PACE_FOLDER`, which the agents' plugin sets to the project folder of its session; `CLAUDE_PROJECT_DIR`; and the folder of the session's first request, by its transcript. The folder that the command was started in counts only where none of the three is known, as an agent's shell moves. Folders are compared part by part, as they are written and as their links lead, and in any case where the disk of the named folder takes any. What cannot be asked (a store that cannot be read, a daemon that does not say) is read from the settings file instead. Nobody can look where the session began then: work that says of itself that it is in none of these folders, or says nothing, is as at the last look, or as the verdict on file says, and is not named where there is none: a session's shell counts for nothing then. So it is where that file cannot be read either. | now |
| H2 | There is spare capacity while the heartbeat is fresh (R3), says `spare: true`, and its `active` names the login that Pacer has the computer on (compared as in R4). Not while that login changed in the last 60 s and its limits are still those of the one before (A3; in a `wait` and `gate --hold` for as long as `--switch-grace`). So after a switch by hand nothing is spare until Pacer knows the new login and the switcher wrote of it. | now |
| H3 | Everything else is none: no heartbeat, an old one, one that cannot be read or says nothing of it, a `spare` that is no `true` or `false`, a login that Pacer does not know. The work waits then: exit 10, and `status: paused`. That comes before anything that is said of limits, also where they cannot be read (E1, E2). A session with a login of its own (`--account`, `CLAUDE_CONFIG_DIR`, a token in its environment, or one it was heard on) is not the one the switcher moves: it waits unless `active` is that very login. An answer that came just after a switch does not make its login one of the session's own (W2). With spare capacity the work is judged as any other, up to the login's own limit, and no signal is no signal. | now |
| H4 | Such a wait ends by spare capacity alone, with room on the login in use by the rules above: not at `nextSpareAt`, a reset or `--max-wait`, not by a switch or one that is expected (A1, R1, R2), not by a silence (T6). `gate`, `gate --hold`, `status`, `wait` and its two other kinds agree. A limit's pause that stood before is kept beneath it, at the limit it began at (T2), and is what there is to wait for once there is spare capacity, if it did not end meanwhile. So one pause can turn from the one into the other and back. A `wait` of such work looks each minute, whatever its `--interval`, also while it waits for a limit or for a pause to begin. | now |
| H5 | A GO for this work is good for 60 s at most (`goUntil`), and its line says why. | now |
| H6 | The verdict of such a wait has `waitsFor: "spare"`, `nextSpareAt` where one is still to come, and of a limit beneath it `heldWindow`, `heldIdentity`, `heldAccount`, `heldPercent`, `heldLimit` and `heldResetsAt`. Every verdict of named work has `spareFile`, the heartbeat's path. For whoever knows only limits it names a window `spare capacity`, of no login and with no level, that resets a week from each look: no switcher takes it for a login that is full, and a plugin from before this waits on. It names no `roomFile`. | now |
| H7 | `status` looks again (S3) as soon as the heartbeat or the setting says otherwise than the verdict: a wait with spare capacity, a GO with none. A wait that was written in the last 5 s stands, as the gate knows of a login just switched to (A3) what `status` does not ask. A GO from before the folder was named is none of these: it stands until it ends, 15 minutes at most. | now |
| H8 | The line is `work in this folder waits until there is spare capacity on another login`, with `, expected around TIME` where `nextSpareAt` is still to come. It speaks of no limit, no login and no switch. | now |
| H9 | The agents' plugin waits it out with no process: it looks at the heartbeat's size and time every 6 to 8 s, and asks `pacer gate --hold` when that says otherwise than Pacer judged, again each minute while it does, and every 5 minutes in any case. While it waits for a limit it looks at the heartbeat too, so that the line under the prompt says what the work waits for now. | now |

What is not known makes the work wait, and never go on: one that waits a minute too long costs
less than one that takes the reserve of what cannot wait. Two things keep that from being for good.
Where the switcher says that there is some and Pacer has no answer for a quarter of an hour, the
plugin lets the work go on, as Pacer's own trouble does for any other. And where nobody writes
`spare` at all, `pacer doctor` says that such work never runs.

**A run that nobody sits at** (`claude -p`, the Agent SDK) waits as long as a session does: for as
long as Pacer says that there is none, and eight days from its last word. For a limit it waits six
hours at most and then goes on, as Claude may still answer it. Here it would go on into the very
reserve that its folder was named to keep. So something that starts a run every hour gathers runs
that wait, each a program of its own: have it ask first in the folder, `pacer gate`, and start
nothing at exit 10.

**A person decides.** What they type is done, and `/pacer-go` lets the work go on until Pacer was
asked while there was spare capacity again, for a day at most, or a limit stops it: that is another
pause. Setting `spare.folders` anew holds
from the next look: a minute for work that goes on, five for work that waits, and for work that
somebody let go on past a limit.

### No signal, and the rest

| | Rule | |
|---|---|---|
| E1 | No answer (three tries, 1 s and 2 s apart; a 5xx answer counts as none) or no windows yet is exit 2, for `accounts`, `report` and `json` too. No signal is not no budget: work goes on ungated. | now |
| E2 | A refusal (a 4xx answer) is exit 4, on stderr, at once. The verdict on file becomes `unknown`. | now |
| E3 | A bad argument is exit 1, on stderr, and writes nothing. | now |
| O1 | `report` prints a row per window; `json` the same for scripts. An estimate is written `42.6% est · read 42% 3m ago`, and `json` adds `livePercent`, `liveWholePercent`, `liveIsEstimate` and `liveAgeSeconds`. | now |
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
- `needs` names what the core lacks before stage 4 (`forecast`; `live` it has).
  A live value (`live`) is `used`, whether it is an `estimate`, its `basis` and
  its `age` in seconds, as the Mac app served them.

After a change to the Swift rules, `PACER_GATE_VECTORS=write make test
FILTER=GateVectorTests` writes every `expect` again. Without the variable the
suite fails on any difference.

## Where the core differs

- **Q14** (no vector) L3's 300 s is the Mac poller's slowest pace, and the Mac
  keeps it. The core uses the gap it sees between readings of that window, at
  most 300 s: a running session pushes readings faster, and padding for the
  slow pace would stop it earlier than needed on Linux.
- **A rounded reading** (no vector) Some sources round down or lag. What a reading can be too low
  by comes off L1's and L3's limit, so that it is often a point lower than the Mac's.
- **Room after a switch** (no vector) The Mac asks for A2's points whatever the reset. On
  2026-12-29 a switcher moved to a login at 97% whose week reset a day later: every wait ended
  with 20 for want of them, and the gate after it said go (#897). Held for a reset that far off
  the points are used by nobody for a day, and the session is over. So the core asks for them only
  up to 6 hours before the reset. A wait for a reset that nobody knows ends the same way, after
  `--max-wait` (T5), so that counts as far off. What is left is used once: when the login is full
  the gate pauses, and the next wait there ends with 20, as nothing but another switch makes room
  (`after_a_switch_a_wait_and_a_gate_agree` in `gate/tests/plain.rs`). O2's `near` stays: a login
  with less than the points is no room to move to.
- **All that was full before a switch** (no vector) A2 judges the window that resets soonest of
  those that were full, and the pause on file names one, the one that resets last. A wait that
  held through the switch knows the others. Whoever begins after it, a new `wait`, `gate --hold`
  or `status`, reads them at its first look: the windows of the login that was left are still
  among the limits, and count by the limit of now. So all of them say the same at one moment, and
  the file needs no list of its own, which another version would not have written (#900). A bare
  `gate` asks for no points, and writes its own answer.
- **No API to ask** (no vector) `PACER_API`, `PACE_TOKEN` and `PACE_SESSION_API` said where the Mac's
  app answers. The core reads its own store, so they do nothing, and neither do `--retries` and
  `PACE_RETRIES`, which are still taken. With 0 of them the Mac never asked, and said exit 2.
- **An option and its value** can be one word, `--cap=90`, which was a wrong option on the Mac.
- **Where limits come from** (no vector) The Mac asks its app. The core asks its daemon one
  question for each look ([`/v1/look`](api.md#v1looknowsessionbeganswitchedfolderonlysincefor)),
  which answers what the command would have read, from the store it has open and by the same
  code, about the moment the command names: every recorded case comes out the same to the
  byte either way (`recorded_cases_come_out_the_same_from_a_daemon_as_from_a_store`). The
  command then opens no store. Without a daemon, beside one of another program file (another
  build, or the one from before an update: every build says the same version) or of another
  data folder, beside one that does not answer within 400 ms, and for a program that began with
  a login it does not call its own (`PACE_BEGAN` without `PACE_OWN_LOGIN`: only the store and
  the keychain tell whose), it reads its store and the [inbox](inbox.md) itself, and never
  waits for a daemon: one that does not answer costs a fifth of a second more. While somebody else
  stores readings, or they cannot be stored, they count from where they wait. Nor does it
  have the daemon store first what it heard (`/?fresh`): each time that was a write, after
  which every answer is made again, and with a `pacer wait` in each session the daemon did
  little else. What the server says of the limits, and whose login is where, the daemon stores
  as soon as it hears it. What only a transcript tells (the model a session is on now, for
  `--model auto`; a session's first request) may reach a verdict up to five seconds late, the
  daemon's own pace: an agent that names its model is not affected.
- **What a session was last seen on** (no vector) The Mac counts every limit until a request tells
  what the session runs: after an hour of quiet the full week of another model paused the first
  turn (#902). Here a gate goes by the last model seen (W4), however long ago that was: the store
  has it when the daemon begins, before any transcript is read. Somebody can have chosen another
  since, and the request that asks is stored within five seconds, so it is looked for first. Where
  it is not found, as while the daemon reads a long history, a go is judged again after a minute.
  The title of a session and a request of an unknown place say nothing of what it runs. Without a
  daemon the last model seen can be of any time, and nothing would tell in a moment.
- **Which model a wait goes by** (no vector) The Mac asks once, as a wait begins, and keeps that to
  its end. So a wait did not notice `/model`, counted every limit when it began before the request
  of its turn was stored, wrote the pause of another model into the session's file, and went by a
  subagent's model where only that had asked (#909). Here a wait that nobody named a model, or a
  window, goes by the one that the session's own thread asked last (`ownModel` of a look), and asks
  for it at each of its looks. One that the gate before it was given counts as named (T1), to the
  end of the wait. Only a later request of that thread changes it: not one of a
  subagent, and not silence, since a thread that is stopped asks nothing. Then a pause for a limit
  that does not stop the new model is over (`the session runs another model now. Resume.`), and a
  full one of the new model is a pause. A limit of the whole login binds whatever the model is.
  Before it tells of a pause that hangs on a model's own limit alone, or writes it down, a wait
  that knows of no request of now looks up to 6 s for one, as a gate does, and so does one that
  would end at its first look. It does not for a limit that stops every model, while the login has
  just changed, or without a daemon. Where a model's own limit is full as well, a pause for spare
  capacity (H4) is told after that look. What nobody can
  know stays: a request is no news to a wait, so a model chosen under it counts from its next
  `--interval` on, and one that was chosen and has asked nothing yet does not count
  (`a_wait_is_never_worse_than_by_the_model_of_its_start` plays both ways against each other).
- **Whose request it is** (no vector) To the Mac a session runs whatever anybody asked in it in the
  last quarter of an hour. So with a subagent of another model at work, and for a quarter of an hour
  after `/model`, no model's own limit counted, and a gate said go at the one of the asker's own
  (#908). Here a transcript tells the requests of a session's own thread from those of its helpers,
  and only they say what it runs (W4). Nothing tells who runs a command: a subagent that does not
  name its model is judged by that of its session, where it was by several before, or by its own.
- **Whose a reading is** (no vector) The Mac asks with a login's own token. Here a statusline
  names no account, and the plugin none where the answers are kept from it. Such a reading is of
  the account its session was last heard on, until something speaks against it: its windows reset
  at other moments than that account's open ones, or the plugin says that it hears the session no
  more. Then it is of the one account whose windows reset when its do, or of a login that nobody
  named (`""`, then `unnamed2`). Two are one only if the longest window that either told of
  agrees. `engine/src/limits/logins.rs`.
- **A limit given back** (no vector) A session passes on the level its request was answered with,
  and a request can take ten minutes, so a lower level from a session is believed only once it
  stays lower for that long. A poll says the level of its moment: lower is believed at once. A
  poll is known by its source, the usage endpoint asked with any login's token (Claude Code's,
  the Desktop app's, one added by hand) or a switcher's (`ASKING_SOURCES`), never by naming no
  session: an old statusline names none. For ten minutes after a poll's fall, a session's level
  about as high as before it (within its rounding) is an answer from before the fall, and left
  out; what sessions say lower than that is kept, and one well above it is a climb, believed. A session's level is
  believed at once too where it is lower than every level of the twenty minutes before by more
  than its rounding and 3 points: on the owner's Mac no answer that came late was more than a
  point under (1,030 of 4,025 session readings, 2026-12-20 to 24). The rounding is each
  reading's own (its step and how far it reads low). The forecasts' windows, the live estimate and
  the early-reset alert believe by the same rule, and what is believed in parts is what one go
  would believe. On 2026-12-24 half of a week was given back and the gate paused ten minutes past
  the poll that said so. `domain/src/gate/told.rs`.
- **A level without a date** (no vector) An old Claude Code does not say how old the limits are
  that it draws again. Such a level can raise what is known, never lower it or end a pause. If it
  is of another login than the session's, both are judged (W2).
- **A model's limit that is only a number** (no vector) The server's answers number the models'
  own limits. An answer to a model says which is its, and that is remembered for good and for
  every account. Until then no model is paused for it, and the line says that a limit of one
  model is full and that Pacer does not know which. With no model named it binds, as everything.
  Where it can be only one, its name is taken from who lists all limits of an account, which is
  the server when it is asked and claude-swap, and not a session. That is when what each of them
  said last has one limit of one model of that length that ends then, no other number without a
  name does, and the model was never seen with another number. The two are then one limit: it has
  the name, and binds like any other of one model. This is worked out at each look and kept
  nowhere. With a second name or number, also one that does not say when it ends, they are two
  again. (`only_name` in `engine/src/limits/windows.rs`.)
- **A model's limit that two sources tell of** (no vector) has the level that was said last. A
  refusal stands when a list comes after it, as a list has no word on refusals; of two answers, one
  with the name and one with the number, the later says whether requests go through.
  After a reset a session tells of the next window by its number within seconds, and the name
  comes with the next list, minutes later. So the one is the next window of the other, under the
  name, where it is open and began after the other was last read, whichever of them that is. It is
  so too where a limit was given back before its reset: nobody may ask the model meanwhile, so its
  number would stop it until the old one. A list gives no time of reset for a window that nobody
  has used, which has not begun when it is read. Nothing that was said of the window before
  holds of the next, a refusal neither (below). One that had begun by then is another limit, and so is
  one of which nobody knows when it began. (`is_next` in `engine/src/limits/windows.rs`.)
  A number is one with a name only where every model that it was seen with is of that name. A
  limit can count a few together, and under the name of one it would not stop the others.
  (`are_all_of`.) One whose model nobody has seen (the exclusion above) is one with a name only
  where both end together.
- **A refusal and its window** (no vector) The server can refuse with no word on how much of a
  window is used, or on when it resets. That is of the window that was open when the answer came:
  the one that the levels are of, or the next, where that one had ended by then or the refusal
  says a later reset. Of the next one nothing else is known, so the refusal stands by itself, as
  a window at 100%; the level of the window that ended used to hide it, and the gate said go
  while the server refused (#899). It is one rule for the windows of an account and of a model.
  A refusal stands until the reset that it names, and with none for 15 minutes: nobody but a
  request can find out. Before that it is lifted by a request that goes through, or by a level of
  a window that began after it: after a reset, or where the limit was given back early. No list
  lifts it while the window is the same, also one that says that nobody has used it. The times
  alone decide, to the moment. So where the clock here is a second behind, a refusal in the first
  second of a window is over at once, and where it is ahead, one of the last second stands for
  15 minutes more. (`refused` and `settled` in `engine/src/limits/windows.rs`.) The alerts tell of
  levels: they pass over a refusal that stands by itself after a reset.
- **A wrong clock** (no vector) What came in before something else and has a later date is from a
  clock that was ahead. Once the clock is right it counts from where it came in. A clock that
  was set back and is put right later is not seen: what was said meanwhile keeps its early date.
  Only whose it was is told by when its window began, where that is later.
- **A session that nothing is known of** is judged on the login that is known, like on the Mac,
  and the verdict of its pause has `"newSession": true`. The agents' plugin lets its first
  request go, as the answer says whose it is.
- **A verdict that could not be written** (a full disk, a folder that cannot be written) is in the
  exit code all the same, and `gate` says in one line that no file has it. The agents' plugin
  believes a 10 without a readable file, or with one that is older than its question: a pause of
  which neither the limit nor the reset is known. Its wait ends with `pacer wait`, which judges for
  itself, and after six hours at the latest. Whether Pacer knows the session is not known then
  either, so a first request goes.
- **A clock that is set back** while the plugin waits or leaves Pacer alone: what it heard later than
  now counts for nothing, and it asks again at once.
- **A computer that sleeps during a wait** (no vector): time is measured against the clock on
  the wall, 2 s at a time at most, as a sleep of the system does not count while the computer
  sleeps. Beside a daemon the daemon does that, in one thread for every wait there is, and a
  wait itself sleeps until it is answered; without one each wait sleeps 2 s at a time. So it
  looks again when there is news about the limits (as soon as the daemon has stored it, and
  within 2 s without one), every `--interval`, at the reset it waits for, and within 2 s of
  waking. A reset that came between a look and the rest after it is not rested for: it looks
  again at once. A look judges its limits at the moment they were read, not at a later one.
- **What is news to a wait** (no vector): a reading of a limit or a word on who is signed in
  that the store has since the last look, and without a daemon whatever came to the
  [inbox](inbox.md). Not a request: nearly all that is ever stored is requests, several a second
  while agents work, and a wait in every session that read all limits again for each was most of
  what Pacer cost (30 of them took 17% of a core). So what only a transcript tells (the model that
  the session runs) reaches a wait at its next `--interval`. Nor anything else that is stored and
  is no reading and no link to an account, as what a daemon finds in a folder that a session
  works in: it looks there of its own accord, and each such record had every wait look at once,
  with all its later looks as much sooner (`only_readings_and_links_are_news_of_the_limits` in
  the store's tests). With a daemon the inbox is not looked
  at between two looks: the daemon takes what comes within seconds and stores what says something
  new, and most messages say again what was said. A daemon that stops is found at the next
  `--interval`, and each look reads what waits in the inbox all the same.
- **A wait asks once for each change** (no vector): beside a daemon it asks for its look, and
  then once more, saying what it saw and how long it rests. That is answered when something is
  stored that limits or logins are read from, or when its time is up, with the next look in it;
  until then the wait does nothing at all, and has no store open. It takes that look while it is
  less than a second old, and asks one of its own otherwise
  (`a_wait_does_not_go_on_by_what_it_was_told_over_a_second_before`), and only while a
  switcher's heartbeat says what it said when the wait asked (the login, and whether it is
  fresh): where the machine went to another login meanwhile, it asks a look of its own too
  (`an_answer_asked_for_before_the_switcher_moved_is_not_the_next_look`). A daemon that ends
  closes the connection, and the wait goes on by reading the store. One that hangs is found out
  3 s after the rest that the wait asked for is over, and the wait reads the store from then on.
  A wait asks for 57 s at the most, and waits a minute for the answer: a longer rest, as of
  `--interval 3600`, asks again, and a daemon that hangs keeps it from the store no longer
  (`a_wait_goes_on_by_itself_when_the_daemon_it_waits_at_is_gone`).
  Where a wait asks only whether there is news (`only=mark`) and gets no answer in 400 ms, the
  store's own mark tells, as the store tells everything that a daemon does not: an answer that
  is late is no news, and no look comes sooner for it
  (`a_daemon_too_busy_to_say_whether_there_is_news_has_told_of_none`). The inbox tells too,
  where what is told waits while that daemon stores nothing: anything left there since its last
  look is news, as where no daemon runs (`a_wait_sees_what_is_told_while_the_daemon_does_not_say`).
- **A wait and an update** (no vector): the daemon ends when its file is replaced, and the service
  starts the new one, from which a wait that has been running since before takes nothing (above).
  So the wait goes on as the new program: in the same process, with the same words, variables and
  output, and nothing is printed at the change. It does that only where another file lies at the
  place it was started from, **and** the daemon that keeps its store runs that very file. That a
  file changed proves nothing: it can be half a copy, or one that this computer refuses to start.
  That the daemon runs it proves that it starts. The place is the one that it was called by, so
  that a link is followed to where the update pointed it, or else the file that this led to at its
  start. It asks before each look; those between the end of the old daemon and the first answer of
  the new one are read from the store. Each file is tried once: where the system refuses it, the
  wait goes on as it was, and reads the store. So does one that was started by a path in a folder
  of that version alone, where no other file ever comes. `gate` and `status` are over in a moment and
  do none of this.

  What it knows and its words do not say goes along in one variable, `PACE_WAIT_GOES_ON`, as JSON
  with a version. It has no path and no secret in it, and only the process that it names takes it,
  not one that this starts:

  | | |
  | --- | --- |
  | What it was asked | Every setting as it began by it, with what it took over from the gate before it (T1): the limit, the margin, the window, the login, the points of `--resume-headroom`, the model and how that was found; `gate` or `informed`; who started it (`--end-with-parent`); whether its work was in a named folder at the last look (H1). |
  | Until a pause comes | When it began, from which `--max-wait` counts; whether Pacer ever answered, and how many answers in a row did not come (T6); that the named window was found (W5). |
  | Out of a pause | Whether the pause of `--through-next-pause` has come (T7). The pause: its window, login and level, the limit it began at (T2) and its reset, or since when it stands with none (T5). A full window that resets sooner, and since when it holds for that (T5). What else was full at the last look (T4, A2), when that was, and since when nobody answers (T6). The last burn of each window of each login (A2). The model it judged by (W4). Of the switcher the last fresh heartbeat, and since when it waits for a switch, for its next room or for its answer (R1 to R4). Whether it waits for spare capacity, or did (H4). |
  | What it has said | The pause, a limit that rose, a login that moved, a next room, a switcher with no answer: none of it is said again. |

  Everything else each look finds out anew. What the last look read stays behind: where Pacer is
  silent from the update until the pause is over, the verdict written then names no login, as that
  of a wait that began in the silence. The words that a wait was started with are read first, so
  **no word of `wait` is ever taken away or made stricter**: that would end every wait that runs
  with it (`what_a_wait_was_ever_started_with_is_still_read`). **What one version wrote, every later
  one reads**: a field keeps its name and what it means, one that is added has a usual value, and
  one that is not known is passed over (`what_the_first_version_left_is_read_for_good`). A program
  that cannot read it, as a build from before there was any of this, begins as a new wait does, by
  the verdict on file: it may say the pause once more, and counts `--max-wait` from then. Every
  recorded case with a wait in it is run once more with an update before each look, and comes out
  the same to the letter; the random ones of `pacer-domain` lose nothing on the way; and the real
  programs do it in `tests/goes_on.rs`.
- **Many waits at once** (no vector): each rests a little less than its `--interval`, down to
  three quarters of it, and looks up to 2 s after the reset it waits for, by a number of its own.
  So the waits of thirty sessions do not all look, and all go on, in the same instant. News of a
  limit all of them hear at once, from the daemon's one thread, one after the other: about one
  instant, and what a look says to everybody (the limits, the logins, the mark that was read
  before them) is read once for all of them. Each one's session is read for it. One that
  waited and asks up to a quarter of a second later, having seen something older, as when
  news came in two parts, is told the same about that instant while nothing more was stored
  that a look is read from (`who_is_answered_with_others_is_told_what_it_would_be_told_alone`).
  A wait takes such an answer for its next look when it is less than a second old, and asks
  for a look of its own otherwise.
- **A wait with no process** (no vector). Where the daemon runs, the agents' plugin waits inside
  Claude Code, and starts no `pacer wait`: thirty paused sessions were thirty waits, 15 to 18 MB
  and some 1,800 wake-ups an hour each. The daemon keeps `room.json` in the data folder (mode
  600, written beside and renamed, and only when a line in it changes):

  ```json
  { "version": 1, "rev": 7, "logins": [
    { "account": "acme0001-main", "active": true, "room": false, "full": [
      { "window": "session", "label": "5h", "models": "all", "limit": 94.0,
        "percent": 96.0, "refusing": false, "until": 1767625200000 } ] } ] }
  ```

  A login has a line when it has limits or the computer is on it (`active`: signed in here, where
  that is known). `full` is each window that work waits for, by the rules of a bare `pacer gate`
  (L1–L5, W7: a live estimate counts, of every window as in `/v1/limits`, and a due window does
  not): `window` is its `tripIdentity`, `models` `all`, the models it counts, or `unknown`; `until`
  when it resets, in milliseconds since 1970. It is held as a wait holds a pause (T2, T3): from the
  first time it is full until it is used less than the lowest limit it was full at since, it
  resets, or a reading of another cycle says it did; one that nobody tells of any more holds until
  its reset. `percent` is how much of it is used, cut to a tenth, so that a pause that began at a
  higher limit than `limit` sees its own room. `rev` goes up by one with each change. With the time
  alone it changes only at a held window's reset; where a live estimate holds one, as that
  estimate stops counting, 15 minutes after its reading (L5); and as a refusal that named no
  reset is over, 15 minutes after it. It is looked at then. At rest it is
  not written, but touched every 5 minutes while it holds a window, so that a session can tell a
  file that is kept from one that nobody keeps. It stays when the daemon stops, and the next one
  goes on from it, so that an update wakes nobody. A look or a write that fails is made again after 5 s, then every minute, and said
  once in the log; a fault in the thread that keeps it starts the keeping again from what the file
  says; and the look of every hour puts back a file that somebody took away.

  While the daemon keeps it as it should be (written since it began, and neither its last look nor
  its last write failed), `/` says where it is (`roomFile`, at the socket only), and so does each
  look it answers ([`/v1/look`](api.md)), and a gate that pauses beside it writes that into the
  verdict of the pause (`"roomFile"`). The plugin waits on
  the file that the verdict names, and on no other: with none, as beside an older daemon, it runs
  `pacer wait`. It uses it for a pause only where it holds that pause as its wait would (the window
  of the gate's `tripAccount` and `tripIdentity` is in `full`, at a `limit` no higher than the
  gate's `tripLimit`), within six seconds of the pause, and only for a reset within the longest
  wait. Then it rests on Claude Code's clock and looks at the file every 6 to 8 seconds, by a
  number of its own: its size and time, and only when they changed what it says. At a new `rev`
  that may mean room (the window is not in `full` any more, `percent` is under `tripLimit` and the
  server does not refuse, `until` is another cycle's, the line is gone, or the computer moved to
  another login than the pause's, whichever it was on before) it waits up to 2 s more, then asks
  `pacer gate --hold` once. While a session that goes along with the computer's login is held on
  another one than that (W2), it asks with no news too, every minute for 5 minutes after the pause
  began or the computer moved, and every 5 minutes then: that Pacer is sure by now changes no line
  of the file. That is one look of the wait that holds the pause on file (T2 to T4, A1, A2): room
  is only what that wait would call room, as a limit that rises because everyone stopped is not,
  and a pause that stands is written down again at the limit it began at. It knows what that
  wait's look before would have had full, the windows of the held login by the limit of now, so
  that after a switch room is judged on the one that resets soonest (A2), not on the one that the
  pause is named after. While the login moved
  and nothing of the new one is read (A3) it has no answer (exit 2). Every look that the plugin
  makes while a pause stands is one of these, also at a tool's result or a prompt: a bare gate
  judges by the limit of now. With no change of the file for 15 minutes, 2 more or less, not even
  a touch, nobody keeps it: the pause goes to `pacer wait`, and nobody is asked. Only the gate ends
  the pause: room ends it, another pause is waited for in turn, on the file that its verdict
  names. A gate with no
  answer before the reset (exit 1, 2 or 4) hands the pause to `pacer wait`, which judges that by
  its own rules. `--hold` with no answer leaves the pause on file, also one for want of spare
  capacity (H4), not `unknown` (E2), so that the
  wait holds it at its limit (T2), and the plugin tells the wait when Pacer last answered for it
  (`PACE_WAIT_ANSWERED`, in milliseconds since 1970): a first look with no answer is then a miss
  of a wait that was answered (T6), with `--max-age` of patience and silence held until the
  reset, not the end of it. Such a wait never heard what else was full, so silence at that reset
  is no room for it either: it holds `--max-age` more, as at any miss, and then ends with no
  answer (2), which the plugin tells as Pacer that can no longer say. At the reset the plugin asks
  after 30 s whatever the file says, and no answer then ends it (T6), unless the file still holds
  another window of that work which has not reset: the pause is then taken onto that window, at
  the level and the reset that the file has for it, and waited for in turn here (T4); of several,
  the one that resets last. Pacer's next answer says the same, as the wait that holds the pause
  on file finds that window full once the first has reset. Where there is no file, it cannot be
  read, it does not hold the pause, it goes away, the daemon's socket beside it is gone at two
  looks for it 30 s apart, or the gate disagrees with it or names no file, the plugin runs `pacer
  wait` as before, which judges by the gate's file. After a switch that A2 holds, the file does not
  hold the pause: it has the new login's window under its limit, and not the room that A2 asks
  of it, so that wait is a `pacer wait`. `pacer doctor` says which of the two a paused session
  does here. The plugin keeps the pauses in the session's state (`$.state`, its contract in
  `types/index.d.ts`), so that a reload of it, which starts it with no timer of before, waits out
  again those that it was waiting out, either way, and wakes the session as it would have, also
  where the pause ended a moment before. A run (`claude -p`) keeps there when it began, too. That
  state is of the process, and gone with it; the next bullet is about one that dies. Thirty sessions
  paused, on a copy of a real store: no process, a twentieth of the CPU, and woken 6 to 15 s after
  the reading that freed them, against 4 to 64 s ([`cost.md`](cost.md#waits-with-no-process)).
- **A paused session whose process dies** (no vector) is still paused when it is resumed. While a
  session at a prompt waits to be woken, the plugin has that in its store (`$.store`, a file that
  all sessions share) under the session's id: the model, since when, until when, whether it waits
  for spare capacity, which process waits (its number, and when `ps` says that it began), and, every
  5 minutes, that it is still there. It is gone when the pause is, what is older than 8 days is
  taken away by the next session that pauses, and one that is not paused reads there once as it
  starts and once as it ends, and writes nothing. Where the store refuses, or `ps` says nothing, it
  is asked again each minute, five times in all.

  Claude Code keeps the id over `--resume`, `--continue` and a background session that its
  supervisor starts again, and does not tell a plugin which of them it was. So the process that
  finds a pause under its id takes it, if the one that wrote it is gone: of several at once only one
  does (`ifVersion`), and the others hear of a pause at the result of their first tool, as does a
  fork, which has an id of its own. It believes nothing of it, and asks `pacer gate --hold`:

  | The pause | Pacer says | The session |
  | --- | --- | --- |
  | the last process was there up to 15 minutes before | a pause | is paused, as its line says, and is woken when there is room |
  | the same | room | is woken now |
  | longer ago, and its limit has not reset | a pause | is paused and woken, as above |
  | the same | room | starts nothing. The line under the prompt says that the pause is over, until somebody writes |
  | longer ago, and its limit has reset, or it waited for spare capacity | is not asked | starts nothing, as above, also where a limit of now is full |
  | any that it is asked about | nothing, as on a computer that has just started | asks again each minute, for as long as the pause can stand; then as with room |

  A supervisor is back in seconds and a computer in minutes; who opens a session later may only want
  to read it. Spare capacity comes and goes with no reset to go by: after those 15 minutes nobody
  knows whether there was some meanwhile, and the pause is over. Whoever writes then hears of what
  stands at the result of the first tool.

  A pause is kept only over an end that nobody chose at the prompt: a crash, a kill, the computer.
  Claude Code says `other` of a window that was closed and of `claude stop`, as of a kill, so that
  these count as one. `/pacer-go`, a stopped turn, `/exit`, `/clear`, `/resume` to another session
  and this plugin turned off take away what the store has of the session, but not what another
  process of it that still runs is owed. So does a run (`claude -p`) that resumes the session, as it
  starts: the work goes on there.

  What a process that died has left can stay there unseen, and is judged by the next one that starts
  with that session. `/resume` inside a running session does not look for it, as nothing starts
  there; it is taken away when the session ends there, after a closed window only if something was
  sent, and not where that process is killed too. An older version of this plugin knows nothing of
  the store: after a time with one, what was there before it is judged like that as well. Where the
  store refuses for good, there is no `ps` or Claude Code is older, the pause ends with the process.
- **Work that waits for spare capacity** (no vector; H1 to H9) is of the core alone. The Mac's
  program never read `spare`. `gate/tests/spare.rs` plays each rule on the recorded cases' clock,
  and `tests/spare.rs` with the real programs.
- **A session that was resumed** is a new program. It has the login that was there when it began,
  and W2's doubt is only about one that still runs. The agents' plugin says when a run
  (`claude -p`, the Agent SDK) began, in `PACE_BEGAN` (milliseconds since 1970), and with
  `PACE_OWN_LOGIN` that it has a token in its environment. What the session was heard on before
  `PACE_BEGAN` is then of another program. Without these nothing is different.

  | The run that began | Judged on |
  | --- | --- |
  | was heard since | that login, as ever. W2, if the machine's changed after it was |
  | with the login file of before | it: at its limit the run waits |
  | with another login file, whose name and limits are known | this one only: it goes on if that has room, and waits for *its* reset if not |
  | while nobody looked, or before the file changed | nothing tells: as before |
  | with a login whose name or limits nobody heard yet | nothing tells: as before, until they are heard. A wait sees that (A1) |
  | with a token in its environment | nothing tells: as before |
  | on a Mac with the login in its keychain | as with a file, where the daemon may read that ([online](online.md#the-keychain-of-a-mac)). Else nothing tells |
  | with no login file, an encrypted one, or `pacer online limits off` (then none is read) | nothing tells: as before |

  *As before* is the login that the session used last, with W2: a wait too long is better than a
  go at the limit. The verdict of its pause has `"loginFromBefore": true`, the line says whose
  limit it is, and the plugin's says the way out: `--fork-session`, which makes it a new session.
  Whose a login file is, is known by the mark of its token or of its sign-in
  ([what the daemon keeps](online.md#logins)), compared when the gate is asked: an old answer of
  the daemon is never taken for the login that is there now. It must also be sure that it was
  there when the run began: the file is older, or the daemon looked since.

  **A token in `CLAUDE_CODE_OAUTH_TOKEN` is not told from another.** Claude Code takes it out of
  the environment of what it starts, gives plugins a name for the login that is another one each
  time, and shows the same to both kinds. The plugin could read the token and pass on a piece of
  its hash. It does not: it looks only whether there is one. So `claude -p --resume` with another
  token waits for the login of before, at most six hours, and says so.
- **W5** A window is looked for at the first look of a wait only. Later it can be gone, because it
  ended and nothing was asked since. Not even then when the wait holds the gate's pause of that
  window (T2): the gate found it, and it can have ended before the wait first looks, as when the
  computer slept between the two.
- **T1** A wait inherits nothing from a gate that was refused (E2), as by a typo in `--account`,
  but the settings of the one before.
- **Times** are told to the minute after two seconds more: 4:59:59 is 5:00.
- **After an update** that changes prices the store counts its costs anew. A gate
  does a part of that, a fraction of a second, and leaves the rest to the next.
