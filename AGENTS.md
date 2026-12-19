# Agent guide — Pacer

Native macOS Claude Code usage tracker. SwiftUI + SwiftData + Charts.
Single-binary menu-bar agent shape (LSUIElement=true). Two targets
(Pacer.app + PacerWidgets.appex) sharing data through an App Group.
See `docs/design.md` for the full v1 design.

## Where to look first

- `docs/design.md` — full architecture, data sources, schema, IPC, scope.
- `docs/research/ccusage-reference.md` — analysis of `ccusage` internals:
  path discovery, JSONL schema, cost modes, dedup correctness, pricing
  source. Read before touching parsing or cost code: it is the tool Pacer
  was ported from, and most of its parsing rules still hold.
- `docs/research/realtime-mechanisms.md` — analysis of statusline, hooks,
  OTel, MCP for live Claude Code data.
- `docs/research/claude-code-data-sources.md` — what Claude Code's
  statusline, headless `stream-json`, OpenTelemetry and hooks actually send,
  measured on real accounts with setup-token logins (2026-12-18): which
  source carries limits, tokens and session metadata, how readings lag and
  round, what a limit looks like, and the cost bar any statusline step must
  meet. Read before designing an ingest path or a statusline integration.
- `docs/research/tcc-app-management.md` — investigation of the
  every-launch "would like to access data from other apps" prompt,
  what was tried, current signing/notarization state, and the
  open SMAppService verification question for v1 release.
- **Ground truth is the raw JSONL, not ccusage (#299).** Pacer's numbers
  are checked by its own independent passes: hand-computed fixtures
  (`JSONLScannerFixtureTests` for tokens and what they cost,
  `PriceLedgerTests`, `CuratedPriceHistoryTests`), `make
  test-ingest-parity` (the line parser and the DuckDB importer must leave
  identical rows), the DuckDB differential gate (`docs/duckdb-archive.md`),
  `make verify-data` (every rollup against the raw samples of a real
  store), and `make ingest-harness` on a frozen real `~/.claude`
  (correctness rule 8). `ccusage` is a reference: the opt-in
  `CCusageGroundTruthTests` compare the token counts both tools count the
  same way (input, cache read, flat cache creation) against
  `docs/research/ccusage-outputs/`. Where Pacer differs, on purpose:

  | What | ccusage | Pacer | Why |
  | --- | --- | --- | --- |
  | Cache writes | one flat number | 5m and 1h kept apart | They are priced differently (rule 5). |
  | Streamed output | first copy wins | the finished copy wins | First-wins keeps the mid-stream snapshot and under-counts output by ~63% (rule 7). If Pacer shows *more* output than ccusage, that is the fix working. |
  | Price | today's catalog rate, for every day | the rate in effect when the request was made | A price change must not rewrite history (`PriceLedger`). |
  | Long-context tier | only the tokens above 200k at the higher rate | the whole request at the tier rate once its prompt crosses the threshold | That is how Anthropic bills it. |
  | Data residency (`inference_geo`) | not priced (per `ccusage-reference.md`) | a multiplier on the standard rate | Anthropic documents it as one. |
  | Claude Desktop | not read | its agent-mode sessions are counted too | Desktop usage draws on the same limits. |

  None of these is a test target. When a ccusage comparison disagrees on
  one of them, Pacer is right.
- **`AGENTS.md` → "SwiftUI state and data flow"** (below) — read before
  adding any `@State`, binding, sheet, modal, cached value, reload signal or
  `ModelContext` use. A view updates only on what its own `body` read;
  anything that updates because *something else* redrew is a bug that
  removing redraw work will expose.
- **`AGENTS.md` → "Performance — invariants and patterns"** (below) —
  read before adding ANY `@Query`, `FetchDescriptor`, computed view
  property, widget provider, or new rollup table. Codifies hard-won
  rules from five rounds of read-path optimization. The rules look
  nitpicky in isolation; in aggregate they're what keeps the app
  responsive while the in-process scan loop is firing every 5–60s.
- **`docs/perf-tuning.md`** — current cycle-time / CPU state, the
  measurement tooling (phase-timed scan log, `make perf-snapshot`),
  every perf commit's mechanism + measured win, and the open
  refactors that are deferred. Read before reintroducing animations,
  per-cycle SwiftData fetches, or adding any new always-running
  background work.

## Never take over the machine — no cursor, no windows, no focus

**Never without the owner's explicit, in-the-moment go-ahead.** Someone is
sitting at this Mac using it while you work. You do not get the input devices,
the windows, the focus, or the active Space — not briefly, not "just to check
something", not because a flag was set for you once in the past.

There is exactly one way this is allowed, and it is narrow:

1. You have already built and tested everything that *can* be tested off-screen,
   so the on-machine run is confirming one specific thing.
2. The whole run is scripted end to end, deterministic, and takes seconds. It
   asks nothing, guesses no coordinates, and restores what it touched.
3. You describe exactly what it will do, and the owner says go — **for that
   run**. Consent does not carry to the next one.

**Never explore, debug, or iterate on his screen.** If the scripted run fails,
it fails; take the artifacts away and work out why off-screen. A second attempt
needs a second go-ahead. "I'll just try it and see" is the thing that caused
this rule.

Concretely, never write, run, or leave behind anything that:

- posts synthetic input — `CGEvent`, `NSEvent` posting, `CGWarpMouseCursorPosition`,
  `CGDisplayMoveCursorToPoint`, `IOHIDPostEvent`;
- drives the UI through Accessibility or AppleScript — `osascript` with System
  Events, `AXUIElement` actions, `click`/`keystroke`/`key code`, `tell application
  … to activate`;
- runs an AppKit event loop against a *visible* window to simulate interaction —
  an `NSApp.run()` harness that dispatches mouse-moved events is exactly the
  thing this rule exists to stop;
- activates, raises, resizes, moves, closes or Spaces-switches any window,
  including Pacer's own. That includes `open` against a Pacer that is already
  running: it is a reopen event, and Pacer answers it by bringing the dashboard
  back. Check `pgrep -xq Pacer` first;
- launches the app binary, or a copy of the bundle, outside `make render-live`
  and the documented diagnostic modes (`PACER_COLD_START_PROBE` and the archive
  modes). A second process of the bundle opens the dashboard window unless it is
  one of those modes. Those modes stay windowless and never take focus, even
  when an open of Pacer (the owner's Dock or Raycast click, a widget tap,
  another script's `open`) reaches them: they hand it on to the owner's Pacer
  (`LaunchHandoff`, below), which is the one thing that may come forward;
- records the screen or captures another app's windows — with one sanctioned
  exception, below.

**The one screen-recording tool: `make record`** (`bin/dev-record.sh`).
Committed at the owner's request so any session can use it, and bound by the
same rule as everything above: **it records the screen, so it runs only with
the owner's go-ahead** — per run, or for a stretch of work he explicitly
approves ("iterate on the layout shifts, record as often as you need"). Run it
bare first; it prints its plan and exits. Scenarios:

- `SCENARIO=relaunch` — `make install`, i.e. quit → replace → relaunch;
- `SCENARIO=tabs` — Pacer switches through every tab and back to where it was,
  via `bin/pacer-select-tab.swift` (a distributed notification the app acts on
  itself: no input events, no activation, no focus change);
- `SCENARIO=idle` — nothing; whatever changes on its own.

What makes it acceptable to run while he works (`bin/pacer-window-recorder.swift`):
ScreenCaptureKit, one stream cropped to the dashboard's current frame with
**every other application excluded** — only Pacer's pixels are ever captured,
nothing is dimmed (`screencapture -V -R` dims every other display, which is why
it is not used), and a relaunched Pacer is captured from its first frame because
a new process is not in the exclusion list. Frames are PNGs named by wall-clock
ms, the log has ms timestamps, so they line up exactly; `changes.txt`
(`bin/dev-frame-diff.sh`) lists every frame that differs from the last, with the
changed area. Output goes to `screenshots/recordings/` (gitignored) — delete a
run's folder once it has been analysed. Do not extend it to other apps, whole
displays, input, or unattended runs.

Reading is fine: `NSEvent.mouseLocation` to place a window the *user* asked
for, `NSScreen.frame`, and so on. The line is between observing the machine and
operating it.

**What to do instead.** Everything Pacer needs to see it can render off-screen,
headlessly, as a PNG — that is the entire reason `make render-live` and
`OffscreenRenderer` exist (next section). The README screenshots render in CI
(when a PR is marked ready for review); a local `make screenshots APPROVED=1`
captures the screen, invisibly, and needs the owner's go-ahead like any other
capture. Behaviour that
is not visual belongs in a unit test. If something genuinely can only be
confirmed on a real session — an `NSMenu` tooltip is the standing example,
because NSMenu tracking cannot be exercised off-screen at all — then build it,
test your half headlessly, and **hand over a single prepared run**. Reporting
"this needs you to check" is a complete, acceptable answer.

Prefer making the *app* drive its own check over scripting coordinates from
outside: it knows where its own views are, so there is nothing to guess and
nothing to retry. See `PACER_TOOLTIP_SELFTEST` in `MenuBarTooltipSelfTest` for
the shape — env-gated, self-contained, restores the cursor, exits.

**Make it report a verdict, not a photograph.** That harness took three
authorised runs to produce an answer and all three failures were in the
instrument: it captured the wrong monitor, then a frame with no cursor in it
(`screencapture -C` does not composite the pointer under `-R`), so "the thing
did not happen" and "we never actually did it" looked identical. It only became
useful when it started asking the window server whether a window appeared and
logging where the pointer actually was. Every run costs somebody their machine
for a few seconds — spend the effort up front so one run is enough.

This is written down because it happened: an agent investigating why `.help()`
does not fire inside an `NSMenuItem` built an event-dispatch harness and took
over the cursor while the repo owner was working.

## Non-negotiable correctness rules

These are subtle, easy to miss, and break user-visible numbers:

1. **Cross-file dedup on `${messageId}:${requestId}`.** Resumed sessions
   spawn new JSONL files that replay prior turns. Without dedup, costs
   inflate 2–3× for active users. Which copy is kept must not depend on
   the order files are read in: it is decided by `ParsedUsageEntry.isKept`
   (rule 7, then earliest, then file path), the same in both ingest paths.
2. **Skip `model == "<synthetic>"`** in every aggregation path.
3. **Stream JSONL line-by-line.** Sessions can be 10MB+; never load whole
   files into memory.
4. **Aggregate from BOTH `~/.config/claude/` and `~/.claude/`** when both
   exist. Don't pick one. `CLAUDE_CONFIG_DIR` is exclusive when set.
5. **Track `cache_creation.ephemeral_5m_input_tokens` and
   `ephemeral_1h_input_tokens` separately.** ccusage does not; we do.
   Required for accurate Anthropic-rate cost calculation.
6. **Defensive parse-or-skip everywhere.** A single malformed line
   (often a truncated final line on a live session) must not break the
   scan.
7. **A repeat `dedupKey` is not automatically a duplicate.** Claude Code
   appends the same assistant message to the transcript several times
   while it streams; only the last copy carries the real `output_tokens`
   and a non-null `stop_reason`. First-wins dedup (ccusage's rule, right
   for *replayed* duplicates) kept the mid-stream snapshot and discarded
   29.5M output tokens — 63% of the output recorded. Precedence lives in
   `ParsedUsageEntry.supersedes`: finished message first, else larger
   output. Do not "simplify" it back to skip-on-seen. Both ingest paths
   reduce a scan's copies to one per key (`CopySelection`) before the
   persister sees them, and `ArchiveImporter`'s ORDER BY is the same rule
   in SQL; `IngestParityTests` (`make test-ingest-parity`) fails if the line
   parser and the bulk importer leave any row differently (#334). See
   `docs/duckdb-archive.md`.
   `thinkingTokens` (#362) is a subset of output, optional (nil = not reported, never backfilled), and rides on the kept copy; it is not in `TokenBreakdown`.
8. **Verify ingest changes against a REAL store, not a synthetic one.**
   Both performance bugs and the dedup bug above were invisible on a
   fresh in-memory store — an empty store has nothing to upgrade and no
   cursors to rewrite. Freeze a copy of a real `~/.claude`
   (`cp -c -R ~/.claude/projects <dir>/`) and, for branch work, run
   `make ingest-harness CLAUDE=<dir> [STORE=<store copy>]`
   (`IngestHarness`, #323): the real coordinator in a test process, no
   app launch, no window, any worktree. It reports phase timings, the
   bytes each launch phase writes (#387), the cold-start probe's TOTALS
   line (all six per-field token totals) and the rollup's cost.
   `PACER_COLD_START_PROBE=1` (`App/Background/ColdStartProbe.swift`)
   stays the tool for measuring the INSTALLED app; it launches the
   binary, so never run it from a branch. Row count alone proves nothing
   about field mapping — a swapped cache tier leaves every count
   identical while changing everyone's cost.
9. **Never match a rate-limit cycle with `resetsAt ==`.** The server
   re-serializes `resets_at` per response and it jitters in the
   milliseconds — one 7-day cycle carries thousands of distinct reset
   instants. Cycle membership goes through `RateLimitCycle.contains`
   (within half a window, `nil` counts as in-cycle), which both
   `RateLimitSample.inCycle` and `UsageLimitSample.inCycle` call.
   Exact equality matches ~1 row and collapses a chart to a single dot.

## What NOT to do

- **Do not take over the cursor, the windows, or the focus.** Own section
  above; it is the one rule here with no exceptions.
- **Do not auto-write to `~/.claude/settings.json`** without explicit
  user confirmation per write. Coordination with `ccstatusline`,
  `claude-hud`, etc. depends on a "watch + notify + offer" UX, not silent
  re-injection.
- **Do not bundle `bun`, `node`, or `ccusage`.** The whole point of the
  Swift port is to own the parsing and ship a small native bundle.
- **Do not rely on `~/.claude/stats-cache.json` for primary data.** It
  lags by hours and has fewer categories than JSONL. Use only as a
  sanity-check probe.
- **Do not move the update feed, or edit it anywhere but `main`.** The
  feed and the price history are `site/public/appcast.xml` and
  `site/public/price-history.json` on `main`, served by the site at
  `https://pacer.andrechek.com/` (Pacer 0.9.4 and later read them:
  `SUFeedURL`, `CuratedPriceHistory.remoteURL`, pinned by
  `FeedLocationTests`). Both files' requests run the site's Worker, which
  counts them and returns the file as the assets layer answers it, untouched
  (`site/README.md`, "The Worker"). That puts update checks under the Workers
  Free plan's account-wide daily request limit: past it, they get 429 until
  00:00 UTC; 0.9.5 and later then read `main` on raw.githubusercontent.com,
  0.9.4 has no fallback (accepted by the owner, 2026-11-25).
  Releases write them (`bin/publish-feeds.sh`), and the price history's
  `catalog` section (the price list, #469) is written every six hours by
  `.github/workflows/price-catalog-sync.yml`: never hand-edit or `git revert`
  those records (a wrong one is re-priced by a curated record, then the list is
  bumped: `docs/releasing.md`, "The price list"), and keep
  `bin/price-catalog-sync.py` merging exactly as `PricingTable` does
  (`PricingCatalogParityTests`). `gh-pages` is only a mirror for 0.9.3 and
  earlier. A Pacer
  pointed at a feed that stops getting releases is stranded for good, so a
  new `SUFeedURL` needs a migration plan of its own
  (`docs/releasing.md`, "The update feed").

## Telemetry — what Pacer may send, and how

Pacer sends crash reports and performance data to Sentry and usage data to
PostHog, both on by default, each with a Settings → Privacy toggle (decided 2026-10-21; plan and
every signal in `docs/telemetry-plan.md`; README "Privacy" is the short public
promise). Read this before adding any signal.

- **The doors.** PacerCore code reports through `Telemetry` (count,
  distribution, gauge, after-the-fact `Span`, breadcrumb, `problem` for an issue: a fixed message plus domain/code-style attributes, never an error description) or, for anything
  frequent, `TelemetryCounters.add`, which the daily check-in drains. Both are
  no-ops until the app installs its Sentry sink. Never `import Sentry` outside
  `App/Telemetry/`: the widget and the CLI link PacerCore and must never run the
  SDK.
- **Never sent, under any toggle:** credentials, account ids (they are org ids),
  emails, org or project names, paths, prompts or file contents, error
  descriptions (use domain + code), `Log.write` lines. Costs, spend, fitted
  rates and exact token counts MAY be sent under the opt-in toggles when they
  help Pacer's numbers (owner, 2026-12-11: send what is useful to people who
  opted in; disclosure can be light, the code is open). Attributes are our own
  enumerable values (model id, window kind, plan tier, phase, version, outcome
  class). Usage levels go in bands (`TelemetryBands`).
- **Everything leaving goes through `TelemetryScrubber`.** The send hooks in
  `TelemetryController`, `AnalyticsPayload` and the CLI's feedback path apply
  it; do not add a send path that skips it. The one exception is the Send
  Feedback window's message and email: the person's own words, sent on their
  click to the site's endpoint, so only credentials come out
  (`FeedbackRedactor`; owner's decision, 2026-11-25).
- **Only the user's own app sends.** `LaunchMode.isNormalLaunch` gates it:
  screenshot, render, probe and self-test runs, tests, and `PACER_TELEMETRY=off`
  never start Sentry. A new diagnostic mode goes in `LaunchMode`, nowhere else.
- **Hot paths stay hot.** Nothing new per scan cycle, per click or per forecast
  but a `TelemetryCounters.add`. Report the slow ones (`logIfInteresting`),
  rebuilds, refits, passes, downloads. Every send is under a per-Mac daily cap
  (`TelemetryBudget`, applied in the Sentry hooks; "Send caps" in the plan): a new
  send path that bypasses the hooks must call `TelemetryBudget.shared.take`.
- **Toggles are read on every send**, not at start, through
  `TelemetryConsent.current`: the store's value ANDed with what Settings
  recorded as it wrote it (`noteToggleWritten`, on main), because on macOS 15
  a read on a send's thread could still find the value from before the
  write. Off in either is off. Respect that in new sinks.
- **The widget and the CLI** report through the App Group: the CLI appends to
  `CLIRunLog`, the widget adds `ms=` to `WidgetRefreshLog`, and the app forwards
  their macOS crash reports (`CrashReportForwarder`). Do not give them the SDK.
- **PostHog carries usage data** (since 2026-11-03; "Usage data" toggle;
  Sentry keeps crashes and performance under "Crash reports and
  performance"; `TelemetryConsent` says what each allows). The door is
  `Analytics.capture(AnalyticsEvent.…)`: build events with the named
  constructors (enums, allow-listed words, coarse numbers), fire them on a
  user action or once a day, never per cycle or frame. The client
  (`PostHogClient`, our own, no SDK) and anything that knows PostHog exists
  live only under `App/Telemetry/`; `AnalyticsPayload` cleans every string
  and `TelemetryBudget.takeAnalytics` caps every event. New settings or card
  controls are picked up by adding their key to `AnalyticsSettings.watched`,
  with a value policy; never add a secret, host or path key there.
- **Changing what is sent** means updating the signal list in
  `docs/telemetry-plan.md` in the same commit. The README "Privacy" section is
  deliberately short (Eric's call, 2026-11-02); touch it only if a new kind of
  data starts leaving (it promises: never prompts, projects, files or
  accounts).

## Look at the UI yourself — `make render-live`

Pacer can render its own cards, against the real store, to PNGs:

```sh
make render-live                 # all-accounts plus every account
make render-live SCOPES=all      # or name scopes explicitly
```

They land in `screenshots/live/` (gitignored) and an agent can open them. Use
this before asking a human whether something looks right — several rounds of
"does this look wrong to you?" in the account work could each have been one
render and a look. It found two things no amount of reading the code would
have: a `5-HOUR · SOMEBODY@EXAMPLE.COM` heading wrapping onto three lines,
and a card confidently reporting "a quiet Friday so far" on the account's
biggest day.

It is **not** `make screenshots`. That one seeds synthetic data because its
output ships in the README; this one shows what the user is actually seeing.
`make screenshots` also draws at one pinned instant and time zone
(`ScreenshotClock`: the app's clock is pinned from outside by
`bin/fixed-clock.c`, the widget extension's through `PacerClock`), so a PR
that changes no UI gets no screenshot commit. If one does, something reads
the clock around the pin: a widget view calling `Date()` instead of
`PacerClock.now` is the usual way (#154).

This is also the *only* sanctioned way to look at the UI. Rendering off-screen
is not a convenience over driving the real window — driving the real window is
forbidden (see "Never take over the machine"). If a page you need is not in
`LiveRenderMode.Page`, add a case; that is a one-line change and it is how
Settings got there.

What it does so you do not have to remember it, all in `LiveRenderMode`,
`PacerAppDelegate` and `bin/dev-render-live.sh`:

- **Read-only store.** A second process writing the live store while the app
  runs is not something to discover later.
- **`.prohibited` activation policy.** It runs as a second process of the *same
  bundle* beside the app the user is working in. With `.accessory` macOS still
  treats it as an activatable instance — launching it pulled the real window
  onto the active Space and left it out of place. `.prohibited` cannot activate
  at all.
- **No window at all.** In these modes the dashboard scene has
  `.defaultLaunchBehavior(.suppressed)` and `.restorationBehavior(.disabled)`
  (`PacerApp.diagnosticRunWithoutWindow`). Without that, SwiftUI opened the
  second process's dashboard at the autosaved frame, right over the owner's,
  until `suppressWindowsWhileDiagnosticRuns` closed it a moment later: a flash
  on every run.
- **Opens that reach it are handed on** (`LaunchHandoff`, #570). Launch
  Services routes an open of the bundle to a running process of it, and the
  render is one: on 2026-12-04 the owner quit Pacer during a four-minute
  render, opened it from Raycast and the Dock, and both opens went to the
  render, which has no window. Now a reopen or a `pacer://` URL that reaches
  any diagnostic run, with an activation arriving within a second of it (one
  click is a reopen and an activation, in either order), is gathered into one
  request and passed to the owner's Pacer, told to show its dashboard, or, if
  none is running, to a new instance of `/Applications/Pacer.app`, started
  with `/usr/bin/open -n` under `LaunchMode.environmentForRealLaunch`: Launch
  Services hands the CALLER's environment to an app it launches, and
  `NSWorkspace.OpenConfiguration.environment` only merges over it, so a
  Pacer started through `NSWorkspace` from a render came up as another render
  (no window, no lock; found by the owner's on-machine check, 2026-12-05;
  `bin/check-launch-environment.sh` shows it). It
  brings anything forward only when the open asked to (Launch Services put
  the diagnostic in front; `open -g` does not), and the diagnostic itself
  answers the reopen with no window. **An activation alone is never an
  open:** once an open has been routed to it, the render is a UI element, and
  macOS can make it the next active app when the owner closes the dashboard
  or quits Pacer; counted as a click, that would reopen what he had just put
  away. After each hand-off the run also goes back to the activation policy
  it launched with (`.prohibited`). The archive modes and account assignment
  need Pacer closed, so they start it on their way out instead. The render's
  `Handoff` lines are printed with its output.
- **Real launches are not blocked by it.** The single-instance gate is a lock
  (`InstanceLock`: `instance.lock` in the App Group container) that the
  render never takes. The old gate exited whenever any process of the bundle
  ran, so the crash relauncher's, Sparkle's and `make install`'s launches all
  stayed down until the render ended. The runs that need Pacer closed do take
  it (`DiagnosticInstanceGate`: account assignment writes the store, the
  archive modes hold the archive's lock), recording no pid, so a real launch
  during one, `open -n` included, exits as if Pacer were running; one that
  finds the owner's Pacer holding it refuses to run.
- **The real app is re-opened on the way out** if it isn't running, on success,
  failure or Ctrl-C. Never when it is: `open` on a running Pacer is a reopen
  event, and that brings the dashboard up. "Running" is the lock's holder, not
  `pgrep -x Pacer` (which matches diagnostic processes too), since a hand-off
  may already have started one; and the reopen is `open -n -g`, so it cannot
  land on another diagnostic run.

The view scope is set *ephemerally* while walking scopes — `UsageScope.select`
persists to App Group defaults, which the running app reads, so walking scopes
with it would leave the user's dashboard on whichever account the render
stopped at.

## UI components live in PacerUI — check before you build one

**Before writing any view that shows something the app already shows
somewhere, search `PacerCore/Sources/PacerUI/` for it.** If it exists, use it.
If it nearly exists, extend it. Only write a new one when nothing fits, and
put that new one in PacerUI if a second screen could plausibly want it.

This is not a tidiness preference. Two hand-rolled copies of the same thing do
not merely look different, they *disagree*: the Tokens settings account row and
the dashboard's Accounts card both showed 5h/7d utilisation, and the settings
copy carried its own colour thresholds (`>=85` red, `>=50` orange, else green)
against `UsageBand`'s canonical mapping (`<50` green, `<75` yellow, `<90`
orange). 60% rendered orange on one screen and yellow on the other — the same
number, two answers, depending which screen you were on. Nobody decided that;
it is just what happens to a copy.

Rules that follow from it:

- **Never re-derive a mapping that exists in `PacerCore`.** `UsageBand`,
  `PaceBand`, `PacerModelPalette`, the project colour hash — these are the
  definition, not a suggestion. A local `if pct >= 85` is a bug in waiting.
- **A shared component takes a plain value, not a model type.** `PacerAccountRow`
  takes its own `Model` struct rather than `Account` or `AccountStatusSummary`,
  because the moment a third caller holds neither, a component typed on one of
  them stops being shareable and gets copied instead.
- **Give it a trailing slot rather than a mode flag.** Screens differ in what
  they put on the right (an Active badge, a Switch button, a turn count); a
  `@ViewBuilder` slot absorbs that without the component growing branches.
- **Extending a shared component changes every caller.** That is the point, and
  it also means a visual change needs the same sign-off any shared view does —
  flag it, don't slip it in as a side effect of unrelated work.

## Forecasts and estimates: a point by default, the range one step in

**Glanceable views show one number.** Dashboard cards, the menu bar and its
dropdown, widgets, chips and notifications show the estimate itself: the
projection at reset, the cost by tonight, the live meter. Not "$10.5k–$12k",
not "52–61%", not a band drawn behind a glanceable chart. The owner reads a
range at a glance as noise, and a range on every surface buries the one number
that answers "will I make it?" (owner, 2026-10-20 and 2026-10-24).

**The uncertainty is still shown, one step in:** on hover, on click, or in a
detail sheet. The pace card is the pattern. Its big number and chips are
points; the prediction details behind them carry the calibrated range, the
model, its track record and why a claim is hedged. The Outlook row's tooltip
("Likely $X–$Y by midnight") and the end-of-day bar's hover do the same for
money. Give any new forecast the same two layers.

- **A range shown anywhere is a calibrated one:** the engine's conformal band,
  built from each model's own past misses. Never the spread between candidate
  models, which is not calibrated (#203, closed).
- **Hedge in words, not in a range,** where a point would overclaim: "may hit
  limit in 9 hr" for a crossing the engine will not confirm yet.
- **This is the default, not a ban.** A view whose whole job is the
  uncertainty (the compare-models sheet, a detail sheet's accuracy section)
  shows it directly.

## Conventions

- Bundle ID: `com.ericandrechek.pacer`. App Group: `YZXWMJ5VBY.com.ericandrechek.pacer`
  (TeamID-prefixed; the legacy `group.` prefix triggered the Sequoia
  App Management prompt — see `docs/research/tcc-app-management.md`).
- Source paths in commit messages: `Component/File.swift:NN` style for
  navigation.
- Comments: explain *why*, not *what*. Especially load-bearing for
  decisions where Pacer deviates from ccusage (e.g. cache-tier split,
  Anthropic OAuth fallback) — leave a comment so the next reader doesn't
  "fix" it back.

## Opening and landing pull requests

- **CI is spent once per release, not once per feature** (owner, 2026-12-04).
  The account's macOS runners take about one job at a time and a PR's CI is
  about five of them (~50 min), so per-feature PRs queued for hours. `ci.yml`
  and `update-e2e.yml` skip every job while a PR is a draft and run on
  `opened`, `synchronize`, `reopened` and `ready_for_review`; `push` to
  `main` is unchanged. `ci.yml` ignores only paths nothing reads
  (`paths-ignore`; never `**/*.md`, `Skills/pacer/*.md` is a test input).
- **Builders open DRAFT PRs** (`gh pr create --draft`), which run no CI, and
  verify locally with `make test-changed` / `make verify-changed`.
- **The owning session folds reviewed work into one release-candidate branch**
  (`rc/<version>`, or `batch/<version>`) with ONE non-draft PR to `main`. CI
  runs on it, and the full local `make test` runs once there. Don't
  `gh pr update-branch` PRs that will be folded: each one re-runs nothing
  useful and churns the branch.
- **A branch or the candidate may be installed (`make install` from its
  worktree) before CI finishes**: his review is using that build. Only one
  branch can be installed at a time. Merge once CI is green.
- **Docs, research and skill-only PRs merge without waiting for macOS CI**
  (they open non-draft; the ignored paths start no macOS job, and a skill
  or `Skills/` change is covered by `make test-changed`).
- Marking a PR ready runs `.github/workflows/screenshots.yml`, which renders
  the README images on a `macos-26` runner and pushes a
  `docs: regenerate README screenshots` commit onto the PR branch; check that
  commit before merging.
- **The owning session merges and releases on its own bar** (delegated by the
  owner, 2026-11-24): CI green on both runners, installed with `make install`,
  an independent adversarial review with its findings fixed, and a soak before
  any release. Always squash. What still goes to the owner, and the scheduled
  triage loop, are in `.claude/skills/pacer-owner/SKILL.md`. A commit pushed by
  the workflow's token triggers no CI run of its own; `main` is unprotected, so
  this does not block the merge.
- **Keep personal details out of commits and comments** — monitor layouts and
  coordinates, usernames, real paths. The repo is public.
- **Mind the free runners' space.** No artifacts from new workflows (the
  screenshots workflow's output is its commit), and no new caches without a
  reason — reuse `prepare-build`'s.

## Reviewing pull requests

- **Always pull a PR into an isolated worktree with `wt`** — never check
  it out over your working tree. Use the [`wt`](https://worktrunk.dev)
  CLI:

  ```sh
  wt switch pr:7          # fetches PR #7, creates ./.worktrees/<branch>, cds in
  ```

  Worktrees keep the PR's build artifacts, generated `Pacer.xcodeproj`,
  and any local fix-ups from polluting `main`, and let the installed
  `/Applications` app come from exactly one branch at a time.

  **Worktree lifecycle.** Create with `wt` and remove when done:
  - **Create:** `wt switch --create <branch>` or `wt switch pr:N`. The project
    hook (`.config/wt.toml`) copies the gitignored DuckDB framework in first,
    only what `.worktreeinclude` names, reflinked (no extra disk). If a
    worktree didn't come from `wt` (Claude Code's own, a plain `git worktree
    add`), `make verify` / `make app` / `make install` run `make vendor`, which
    clones or builds it. Don't copy it in by hand after a failed build: Xcode
    caches the missing framework in `Build/`, and `make vendor` clears that.
  - **Remove:** a worktree that has built is ~6–7 GB apparent: `Build/`
    ~4.8 GB, of which ~3.4 GB is Sentry's prebuilt frameworks
    (`Build/SourcePackages/artifacts`, an APFS clone of main's when the pins
    match, so little extra on disk) plus `PacerCore/.build` ~1.6 GB. When its
    PR is squash-merged, `wt remove <branch>`; for a slot, delete its `Build/`
    when idle and keep `PacerCore/.build` (the expensive part to rebuild).
    `make prune` sweeps every worktree and branch already merged into `main`
    (squash merges included, older than a day).
  - **Subagents** get `wt` worktrees too, not the Agent tool's
    `isolation: "worktree"`. Claude Code only cleans those up when the agent
    changed nothing, which is how 14 stale ones built up.

- **Verify before merging — build *and* run it.** `make test` +
  `make verify` is the floor; `make install` and watch `make logs` is the
  bar. Two classes of bug only show up when you actually run the branch:
  - **Build-path drift.** Xcode's product dir under `-derivedDataPath`
    is version-dependent (`<ddp>/Products/Debug` vs
    `<ddp>/Build/Products/Debug`). Resolve the bundle by its
    `*/Products/Debug/Pacer.app` suffix, never a hardcoded nesting — a
    path that works on the contributor's toolchain can break on yours.
  - **Keychain v1/v2 compat.** Confirm the OAuth poller logs
    `[OAuthPoller] ok keychain: …` after install (`grep 'ok keychain'
    ~/Library/Logs/Pacer/Pacer.err.log`). It is written once per launch,
    within seconds, when the first token discovery reads a token from
    Claude Code's keychain item, so it proves the live keychain read still
    works. It does not wait for that token to be polled: with an account
    switcher fetching the signed-in account's usage, that can take well
    over fifteen minutes. The per-poll
    `[OAuthPoller] ok 5h=…` lines are no substitute: they appear only for
    the active account and only when the outcome changes. The reader tries
    `-a NSUserName()` (Claude Code 2.x per-user item) first and falls back
    to no-acct only on `errSecItemNotFound`, so v1 (`acct=""`) installs
    keep working.

## App target — what's where

The SwiftUI app is organized like this (under `App/`):

```
App/
  PacerApp.swift                — @main scene graph (single Window + commands).
                                  Wires the AppDelegate via @NSApplicationDelegateAdaptor and
                                  reads container/exports from it. Help-menu replaced with
                                  "Show Database in Finder" / "Open Logs Folder" so users
                                  have somewhere to look when something goes wrong.
  ContentView.swift             — NavigationSplitView shell (Dashboard / History / Projects /
                                  Models / Settings), ⌘1..⌘4 keyboard shortcuts. Selection
                                  persisted via @SceneStorage. .navigationTitle +
                                  .navigationSubtitle expose current rate-limit % to the
                                  window title bar / Dock. .toolbar hosts a freshness
                                  pill on the trailing edge (sidebar header is
                                  brand-only).

  Background/
    PacerAppDelegate.swift      — NSApplicationDelegate. Owns the SwiftData container, the
                                  AppBackgroundService (in-process scan + OAuth poller),
                                  Dock-icon visibility (.regular when window open,
                                  .accessory otherwise), AND the menu-bar NSStatusItem
                                  (custom rather than SwiftUI's MenuBarExtra so we get
                                  a native NSMenu with a hosted SwiftUI content item,
                                  and the label's own rendering). Redirects stderr to
                                  ~/Library/Logs/Pacer/Pacer.err.log so Log.write output
                                  survives non-terminal launches. Posts a "Pacer paused"
                                  banner from applicationShouldTerminate. Container open
                                  failure surfaces an NSAlert pointing at the store / logs
                                  rather than a silent fatalError crash.
    AppBackgroundService.swift  — In-process background data collector. Constructs and
                                  runs ScanCoordinator (FSEvents JSONL scan + OAuth polling
                                  + SwiftData persistence) inside the app process.
                                  start() is idempotent; stop() is awaited from
                                  applicationShouldTerminate so saves flush before exit.

    StoreLoader.swift           — `.opening/.ready/.failed` for the store; ordinary launches open it
                                  synchronously in `init`; the first launch after a schema change
                                  migrates it off main (`PacerStore.prepareStore`, #376) and store
                                  users wait for `.ready`.
    CrashRelauncher.swift       — starts `PacerRelauncher` at launch and tells it `quit` on every
                                  deliberate exit; it relaunches Pacer after a crash or kill (#412,
                                  "Relaunch after a crash").
  Settings/
    PacerSettings.swift         — App Group UserDefaults wrapper + enum types for menu bar
                                  style/icon and notification thresholds. Single source of
                                  truth for prefs across all targets.

  Notifications/
    NotificationCoordinator.swift — UNUserNotificationCenter wrapper. Posts banners on
                                    each rate-limit threshold crossing the user has
                                    configured (50/75/90 etc., per window) and on the
                                    daily-cost ceiling. Cycle dedup keys include the
                                    threshold value so each threshold can fire once per
                                    cycle without re-firing.
    NotificationsHost.swift     — invisible View under ContentView that holds @Query
                                  subscriptions and dispatches to the coordinator on
                                  upward crossings. Seeds lastSeen* on appear.

  Export/
    CSVExporter.swift           — three flavors (daily totals / daily by model / project
                                  totals). RFC 4180 escape, NSSavePanel, NSAlert on error.

  Views/
    StoreOpeningView.swift      — `DashboardRoot` (dashboard content + container/engines once ready)
                                  and the "Updating your data…" placeholder.
    DashboardView.swift         — header + WelcomeCard + Today + LiveActivity + PaceChart +
                                  DailyCost + PerModelToday.
    HistoryView.swift           — Lifetime + Heatmap + Monthly + TopDays. Sheet to DayDetail.
    ProjectsView.swift          — range picker + search + Top projects (donut card) over All
                                  projects (table card). Sheet to ProjectDetail.
    ModelsView.swift            — range picker + token-share donut + per-date stacked trend
                                  chart + full per-model table.
    SettingsView.swift          — Settings as a main-window tab — flat sectioned form with
                                  General, Menu Bar, Notifications, Cost, Storage. About
                                  lives in the application menu (CommandGroup
                                  .appInfo → orderFrontStandardAboutPanel) — native
                                  NSPanel rather than a Settings tab. Reachable via Cmd+5
                                  or Cmd+, (which posts `.pacerOpenSettings` and
                                  ContentView flips the tab).

    MenuBarContent.swift        — MenuBarLabel (SwiftUI view rendered into the
                                  NSStatusItem.button via NSHostingView, with tooltip,
                                  pulse animation on threshold crossings, palette-rendered
                                  SF Symbol band coloring) + MenuStatusContent (the
                                  dropdown — a block per account, a PacerFuelBar per
                                  window, one AccountCaption line, today's totals;
                                  `make render-live PAGES=menu` draws it off-screen).
                                  PacerAppDelegate hosts both; there is one menu,
                                  opened on click: the dropdown content as a custom-view
                                  item, then native Open Pacer / Settings / Quit items.
                                  No popover, no separate right-click menu.

    Components/
      CircularGauge.swift       — donut + percentage primitive used by PaceChart, MenuBar,
                                  widgets. Color from UsageBand.

    PaceChartCard.swift, TodaySummaryCard.swift, DailyCostChartCard.swift,
    PerModelTodayCard.swift, LiveActivityCard.swift, TodayTimelineCard.swift,
    HeatmapCard.swift, DayDetailView.swift, ProjectDetailView.swift,
    WelcomeCard.swift  — dashboard cards.
```

`Widgets/` holds three real widgets (TodayCost / PaceGauges / DailyChart) bundled by
`PacerWidgetsBundle.swift`. Each widget has its own `TimelineProvider` that reads the
shared SwiftData container directly — no IPC.

## macOS versions, SDKs, and appearance

Pacer supports **macOS 15.0 and up**. That is the deployment target in
`project.yml`, it does not move, and one binary serves every supported
release — the macOS 27 SDK's own floor is 13.1, so building against a new SDK
never drops an old OS.

**The SDK you build with decides the app's appearance; the OS it runs on does
not.** macOS applies Liquid Glass only to binaries linked against the macOS 26
SDK or later, so a build made with Xcode 16 keeps the older look even on
macOS 27. This is the usual linked-on-or-after gate. Pacer has built against
the current SDK since #133: `release.yml` and the screenshots workflow run on
`macos-26` runners (0.9.1: Xcode 26.6, `macosx26.5`), so a released Pacer has
Liquid Glass on macOS 26 and later and the older look on macOS 15. CI
compiles on both `macos-15` and `macos-26`.

Consequences worth knowing before you touch a build setting:

- **A local build may link a newer SDK than releases do.** With Xcode 27
  installed, `make install` links the 27 SDK while releases link 26.x, so
  "looks right on my machine" does not quite imply "looks right for users".
  Compare `defaults read /Applications/Pacer.app/Contents/Info.plist
  DTSDKName` with a release's before trusting a visual review.
- **There is no opt-out once you build with the 27 SDK.**
  `UIDesignRequiresCompatibility` is ignored from that SDK on (Pacer does not
  set it). Staying on the older appearance means building with an older
  Xcode, not setting a key.
- **`docs/screenshots/` ships in the README**, so it is generated by the
  screenshots workflow on the same `macos-26` image releases use, never from a
  local build with a different SDK.

### macOS 26+ behaviour changes already hit

Both were invisible to review and to CI, and both were found by rendering the
same scenes on each SDK and diffing:

- **`URL` directory-ness is now decided by the filesystem.**
  `contentsOfDirectory(at:)` and even `standardizedFileURL` may return a
  directory URL *with* a trailing slash where macOS 15 returned it without.
  `path` is unchanged, but `URL ==` compares `absoluteString`, so the same
  directory can compare unequal depending only on how the URL was built. Never
  compare or key on a bare directory `URL` — use `URL.canonicalPathURL`.
- **`AxisMarks(values:)` is not honoured on a categorical (band) axis.** Every
  band gets a mark, so a 90-day trend renders 90 overlapping labels. Decide in
  the label content instead — `PacerDateAxis.labelIfMarked(_:)`. Continuous
  (e.g. `Int` hour) axes still honour `values:`.

## Project layout & build

- `project.yml` is the source of truth — `Pacer.xcodeproj` is generated
  by XcodeGen and gitignored. Run `xcodegen generate` after edits.
- Targets:
    - `App/` → `Pacer.app` (SwiftUI app, embeds widgets, hosts the
      in-process scan + OAuth poller via `AppBackgroundService`)
    - `Widgets/` → `PacerWidgets.appex` (widget extension)
    - `PacerCore/` → local Swift package (models, parsers, store,
      `LoginItemController` wrapping `SMAppService.mainApp`)
    - `Relauncher/` → `Contents/Helpers/PacerRelauncher`, the crash
      relauncher (a tool; its logic is `PacerRelaunch` in PacerCore)
- `core/` → `Contents/MacOS/pacerd`, the Rust engine, which cargo builds and
  Xcode only copies: `make vendor` (so every build target) runs
  `bin/build-pacerd.sh`, for this Mac only; a release builds it for both kinds.
  `Engine/` has its entitlements and the file by which macOS runs it at login
  (`BackgroundAgent` in PacerCore; what it was measured to do is in
  `docs/research/macos-background-agent.md`).
- `bin/sign-app.sh` signs the bundle, for `make install` and for releases.
  `bin/sign-app.sh <Pacer.app> -` does it for nobody, to check the seal.
- Each non-package target has its own `.entitlements` file declaring the
  shared App Group `YZXWMJ5VBY.com.ericandrechek.pacer`. The App Group
  lets the app and widgets share a single SwiftData container at
  `~/Library/Group Containers/YZXWMJ5VBY.com.ericandrechek.pacer/pacer.sqlite`.
- Local PacerCore tests: `make test` (all), `make test-changed` (what a change reaches).
- Full build verification (no-sign): `xcodebuild ... CODE_SIGN_IDENTITY="" CODE_SIGNING_REQUIRED=NO CODE_SIGNING_ALLOWED=NO build`
  (see README for the full invocation).
- Local dev runs through Xcode with the user's own team selected.

## The Rust core (`core/`)

Pacer is moving onto a Rust core, in stages: `docs/core-design.md` (the items
marked [decided] are the owner's), tracked in #682. The Mac app's own move is in
`docs/mac-app-design.md`. `core/README.md` has the
layout, the commands and the rules; `core/docs/record-format.md` the format
facts are stored and exported in. Before changing anything there, know that:

- **The app does not use it yet,** so a change there needs no `make test` and
  no macOS CI: `ci.yml` ignores it and `core.yml` runs it on Linux, on drafts
  too, and once on a Mac when it is on `main`. The exception is `core/testdata`, the cases the Swift tests read as well.
- **The correctness rules above hold in both.** When you fix one of them
  (which copy of a message wins, reset-time jitter, cache tiers) on one side,
  check the other, until the Mac moves onto the core.
- **Walls are checked, not agreed on.** Which crate may use which is a table in
  `core/xtask/src/edges.rs`; `cargo xtask check` fails on an edge it does not
  allow, and on one provider's window names outside `source-claude`.
- **Stored facts cannot be repaired later.** A change to a key, to which copy
  wins, or to what a field in `pacer-domain` means is a change to the design,
  however green the tests. Adding an optional field is fine.

## Team IDs and signing

Pacer ships from `YZXWMJ5VBY` (Eric Andrechek's Apple Developer team). The
Developer ID Application cert under that team signs every release build;
the same Team ID prefixes the App Group identifier
(`YZXWMJ5VBY.com.ericandrechek.pacer`) so the macOS Sequoia App
Management prompt stays quiet (see `docs/research/tcc-app-management.md`).

If you're building Pacer from source under a different Apple Developer
account, you'll need to replace `YZXWMJ5VBY` in `project.yml`,
`App/Pacer.entitlements`, `Widgets/PacerWidgets.entitlements`, and
`bin/dev-install.sh`'s `SIGN_IDENTITY` with your own Team ID, and
re-create the App Group + Developer ID Application cert in App Store
Connect. `xcodebuild` resolves provisioning through Xcode's
`-allowProvisioningUpdates` flag, which the install scripts pass.

## Build, test, and verification commands

Fast inner loop while iterating on PacerCore (see "What to run for a change",
below):
```sh
make test-changed                 # the suites your change reaches, plus a smoke set
make test FILTER='CSVFieldTests'  # one suite you are iterating on
make test                         # everything
```

Verification build (regenerates Xcode project, unsigned compile-only):
```sh
make verify-changed               # make verify, unless nothing the build reads changed
make verify
```

Full signed install — the user's daily-driver path. Use this whenever
you've made changes the user will want to actually run:
```sh
make install
```

`make install` is idempotent: it stops the crash relauncher and quits
the running Pacer.app GUI (so the in-memory binary releases the bundle,
and nothing relaunches the old one mid-install), regenerates the Xcode
project from `project.yml`, builds with signing, notarizes via
`xcrun notarytool`, staples the ticket, replaces
`/Applications/Pacer.app`, boots out any leftover legacy daemon
LaunchAgent (from before the single-binary refactor), and re-opens
Pacer.app if it was running before — so the user lands back on the
new binary without a manual quit/reopen. `make reinstall` preserves
GUI state across the uninstall→install boundary the same way.

Pacer is a single-binary agent: there is no separate daemon binary
or LaunchAgent. Data collection runs inside the app process via
`AppBackgroundService` and starts from
`PacerAppDelegate.applicationDidFinishLaunching`. To run at login,
the user toggles "Open at Login" in Settings → General, which
registers via `SMAppService.mainApp`. The one other process a run
has is `PacerRelauncher`, which collects nothing and only brings
Pacer back after a crash ("Relaunch after a crash", below).

`make help` lists every target. The ones you'll reach for most often:

| Target | When to use |
| --- | --- |
| `make install` | After code changes that should reach the user. |
| `make logs-tail` | First check when something feels off — last 100 app log lines. |
| `make status` | Full diagnostic snapshot (app present, app PID, store size, recent logs). |
| `make reinstall` | When something feels wedged (uninstall + install). |
| `make verify` | "Does every target compile": no signing, no install. `make verify-changed` skips it when only docs, tests or the site changed. |
| `make test` | PacerCore Swift Testing run, all of it. `make test-changed` runs what a change reaches; `make test FILTER=…` one suite. |

**Tests leave nothing on the machine.** Every test process (all three
`PacerCore/Tests` targets, however it is run) gets a private temp root,
`<user temp>/pacer-tests-<pid>-XXXXXX`, made by a C constructor in
`PacerTestSandboxC` before any Swift runs and removed at exit; the next test
process sweeps roots whose process died (`kill -9`, crash) or that are over a
day old. Tests ask `TestSandbox.root` / `TestSandbox.path` for a scratch
location. macOS ignores `$TMPDIR` in `FileManager.temporaryDirectory` and
`NSTemporaryDirectory()`, so using either writes to the shared temp dir and
leaves it there (thousands of dirs and stores before this); likewise
`UserDefaults(suiteName:)` (`TestDefaults` puts its plists in the root).
`TestSandboxLintTests` and `TestDefaultsLintTests` fail on those, and on
Library, Caches and App Group paths. `make test` and `make test-ingest-parity`
also run `bin/test-leak-guard.sh`, which compares the temp dir and
`~/Library/Preferences` before and after and fails naming anything new. A
throwaway package that reuses test files adds the `PacerTestSandbox` product.

Logs at `~/Library/Logs/Pacer/Pacer.err.log` — read this directly
when debugging. PacerCore.Log writes to stderr; the AppDelegate
`freopen`s stderr to that file early in init so log lines survive
non-terminal launches (Finder, SMAppService at-login). SwiftData store
at `~/Library/Group Containers/YZXWMJ5VBY.com.ericandrechek.pacer/pacer.sqlite`.
Both survive `make uninstall`; only `make clean-data` removes them
(and it prompts).

### Building on a shared Mac

The owner works on this Mac while agents build (agent builds once took its load
average to 132, #532). What the Makefile does about it (`bin/build-env.sh`):

- **Priority.** `make test`, `verify`, `app`, `test-ingest-parity`,
  `ingest-harness` and `upgrade-matrix` run under `taskpolicy -c utility`: the
  scheduler serves his apps (default QoS and up) first, and a build gets the
  cores they leave. Not `taskpolicy -b`: background QoS confines a process to
  the 4 efficiency cores of his 14, so every agent's build queued for the same
  four slow cores while the ten fast ones idled, and one `make verify` took 26
  minutes (#533's first cut). While the 1-minute load average is above the core
  count, `-j`/`-jobs` drop to half the cores. `PACER_FOREGROUND=1 make …` turns
  both off; `PACER_BUILD_QOS=background` brings back `-b`. CI (`CI` set) and
  `make install` are unaffected. A bare `swift build`/`swift test` is not
  wrapped: use `make test FILTER=…`, or prefix it with `taskpolicy -c utility`.
- **A slot lock for heavy steps** (#532). Utility QoS did not stop two agents'
  fresh-worktree builds and a DuckDB ingest of a 2.7 GB copy from starving his
  running Pacer for 245 s, so `test`, `verify`, `app`, `test-ingest-parity`,
  `ingest-harness` and `upgrade-matrix` also take one of `PACER_HEAVY_SLOTS`
  slots (default 2) across every worktree (`bin/heavy-slot.py`, lock files in
  `~/Library/Caches/Pacer-dev-builds/slots`). A step that finds them taken says
  who holds them and waits (on the terminal, `/dev/tty`, so a grep or log redirect
  in the recipe cannot hide it; stderr when there is none); the lock is held by
  the wrapper, not inherited by the step, so a leftover background child cannot
  keep a slot, and the kernel frees it when the wrapper dies.
  `PACER_HEAVY_SLOTS=0`, `PACER_FOREGROUND=1` and CI skip it; `make install`
  never uses it. `make test-heavy-slots` is its self-test.
- **No index store** in `make verify`: a CLI build only writes it (about a
  tenth of the compile time, and hundreds of megabytes of small files).
- **A compilation cache for worktrees built once.** `PACER_BUILD_CACHE=1 make
  verify` turns on Xcode's compilation cache with one store for every worktree
  (`~/Library/Caches/Pacer-dev-builds`, at most about 10 GB) and, on Xcode 27, maps
  the worktree's own path out of the keys, so a fresh worktree replays what any
  other compiled: 10.8 s instead of 35.6 s on an 8-core Mac. Use it to verify a
  PR review or a batch's integration worktree. Not where you edit: with the
  cache on, a new edit recompiles its whole module (a one-line PacerCore change
  took 16 s instead of 7.7 s, an App change 10 s instead of 5.1 s). A key is a
  hash of every input's contents, so a hit is never stale, and diagnostics name
  the real files; a cached build's binaries name their sources `/^worktree/…` in
  trap messages and debug info, so don't debug or ship one (`make app` and
  `make install` never use the cache). Xcode 26 reuses only within a worktree:
  its compiler crashes with the mapping.
- **Packages cloned, not downloaded.** A worktree's first `make verify` clones a
  resolved `Build/SourcePackages` and `Package.resolved` from another worktree,
  main first (`bin/dev-seed-packages.sh`): an APFS clone, no extra disk, where
  resolving downloaded 3.7 GB again.
- **Warm builder slots** (`bin/dev-slot.sh`, #605). A fresh worktree's first
  `make test-changed` compiles all of PacerCore (about 6 CPU-minutes). A slot is
  one of a few persistent worktrees (`.worktrees/slot-1…N`, `PACER_DEV_SLOTS`,
  default 3) that keep `PacerCore/.build` and `Build/` between tasks.
  `cd "$(bin/dev-slot.sh acquire <branch> [--base <ref>])"` locks a free,
  clean slot for the task, switches it to the branch and removes stray
  untracked files (never ignored build products); the first build recompiles
  only what differs. After pushing, `bin/dev-slot.sh release` detaches it at
  `origin/main` and frees it (it refuses unpushed or dirty work; `--force-keep`
  frees the lock and leaves the branch). `list` shows holders; `warm [n]` builds
  an empty slot once under the heavy-step lock. A lock older than 24 h, or whose
  branch is gone, is reclaimed with a message. A fresh `wt` worktree is still
  right for a PR review (`wt switch pr:N`) and for a task that must sit beside a
  long-running one. `make test-dev-slots` is the self-test.
- **SourceKit-LSP.** `.sourcekit-lsp/config.json` caps its background indexing
  at a quarter of the cores; it cannot exclude `.worktrees/`, so open one
  worktree per editor window, not the main checkout over all of them.

`swift test` (SwiftPM) has no such cache: a fresh worktree's first test build
compiles PacerCore and its tests from scratch (a cloned `PacerCore/.build` is
keyed by the old paths, so it saves nothing).

### What to run for a change

| You changed | Run while you work |
| --- | --- |
| PacerCore tests only | `make test-changed`; `make test FILTER='<Suite>'` for the suite you are iterating on |
| PacerCore sources | that, and `make verify-changed`: the app compiles PacerCore too, and recompiles only what a changed PacerCore interface touches |
| App, Widgets, CLI, Relauncher, Engine, `project.yml` | `make verify-changed` |
| docs, research, the site, CI config | nothing to build; both targets say so |

Plus `make lint-hangs` for any Swift change; it also catches the shapes Xcode 16's type checker times out on or rejects in CI but newer compilers accept (`bin/lint-xcode16-shapes.py`, #580: long `UInt8(ascii:)` chains, big `??`/interpolation literals in untyped closures, long `withUTF8` closures, `(range).map` with a many-argument call; and one it rejects outright, whole-number arithmetic in an array literal beside `==`, which it makes `[Int]`). `make test-changed` runs the suites
the change reaches (by the names its files declare, one level of users further,
and tests that read changed repo files by path) plus a smoke set, and runs
everything when it is unsure (`bin/dev-changed.py`). It is a heuristic for the
inner loop, never the gate. `make verify-changed` builds every target whenever
anything the build reads changed: in a worktree that has built once, Xcode's own
incremental build already recompiles only what the change touches (the app
recompiles only if PacerCore's interface changed), so per-target guessing would
save little and could miss a break.

What stays full: **one** `make test` + `make verify` (+ `make test-ingest-parity`
when ingest changed) per batch, run by whoever assembles it on a quiet machine,
never two full runs at once; and CI, which runs everything on both runners. A
builder in a parallel batch never runs the full `make test`.

### When `make install` is wrong

- **Pure PacerCore work** (parser, persister, calculator) — `make test`
  is faster feedback. Only run `make install` when you're done.
- **UI-only work in `App/Views/`** — `make verify` confirms it
  compiles; the user will see the change next time they run
  `make install` (which you should run before claiming the change is
  done, since the App Group entitlement matters).

### Run-at-login

Pacer registers the *app itself* for login-launch via `SMAppService.mainApp`
(see `PacerCore/LoginItem/LoginItemController.swift`). The user
toggles this in Settings → General → "Open Pacer at Login". Pacer
never auto-registers; the toggle is the only path. First-time
registration prompts the user to approve in System Settings → Login
Items & Extensions.

There is intentionally no separate daemon binary or LaunchAgent.
Data collection runs inside the app process; if the user wants
collection while logged in but not actively using Pacer, they keep
"Open at Login" on and let the LSUIElement-hidden agent run. The
agent stays alive after the last window closes (see
`applicationShouldTerminateAfterLastWindowClosed` returning false).

`bin/dev-install.sh` boots out any leftover legacy daemon LaunchAgent
(`com.ericandrechek.pacer.daemon.dev` or `com.ericandrechek.pacer.daemon`)
and removes the old plist on every install — the migration is
automatic for users coming from the prior daemon-based architecture.

### Relaunch after a crash (#412)

The login item starts Pacer once; nothing restarted it after a crash, and on
2026-11-12 one left it down for 15 hours (no usage recorded, every `pacer`
gate stale, and SentryCrash only reports at the next launch). Now every
normal launch starts `Contents/Helpers/PacerRelauncher` as a child in its own
session (`CrashRelauncher` in the app, `PacerRelaunch` in PacerCore). Its
stdin is a pipe whose only write end Pacer holds, and the kernel closes that
end when Pacer's process ends, however it ends, so the relauncher reads
end-of-file:

- after `quit`, which Pacer writes first thing in `applicationShouldTerminate`
  (Quit, ⌘Q, logout, shutdown, Sparkle, any AppleScript quit), on SIGTERM
  (`kill`, `killall Pacer`; handled off the main thread, so a hung Pacer
  still goes), before the fatal store alert's `exit(1)`, and when Sparkle
  says it will relaunch, the relauncher just exits;
- otherwise (a crash, or a SIGKILL from a watchdog, the memory killer or
  Force Quit) it relaunches Pacer with `open -n -g` after 10 s, then 30 s,
  then 2 min (`RelaunchPolicy`). A fourth unexpected exit within 30 minutes
  leaves Pacer closed: `[Relauncher] … not relaunching` in the log, and
  `crash_relaunch.gave_up` in telemetry. Opening Pacer by hand starts over.

**Why this and not the old daemon or a LaunchAgent.** It collects nothing,
registers nothing, and ends with the run it watches (or right after the
relaunch it makes). A launchd
`KeepAlive` agent (`SMAppService.agent`) only restarts what launchd started,
and Pacer is started by Finder, the login item, Sparkle and `open`; it would
also show "Background Items Added", put a switch in System Settings, and
(`SuccessfulExit` implies `RunAtLoad`) start Pacer at every login whatever
"Open at Login" says. The relauncher covers every way Pacer starts, whether
or not "Open at Login" is on, with no prompt.

- **`kill -9` brings Pacer back; a plain `kill` does not.** SIGKILL looks like
  any other crash. `bin/dev-quit-app.sh` (so `make install`, `make uninstall`,
  `make record`) stops the relauncher first, because its fallback, once a
  quit has had 60 s to finish, is a SIGKILL; anything else that must
  force-kill Pacer runs `pkill -x PacerRelauncher` first.
- **A quit ends the process 5 s after Pacer answers it** (`QuitExitGuard`,
  #475), if AppKit has not by then, and 90 s after it began if Pacer's own
  shutdown has not answered at all (not counting a store migration the quit
  waits for). From the quit on, no view refreshes (`TerminationGate`), and
  the scan's stop waits up to 20 s for its pass in flight.
- Not armed under a debugger (Xcode's Stop is a SIGKILL) or when started from
  a terminal. `defaults write com.ericandrechek.pacer crashRelaunch.disabled
  -bool YES` turns it off from the next launch.
- The real-session check is `bin/dev-crash-relaunch-check.sh`. It quits and
  kills the owner's Pacer, so it runs only with his go-ahead; bare, it prints
  its plan.
- **A relaunch is not stopped by a diagnostic run** (#570). The single-instance gate
  is the instance lock (`InstanceLock`), which the kernel releases when Pacer
  ends however it ends, and which the renders and probes never take. It used
  to exit on finding any process of the bundle, so a crash during a `make
  render-live` stayed down until the render ended. (The archive and account
  modes do take it, but they run only with Pacer closed.) The lock's
  descriptor is close-on-exec: the relauncher outlives Pacer and must not
  hold it for the Pacer it starts.

### Why we do not use the Xcode project's signing flags from CLI directly

`project.yml` sets `DEVELOPMENT_TEAM: YZXWMJ5VBY` (the Developer ID team
that ships releases) but a developer's local Apple Development cert may
live under a different cert team. `xcodebuild` resolves this through
Xcode's `-allowProvisioningUpdates` flag, which the install scripts
pass. Don't try to work around signing with `CODE_SIGN_IDENTITY=""` for
the install flow — that produces an unsigned bundle that macOS refuses
to launch and that can't access the App Group container.

### Real-run bugs the test suite cannot catch

These came up the first time the app actually ran from `/Applications`
under launchd / from-Finder; the test suite stayed green through all
of them. Mentioned here so future agents don't repeat them:

1. **FSEventStream needs `kFSEventStreamCreateFlagUseCFTypes`.** The
   callback's path data is a `char**` by default; treating it as an
   NSArray crashes inside fast-enumeration. Tests use `.manual`
   watcher mode so they never see this. The flag is set in
   `FSEventStreamWrapper.start`; don't remove it.
2. **`Bundle.module` requires the resource bundle next to the
   executable.** Xcode auto-copies `PacerCore_PacerCore.bundle` into
   `Pacer.app/Contents/Resources/` for the .app target. Tool/extension
   targets that link PacerCore (e.g., `PacerWidgets.appex`) need the
   bundle next to *their* binary too — Xcode handles widget extensions
   automatically, but if you add another non-app target that links
   PacerCore, copy the bundle yourself or `Bundle.module` will
   fatalError on first pricing access.
3. **A scan loop that re-reads the active JSONL on every FSEvent will
   peg CPU and silently fail to write new data.** Without per-file
   byte-offset cursors (`JSONLFileCursor`), every line Claude Code
   writes triggered a ~10s rescan that re-parsed hundreds of existing
   lines and re-loaded every TokenSample dedup key. Tests scan static
   fixtures once each, so they never see the loop. The fix is in
   `JSONLScanner` (chunked reads from a saved offset) plus a hoisted
   long-lived `SamplePersister` in `ScanCoordinator`. Don't reintroduce
   per-cycle persister construction or whole-file re-reads.
4. **Unbounded `@Query` results murder the in-process scan loop.**
   With data collection in the app process, every SwiftData save
   fires @Query refreshes on the same MainActor that the scan loop
   runs on. A 40k-row materialization on each save turned a 200ms
   scan into a 6-minute one. Always set `fetchLimit` (or a tight
   predicate) on `@Query<TokenSample>` reads — `WelcomeCard`,
   `DashboardHeader`, and `LiveActivityCard` use a static
   `FetchDescriptor` with `fetchLimit` set; follow that pattern for
   any new card that just needs a recent sample or "is the table
   non-empty" probe.

   For views that legitimately need to *aggregate* across many
   TokenSamples (Projects, ProjectDetail, History, Today's hour
   timeline, Live activity burn rate), don't iterate raw samples in
   body — even off-main-thread iteration of 30k rows is hundreds of
   ms of wall-clock latency on every scan tick. The pattern is:
   precompute a view-ready rollup table, maintained by the in-process
   scan's recomputer in the write path, keyed by the dimension the
   view groups on. We have four:
   `DailyAggregate` (date × model) — backs Today / DailyCost /
   History / Models; `HourlyAggregate` (date × hour × model) —
   backs `TodayTimelineCard` (24-bar hour-of-day chart) and
   `LiveActivityCard` (last-hour burn rate);
   `ProjectDailyAggregate` (project × date) — backs Projects /
   ProjectDetail's summary, daily series, models donut, and
   DayDetailView's per-project breakdown; and `SessionInfo` (per
   session) — backs ProjectDetail's sessions list. Add another
   `@Model` + recomputer if a future view needs a new grouping.
   Views then just `@Query` the small precomputed table and group
   in the body — sub-10ms over hundreds of rows. Don't add a
   `RollupWorker`-style background actor on top of a precomputed
   table; the actor was a transitional half-measure, removed once
   every view had its own rollup.

   Recomputers are wired into `ScanCoordinator.runScanCycle` in this
   order: `AggregateRecomputer` → `HourlyAggregateRecomputer` →
   `ProjectAggregateRecomputer` → `SessionInfoRecomputer`, all
   reading the same `dirty*` sets the `SamplePersister` collected
   during inserts. None of them call `context.save()` themselves on
   the per-pair (main-context) path; the cycle's terminal save in
   `ScanCoordinator` commits everything (cursors + meta + every
   recomputer's changes) in one shot. That collapses steady-state
   cycles to 1-2 saves/cycle, which halves the `@Query` re-fire
   fan-out on every scan tick.

   Each recomputer has a per-pair main-thread path (used for
   incremental scans, ≤64 dirty entries) and a bulk
   `@ModelActor`-backed background path (used for backfill,
   thousands of dirty entries). The bulk path owns its own
   `ModelContext` on a non-MainActor actor, fetches everything
   once, groups in memory, upserts, then saves through that
   context — SwiftData fans the committed changes out to the
   MainActor `@Query` subscribers automatically. The bulk path
   commits the main context first so its own fetches see any
   in-flight inserts; that's a one-extra-save cost on first
   install and zero in steady state. Bulk paths also `await
   Task.yield()` every 32 pairs/ids as a small extra responsiveness
   hedge.

   The `consumeMissing*` recovery paths on `SamplePersister` are
   the bootstrap for newly-added rollup tables: on first scan after
   a schema bump, every existing TokenSample's (date, model) /
   (date, hour, model) / (project, date) / sessionId is folded into
   the dirty set and the recomputer rebuilds the table. One-shot;
   subsequent cycles see no gaps. When adding a new rollup, wire a
   matching `consumeMissing*` + `addDirty*` pair so users upgrading
   from a build without the table get a one-cycle bootstrap.

   See the **Performance — invariants and patterns** section below
   for the full set of read-path rules the rollup tables are just
   one piece of (query scoping, fetchLimit, indexes, body work,
   widget container reuse).
5. **macOS Sequoia 15+ App Management prompt — RESOLVED 2026-05-07.**
   The fix was the App Group identifier format, not the architecture.
   Sequoia gates the legacy `group.<bundleid>` prefix; the modern
   `<TeamID>.<bundleid>` form is exempt. Pacer's old App Group was
   `group.com.ericandrechek.pacer`; renaming to
   `YZXWMJ5VBY.com.ericandrechek.pacer` (Team ID `YZXWMJ5VBY`) eliminated
   the prompt while keeping widgets and the App Group container.

   Confirming evidence: every non-prompting app on the user's machine
   (iTerm `H7V7XYVQ7D.iTerm`, Stats `RP2S87B72W.eu.exelban.Stats.widgets`,
   Raycast `SY64MV22J9.com.raycast.macos.shared`,
   OrbStack `HUAQ24HBR6.dev.orbstack`) uses the TeamID-prefix format.
   The prior "Service Policy" diagnosis was correct as a symptom but
   missed that the policy *is* keyed on the identifier prefix. The
   3-hour signing/notarization deep-dive in
   `docs/research/tcc-app-management.md` documents what was tried
   (everything except renaming the App Group itself).

   `bin/dev-install.sh` does a one-shot copy of `pacer.sqlite` (+ WAL/SHM)
   and the UserDefaults plist from the legacy container path to the
   new path between "quit old app" and "install new app", so existing
   dev installs upgrade transparently.

6. **`NSApp.terminate` from a main-queue block or a main-actor Task never
   finishes.** `applicationShouldTerminate` answers `.terminateLater` and
   replies from a main-actor Task. `terminate` then spins a nested run loop
   until the reply, and a run loop nested inside a main-queue block never
   services the main queue again; main-actor jobs are main-queue blocks, so
   the reply never comes. The first SIGTERM handler did this, and the
   on-machine relauncher check caught it (Pacer hung until the fallback
   ended it, with no shutdown). A quit Apple Event (Quit, AppleScript,
   Sparkle's installer via `NSRunningApplication.terminate`) and an AppKit
   action are outside any main-queue block, so they are fine; from anywhere
   else, call it in a `CFRunLoopPerformBlock` on the main run loop.
   `make lint-hangs` flags every `terminate` call (`terminate-call`) until
   it says which of those it is.

**Trust `swift build` and `swift test`, not SourceKit diagnostics.**
Real Swift 6 compile errors are flagged by the build. SourceKit's IDE
diagnostics frequently complain "Cannot find type X in scope" right
after writing new files — these are stale indexing artifacts and
resolve on the next build. Don't chase ghost errors.

## Swift 6 patterns proven during M1/M2

These caught us during the build; document so the next agent doesn't
relearn:

1. **`ISO8601DateFormatter` is not Sendable.** Apple documents
   `.date(from:)` as thread-safe, so using a static instance is fine —
   declare it `nonisolated(unsafe) private static let formatter = ...`
   to silence the strict-concurrency error. Don't allocate per call;
   the historical scan parses hundreds of thousands of timestamps.

2. **`FileManager.DirectoryEnumerator.makeIterator()` is unavailable
   from async contexts.** Drain to an array synchronously in a
   `nonisolated` helper before the async loop:
   ```swift
   while let next = enumerator.nextObject() as? URL { urls.append(next) }
   ```
   `for case let url as URL in enumerator` from an async function
   won't compile.

3. **`Dictionary(uniqueKeysWithValues:)` crashes on duplicate keys.**
   When deriving lookup tables from external data (LiteLLM has
   case-collisions like `together_ai/baai/bge-base-en-v1.5` appearing
   twice), use `Dictionary(_:uniquingKeysWith:)` or just don't
   pre-build the dict — at 2700 entries, a linear scan is fast enough.

4. **Per-entry decoding for messy JSON dictionaries.** LiteLLM's
   pricing JSON has a `sample_spec` doc entry where numeric fields are
   strings ("LEGACY parameter..."). A whole-dict `JSONDecoder.decode`
   would reject every model. Pattern: `JSONSerialization.jsonObject`
   for the top-level shape, then re-encode each value to `Data` and
   try-decode with `JSONDecoder` per entry, dropping failures
   silently. ccusage does the same.

5. **Closures passed to `@Sendable` async APIs can't mutate captured
   locals under strict concurrency.** Either accumulate in an actor or
   refactor the API to return values (or stream via `AsyncStream`).
   We may want to give `JSONLScanner` an `AsyncThrowingStream` API in
   addition to the callback form so consumers can iterate naturally.

## SwiftUI state and data flow — how updates actually happen

Read before adding any `@State`, binding, sheet, modal, cached value, reload
signal or `ModelContext` use. Sources and the evidence for each rule are in
`docs/research/swiftui-state-apple-guidance.md`.

**Why this section exists.** Clicking a project or a History day set the
page's `@State modalRoot`, and the detail appeared only when something
unrelated redrew the page. For months that was a second or two, because
scans and saves redrew most of the app constantly, so it read as "lag". When
the 2026-09 perf work removed the incidental redrawing it became 45 s. An
audit then found about twenty more places that only worked because something
else redrew them. **Anything that only updates because something else happens
to redraw is a bug, and removing redraw work is what exposes it.**

### The rule Apple documents: a view updates only on what its own `body` read

SwiftUI records a dependency when a view's `body` *executes a getter* — reads
the value. Declaring, holding or passing a value records nothing. Passing
`$x` down records nothing either. A write marks only recorded dependents
dirty. If nothing read the value, the write schedules nothing, and the new
value shows up the next time something unrelated re-runs that `body`.

- **State that must change what is on screen is read, by value, in its
  owner's `body`.** Don't rely on a read inside a `ViewModifier`'s body
  reached through a `Binding`. The first modal fix did exactly that, and the
  modal still took 43 s. Apple has filed bugs of this shape. The pattern that
  works is `.pacerModalNavigation(modalRoot, root: $modalRoot)`: the page
  reads the value and passes it in as a plain input, and the binding is only
  for writes.
- **A read belongs to whichever `body` executes it.** A read inside an
  escaping content closure that another view stores and calls later
  (`PageScaffold`'s content, `List` / `LazyVStack` rows, sheet and overlay
  content) makes *that* inner view depend on the value, not the page.
  History and Projects put their whole body inside `PageScaffold`'s closure.
- **A `ViewModifier` is not a safe place to be the only reader** of state
  its caller owns. Pass the value in.

### Every cached value needs an explicit trigger for every input

`@State cached…` refreshed only by `.onAppear` plus the scan-meta tick is
stale whenever an input changes without a scan: scope or account switch, cost
mode, range, day rollover, a poll for a non-active account. List every input
the cache derives from, and give each one an `.onChange` or a `.task(id:)`
key. `DailyCostChartCard` and `ProjectsView` show the scope case. An idle
machine is the test: switch scope with Claude Code quiet, and see whether
every card follows.

### Reload signals change on every write

A signal a view keys a reload on must change on *every* relevant write.
Increment a generation counter. A max timestamp misses rows older than the
newest (archive folds, restamps). Truncating it to whole seconds collapses
two writes in the same second. A notification posted only for the active
account misses the others. `RateLimitWriteSignal` is the rate-limit one; the
view must read it in `body`.

### The clock is an input too

Anything computed from `Date()` in `body` is only as fresh as the last redraw:
"3m ago", "resets in 2 hr", a "live" chip, the roll into "awaiting a new
cycle". On an idle machine that can be ten minutes (one poll), or never.
Give it a tick: `PacerMinuteTimeline { now in … }` around the text (the
shared minute schedule, held while every display sleeps or the screen is
locked; not a bare `TimelineView`, see below), a minute `@State` the body
reads, or a trigger
that fires when the user looks (the menu dropdown re-reads on every open).
Pass the tick's date into a child rather than having it call `Date()`, or an
unchanged child is skipped.

### What is drawn on a display takes the gated signals; the data path the raw ones

While **every** display is asleep, or the screen is locked, `ViewRefreshGate`
holds the refresh signals of everything that is only seen on a display and
delivers each once when someone can see again (#407, #428, #616). Those are the
only paused states: a hidden or unfocused window, another monitor, Sidecar, a
screen saver that has not locked all keep updating. Behind a locked screen or
the screen saver macOS also App-Naps Pacer within a minute, every thread at
priority 4, while the log still says `displays awake` and nothing of Pacer is
visible (#598). So the data path holds an activity that lifts the nap only
while it works (`DataPathActivity`: a scan cycle, a poll, an API request, a
snapshot build, a refit), and nothing drawn may take it; and what is drawn
waits for the unlock, because a napped main thread laying out a menu bar the
lock screen covered is what was left hanging (#616: four locked hangs of
2.3–9.4 s between stall lines ending `ran: status item layout`).

The lock holds only once loginwindow's notice (`com.apple.screenIsLocked`, or
the launch seed) and the window server's session (`ScreenLock.isLocked`)
agree; anything unclear is unlocked. A held lock is asked again at every
refresh offered and whenever Pacer or one of its windows turns visible, active
or key, and the menu opening (`someoneIsLooking()`) delivers outright, so a
lost unlock notice never leaves a view stale in front of someone. A display
waking behind the lock screen delivers nothing yet; the unlock delivers as a
wake does, once, before anything else on main. The screen saver alone does
not hold (`ViewRefreshGate.swift`'s header says why). The log names each step:
`[ViewWork] screen locked — holding view refreshes`, `[ViewWork] screen
unlocked — delivered 4 held signal(s): … · held 12m 5s`, and a stall behind
the lock says ` · views held (screen locked)`. Gated:

- **the dashboard window** (every tab, its sheets and its toolbar);
- **the menu bar's label and dropdown** (#428). A time profile of a sleeping
  Mac put more than half of the main thread's time in the status item laying
  itself out and rasterizing again for every menu bar
  (`NSStatusItem _updateReplicants`) after the label redrew on a poll or a
  live-meter publish, for a menu bar nobody could see. The wake (or the
  unlock) delivers before anything else runs on the main thread: the label's live estimates
  are copied then, and its readings re-read off the main thread in one
  detached read (about 3 ms on a warm store in `AsleepSurfacesTests`; slower
  if the store was paged out overnight or the cores are busy). Until it
  lands the label shows its
  pre-sleep readings, never a blank; estimates stand down an hour after
  their reading, so after a night that is what it shows for those
  milliseconds. The dropdown draws only while the menu is open, plus once
  as it closes (`MenuDropdownDrawing`, #505): its reads keep following the
  gated keys while it is closed, so it opens on current data and is
  measured from it, but a read landing or a wake delivering redraws
  nothing. A value it draws is read in its own `body` and handed to the
  drawn part, never read inside that part's closure, or it would redraw
  past the `.equatable()`. Opening the menu tells the gate someone is
  looking (`someoneIsLooking()`, which delivers anything a missed wake or
  unlock left held), and every opening re-reads both its halves. Their keys are built by
  `MenuBarLabelFeed.UsageKey.current`, `MenuBarLabelFeed.LimitsKey.current`
  and `MenuDropdownFeed.LimitsKey.current`, so neither drifts back to a raw
  generation;
- **widget reload requests** (`WidgetReloadDeferral`): only the "draw again"
  waits, never the store the widget extension reads, and a quit sends what
  was held (`ViewRefreshGate.deliveredAtQuit`);
- **the clocks every age and countdown is drawn on**: `PacerMinuteTimeline`
  and `PacerFifteenSecondTimeline` (`PacerViewClock`), which on wake move once
  to the wake time. Every value they publish is `PacerClock.now` as read at
  the tick, never a computed instant, so the screenshots' pinned clock (#154)
  draws nothing new. The app has no bare `TimelineView`: one runs on
  SwiftUI's clock and cannot be held.

They key on `ViewRefreshGate.shared.scanCycles` / `.engineRecomputes`,
`RateLimitWriteSignal.dashboardGeneration`, `LiveMeterBoard.dashboardValues`
(`dashboardReadout`), `SampleWriteSignal.dashboardGeneration`,
`AccountList.dashboardGeneration`, `AccountTotalsStatus.dashboardTotals` and
`TokenPoolStatus.dashboard` (#505: the poller republishes the pool on every
poll, which redrew the pace card's "auth paused" line all night; the
`dashboard…` names predate the menu bar joining), and a clock loop puts
`await ViewRefreshGate.shared.untilAwake()` (which waits out a lock too)
after its sleep. Alerts, the live meter's own rebuilds, the API/CLI snapshot,
the widget extension's store and anything else in the data path use the raw
notification, `generation` and `values`, which never wait: agents gate on that
snapshot overnight, and behind a locked screen. A raw signal in a view is
never wrong, only wasted work while asleep or locked; a gated one in the data
path would be a stale alert or answer.

A `[MainThread] stalled` line ends ` · ran: …` with what Pacer marked starting
main-thread work in that stretch (`MainThreadTrail`): mark a new entry point
that can start main-thread work, with a `StaticString`, so the next night's
log names it.

**`displays awake` on a hang line is not "someone was looking"** (#598). The
lock screen and the screen saver cover every window while the displays stay
lit. About a minute later macOS App-Naps Pacer, every thread at priority 4,
and on a loaded Mac the whole process then starves, the data path with it:
all 19 "awake" hangs of 10 s or more first studied were that, none in front
of anyone. So the `[Hang]` lines, and a stall line of 2 s or more, also say
`nap`, the main thread's priority and ceiling, what of Pacer was `visible`
and whether the `screen` was `locked` (`SchedulingSnapshot`,
`HangSchedulingTally`, `AppPresence`, `ScreenLock`): read those before
deciding a hang was seen. `docs/perf-tuning.md`, "Starved while the screen is
locked", has the evidence and how to read the lines. A hang nobody could feel
is not a Sentry error (`HangReportPolicy`): with every display asleep, or with
the screen locked and nothing of Pacer on screen (#616), it is counted
(`main_thread.hang_displays_asleep`, `main_thread.hang_unseen_locked`) and
only the log line and the `main_thread.hang_ms` metric keep it; anything
visible or unclear is sent.

**An observer of `UserDefaults.didChangeNotification` on the App Group store
reads off the main thread** (`CoalescedRead`, or `TelemetryController`'s own
toggle read). The notification fires on every write to the store, whatever
the key; a read back can be a synchronous `cfprefsd` round trip, which hung
the app once from the main thread (PACER-1S). Mark it `defaults change`
(#505).

**`@AppStorage` re-runs its view on every write to its store, not only to its
key.** The menu bar label read its four settings that way, and the telemetry
send budget wrote the App Group store every ten seconds or so while sending:
on a night asleep that was 62 label passes and 18 status-item layouts in the
stall log (#505). So:

- an always-mounted view (the menu bar label, the dropdown) never reads the App
  Group store with `@AppStorage`: it reads an observable that is assigned only
  when its values change (`MenuBarLabelSettings`). Its writer says so after
  writing (`MenuBarLabelSettings.settingsWritten()`), which reads the keys
  on the main thread from the store just written; the store's notification
  is only a fallback, read off main, because on macOS 15 a read on another
  thread could still find the old value after the write had returned;
- state nothing displays and only the app writes (the send budget's busy
  counts) goes in `PacerPreferences.privateStore`, which no view and no
  observer watches; state another process shares (the feedback count, with
  the CLI) stays in the App Group store and is written rarely.

**The gate cannot hold SwiftData.** A `@Query`, or a model object read in
`body`, re-runs its view on the main thread after every save that touches the
table, asleep or not (#428: a day with the displays off still logged 634 s of
asleep main-thread CPU, 95% of it right after a store save). The
Dashboard tab holds none: its rollup cards read off the main actor on
`DashboardRollupKey` (scope, day, `SampleWriteSignal.dashboardGeneration`),
showing the newest read for the current scope and day (`DashboardReadLedger`;
never drop a read just because a newer write arrived), and the pace card reads
its accounts on `AccountList.dashboardGeneration` in a child view, so a poll
re-runs that child and not the card. A view that bakes `pacerModelColor` into
rows it keeps rebuilds them on `PacerModelPaletteSignal`. A new
card on that tab does the same. Projects (#573) reads that way too, in one
read keyed on `ProjectsReadKey` (scope, range, day, writes, merges and
`CollectionsWriteSignal`, which every collection save bumps), keeping its rows
up while a new scope's or range's read is in flight; Models keys on
`DashboardRollupKey`. History (#577) reads the account rollups for all four
cards once, on `HistoryReadKey` (scope, window, day, writes), its chips on
`CollectionsWriteSignal` and a collection's rows on `CollectionHistoryReadKey`.
Settings' cards read on `SettingsReadKey`, which reads only the signals of the
parts a card draws (`AccountList.dashboardGeneration`,
`RateLimitWriteSignal.dashboardGeneration`, `AlertRulesWriteSignal`); a card
that writes a rule shows what `AlertRuleWrites` saved at once, and a read that
began before that save never lands over it. No tab holds a `@Query` now; the
detail sheets and the managers they open still do, and cost only while open.

### Long-lived hosts key on every input their `init` captures

The menu bar's views are built once and kept, so a `@Query` predicate built
in `init` keeps whatever it captured. `MenuBarKeyedContent` rebuilds the
dropdown on a scope switch, not at midnight (#519): a rebuild draws at once,
closed or not, and the day change drew the closed menu with every display
asleep. The day is a key read in `body` instead, and an engine answer asked
before midnight is dropped when it lands (`MenuDropdownEngineScope`). A
static read (`UsageScope.storedAccountId`, any `UserDefaults` value) is not
tracked by SwiftUI: read the observable.

### An async answer checks it is still wanted

Engine asks queue behind refits and fetches take seconds; neither is
cancelled by a scope switch. Capture the scope before the `await` and drop
the result if it has changed, or an old account's answer lands last and
stays. And a store that nothing displays (`PaceSeriesCache`) is not
`@Observable`: read from an `init`, it redrew the whole page on every write,
which showed nothing new and hid cards that were missing their own updates.

### Identity

- `if` / `else` / `switch` branches are distinct identities, including a
  branch around a modifier. Toggling resets `@State` below it and cancels
  in-flight interactions. Prefer changing a modifier's value
  (`.opacity(c ? 0.5 : 1)`) over branching the view.
- `.id(x)` tears the subtree down when `x` changes. Know what that closes:
  `ContentView`'s `.id(dayKey)` closes an open modal and clears the Projects
  search at midnight.
- No `AnyView` in `ForEach` / `List` rows. It forces every row to be built.
- `.equatable()`: `==` must cover every input that changes the output,
  or the view silently stops updating.

### Reference types, sheets, and mutation

- A plain (non-`@Observable`) class held in `@State` and mutated in place
  **never** updates the view. The only acceptable use is a render-time memo
  that nothing displays. `FirstRenderMemo` is one, and says so.
- Don't mutate state while `body` runs. Defer it to an action, `.task` or
  `.onChange`.
- **Sheets:** `.sheet(item:)` with one `Identifiable` request that carries
  every input. Not `isPresented` plus separate `@State` inputs, which the
  sheet closure captures stale.
- `@Observable` models and singletons that views read are `@MainActor`, and
  are only mutated on the main actor.

### SwiftData facts that shape the architecture

- **`@Query` re-fetches on every save of its context**, whatever changed.
  Apple DTS has confirmed it. That is why always-mounted surfaces (menu bar,
  toolbar, `NowStrip`, `NotificationsHost`) must not hold `@Query`s as
  change signals. Use `RateLimitWriteSignal` or the scan notification.
- **Nothing documents that a save in one `ModelContext` reaches another
  context's `@Query`.** Forum reports are inconsistent and OS-dependent.
  Don't rely on it: refresh explicitly from the notification the writer posts
  *after* its save.
- **`propertiesToFetch` may be a no-op.** Two independent SQL-level checks
  found SwiftData still selects every column. This is not yet verified in
  Pacer (run with `-com.apple.CoreData.SQLDebug 1` to check). Until then,
  the dependable levers are a tight predicate and `fetchLimit`.
- **Never await a `@ModelActor` from the main actor.** SwiftData's executor makes the caller wait on the context's queue: a busy engine holds the main thread until it is free (`ModelActorCallerBlockProbe`: a 1.8 s wait is a 1.8 s gap), and an idle one runs the call on main. Ask through `askEngine`.
- `ModelContext` is not `Sendable`. A `Task.detached` has no actor, so
  create its own `ModelContext(container)` inside and return Sendable values.
  A detached task is **not cancelled** with the task that spawned it.
  Coalesce, or check `Task.isCancelled` between batches.

### Proving an interaction fix

An off-screen harness is not proof for a missed-update bug. A self-test that
hosted the real `ContentView` off-screen opened the modal instantly **on the
broken build too**. What does prove it:

- the always-on `[Click]`, `[Navigation]` and `[Modal]` log lines (each
  click's delivery lag, whether its action ran, when the modal opened);
- an `xcrun xctrace record --template 'Time Profiler' --attach <pid>` trace
  across the repro, to see whether the main thread was busy or idle;
- the owner's repro.

Never call an interaction bug fixed on reasoning alone. That happened once
in this incident, and the fix did nothing.

## Performance — invariants and patterns

The view + widget read path hit several hard performance problems during
M1–M5 and they all converged on the same handful of patterns. Every new
view, widget, query, and rollup should follow them. Re-litigating any of
these wastes effort and risks regressing user-visible cost — search the
git log for "Views/Widgets: scope @Query" or "HourlyAggregate" or
"PacerStore + widgets" for the commits that established them.

### Never walk a whole table with `enumerate`; page it with `ModelWalk`

`ModelContext.enumerate(_:batchSize:)` looks like streaming but keeps the
walk's memory until it ends: on a 746k-row `TokenSample` table it held about
3.3 GB, and the freed heap stayed dirty afterwards (#337). Pacer then paged
itself out under system memory pressure and stalled its main thread for
minutes. Walk a whole table with `ModelWalk.forEach`: fresh-context pages of
25,000 rows, about 45 MB. A walk that writes most of the table uses
`ModelWalk.update` (each page saved in its own context; save the owning context
first). One that writes a handful of rows the cycle reads back through its own
instances finds them with `forEach` and writes them through that context (#338).
A new large transient allocation also needs a `MemoryHygiene.relieve` afterwards.
The hourly `[Memory]` log line is how a regression shows up.
A rebuild reads `TokenSample` through `RawSampleReader` (its own read-only SQLite connection, `Z_PK` order); the SwiftData walk is the fallback (#335).

**Never page with `fetchOffset`.** SQLite steps over every earlier row again for
each page: walking a 1,022,036-row copy in 41 offset pages read its 369 MB table
22 times over (8.6 GB, 505 s on a loaded Mac), against once (0.39 GB, 55 s)
paged by key (#394). `ModelWalk` pages by key: each page asks for the rows after
the last one it handed out (`persistentModelID > last`, which is `Z_PK > ?`).
Give it a descriptor with no `sortBy` for row-id order — what an unsorted fetch
returns — or use `forEach(_:orderedBy:)` for an indexed column's order (ties by
row id); a descriptor that brings its own sort is refused. Write any paged fetch
of your own the same way.

### Default to scoped fetches; nothing should fetch then filter

- **Always predicate-scope `@Query` and `FetchDescriptor`** to the rows
  the view actually renders. Don't fetch everything and filter in memory.
  Chart cards (`DailyCostChartCard`, `DailyChartWidget`,
  `MonthlyChartCard`) all used to do `fetch-all + .suffix(N)` and were
  materializing 700+ rows per scan tick for charts that show 30.
- **For runtime-variable ranges** (a card with a 7d / 30d / 90d / all
  picker), use the **Card+Content split with `.id(range)`** pattern.
  The outer Card owns the range `@AppStorage` and picker UI; the inner
  Content takes `range` as an init argument and configures the @Query
  predicate accordingly. `.id(range)` on the Content forces re-init
  when the user picks a new window — the only way to bind a runtime
  value into a property-initialized @Query. The tabs no longer hold one
  (they read off the main actor, keyed on the range: `ProjectsReadKey`,
  `HistoryReadKey`); the pattern is for a sheet that still does.
- **Probe queries get `fetchLimit = 1`.** "Is the table empty?" /
  "what's the latest sample?" checks must cap the fetch. Without it,
  every SwiftData save materializes the whole table just to answer the
  question — see `WelcomeCard`, `LiveActivityCard.latestSampleProbe`,
  `LiveSessionWidget`.
- **A per-item fetch is a bulk-path bug waiting to happen.** An indexed
  lookup per item is the right shape for the handful an incremental
  cycle touches and ruinous for the thousands a full scan does. Two
  places had it, both invisible until run against a real store: the
  dedup upgrade path fetched by `dedupKey` per row (98% CPU, >2 GB
  resident), and `saveCursors` fetched by path per cursor (1,701
  round-trips to avoid reading a 1,701-row table — 33.7 s of a 70 s
  scan). Both now switch to one fetch + a dictionary above a threshold.
  When you add a bulk path, ask what it costs at 100× the item count.
- **Don't re-read the same table once per worker.** All four rollup
  workers fetched the whole sample table into their own `ModelContext`.
  They can't share SwiftData objects (context-bound, separate actors),
  so they share `SampleSnapshot` — a `Sendable` value projection built
  at most once per cycle, lazily, so incremental cycles never
  materialize it.
- **Bound history queries by TIME, not row count.** A `fetchLimit` on a
  series a chart *draws* is a silent cap on how much of that series the
  user can see, and it moves whenever write cadence does. The scoped pace
  line was capped at 600 rows shared across every `limits[]` window; when
  polling went adaptive (~1/min, #120) that became ~3 hours of a 7-day
  cycle and the chart rendered as a stub. Use a cutoff predicate matching
  what's plotted, plus `propertiesToFetch` to keep it cheap; keep
  `fetchLimit` only as a burst backstop, set far above the real volume.
  Compute the cutoff per view init — a `static let` freezes at process
  start and widens the query by a day for every day the app stays open.

### Body work — cache derived values; never iterate raw rows in a view

- **Computed properties re-run on every body pass.** Hover state, sort
  changes, parent re-renders all trigger body re-fires. Anything more
  expensive than O(N=10) belongs in a `@State` cache refreshed when its
  data changes: on a window that can be left open, an off-main read keyed on
  the gated write signal (`DashboardRollupKey`, `ProjectsReadKey`; the
  scan-meta `@Query` re-fires on every save, asleep too, #573). Pattern in
  `TodayTimelineCard`, `ModelsView`, `ProjectsView`.
- **A view that draws from thousands of rows reduces them off the main actor
  once per data change and once per minute tick, and assigns the reduction in
  the same turn as its data (`PaceSeriesPrep`); the body only looks values up.**
- **Never iterate raw `TokenSample`s in a view body.** Always go
  through a rollup. The four rollups (`DailyAggregate`,
  `HourlyAggregate`, `ProjectDailyAggregate`, `SessionInfo`) cover
  every aggregation any production view needs. If you find yourself
  reaching for `@Query<TokenSample>` in a non-modal view, stop and
  ask whether a rollup can answer the question.
- **Cost fields on rollup tables are already mode-applied** by the
  recomputer. Don't call `effectiveCostUSD(mode:)` per row from a
  view body unless you're explicitly working with raw TokenSamples
  (Subprojects card is the one accepted exception — modal-only,
  predicate-bounded to one project).
- **Modal views that need raw samples** (`ProjectDetailView`'s
  Subprojects card) should use a manual `context.fetch` with
  `propertiesToFetch` slimmed to the columns the rollup actually
  reads, scoped tight via predicate, and gated on the relevant scan
  notification (`pacerScanCycleDidComplete` filtered to
  `samplesChanged`) — not @Query, which re-materializes the result
  set on every save.

### Footprint is not the whole memory cost
The forecast networks are memory maps: 2.6 GB can be resident at a 100 MB footprint, and is re-read once pressure evicts it. Check `file` and page-ins (`RealStoreMemoryProbe`, the `[Memory]` line). A slow refit names its cause (`WorkMeter`); don't infer it from free memory.

### Indexes — match every sort and predicate

- **Add `#Index` for any column used in a sort or predicate.** All
  rollup `@Model` types and `TokenSample` have indexes for the
  predicates they're actually queried with; `RateLimitSample` was
  unindexed for nearly a year before we caught that every "most recent
  sample" probe was a full-table scan. SwiftData lightweight
  migration handles index additions cleanly — no `VersionedSchema`
  needed.
- Compound indexes for compound predicates (`(date, model)` for the
  recomputer's per-pair upsert, `(sampledAt, window)` for the
  rate-limit window-filter sweep).

### Widget extension — share one ModelContainer

- **Readers never migrate:** `sharedModelContainer()` refuses a store needing migration.

- **Use `PacerStore.sharedModelContainer()`, not `makeModelContainer()`,
  from widget providers.** Container open is 50–200ms of SQLite open +
  schema validation; doing it per refresh is documented anti-pattern.
  The cached singleton is process-wide within the widget extension.
  The app process keeps using `makeModelContainer()` at startup because
  `PacerAppDelegate` owns container lifecycle explicitly.

### A new `@Model` sorts after every shipped one

Core Data numbers a store's entities (`Z_ENT`) in name order, and that
number is written into every row of every table and into every
persistent-history change. SwiftData's entity name is the class name, with no
way to set another. So a new model whose name sorts among the shipped ones
renumbers every entity after it, and its release's first launch rewrites those
tables and the history: 2.1 GB written in `prepareStore` on a real 1.4 GB
store, against 0.7 MB for the same change with the new model named to sort
last (#387). 0.8.0's `PriceRecord` (entity 18 of 30) did that to every Mac
that upgraded.

- **Name a new model `Z<NNN><Name>`** (`Z001LiveMeterOutcome`), plus `public typealias LiveMeterOutcome = Z001LiveMeterOutcome` so call sites keep the plain name (raw SQL names the table `ZZ<NNN><NAME>`, e.g. `ZZ001LIVEMETEROUTCOME`), with the next
  three-digit number after the highest in use, so it sorts after every shipped
  entity and after every earlier addition. `EntityNumberingTests` fails on any
  other new name and on any shipped entity whose number moved. When a release
  ships, add its new models to `EntityNumberingTests.shipped`.
- **Removing or renaming a shipped model renumbers too**, and removing,
  renaming or retyping an attribute makes Core Data copy the whole table.
  Adding an optional attribute or an `#Index` is cheap (`ALTER TABLE … ADD
  COLUMN`, `CREATE INDEX IF NOT EXISTS`). `docs/perf-tuning.md` has the
  numbers.
- **Measure a schema change before it ships:** `make ingest-harness
  STORE=<copy of a store from the last release> CLAUDE=<frozen tree>`. The
  `open` line is what every user's first launch of it writes.

### Adding a new rollup table

If a new view legitimately needs a grouping no existing rollup covers,
add a new rollup following the template. The full set of touchpoints:

1. **`@Model` type** in `PacerCore/Sources/PacerCore/Models/`, named `Z<NNN><Name>` (the section above) — `@Attribute(.unique)` PK string `"date|model|..."`, `#Index` for every column used in a predicate or sort, columns mirror the rollup's metric needs (tokens, totalCostUSD, sampleCount). Register in `PacerStore.makeModelContainer()`'s schema list.
2. **Dirty-set in `SamplePersister`** — `dirtyXBuckets: Set<...Triple>` populated by `insert(_:)`, also from `markEverySampleDirty()` (cost-recompute version bump), cleared in `clearDirtyPairs()`. Add `addDirtyXBuckets(_:)` for external folding.
3. **Recovery drain** — the bucket in `StoredBuckets` (filled by a dedup rebuild's walk and by the daily background read, #388), and `missingXBuckets: Set<...>` computed in `checkIntegrity(against:)` as `stored.x.subtracting(existingRollupXBuckets)`. `consumeMissingXBuckets()` returns and clears; the coordinator marks what it returns for a rebuild, never deletes on it (the samples may be older than the rollups). If the rollup holds sums, give `StoredBuckets` its per-bucket totals too and compare them in `checkIntegrity` (`consumeStaleBuckets`, #405): presence alone misses a row left short by a quit between a batch save and the rollup save.
4. **Recomputer** in `PacerCore/Sources/PacerCore/Persistence/` — `@MainActor` class with per-pair path, plus a sister `@ModelActor` worker for the bulk path above the 64-pair threshold. Cost mode + `PricingTable` threaded through both paths; per-entry cost summation, never sum-tokens-then-price: a request's price depends on its own timestamp (the rate in effect then) and its own prompt size (the tier), so a day's tokens have no single price (see the comment in `AggregateRecomputer`).
5. **Wire into `ScanCoordinator.runScanCycle`** — drain the missing set into the dirty set, log the recovery line, run the recomputer in the existing sequence, include its stats in `ScanReport` and `cycleDidWork`, add to `formatReport`.
6. **Tests** in `PacerCoreTests/` — single insert→dirty, clearDirty, recomputer single-bucket, multi-bucket, multi-model-within-bucket, upsert-on-second-pass, missing-bucket-bootstrap. Float-cost expects need an epsilon (`abs(actual - expected) < 1e-9`).
7. **Update the in-memory test container** in `PersistenceTests.swift` and `ScanCoordinatorTests.swift` so the new `@Model` registers.

### Anti-patterns that hide behind benign SwiftUI/SwiftData APIs

These all looked innocent in review and were caught only by `sample(1)`
on the live process. Mechanisms are subtle enough that grep won't catch
them — keep this list in mind on any new view/animation/save site.

1. **`.repeatForever(autoreverses:)` in views hosted by `NSStatusItem`.**
   Each frame triggers SwiftUI body re-eval → NSHostingView signals
   content-change to its enclosing NSStatusItem → `_updateReplicants`
   → `cacheDisplayInRect` rasterizes the whole status item to a
   bitmap at 60 Hz. Cost is ~40 % of MainActor as long as the
   animation runs. Removed the `ActivityDot` pulse for exactly this
   reason; if you need a "live" indicator, the dot's mere presence
   already conveys it, or use a `CALayer`-driven animation that
   bypasses SwiftUI's per-frame body re-eval.
2. **`TimelineView(.animation)` in views hosted by `NSToolbarItem`.**
   Even with a fixed external frame and a transform-only effect
   (`.scaleEffect`), each tick rebuilds the SwiftUI subtree →
   NSHostingView size-change signal → `NSToolbarItem _scalableMinSize`
   → AutoLayout pass on the whole toolbar item chain. `FreshnessPulse`
   carried this cost continuously while the main window was open.
   Same workaround if you need animation in a toolbar item.
3. **Per-cycle `FetchDescriptor<X>()` with no predicate.** Even with
   `propertiesToFetch` slimming, materializing a 1000-row table per
   cycle is 70-150 ms under MainActor contention. Cache the dict in
   memory at the first call site, write-through on updates. See
   `ScanCoordinator.cursorsCache` for the pattern.
4. **`await pricingTable.snapshot()` (or any actor hop) on a hot
   recomputer path.** Each hop is ~150 ms under MainActor contention.
   Read `SampleCostCache.current()` instead — process-wide nonisolated
   Sendable snapshot warmed at app launch.
5. **Coalesce timers that yield without checking their buffer.** If a
   concurrent scan can drain the buffer between record time and flush
   time, the yielded trigger fires an empty-buffer cycle → full FS
   walk for nothing. `JSONLWatcher.flushPending` guards with
   `guard !changedPaths.isEmpty` for this reason.
6. **Reading sanity-check / debug-only probes per cycle.** The
   `StatsCacheProbe` and `ProjectGitRootAutoAliaser` both fall in
   this category — they're explicitly documented as "not feeding
   user-facing data" but were running every cycle. Throttle to ≥60 s.
7. **60-second backstop walks during quiet idle.** Modern FSEvents is
   reliable enough that 5-min safety-net cadence is sufficient. A
   ~900-file full walk per minute, times 24/7, is exactly the kind
   of always-on CPU that puts a menu-bar app in the top-10.

### Before adding new view / widget / query code

Ask:
1. Will this fetch fire per scan tick (every 5–60s when active)?
2. Will it materialize more rows than the view actually renders?
3. Is there an existing rollup table that covers the grouping?
4. Should derived values be `@State` cached behind a scan-meta tick?
5. Does any predicate or sort hit an unindexed column?
6. (Widgets) Is this calling `makeModelContainer()` instead of `sharedModelContainer()`?

If you can answer "yes" to (1) and (2), or "no" to (3), or "yes" to (5)
or (6), you're about to add a hot path. Either scope the query, route
through a rollup, add an index, or push the work to a recomputer.

## Engineering standard

The level of paranoia in M1/M2 sets the bar — keep it or raise it:

- **Catch what ccusage missed.** Cache 5m/1h split, deterministic
  dedup ordering, path-union over both legacy + XDG locations,
  defensive parse-or-skip on every line. The `docs/research/` notes
  call out specific things ccusage flattens or skips that we don't —
  preserve those deltas; the comments in code mark them.
- **Validate against ground truth: the raw JSONL.** Whenever a feature
  surfaces a number, add a test that computes it by hand from a fixture
  (`JSONLScannerFixtureTests` is the pattern) and, for anything stored,
  make sure `make verify-data` can check it against the raw samples. A
  ccusage comparison is optional, and only meaningful for the token
  counts both tools count the same way (see "Ground truth" at the top).
- **Comments explain *why*, not *what*.** Especially load-bearing on
  decisions where Pacer deviates from ccusage — leave a "we keep this,
  ccusage doesn't, here's why" comment so future readers don't "fix"
  it back.
- **Defensive over clever.** A single bad line in a 10MB transcript
  must never break the scan. Active sessions write concurrently;
  partial last lines are normal. Always skip-and-log, never throw.
- **No backwards-compatibility hacks.** This is a fresh project; if
  a refactor is right, do the refactor cleanly. Don't leave
  `// removed` comments or rename-shim layers.
- **Performance is a first-class invariant, not an afterthought.**
  Every `@Query`, `FetchDescriptor`, computed property, and per-row
  loop in a view body fires on a scan tick. The cost of *each* is
  small; the cost of *not noticing* compounds into the kind of bug
  we already fixed twice (40k-row materializations turning a 200ms
  scan into 6 minutes; 3000-sample per-row `effectiveCostUSD` walks
  per scan tick). Before adding a fetch or a loop in the read path,
  walk through the "Before adding new view / widget / query code"
  checklist in **Performance — invariants and patterns** above. If
  unsure whether a pattern is hot, profile by counting: rows the
  fetch returns × fire rate (scan tick, hover, body re-eval) ×
  per-row work. Anything above ~1ms per scan tick belongs behind a
  `@State` cache + scan-meta tick refresh; anything above 100 rows
  iterated belongs in a rollup.
