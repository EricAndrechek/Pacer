# Performance: what drawing costs, and how it was measured

Pacer once did everything itself, and this file was about the scan, the store, the archive and the
forecasts too (git has it, up to 0.9). They are the engine's now (`core/`). What stands is about
drawing, waking and what macOS does to an app that nobody sees; names of store types in here are of
that time. The rules that follow from it are in `AGENTS.md`, "Performance" and "What is drawn waits
until someone can see it".

## How to investigate

1. **`make perf-snapshot`** says what the running Pacer and its engine cost, from outside.
   `make render-live PAGES=… HOLD=60` says what one page costs while it is open, in a process of its
   own.
2. **The log.** `[MainThread] stalled Nms (cpu Nms) … · ran: …` and the `[Hang]` lines.
3. **`sample`** when those don't pinpoint:
   `sample $(pgrep -f '/Pacer\.app/Contents/MacOS/Pacer') 10 -file /tmp/p.txt`,
   then grep for `_layoutSubtreeIfNeeded`, `cacheDisplayInRect`, `_updateReplicants`,
   `_scalableMinSize`: the AppKit hot paths that SwiftUI animations hit when they're misplaced.
4. **A duration by the wall clock lies for an app in the background.** macOS slows it down, and a
   duration can be ten times its CPU cost with nobody waiting on it (#173). Processor time close to
   wall time means the main thread was working; far below means it was waiting or throttled (#168).
   `make install` builds Debug, where Swift's own code runs about 2.2× slower than in a release.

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
3. **`LazyVStack` of heavy chart cards in a `ScrollView` (2026-06-25).**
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
