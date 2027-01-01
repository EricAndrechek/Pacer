# What Pacer costs, counted

`crates/pacer/tests/cost.rs` holds the engine to budgets of what it does: the statements it runs
on its store, SQLite's steps for them, the tables it reads whole, the pages it writes, the bytes
it reads and writes, the files it opens, the threads it has and what reading its history asks
of the allocator. Counts only, never a time: a time
changes with the load of the machine, and CI's runners have no counters of the processor. A
count is the same on any computer, so a change that makes something a hundred times dearer fails
a test, as the table scan of a take-in did not (it passed every test there was).

```sh
cargo test -p pacer --all-features --test cost -- --nocapture          # each count, as `cost:` lines
cargo test -p pacer --all-features --test cost -- --include-ignored    # and the ones that wait
```

They run in CI's Linux job with the other tests, once: the file is for the build with `online`,
and the tests of `pacer` run a second time without it. The Mac job on `main` runs what is not
Linux's alone. All of it takes about 20 s on 8 cores.

## The store they run on

A store is made once in a run, from facts of the sources' own making: one request of each model
read by the real transcript source, and one message of the plugin read by the real inbox, then
each many times over with other ids, times and numbers. 200,000 requests in 1,000 sessions over
120 days ending now, in 60 folders, of four models in the shares of a heavy user; 6 accounts with
3 limits each, a message of each account every half hour, 100,000 readings and 33,330 links in
all. 52 MB, made in about 10 s. A test works on its own copy. A tenth of it is made only for the
tests that compare.

## How it is counted

- **The store's statements** (`pacer_store_sqlite::testing::cost`, with the store's feature
  `testing`, which only tests turn on). Every connection is opened through `file.rs`, and there
  SQLite's trace hook is put on a connection that is counted: what each statement did, from
  SQLite's own counters. A `Meter` counts one store's folder in this process. In a program that
  a test starts, the variable `PACER_TEST_STORE_COUNTS` names a file that gets a line for each
  statement: the thread, steps, rows read whole, rows given, sorts and the statement.
- **Steps** are `SQLITE_STMTSTATUS_VM_STEP`: a few for each row a statement looks at, whatever
  it gives. **Rows read whole** are `SQLITE_STMTSTATUS_FULLSCAN_STEP`: rows gone past in a table
  read from one end.
- **Plans**: `EXPLAIN QUERY PLAN` of each statement, and what it reads from one end.
- **Pages written** are the frames in the store's log after it was emptied.
- **Threads** come from `/proc/<pid>/status`, Linux only.
- **Allocations** (`pacer_platform_native::memory::counted`, with that crate's feature `testing`).
  The test program's allocator is the system's with a count beside it for each thread: how often
  a piece of work asked for memory, how many bytes, and the most it held at one moment over what
  it held when it began. Of the test's own thread, reading a store it opened itself: a program
  that a test starts is not counted, and neither is what SQLite allocates. The same number on a
  Mac and on Linux.
- **Bytes and files** come from `strace` on Linux, where it is there; without it those tests say
  so and count nothing. The daemon keeps its memory private (`keep_memory_private`), so that its
  counters in `/proc/<pid>/io` are the system's to read, and no other program, `strace` included,
  can read the names of the files it opens: of the daemon only the number of files is counted.
  A cold read is counted of `pacer usage`, which reads a history first as the daemon does.

## The budgets

A budget is twice what was measured on 2026-12-24, from three runs on a Linux box. What waits for
a workstream is a test that is ignored, with the number of today in its reason.

### Taking in

| What | Counted | Today | Budget |
| --- | --- | --- | --- |
| A request of a session the store knows | statements; steps; pages written | 51; 301,497; 9–12 | 102; 603,000; 24 |
| A first request of a session | statements; steps; pages written | 52; 664; 16 | 104; 1,400; 32 |
| A message of the plugin (a link and 3 readings) | statements; steps; pages written | 59; 807–1,377; 18 | 118; 2,800; 36 |
| A round of 30 agents' answers taken in (a tool result, two unfinished copies and the finished answer each) | statements; steps; pages written | 778; 21,567; 52 | 1,700; 45,000; 100 |
| Every statement of the fill and of those | reads a table that grows with the history from one end | 86 statements, one does | none but the one known |

**What agents write between two looks is one commit**
(`a_few_lines_in_many_transcripts_are_one_batch`, 2027-01-01). A commit writes every page it changed
whole, and a dozen of them are the same whatever is in it, so what goes to the disk follows the number
of commits. Several transcripts with news were read by several threads, each of which handed over a
batch: on a Mac with thirty sessions a look every five seconds was five or six commits, together some
100 kB a second while agents work. Now one thread reads unless there are 4 MB or more to read
(`Readers::A_LONG_HISTORY`), and what agents send by themselves is stored with the first few things
read of the same look. Not a reading of a limit or whose login is where, for which a gate may wait
(`cannot_wait`): that is stored before anything is read, as is all that was sent when Pacer ends.

**Waits for workstream 3** (`core/take-in-reads`): a take-in reads no history it does not need,
and as much of a long history as of a tenth of it. Today a request reads every reading
(`Readings::unheard`, `session = ?1 AND open = 2` against an index that is only of open ones):
301,497 steps and 99,992 rows read whole, against 30,807 steps with a tenth of the history. When it
lands, `SCANS_KNOWN` loses its one line (the test of plans says so), the test is no longer
ignored, and the budget of a request goes down to twice its new count.

### Answering

Asked of a daemon on that store, by the threads that answer (`GUEST`), first and again at once.

| Route | Statements, first; again | Steps, first; again | Budget |
| --- | --- | --- | --- |
| `/` | 0 | 0 | 0 |
| `/v1/accounts` | 1,453; 184 | 339,419–341,057; 3,264–4,902 | 2,910; 370 / 690,000; 9,900 |
| `/v1/usage` (all time) | 1,016; 1,016 | 92,761–93,013 | 2,040 / 190,000 |
| `/v1/usage?grain=day&by=model` | 1,020; 1,020 | 92,793–93,045 | 2,040 / 190,000 |
| `/v1/limits` | 160; 160 | 1,496–2,744; 1,496–1,730 | 320 / 5,500; 3,500 |
| `/v1/snapshot` | 1,449; 4 | 98,265–99,001; 19 | 2,900; 8 / 200,000; 40 |

Files opened or looked at (`stat`) for any of them, first or again: none today, budget 0 (Linux).

**The limits are read once while none is stored** (`the_limits_are_read_once_while_none_is_stored`,
2026-12-31). A daemon is asked for them some hundred times a minute, by each look of every command
that waits and by its own alerts, estimates and widgets after every news, and for each it read the
last hours of every limit: on a Mac with thirty sessions a quarter of all it did. A reading is
stored there every seven seconds or so. Now the store remembers what it read of them for as long as
its two tables of readings and links end where they did (`crates/store-sqlite/src/again.rs`; only a
daemon's store does): `/v1/limits` worked out again with nothing stored is 181 statements and 862
steps, where it was 456 and 15,951. A command's own store remembers nothing, as it asks once.

**Waits for workstream 5** (answers kept by what they depend on): asked again while nothing
changed, an answer runs no statement. Today `/v1/accounts` runs 184 again, `/v1/usage` 1,016,
`/v1/usage?grain=day&by=model` 1,020, `/v1/limits` 160 and `/v1/snapshot` 4 (whether the store
changed).

### The gate

`pacer gate --model opus` on that store, with every account told of a minute before.

| | Statements | Steps | Budget |
| --- | --- | --- | --- |
| With a daemon: its own | 0 | 0 | 0 / 0 |
| With a daemon: the daemon's for it | 782 | 259,127 | 1,570 / 520,000 |
| Without a daemon | 654 | 245,756 | 1,310 / 500,000 |
| `pacer status` with a verdict on file, without a daemon | 23 | 233,472 | 46 / 470,000 |
| `pacer status` beside a daemon: the daemon's for it (its own: 0) | 9 | 48 | 12 / 470,000 |
| Through [`pacer-gate`](gate.md#the-small-program): its own | 0 | 0 | 0 / 0 |
| Through `pacer-gate`: the daemon's for it | 770 | 25,761 | 1,570 / 520,000 |
| `pacer status` through `pacer-gate`: the daemon's for it | 9 | 48 | 12 / 470,000 |
| All who wait at rest, 6 s while requests are stored: the daemon's for them | 16 | | 32 |
| 10 waits told of a limit: the daemon's for all of them | 810–1,126 | 20,894–30,522 | 1,900 / 46,000 |

Beside a daemon a gate, a status and a wait ask it one question
([`/v1/look`](api.md#v1looknowsessionbeganswitchedfolderonlysincefor)) and open no store; where
it does not answer within 400 ms they read the store as before, which is the row without a
daemon. The steps are the links of this store (33,336, about 233,000 steps), read once for a
gate and once for a status, however long either takes: they are kept for as long as the store's
revision stays, which one small read tells before each later question (they were kept for a
second, and on a loaded machine a gate read them three times, 711,966 steps). The daemon keeps
them the same way, so a status beside it reads none, and nor does a gate that comes after
another while no link was stored: the daemon's part of that one is 769 statements and 25,560
steps. A status reads nothing of the limits. Which
windows are open is found from one window to the next in the index (40 more statements here, and
on a store with 22,353 readings of 26 open windows 313,302 steps fewer for each look):
`the_open_limits_are_found_however_many_readings_tell_of_them` in the store's tests holds that.

What a session runs (W4 of [`gate.md`](gate.md#the-rules)) is a part of each look for one: 16
statements and some 470 steps while it is at work (61 and 1,203 until 2026-12-30, in three
questions). The last request of its own thread is looked for in the quarter hour in which the
session asked last, by the index of what each session used, and then in those before, a day read
at a time. So for one that is quiet it is 24 statements and at most a thousand steps, after an hour
as after two months, also with 23,040 requests. Where its subagents asked since, theirs are gone
through: 6,000 of 240 subagents take 280 statements and 121,900 steps, about 2.3 ms in a test build,
and after 8,192 it is given up and goes as if nobody could tell
(`what_finding_the_models_of_a_session_costs`). A gate that looks for the request that asks makes up
to twelve looks more, in six seconds.

A wait asks for its look and then once more, and that is answered when there is news of the
limits or the logins, or when its rest is over. Until then it does nothing. One thread of the
daemon keeps all of them: it looks for the newest reading and the newest link to an account,
at the ends of their two tables, every 2 s and after each thing that was stored, 16 statements
in 6 s however many wait (one wait asked its own store 12, thirty of them 360). News of a limit answers all of them, one after the
other, about one instant: what a look says to everybody is read once, and each one's session for
it, 1,083 statements for thirty where a whole look for each was 7,656, and 810 to 1,126 for the
ten that `news_of_a_limit_is_worked_out_once_for_all_who_wait` starts (most of them for all, and
some 25 for each, more than half of those to find what a session ran last that is quiet). An answer is its wait's next look when
it is less than a second old; on a machine too busy for that the wait asks for a look of its own.
What the session's own thread asked last is in each look, so going by it (W4) asks nothing more.
One look more, 6 s later, is made before a pause is told that hangs on a model's own limit.

A wait at rest keeps 880 kB of memory of its own on Linux over this test's store (glibc, as CI
builds it, three runs: 864 to 888; 176 with musl; the budget is 1,800). It was 2,300 while it
kept a store open. On a Mac under real use on 2026-12-24 (32 sessions), release builds, 29
waits beside one daemon over a copy of a real store, 30 minutes side by side with `main`; every
wait said the same on both sides, as did 120 gates and statuses, and no command read the store
for want of an answer:

| 29 waits | `main` | Now |
| --- | --- | --- |
| Of a core, together | 2.41% | 0.12% |
| Footprint, each | 8.2 MB | 3.0 MB |
| Resident, each | 10.9 MB | 5.9 MB |
| Wake-ups an hour, each | 1,915 | 0 |
| Instructions an hour, each | 30,299 M | 543 M |
| The worst 2 s of all together | 15.7% of a core | 1.0% |
| The middle 2 s | 1.76% | 0.09% |
| The daemon beside them | 2.74% | 2.70% |

The daemon's row is of 20 minutes more, with the look that is read once for all who are told
together. In those 30 minutes it read one for each, and was at 3.63% against `main`'s 3.11%; the
two of them side by side for 12 minutes were at 2.57% and 2.25%, and the thread that answers
the waits at 0.92% and 0.68% of a core (sampled for 90 s). What is left of news is the one look:
every limit as the daemon tells it, and whose the limits are, which is read again whenever
anything was stored.

**Across an update** a wait goes on as the new program ([gate](gate.md#where-the-core-differs), "A
wait and an update"). Before, each that was running read the store itself until it ended: on a real
store of 486 MB, among real sessions, 16 to 19 MB and 0.22% of a core each (#917). Ten waits in one
pause on a Mac on 2026-12-31, release builds, side by side with `main`, over a made-up store of
1,000,000 requests and 8,000 answers (108 MB), with a request every 2 s and an answer that tells of
the limits every 20 s; 3 minutes before the update and 7 after it:

| 10 waits | `main`, before | `main`, after | Now, before | Now, after |
| --- | --- | --- | --- | --- |
| Of a core, together | 0.06% | 0.21% | 0.06% | 0.05% |
| Footprint, each | 3.3 MB | 6.9 MB | 3.2 MB | 3.0 MB |
| Resident, each | 6.9 MB | 13.5 MB | 6.9 MB | 6.9 MB |
| Instructions an hour, each | 1,427 M | 6,815 M | 1,373 M | 1,258 M |

One command, by `/usr/bin/time -l` against the same two daemons (five runs each):

| | `main` | Now |
| --- | --- | --- |
| `pacer gate`: instructions | 156–159 M | 46–49 M |
| `pacer gate`: peak footprint | 12.8–13.8 MB | 2.4–2.5 MB |
| `pacer status`: instructions | 71–73 M | 43–44 M |
| `pacer status`: peak footprint | 5.6–5.7 MB | 2.3–2.4 MB |

Of what is left, 40 M instructions and 2.1 MB are the program's start (`pacer --version`): it
links what the rest of it needs of the system, and a program that links none of that and asks
the same question starts in 11 to 15 M and 1.3 MB.

**Through the small program** (`pacer-gate`, [gate](gate.md#the-small-program)) the daemon runs
the same gate, with the same look, in its own process, and there is nothing else to it: its rows
above are a gate's with a daemon. They are of the first gate of the test (on Linux on 2026-12-25;
the whole program's gate after it was 477 statements and 11,319 steps). What is left of a
command is the small program, which links the C library alone, without Rust's standard library,
as the statusline step: 120 kB resident of its own on Linux (glibc, a test build, on 2026-12-26;
the budget is 240; the whole program had megabytes before it read a word). On a Mac that day,
release builds, ten runs each beside two daemons over copies of a real store, by
`/usr/bin/time -l`:

| | `main` | `pacer` | `pacer-gate` |
| --- | --- | --- | --- |
| `gate`: instructions | 45.6–47.2 M | 45.7–47.3 M | 12.2–12.6 M |
| `gate`: peak footprint | 2.38–2.44 MB | 2.41–2.49 MB | 1.33 MB |
| `status`: instructions | 43.4–43.7 M | 43.4–45.1 M | 12.2–12.8 M |
| `status`: peak footprint | 2.26–2.33 MB | 2.28–2.36 MB | 1.33 MB |
| `gate` as the plugin starts it (`PACE_BEGAN`): instructions | 150.5–153.0 M | 150.5–154.6 M | 12.2–12.8 M |
| the same: peak footprint | 11.9–13.1 MB | 11.6–13.4 MB | 1.33 MB |

Every answer and exit code was the same in all three. Once the daemon looked at every file that a
command would read or write (`gate.md`, "The small program"), the same ten runs of the branch on
2026-12-26 gave the same through `pacer-gate`: 12.3, 12.2 and 12.2 M at the median for the three
(12.2–14.8 M), 1.29–1.33 MB. The plugin's gate asks for the login a
program began with, which only the store and the keychain tell (`PACE_BEGAN` without
`PACE_OWN_LOGIN`), so the whole program reads its store for it; through `pacer-gate` the daemon
does, with a connection of its own for each: its CPU was about 9.5 ms for each such gate on
2026-12-25, against 5 for another gate through `pacer-gate` and 4.5 for the look of a whole
program's.

What is left of the 12.3 M is the start of any program: an empty C program took 10.6–12.6 M on
the same Mac that day. With the standard library `pacer-gate` took 16.4–18.3 M (2026-12-25), and an
empty `fn main() {}` 14.7–14.9 M: it is the code that comes with the standard library that costs,
as it is loaded, more than what of it runs. So `pacer-gate` calls the C library itself
(`crates/gate/src/sys.rs`), and keeps what it sends and is told in one place in `.bss`, of which
what it does not use is never touched.

**The folders whose work waits for spare capacity** ([`spare.folders`](settings.md#sparefolders-work-that-waits-for-spare-capacity))
are read with each look: 5 statements and 29 steps, in the rows of a status above. Where some are
named, where the session began is read too: 10 statements and 439 steps more
(`what_the_folders_that_wait_cost_a_look`). On a Mac on 2026-12-28, ten runs each beside a daemon,
by `/usr/bin/time -l`: `pacer-gate gate` took 11.07 M instructions at the median before, 11.08 M
now, and 11.18 M with a folder named and the session's own said (11.0–11.7 M in all three), at the
same peak footprint of 1.25 MB. While work waits the plugin starts no process but that gate, once
in five minutes.

`pacer wait --until-pause` is the same loop and costs the same; a session that arms both has two
that wait.

That morning a daemon beside thirty waits was at 26 to 31% of a core, against under 1% with
nobody asking: an answer
that fell between one of its own commits and the news of it told the forecasts that anything might
have changed, and the live estimate read its 70 days again, about 5 s of a core, 14 times in three
and a half minutes. Its own writes no longer do that
(`an_ask_between_the_daemons_writes_and_its_news_tells_the_forecasts_nothing` in the daemon's
tests): 7.7% against 15.1% in ten minutes side by side. What is left of it is the same read after
every link to an account that is stored, one or two a minute there.

**Waits for workstream 4** (a gate reads its own links): what it costs does not grow with the
links. Today it reads every link of the store, or beside a daemon the daemon does for it:
258,997 steps against 11,436 with a tenth of the links; without a daemon 246,692 against
30,505.

### Waits with no process

Where the daemon keeps `room.json`, the agents' plugin waits inside Claude Code ([gate](gate.md),
"A wait with no process"). Measured on a Mac on 2026-12-25, with release builds and one daemon
over a fresh copy of a real store, every online part off. 30 sessions paused on a login at its
limit, in one Node that runs the plugin's hooks as Claude Code does (its clock, files and
processes are real). Each wait lasted 45 minutes, then one reading freed the login with an early
reset. The case is the one where a limit rises because everyone stopped: 86, 91 and then 96% used
in ten minutes, so a pause at limit 93, and no reading after that. 35 minutes in, a bare
`pacer gate` said go, because the newest reading was over half an hour old and no burn was left
(B1, L1). `pacer gate --hold` said pause:

| 30 paused sessions | A `pacer wait` each | Now |
| --- | --- | --- |
| Processes | 30 | none |
| Of a core: the waits, together | 2.52% | 0.11% (the plugin) |
| Memory | 9.8 MB footprint each, 10.7 MB resident | none of its own |
| Wake-ups an hour, each | 1,953 | 1,503 |
| Gates run while paused | none | none |
| The daemon, of a core | 1.34% | 0.89% |
| The daemon's wake-ups an hour | 10,294 | 8,917 |
| Woken before the reading that freed them | none | none |
| Woken after it | 3.6 to 63.7 s, median 36.9 | 5.8 to 14.6 s, median 9.3 |

The wake-ups left are the look every 6 to 8 s: Node alone, with 30 timers that do nothing that
often, wakes 1,010 times an hour for each. A look that read the file, not only its size and time,
was 2,170. The waits woke as late as 64 s because, after a wait ended, the plugin slept 0 to 60 s
more before it asked, so that thirty did not ask at once. Now the looks are spread instead, and
each session asks within 2 s of the look that saw the news.

While it holds a window, the daemon touches the file every 5 minutes, so the 45 minutes ran no
gate at all. A file that has gone 15 minutes without even a touch goes to `pacer wait`, with no
gate first.

**After a switch that A2 holds.** 30 sessions paused on a login whose 5h and 7d windows were
both at 99%, the 5h one filling at about 67% an hour: the pause is named after the week, which
resets last. A minute on, claude-swap moved the computer to another login, at 85% of 5h and 10%
of 7d. A bare gate says go there; A2 holds, as 85 is 13 points under the limit of 98 and the
burn of the login that was left asks for 23. Ten minutes on, that login's 5h window reset into a
new cycle:

| 30 sessions, a switch that A2 holds | `--hold` that knew only the week | A `pacer wait` each | Now |
| --- | --- | --- | --- |
| Woken before the reading that freed them | all, within 7 s of the switch | none | none |
| Woken after it | | 5.8 to 61.1 s, median 37.8 | 10.5 to 65.2 s, median 35.2 |
| Processes after the switch | none | 30 | 30 |

The file does not hold such a pause: it has the new login's window under its limit, and not the
room that A2 asks of it. So after one `--hold` each the plugin hands it to `pacer wait`, and the
case costs what that does (2.45% of a core for the 30, 9.0 MB footprint each).

### Reading the history

What the daemon reads all of when it starts, and again when a fact comes late: every reading of
every limit for the forecasts, and every counted request for the live estimate. Both a page at a
time, as the daemon reads them.

| What | Counted | Today | Budget |
| --- | --- | --- | --- |
| Every reading of every limit, pages of 2,000 | allocations for a hundred readings; bytes held at once | 238; 2,196,488 | 500; 4,400,000 |
| Every counted request, pages of 5,000 | allocations for a hundred requests; bytes held at once | 445; 3,948,078 | 900; 8,000,000 |

Before an id shared its text with its copies and a request what its provider added, a hundred
readings took 1,037 allocations and a hundred requests 5,245: a copy of every text of each, twice
for a request. A page of requests held 14.3 MB at its fullest: it grew as it filled and was
sorted through a second list. On the largest history measured (1.9 million requests, a seventh of them with
numbers that their provider added) the daemon's first minute asked the allocator 286 million
times for 36 GB, and since then 51 million times for 14 GB, in half the processor's time.

### Whose the limits are

Worked out from every reading of the tenth of each window before now, again after each one that is
stored.

| What | Counted | Today | Budget |
| --- | --- | --- | --- |
| Whose each of 12,378 readings is | the largest block in bytes | 507,904 | 1,000,000 |

Size alone matters here: macOS gives a block of 2 MB or more pages of its own, and after it was
freed keeps them for a while and uses them for no other. The readings were one list, made and
sorted anew each time: a block of 7.9 MB for these, and of 4.3 MB for the 6,900 of a Mac with six
accounts, whose daemon swung between 57 and 266 MB. Now each limit has its own list. On a copy of
that Mac's store, asked 80 times, the process ended at 11 MB and never took more than 23; before,
it ended at 96 and took up to 144.

### At rest

| What | Today | Budget |
| --- | --- | --- |
| Files of the data folder that change in 6 s of nothing to do | 0 | 0 |
| Threads of a daemon at rest (Linux) | 10–11, the live estimate's among them | 20 |
| Threads after 100 asks at once, once they are answered | as at rest | as at rest |

The live estimate's thread is there from the start and reads nothing until an estimate is asked
for, so the first `/v1/limits` leaves no thread behind. It reads on a connection of its own,
opened with the daemon, so an answer that comes while it reads opens none and finds the
connections it warmed. The kinds of limit its estimates are asked by come from the readings that
`/v1/limits` read anyway.

Six seconds hold what a minute does: the timers that tests can make sooner (alerts, widgets, the
port) go off many times, the look for news (every 2 s) a few times, the errands' glance (every 5 s)
once. During 100 asks at once there are 41–54 threads; workstream 9 (`core/answer-crew`) holds
that to a fixed crew, and adds that line.

**No workstream yet**: at rest, no statement. Today the errands' glance reads the settings each
time, 5 statements every 5 s, each by the index of its one setting (all settings were read for each
until 2026-12-31, and after each take-in once more).

Not counted here, as it is no statement: the certificates that a Mac trusts are read once in ten
minutes, and not for each question to a server (`crates/online/src/trusted.rs`). It took 130 ms of
the thread that asks for the limits of logins, and 70 ms of the system's own threads in the daemon,
in each 80 s of a Mac with thirty sessions.

### The live estimates

What the thread `live` does (`what_the_live_estimates_cost`), on the heavy store:

| What | Today | Budget |
| --- | --- | --- |
| The first answers that ask for them (`/v1/limits`, `/v1/snapshot`): 71 days read once | 28,102 statements, 3.89 million steps | 34,000, 4.7 million |
| The same answers asked again | 0 statements | 0 |
| A session's first answer taken in (the plugin's message: whose it is, and its limits) | 200 statements, 5,600 steps | 400, 12,000 |

The first budget is not twice what was measured: it is there to catch all of it being read a
second time, which is what twice costs. Until 2026-12-24 the first answer alone had it read
twice (40,442 statements, 6.7 million steps: it asks about one kind of limit after the other, and
the thread had begun with the first), and every session that said whose it was had it read again,
as did an answer that came between a write of the daemon and its news. Now the store says how far
back each change reaches (`Reached`), a read that is asked otherwise while it runs is given up at
the next day, and all of it is not read again for nine times as long as reading it took.

How much of a core that is, is not counted here but held by how the thread works
(`crates/pacer/src/turns.rs`): 50 ms of its own time a piece, in turns with the forecasts'
threads, and twice as long a rest for all of them after each.

### The widgets' file

What the thread `widgets` does to work out all that the widgets draw, once the days before today
are known (`what_the_widgets_file_costs`): 673 statements and 22,400 steps on the heavy store,
budget 1,350 and 45,000. Most of it is the limits as they are now and how each window filled. It
does that when the daemon has news, 15 s after the last time at the soonest, and writes the file
only when a widget would show something else ([widget-file.md](widget-file.md), "When").

None of it is the links that the limits are worked out with: the daemon keeps them until a link is
stored, and nearly nothing that is stored is one. Until 2026-12-24 every write had them read again,
so a widgets' file that came first after one read all 33,336 (233,000 steps, five times the
budget). Over a copy of a real store, fed what real sessions sent in 15 minutes (285 messages of the
plugin, and their transcripts), the daemon read its 1,551 links 160 times in the last 13 (1.6 ms
each, 14 times for the widgets' file), and now reads them 7 times. Nor is it the 90 days before
today again after a look at a folder that found it as it was, as nearly every look does (each
folder is looked at once a day, and whenever a session begins in it): until then the next file read
them all, 8,768 statements and 443,770 steps.

### A cold read (Linux, with `strace`)

`pacer usage` on 50 MB of transcripts and no store: 50,229,799 bytes, 1,800 requests in 90 files
of 5,417 lines, in a heavy user's shape (what tools gave is most of it, about 29 KB and three lines
to a request, as each answer is written again while it streams).

| What | Today | Budget |
| --- | --- | --- |
| Bytes of transcripts read | 50,229,799: each once | the tree's |
| Bytes of the store read | 876,744–1,163,464 | 2,400,000 |
| The store written, times what it holds at the end | 2.41–2.64 | 5.3 (1.0's target: under 10) |
| Files opened | 136 | 280 |

At this size the writes are far under the target. They grow with the store: 34 times a store of
268 MB on the largest history measured, which is workstream 7's (`core/store-writes`) to bring
down, with its own counted test.

## Instructions a byte, by hand

How many instructions a byte of transcripts takes is counted by hand, not in CI (the check is under
10, the target for 1.0 under 8). On 2026-12-24, with `valgrind --tool=callgrind` on a release
build for x86-64 Linux: 434.8 million for that tree, **8.7 a byte**, 80,000 a line, 241,000 a
request, with starting the program (0.6 million), writing the store and answering. On a computer
with the processor's counters `perf stat` counts the same in a fiftieth of the time; the virtual
machine this was counted on had none (`not supported`).

```sh
PACER_COST_TREE=/tmp/tree cargo test -p pacer --all-features --test cost -- --ignored a_tree_to_count_by_hand
cargo build --release -p pacer
mkdir /tmp/data
env -i HOME=/tmp/tree PACER_DATA_DIR=/tmp/data XDG_CONFIG_HOME=/tmp/tree/.config TZ=UTC \
  valgrind --tool=callgrind --callgrind-out-file=/tmp/callgrind.out \
  target/release/pacer usage all --json >/dev/null       # or: perf stat -e instructions:u
```

The instructions over the bytes that the test printed.

## The Linux release, by hand

The Linux release is built with musl, so that one file runs on every Linux, and has a `memcpy` and
`memmove` of its own on x86-64 (`crates/platform-native/src/copies.rs`). What that saves is no
count, so it is measured by hand: on 2026-12-31 on a box of 8 x86-64 cores, over a made history
(18,000 transcripts, 97 days of readings of 6 accounts), four builds side by side under the same
load, each in another's place in the next run. Percent of one processor that the daemon took in each
run, and its resident memory, on average over the runs:

| Load | musl alone | the release | and mimalloc | glibc |
| --- | --- | --- | --- | --- |
| Three waits, nothing else (5 min) | 0.72, 0.71; 62 MB | 0.65, 0.60; 62 MB | 0.59, 0.55; 68 MB | 0.54, 0.73; 73 MB |
| Light use: 3 sessions with an answer every 20 s or so, 10 waits, a gate a minute (10 min) | 2.17, 2.17; 68 MB | 1.84, 2.00; 69 MB | 1.69, 1.64; 68 MB | 1.86, 1.94; 90 MB |
| The same with 30 waits (5 min) | 3.84, 6.04; 66 MB | 2.78, 5.28; 66 MB | 2.95, 4.71; 91 MB | 2.58, 4.59; 94 MB |
| A soak: a reading every 5 s, transcripts, telemetry, the app's questions, 8 waits, a gate every 12 s (4 min) | 14.1, 9.7, 11.3; 73 MB | 12.6, 8.4, 9.9; 75 MB | 10.8, 7.4, 8.9; 88 MB | 11.6, 7.6, 9.4; 112 MB |

Only what ran side by side compares: the same load took up to half as much again in another run,
and two daemons of one build side by side were 2 to 7% apart. The routine saves 8 to 28%, in each
of the nine runs, and holds nothing. CI holds that the linker takes it (`Core (Linux)`), and
`install/build.sh` makes no release without it.

mimalloc was tried and is not in it. In light use it saves 0.2 to 0.4% of a processor and holds no
more, but at rest it saves 0.05% and holds 4 to 8 MB more, with thirty waits it held 6 and 44 MB
more, and in the soak, where it saves 1 to 2%, 13 MB. Each wait holds 0.3 to 1.1 MB more with it. It
saved a third and more while the daemon worked all of its live estimate out again at each reading
(until #862): that much time in an allocator says that something is done again and again, which is
the thing to look for first.

## Changing a budget on purpose

- **Something costs more, on purpose.** Run the tests with `--nocapture`, read the `cost:` line,
  set the budget to twice the new count, and say in the commit what costs more and why. A failure
  lists the statements that took the most steps: look there before raising anything.
- **A workstream makes something cheaper.** Take `#[ignore]` off the test that waited for it,
  set the budget it went under to twice the new count, so that the gain is held, and change the
  tables here.
- **A new kind of fact, route or statement** gets a line: a take-in in `TAKE_INS`, a route in
  `ASKED`. A statement that has to read a growing table whole goes in `SCANS_KNOWN` with the work
  that will give it an index.
- **The store's shape changed** (a field, an index): the counts move, and the commit that moves
  them sets the budgets again from a run.
