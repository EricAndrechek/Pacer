# What Pacer tells its makers

Crash reports and usage data: what the list in [`docs/telemetry-plan.md`](../../docs/telemetry-plan.md#linux)
says, and nothing else. `crates/reports` is what a message may hold, how it is cleaned, kept and
sent; `crates/pacer/src/reports` is what knows this program. Not to be confused with
[telemetry](telemetry.md), which is what Claude Code tells Pacer and stays on the computer.

**Two switches, both on unless somebody turns them off** (decided, as on the Mac): "Crash reports
and performance" and "Usage data". `pacer setup` says so before it asks for a yes to a service.

| | |
| --- | --- |
| `pacer telemetry` | what is on, what is in it, where it goes |
| `pacer telemetry show` | the next message of each kind, as it would be sent |
| `pacer telemetry off`, `crashes off`, `usage off` | both switches or one, for every shell, the service and the app. What waits for it is deleted before the command ends |
| `PACER_TELEMETRY=off`, `DO_NOT_TRACK=1` | both, whatever the switches say, for what is started with it |
| a build without addresses | sends nothing, writes nothing down, and says so. That is every build but our releases |
| `--no-default-features` | has none of the code (`cargo xtask check`) |

**The switches are settings,** `telemetry.crashes` and `telemetry.usage`
([settings.md](settings.md#telemetrycrashes-and-telemetryusage)), for every computer of the
person's, so they are in [the settings file](settings.md#the-file) too: a no in somebody's dotfiles
holds on the next computer from its first start. `pacer telemetry off` and the app's switches
change them, and so does a line of the file. What is said there is also kept in `switches.json`
beside the store (below), as it must be readable when the store is not, and before anything else in
the daemon is: the daemon and every command that changes a setting keep the two the same.

**Where nobody can say which came first, a no wins**
([settings.md](settings.md#telemetrycrashes-and-telemetryusage)). A switch is turned on only by
somebody who does that: the app's switch, `pacer telemetry … on`, a `PUT` of `true`, or a `true`
typed into a settings file that Pacer saw say otherwise. A `true` in a file that Pacer has no
record of is not taken in; a `false` is, over a yes in the store too. Nor is a `true` that a file
Pacer wrote had before, put back after a no, as an older copy from dotfiles or a backup would be:
it stays off, and `pacer config` says how to turn it on. And at the first look of a
daemon or a command, a no in the copy that the store has not heard is stored: where the store has
no word of that switch, as with a copy from before the switches were settings, or where the copy
was written after the store's yes, as by an older Pacer after a downgrade or when the store could
not take an "off". Later in the same daemon it hears every change of the store, so a no in the copy
against a yes that did not change is left off until the store says something new of that switch,
and stored at the next start.

**A variable is true for one process, and the switches for all.** Only the service sends, and
nobody's shell decides what that has. So `pacer setup` turns both switches off when it sees one of
the variables, in its shell or in a service of an earlier Pacer, and says so. It does not pass them
on: `pacer telemetry on` would then do nothing. `pacer telemetry` and `show` ask the daemon with
which variable it was started (`reportsOffBy` of [the API](api.md)), and say what that one does, not
what their own shell would.

## In the Mac app

The program in Pacer.app tells of itself like the one on Linux: its own crashes and problems, how
commands ran, a day's use. The app tells of what only the app knows, and neither passes on what the
other says. So an engine that falls over while the app is closed is heard of, and nothing is counted
twice. `installed` is `app` there, and every message has the app's version too (`app_version`): the
number of this program says nothing of which release of the app it came with.

**The app shows the switches for both**, in its Settings under Privacy, and changes the settings,
as every other door does. What is started with `PACER_ASKED_BY=app` is not counted among the
commands that ran.

**Where nobody turned a switch, it is on,** in the app as everywhere else (decided), and nothing
that nobody turned is ever written into the settings as if somebody had: it would travel to the
next computer in the settings file as a "yes" that nobody said.

**But until the app has carried its own switches, nothing is sent and nothing is noted.** Somebody
may have said no to an older app, which kept its switches itself and only the app knows, and macOS
may start this program before the app has run once. So the program in an app sends nothing until
the app's first start of a build that keeps them in the settings has written each no that was said
there into the settings, or found that there was none, and then said so
(`PUT /v1/reports/carried`, at the socket alone; a file `carried` in `reports/` keeps that). Only
a no that somebody said in the older app is carried, whatever the settings say already, as nobody
can tell which came first; a yes is not, and where it has no word, nothing is. Nor is a switch that
somebody turns in the app while it carries: theirs is the later word. Where the older app ran again
and its switch says no again, the next start of the app carries that too. A crash from before that
moment is not told later either. Meanwhile both are off, also one that somebody turned
on, as a no that only the app knows may be the later word, and `pacer telemetry`, `pacer config`
and `/v1/settings` say so.

**An "off" holds at once.** The daemon turns the copy beside the store off, and drops what waits
under it, before it answers the one who turned it, whichever door that was, also while it is busy
with the settings file, and also when the store cannot take the change then, as when somebody else
holds it for longer than the daemon waits: it answers 503 then, the copy stays off, and its next
start stores the no (above). The app keeps its own copy off from the click on, also across a quit,
and sends nothing that the engine says is on until the engine has stored its "off". It asks again
every 45 seconds until then, and while the engine does not answer at all it runs `pacerd telemetry
crashes off` (or `usage off`), as at a terminal; one that has not ended in 30 seconds is stopped,
and asked again as any other. Only a later word of the engine's for that switch,
as one typed at a terminal after the click, takes an "off" back that the engine has not stored.

At a terminal `pacer telemetry` says what is so, and `pacer telemetry off` turns them off in the app
too. `pacer setup` turns them off where it sees `DO_NOT_TRACK`, as on Linux.

## Who sends

Only the daemon, on a thread of its own that needs the store for nothing but a day's numbers: so it
can say that the store cannot be used. A command waits for nothing and opens no connection. It
leaves a line in `reports/noted.jsonl` in the data folder, and only where a daemon made that folder.
The file stops growing at 96 KB, and for how commands ran at 48 KB, so that a crash still fits.

| In `reports/` | |
| --- | --- |
| `switches.json` | a copy of the two switches, as they must be readable when the store is not |
| `state.json` | what waits, what was told today, the numbers for the next day's message, the random id |
| `noted.jsonl` | lines for the daemon |
| `sender.lock`, `state.lock` | one sender, and one who changes `state.json` at a time |
| `carried` | in an app: it has carried its own switches into the settings (empty) |

The id is made by chance for this alone, sent with every message, and unrelated to the store's and
the computer's. Turning usage data off deletes it, and the next one is another.

## How often

- It looks once a minute at its own files. That is all that happens on most days.
- A crash at once, ten a day. A kind of problem once a day, but for `Model has no price`:
  once for each model, ever, and only after a price list fetched since the model's first request
  still lacks it. A day's use once a day, for the last
  whole day, and not in the first ten minutes: whoever turns it off after setup has sent nothing.
  A hundred events and 20 times `pacer feedback` a day. Days are counted in UTC, also across restarts.
- What was not taken waits: five minutes, then twice as long each time, up to an hour, and as long
  as the server asks. Both servers have a pause of their own. After a week it is deleted.
- A message is written down before it is sent and has its id from then on. Killed between sending
  it and noting that, the daemon sends it once more with the same id, and both services keep one.
- A daemon that crashed soon after its start waits up to ten seconds at its next start until that
  is told. Otherwise one that always falls over would never tell it.

## What cannot be in a message

- A message is built from `words.rs`: closed lists (what is not on one is `other`), and texts with a
  strict form (a version, the name of a field, a function of ours, a file of ours). There is no type
  for a text from outside. Model names are those in our own price list.
- **The one exception is what somebody says with `pacer feedback`.** They wrote it to us and are told
  where it goes, so it is a text, up to 4,096 characters. What says who they are or opens a door is
  taken out (`scrub.rs`: emails, home folders, keys, ids), when it is written down and again when it
  is sent, and the same in the link that files it as an issue. What they say of projects and commands
  stays. `--local` and `PACER_FEEDBACK=local` keep it on the computer, where all of it is in
  `~/.claude/pace/feedback.jsonl`.
- What went wrong in a panic is said by a fixed sentence for what the language says itself, and for
  everything else only by the place in our code: a message can have somebody's data in it.
- Everything goes out through one function for each server, and both clean every text once more
  (`scrub.rs`, the Mac's rules and their tests, and paths and ids besides).
- The address of who sends reaches both servers, as with every connection. PostHog is asked to make
  no place and no person of it (`$geoip_disable`, `$ip`, `$process_person_profile`).

`crates/pacer/tests/reports.rs` puts a marker into everything that is a person's, runs the daemon
and the commands, and looks for it in every byte that two stand-in servers got.
`install/test/reports.sh` does it with the released program in containers.

## A release

`install/build.sh` takes `PACER_SENTRY_DSN`, `PACER_POSTHOG_TOKEN` and `PACER_POSTHOG_HOST`. They are
no secrets: anybody can read them in the program. `core-release.yml` gets them from the GitHub
variables `CORE_SENTRY_DSN`, `CORE_POSTHOG_TOKEN` and `CORE_POSTHOG_HOST`, and writes what
`pacer telemetry` says into its summary.

The program keeps the names of its own functions (`install/names.sh`), or a crash could not say
where it was. That is 1 % of its size. The functions between two of ours have no names.

For the Mac app `install/build-mac.sh FOLDER both release` takes the same three, from the same
variables, and the app's version as `PACER_APP_VERSION`. It stops when one is missing, and without
the word `release` it takes none of them, whatever is set: every other build sends nothing. The
linker keeps the names there, a few more than are ours, for 1 MB.

## Not told

A program that the system ends by a signal: out of memory, or a fault in SQLite's or the TLS
library's C code. Only a panic in our own code is noticed. On a Mac with the app, macOS writes a
report of it, and the app sends that (`CrashReportForwarder`), but not one of a program that ended
because of a panic, which is told already.
