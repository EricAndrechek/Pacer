# Performance tuning — where we landed and what's left

A fresh agent picking up perf work in Pacer should read this first, then
`AGENTS.md` → "Performance — invariants and patterns" for the timeless
rules. Live ops state (cycle stats, current bottlenecks) is in
`~/Library/Logs/Pacer/perf-loop-state.md`; that file is overwritten by
later overnight loops, so don't put durable knowledge there.

## TL;DR — current state

- **Physical footprint ≈ 200 MB idle** (was 646 MB before 2026-08-04).
- **Startup `prep` ≈ 40 ms** on a 190k-row store (was 12.5 s). The dedup map
  is persisted beside the store (`DedupIndex`) instead of rebuilt by walking
  every row. See "Memory and startup (2026-08-04)".
- **Cold start ≈ 41 s** for a first launch over a 1,697-file history (was
  75 s).
- **p50 scan cycle ≈ 100 ms** (was 1500 ms at start of the 2026-05 work).
- **Idle CPU ≈ 0 %** with brief spikes during actual scan cycles (was
  105 % sustained).
- **Backstop full walks** during idle: ≤ 1 per 30 min (was 30+).
- **Remaining variance**: p90 ≈ 1100 ms on FSEvents-hinted insert cycles.
  Confirmed cause is MainActor-resume latency after `await scanner.scan`
  while the previous cycle's save is still propagating `@Query`
  refreshes. Fixing this needs the scan loop off MainActor — see
  "Open work" below.

## How to investigate

1. **Phase-timed log lines.** Every `[ScanCoordinator] scan: ...` line in
   `~/Library/Logs/Pacer/Pacer.err.log` ends with a bracketed phase
   tail:
   ```
   [autoA=N prep=N mig=N consume=N scan=N flush=N curs=N
    dailyR=N hourR=N projR=N sessR=N probe=N save=N notif=N]
   ```
   Read left-to-right through the cycle. `fast=N/M` shows how many
   dirty pairs took the daily recomputer's incremental fast path vs
   full recompute; `hFast=`, `pFast=` and `sFast=` give the same ratio
   for the hourly, project and session rollups. Occasional gaps are
   pollution (recovery / cost-version bump / migration / a live check:
   a bucket rebuilt from its samples after a write, a close or the sweep,
   logged as `verify: rebuilding daily a project b hourly c`, #151, and
   followed by `verify: drift daily a/b …`: how many of the rebuilt rows
   were wrong, #653). A
   ratio that stays near `0/M` cycle after cycle is a
   fast path that has silently stopped applying — `sFast` sat there for
   months, costing 1–2 s a cycle, because only the daily ratio was logged.
   `sMiss=p/e/u` says why sessions missed: polluted (samples rewritten
   underneath; `sPol=` names the rule, e.g. `restamp:1`), expired
   (`SessionRollupCache.maxAge`), or uncached (first touch). New turns and
   streamed upgrades are deltas, however many arrive in one scan (#180,
   #177), so `sPol=cap` only shows on a read of history. `lag=N`, after
   `ms=`, is how far the store ran behind the transcripts: seconds from the
   newest turn the cycle inserted to its commit (#608, "Scan priority on a
   loaded Mac", below).
2. **`make perf-snapshot`.** One-shot CLI: 10 s `sample(1)` CPU
   profile, 5× `top` snapshots, last 500 log lines distilled into
   P50/P90/P99 + per-phase median, sqlite row counts. Output:
   `~/Library/Logs/Pacer/perf-snapshots/<ts>/summary.txt`. Skip the
   GUI; this answers "is something hot, and where" without it.
3. **Raw `sample(1)`** when phase data doesn't pinpoint:
   `sample $(pgrep -f '/Pacer\.app/Contents/MacOS/Pacer') 10 -file /tmp/p.txt`,
   then grep for `_layoutSubtreeIfNeeded`, `cacheDisplayInRect`,
   `_updateReplicants`, `_scalableMinSize` — those are the AppKit hot
   paths the SwiftUI animations hit when they're misconfigured.
4. **Read wall-clock timings with two caveats.**
   - **A background app is throttled.** While Pacer sits behind other
     windows, macOS slows it down, and a duration measured by wall clock
     (a phase timing, the pace chart's `body build` line) can be ten times
     its CPU cost with nobody waiting on it. The pace chart logged 4,444
     body builds of 100 ms or more in five days, and none within 90 s of a
     click (#173). `[MainThread] stalled Nms (cpu Nms)` reports both: CPU
     close to wall time means the main thread was working; far below means
     it was waiting (a lock, a fetch blocked on another context's write)
     or throttled (#168).
   - **`make install` builds Debug.** That is what keeps Sparkle's
     automatic update checks off a dev build (`PacerUpdater.swift`). Swift
     data preparation runs about 2.2× slower than in the Release build the
     DMG ships: the pace chart's column build over 30,200 points measured
     14 ms Debug against 6.4 ms Release. Framework time (SwiftUI, SwiftData,
     Foundation) is optimised either way.

## What got fixed (chronological)

Each commit is self-contained and documented in its own message. Listed
here so a fresh agent can grep `git log -p <hash>` for the diff and the
prose rationale together.

| # | Hash | Mechanism | Measured win |
|---|------|-----------|--------------|
| 1 | `a65b5ca` | `PhaseTimings` + `bin/dev-perf-snapshot.sh` | (tooling) |
| 2 | `f7f0fe5` | Daily/hourly/project recomputers: delta-apply fast path when (pair has pending samples) AND (not polluted) AND (existing row found). Tracked via `pendingPairSamples` / `pollutedDailyPairs` etc. in `SamplePersister`. | dailyR 419 ms→1 ms, hourR 411 ms→0 ms, projR 281 ms→0 ms |
| 3 | `0730115` | FSEvents-targeted scan (scanner gets a `hintedPaths` set, stats just those instead of walking ~900 files) + sync emit (entries buffered in lock-protected `InsertSink`, one MainActor flush at end instead of N hops) + `SampleCostCache` reads (recomputers stop awaiting `PricingTable.shared`) | scan phase 340 ms→2-5 ms on hinted cycles; consume= phase 143 ms→0 ms |
| 4 | `5b35aed` | Watcher `recordChangedPathsAndCoalesce` only fires `coalesceTrigger()` if a `.jsonl` path was in the FSEvent batch | breaks the @Query-refresh-storm feedback loop |
| 5 | `3eb927a` | Auto-aliaser throttled to 60 s + skipped when distinct-project-path set is unchanged | autoA 1200 ms spikes → ≤ 30 ms |
| 6 | `3d6e94b` | Removed `ActivityDot` `.repeatForever(autoreverses: true)` opacity+scale pulse | **CPU 105 %→25 %** |
| 7 | `92d6d32` | Removed `FreshnessPulse` `TimelineView(.animation(12fps))` halo from the toolbar | **CPU 25 %→15 %** |
| 8 | `e531904` | Session recomputer fast path (mirrors #2, with same-`topModel` guard for the per-model token leader) | sessR 290 ms→0 ms |
| 9 | `109bdb1` | Backstop skips its emit when an `.jsonl` FSEvent fired within `liveBackstopSeconds`; safety net forces a fire after 9 consecutive skips | drops full walks during active typing |
| 10 | `edc6916` | `flushPending` checks `changedPaths.isEmpty` before yielding — races between in-flight scans draining the set and pending coalesces were producing ~30 spurious `files=0 skipped=915` full walks per 12 min | removed that whole class of cycles |
| 11 | `8c85baa` | FSEvents coalesce window 0.5 s → 2.0 s | bundles a typical assistant turn's 3-8 writes into 1 scan+save |
| 12 | `6cf0cea` | `JSONLFileCursor` cached in memory (`cursorsCache`); `saveCursors` does per-path predicate fetch instead of full-table fetch | prep 100 ms→6 ms, curs 60 ms→0 ms |
| 13 | `22742bb` | `StatsCacheProbe` throttled to 60 s | probe 30-278 ms→0 ms between runs |
| 14 | `fddc31a` | `visibleBackstop` 60 s → 300 s | ~70 % of idle-window cycles eliminated |
| 15 | `ba2abe1` | One-shot stale-cursor prune at startup | 1072→931 cursors, perm reduction |
| 16 | `23aff7d6` | PaceChartCard body no longer walks the history: PaceSeriesPrep built off main once per reload and once per minute, assigned with its data; liveKey on whole shown % | Debug body 100–150 ms → lookups; forecast passes ~110/h → refits + whole-point moves |
| 17 | #428 | Dashboard tab holds no `@Query`: rollup cards read off main on `DashboardRollupKey` (gated `SampleWriteSignal.dashboardGeneration`), pace card's accounts on `AccountList.dashboardGeneration`, welcome probe stops at the first data, model palette read off main and only on scans | see "Main-thread work while every display sleeps" (to be measured on the installed build) |
| 18 | #428 (2nd pass) | Menu bar label and dropdown key on the gated signals (`…UsageKey.current`, `…LimitsKey.current`, `LiveMeterBoard.dashboardValues`, gated engine recomputes); widget reload requests held for the wake (`WidgetReloadDeferral`); every `TimelineView` on `PacerMinuteTimeline` / `PacerFifteenSecondTimeline` (`PacerViewClock`, gated); stall lines name what ran (`MainThreadTrail`) | asleep: status item re-layout was 46-58% of main-thread CPU in two time profiles; to be measured on the installed build |
| 19 | #505 | `TokenPoolStatus.dashboard` and `AccountTotalsStatus.dashboardTotals` (gated copies); the closed dropdown draws nothing (`MenuDropdownDrawing`, its reads keep running); App Group defaults observers read off main (`CoalescedRead`) | asleep after #506: 2-15 stalls/h, 0.1-0.3 s CPU/h; `token pool` was 9 of ~30 asleep stalls |
| 20 | #505 (3rd pass) | The menu bar label reads `MenuBarLabelSettings` (assigned only on a real change) instead of `@AppStorage`; the telemetry send budget's app-only counts persist in `PacerPreferences.privateStore` (feedback, shared with the CLI, stays in the App Group store) | the night of 2026-12-02: 62 asleep `menu bar label` stalls (48 right after `defaults change`), 18 `status item layout`, against 2 and 1 the night before |
| 21 | #177 | A scan's new turns are a delta on the session's cached totals however many arrive: the session rollup lost its 32-per-session cap (`sPol=cap`, a full rebuild of the session); a 4,096-sample budget per pass bounds what the pending lists hold | 73 turns into one 17k-turn session in one scan, real store copy (`make ingest-harness`, `PACER_INGEST_THEN_CLAUDE_DIRS`): sessR 3,272 / 895 ms → 43 / 42 ms; owner's log before: 101 such cycles in 60 h, 2,402 s |
| 22 | perf/fast-jsonl | Transcript lines split with `memchr` into one 1 MB read buffer (`TranscriptLineReader`), not a Swift loop appending every byte | the split: 75.9 G instructions → 1.03 G on 929 MB of real transcripts |
| 23 | perf/fast-jsonl | Only lines that can hold a turn are decoded (`TurnLineFilter`: one vector pass for `"assistant"`, `\u006`/`\u007` escapes and NUL bytes); 85% of the bytes are never parsed | lines decoded 155,726 → 33,741; 137 of 929 MB |
| 24 | perf/fast-jsonl | `JSONLLineParser.claudeCodeTimestamp` reads Claude Code's timestamp shape directly, the formatter only for any other (bit-identical `Date`s) | 25.8 G → 0.02 G for 30,629 timestamps; the bulk importer's too |
| 25 | #653 | `dedup-index.bin` written once the dedup map is quiet ten minutes, and at a quit, not hourly while turns arrive | 22.7 → 8.3 writes a day of 37 MB on a 1.55M-turn store (0.85 → 0.31 GB), replayed |
| 26 | #653 | Project-day rebuild reads SQLite through the smaller of the date and project-path indexes (`RawSampleReader.BucketReader`), not a fetch planned on the project's whole history | busiest day, 55 project-days: max 1,178 → 147 ms, p90 55 → 20 ms |
| 27 | #653 | Live verifier: a written bucket checked once quiet 15 min, not 5 min after its first write; drift counted (`verify: drift`) | 0 drift in 572 rebuilt rows; project-day rebuilds ~1,790 → ~1,270 a day, replayed |

Plus a `bin/dev-install.sh` `PACER_DEV_SKIP_NOTARIZE=1` escape hatch
when the notarytool keychain profile is missing (the user's
`pacer-notarization` profile was lost mid-session; restore with
`xcrun notarytool store-credentials pacer-notarization …`).

## Anti-patterns this session uncovered

These all hid behind seemingly-benign SwiftUI/SwiftData APIs. The
mechanisms are subtle enough that grep won't catch them in review.

1. **`.repeatForever` animations in views hosted by `NSStatusItem`.**
   Each frame triggers SwiftUI body re-eval → NSHostingView signals
   change → NSStatusItem `_updateReplicants` → `cacheDisplayInRect`
   rasterizes the whole status item to a bitmap at 60 Hz. Use a static
   indicator + state changes via discrete `withAnimation` instead.
2. **`TimelineView(.animation)` inside `NSToolbarItem` subviews.**
   Even with a fixed external frame, each tick rebuilds the SwiftUI
   tree → NSHostingView size-change signal → `NSToolbarItem _scalableMinSize`
   → AutoLayout pass on the whole toolbar item chain. If you must
   animate in a toolbar item, drive it from a `CALayer` directly so
   it bypasses SwiftUI's per-frame re-eval.
   **Same cost, different trigger (2026-06-23):** a toolbar-hosted view
   bound to `@Query` (the `ToolbarFreshness` "● live / 3m ago" pill) pays
   the identical recursive `NSToolbarView` → `NSToolbarItemViewer` relayout
   on *every store save*, even when the displayed value is unchanged —
   `@Query` refreshes on each save and re-renders the hosted `NSView`.
   Remedy: funnel the render through a small `Equatable` snapshot struct
   and wrap the pill in `.equatable()` (`EquatableView`). The outer view
   still re-evaluates (cheap: fetchLimit-1 probes), but the AppKit relayout
   only fires when the snapshot actually changes. Measured: across 3 saves,
   pill re-renders 10→0, `NSToolbarItemViewer` relayouts ~14/90s→~5/150s.
3. **Per-cycle `FetchDescriptor<X>()` with no predicate.** Even with
   `propertiesToFetch` slimming, materializing a 1000-row table per
   cycle costs 70-150 ms under MainActor contention. Cache the dict
   in memory, write-through on updates.
4. **`await pricingTable.snapshot()` per recomputer.** Actor hop to an
   actor that's contended with MainActor is ~150 ms. Use the
   process-wide `SampleCostCache.current()` (Sendable snapshot,
   nonisolated) on the hot path.
5. **Yielding from a coalesce timer without checking the buffer.**
   Race: an in-flight scan drains paths between record and flush →
   yielded trigger arrives with an empty buffer → full walk over
   ~900 files for nothing. Guard with `guard !changedPaths.isEmpty`.
6. **Reading sanity-check probes per cycle.** `StatsCacheProbe`,
   auto-aliaser candidate walks, etc. don't need cycle-rate freshness;
   throttle to ≥60 s.
7. **60 s backstop walks during quiet idle.** macOS FSEvents is
   reliable enough that 5-min safety-net cadence is sufficient. The
   600 ms cost of a 900-file walk per minute, times 24/7, is exactly
   the kind of always-on CPU that puts a menu-bar app in the top-10.
8. **`LazyVStack` of heavy chart cards in a `ScrollView` (2026-06-25).**
   The lazy stack defers each card's body + `@Query` until it scrolls
   on-screen — good for the notification budget, but it realizes the
   card *mid-scroll*, so scrolling past a chart card builds its whole
   Swift Charts body right then. A `sample(1)` taken WHILE scrolling
   (the only way to catch this — an idle sample shows nothing) had the
   main thread 74→99 % idle yet still dropped frames: the cost was
   `ViewRendererHost`/`GraphHost` on the render thread, near-zero
   `CA::Transaction::commit`, i.e. SwiftUI re-rendering cards as they
   appeared, not compositing. Fix: eager `VStack` for pages with a
   small fixed card set (a `lazy: Bool` flag on `PageScaffold`;
   dashboard passes `lazy: false`). Re-incurs the `@Query` fanout, but
   measured ~98 % main-thread idle during active use after the #102/#104/
   #105 mitigations, so affordable. Lesson: **scroll jank with an idle
   main thread is render/realize cost — profile WHILE scrolling.**
9. **`await`ing an uncontended `@ModelActor` from `@MainActor` runs its
   work INLINE on main (2026-06-25).** Swift skips the executor hop for
   an idle actor and resumes the job on the caller's thread — so the
   forecast engine's `DiurnalBurnModel.fit` ran on the main thread
   (confirmed: no `swift_task_switch` frame between caller and fit; all
   133 fit frames in the Main-Thread block). `@ModelActor` is not
   enough; its default executor permits inline-on-main. Fix: wrap the
   engine call sites (`PaceChartCard.refreshProjections`,
   `AppBackgroundService.recomputeEngineIfDue`/`exportEngineSnapshot`)
   in `Task.detached { [engine] in await engine.… }.value` so the await
   genuinely hops off the main actor. (A dedicated `unownedExecutor` on
   the engine would fix every call site at once — deferred.)

## Memory and startup (2026-08-04)

Three fixes, and — more useful than the fixes — three hypotheses that were
wrong. Every one was plausible, and none survived measurement. **Profile
first here; this area punishes reasoning.**

### What was actually wrong

1. **The whole sample table was live in memory at idle.** 189,183
   `TokenSample` objects, plus ~890 bytes of SwiftData bookkeeping *each*
   (backing data, `_ModelMetadata`, a property-snapshot array, an
   observation registrar, a weak-ref slot) and 1.2M `CFString`s.
   `preloadFromStore` walks every row to build the dedup map — all plain
   values — but fetched through the persister's long-lived context, which
   registers every object permanently. Fetching through a **scratch
   `ModelContext`** frees them: footprint 646 MB → 199 MB, malloc'd nodes
   3.17M → 721k.
2. **Whole-table walks materialized everything at once.** `enumerate(batchSize:)`
   drains each chunk before pulling the next: startup `prep` 12.5 s → 9.0 s.
   Applied to all three walks — `preloadFromStore`, `markEverySampleDirty`
   (every cost-recompute bump), `canonicalizeProjectPaths` (every alias
   change).
3. **Per-item fetches on bulk paths** — see the invariant in AGENTS.md.

### The three wrong guesses

| guess | reality |
|---|---|
| hourly rollup is slow from `Calendar.component(.hour:)` | **13.3 ms** for all 54,046 rows; offset arithmetic saves 9 ms, for DST risk |
| idle memory is the dedup-key strings | it was the retained objects |
| idle memory is the `sampleByKey` map | removing it moved peak RSS 751 → 714 MB |

### How to measure this properly

`heap <pid>` gives a class-by-class breakdown and "Physical footprint",
which is what to quote — RSS lags because macOS doesn't return freed pages
promptly. Watch the count of `_ContiguousArrayStorage<Optional<Any>>` and
`_ModelMetadata`: those track live SwiftData objects one-for-one, so they
tell you instantly whether something is pinning a table.

`PACER_COLD_START_PROBE=1` (with `CLAUDE_CONFIG_DIR` pointed at a frozen
transcript copy) reports phase timings plus all six per-field token totals.
The startup log line `[SamplePersister] preload: N rows — walk Xms · gaps Yms`
splits the `prep` phase permanently.

### How the walk was eliminated

Both options from the original list got taken, in order:

1. **Lazy** — the walk moved out of `init` into `ensurePreloaded()`, called by
   `insert(_:)`. Launches with nothing to ingest stopped paying (`ms=274`
   total). The integrity sets it also seeds aren't insert-driven, so
   `ScanCoordinator` forces a walk once a day (`lastIntegrityWalkAt`).
2. **Persisted** — `DedupIndex` writes the map beside the store, 24 bytes per
   turn (4.4 MB here), loaded in milliseconds. That covered the remaining
   case, a launch that *does* ingest:

   ```
   before   prep 9,293 ms   walk 190,296 rows
   after    prep    42 ms   "dedup index: 190,067 entries + 0 newer"
   ```

The index caches the dedup guard, which is the most load-bearing correctness
rule here, so it is built to refuse itself: an exact `fetchCount` match or the
walk runs, and a 128-bit digest so a collision can't silently drop a turn.
Read `DedupIndex`'s header before changing any of it.

**It also caused a regression worth remembering.** Written on every cycle, it
re-emitted 4.4 MB to record one row — 90 ms per scan against a 33-80 ms
budget, pushing steady state to 178 ms. Throttled to 5 minutes with a forced
flush on shutdown; the watermark makes lagging safe. It surfaced as
"`curs=` got 90x slower" because the write lands inside that phase's timing
window. An optimisation that MOVES work rather than removing it lands
somewhere — check the hot path afterwards.

### Still open here

Nothing large. The hourly rollup emits 1,470 rows to daily's 184, which is
inherent to bucketing by hour, and `autoA` runs 37-57 ms on a live cycle.

## Main-thread work while every display sleeps (2026-12-01, #428)

#407 holds the dashboard's *signals* while every display sleeps. It cannot
hold SwiftData: a `@Query`, or a model object read in `body`, re-fetches and
re-runs its view on the main thread after every save that touches its table.

**Measured** on one Mac's 2026-11-30, displays off except 21:20–22:43Z, from
the ` · displays asleep` tag on `[MainThread] stalled` lines. Asleep: 7,260
stalls, 1,724 s wall, 634 s main-thread CPU (about 28 s an hour). Awake: 367
stalls and 28 s CPU in 1.4 h (about 20 s an hour). Each asleep burst
(stalls under 1 s apart) was matched to the store save just before it, from
the persistent-history table (`ATRANSACTION`/`ACHANGE`, read-only):

| After | Asleep CPU | Bursts | What ran (SwiftUI instrument, `xctrace --attach`) |
| --- | --- | --- | --- |
| a poll's save (Account, RateLimitSample, UsageLimitSample, LiveMeterOutcome) | 272 s (43%) | 1,498 | `@Query<Account>` and `Account.*` observation re-ran `PaceChartCard` (~680 invalidations a poll); WelcomeCard's `RateLimitSample` probe; `refreshModelPalette` built a context and read the daily rollup on main |
| a scan cycle's save | 267 s (42%) | 831 | the seven rollup cards' `@Query`s and scan-meta probes (`DailyAggregate.*`, `ClaudeCodeMeta.value` observation), their caches and charts; the palette read again |
| an engine save | 62 s (10%) | 417 | mostly the same scan-meta probes |
| a whole minute, no save | 16 s (2.5%) | 128 | `TimelineView(PacerReadAge.Schedule())` ages |
| nothing | 18 s (3%) | 113 | |

**How to check the effect:** count ` · displays asleep` stall lines and sum
their `cpu` per hour after a night asleep, against the numbers above; the
attribution script is the burst-to-save join described here. The hourly
`[Memory]` line should not move.

**Still running while asleep after the first pass:** the menu bar's label
and dropdown re-read on the raw signals (the dropdown even while closed, though
it re-reads on every opening too); the minute `TimelineView`s; the midnight
`.id(dayKey)` rebuild of the whole page; the forecast engine (data path).

### Second pass (2026-12-01, #428)

**Measured** on the installed first pass (`6957adf0`), every display asleep
from 22:05Z: 248 asleep stall lines and 25.3 s of their CPU in 1.77 h (140 an
hour, 14.3 s an hour), against 321 and 28 s before it. Two `xctrace --attach`
Time Profiler runs while asleep (151 s and 201 s) split the main thread's CPU
samples like this:

| What | Run 1 (1,871 ms) | Run 2 (2,939 ms) |
| --- | --- | --- |
| `NSStatusItem _updateReplicants`: the status item laid out and rasterized again for each menu bar, after the label redrew on a poll or a live-meter publish | 58% | 46% |
| other window layout and SwiftUI graph updates (dashboard minute ticks relaying out the window as "3m ago" became "4m ago", un-gated dashboard reads below) | 17% | 31% |
| the dropdown's body, closed, on every scan and poll | 6% | 4% |
| the label's body | 2% | 1% |
| everything else (run loop, the poller's main-actor hops, alerts) | 17% | 17% |

Widget reload lines preceded the most asleep stalls in the log, but in the
profiles a reload is a few samples: LiveSession asks every 15 s, so it is the
neighbour of nearly everything. Joining stalls to store saves (persistent
history, read-only) put 40% after scan saves, 25% after poll saves and 22% on
whole minutes.

**Changed:** the label and dropdown key on the gated copies (the wake delivers
them before anything else runs on main, so the label is current the moment a
display lights, and the dropdown, which needs an awake display to open,
whenever it opens); the label's tooltip push and every minute schedule wait
in `untilAwake()` (`PacerViewClock`, one task per clock for the app, in place
of a `TimelineView` per age; each tick publishes the app's clock's own
reading, never a computed instant, so a pinned clock stays put; on wake it
moves to the wake time, not the
minute it slept through); widget reload requests are held and each kind asked
once on wake or at quit (`WidgetReloadDeferral`; the store the extension reads
is written on time); the source chip's redundant 30 s `TimelineView` is gone.
Opening the status menu delivers anything a missed wake left held. After a
night the label shows its pre-sleep readings until one detached read lands
(about 3 ms on a warm, idle store, `AsleepSurfacesTests`; a paged-out store
or busy cores make it longer). A synchronous read on wake was not added: it
would be a main-thread fetch on an always-mounted surface at the moment the
store is most likely paged out, the PACER-19 hang. Each stall
line now ends ` · ran: …`, the `MainThreadTrail` marks inside it.

**How to check:** after a night asleep, the asleep rate and summed CPU against
140/h and 14.3 s/h, and the ` · ran:` tags of what is left.

**Still running while asleep:** the midnight `.id(dayKey)` rebuild; the
forecast engine, alerts, the live meter's rebuilds and the API snapshot (data
path, on purpose). The token pool and account totals were mirrored in #505.

### After #506 (2026-12-02, #505)

The installed #506 cut the asleep stalls from about 321 an hour and 28 s of
CPU to 2-15 an hour and 0.1-0.3 s. What was left, by the ` · ran:` tags:

- `token pool`, 9 of about 30 asleep stalls: `AccountAuthPause` read
  `TokenPoolStatus.shared`, republished on every poll. Now
  `TokenPoolStatus.dashboard`, a copy delivered through the gate (Settings'
  Tokens card and the source chip read it too). The pace card's
  `AccountTotalsStatus` read got `dashboardTotals` the same way.
- `alerts`: the data path, kept.
- An hourly stall of about 120-190 ms CPU a second or two after each
  `[Memory]` line, once tagged `menu bar label`, otherwise untagged. The
  hourly memory gauge is a telemetry send, its budget writes the App Group
  defaults, and every `didChangeNotification` observer of that store then
  ran on the main thread: the analytics settings watch read about forty keys
  there, the analytics toggle and the menu-bar chip check one each (reads
  that can be `cfprefsd` round trips, PACER-1S), and SwiftUI's `@AppStorage`
  in the label re-ran its body (cheap: its drawn value had not changed, so
  the status item did not lay out). The reads now run off the main thread
  (`CoalescedRead`), and each observer marks `defaults change`, so the next
  night's log says whether that was all of it. A profile could not confirm
  it: the Mac's load average was over 100 at the next hour mark.
- On wake after 4 h 15 m: one 1,162 ms stall (341 ms CPU) tagged
  `status item layout, menu bar label, menu dropdown`, with the dropdown
  closed. The dropdown now draws only while the menu is open (and once as
  it closes); its reads keep following the gated keys, so it opens current
  and is measured from current data. The label and status item still update
  on wake, as they must. Measured on the second #428 profile, a label
  redraw that moves a number costs about ten times the dropdown's body,
  almost all of it the status item's `_updateReplicants` (46-58% of asleep
  main-thread samples against 4-6% for the dropdown), so most of that wake
  stall was the label's own update, which stays.

## The archive reconcile beside the scan (2026-12-04, #527)

A few cycles in the owner's log took 73 s to 23 min while parsing at most
137 entries. Each one's time was in its `scan` phase, and each ended within
seconds of an `[ArchiveSync]` reconcile or integrity line: the cycle had
suspended on its transcript read, and the archive sync, a single synchronous
job on the same `ScanActor`, held the actor until it finished. The sync now
runs on `ArchiveActor`, and its reconcile walks only the hours whose sums
changed between daily window walks (`docs/duckdb-archive.md`, "beside the
scan, and only what changed"). On a copy of the real store and archive, at
background priority on a loaded Mac: a scan cycle requested during a forced
full reconcile waited 125.5 s before (one cycle, 1.3 s of its own work) and
ran in a median 0.54–1.07 s after (67–93 cycles per pass, three runs; one
266 s outlier in the first, not reproduced, see the archive doc); a reconcile
pass between daily walks read 246 MB of the store before and under 1 MB after.

## Periodic whole-range reads (2026-12-04)

The owner's Mac read 585 GB in 13.6 h, about 8 GB an hour of it SQLite. Two
periodic reads re-read the same rows when nothing had changed. Measured on a
copy of that store (1.34 M turns, 87 k + 150 k live limit rows, 770 k archived),
as SQLite page-cache misses on a fresh connection, which is what the app's raw
readers open, times 4 KiB:

| Read | Before | After |
| --- | --- | --- |
| Grader pass, four accounts (every 15 min) | 674 MB: 650 MB of it the whole archive of each account, read to keep none of it (`ArenaHistoryBuilder.readLimits` fetched it with no date bound, then filtered 32 days in memory) | nothing for an account with no limit rows written and no cycle due; 0.5 MB when every account had rows written (the rows since, through the `(accountId, sampledAt)` index); 30.5 MB if all four have a new cycle to grade (live tables only); the archive once a day per account (full pass) |
| Account totals (every 10 min of activity) | 69 MB (the whole `accountId` index; 0.1–0.2 GB in the app) | 0.13 MB for ten minutes of new turns (a row-number range); a full count at launch, after a restamp or duplicate repair, and once a day |

The same reads timed through the app's code on the copy (`ArenaReadsProbe`,
`PACER_READS_PROBE_STORE`): the grader's limit reads for the four accounts took
8.4 CPU s and 212 s wall at background priority before, 1.6 CPU s and 35 s
after, returning the same 218,087 rows; the account totals' full count 0.53 CPU
s and 4.4 s wall, a refresh with the rows since under 10 ms.

**Why the archive read was safe to drop.** Rows reach the archive only by
`evictStaleLiveRows`, which moves rows older than `OAuthPoller.liveWindowDays`
(35). A 32-day read therefore finds nothing there, which is why the engine's
refit never read it; `RuntimeQuietPassTests.theLiveTablesOutlastTheIncrementalRead`
pins the margin.

**Why a quiet pass can skip.** A cycle becomes gradable only when another
begins after it (a reset the series had not shown) and its own reset passes.
The pass keeps, per account, every reset it read, the newest reading, and the
soonest reset of a followed cycle; the poller counts its writes per account
(`RateLimitWriteCounter`). No write and no reset due: nothing read. Writes: the
rows since are read and only a new reset reads more. A fold or adoption of older
rows, new grade inputs, and a day without a full pass read everything again.

**Still periodic, not changed here** (listed for the next pass):
- the archive reconcile every 30 min, about 0.5 GB (#527);
- the engine's refit, every 5 min per account with new readings: 32 days of
  live limits again (about 11 MB for the busiest account) and its record;
- the history's full read every 6 h per account (120 days of turns and limits,
  the archive included; about 480 MB for the busiest account): it is how
  rows that arrive late are found;
- the grader record read per new cycle: a window's whole record for the
  surface (6 MB for the busiest five-hour surface), as `EngineEvalOutcome` has
  no index on `periodKey`.

## A new login's live meter: tier rate and early fit (2026-12-11, #613)

A login added today, or every login on a new install, had no live meter until
a day of readings and the next daily fit. Two things now fill that gap, and
both are bounded so an established account pays almost nothing:

- **The tier rate** (`LiveMeterTierRates`), read where the live value is
  built (`LiveMeterSource.rates`). Per window, what a build reads:
  - a strong own fit on 24 or more active hours: one fit probe, as before;
  - no own fit, or a weak one short of rise: that probe and one more, the
    window's oldest reading (`isYoung`, indexed); an established window stops
    there, whatever its tier;
  - a young window, or a strong own fit on fewer hours (on an established
    install, a per-model cap fitted on few hours at most): the tier map and
    the siblings' newest fits besides. Both are read once per source, that
    is once per board build, snapshot or poll measurement
    (`LiveMeterSource.TierReads`): one fetch of the few `Account` rows, and
    one fit probe per sibling and window (`fetchLimit` 1 on the
    `(accountId, window, fittedDay)` index), shared by every account in the
    build that asks for the same window.
- **The early fit** (`SpendMeterEarlyFit`, `SpendMeterFitWorker.fitEarly`):
  started by the poll after its save, in memory there (a lock and a
  dictionary lookup), then at most once per 15 minutes per account in a
  detached task with its own model actor, and only once the app has run the
  day's daily fit. It stops after one fit probe per window when every window
  has a strong daily fit, and after one more indexed probe (the window's
  oldest reading) when the window is older than the fit's 14-day span. Only a
  young window reads its readings and hourly spend and is fitted, and only a
  strong fit is saved: one row. Since #633 that includes a young window the
  tier rate covers, so a login borrowing it pays for a fit too, on the same
  throttle: its account's readings for the span (at most 14 days, all of them
  since it is young) and its hourly rollup, one NNLS fit, and the save of one
  row, every 15 minutes while it is young and its newest fit is not a strong
  daily one. A weak fit there is saved only when it saw enough rise to refuse
  the tier rate (`LiveMeterTierRates.ownFitRefuses`); asking whether a tier
  rate covers the window (the tier map and a fit probe per sibling) now
  happens only then, not for every young window. An established install has
  no young windows, so it pays nothing more.

Measured on a copy of the owner's store (`LiveMeterEarlyFitProbe`, six
logins, 2026-12-11):

- the live board's whole build (`LiveMeterBoard.build`, every account, the
  turns since each reading included) took 52.5 ms median of five, 67.8 ms
  cold, for 9 live values: 4 on an own mature fit, 4 on a young one, 1 on the
  tier rate;
- the early pass per account, as the poll would start it, took 0.3–1.3 ms for
  the five logins with nothing to fit (a strong daily fit, or a history older
  than the span) and 7.1 ms for one three hours old whose five-hour window was
  read, fitted on 4 active hours and stored. A tier-covered young window
  (#633) costs the same as that one, read, fitted and stored, where it cost
  only the probes before; a new login on a tier has one or two such windows
  until its first strong daily fit (usually the next day), 14 days at most.

Why these rules and thresholds: the comments on `LiveMeterTierRates`,
`SpendMeterFitter.minActiveHours` and `SpendMeterFitWorker.fitEarly`.

## Retraining the arena models every six hours (2026-12-04)

About 31% of the owner's Mac's Pacer CPU was five live-forecast rounds a day
of 45–80 minutes each (762–2,185 CPU s, at the arena's fifth of a core), one
after each account's history was rebuilt: at launch and every six hours. A
rebuild was a new generation (`ArenaHistoryBuilder.Built.generation`), which
drops the learned meter models' trained states (`KitMLStateCache`, in
`generationMemo`; `ml-gbm-quantile` logged 450–966 s for one training) and the
live lane's runner with its calibration backtests. The same bucket, on the
same rows, was trained up to four times a day.

The six-hourly read stays (it is how late rows are found) but now decides:
the generation carries on when every reading and every closed spend bucket up
to the last build's end is exactly what it holds (per-meter count and hash of
the raw readings, `MeterLedger`; the buckets compared whole) and none of the
other inputs moved (`ArenaRebuildInputs`: app build and model versions, model
settings and `EngineParams`, price catalog and ledger and cost mode, plan,
runnable models). Otherwise, and a day after the generation began
(`generationCeiling`), a new one. The device's UTC offset is checked at every
use, not at that read: a generation keeps the offset it began with
(`Built.tzOffsetMin`), and a move (travel, daylight saving) is a new one at
once. Every reason is counted (`arena.history.retrained.<reason>`,
`docs/telemetry-plan.md`). Extensions thin on from where the last one left
off (`ThinEnd`), so a generation's meters after a day of them are the rows one
build of the same span keeps, not one more per extension.

On a copy of the store, the busiest account (369 k turns in 120 days): a full
build took 13.9 CPU s (43 s wall at background priority on a loaded Mac); the
six-hourly read that decides took 14.3 CPU s (40 s), as it reads what a build
reads, and kept the generation on the unchanged store
(`ArenaReadsProbe`). What it
saves is the round after it: on a kept generation the live lane makes the same
projections as any other refit (seconds), not the 45–80 minute retrain. How
often a read finds late data decides how often that is: on the owner's store,
turns written more than ten minutes after a later one fell in 13 of 40 active
six-hour spells over the last week, never more than an hour late.

**Ships switched off** (owner, 2026-12-04). All of the above (the reuse
decision, `ThinEnd`, a generation keeping its UTC offset) is behind
`ArenaHistoryReuse`, off in releases: its effect on forecast accuracy is
measured against `forecast.band_coverage`, first sent by 0.9.14, so the fleet
runs some days without it first. Off, the history is built exactly as before:
every six-hourly read is a new generation (counted as
`arena.history.retrained.disabled`), extensions thin on from their last row
and take the device's offset at the time. To run it on one Mac early:

```sh
defaults write com.ericandrechek.pacer arena.historyReuse -bool YES
```

It is read at each full read of a history (launch, the grader's full read,
every six hours), so it takes effect at the next one; `defaults delete
com.ericandrechek.pacer arena.historyReuse` goes back to the release default.
Once the baseline is in, a release turns it on for everyone by changing
`ArenaHistoryReuse.releaseDefault` (and its pin in `HistoryReuseSwitchTests`).

## The transcript read path (2026-12-04)

The line scanner (`JSONLScanner`) is what reads every live session's new lines
all day, and every transcript on a full re-read when the bulk importer can't.
Measured with `bin/dev-jsonl-bench.sh` (`JSONLIngestBench`, release build) on a
frozen copy of 71 real transcripts, 928.8 MB and 155,726 lines (the largest,
727 MB, and 202 MB of others), best of two runs on a Mac at load 9-38:

| stage | before | after |
|---|---|---|
| read alone (1 MB reads) | 0.09 s CPU, 0.60 G instr | same |
| split into lines | 3.15 s, 75.9 G (294 MB/s) | 0.09 s, 1.03 G (10.5 GB/s) |
| find the lines that can be a turn | (every line decoded) | 0.20 s, 3.1 G (4.6 GB/s) |
| timestamps of the turn lines | 1.73 s, 25.8 G | 0.001 s, 0.02 G |
| split and decode | 7.17 s, 150.8 G (129 MB/s) | 0.99 s, 15.7 G (918 MB/s) |
| whole scan, to entries | 7.09 s, 150.8 G (130 MB/s) | 1.02 s, 15.9 G (883 MB/s) |

Every entry (every field, archive observations included), every count and
every cursor equal to the old path's on that copy; every line the filter
skips decodes to nothing; every timestamp read directly is the formatter's to
the bit. What is left is `JSONDecoder` on the turn lines (about 9 G) and the
entries built from them. A slimmer decoder was not tried: it would have to
reject exactly the lines `JSONDecoder` rejects, the whole line validated, to
keep the numbers identical. Instruction counts are the figure to compare
across runs: the same reference path measured 150.0 G and 16.8 s of CPU at
load 140, 147.9 G and 12.0 s at load 30-190.

In a debug build, which `make install` builds by default, the whole scan
went from 13.8 s to 2.2 s (342.6 G → 50.0 G instructions): Swift's SIMD types
are lane loops without the optimizer, so a debug build runs the filter's
64-bit-word version (`TurnLineFilter.firstMatchByWords`, 685 MB/s there).

The bulk importer reads every turn's timestamp through the same function:
`make ingest-harness` on that copy (a first launch, through DuckDB) parsed in
2.58 s against 3.24 s, with the same TOTALS, thinking tokens and cost.

A cursor tail hash (the 64 bytes before its offset, to notice a transcript
replaced in place) was built with this and held back from 0.9.15: it adds a
SwiftData attribute, and the restart it triggers re-reads from byte 0, which
double-counts turns with no dedup key. Neither is in the shipped scanner.

### With the transcript metadata (2026-12-05, #275)

When the app archives the transcript metadata (turn starts, tool calls,
subagents), the scanner also reads user records. Same pass, one more pattern
(`TurnLineFilter.firstCandidate`, `"type":"user"`): 0.54 → 0.56 s on a
2.88 GB copy. The records are walked by `JSONBytes`, not decoded: a tool
result's bytes are skipped eight at a time. A whole-tree scan went from 89.0 G
to 110.7 G instructions (4.43 → 5.68 s); without a queue (tests, diagnostic
runs) it is unchanged. Numbers and the bulk importer's side are in
`docs/duckdb-archive.md`, "what a session did, beside its turns".

## Starved while the screen is locked: App Nap (2026-12-08, #598)

On the owner's Mac the main thread went 391 s with 208 ms of CPU, logged as
"displays awake", under a load of about 36 that Pacer did not cause
(Spotlight's `mds_stores` and another session's jobs). The first reading was
that he had been looking at a frozen dashboard. He had not.

**What Pacer's logs said.** About four days held 40 hangs of 10 s or more (19
"displays awake", 21 asleep), every one with the verdict `starved`. In every
one the main thread had 6.7% of a core or less, in 30 of them under 1%, so
none was Pacer's own work. In 32 the stack taken 2 s in was inside Pacer's own
code (SwiftUI, AttributeGraph, Charts, CoreText, SQLite): ready to run and not
given a core. Two were at a load under one per core, where nothing has to
queue. Eight were in a kernel wait (the run loop's own wait twice, Core Data's
coordinator queue twice, a defaults lock, a disk read, a GPU submit, an XPC
send), none of them at low load.

**What the system log said.** `runningboardd` logs each change of a process's
App Nap state, and the window server tells it when an app's windows are all
covered. For the 391 s hang (times UTC):

| When | What |
| --- | --- |
| 17:19:37.5 | The screen saver starts and the screen locks. |
| 17:19:38.5 | The window server marks every app with a window on screen occluded, Pacer among them. |
| 17:20:28.954 | `Set AppNap state: enabled:Y active:Y socket:Y disk:Y priority:Y cpu:Y timer:Tier5` for Pacer. |
| 17:20:49 | The 391 s hang begins. Pacer logs nothing but hang lines until 17:29:48: no scan, no poll, no widget reload, no API request. |

The same morning's cluster (46.9 s, 230.7 s, 128 s, 29 s) sits inside another
nap: screen saver at 16:33:50, napped at 16:34:28.832, un-napped at
16:46:12.950 as the screen was unlocked, and the last stall ended at
16:46:12.959. All 19 "awake" hangs were after a lock or a screen saver start
and before the unlock (2026-12-04 22:49:23, 2026-12-05 12:35:13 and 14:27:24,
2026-12-08 16:33:50 and 17:19:37), with the displays still lit because the
display-sleep timer had not run out, and each of those five times the log
shows Pacer napped within a minute. **Not one of the 40 happened while
anyone could see Pacer.**

**The mechanism,** as the system log shows it. While an app has a visible
window AppKit holds an assertion that keeps it out of the nap's CPU and
priority limits (`PreventSuppressedCPU`, `PreventLowPriorirtyCPU`), in front
or not. Some 40 to 60 s after its last window is covered (36 to 58 s in the
five cases read) it drops them, and the process is napped: every thread clamped to priority 4, the background band (read with
`ps -M` and `proc_pidinfo` from apps napped at the time; 46 for an app on
screen but not in front, 47 for the front one). At 4 it runs behind every
default (31) and utility (20) thread on the Mac, which on a loaded machine is
almost never. That is Apple's documented design: the energy guide counts an
app hidden when "the screen saver is on (thereby occluding all apps'
windows)", and lists "priority reduction" first among App Nap's measures.

**No fix for the dashboard.** The first one proposed, a user-initiated
activity held while the dashboard is visible and not covered or the menu is
open, would not have changed any of the 40: AppKit already keeps a visible
Pacer out of the nap, and all 40 came with nothing visible. Sampled every 5 s
for over half an hour with its window on screen, not in front, at loads of 30
to 70, Pacer stayed un-napped at priority 46.

**A fix for the data path.** What the nap costs is the data, not the
dashboard. While the screen is locked and the Mac is loaded, agents are
working unattended and asking Pacer whether they may go on, and Pacer had
stopped: no scan and no poll for the 9 minutes above, and the API snapshot
those agents read took 565,916 ms to build across them. Four days of logs
hold 323 snapshot builds of 10 s or more and 51 of a minute or more (193 s at
2026-12-05 06:27Z, displays asleep). So the data path now holds an activity
while it works, and only then (`DataPathActivity`).

- **What holds it.** A scan cycle (`ScanCoordinator.runScanCycle`); the
  poller's work between two waits, and each poll and its write
  (`OAuthPoller.workUntilNothingIsDue`, `pollLane`); a local API request
  until its route has answered, and a queued store read while it waits and
  reads (`PacerHTTPServer`); an API snapshot build and its push
  (`PacerAPISnapshotRefresher.runBuild`); a forecast refit and the export of
  its answers into the store, which the API, the CLI and the widgets read
  (`AppBackgroundService.recomputeEngineIfDue`). Nothing drawn: no view, no
  card's own question of an engine, no widget reload, no menu bar. A test
  reads the sources and fails if any other file names the holder.
- **The option.** `.userInitiatedAllowingIdleSystemSleep`. Apple's energy
  guide, "Prioritize Work at the App Level": a user-initiated activity
  "prevents the system from deferring the operations or putting your app in
  App Nap", while for `.background` work "the system efficiently puts your
  app in App Nap". So it is the weakest documented option that lifts the nap.
  It takes no sleep assertion: the Mac and the displays sleep as before.
- **One activity, counted.** Nested or overlapping work is one system
  activity, begun by the first claim and ended with the last. A claim older
  than five minutes is dropped with a log line
  (`[DataPath] scan still running after 300 s: no longer holding the activity
  for it`), so work that never ends cannot keep Pacer awake; the work itself
  goes on. The system calls are never made on the main thread.
- **Timers that start the work are strict.** A nap also throttles timers, and
  `dispatch/source.h` says a strict one is exempt: "the system will make a
  best effort to strictly observe the provided 'leeway' value even if it is
  smaller than the current lower limit", where that limit "may vary with
  process state such as visibility of application UI". Changed
  (`StrictTimer`): the scan's backstop (300 s) and its coalesce window after
  a transcript changes (2 s, or 5 s with no window), both `Task.sleep`
  before; the poller's wait between polls, `Task.sleep` before; the API
  snapshot's 15 s tick, an ordinary dispatch timer before, and the waits
  between builds (2 to 60 s), `asyncAfter` before. Each keeps a leeway of a
  tenth of the wait, at most 5 s (1 s for the tick, as it had), so the
  system can still batch the wakeup. Not changed, because they start nothing
  on that list: the login watcher's 60 s check and its debounce, the alert
  monitor's tick, the live meter's, and every view's.
- **What it costs, in the log.** The hourly `[Memory]` line ends
  ` · data path held 14 s in 212 activities (431 holds)`: seconds the
  activity was held that hour, how many times it was begun (each one a nap
  lifted, if Pacer was napped), and how many pieces of work claimed it. The
  same hour goes out as a band, `energy.data_path_held.<lt10s|10_60s|1_5m|
  5_15m|gt15m>`. Expected: seconds an hour on a quiet Mac, a few minutes
  when agents are busy (a refit alone is about 5 s of work every 5 minutes).
- **Off:** `defaults write com.ericandrechek.pacer dataPathActivity.disabled
  -bool YES`, from the next launch. The line then ends
  ` · data path activity off`.

**Not yet seen working.** Nothing here was run on a napped Pacer: that takes
a locked screen and a loaded Mac. Three things to look for after an install,
all in Pacer's own log:

1. `[Hang]` lines of 10 s or more behind a lock should stop, or shrink to
   seconds. Each still has the readings below.
2. `[DataPath] held N s and still napped: the activity did not lift App Nap`
   must not appear. It is written when a hold of 2 s or more ends with the
   process still flagged napped, which would mean the option does not do
   what the guide says (counter `data_path.held_but_napped`).
3. `[HTTPServer] snapshot build took …` of a minute or more should stop.

What it cannot fix: the time between a trigger and the work claiming the
activity is still spent at priority 4 (a timer fires, a task resumes, the
cycle starts: a handful of hops, each waiting its turn). On 2026-12-08 a
napped thread got about 5 ms every 2 s, so that should be seconds, where the
work itself used to take minutes. And if macOS re-naps the moment each
activity ends, every cycle pays it again; whether it does (the first nap
came 36 to 58 s after the lock) is the other thing the system log will show.

**What 0.9.17 adds: the lines say it themselves.** Both `[Hang]` lines carry
a tally of readings taken at 2 s and then every 5 s, all of them while the
thread is stuck:

` · nap 12/12 · main runnable 12/12 pri 4 max 4 qos user-interactive role background · visible none 12/12 · screen locked 12/12 · data path held 0/12 · app regular inactive · dashboard occluded · menu closed · thermal nominal`

and a `[MainThread] stalled` of 2 s or more carries one reading, taken on the
main thread as the stall ends:

` · nap no · main pri 46 max 63 qos user-interactive role background · visible dashboard · screen unlocked · data path idle · app regular inactive · dashboard visible · menu closed · thermal nominal`

- `nap`: the process's suppressed flag (`PROC_FLAG_SUPPRESSED`), in how many
  of the readings.
- `main … pri`/`max`: the main thread's base priority and its ceiling (4 and
  4 when napped; a range like `4–46` if it moved). `runnable` against
  `waiting` separates starved from blocked. `qos` is what the thread asked
  for, which a clamp does not change.
- `visible`: what of Pacer was on screen: `dashboard`, `menubar` (only the
  status item) or `none`. From Pacer's own windows' occlusion as the main
  thread last heard it (`AppPresence`), and `none` whenever the screen is
  locked. `?` before the app has reported anything: a hang at launch.
- `screen locked`: asked of the window server at each reading
  (`ScreenLock`), because the main thread, being the one that is stuck, may
  never have heard that its windows were covered.
- `data path held`: in how many of the readings some data work held the
  activity (`idle` or `held` on a stall line; `off` when the switch is set).
- `app … · dashboard … · menu …`: activation policy, active or not, the
  dashboard window (`visible`, `occluded`, `closed`) and the status menu, as
  the main thread left them before it stuck.

`displays awake`, earlier on the same line, no longer has to carry "someone
was looking", which it never meant. The cost is a few syscalls and one
window-server read per reading, only while a hang or a long stall is being
reported. The readings are taken on the hang watcher's queue, which a nap
starves as well, so a napped hang has fewer than one per 5 s. The stall
line's single reading comes after the stall: when an unlock ended it, that
reading already says `nap no` and `screen unlocked`, and the `[Hang]` lines
are the ones to trust.

**How to read the next one.**
- `nap N/N`, `pri 4 max 4`, `visible none`, `data path held 0/N`: napped
  behind a lock or the screen saver with no data work in hand. Nobody saw
  it, and nothing was waiting on it: the main thread had view work it was
  right to be slow at.
- `nap` above 0 in readings where `data path held` is too (`nap N/N`,
  `data path held N/N`): the activity was held and macOS napped Pacer all
  the same. The fix is not working; `[DataPath] … still napped` will say
  the same.
- `nap 0/N`, `data path held N/N`, `runnable N/N`, a high load: not napped
  and starved anyway, on a Mac that is simply full. Then the work's own
  priority (utility, for the scan and the refit) is what is left to look at.
- `nap 0/N`, `pri 46` or `47`, `runnable N/N`, `visible dashboard`,
  `screen locked 0/N`: starved in front of someone without a nap. That has
  not been seen yet, and it would be a different bug (the load itself, or a
  priority inversion).
- `waiting` in most readings: blocked, not starved; the stack on the "and
  counting" line says on what.
- `nap` above 0 with `visible dashboard N/N` and `screen locked 0/N`: macOS
  napped a Pacer someone could see. Then an activity held while the dashboard
  is visible is worth building as well.

To check a hang by hand: `log show --start … --end … --predicate 'process ==
"runningboardd" AND eventMessage CONTAINS "com.ericandrechek.pacer" AND
(eventMessage CONTAINS "AppNap" OR eventMessage CONTAINS "FUSB")'` (use
`/usr/bin/log`: `log` is a zsh builtin). The `Set AppNap state` lines were
gone four days later; the `AppNap adapter assertion` and
`FUSBProcessWindowState` lines were still there, and a nap shows in them as
the adapter's assertion shrinking to `Enable PreventTimerThrottleTier5`.

**What is drawn waits for the unlock (#616).** With the data path holding its
activity, the locked hangs that were left were drawing: on 2026-12-11 (13:14–
13:16Z) four of 2.3–9.4 s, each `screen locked 1/1`, `visible none 1/1`,
`verdict starved`, napped at priority 4 under memory pressure, between stall
lines ending `ran: status item layout`: the menu bar label laying itself out
for a menu bar the lock screen covered. `ViewRefreshGate` now holds what is
drawn while the screen is locked as well as while every display sleeps, on
loginwindow's notice confirmed by the window server's session, asked again at
every refresh it would hold and whenever Pacer turns visible, active or key;
the menu opening delivers outright. A locked stretch should read:

```
[ViewWork] screen locked — holding view refreshes
[ViewWork] displays asleep, screen locked — still holding view refreshes   (if they sleep)
[ViewWork] screen locked — still holding view refreshes                    (a display woke at the lock screen)
[ViewWork] screen unlocked — delivered 5 held signal(s): scan cycle, rate-limit write, live meter, minute tick ×3, token pool · held 12m 5s
```

and its stall lines ` · views held (screen locked)`, with no `menu bar label`
or `status item layout` in their ` · ran: …` (a held signal's own name may
still be there: the trail marks every offer, held or not). `screen unlocked
(window server, …)` in place of the last line means the unlock notice never
came and a fallback caught it. `screen reported locked, but the window server
does not say so` means the two disagreed and nothing was held. A hang behind
the lock with nothing of Pacer on screen is no longer a Sentry error: it is
counted as `main_thread.hang_unseen_locked` (`HangReportPolicy`), and its
`[Hang]` lines are written as before.

## Scan priority on a loaded Mac (2026-12-09, #608)

Every cycle used to run at `ScanCoordinator.loopPriority`, utility (#326).
On a Mac held at a load of 40 to 500 by other jobs at default QoS, incremental
cycles took `ms=18158`, `47780`, `85398` and `513887`, and the newest turn in
the store was 13 minutes older than the latest usage reading. The live meter
adds the spend of turns stamped after a reading, and only turns already in
the store, so it counted nothing and sat under every new reading. Pacer's
worker threads were at priority 20, everyone else's at 31.

Now each cycle gets the priority its kind needs (`ScanCyclePriority.swift`):

| Kind | What it does | Priority |
| --- | --- | --- |
| `incremental` | the lines appended since the last cycle | default (`.medium`) |
| `coldStart` | the launch's first cycle (or the next, if it failed) | utility |
| `fullRescan` | `currentScanVersion` bump: every transcript from byte zero | utility |
| `versionBump` | cost or path version bump, or a cost-mode change | utility |
| `backfill` | dedup map load or rebuild, integrity rebuilds, the duplicate repair | utility |

Default, not user-initiated: a cycle needs a fair share beside the jobs
loading the Mac, not precedence over them. The integrity read, the history
prune and the archive sync were already detached at utility and stay there.

**How the loop does it.** The loop task stays at utility and runs the launch's
cycle itself. A second task at default reads the watcher's triggers and runs
incremental cycles; a trigger for any other kind ends it, the loop runs that
cycle at utility, then starts another reader. Two things ruled out the obvious
shapes, both measured on Swift 6.4:

- A task-group child given a higher priority than its parent runs at the
  parent's. "Each cycle as a child task" leaves every cycle at utility.
- Awaiting a task raises it to the waiter's priority. A default-priority loop
  awaiting a utility task for a rebuild would run the rebuild at default.

The quit raises the loop to wait for the pass in flight; that reaches the
reader through the loop's await, and the cycle inside it.

**The path to the reader runs at default too.** A turn reaches a cycle through
the FSEvents callback queue, a task that records the paths on the watcher, the
coalesce timer and (when FSEvents is quiet) the backstop. All four were
utility, so on a loaded Mac each turn waited for a utility thread three times
before the reader heard a trigger. They are default now
(`JSONLWatcher.fsEventsQoS`, `triggerPriority`); the coalesce and backstop
waits go through `StrictTimer`, whose timer queue takes the sleeping task's
priority (`StrictTimer.queueQoS`), so a default task is resumed from a default
thread. So are login passes, which a
cycle waits for on a continuation that raises nothing. cswap's cache goes
straight to the poller without a hop onto the scan actor, where a default job
would raise a utility rebuild in progress.

**What still runs at default inside an incremental cycle.** The kind is decided
before the cycle starts, from memory. Work a cycle only finds once it is under
way runs at its priority, because a running task cannot be lowered and a
utility task it awaited would be raised to it:

- 64 or more sessions written at once take a rollup's bulk path;
- new prices re-price the buckets they touch;
- the daily recount of per-account totals reads the `accountId` index;
- an integrity read that lands, or a duplicate repair asked for, after the
  kind was decided and before the cycle reaches its check (the cycle suspends
  in between) is compared, or run, in that cycle.

Each is rare, and the first three are seconds at most. More of the
classification could move earlier, at the cost of more state to keep in step
with the cycle; not done yet.

**Measuring it.**

- The scan line carries ` lag=N` after `ms=`: whole seconds from the newest
  turn the cycle inserted to its commit. Absent on a cycle that inserted
  nothing.
- A hand-off logs `cycle: <kind> - at utility` once per run of one kind.
- The local API exports `pacer_ingest_lag_seconds` on `/metrics` and
  `dataSource.ingestLagSeconds` on `/v1/snapshot`: how long the oldest
  transcript change FSEvents reported has waited for the cycle that reads it
  to commit. 0 when nothing is waiting, so an idle account reads as caught up.
  One value for every account. Absent where no watcher runs (the `pacer`
  command line's own reads). Read when the answer is served, never from the
  background build. `IngestBacklog` holds it. At launch the transcripts
  written while Pacer was down count as waiting from launch until the cold
  start commits, so the catch-up does not read as 0. A cycle that fails after
  taking its hints leaves them waiting, and the next cycle walks every file
  (it used to read only what was heard after, and lose those hints until the
  file's next write or the backstop).

## Open work (deferred from the autonomous loop)

**Queue #5 — ACHANGE / ATRANSACTION retention.** Core Data persistent
history tables. As of the end of the 2026-05 work: 380 K / 96 K rows,
growing ~810 / hour now (down from ~2 k / h pre-save-batching, but
unbounded long-term). `ModelConfiguration` doesn't expose the
persistent-history toggle directly. Approaches:
- Disable via `NSPersistentStoreDescription` options through a CoreData
  shim. SwiftData and CoreData coexist; the underlying coordinator can
  be configured. Risk: SwiftData `@Query` refresh may rely on history
  tracking internally.
- Periodic `NSPersistentHistoryChangeRequest.deleteHistory(before:)`
  from a maintenance pass. Same Core Data FFI requirement. Safer than
  disabling outright.

**Queue #6 — Move scan loop off MainActor. ✅ DONE (2026-06-20).** The
whole scan pipeline now runs on a custom serial global actor,
`@ScanActor` (`Coordination/ScanActor.swift`), instead of `@MainActor`:
`ScanCoordinator`, `SamplePersister`, all four per-pair recomputers,
`ProjectGitRootAutoAliaser`, and `StatsCacheProbe.probeAndStore`. The
main thread is now free during every cycle, so no scan cycle — however
slow — can stall scrolling. Measured: steady-state cycle dropped from
the ~300 ms–1.4 s MainActor-resume tail to ~21 ms wall-clock on the
background actor; the one-time ~7 s persister preload at launch also
moved off-main (it used to freeze the dashboard on open).

How it landed (vs. the original plan above):
- `ScanCoordinator`'s `ModelContext` was *already* a separate context
  from the views' `@Query` mainContext (it constructs
  `ModelContext(container)`), so cross-context propagation to `@Query`
  was already the live mechanism — the refactor only moved that
  context's executor to the background. `@Query` refresh topology is
  unchanged.
- The context is created lazily on first `@ScanActor` access (not in
  the now-`nonisolated` init) so it's born on the actor that uses it —
  `ModelContext` is thread-affine.
- `cursorsCache` and the other bare fields became `@ScanActor`-isolated
  actor state for free (no separate lock needed) since the whole class
  is on one serial executor.
- **Gotcha worth remembering:** `postScanCycleSummary` MUST run on
  `@MainActor` (its `queue: .main` observers, and any future no-queue
  observer, otherwise deliver on the scan thread). Posting it from the
  background actor measured `notif` phases up to ~16 s. It's now
  fire-and-forget onto main (`Task { @MainActor in … }`) so the cycle
  never blocks on main-thread availability for a refresh hint.

Remaining nit: the launch-time `prep` preload (~7 s: build the
dedup Set from every TokenSample + prune stale cursors) is one-time and
off-main, but could be chunked/yielded if it ever matters.

## The optimisation that made a cost wrong (2026-08-04)

The single most instructive bug of this whole effort, because it was
*caused* by a perf fix and hid behind an asymmetry.

**The optimisation.** Recomputers used to `await PricingTable.shared`
per cycle, costing ~150 ms per phase under MainActor contention. That
was replaced with `SampleCostCache.current()` — a process-wide snapshot,
sync, warmed once at launch. Correct reasoning, real win.

**The hole.** The cache's default value is empty, and an empty pricing
snapshot doesn't mean "unknown" to `CostCalculator` — it means **$0**.
The app warms it in an un-awaited `Task` at launch, which the first scan
cycle routinely beats. Any bucket recomputed in that window is written
with zero cost, and *a rollup cannot tell a real $0 from an unpriced
one*, so nothing ever recomputes it. The zero is permanent.

**Why it survived.** Only two of the four recomputers switched to the
cache for their from-scratch path; daily and hourly still read
`PricingTable` directly. So daily stayed right while project and session
went to zero, and no single number looked wrong on its own. Had all four
read the cache, they'd have agreed with each other and been silently
wrong together — undetectable by any cross-rollup check.

**How it was found.** Not by the app. `make verify-data` reported hourly
cost $0.70 under daily. Solving a price vector across the day's buckets
localised it to one frozen bucket; forcing a rebuild of the open buckets
then exposed the real bug as a **$663** project shortfall — the whole
`claude-fable-5` share of one day.

Three lessons, in order of how much they cost:

1. **Moving a value behind a cache moves its failure mode with it.**
   The hop was the cost; the *guarantee* that pricing was loaded before
   use was the thing quietly dropped.
2. **"Missing" must not render as a legal value.** $0 is a plausible
   cost. If unknown and zero are the same bits, nothing downstream can
   ever repair it.
3. **A partial migration is worse than either end state.** Two paths
   reading two pricing sources is what made this *detectable*, and is
   also what made it possible. The detectability was luck.

Fixed by awaiting pricing before any recompute, plus rebuilding still-open
buckets on a 10-minute throttle so drift can't freeze at the hour
boundary. `costRecomputeVersion` 5 → 6 clears zeros already written.

## Disk writes at the first launch of a version (2026-11-11, #387)

Sentry PACER-B (MetricKit `MXDiskWriteException`) came from seven production
Macs on 0.8.0–0.8.2, each at the 2 GiB-a-day limit the kernel counts
(`totalWritesCaused` 2,147.5–2,148.4 MB is the threshold, 2^31 bytes, not the
amount). **Two writers of about 2 GB each met at those launches.**

- **The forecast-weights download.** Every one of the seven Macs logged four
  `model.download` spans in the same release, starting a minute or three
  after launch: Chronos-2 478 MB, TimesFM 2.5 925 MB, Timestral-123M 490 MB,
  Timestral-209M 837 MB, 2.73 GB in all. A download writes 1.00× its size
  (measured: 20,877,312 logical bytes for the 20,843,960-byte Timestral-5M
  file) and the move into place is a rename. Once per Mac, at the first
  launch of the first version with the arena. It is the stack PACER-B shows,
  `_dispatch_disk_perform → __write_nocancel`: dispatch I/O, which in this
  process only CFNetwork writes with (SQLite writes through
  `guarded_pwrite_np`, as the development-build reports PACER-K and PACER-P
  show). MetricKit reports only the heaviest stack.
- **Entity renumbering.** Core Data numbers entities (`Z_ENT`) in name order
  and stores the number in every row and every persistent-history change;
  SwiftData's entity name is the class name. A new model whose name sorts
  among the shipped ones renumbers everything after it. On a copy of a real
  1.42 GB store, opening it with one extra model named to sort first wrote
  **2,107 MB** (1,562 MB to disk, the WAL peaking at 690 MB); the same model
  named to sort last wrote **0.7 MB**. 0.8.0 added `PriceRecord` (entity 18
  of 30) and `SpendMeterFit` (27), renumbering 12 entities including
  `TokenSample`, and the six PACER-B Macs PostHog can date
  (`install.first_seen`) were installed between late July and mid-October,
  before 0.8.0 shipped: they were upgrading from a pre-0.8 build, so their
  first 0.8.x launch paid both. The fix is a naming rule (AGENTS.md, "A new
  `@Model` sorts after every shipped one") that `EntityNumberingTests`
  enforces.

The store's side is small except on a first install. Measured with
`make ingest-harness` on a copy of a real 1.42 GB store (1.02M turns) and a
frozen copy of its transcripts, bytes this process wrote
(`ri_logical_writes`):

- **A relaunch on the same schema: 27 MB.** The open 0.1 MB, the history
  prune 1.8 MB, the first cycle 25.4 MB, of which about 24 MB is
  `dedup-index.bin`, rewritten whole because its row count trails the store's.
  Since #653 a cycle that inserts doesn't write it: the index is written once
  the dedup map has been quiet ten minutes, and at a quit (below, "Writes and
  CPU on an active Mac").
- **0.8.2 → 0.8.3 (adds `TokenSample.thinkingTokens`): the open writes
  0.8 MB.** The rest is the relaunch's.
- **A new model: 2,107 MB in the open if its name sorts first, 0.7 MB if it
  sorts last** (above).
- **A `costRecomputeVersion` bump (every rollup rebuilt): the first cycle
  writes 67.8 MB**, 42 MB more than a relaunch's.
- **A `scanVersion` bump (every transcript re-read, DuckDB importer): the
  first cycle writes 130 MB**, and `ArchiveSync` after it 3.6 MB.
- **A first install is the big one: 1.71 GB written for a 447 MB store**
  (656,757 turns from 6,361 files). The DuckDB import itself wrote 57 MB;
  inserting the turns wrote 1.58 GB, in saves of 1,000 rows
  (`Configuration.saveBatchSize`) that each rewrite the same index pages. On
  a 96k-turn subset, saves of 10,000 wrote 221 MB instead of 262 MB (−16%),
  with the WAL peaking at 8.4 MB instead of 5.4 MB. Not changed: a modest
  win against more uncommitted rows held per save.

An additive change is cheap because Core Data does it in place: its SQL log
for the 0.8.2 → 0.8.3 open is one
`ALTER TABLE ZTOKENSAMPLE ADD COLUMN ZTHINKINGTOKENS INTEGER`, then
`CREATE INDEX IF NOT EXISTS` for all 155 declared indexes (no-ops when they
exist), then the metadata. **Removing or renaming an attribute is not:**
opening the same store with 0.8.2's schema (which drops `thinkingTokens`)
copied the whole `ZTOKENSAMPLE` table (its column order changed), took 570 s
on a loaded machine, grew the file from 1.42 to 1.81 GB with 454 MB free, and
the free pages then cost another 760 MB of writes as Core Data reclaimed them
(below). Any release that removes, renames or retypes a `TokenSample` field
pays that on every Mac.

Two Core Data behaviours behind the numbers, visible with
`defaults write <process> com.apple.CoreData.SQLDebug 1`:

- **Post-save maintenance.** When the WAL passes a size threshold Core Data
  runs `wal_checkpoint(TRUNCATE)`, and when the free list is large
  (4% of the file was, 1.5% was not) `incremental_vacuum` of a fifth of it
  first
  (`PostSaveMaintenance: incremental_vacuum with freelist_count - 33579 and
  pages_to_free 6715`). Moving pages to shrink the file wrote about 4× the
  bytes it freed. It is SQLite-level work, so persistent history never sees
  it. It was not #174's bursts: those were never there (next section).
- **Index fan-out.** A commit that adds one row to each of `ZTOKENSAMPLE`,
  `ZUSAGELIMITSAMPLE` and `ZRATELIMITSAMPLE` writes 102 KB to the WAL: every
  index on those tables dirties a page. Seven `StoreIndexRepair` indexes had
  become exact duplicates of SwiftData's own (the migration above builds
  every declared index), 108 MB on a real store, and dropping them took that
  commit from 131.5 KB to 102.1 KB (2,000 commits on a copy). The drop is
  once per store that has them, and costs about 11 MB plus the
  post-save vacuum of the freed pages (114 MB in the first launch measured).

## Store writes: steady, never in bursts (2026-12-04, #174)

The log showed "bursts" of exactly 44–45 `WAL checkpoint … Log size: ~1000`
lines, about 180 MB each, every 1–5 hours (39 in 60 hours). There were none.
Core Data prints those lines through stdio's `stderr`, which `freopen` onto
the log file had left fully buffered: every "burst" in the log is exactly
4,096 bytes and ends mid-line (37 of 42 in one log; the other five sit at a
quit, where `exit` flushed what was left), placed after whichever `Log` line
(written with `write(2)`, unbuffered) came before the flush. The checkpoints
behind them ran one every few minutes. `Log.redirect` makes the stream
line-buffered, so each line lands when it is written.

What the store actually writes, measured on the owner's Mac while sessions
were active (four accounts, a 1.6 GB store), by polling the WAL index in
`pacer.sqlite-shm` read-only and mapping each new frame's page to its table
with `dbstat` on a clone, and with a File Activity trace attached to the app:

- **About 420 WAL frames a minute** (1.7 MB, about 2.5 GB a day) in about 20
  commits a minute (15 minutes, 6,157 frames). By b-tree: `TokenSample` and
  its seven indexes 24%, persistent history (`ATRANSACTION`, six indexes,
  and `ACHANGE`) 21%, the rollups 17%, the poll's rows 10%, newly allocated
  pages and their pointer map 14%, `Z_PRIMARYKEY` (Core Data's separate id
  transaction) 4%, cursors 3.5%, meta 3%. By writer (the trace): the scan cycle's saves 63% (its rows
  are committed by `StatsCacheProbe`'s save when the probe runs), the
  poller's `writePoll` 22%, `writeLaneMeta` 7%, engine snapshot exports 6%.
- **A checkpoint writes each page once.** `checkpointed: 1000` counts
  frames; one such checkpoint wrote 211 pages (0.86 MB) to the database
  file, and another WAL of 981 frames held 190 distinct pages. The same
  pages are appended commit after commit: `Z_PRIMARYKEY` 41 times, and the
  last page of each of the seven history b-trees 26 times, in that one WAL.

Nothing here is one bad writer: it is a page per index per commit, plus
history on every commit. The levers all trade something (fewer commits means
staler data; dropping persistent history is not something SwiftData offers;
`TokenSample`'s single-column `accountId` index is a prefix of
`(accountId, sampledAt)` but dropping it is a schema change).

The one real burst the trace found is not in the store: the arena grader's
archive reads (`RawLimitReader.archivedScopedRows` / `archivedRateRows`,
`ORDER BY ZSAMPLEDAT` over a table indexed only on `accountId`) sorted in
SQLite temp files, 36 MB written in 1.7 s for one account per pass. #544
reads the archive once a day per account instead of every pass.

## Writes and CPU on an active Mac (2026-12-13, #653)

Two ongoing costs, measured on a 1.8 GB store with 1.55M turns (#647).

**`dedup-index.bin`.** The index is read once, at the first insert after
launch, and only if its row count is exactly the store's keyed row count:
there is no catch-up from a stale one, so any insert after a write makes the
next launch walk the store. Written once an hour while turns arrived, it was
about 23 writes a day of 37 MB (0.85 GB), almost all stale within seconds. It
is now written once the dedup map has been unchanged for ten minutes
(`SamplePersister.indexQuietInterval`), and at a quit. Replaying two weeks of
that Mac's turns through the rules (a cycle at each turn and at the 60 s
backstop): 22.7 writes a day (0.85 GB) become 8.3 (0.31 GB). A write
during a long busy stretch would not help a hard kill (it is stale at the
next insert), so there is none; the walk a kill costs is the same as before:
14–16 s on that store (8.5 s with its pages cached), once, at the next
launch.

Writing on quiet left one case the row count can't see: an upgrade saved
after the last write, then a kill. The index loads with the partial copy's
output, and a smaller replayed copy read as an upgrade. The stored row now
decides an upgrade (`SamplePersister.applyIfAhead`, `keptStored=` on the
scan line); `DedupIndexWritePolicyTests` kills a run at every step and holds
the next launch to a walk's decisions.

**Project-day rebuilds.** `date == d && projectPath == p` is planned on the
project-path index: the project's whole history read to keep one day (76,447
rows for 378 on the copy; `projR=2093` for one rebuild in the live log).
`RawSampleReader.BucketReader` reads it as values, through whichever of the
date and project-path indexes holds fewer rows (counted, capped at the day's),
keeping SQLite off the other with a `+`. Raw vs fetched on a frozen copy:
today's 15 project-days, median 1.0 vs 5.7 ms; the busiest day's 55 (55k
turns), median 6.9 vs 9.7 ms, p90 20 vs 55 ms, max 147 vs 1,178 ms.

**Live verification.** Each rebuild of a bucket the verifier picked and
nothing else wrote is compared with its row (`verify: drift daily a/b project
c/d hourly e/f`). On a frozen copy, rebuilding every bucket of the newest
seven days from its samples, cost included, changed none of 572 rows (24
daily, 258 project, 290 hourly), and every one of the store's 8,490 rollup
rows matched its samples' tokens and counts. So a written bucket is now
checked once its writes have stopped for 15 minutes, not 5 minutes after its
first write; the 30-minute sweep is the floor for one written without a
pause. Replayed over two weeks of turn times, project-day rebuilds go from
~1,790 a day to ~1,270 (the sweep is most of what is left).

## Known correctness items

- `sessionRecomputerRollsUpPerSession` once asserted `b.totalTokens == 3`
  against an input + output total of 2. Resolved by #215: the test now reads
  `b.tokens.all == 3` and `b.tokens.uncached == 2`.
- TERNARY-IN SwiftData crash spotted once in stderr early in the
  session (`projectPath IN {~50 paths}`) was investigated and traced
  to a **pre-existing** regression test that confirms the crash is
  prevented in current code via per-source iteration in
  `SamplePersister.canonicalizeAffectedSamples`. The crash I observed
  was from an older build still running before my install caught up.

## When to revisit

If `make perf-snapshot` ever shows p50 cycle > 200 ms or p90 > 2000 ms
or `Pacer` consistently > 30 % CPU in `top`, walk the phase tail in
`Pacer.err.log` — the dominant phase will name itself.

If a new SwiftUI view is added that binds to a hot model (TokenSample,
DailyAggregate, RateLimitSample), check it against AGENTS.md
"Performance — invariants and patterns" before reviewing other things.
The `@Query` refresh fanout is now Pacer's biggest remaining
sensitivity surface.


### A settings write that changes nothing (2026-12-03, #505)

The first night on `36b4acf1` (#508, #510) had more asleep stalls than the
night before: 3-54 an hour and 0.2-1.3 s of CPU, against 2-15 and 0.1-0.3 s.
By tag: `menu bar label` 62 (2.1 s of CPU), `defaults change` 57, `status item
layout` 18, `alerts` 50 (6 ms each), `token pool` 11 (12 ms) and `widget
reload` 12 (10 ms). The last three are the cheap marks they look like: a held
delivery, an assignment nothing watches while asleep, a request the gate
holds; their stalls' wall time is the starved process, not work.

The chain: a write to the App Group store, mostly the telemetry send budget
persisting its counts (every ten seconds or so while anything is sent,
including the stall metric itself), re-ran the menu bar label's body, because
its four settings were `@AppStorage` on that store and SwiftUI re-runs an
`@AppStorage` view on any write to its store. Most passes changed nothing
drawn; the ones that found a clock-driven number moved laid the status item
out again. #505's observer marks (`defaults change`) are what made it visible;
the night before, the same passes ran untagged and cheaper.

Fixed at both ends: the label reads `MenuBarLabelSettings`, re-read off main
after a write and assigned only when one of its four values changes, and the
budget writes its app-only counts to `PacerPreferences.privateStore`, which
nothing watches (the feedback count, shared with the CLI, stays in the App
Group store and changes a few times a day at most), so the dashboard's own
`@AppStorage` cards (`NowStrip`, `PerModelTodayCard`) stop re-running every
ten seconds too.
