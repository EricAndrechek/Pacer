# What the store writes

The store is one SQLite file with a log beside it (`store.sqlite-wal`). A batch goes into the log
when it is stored, and SQLite moves the log into the file now and then, a checkpoint. The code is
`crates/store-sqlite/src/file.rs` (how the file is set up) and `crates/engine/src/catch_up.rs` (how
batches are put together).

- **A daemon's commits** change the same dozen pages each time: a third of them are counters that
  every commit writes again. Each page in the log is written into the file once at a checkpoint,
  however often it changed there, so the log is moved into the file once it holds 4,000 pages
  (16 MB), and not at SQLite's 1,000.
- **A first read-in** of a long history comes from the transcripts a few thousand requests at a
  time. Requests are filed by a hash, so a batch of 2,000 changes a leaf of each such index for
  nearly every request, and a first read-in wrote 34 times the store it made. Batches of 500 facts
  and more are stored together until they hold 50,000, which changes each leaf once for all of
  them. What is the only copy of something (the inbox, what agents send), settings and what agents
  do while Pacer watches are stored as they come.

## What a power cut can take back

Nothing that cannot be read again. A batch that is the only copy of what it says (a reading from the
inbox, what agents sent, a setting) waits until the disk has it, and with it every batch before it
(`Batch::only_copy`; with `F_FULLFSYNC` on a Mac). The rest waits for the disk only at a checkpoint:
a power cut, not a crash of the program, can take back what was stored since the last of the two,
and the checkpoints of the transcripts go with it, so those lines are read again at the next start.
Before this, that was at most 1,000 pages of the log; now it is at most 4,000, and on a Mac where
readings come every few seconds it is still what came in those seconds. A first read-in held up to
2,000 requests in memory that a crash or a stop could take back; now it holds up to 50,000, which
are read again just the same, and a stop stores them first. What agents sent waits in memory for at
most five seconds before it is stored, as before, and the inbox's files stay where they are until
the disk has them.

## How to measure it

Count what the program asks the kernel to write (`wchar` in `/proc/<pid>/io`, or `strace -f -y -e
trace=write,pwrite64,fsync` for the bytes of each file), not `write_bytes`. On Linux 7.0 with large
folios `write_bytes` charges a checkpoint about 11 times what the program wrote: 500 pages of 4 KB
into a cached 300 MB file counted 31 MB, and the disk was sent 2 MB (`/proc/diskstats`). A daemon's
number then depends on how many checkpoints fall in the window: a 10-minute soak of the same load
read 11.9 and 15.5 GB a day by `write_bytes` for builds that wrote 3.46 and 3.32 by `wchar`.

What a daemon writes under the owner's load (13,000 transcripts, 6 accounts, a dashboard or none, 2
telemetry events a second, a reading every 5 s; 10 minutes each, bytes the program wrote, a day):

| Shape | Before | After |
| --- | --- | --- |
| a dashboard asking | 3.46 GB | 3.32 GB |
| nobody asking, telemetry on | 3.46 GB | 3.33 GB |
| nobody asking, no telemetry | 2.47 GB | 1.34 GB |

What is left in the second row is the log (two thirds: about 19 pages for each of the 0.3 commits
a second that events and readings cause, 4 of them the counters that every commit changes) and the
checkpoints (one third). One telemetry event is one frame, 4.6 KB: 580 events in 5 minutes wrote
2.7 MB of log. Holding transcripts for 30 s while nobody asks was tried and is not built: it
changed nothing in any row (1.34 GB a day in the third row with and without it), as events and
readings bring a commit every few seconds, and the transcripts go into it.
