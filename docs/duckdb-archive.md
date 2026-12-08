# DuckDB in Pacer — what shipped, what it cost, and what it bought

**Shipped (2026-08-04).** A vendored static DuckDB, an append-only raw-row
archive kept current from the live scan, and a bulk transcript importer behind
an injected `BulkTranscriptImporter` seam in `ScanCoordinator`.

This document was written when all of it was *parked*, and the reversal is the
most useful thing in it, so the reasoning is preserved rather than rewritten.

**Why it was parked.** DuckDB's justification was a columnar archive holding
raw rows forever (8x storage, compounding). That archive didn't exist. Without
it, DuckDB bought a faster *first launch only*, and cost every user +26 MB of
binary and ~2.7x the auto-update download, permanently. 25 seconds off a
one-time first launch does not pay for that. The stated condition was
**"revisit when the archive is built"**.

**Why it un-parked.** The archive was built, and it links DuckDB. That made
the 26 MB a sunk cost, and the same importer went from costing 26 MB to
costing **0.1 MB** (68.8 -> 68.9 MB). The feature didn't change; the
denominator did.

| cold start (1,709-file / 1.9 GB corpus) | time | marginal bundle cost |
|---|---|---|
| before any of this work | 74.8 s | — |
| Swift parser + the rollup/cursor fixes | 47.4 s | none |
| **+ DuckDB bulk importer (shipped)** | **14.3 s** | +0.1 MB |

Both ingest paths agree byte-for-byte on all six fields (`rows=57353
input=18239073 output=78912411 cacheRead=15902949205 cc5m=208082849
cc1h=173750134`) — see the differential gate below for why row counts alone
would not be evidence.

## Update 2026-08-10 — the archive is readable, and the gate changed

The archive was **write-only** for its first six days: it could report how many
turns it held and what they summed to, but not hand one back. That is a
checksum, not a record — two files can agree on every sum while disagreeing on
which turn belongs to which project.

That, not caution, is why SwiftData was never allowed to drop a row. The
distinction that matters:

- A trim you **cannot** undo is a deletion. It needs the archive to be perfect
  forever — and the six-day soak proved it wasn't (466 turns recorded short).
- A trim you **can** undo is a cache eviction. It needs the archive to be
  *restorable*, which is testable on demand rather than hoped for.

`RawArchive.turns(onDate:)` reads whole turns back, and `make verify-archive`
compares every field against the store over the last 14 days. First run on real
data: **20,633 turns, zero field mismatches, nothing missing.**

So the remaining gate on the hot window is no longer "soak longer". It is:
make the trim restore-backed, then prove the round-trip after a crash
mid-append and after a restore from backup — the two cases a steady-state soak
does not exercise.

**The transferable lesson:** a feature parked on a *stated condition* can be
re-evaluated mechanically when that condition changes. Had #123 been closed as
"too expensive" rather than "revisit when X", this would have needed
rediscovering.

Everything below is measured on a frozen 1,697-file snapshot of a real
`~/.claude` (302,783 lines, 1.8 GB) or on a real 189k-row store. None of it is
estimated, and it's recorded so the next attempt doesn't re-derive it.

## Why DuckDB was considered at all

A first launch has to parse the user's whole history. Measured with the real
scanner over an empty store:

```
TOTAL 50.1 s — 1,692 files, 148,991 entries parsed, 53,994 inserted
  PARSE  (JSONL → entries)          34,763 ms   ← 70%
  rollups (daily/hourly/proj/sess)  11,673 ms
  INSERT (save phase)                    2 ms
```

A first launch is **parse-bound**, and DuckDB reads the same corpus in
seconds. That is the whole justification. It is not here because it is faster
at queries — at Pacer's scale (millions of rows, not billions) SQLite is
entirely adequate, and the live scan is untouched.

## What it is NOT allowed to do

**It never touches the incremental path.** `JSONLScanner` is FSEvents-hinted
and resumes from per-file byte offsets, so a live cycle reads only the bytes
that changed — 33–80 ms, ~0% idle CPU, which is what the whole 2026-05 perf
effort bought (`docs/perf-tuning.md`). DuckDB has no incremental cursor and
re-reads whole files; pointing it at a live cycle would hand all of that back.
`ScanCoordinator` calls it only when `isFullScan`.

**The widget extension never links it.** PacerCore declares
`BulkTranscriptImporter` and takes an implementation from the app;
`ArchiveImporter` (the DuckDB one) lives in the app target. Widgets link
PacerCore to render charts from rollups and have a tight memory budget — they
must not drag in an analytical engine. Anything that would make PacerCore
depend on DuckDB directly is a bug.

**It fails soft.** An importer that throws logs and falls back to the line
parser. The line parser can always do the job; a DuckDB problem should cost
time, not a launch.

## Vendoring: we build it, and that's deliberate

| option | what ships | size | packaging |
|---|---|---|---|
| official prebuilt | **dylib only**, arm64-thinned | 54.6 MB | embed in `Frameworks`, re-sign, rpath, library validation |
| official `duckdb-swift` | source amalgamation | — | compiles DuckDB on every clean CI run |
| **ours** (static XCFramework) | static, dead-stripped | **~39.5 MB of the binary** | linked in, no separate signing |

DuckDB's official macOS artifact (`libduckdb-osx-universal.zip`) contains only
a dylib, and a dylib can't be dead-stripped, so all 54.6 MB lands in the
bundle — bigger than our entire static-linked binary, plus embedding and
signing ceremony. `bin/build-duckdb-xcframework.sh` pins a version, builds
arm64 against the app's deployment target, merges the ~17 archives, and prints
an SPM checksum for pinning as a `.binaryTarget(url:checksum:)` if we ever
publish it.

The artifact is **gitignored**. Each version bump would otherwise add ~78 MB
to git history permanently. CI caches it keyed on
`Vendor/duckdb-version.txt` **and a hash of the build script** — see below for
why the script hash matters.

### Extensions: which, and why each is non-optional

- **core_functions** — `SUM` and friends live here, *not* in the engine. A
  build without it links, runs, ingests 187k rows, and then fails every
  aggregate at runtime with `Scalar Function with name "sum" is not in the
  catalog`. Homebrew's static lib bundles it, which is why the first spike
  passed and the first from-source build did not.
- **json** — `read_ndjson_objects` and every `json_extract*` live here, and
  DuckDB's core has no JSON parsing at all. Without it the importer throws
  `Table Function with name read_ndjson_objects is not in the catalog`.
- **parquet** — the export escape hatch. DuckDB takes an **exclusive
  per-process file lock**: while Pacer holds a database open, no other process
  can open it, *not even read-only*. `COPY TO` parquet is how a user gets data
  out without quitting the app. Costs ~14 MB.

Changing this set changes the artifact without changing the DuckDB version,
which is exactly why the CI cache key hashes the build script. Keying on the
version alone silently restores a stale framework that fails at runtime.

## Cost

Release configuration, measured both ways:

| | binary | bundle | gzipped (≈DMG) |
|---|---|---|---|
| without DuckDB | 15.1 MB | 28 MB | 4.1 MB |
| with | 40.9 MB | 54 MB | 11.1 MB |

So ~+26 MB of binary and ~2.7× the auto-update download. A standalone probe
suggested +19.2 MB, but it only referenced a sliver of the API so dead-strip
dropped far more than real use does — adding `-Wl,-dead_strip` to the app link
recovers only 2.2 MB. Don't re-derive this from a toy binary; measure the real
target.

## Correctness: the differential gate

Two ingest paths that disagree would give users different numbers depending on
how their data arrived. **Any change to the importer must be checked against
the line parser over the same corpus, comparing all six token totals** — not
just row count. A matching count proves the filter and dedup agree; only
per-field sums prove the mapping does.

```
                 rows     input       output      cacheRead        total
Swift          54,046  18,227,526  76,144,456  14,283,467,300  14,741,420,680
DuckDB         54,046  18,227,526  76,144,456  14,283,467,300  14,741,420,680
```

The harness that survives on main is `PACER_COLD_START_PROBE=1`
(`App/Background/ColdStartProbe.swift`) — real scanner, empty in-memory store,
phase timings and per-field totals. Point it at a frozen corpus with
`CLAUDE_CONFIG_DIR` so results stay comparable while live transcripts grow.
The branch adds `PACER_IMPORT_SPIKE=1` for the DuckDB side of the comparison.

**This gate has already paid for itself.** Chasing a 0.005% gap between the two
paths surfaced [the streaming-dedup bug](#the-bug-the-gate-found) — a 63%
under-count that had been shipping for months.

### Update 2026-10-21 — totals agreed, rows did not (#334)

Equal totals turned out not to be enough. Upgrading the same pre-upgrade store
copy from the same transcripts, the line parser reported upgrading rows the
bulk importer left alone (17 at the time; 119 against a later tree). It was not
the under-count rule 7 guards against. **Every one was a message written after
the store was saved**, and both paths gave it the same tokens. The difference
was the row:

- **The line scanner emitted every improvement.** It emitted a message's first
  mid-stream copy, then the finished copy when that superseded it. So the
  persister inserted the partial copy and upgraded it in the same pass. The
  row got the finished tokens on the *partial* copy's timestamp, about a
  second earlier, and one of the 119 landed in a different hour. The importer
  inserted the finished copy. The tokens matched; the timestamps and the
  upgrade count did not.
- **Ties were broken two ways.** 320k of 744k assistant lines tie their key's
  best copy on finished-and-output. Subagent transcripts replay their parent's
  messages, and one finished message can be logged several times, seconds
  apart. The line scanner kept the first copy it read, in file-mtime order. The
  importer kept the earliest, then the lowest path. On a store that already
  held those keys nothing showed. On a first launch, or for any new message,
  the row would differ by path, and by when a file was last touched.
- **Smaller ones, found on the way:** the SQL ranked a multi-call response by
  *line* where the line scanner ranks each call (#218). It compared
  timestamps as text, where `…:00Z` sorts after `…:00.500Z`. And DuckDB's glob
  reads hidden files and directories, which `FileManager` skips.

The fix is one rule and one reducer. `ParsedUsageEntry.isKept` is
`supersedes`, then the earliest instant, then the file path. `CopySelection`
reduces a scan's copies to one per key by that rule, and both paths feed the
persister through it. The line scanner emits each key once per scan.
`ArchiveImporter`'s ORDER BY is the same rule in SQL, on the parsed instant.
It passes a multi-call response's every line through for `CopySelection` to
rank after the split, and it skips hidden paths. Ranking every tie in Swift
instead was measured and rejected: rank-1 rows are 705k of 744k, so the result
set would nearly double.

The importer also projects `thinking_tokens` (`$.message.usage.output_tokens_details.thinking_tokens`), NULL when absent. A subset of output_tokens; carried on the kept copy.

On the same store copy and the real tree, the two paths afterwards left
**750,395 byte-identical rows**: every field of every sample, and both 0
upgrades, 378,671 skips, the same insert count. The only differences were 10
rows for turns written between the two reads.

The gate is now per row, not per total:

- `make test-ingest-parity` runs `IngestParityTests`. Both paths go over one
  fixture tree of every shape above, into a seeded store, and must leave
  identical rows, counts and rollups. CI's app job runs it, because only that
  job has DuckDB. The line parser's half runs in `make test` too.
- `bin/dev-ingest-parity.sh <store copy> <claude dir> <out>` runs
  `IngestParityProbe` on real data. Each path writes its own clone of the store,
  and every row of both is dumped and diffed. Rows for turns written during the
  run are reported apart, as drift, so it can read a live `~/.claude` without
  copying it.

### Update 2026-11-11 — `turn` carries account, speed and geo (#352)

`turn` gained `account_id`, `speed` and `inference_geo`, the store fields it
lacked that change what a turn costs or whose it was. `RawArchive.migrate()`
appends them to the end of the table on open (`addedColumns`), checking the
catalog first, so a fresh archive and an old one have the same column order
and an up-to-date one issues no DDL. They are filled from `TokenSample` on new
writes; rows archived before read NULL ("not recorded"), not backfilled, since
the store still holds their values. `account_id` is the attribution at archive
time: a later `reassign-account` in the store is not mirrored. The ingest
paths are untouched (the archive is fed from the store, and
`IngestParityTests` already compares both paths' `accountId`, `speed` and
`inferenceGeo` per row); `RawArchiveMigrationTests` runs with the parity tests.

### Update 2026-11-27 — the reconcile compares the whole turn (#433)

One release Mac failed the hourly integrity check on every check from 0.8.2
on, with rows and output equal. Since 0.8.0 a full re-read rewrites a stored
row at **equal output** when it brings pricing detail the row predates (fast
mode, `inference_geo`, a response split into several calls), so its input
and cache change. The reconcile re-appended a turn only when the store held
more output, so it never saw those rewrites, and the full reconcile each
failure triggers never converged.

- **What it compares.** `RawArchive.reconcileView` gives, per key, the copy
  the collapse keeps: its output, plus a fingerprint of every other field the
  store can rewrite (`SamplePersister.apply`: input, cache read, both
  cache-creation tiers, source cost, speed, `inference_geo`) and
  `sampled_at`. A store row that differs is re-appended, in batches of 5,000
  as the walk goes (not capped per pass: the walk costs the same whatever it
  finds, so a cap would repeat it), and the collapse runs once after.
  A NULL `speed` or `inference_geo` on a row with no `account_id` is "not
  recorded" (rows from before #352) and matches anything, as
  `ArchiveRoundTrip` treats it. On a real 1.2M-turn archive 544k rows have a
  NULL `inference_geo` the store has a value for (403k for `speed`), so
  comparing NULL as nil would re-append 45% of the archive. `account_id`
  arrived with those columns, and on that archive every row with one has
  speed and region set (198,032 rows) and every row without one has neither
  (1,025,217), so beside an account a NULL is a recorded nil and compared. A
  key the archive holds with more output than the store is counted, not
  re-appended: no append could win.
- **Store duplicates.** The store can hold one key twice: residue from
  before its dedup guard, or a row that outlived the repair or came after it.
  The repair ran once per version, so until #487 such a row stayed for good,
  and failed the hourly check every hour (below). At equal output only the
  first store row in the walk's order (`sampledAt`, then row id) is compared:
  the one the repair keeps. Comparing both re-appended whichever differed
  from the archive's copy, every pass, forever. A later row with more output
  is still an upgrade.
- **Restoring the store from a backup now rolls the archive back.** Store
  wins (`RawArchive`'s contract), and the reconcile now acts on it at equal
  output: a restored row with the same output but its pre-patch input, cache,
  cost, speed or region is re-archived as the store holds it, and the collapse
  supersedes the archive's patched copy. The output-only reconcile left that
  copy alone. This is a new way to lose a patched value; it comes back only
  from a re-read of transcripts that still exist (a `currentScanVersion`
  bump). A restored row with less output than the archive is still left
  (`ahead`), so streamed output is never rolled back.
- **On real data.** A copy of the maintainer's store and archive (not the Mac
  in #433) had no key differing at equal output, and a full pass found only
  the 56 turns written between the two copies. The same copy with 1,218
  stored rows rewritten at equal output re-archived exactly those 1,218 in one
  full pass; a second found nothing, and every field then matched.
- **Which copy the collapse keeps** (`RawArchive.collapseOrder`): the most
  output, then the latest append (`rowid DESC`). Most output first keeps rule 7:
  a partial never beats its finished copy. The old tie-break, the earliest
  `sampled_at` then the lowest `rowid`, kept the stale copy at equal output.
  `rowid` is append order: DuckDB appends to the end and never reuses a
  deleted slot, and a compacting checkpoint renumbers rows without reordering
  them (`RawArchiveReconcileTests` checks it on the vendored engine). No
  column was added.
- **Cost.** The view is a plain scan, read in `rowid` pages (`duckdb_query`
  materializes a whole result, and the streaming API is deprecated in 1.5),
  with the collapse's winner picked in Swift; the map holds 24 bytes per key
  where it held 8, sized up front. Measured on a copy of a real 1.2M-row
  archive and store, each run its own process, twice: the archive read took
  2.5–2.7 s of CPU at a 310 MB peak footprint, against 1.3–1.8 s at
  454–535 MB for the old `GROUP BY`; a whole full pass (the store walk
  dominates, and is unchanged but for hashing fields the row already holds)
  34–37 s of CPU against 30–33 s. Wall time is the walk's I/O and varied
  from 69 to 323 s for the same pass on a loaded Mac.
- `ArchiveImporter` and `IngestParityTests` are untouched: the collapse orders
  archive rows, which are written from the store, not transcript lines.

### Update 2026-12-01 — a store duplicate is counted once (#487)

The hourly check compares the archive, which holds one copy of each turn,
with the store's hourly rollup, which counts every row. A key the store held
on two rows read as an archive gap, every hour, and each failure set
`needsFullReconcile`: a full pass (69–323 s on a real 1.2M-row store) that
cannot remove a store row. Nothing re-ran the repair that could.

- **The check counts each turn once.** When the sums disagree, the store's
  extra rows before today are counted (`StoreDuplicates`): every row of a
  key but the one `repairDuplicateSamples` keeps (most output, then the
  earliest, then the lowest row id), taken off the store's side. One SQL
  statement on a read-only connection of its own; the duplicated keys come
  from the `dedupKey` index alone. On a copy of a real 1.26M-row store it
  costs 0.15 s of CPU (0.3 s warm, 2 s with the file cache cold), and only a
  failing check runs it. A duplicate alone then passes: the verdict is
  `ok|…|store-duplicates=N`, the counter `data.archive_integrity.store_duplicates`,
  and no full reconcile. Whatever is left is still a mismatch, which names
  `store-duplicates N` and still widens the next reconcile.
- **The check asks for the repair.** The scan runs it again at most once a
  local day, and not within five minutes of launch, so a launch and a quick
  quit never meet its minute of walking. The day is kept beside the repair's
  version in `duplicate_repair_version` (`1|2026-12-01`), so a relaunch keeps
  the bound. A request on a day it already ran is dropped; the next day's
  check asks again. The request is let go only once the cycle that settles
  it has saved, so a cycle that throws keeps it.
- **A quit stops it.** The repair walks the whole store on the scan actor
  (62 s on a real copy), past `stop()`'s 20 s bound, and `stop()` could not
  even start until it ended. `stop()` now raises its flag before waiting for
  the actor, and the repair reads it every 256 rows: it stops with nothing
  deleted and the day unstamped, and the next launch's archive check asks
  again.
- **The kept copy.** `repairDuplicateSamples` keeps the copy
  `ParsedUsageEntry.isKept` picks (rule 7), as far as a row can show it: no
  row stores the completeness flag or the file path, so most output stands
  for "finished", and the row id for the path. The reconcile already follows
  that copy. The raw archive is never touched: it holds one copy of the turn.
- **On real data.** A copy of the maintainer's store (1,263,502 rows, no
  duplicate key) with one duplicate inserted, 31 days old at equal output:
  the check reported `ok` with `store-duplicates=1` and asked for the repair;
  the repair cycle (two full walks, 62 s) removed the inserted row and kept
  the original; the hourly bucket matched its samples, and the next check
  passed with nothing to count.

### Update 2026-12-04 — beside the scan, and only what changed (#527)

The sync ran on `ScanActor`, and a reconcile is one synchronous stretch. A
scan cycle that had suspended on its transcript read could not resume until
the reconcile ended. On the owner's starved Mac that held cycles for 73 s to
23 min while they parsed at most 137 entries: every cycle of that log whose
time sat in its `scan` phase ended within seconds of an `[ArchiveSync]`
reconcile or integrity line. No new turn was stored meanwhile. And every
pass walked the 30-day window, about 0.5 GB of store reads every half hour.

- **Its own actor.** `ArchiveSync` and the one DuckDB connection live on
  `ArchiveActor`, a serial executor on a dispatch queue of its own (a pass
  blocks its thread for minutes, which the cooperative pool should not lend).
  Nothing in a pass holds the scan actor.
- **No race with the scan, by two rules.** The reconcile's walk stops at the
  watermark the forward path leaves (`through`). A row a cycle saves after
  the forward fetch and newer than that watermark is the next forward pass's,
  never rescued twice. And the hourly check compares only across a stretch no
  cycle wrote in: `ScanCoordinator.quietMark(on:)`, per container, is nil
  while a cycle is under way and counts cycles started. The check takes it
  before the forward fetch and again after its last store read. If they
  differ, the check waits for the next pass and records nothing, because a
  cycle that saved in between leaves the rollups ahead of the archive, which
  is lag and not divergence. Everything else is already safe from another
  actor: no write moves a `TokenSample` along the walk's (`sampledAt`, row id)
  order, so no row is visited twice (`ModelWalk`).
- **Only the hours that changed.** The window is walked whole on a launch's
  first reconcile, then once a day (`windowWalkInterval`). The passes between
  compare each (date, local hour)'s rows and five token sums, archive
  (`RawArchive.hourlyTotals`) against the store's `HourlyAggregate`. They walk
  only the hours that differ, against an archive view widened by a day around
  them (`viewMargin`). An added, upgraded or token-rewritten turn moves its
  hour, and so does the current hour, which is walked every pass. A row
  rewritten at equal tokens (cost, speed or region alone) moves nothing. The
  daily walk finds it.
- **A store duplicate split across two hours** (#487) is the one case where
  walking part of a turn's rows changes the answer. At equal output the
  reconcile follows the first store row, and that row may sit in an hour the
  pass skips. So a changed-hours pass re-archives a rewrite only if the store
  holds that key once (one indexed read after the walk). A duplicated key
  waits for the daily walk.
- **Measured on a copy of a real store and archive** (a counting SQLite VFS
  in a throwaway probe, every `xRead` of the store and its WAL, cache hit or
  not; then scan cycles requested every 2 s while a forced full reconcile
  ran, at background priority on a Mac at load 10–50):

  | | before (on `ScanActor`) | after |
  | --- | --- | --- |
  | a launch's first pass (window walk) | 596 MB | 449 MB (same walk, 470k rows) |
  | each later pass, every 30 min | 246 MB, 247 MB | 0.3 MB, 0.0 MB (2 and 3 rows walked) |
  | a day of passes | ~11.8 GB | ~0.5 GB (one window walk, plus one a launch) |
  | cycles requested during a forced full pass | 1, waited 125.5 s (1.3 s of its own work) | 92, 93 and 67 in three runs; median 1.07, 0.89 and 0.54 s |

  One cycle in the first "after" run took 266 s and ended seconds after
  that pass did (its pass took 772 s at load ~28), with three more at
  25–53 s. Its time was inside the cycle, not waiting for an actor. Two
  further runs did not reproduce it (max 12.8 s and 1.9 s), and the full
  pass's heap relief, timed in the third, took under a second. Left open:
  the walk's page fetches share the container's coordinator with the scan
  (#335), and reading them through a connection of its own, as
  `RawSampleReader` does, is the next step if it shows again.

### Update 2026-12-04 — `turn` keeps every observation a line carries (#543, #222)

A turn restored from the archive alone (#526) came back without what the
archive never recorded: thinking tokens, and the project of a Claude Desktop
agent-mode turn. And every per-turn field the line parser read and dropped
(stop reason, service tier, web searches, subagent, effort, attribution) was
gone with the transcript, so an analysis that needed one had to go back to
raw JSONL that Claude Code deletes after 30 days. `turn` now keeps all of
them: 26 nullable columns after `inference_geo`, appended by `migrate()` as
#352's were (`RawArchive.addedColumns`), `archive_meta.schema_version` 3.
#222 proposed the same fields as a `request` table. `turn` already holds one
row per deduplicated API response, which is that table, so they are its
columns; the name stays, and #275's tables (`turn_start`, …) will sit beside
it.

**The rule: observations, never what Pacer works out from them.** Each column
holds the line's own value, as written: no mapping, no default, nothing
derived. A value in a JSON type other than the field's reads NULL, as the
Swift decode drops it (and never the turn: rule 6). NULL is "not recorded" on
every row archived before #543, and "the line didn't carry it" since. The
Desktop agent-mode project is the case that shows why. The archive keeps the
data root the transcript was read under (`root_path`, the session's sandboxed
`…/local-agent-mode-sessions/…/local_<id>/.claude`), not
`Claude Desktop (agent)`. A restore applies today's rule to it
(`DesktopSessionDirectory.isAgentSessionRoot`), as the scan applies
`ResolvedRoot.fixedProjectPath` to a live root.

| column | from | notes |
| --- | --- | --- |
| `thinking_tokens` | `TokenSample.thinkingTokens` (`usage.output_tokens_details.thinking_tokens`) | the store's own field (#362), written from the store |
| `root_path` | the data root the transcript was read under | decides a pinned profile's account and a Desktop agent turn's project |
| `entrypoint` | `entrypoint` | `cli`, `claude-desktop`, `sdk-cli`, `local-agent` |
| `file_kind` | where the transcript sits under `projects/` | `main`, `subagent`, `workflow` (`subagents/workflows/<run>/`); NULL for another layout. The path itself is not kept (#222) |
| `stop_reason` | `message.stop_reason` | NULL on a mid-stream copy |
| `service_tier` | `usage.service_tier` | |
| `web_search_requests`, `web_fetch_requests` | `usage.server_tool_use` | the response's: on the final call of a split response only |
| `iteration_count` | length of `usage.iterations` | |
| `iteration_type` | each call's `usage.iterations[].type` | `message`, `fallback_message` (#218) |
| `cache_miss_reason` | `message.diagnostics.cache_miss_reason.type` | |
| `is_sidechain`, `agent_id` | `isSidechain`, `agentId` | |
| `is_api_error` | `isApiErrorMessage`, as written | |
| `requested_model`, `advisor_model` | `requestedModel`, `advisorModel` | |
| `effort`, `per_turn_effort` | `effort`, `perTurnEffort` | equal wherever both are written on a real tree; the second is on a few turns the first is not |
| `prompt_cache_requested` | `promptCacheRequested` | `5m`, `1h` |
| `session_kind` | `sessionKind` | `bg` |
| `git_branch` | `gitBranch` | |
| `attribution_agent`, `_skill`, `_plugin`, `_mcp_server`, `_mcp_tool` | `attributionAgent`, … | which subagent type, skill, plugin or MCP tool the turn served |

**How they reach the archive, with no store column.** The archive is written
from the store, and the store keeps none of the line fields. So the parser
carries them on `ParsedUsageEntry.observed` (`LineObservations`), both ingest
paths fill them (the bulk importer as one JSON array column, decoded once per
distinct value), and the persister records each turn it inserts or rewrites
(an upgrade to the finished copy, a re-read's pricing patch) into
`ArchiveObservationLedger.shared`. `ArchiveSync` looks each row up as it
appends it and lets the entry go once the append succeeds. Keyed by copy, not
only by turn: the turn as the archive keys it (dedup key, else microsecond,
model and tokens), hashed, and the copy's output tokens. The persister records
a copy before its cycle saves, and the sync runs beside the scan, so a sync can
read a streamed turn's partial row while the ledger already holds its finished
copy. A row takes only its own copy's entry, and an append lets go only of the
entry it wrote, and only while it still holds the values written.

- **What it can't carry.** The ledger is in memory. A turn stored but not
  archived when the app ends (a crash; a quit waits for a queued sync) is
  archived with its line fields NULL. Holding them durably would take
  columns in the store, a schema change, and this doesn't make one.
- **The collapse never drops a recorded value.** A turn rewritten at equal
  output is re-appended and the collapse keeps the new copy. When the ledger
  no longer holds that turn (the app restarted since the rewrite), the
  re-append takes the archived copy's observations, which describe the same
  finished line (`RawArchive.recordedObservations`). An upgrade from a
  mid-stream copy takes the finished line's from the ledger, or NULL.
- **Bounded.** An entry no append takes (a turn a rebuild re-reads that the
  archive already holds, a partial copy upgraded before a sync reached it)
  is dropped after 36 hours, hourly; past 500k entries the earliest recorded
  go first, a fifth at a time (a generation dropped whole, nothing sorted).
  In steady state those are the oldest turns; a re-read recording more than
  that before a sync loses its first-read ones, archived NULL. The values
  themselves are shared: equal `LineObservations` are one interned box, so a
  full scan's 705k kept entries carry a pointer each, not 300 bytes.
- **The reconcile doesn't compare them.** Its fingerprint is the store's
  rewritable fields (#433); thinking tokens and the line fields are not
  rewritten on their own, and comparing them would read every row archived
  before #543 as changed.
- **Not backfilled**, like #352's: the store has thinking tokens for older
  rows but no line fields, and nothing has them once the transcript is gone.

**Left in the transcript (#221), deliberately.** Message text, prompts, tool
inputs and outputs (`message.content`, `wireToolInputs`, `wireIngestContext`),
file contents, `stop_sequence`, and paths beyond the raw `cwd` and the data
root. Also: line and request ids (`uuid`, `parentUuid`, `requestRef`,
`serverClassifierRequest`; `message.id` and `requestId` are already in
`dedup_key`), which are unique per row and don't compress; UI and timing fields
(`thinkingDurationMs`, `toolInputStreamMs`, `thinkingDisplay`, `apiBlockIndex`,
`madeBy`, `dataFlowOn`, `staysIfReplyIsCut`); `slug` and the snake-case
`session_id` (the session again); `userType` (constant);
`message.input_transformations` (a list of dropped thinking blocks); and the
API-error fields (`apiError*`, `quotaLimits`), whose lines are
`<synthetic>` and never stored. `usage.fallback_credit` and
`message.stop_details` were null on every line of a real tree.

**For #275** (`turn_start`, `tool_call`, `agent`, `prompt_snapshot`): on a real
tree, subagent transcripts sit at `<project>/<session>/subagents/agent-<id>.jsonl`
with an `agent-<id>.meta.json` beside each (8,762 of them), and workflow runs one
level down at `subagents/workflows/wf_<id>/agent-<id>.jsonl` (with their own
`meta.json`). The assistant lines already carry `agentId` and
`attributionAgent` (the agent type), and `attributionMcpServer` /
`attributionMcpTool` name the MCP tool a turn served, so `tool_call`'s
`mcp_server` can come from the line rather than parsing the tool name.
`wireToolInputs` holds tool inputs verbatim: only sizes may come from it.

**What they cost** (2026-12-04, measured). On a copy of the real archive
(1,345,525 turns), adding the 26 columns took one 256 KiB block: rows archived
before read NULL, which DuckDB stores as constant segments. Going forward,
two days of real transcripts (69,816 turns) archived into a fresh archive
with them and without them, then rewritten with only the base columns, all
of them and only the new ones: the base is about 68 bytes a turn and the new
columns about 8 more (+11%), most of it `thinking_tokens` (about 1.8 bytes),
`agent_id` and `git_branch` (about 1.2 each); every label column is a few
tenths of a byte. At that Mac's rate (about 35k turns a day) that is about
0.3 MB a day. The file itself moves in 256 KiB blocks, so on 70k turns the
two archives' sizes (6.30 and 6.57 MB) were within a block of each other.
On the copy of the real archive and a backup of its store, a scan of
transcripts frozen a few minutes later stored 298 new turns, and the next
archive pass appended them with every field filled; 45 rows the live app had
stored without a ledger behind them came with their thinking tokens and NULL
line fields, and the hourly integrity check passed.

### Update 2026-12-05 — what a session did, beside its turns (#275)

A transcript says more than what each turn cost: what started it (a prompt,
a peer's message, a Monitor event, a scheduled loop), every tool call and how
much it returned, and how each subagent was spawned. None of it is a field of
a usage line, so #543 couldn't keep it, and Claude Code deletes the
transcripts after 30 days. The archive now keeps it in tables of its own
beside `turn` (`archive_meta.schema_version` 4; `turn` is unchanged), created
on open when missing, so an archive from any earlier build gains them.

**Metadata only.** Sizes in characters (Unicode scalars, which DuckDB's
`length()` and Python's `len` count alike), labels as written, ids the
transcript already carries, tool and MCP server names. Never prompt text, a
peer's message or name, tool input or output, a notification's summary or
event, a subagent's description or name, a worktree's path, or any other
path. Nothing here is sent anywhere. `prompt_snapshot` (#275's fourth table)
is deferred to #221's opt-in: it is the prompt's own make-up.

| table | one row per | columns |
| --- | --- | --- |
| `turn_start` | user record that is not a tool's answer (`uuid`) | `ts`, `uuid`, `session_id`, `file_kind`, `is_sidechain`, `agent_id`, `entrypoint`, `origin_kind` (`origin.kind`), `prompt_source`, `turn_origin`, `scheduled_task_id`, `wakeup_source`, `is_meta`, `is_compact_summary`, `notification_kind`, `notification_status`, `notification_task_id`, `notification_tool_use_id`, `text_chars` |
| `tool_use` | `tool_use` block (`tool_use_id`) | `ts`, `tool_use_id`, `session_id`, `file_kind`, `is_sidechain`, `agent_id`, `turn_key` (`turn.dedup_key`), `name`, `mcp_server`, `caller_type`, `input_chars` |
| `tool_result` | `tool_result` block (`tool_use_id`) | `ts`, `tool_use_id`, `session_id`, `file_kind`, `is_sidechain`, `agent_id`, `result_chars`, `is_error` |
| `agent` | distinct `agent-<id>.meta.json` content | `agent_id`, `session_id`, `file_kind`, `workflow_run_id`, `agent_type`, `requested_model`, `is_fork`, `is_built_in`, `spawn_depth`, `request_shape`, `request_non_interactive`, `tool_use_id`, `parent_agent_id`, `effort`, `picked_effort_model`, `spawned_with_worktree`, `in_workflow_run` |
| `tool_call` (view) | `tool_use`, with its result | `tool_use`'s columns, `result_ts`, `result_chars`, `is_error` |

- **Where #275 proposed a `file` column**, the tables keep `session_id`,
  `file_kind` and `agent_id`: which transcript, without its path.
- **`notification_kind`** is read off a `<task-notification>` message's own
  tags: `monitor` when it carries an `<event>`, `background_command` or
  `agent_finished` by the start of its `<summary>`, else `other`. Status, task
  id and tool use id are kept only when they are short tokens. The summary is
  not kept (#275 proposed it, 200 characters): it quotes the description the
  Monitor or command was given, the user's or the model's own words. #230's
  `event_class` needs that text or a join across tables, so it is left to
  #230's views; the task id and the stream's end (`status` on a Monitor
  notification) are what an expiry or re-arm count needs.
- **`mcp_server`** is parsed from the tool's name (`mcp__<server>__<tool>`).
  The line's `attributionMcpServer` (the #543 note below suggested it) names
  the server a turn served, not the server of the tool it called: on a real
  tree it matched 2,106 MCP calls, differed on 477 and was missing on 2,791.
- **`agent`** leaves out `finished`, `stoppedByUser` and
  `worktreeCleanlyRemoved`: Claude Code writes them when the agent ends, up
  to 155 s after its last transcript line, so a row read during the run would
  lack them. A meta whose kept fields change is a second row; the later
  append is the later reading.

**One row per identity, idempotent.** The store keeps none of this, so the
archive is these rows' only record and nothing reconciles them: each table
keeps one row per `uuid`, `tool_use_id` or agent row, whatever arrives twice.
Replays are the common case, not the edge: on a real tree 30% of user records
and 41% of tool calls appear in more than one transcript (a forked subagent
replays its parent's conversation, a resumed session its own), nearly every
copy at the same instant. Both ingest paths keep the copy
`SelectableMetadataRow.isKept` picks (the earliest, then the file by bytes,
then every other value), as `isKept` does for turns, and the archive leaves
out a row whose identity it holds within a day of the batch's instants
(`metadataDedupMargin`), so a live cycle's append never reads the whole
table. A full scan's staged file is checked against everything.

**Both ingest paths.**
- *Live cycles* (`JSONLScanner`, only when the app passes a queue, so tests
  and diagnostic runs read what they did): one filter pass finds the turn
  candidates and the user records together
  (`TurnLineFilter.firstCandidate`: `"type":"user"` joins the patterns, two
  more vector loads a step). Each candidate line is walked by `JSONBytes`, not
  decoded: a tool result's bytes are skipped eight at a time and counted in
  the same pass, where `JSONDecoder` would build every string of the result,
  twice (`message.content` and `toolUseResult`). A subagent transcript's
  `meta.json` is read when the transcript is opened and its stamp moved. The
  rows go to `ArchiveMetadataQueue`, and `ArchiveSync` appends them on its
  next pass. A crash before that loses them until a full scan reads the lines
  again, like the #543 ledger.
- *Full scans*: **not in the scan.** A full scan is a new user's first
  launch, and the metadata query took as long again as the usage import
  (the cycle went from 11.7 s to 17.1 s). So `ArchiveImporter` only records a
  request (`raw-archive-staging/metadata-pass.json`, the projects folders and
  an attempt count) and the cycle stores and commits exactly as it would
  without the metadata. `ArchiveSync`'s next pass, on its own actor at
  utility priority, after the importer's database is closed and the scan
  has relieved its memory, runs the bulk pass: one DuckDB query,
  `metadataSQL`, rule for rule with the line scanner, written as a parquet
  file (millions of rows on a large tree, which never become Swift values)
  and ingested at once; agents by the same Swift reader the scanner uses.
  Nothing in a scan cycle waits on it, and nothing a view or an alert reads
  comes from these tables.
- *A pass cut short* (a quit, a crash) leaves nothing half done that
  matters: the attempt is counted in the request before the pass starts,
  rows already appended stay (one row per identity, so the retry adds only
  the rest), and a half-written file is discarded. The next pass retries
  once; a request two passes failed to finish is dropped and logged, and the
  next full scan asks again.
  Memory shaped the query, under the importer's 1.5 GB cap: its first form
  needed 2.9 GB on 2.9 GB of real transcripts. Every `json_extract` call
  parses the whole line again, and DuckDB holds every parse of a 2,048-line
  chunk at once, so a line is parsed once, by fixed paths (its first block's
  fields among them; the content array only for a turn start or a line with
  more than one block). A UNION over a shared CTE got that CTE materialized,
  tool result content and all, so each line becomes a list of small structs,
  unnested. And `json_tree` in a correlated subquery held every tool input at
  once, so an input's string characters are counted from its minified JSON
  text, row by row (`stringValueChars`).
- `ArchiveMetadataTests` (`make test-ingest-parity`) archives a tree of every
  shape through both and compares every row of every table;
  `make archive-metadata-gate CLAUDE=<frozen dir> ARCHIVE=<archive>` is the
  differential gate on real data: an independent Python pass over the JSONL
  against the archive, per UTC day, turn starts by origin and tool calls and
  their result characters by tool, within 0.5%.

**What it costs** (2026-12-05, frozen copies of 1,152 real transcripts,
2.88 GB; release builds; `bin/dev-jsonl-bench.sh`, `make ingest-harness`,
whose phases now report the process's peak footprint):

| | without | with |
| --- | --- | --- |
| line scanner, every file (bench `scanner: scan`) | 4.43 s, 89.0 G instructions | 5.68 s, 110.7 G (+24%) |
| its filter pass alone | 0.54 s, 9.2 G | 0.56 s, 9.7 G (+5%) |
| full scan through DuckDB: the cycle, to its usage commit; its peak | 11.9 s; 1.00 GB | 11.3 s; 0.99 GB |
| then the archive pass; its peak | 3.9 s; 0.22 GB | 3.9 s; 0.19 GB |
| then the bulk metadata pass (one thread); its peak | none | 6.0 s; 0.81 GB |
| full scan through the line parser: parse phase, peak resident | 12.8 s, 0.47 GB | 16.4 s, 0.64 GB |
| archive file | 7.6 MB | 21.0 MB |

The scanner without a queue is unchanged (88.97 G instructions before the
branch, 88.98 G after). A live cycle costs what it did plus about a quarter,
of the few new bytes it reads. The full scan's cycle is the same with the
metadata as without it (the two runs differ by noise): the pass runs after
it, and its own peak stays under the cycle's. At two threads it took 3.2 s
and peaked at 1.09 GB, above the cycle's, so it runs on one. Run inside the
cycle, as first built, it made the cycle 17.1 s (14.4 s at two threads,
1.49 GB). The tables held 7,136 turn starts, 87,231 tool uses, 87,227 results
and 885 agents: 13.4 MB, about 74 bytes a row, most of it `tool_use_id` (in
both halves, about 22 random characters each) and `turn_key`. Both ingest
paths left the same 182,479 rows, and the gate found every cell equal
(191,432,745 result characters on each side).

## The bug the gate found (this one DID ship)

Claude Code appends the same assistant message to the transcript several times
while it streams. Copies share `${messageId}:${requestId}`, `input` and
`cache_read` are identical, and only the last carries the real `output_tokens`
plus a non-null `stop_reason`:

```
18:31:20.543  output=1    stop_reason=null
18:31:22.947  output=1    stop_reason=null
18:31:23.564  output=289  stop_reason="tool_use"
```

Dedup was first-wins — correct for *replayed* duplicates (which is what
ccusage's rule addresses, and where we got it), wrong for *streamed* ones. On
the frozen corpus that discarded **29,533,409 output tokens, 63% of the output
recorded**, ~$443 at Opus output rates. ccusage very likely shares it.

Precedence is now `ParsedUsageEntry.supersedes`: prefer the finished message,
else the larger output. Comparing on output alone is provably sufficient here —
across 54,046 keys, **no** key had a finished copy whose output wasn't also the
maximum — and 6.3% of keys never get a finished copy at all (interrupted
messages), so "largest wins" resolves those too rather than dropping them.

This fix is **in main**. `currentScanVersion` bumped to `"3"` repairs existing stores: the bump wipes
cursors, every transcript is re-read, and the persister now *upgrades* a stored
row instead of skipping it. Rows whose transcripts Claude Code has since
rotated away keep their old values — we never delete a sample we can't
re-derive.

## Independently verified against ccusage (2026-08-04)

The dedup fix was checked against a *fresh* `bun x ccusage daily --json` on
the same machine — an external tool that still has the first-wins bug — over
the 37 days both cover:

```
inputTokens    match 18/37       cacheRead      match 18/37
cacheCreation  match 19/37       (Pacer 5m+1h summed vs ccusage flat)
outputTokens   Pacer higher 16 · equal 18 · lower 3   →  1.31x overall
```

Reading that correctly matters, because none of these are failures:

- **Exact matches on input/cacheRead/cacheCreation** are the real check: those
  fields were untouched by the fix, and they agree on every day where Pacer's
  retained history and ccusage's on-disk view coincide.
- **Pacer higher on output** is the fix. ccusage keeps the mid-stream copy;
  we keep the finished one. 1.31x is the same direction and rough size as the
  63% figure measured on the frozen corpus.
- **Days where they diverge on input/cacheRead** are the retention asymmetry —
  Pacer keeps rows whose transcripts Claude Code has since pruned, ccusage
  only sees what's on disk today.
- **The three days Pacer reads LOWER on output** are that asymmetry pointing
  the other way plus live drift: a repair can only fix rows whose transcripts
  still exist, so a day with pruned files keeps unrepairable partials while
  ccusage re-reads only the survivors (all finished). The third is today,
  still being written.

Re-run this after any ingest change. `ccusage` reports `period` (not `date`)
and now carries an `agent` field, so filter before comparing.

## Two performance lessons, both learned the hard way (both fixes DID ship)

Both were found by running against a **real 189k-row store**, and neither was
visible in a synthetic cold start.

**One fetch per item is pathological on bulk paths.** Two places did an indexed
lookup per item — optimal for the handful an incremental cycle touches, ruinous
for the thousands a full scan does:

- the dedup upgrade path fetched by `dedupKey` per upgraded row: 98% CPU and
  **>2 GB resident** before it finished. A fresh store has *nothing* to
  upgrade, so no synthetic test could have caught it.
- `saveCursors` fetched by path per cursor: 1,701 round-trips to avoid reading
  a 1,701-row table — **33.7 s of a 70 s scan**.

Both now switch strategy above a threshold. When you add a bulk path, ask what
it does at 100× the item count.

**Don't re-read the same table per worker.** All four rollup workers fetched
the entire sample table into their own `ModelContext`. They can't share
SwiftData objects (context-bound, separate actors), so they share
`SampleSnapshot` — a `Sendable` value projection built at most once per cycle
by `SampleSnapshotCache`, lazily, so incremental cycles never materialize it.

## Where cold start stands

```
                 before    after
parse            39.5 s     4.3 s
project rollup    3,240 ms   116 ms
session rollup    3,219 ms   101 ms
cursor save      33,673 ms  batched
TOTAL             74.8 s    15.8 s
```

Remaining hot spot is the **hourly rollup**. It is *compute*, not fetch — it
reuses the shared snapshot.

An earlier version of this doc blamed 54k `Calendar.component(.hour:)` calls
and flagged the guess as unverified. **That guess was wrong**, and it's
recorded here so nobody spends the DST risk on it: benchmarked at the real row
count, `Calendar.component(.hour:)` costs **13.3 ms total** for 54,046 rows.
Timezone-offset arithmetic would get that to 4.1 ms — saving 9 ms, against a
multi-second phase. Not the problem.

What is measurable: the hourly rollup emits **1,470 rows to daily's 184**, an
8× fan-out, and on a cold start every one is new. Its cost tracks the number
of aggregate rows it materializes, which is inherent to bucketing by hour.
Anything further needs a profile, not another hypothesis — do not "optimize"
this from a plausible story again.

## The archive — built, and what it still doesn't do

An immutable columnar archive of raw rows, kept forever (Pacer never deletes
raw data — that's what makes retrospective model evaluation and re-deriving
past mistakes possible). `App/Archive/RawArchive.swift`, fed by `ArchiveSync`
off the live scan.

**It writes a second copy, and that's the current state of it.** The 8x win
below only materialises once SwiftData stops holding full history and keeps a
recent window plus rollups — which it can't do until something else holds the
rest, which is why the archive had to exist first. Until then the cost is
~13 MB of duplication and the benefit is that the raw truth is queryable
analytically. What was measured:

- **8× storage.** Same rows, nothing dropped: SQLite 99.7 MB (55.5 data +
  44.2 indexes) vs DuckDB 13.0 MB. Projected to 5 years at the maintainer's
  rate (2.78M rows): **1,460 MB vs 180 MB**. The cause is structural — 75% of a
  row is strings, nearly all low-cardinality repeats (`projectPath` 60 distinct
  values, `model` 8) that columnar dictionary-encodes for free.
- **Don't archive raw transcript text.** Verbatim lines cost 1,819 MB from a
  1.8 GB corpus — no compression win, because long unique JSON strings defeat
  the string encodings. Re-serialized via `to_json` it's worse, 2,500 MB. The
  8× is a property of *typed columns*. And the transcripts already live in
  `~/.claude`; re-read them rather than duplicating them. (Only while they
  last: Claude Code deletes them after `cleanupPeriodDays`. What that costs
  is in [Transcripts and history](#transcripts-and-history); keeping them is
  #221.)
- **The seam.** Raw `TokenSample` is read by the scan/dedup write path, the
  rollup recomputers, one modal, two `fetchLimit=1` probes, and the alias
  migration. The engine already runs off rollups. So nothing interactive needs
  the full archive — SwiftData could keep rollups plus a hot window, with the
  archive holding everything. The hot window would be a *cache, not the
  record*, so trimming it is not deleting data.
- **A consequence worth wanting.** A columnar archive can't do cheap `UPDATE`s,
  which forces canonicalization (the alias rewrite in `SamplePersister`) and
  re-pricing (`costRecomputeVersion`) to become read-time views instead of
  table rewrites. That's better than mutating truth in place, which is what we
  do today.
- **Dedup must not depend on a hot-window length.** Measured across 1,697
  transcripts: 12% of keys are replayed across files, reach-back p50 0.05 d,
  p99 6.07 d, max 7.15 d. A 30-day window covers 100% — but `--resume` can
  target an arbitrarily old session, so build the dedup set from the archive's
  dedup column at startup instead of betting on a window. Store 64-bit hashes,
  not 57-character strings: `seenDedupKeys` is ~20 MB today and would be
  ~300 MB at five years.

## Transcripts and history

Written 2026-12-04, for a Mac that keeps every transcript
(`cleanupPeriodDays` 36500): about 9,500 files, 33.8 GB, the largest 727 MB.
Two questions: does Pacer need the transcripts to stay, and does a growing
pile of them cost it repeated reads?

**Pacer does not need transcripts to persist.** A turn is read from its
transcript once, into a `TokenSample` row in the store. From then on
everything Pacer shows comes from the store: the rollups are rebuilt from
`TokenSample`, the raw archive is written from it, and nothing reads a
transcript to draw a number. Claude Code's 30-day cleanup, or deleting
transcripts by hand, removes nothing Pacer has already read.

### What deleting a transcript loses

- **Nothing in the store.** No path deletes a `TokenSample` because its
  transcript is gone. Rows are made only from parsed transcript lines
  (`SamplePersister.insert`) and deleted only by `repairDuplicateSamples`,
  which keeps one copy of a key stored twice. The launch prune
  (`pruneStaleCursors`) drops a vanished file's *cursor*, never its rows. A
  full re-read only inserts or updates rows. `IngestParityTests` pins it
  for both ingest paths: a stored turn whose transcript is gone is left as it
  was.
- **Later repairs, for those turns.** A `currentScanVersion` bump re-derives
  history by re-reading every transcript. A turn whose transcript is gone
  keeps the values it was stored with: "3" (the streamed-output fix) and "4"
  (speed, region, multi-call splits) left such rows as they were. They are
  kept, not repaired.
- **Not a lost store's history, since #526.** If the store itself is gone
  (`make clean-data`, a store that cannot be opened, a new Mac with the
  archive copied over), the first launch rebuilds it from the transcripts
  still on disk and then puts back, from the raw archive
  (`raw-archive.duckdb`, beside the store), every turn they no longer hold.
  Every launch does the same for any turn the archive holds and the store
  lacks. See [Restoring the store from the archive](#restoring-the-store-from-the-archive-526).
  Until #526 the archive was read only by the round-trip check, and history
  older than the oldest transcript survived only there or in a backup.
- **What Pacer never stored.** A transcript carries more than a turn's
  tokens. Since #543 the raw archive keeps every per-turn number, label and
  short id a line carries (stop reason, service tier, web searches, subagent,
  effort, which skill or MCP tool, main or subagent transcript; the list is in
  [the #543 update](#update-2026-12-04--turn-keeps-every-observation-a-line-carries-543-222)).
  Tool calls and their sizes, what started a turn and how each subagent was
  spawned are not per-turn fields of a usage line; since #275 the archive
  keeps them in tables of their own
  ([the #275 update](#update-2026-12-05--what-a-session-did-beside-its-turns-275)).
  Prompts and every other text go with the transcript (#221).

### Which passes read transcripts

| pass | when | reads |
|---|---|---|
| incremental scan | an FSEvents hint, the backstop walk, launch | a `stat` per candidate; opens only a file whose size or mtime moved, from its cursor |
| full scan (bulk importer, line parser as fallback) | first launch (no `scanVersion`), a `currentScanVersion` bump | every transcript, whole |
| data canary (#353) | once a day | each finished session's transcripts, once; at most 2 GiB a session, about 1 GiB a run |
| cost rebuild | a `costRecomputeVersion` bump, a cost-mode change | store |
| path canonicalization | its version, an alias change | store |
| duplicate repair, dedup index rebuild | their version, the hourly archive check, an index that disagrees | store |
| schema change | a release that adds a model or column | store (migration; new rollups bootstrap from samples) |
| archive append, reconcile, hourly check, full reconcile | after a cycle, every 30 min, hourly, after a failed check | store and archive |
| archive restore (#526) | each launch's first cycle | archive and the hourly rollup's day counts; the short days' archived turns |
| closed-bucket verify | each closed hour and day | store |
| `make verify-data`, `make verify-archive` | by hand | store; store and archive |
| `make ingest-harness`, `make test-ingest-parity`, cold-start probe | by hand, CI | a frozen copy or fixtures |

Only the first three ever open a transcript, and only the second reads them
all.

### How ingestion stays incremental

`JSONLFileCursor` keeps, per file, the offset just past the last whole line
read and the mtime seen then. `JSONLScanner` compares both with a `stat`:

- **Unchanged** (offset equals size, same mtime): skipped. Not opened.
- **Grown**: opened, seeked to the offset, read to the last newline. Only the
  new bytes, and of their lines only those that can hold a turn are decoded
  (`TurnLineFilter`: a line holding `"assistant"`, a `\u006`/`\u007` escape
  or a NUL byte; about 15% of a real tree's bytes). The rest are skipped by a
  vector pass over the bytes, never parsed.
- **Touched** (same size, new mtime): opened, seeked to the end, nothing
  read; the cursor takes the new mtime.
- **Shrunk** (size below the offset): read again from byte 0, counted as
  `data.cursor_reset`. Dedup (rules 1 and 7) makes that a no-op for every turn
  already stored.
- **Last line unterminated**: not consumed until its newline arrives, so a
  half-written line is never parsed. A file left that way for good (a crash
  mid-write) has that tail re-read by each walk: bounded by the one line.
- **Deleted**: its cursor goes at the next launch; its rows stay.

Finding candidates is a `stat` per file: a cycle FSEvents triggered stats only
the paths it reported, and a walk (at launch, every 5 minutes when FSEvents
is quiet, after nine skipped backstops while it is busy) enumerates the tree
with size, mtime and type prefetched. Cursors stay in memory after the first
cycle, and only the cursors of opened files are written back. A full scan
seeds every cursor at the end of the last whole line it read
(`ArchiveImporter.fileMarks`), so the next cycle resumes there.

**Why not the inode.** Cursors are keyed on path, not inode. Claude Code
appends in place and a resumed session writes a new file, so a live
transcript's inode never changes. A tool that rewrites files by atomic rename
(some sync and backup tools) changes it on every write, and keying on it
would turn each of those into a whole-file re-read: 727 MB every time that
one file changed. A shorter replacement is re-read anyway, and a longer one
with the same head resumes correctly. Only a longer file with different
content would be read from the old offset, and nothing Claude Code does
writes one.

### Measured on the 33.8 GB tree (read-only)

- **Cursors** (store, 2026-12-04): 9,532. 9,522 at their file's exact size
  and mtime, so skipped; 9 behind by 171.6 KB in all, every one a session
  being written; 1 touched. None left behind by an unterminated line. The
  727 MB transcript's cursor was at its size, with its mtime.
- **Around that file's last write** (three minutes of scan lines): 1-4 files
  opened per cycle, 1-8 entries parsed, a scan phase of 1-52 ms. Reading it
  whole would take about 14 s through the line parser, at the rate it parsed
  the 1.8 GB corpus above; since the read path was rebuilt (2026-12-04,
  `docs/perf-tuning.md`, "The transcript read path") about 1 s.
- **Five days of log** (7,745 logged incremental cycles): entries parsed per cycle
  p50 4, p99 170, max 1,097. No full scan, no unreadable file, no stale cursor
  pruned.
- **Walks**: 358 over about 8,700 files each. 299 opened nothing and none
  opened more than 25. The scan phase was 268 ms at best and 2.1 s at the
  median on a loaded Mac; a bare `stat` of all 9,520 files outside the app
  took 79-209 ms. A walk costs per file, not per byte.

### The cost of keeping every transcript

- **Day to day, the bytes are free.** What grows as transcripts pile up is the
  file count: a `stat` per file per walk and a cursor row per file (9,532 rows,
  held in memory).
- **A full re-read reads every byte**: 33.8 GB here, about 19 times the 1.8 GB
  corpus the importer did in 12.4 s. Not timed at this size. Only a first
  launch or a `currentScanVersion` bump does it, and the bump's history
  (`ScanCoordinator.currentScanVersion`) says why each one was worth it.
- **What the bytes buy:** a repair that reaches old turns, and a rebuild
  from scratch that reaches all of them field for field. While the store or
  the archive lasts, deleting transcripts costs Pacer no turn; a turn the
  archive alone brings back lacks what the archive doesn't keep (below).

### Restoring the store from the archive (#526)

Since #526 the archive is read back. On every launch, any turn it holds that
the store lacks, by dedup key, is put back into the store. An empty store
(`make clean-data`, a store that could not be opened, a new Mac with the
archive copied over) is the largest case, and a store rebuilt from 30 days
of transcripts beside an archive holding a year the common one. A store
restored from an older backup gets back the turns archived after it.

- **The check, every launch.** Turns per local date on each side: the
  archive's from one `GROUP BY` on `turn.date`, the store's from the hourly
  rollup's `sampleCount`, on a read-only SQLite connection of its own. A date
  where the archive holds more is short. A launch that finds none reads
  nothing else. A date flagged that a pass then finds whole by key (a turn
  filed under another date than the archive's, after a rebuild in another
  time zone) is remembered with the archive's count then
  (`archive_restore_checked`), so it isn't read again while that count holds.
  The store's count is the rollup's, so a date flagged and then found whole
  by key has rollups behind its samples. A quit part-way through a restore
  leaves exactly that: turns committed by batch saves, their rollups not yet
  built, and the clean quit writes the dedup index, so the next launch gets
  no integrity check for free. So a turn the restore finds already stored
  still marks its day, hour, project and session buckets for the cycle's
  rebuild, and the record is written by that cycle after its rollups, never
  ahead of them: a quit in between leaves the date to be checked again.
- **The restore, for short dates only, after the transcripts.** The cycle
  reads its transcripts first (all of them on a first launch), then offers
  each short date's archived turns to the persister
  (`SamplePersister.restore`). A key the store holds stays as it is (rule 1)
  unless the archived copy has more output (rule 7); the rest are inserted,
  and their rollup buckets rebuilt by the cycle's recomputers like any
  insert's. So a turn both hold keeps the transcript's copy, thinking tokens
  and a Desktop agent's project included. On a cycle that re-reads every
  transcript, the archive's recorded accounts are handed over first: a turn
  read back from a transcript gets the account the store had given it, not
  the trail's, which begins at this launch and would leave history
  unattributed.
- **The archive's own copy of each turn.** `RestoredTurn` is what
  `ArchiveSync` wrote: one copy per key, the one the collapse keeps
  (`collapseOrder`), with the archived `date` and `local_hour` (the turn stays
  where it was filed, whatever this Mac's time zone), and `sampled_at` read
  back so it archives as the same microsecond (`ArchiveRow.date(fromMicros:)`;
  otherwise the reconcile would see every restored turn as rewritten and
  append it again). A keyless turn is matched by model, microsecond and
  tokens, as a count: the n-th archived copy is taken when the store holds
  fewer than n. Never within a tolerance: a real archive holds keyless turns
  half a millisecond apart with equal tokens, and a 1 ms window dropped one.
- **What a restore can't give back.** For a turn archived before #543:
  `thinking_tokens` (nil, "not reported"), and the project of a Claude
  Desktop agent-mode turn whose transcript is gone (the archive has only its
  sandbox `cwd`, so it comes back under that rather than
  `Claude Desktop (agent)`). Since #543 both come back: thinking tokens from
  `thinking_tokens`, and the agent project from the archived `root_path`, by
  the scan's own rule. An account for a turn archived before #352 (NULL there
  is "not recorded", so the turn is unattributed, never guessed). User
  aliases, which lived in the lost store. The line fields #543 added
  (below) are archive-only: the store has no column for them, so a restore
  leaves them where they are.
- **An account corrected after the turn was archived.** `account_id` is the
  attribution at archive time, and the archive holds append-only
  observations: a later restamp in the store (the trail correcting a refuted
  account, Claude Desktop's session records, `make reassign-account`) is not
  written to it, and the reconcile's fingerprint leaves the account out, so
  the row is never re-appended either. A restore gives back the account the
  turn had when it was archived, and on a cycle that re-reads every
  transcript the archive's recorded account outranks the trail, so a
  corrected turn goes back to its old account. Only a store loss shows it:
  while the store lasts, it holds the correction. #547 proposes an
  append-only correction table the restore applies last.
- **Safety.** The archive is opened read-only (`access_mode=READ_ONLY`): no
  table created, no column added, no duplicate collapsed, so a restore can't
  change it. Never a second handle beside the writer: each read opens the
  file and closes it before returning, and the restore runs inside the
  launch's first scan cycle, before `ArchiveSync` (on `ArchiveActor` since
  #527) first opens it, which it does only after a cycle has ended. A writer
  open in this process refuses the read (`inUse`), and a writer opening waits
  out a read in progress (a per-file lock in `RawArchive`). Its inserts are
  the cycle's own, so `ScanCoordinator.quietMark(on:)` covers them like any
  insert. An
  archive whose recorded schema (`archive_meta.schema_version`, written by the
  writer since #526) is newer than this build's, or whose `turn` has a column
  this build doesn't know, is refused with a log line. Any refusal or read
  error costs the restore, not the launch: the transcripts feed the store as
  before. A quit stops it between dates, and the next launch's check finds
  what is still short.
- **Measured on copies of a real archive and store** (2026-12-04; 1,338,404
  archived turns over 203 days; a debug build at utility priority on a
  loaded Mac, so the times are an upper bound). Into an empty store, the
  check took 0.28 s and the pass 163 s, every archived turn restored, and the
  rollups 28 s more (1.45 GB peak resident, 5.8 GB written in batch saves).
  Against a `.backup` of the live store, all 1,338,404 keys came back with
  the same instant, date, hour, model, six token fields, stored cost,
  session, `cwd` and version; 202 of 203 days matched in count and all six
  totals, and their daily rollup costs to the cent and below. The other day
  was today: 51 turns written after the archive copy's last sync.
  `ArchiveSync`'s next pass appended nothing and its integrity check passed.
  What differed is what the archive doesn't keep: thinking tokens (458,693
  rows), the account of the 1,025,217 turns archived before #352 (the other
  313,187 came back with theirs), speed and region on those turns (all `standard`,
  `global` or `not_available`, so nothing priced differently), and 179,932
  project paths after the second cycle's auto-aliases, the rest of the alias
  table having gone with the store. On the live store the archive held no
  turn it lacked, by key, and the launch check found every day whole in
  16 ms (13 ms archive, 3 ms store), or 293 ms with the 6.6 MB WAL the live
  archive carried, which a read-only open replays.
- **What it counts can't see.** A date where the store lacks some turns and
  holds as many the archive lacks reads as whole. Past the reconcile's 30-day
  window the store holds none the archive lacks; within it, the hourly
  integrity check compares the two sides' sums.

## chDB / ClickHouse: evaluated, rejected

macOS arm64 `libchdb` is **82.6 MB compressed** (176 MB static) against a
28 MB app — roughly an order of magnitude worse than DuckDB for no measurable
gain at this scale. MergeTree's background merge threads also fight the ~0%
idle CPU. ClickHouse would be the right call only if Pacer ever grows a
server-side component.
