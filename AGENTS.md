# Agent guide — Pacer

What Claude Code and other agents use, and how much is left of it. A Rust program, the **daemon**
(`core/`), knows everything; the Mac app (SwiftUI, Swift 6) and its widgets show it. The app is a
menu bar agent (`LSUIElement`) with one window. It lives in `App/`, what can be tested of it in the
Swift package `PacerCore/`.

**The daemon knows, the app shows.** Swift opens no store, reads no transcript, works out no cost
and judges no limit. A number that no route of the daemon gives is a change to the daemon, and then
Linux has it too. It is never worked out in a view because that is quicker.

## Where to look first

- `docs/mac-app-design.md` — the parts of the Mac app, what each of them does, and what was decided.
- `docs/core-design.md` and `core/README.md` — the core: its crates, its rules, its commands.
- `core/docs/api.md` — what can be asked of the daemon. The recorded answers are in
  `core/testdata/api`, checked by the Rust tests and read by the Swift ones.
- "How a view gets its numbers", below — before any view that shows something.
- "SwiftUI state and data flow", below — before any `@State`, binding, sheet or cached value.
- `docs/research/claude-code-data-sources.md` — what Claude Code's statusline, `stream-json`,
  OpenTelemetry and hooks really send. Read it before designing a way in for data.
- `docs/research/macos-background-agent.md` — how the daemon runs as a login item of the app.
  `bin/vm-check.sh` tries a built app and its daemon in a virtual Mac; run bare, it says how.
- `docs/research/tcc-app-management.md` — the "would like to access data from other apps" prompt.
- `docs/perf-tuning.md` — what drawing costs on this app's surfaces, how it was measured, and how to
  read a `[Hang]` line.
- `docs/multi-account.md` — what Claude Code, claude-swap and Claude Desktop leave on disk about who
  is signed in.
- **Ground truth is the raw JSONL, not ccusage (#299).** `ccusage` is a reference
  (`docs/research/ccusage-reference.md`). Where Pacer differs, on purpose:

  | What | ccusage | Pacer | Why |
  | --- | --- | --- | --- |
  | Cache writes | one flat number | 5m and 1h kept apart | They are priced differently. |
  | Streamed output | first copy wins | the finished copy wins | First-wins keeps the mid-stream snapshot and under-counts output by ~63%. If Pacer shows *more* output than ccusage, that is the fix working. |
  | Price | today's catalog rate, for every day | the rate in effect when the request was made | A price change must not rewrite history. |
  | Long-context tier | only the tokens above 200k at the higher rate | the whole request at the tier rate once its prompt crosses the threshold | That is how Anthropic bills it. |
  | Data residency (`inference_geo`) | not priced | a multiplier on the standard rate | Anthropic documents it as one. |
  | Claude Desktop | not read | its agent-mode sessions are counted too | Desktop usage draws on the same limits. |

## How a view gets its numbers

Three parts, and a card needs nothing else:

| Part | Is |
| --- | --- |
| `PacerClient` | the daemon's routes as Swift: one function and one `Decodable` answer for each. Imports neither SwiftUI nor `PacerCore` |
| `CoreFeed.shared` | the one `@Observable` that listens to `/v1/changes`: whether the engine answers, and who to tell when a topic changed |
| `.reads($answer, on:for:)` | asks for a view, and again whenever the answer can be another one |

**A whole card.** First what it draws, as a plain value in `PacerFeed`, worked out from answers:

```swift
// PacerCore/Sources/PacerFeed/ModelsUsed.swift

/// What each model was used for in the last days, the dearest first.
public struct ModelsUsed: Equatable, Sendable {
    /// All that the answer depends on, beside what the daemon knows.
    public struct Question: Equatable, Sendable {
        /// Nil for all of them together.
        public var account: String?
        public var days: Int

        public init(account: String?, days: Int) {
            self.account = account
            self.days = days
        }
    }

    public struct Row: Equatable, Identifiable, Sendable {
        public var id: String
        public var name: String
        public var tokens: Int
        /// Nil when nobody knows the price, which is not $0.
        public var costUSD: Double?
    }

    public var rows: [Row]

    public init(_ daemon: PacerClient, _ question: Question, now: Date = PacerClock.now) async throws {
        let first = Calendar.current.date(byAdding: .day, value: 1 - question.days, to: now) ?? now
        let usage = try await daemon.usage(UsageQuestion(
            from: .day(DayKey.of(first)), by: [.model],
            only: question.account.map { [.account: [$0]] } ?? [:]))
        rows = usage.rows.compactMap { row in
            row.model.map {
                Row(id: $0, name: pacerModelDisplayName($0), tokens: row.tokens, costUSD: row.costUSD)
            }
        }.sorted { ($0.costUSD ?? 0, $0.tokens) > ($1.costUSD ?? 0, $1.tokens) }
    }
}
```

Then the view, in `App/Views/`. It draws the value and works nothing out:

```swift
struct ModelsUsedCard: View {
    @AppStorage("models.card.days") private var days = 7
    @State private var used = Answer<ModelsUsed>()

    var body: some View {
        PacerCard("Models") {
            Picker("Days", selection: $days) {
                ForEach([7, 30], id: \.self) { Text("\($0)d").tag($0) }
            }
            .pickerStyle(.segmented)
            .fixedSize()
        } content: {
            ForEach(used.value?.rows ?? []) { row in
                HStack {
                    Text(row.name)
                    Spacer()
                    Text(row.costUSD.map(pacerCost) ?? "no price")
                }
            }
        }
        .opacity(used.isOfAnother ? 0.5 : 1)
        .reads($used, on: [.usage], for: ModelsUsed.Question(account: UsageScope.shared.accountId, days: days)) {
            try await ModelsUsed($0, $1)
        }
    }
}
```

And its test, against a daemon that says what the test wants (or a recorded answer):

```swift
@Test func theDearestModelIsFirstAndOneWithoutAPriceLast() async throws {
    let daemon = FakeDaemon { $0.answer(body: twoModelsOneWithoutAPrice) }
    defer { daemon.stop() }
    let used = try await ModelsUsed(PacerClient(socket: daemon.socket), .init(account: nil, days: 7))
    #expect(used.rows.map(\.costUSD) == [0.5, nil])
}
```

What `.reads` does, so that no card does it again:

- **It asks at once** when the question changes (account, range, search) and when the day does, and
  **again** when the daemon says that a topic changed, at most once in `atMostEvery` and so that one
  question keeps the daemon busy for a tenth of the time at most.
- **It waits while nobody can see it:** `ViewRefreshGate` holds it while every display sleeps or
  the screen is locked, and lets it through once when somebody looks.
- **The last answer stays** while the next one is asked for and when the daemon is away. A view
  shows `isOfAnother` by dimming it, or by leaving the number out where a wrong one would be read as
  the right one (the menu bar does). `trouble` is for a view that has nothing to show at all; that
  the engine is away is said once for the whole window (`EngineLine`). A view built again for a
  question its call had, as a page is when its tab comes back, starts with that answer and is never
  drawn empty first (`LastAnswers`). The first page of a run has no answers yet: a Dashboard card
  waits at the height it last had at that width (`holdsHeight`, kept in the app's private defaults).
- **It runs off the main thread,** and an answer equal to the last one redraws nothing. So the value
  holds just what is drawn, already sorted, summed and named.

And what is left to the card:

- **Everything the answer depends on is in the question.** The closure captures nothing. A question
  about the last minutes takes `PacerViewClock.minute.now` into it.
- **Ask for what is drawn.** A row for each day of a month, not each request of one. Some questions
  are dear on a long history (`by: [.session]` without a beginning takes seconds): a page shows the
  first rows and asks for more when someone scrolls.
- **One read for one picture.** Parts of a page that must agree come from one answer; do not give
  each its own read of the same route.
- **A missing cost is `nil`, never `0`,** and the view says that the price is not known.
- An account's, project's or session's id is only for asking. What people read is its name.
- **Writing is asking the daemon to.** A name, a color or a rule goes through `PacerClient`:
  `change(.projectBudget(id)) { $0["day_usd"] = 20 }` for one whose value has fields, as that keeps
  those this app does not know, `set` for yes, no and moments, and `remove`
  (`core/docs/settings.md` has each one's value). The daemon then says what changed, and every view
  that shows it asks again. Nothing is changed on screen by hand. Where it fails, the view shows
  `whyNotSaved` of the error.

**A new tab** gets its place in `ContentView.tab`, and a page in `LiveRenderMode.Page` so that it can
be looked at. Another part of the app opens a tab with `DashboardWindow.request.tab = .projects`.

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
- launches the app binary, or a copy of the bundle, outside `make render-live`.
  A second process of the bundle opens the dashboard window unless it is a
  diagnostic run (`LaunchMode`). Those stay windowless and never take focus,
  even when an open of Pacer (the owner's Dock or Raycast click, a widget tap,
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
`OffscreenRenderer` exist (next section). The README screenshots are made in CI
(when a PR is marked ready for review), never on his Mac. Behaviour that
is not visual belongs in a unit test. If something genuinely can only be
confirmed on a real session — an `NSMenu` tooltip is the standing example,
because NSMenu tracking cannot be exercised off-screen at all (it shows none:
`docs/mac-app-design.md`, "Tooltips in the menu") — then build it,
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

## Correctness

The rules that decide a number are in the core now, where they are enforced and tested: which copy
of a message wins, whose request it was, what it cost when it was made, which readings belong to one
cycle of a limit (`core/README.md`, "Rules to keep in mind"; `core/crates/domain`). Three reach into
the app:

1. **Never match a limit's cycle with `resetsAt ==`.** The server writes it anew with each answer
   and it jitters. Compare with room to spare, or let the daemon do it.
2. **A limit whose `resetsAt` has passed is idle,** whatever its last reading said. `MenuBarWindows`
   has the words for it.
3. **A limit is data.** Which windows there are, what they are called and how long they last comes
   from the daemon. A name of one provider's window in a view is a bug in waiting.

## What NOT to do

- **Do not take over the cursor, the windows, or the focus.** Own section
  above; it is the one rule here with no exceptions.
- **Do not write to `~/.claude/settings.json`.** Only `pacer setup` does, and only
  the lines that the person has just seen (`core/docs/setup.md`). Never put
  something back that somebody took out: other programs write there too.
- **Do not work a number out in Swift,** and do not open the daemon's store, not even to
  read it: ask the daemon (the top of this file).
- **Do not move the update feed, or edit it anywhere but `main`.** The
  feed and the price history are `site/public/appcast.xml` and
  `site/public/price-history.json` on `main`, served by the site at
  `https://pacer.andrechek.com/` (Pacer 0.9.4 and later read them:
  `SUFeedURL`, pinned by `FeedLocationTests`; the core reads the prices,
  `core/crates/pacer/src/prices.rs`). Both files' requests run the site's Worker, which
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
  `bin/price-catalog-sync.py` merging exactly as Pacer 0.9 does: it is still
  on people's Macs, and reads the same file. `gh-pages` is only a mirror for 0.9.3 and
  earlier. A Pacer
  pointed at a feed that stops getting releases is stranded for good, so a
  new `SUFeedURL` needs a migration plan of its own
  (`docs/releasing.md`, "The update feed").

## Telemetry — what Pacer may send, and how

Pacer sends crash reports and performance data to Sentry and usage data to
PostHog, both on by default, each with a Settings → Privacy toggle (decided 2026-10-21; plan and
every signal in `docs/telemetry-plan.md`; README "Privacy" is the short public
promise). Read this before adding any signal.

- **The doors.** The app's code reports through `Telemetry` (count,
  distribution, gauge, after-the-fact `Span`, breadcrumb, `problem` for an issue: a fixed message plus domain/code-style attributes, never an error description) or, for anything
  frequent, `TelemetryCounters.add`, which the daily check-in drains. Both are
  no-ops until the app installs its Sentry sink. Never `import Sentry` outside
  `App/Telemetry/`: the widget links PacerCore and must never run the SDK.
- **Never sent, under any toggle:** credentials, account ids (they are org ids),
  emails, org or project names, paths, prompts or file contents, error
  descriptions (use domain + code), `Log.write` lines. Costs, spend, fitted
  rates and exact token counts MAY be sent under the opt-in toggles when they
  help Pacer's numbers (owner, 2026-12-11: send what is useful to people who
  opted in; disclosure can be light, the code is open). Attributes are our own
  enumerable values (model id, window kind, plan tier, phase, version, outcome
  class). Usage levels go in bands (`TelemetryBands`).
- **Everything leaving goes through `TelemetryScrubber`.** The send hooks in
  `TelemetryController` and `AnalyticsPayload` apply it; do not add a send
  path that skips it. The one exception is the Send Feedback window's message and email: the person's own words, sent on their
  click to the site's endpoint, so only credentials come out
  (`FeedbackRedactor`; owner's decision, 2026-11-25).
- **Only the user's own app sends.** `LaunchMode.isNormalLaunch` gates it:
  screenshot, render, probe and self-test runs, tests, and `PACER_TELEMETRY=off`
  never start Sentry. A new diagnostic mode goes in `LaunchMode`, nowhere else.
- **Hot paths stay hot.** Nothing new per read, per click or per frame but a
  `TelemetryCounters.add`. Report what is slow. Every send is under a per-Mac daily cap
  (`TelemetryBudget`, applied in the Sentry hooks; "Send caps" in the plan): a new
  send path that bypasses the hooks must call `TelemetryBudget.shared.take`.
- **Toggles are read on every send**, not at start, through
  `TelemetryConsent.current`: the store's value ANDed with what Settings
  recorded as it wrote it (`noteToggleWritten`, on main), because on macOS 15
  a read on a send's thread could still find the value from before the
  write. Off in either is off. Respect that in new sinks.
- **The widget** reports through the App Group: it adds `ms=` to `WidgetRefreshLog`, and the
  app forwards its macOS crash reports (`CrashReportForwarder`), and those of an engine that a
  signal ended. Do not give either the SDK.
- **The engine tells of itself, the app of itself** (`core/docs/reports.md`, "In the Mac app"):
  nothing is passed on and nothing counted by both. The two toggles are the engine's settings
  `telemetry.crashes` and `telemetry.usage`, and hold for both: `AppSettingsFollower` follows them
  into the copy that every send reads, and an off turned in the app holds there at once. Until the
  app has carried what an app before it had (`PUT /v1/reports/carried`), the engine in an app sends
  nothing. Only a release's engine has an address to send to.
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

Pacer can draw its own views, off-screen, to PNGs:

```sh
make render-live                           # every page, all accounts together and then each
make render-live PAGES=menu SCOPES=all     # or name them
make render-live PAGES=menu HOLD=60        # what the page costs while it is open, no pictures
make render-live PAGES=models SETTINGS=pacer.models.grouping=family   # with settings for this run only
```

They land in `screenshots/live/` (gitignored) and an agent can open them with its file tools, never
with `open`. Use this before asking a human whether something looks right. It is also the *only*
sanctioned way to look at the UI: driving the real window is forbidden ("Never take over the
machine"). If a page you need is not in `LiveRenderMode.Page`, add a case.

**On an invented history**, so that nobody's real numbers are in a picture, and with the app that
you just built:

```sh
bin/dev-invented.py /tmp/acme &            # three accounts, 45 days, a daemon; --busy: one at work. Wait for "ready"
make verify
PACER_SOCKET=/tmp/acme/data/pacer.sock PACER_ISOLATED_DEFAULTS=1 \
  make render-live PAGES=menu APP=$PWD/Build/Products/Debug/Pacer.app
```

`PACER_SOCKET` is all that differs: without it the render asks the engine of the Mac it runs on,
which a client can not change by looking. The widgets are drawn from a file and not from answers:
`PAGES=widgets` takes `PACER_WIDGET_FILE=/tmp/acme/widgets.json` too. `PACER_ISOLATED_DEFAULTS=1` is for a build that nobody
signed: it may not read Pacer's settings, and macOS would ask the person at the Mac about it.
`bin/dev-invented.py` ends its daemon when it is ended (Ctrl-C, or `kill` with its PID).

It is **not** `make screenshots`, whose output ships in the README: that one draws the real window
at one pinned instant and time zone (`ScreenshotClock`, through `PacerClock`), so that a PR without
a UI change gets no picture. A view that calls `Date()` instead of `PacerClock.now` breaks it (#154).

What it does so you do not have to remember it (`LiveRenderMode`, `PacerAppDelegate`):

- **`.prohibited` activation policy.** It runs as a second process of the *same bundle* beside the
  app the user is working in. With `.accessory` macOS still treats it as an activatable instance:
  launching it pulled the real window onto the active Space.
- **No window at all.** The dashboard scene has `.defaultLaunchBehavior(.suppressed)` and
  `.restorationBehavior(.disabled)` in these modes (`PacerApp`).
- **Opens that reach it are handed on** (`LaunchHandoff`, #570). Launch Services routes an open of
  the bundle to a running process of it, and the render is one. A reopen or a `pacer://` URL, with
  an activation within a second of it, is passed to the owner's Pacer, or, if none is running, to a
  new instance of `/Applications/Pacer.app`, started with `/usr/bin/open -n` under
  `LaunchMode.environmentForRealLaunch`: Launch Services hands the *caller's* environment to what it
  launches, and a Pacer that inherited a render's would be another render
  (`bin/check-launch-environment.sh` shows it). **An activation alone is never an open:** macOS can
  make the render the next active app when the owner closes the dashboard.
- **Real launches are not blocked by it.** The single-instance gate is a lock (`InstanceLock`:
  `instance.lock` in the App Group container) that a diagnostic run never takes.
- **The account is chosen for the run only** (`UsageScope.selectEphemeral`): `select` writes it to
  the defaults that the running app reads.

## UI components live in PacerUI — check before you build one

**Before writing any view that shows something the app already shows
somewhere, search `PacerCore/Sources/PacerUI/` for it.** If it exists, use it.
If it nearly exists, extend it. Only write a new one when nothing fits, and
put that new one in PacerUI if a second screen could plausibly want it.

This is not a tidiness preference. Two hand-rolled copies of the same thing do
not merely look different, they *disagree*: an account's row in Settings and
one on the dashboard both showed how full its limits were, and the settings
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
  takes its own `Model` struct rather than an answer of the daemon, because the
  moment a third caller holds another one, the component stops being shareable
  and gets copied instead.
- **Give it a trailing slot rather than a mode flag.** Screens differ in what
  they put on the right (an Active badge, a Switch button, a turn count); a
  `@ViewBuilder` slot absorbs that without the component growing branches.
- **Extending a shared component changes every caller.** That is the point, and
  it also means a visual change needs the same sign-off any shared view does —
  flag it, don't slip it in as a side effect of unrelated work.

## Forecasts and estimates: a point, the range one step in

They come from the core, one at a time (`docs/mac-app-design.md`, "Forecasts").
**Glanceable views show one number** (owner, 2026-10-20 and 2026-10-24), not "52–61%"
and not a band behind a chart. The calibrated range is one step in, on hover or in a detail sheet,
and where a point would overclaim, hedge in words: "may hit limit in 9 hr".

## Conventions

- Bundle ID: `com.ericandrechek.pacer`. App Group: `YZXWMJ5VBY.com.ericandrechek.pacer`
  (TeamID-prefixed; the legacy `group.` prefix triggered the Sequoia
  App Management prompt — see `docs/research/tcc-app-management.md`).
- Source paths in commit messages: `Component/File.swift:NN` style for
  navigation.
- Comments: explain *why*, not *what*. Especially load-bearing for
  decisions where Pacer deviates from ccusage (e.g. cache-tier split) — leave
  a comment so the next reader doesn't "fix" it back.

## Opening and landing pull requests

- **CI is spent once per release, not once per feature** (owner, 2026-12-04).
  The account's macOS runners take about one job at a time and a PR has up to
  five of them (two of `ci.yml`, about 9 minutes each, the pictures, the update
  test), so per-feature PRs queued for hours. `ci.yml`
  and `update-e2e.yml` skip every job while a PR is a draft and run on
  `opened`, `synchronize`, `reopened` and `ready_for_review`; `push` to
  `main` is unchanged. `ci.yml` ignores only paths nothing reads
  (`paths-ignore`).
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
  (they open non-draft; the ignored paths start no macOS job, and the
  texts for agents are in `core/plugins`, whose tests run on Linux).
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

- **Always pull a PR into an isolated worktree with [`wt`](https://worktrunk.dev)**, never over your
  working tree: `wt switch pr:7` fetches PR #7, creates `./.worktrees/<branch>` and goes there. A
  worktree keeps the PR's build artifacts and its generated `Pacer.xcodeproj` from polluting `main`.

  **Worktree lifecycle.**
  - **Create:** `wt switch --create <branch>` or `wt switch pr:N`. `make verify`, `make app` and
    `make install` run `make vendor`, which builds the engine from the worktree's own `core/`
    (`bin/build-pacerd.sh`; needs rustup's cargo, some minutes the first time and a second after that).
  - **Remove:** when its PR is squash-merged, `wt remove <branch>`; for a slot, delete its `Build/`
    when idle and keep `PacerCore/.build`. `make prune` sweeps every worktree and branch already
    merged into `main` (squash merges included, older than a day). A built worktree is some
    gigabytes: `Build/` (of which Sentry's prebuilt frameworks are an APFS clone of main's when the
    pins match), `PacerCore/.build` and `core/target`.
  - **Subagents** get `wt` worktrees too, not the Agent tool's `isolation: "worktree"`. Claude Code
    only cleans those up when the agent changed nothing, which is how 14 stale ones built up.

- **Verify before merging: build *and* run it.** `make test` + `make verify` is the floor;
  `make install` and watching `make logs` is the bar. Xcode's product dir under `-derivedDataPath`
  is version-dependent (`<ddp>/Products/Debug` vs `<ddp>/Build/Products/Debug`): find the bundle by
  its `*/Products/Debug/Pacer.app` suffix, never by a hardcoded nesting.

## The app: what's where

```
App/
  PacerApp.swift            @main: the one window and the menu's commands
  ContentView.swift         the sidebar, the tabs, the toolbar; `tab` is where a screen goes in
  MenuBar/                  the status item, its label, what drops down from it
  Background/
    PacerAppDelegate.swift  launch, the Dock icon (there while the window is), quit
    DashboardWindow.swift   opening the window, on a tab if one is asked for
    Engine.swift            that the engine runs, and the line for when it does not answer
    LiveRenderMode.swift    `make render-live`; OffscreenRenderer draws
    MainWindowPlacement.swift, HotkeyManager.swift, MainThreadStallWatchdog.swift, …
  AppIntents/               the actions in Shortcuts; what they give is `ShortcutAnswers`
  Export/, Share/           the CSV files (`UsageExport`), and a chart as a picture
  Modal/                    the details that open over a page, and the way back
  Settings/                 the cards of the settings; `PacerSettings` has this Mac's own preferences
  Setup/                    the window with the five switches, and what "Set Up" does on a Mac
  Telemetry/                the only place that knows Sentry and PostHog
  Update/                   Sparkle, and when an update may install itself
  Views/                    the screens
PacerCore/Sources/
  PacerClient/              the daemon's socket, routes and answers
  PacerFeed/                `CoreFeed`, `.reads`, and what each screen draws, worked out from answers
  PacerUI/                  views the app and the widgets share, on plain values
  PacerCore/                what is neither: words, formats, the gate, preferences, telemetry's doors
  PacerTestSandbox/         a private temp root for tests, and `FakeDaemon`
Engine/                     how macOS starts the daemon (the login item's plist)
core/                       the engine
Widgets/                    the extension: drawn from one file that the daemon writes (`WidgetFile`),
                            and nothing else is opened there. An entry is for a moment, so its views
                            ask no clock. Drawn again when it would look different (below)
```

The preferences that are only this Mac's look (menu bar, ranges, sorting) are in `PacerPreferences`.
Everything that decides a number or a notice is a setting in the daemon's store.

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

- **`AxisMarks(values:)` is not honoured on a categorical (band) axis.** Every band gets a mark, so
  a 90-day trend renders 90 overlapping labels. Decide in the label content instead:
  `PacerDateAxis.labelIfMarked(_:)`. Continuous (e.g. `Int` hour) axes still honour `values:`.

## Project layout & build

- `project.yml` is the source of truth. `Pacer.xcodeproj` is generated by XcodeGen and gitignored.
- Each target has its own `.entitlements` with the App Group `YZXWMJ5VBY.com.ericandrechek.pacer`,
  which the app and its widgets share.

## The Rust core (`core/`)

`docs/core-design.md` has the design (the items marked [decided] are the owner's), tracked in #682.
`core/README.md` has the layout, the commands and the rules; `core/docs/record-format.md` the format
facts are stored and exported in. Before changing anything there, know that:

- **`core.yml` runs it on Linux,** on drafts too, and once on a Mac when it is on `main`. `ci.yml`,
  which builds the app, starts for nothing in `core/` but `core/testdata`, which the Swift tests read.
- **Walls are checked, not agreed on.** Which crate may use which is a table in
  `core/xtask/src/edges.rs`; `cargo xtask check` fails on an edge it does not allow, and on one
  provider's window names outside `source-claude`.
- **Stored facts cannot be repaired later.** A change to a key, to which copy wins, or to what a
  field in `pacer-domain` means is a change to the design, however green the tests. Adding an
  optional field is fine.
- **A field of an answer that is gone or means something else breaks the app.** Add one, and keep
  the recorded answers in `core/testdata/api` true.

## Team IDs and signing

Pacer ships from `YZXWMJ5VBY` (Eric Andrechek's Apple Developer team). The
Developer ID Application cert under that team signs every release build;
the same Team ID prefixes the App Group identifier
(`YZXWMJ5VBY.com.ericandrechek.pacer`) so the macOS Sequoia App
Management prompt stays quiet (see `docs/research/tcc-app-management.md`).

Under another Apple Developer account, `PACER_SIGN_IDENTITY="Developer ID
Application: <Name> (<TEAMID>)" make install` is all it takes: the script puts
that Team ID in front of the App Group (`CONTRIBUTING.md`, "Building and running
it yourself").

## Build, test, and verification commands

```sh
make test-changed                 # the suites your change reaches, plus a smoke set
make test FILTER='DateAxisTests'  # one suite you are iterating on
make test                         # everything in PacerCore
make verify                       # does every target compile: no signing, no install
make install                      # signed, notarized, into /Applications: what the user runs
```

`make install` is idempotent: it quits the running Pacer, builds and signs, replaces
`/Applications/Pacer.app`, and opens it again if it was open before. The engine sees that its file
was replaced and ends, and macOS starts the new one. `make reinstall` uninstalls first;
`make uninstall` also ends the engine's login item, and keeps its data.

| Target | When to use |
| --- | --- |
| `make install` | After code changes that should reach the user. |
| `make logs-tail` | First check when something feels off: the app's last 100 log lines. |
| `make status` | The app, its engine, and whether that one answers. |
| `make perf-snapshot` | What the running Pacer and its engine cost, seen from outside. |
| `make render-live` | What a view looks like (above). |

`make help` lists every target. The app's log is `~/Library/Logs/Pacer/Pacer.err.log`: `Log.write`
goes to stderr, which the app points there early in its launch. The engine writes `daemon.log` in
its own data folder.

**Tests leave nothing on the machine.** Every test process gets a private temp root,
`<user temp>/pacer-tests-<pid>-XXXXXX`, made by a C constructor in `PacerTestSandboxC` before any
Swift runs and removed at exit; the next one sweeps roots whose process died or that are over a day
old. Tests ask `TestSandbox.root` / `TestSandbox.path` for a scratch location and `TestDefaults` for
defaults: macOS ignores `$TMPDIR` in `FileManager.temporaryDirectory`. `TestSandboxLintTests` and
`TestDefaultsLintTests` fail on the others, and `make test` runs `bin/test-leak-guard.sh`, which names
anything new in the temp dir and in `~/Library/Preferences`.

### Building on a shared Mac

The owner works on this Mac while agents build (agent builds once took its load
average to 132, #532). What the Makefile does about it (`bin/build-env.sh`):

- **Priority.** `make test`, `verify` and `app` run under `taskpolicy -c utility`: the
  scheduler serves his apps (default QoS and up) first, and a build gets the
  cores they leave. Not `taskpolicy -b`: background QoS confines a process to
  the 4 efficiency cores of his 14, so every agent's build queued for the same
  four slow cores while the ten fast ones idled, and one `make verify` took 26
  minutes (#533's first cut). While the 1-minute load average is above the core
  count, `-j`/`-jobs` drop to half the cores. `PACER_FOREGROUND=1 make …` turns
  both off; `PACER_BUILD_QOS=background` brings back `-b`. CI (`CI` set) and
  `make install` are unaffected. A bare `swift build`/`swift test` is not
  wrapped: use `make test FILTER=…`, or prefix it with `taskpolicy -c utility`.
- **A slot lock for heavy steps** (#532). Utility QoS did not stop three heavy
  steps of agents at once from starving his running Pacer for 245 s, so `test`, `verify` and `app` also take one of `PACER_HEAVY_SLOTS`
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
| App, Widgets, Engine, `project.yml` | `make verify-changed` |
| `core/` | `cargo test` there (`core/README.md`); `make verify-changed` if the app's engine should be the changed one |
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

What stays full: **one** `make test` + `make verify` per batch, run by whoever assembles it on a quiet machine,
never two full runs at once; and CI, which runs everything on both runners. A
builder in a parallel batch never runs the full `make test`.

### The engine, and starting at login

`pacerd`, the program from `core/`, is in the bundle (`Contents/MacOS/pacerd`) and runs as a login
item of the app: `SMAppService.agent` with `Contents/Library/LaunchAgents/com.ericandrechek.pacer.engine.plist`
(`BackgroundAgent` in PacerCore). macOS starts it at login and again when it ends.

- **Quitting the app ends only the app.** The engine goes on counting, posts notices and answers
  agents. That is "Keep counting in the background" (`PacerPreferences.keepCounting`), which is off
  until somebody presses Set Up. While it is off the app starts the engine itself and ends it when it
  quits. It does the same where the person turned the login item off in System Settings.
- **"Open Pacer at Login"** is another thing: the menu bar icon, through `SMAppService.mainApp`
  (`LoginItemController`). Pacer never turns it on by itself.
- **Nothing restarts the app after a crash.** Nothing is lost while it is gone, as the engine is what
  counts.
- The engine's socket is in its data folder (`BackgroundAgent.usualSocket`); `PACER_SOCKET` names
  another one for a diagnostic run.

### Why the scripts sign, and not Xcode

`project.yml` turns Xcode's signing off. `bin/sign-app.sh` signs the finished bundle with Developer
ID, for `make install` and for `release.yml` alike. With Xcode's own development signature the
"access data from other apps" prompt came back at every launch, and its Developer ID signing wants a
provisioning profile for the App Group. A bundle that nobody signed has no App Group, so it is for
compiling and for `make render-live`, never for `/Applications`.

### Real-run bugs the test suite cannot catch

1. **macOS Sequoia 15+ App Management prompt, resolved 2026-05-07.** Sequoia gates App Groups with
   the legacy `group.<bundleid>` prefix; `<TeamID>.<bundleid>` is exempt. So Pacer's is
   `YZXWMJ5VBY.com.ericandrechek.pacer`. `docs/research/tcc-app-management.md` has what else was tried.
2. **`NSApp.terminate` from a main-queue block or a main-actor Task never finishes** where
   `applicationShouldTerminate` answers `.terminateLater`: `terminate` spins a nested run loop until
   the reply, and a run loop nested inside a main-queue block never services the main queue again, so
   the main-actor Task that would reply never runs. A quit Apple Event (Quit, AppleScript, Sparkle's
   installer) and an AppKit action are outside any main-queue block, so they are fine; from anywhere
   else, call it in a `CFRunLoopPerformBlock` on the main run loop. `make lint-hangs` flags every
   `terminate` call (`terminate-call`) until it says which of those it is.

**Trust `make test` and `make verify`, not SourceKit diagnostics.** "Cannot find type X in scope" right
after writing a new file is stale indexing and resolves on the next build.

## Swift 6 patterns

1. **`Dictionary(uniqueKeysWithValues:)` crashes on duplicate keys.** For data from outside use
   `Dictionary(_:uniquingKeysWith:)`.
2. **Closures passed to `@Sendable` async APIs can't mutate captured locals.** Return values, or
   stream with `AsyncStream`.
3. **What may run on any thread says so.** A `@MainActor` type's closure handed to an AppKit or
   Foundation callback is called wherever that one likes, and Swift 6 ends the process when it is not
   main. Register with `queue: nil` and hop with `Task { @MainActor in … }`.

## SwiftUI state and data flow — how updates actually happen

Read before adding any `@State`, binding, sheet, modal or cached value. Sources and the evidence for
each rule are in `docs/research/swiftui-state-apple-guidance.md`.

**Why this section exists.** Clicking a project set the page's `@State modalRoot`, and the detail
appeared only when something unrelated redrew the page. For months that read as "lag", because the
app redrew all the time. When the incidental redrawing went, it became 45 s, and an audit found about
twenty more places that only worked because something else redrew them. **Anything that only updates
because something else happens to redraw is a bug, and removing redraw work is what exposes it.**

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

`.reads` is that trigger for what comes from the daemon, with every input in its question ("How a
view gets its numbers"). For anything else kept in `@State`, list every input it derives from, and
give each one an `.onChange` or a `.task(id:)` key. An idle machine is the test: switch the account
with Claude Code quiet, and see whether every card follows.

### The clock is an input too

Anything computed from `Date()` in `body` is only as fresh as the last redraw: "3m ago", "resets in
2 hr", the roll into "idle". On an idle machine that can be never. Read `PacerViewClock.minute.now`
in `body`, or put `PacerMinuteTimeline { now in … }` around the text, and pass
the date into a child rather than having it ask. These wait while nobody can see, move once on wake,
and are always `PacerClock.now` as read at the tick, so that the pictures' pinned clock (#154) holds.
Not a bare `TimelineView`: it runs on SwiftUI's clock and cannot be held.

### What is drawn waits until someone can see it

While **every** display is asleep, or the screen is locked, `ViewRefreshGate` holds what is only seen
on a display and delivers it once when someone can see again (#407, #428, #616). Those are the only
paused states: a hidden or unfocused window, another monitor, Sidecar, a screen saver that has not
locked all keep updating. `.reads` and the view clocks go through it; a loop of your own puts
`await ViewRefreshGate.shared.untilAwake()` after its sleep. Why: the status item alone was more than
half of the main thread's work on a sleeping Mac, for a menu bar nobody could see, and behind a locked
screen macOS naps the app (every thread at priority 4), so a main thread laying out a covered menu bar
hung for seconds. Anything unclear counts as unlocked, and opening the menu or a window of Pacer
coming forward (`someoneIsLooking()`) delivers outright, so that a lost notice never leaves a view
stale in front of someone. A refresh offered behind a lock asks the window server whether it still
holds, at most once in 5 s (`lockLookGap`); one held without asking is looked at when the 5 s are
over. The window server is asked away from the main thread (`ViewRefreshGate.askingOffMain`), one
question at a time, and the answer comes back to it: a lock notice holds once it says locked too,
and what is held behind a lock is delivered by an answer that does not. An unlock notice and the
menu opening deliver in their own turn, without asking. Never ask `ScreenLock.isLocked()` on the
main thread for the gate: napped behind a lock, the round trip was what the locked hangs were in.

A `[MainThread] stalled` line ends ` · ran: …` with what Pacer marked starting main-thread work in
that stretch (`MainThreadTrail`): mark a new entry point that can start some, with a `StaticString`.
`displays awake` on a hang line does not mean someone was looking (#598): read `nap`, the priority,
`visible` and `screen` on it before deciding that a hang was seen. `docs/perf-tuning.md`, "Starved
while the screen is locked", says how.

### A widget is drawn again when it would look different

Each drawing starts the widgets' program, and macOS grants a widget only so many. So nothing asks
by the clock, and not every change of the daemon's file does:

- **The app asks for a kind when one of its placed widgets would show something else**
  (`WidgetRefreshCoordinator`): its words as they are written ("42%", "$3.8k") and what it draws, to
  the pixel (`WidgetLook`), for its size and what somebody set in it (`PlacedWidget`), against the
  timeline it was last handed (`WidgetsHanded`). **A widget view that shows something new gets it in
  its `look` in `PacerUI/WidgetLooks.swift` too**, with the same formatter, or it is drawn late.
- **What changes by the clock alone is in the timeline** (`PlacedWidget.moments`): the day that ends,
  the session that goes idle, the limit that resets, the even pace a percent further. What counts by
  itself is `Text(_, style: .relative)` and needs nothing. A view never asks the clock; a new thing
  that moves with it gets its moments there.
- **A timeline asks again by itself only when nobody says** (`WidgetNews`). While the app runs it
  promises to say, for some hours at a time, and a timeline then waits for that promise to end, or
  for its moments to be used up (the app hands the next ones then, when somebody can see). With
  Pacer closed the daemon goes on counting, so a timeline then asks every few minutes, as before.

On a Mac in heavy use the numbers do change every minute, and a widget is drawn about as often as
before (`WidgetReloads` paces a kind to once a minute). With nothing new it was drawn 12 times an hour
and is not drawn at all (a pace chart about once an hour, for its next moments).

### The app's defaults

- **An observer of `UserDefaults.didChangeNotification` on the App Group store reads off the main
  thread** (`CoalescedRead`). It fires on every write to the store, whatever the key, and a read back
  can be a synchronous `cfprefsd` round trip, which hung the app once (PACER-1S).
- **`@AppStorage` re-runs its view on every write to its store, not only to its key** (#505). An
  always-mounted view (the menu bar label, the dropdown) reads an observable that is assigned only
  when its values change (`MenuBarLabelSettings`, which `AppSettingsFollower` gives what the engine's
  `menubar` comes to with `apply`, and nothing else writes).
- State that nothing displays goes in `PacerPreferences.privateStore`, which no view watches.

### The menu bar is built once and kept

Its views live as long as the app does. A value that they draw is read in their own `body` and handed
to the drawn part, never read inside that part's closure, or it would redraw past the `.equatable()`.
The closed dropdown is there but not drawn (`MenuDropdownDrawing`): the menu takes its size as it
opens, so what can change the size is read all the time, the rest at each opening
(`StatusMenuOpening.count` is in its question). A static read (any `UserDefaults` value) is not
tracked by SwiftUI: read the observable.

### Identity

- `if` / `else` / `switch` branches are distinct identities, including a
  branch around a modifier. Toggling resets `@State` below it and cancels
  in-flight interactions. Prefer changing a modifier's value
  (`.opacity(c ? 0.5 : 1)`) over branching the view.
- `.id(x)` tears the subtree down when `x` changes. Know what that closes: an open
  modal, a search.
- No `AnyView` in `ForEach` / `List` rows. It forces every row to be built.
- `.equatable()`: `==` must cover every input that changes the output,
  or the view silently stops updating.

### Reference types, sheets, and mutation

- A plain (non-`@Observable`) class held in `@State` and mutated in place
  **never** updates the view.
- Don't mutate state while `body` runs. Defer it to an action, `.task` or
  `.onChange`.
- **Sheets:** `.sheet(item:)` with one `Identifiable` request that carries
  every input. Not `isPresented` plus separate `@State` inputs, which the
  sheet closure captures stale.
- `@Observable` models and singletons that views read are `@MainActor`, and
  are only mutated on the main actor.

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

## Performance

The daemon does the heavy work, off this process. What is left is drawing, and that is where the app
has hung. `docs/perf-tuning.md` has the measurements.

- **`body` looks values up.** It runs on hover, on a parent's redraw, on each tick. Sorting, summing
  and naming belong in the value that `.reads` returns, which is made off the main thread. A view that
  draws thousands of points reduces them there too.
- **No `.repeatForever` in anything hosted by the status item.** Each frame has the whole item laid
  out and rasterized again for every menu bar (`NSStatusItem _updateReplicants`), at 60 Hz: about 40 %
  of the main thread for as long as it runs.
- **No `TimelineView(.animation)` in a toolbar item,** not even for a transform: each tick is a layout
  pass of the whole toolbar. Compare what it draws (`.equatable()`), and change it rarely.
- **An actor hop on a hot path is not free,** and neither is a formatter made anew for each row.
- **Always-mounted views ask for little.** The label, the dropdown, the toolbar and the window's title
  are there all day. They pass `atMostEvery:` where seconds do not matter.
- **Measure with `make render-live PAGES=… HOLD=60`** against `bin/dev-invented.py --busy`, and the
  running app with `make perf-snapshot`. A duration by the wall clock lies for an app in the
  background, which macOS slows down: read the processor time beside it.

## Engineering standard

- **Validate against ground truth: the raw JSONL.** Whatever decides a number is in the core, with a
  test that has the number worked out by hand.
- **Comments explain *why*, not *what*.** Especially where Pacer deviates from ccusage, so that the
  next reader doesn't "fix" it back.
- **Defensive over clever.** An answer may lack a field, a limit may have a name nobody has seen, the
  daemon may be gone in the middle of a line. `PacerClientError` is small and closed: each case has
  one thing that the app does about it.
- **No backwards-compatibility hacks.** If a refactor is right, do it cleanly. Don't leave
  `// removed` comments or rename-shim layers.
- **Performance is a first-class invariant, not an afterthought.** Count before adding a read or a
  loop: rows × how often × work for each.
