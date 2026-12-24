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
| Every statement of the fill and of those | reads a table that grows with the history from one end | 86 statements, one does | none but the one known |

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

**Waits for workstream 5** (answers kept by what they depend on): asked again while nothing
changed, an answer runs no statement. Today `/v1/accounts` runs 184 again, `/v1/usage` 1,016,
`/v1/usage?grain=day&by=model` 1,020, `/v1/limits` 160 and `/v1/snapshot` 4 (whether the store
changed).

### The gate

`pacer gate --model opus` on that store, with every account told of a minute before.

| | Statements | Steps | Budget |
| --- | --- | --- | --- |
| With a daemon: its own | 547–551 | 245,600–246,284 | 1,110 / 500,000 |
| With a daemon: the daemon's for it | 418–470 | 246,268–246,673 | 940 / 500,000 |
| Without a daemon | 603–607 | 246,008–246,692 | 1,220 / 500,000 |

**Waits for workstream 4** (a gate reads its own links): what it costs does not grow with the
links. Today it reads every link of the store, and with a daemon so does the daemon for it:
492,957 steps in all against 59,388 with a tenth of the links; without a daemon 246,692 against
30,505.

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
time, 5 statements every 5 s.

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
