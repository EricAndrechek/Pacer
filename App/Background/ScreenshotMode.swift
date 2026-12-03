import AppKit
import SwiftUI
import SwiftData
import WidgetKit
import PacerCore
import PacerUI

/// Headless marketing-screenshot generator.
///
/// When the app is launched with `PACER_SCREENSHOT_MODE=1`, the normal
/// startup is replaced with a self-contained capture run:
///
///   1. `PacerAppDelegate` swaps the on-disk App Group container for an
///      **in-memory** one (`PacerStore.makeInMemoryContainer`) and skips
///      the single-instance gate, stderr redirect, menu-bar item, and the
///      background scan/OAuth service. Nothing reads or mutates the
///      user's real `~/.claude` data or the real `pacer.sqlite`.
///   2. `seed(into:)` fills that container with deterministic synthetic
///      usage — a healthy-looking heavy Claude Code user — so every card
///      renders populated.
///   3. `captureAll(container:)` hosts the **real** app views off-screen
///      (so SwiftUI's lifecycle runs and `@State` caches / Charts
///      populate, which a one-shot `ImageRenderer` pass can't do), draws
///      each into a PNG, and writes it to `PACER_SCREENSHOT_DIR`.
///   4. The process exits.
///
/// The off-screen window is ordered in but positioned far outside any
/// screen and the app never activates, so running this steals no focus
/// and can happen while a real Pacer is open and while the user keeps
/// working.
///
/// Drive it with `make screenshots`. Re-run it after any meaningful UI
/// change so the README images don't drift from the real app.
@MainActor
enum ScreenshotMode {
    /// Engine warmed over the seeded in-memory store, injected into every
    /// captured scene so engine-powered cards render real answers.
    @MainActor private static var screenshotEngine: UsageIntelligenceEngine?

    /// True when launched for a screenshot run.
    static var isActive: Bool {
        LaunchMode.isActive(.screenshot)
    }

    /// The version the README's sidebar footer and status menu show, pinned
    /// like its clock (`ScreenshotClock`): the run is a Debug build, which
    /// would read "dev", and a version that followed each release would put a
    /// screenshot commit on the first PR after it whatever that PR changed.
    /// Bump it by hand when the README should show a newer number.
    static let pinnedVersion = AppVersionLabel(kind: .release("0.9.4"))

    /// `LayoutShiftProbe` records each named view's frame (window points,
    /// top-left) here, in a screenshot run only, for crops of the real window.
    static let recordsViewFrames = isActive
    @MainActor static var viewFrames: [String: CGRect] = [:]

    /// Output directory for the PNGs. `PACER_SCREENSHOT_DIR` (the make
    /// target passes an absolute path) or `./screenshots` relative to
    /// the launch CWD as a fallback.
    static var outputDirectory: URL {
        if let dir = ProcessInfo.processInfo.environment["PACER_SCREENSHOT_DIR"], !dir.isEmpty {
            return URL(fileURLWithPath: dir, isDirectory: true)
        }
        return URL(fileURLWithPath: FileManager.default.currentDirectoryPath)
            .appendingPathComponent("screenshots", isDirectory: true)
    }

    // MARK: - Capture driver

    /// Render every scene and write the PNGs, then return. The caller
    /// (`applicationDidFinishLaunching`) exits the process afterward.
    /// `sceneEngines` is the engine host `PacerApp` injects into the real
    /// window — passed in because `NSApp.delegate` is SwiftUI's adaptor, not
    /// `PacerAppDelegate`, and the cast to reach it failed silently, so the
    /// real window's engines were never warmed.
    static func captureAll(
        container: ModelContainer, sceneEngines: EngineHost? = nil,
        /// The app's real status item, built by `PacerAppDelegate` — for the
        /// menu-bar scenes, which photograph it rather than draw a copy.
        installStatusItem: @MainActor () -> NSStatusItem? = { nil }
    ) async {
        let outDir = outputDirectory
        try? FileManager.default.createDirectory(
            at: outDir, withIntermediateDirectories: true
        )
        log("writing screenshots to \(outDir.path)")

        // Focused proof run for the pace-card layout work: render only the
        // `pace-layout-*` scenes (each over its own tiny seeded container) and
        // return, so `docs/mockups` gets just those without the README scenes.
        if ProcessInfo.processInfo.environment["PACER_SCREENSHOT_LAYOUT_ONLY"] == "1" {
            await captureLayoutScenes()
            log("layout screenshots complete")
            return
        }

        // Focused proof run for the scoped-alerts work: render just the
        // Rate-limit alerts settings card (5h + 7d + a couple scoped per-model
        // windows + a dormant one) into docs/mockups and return. Run with
        // PACER_SCREENSHOT_ALERTS_ONLY=1 and PACER_SCREENSHOT_DIR pointed there.
        if ProcessInfo.processInfo.environment["PACER_SCREENSHOT_ALERTS_ONLY"] == "1" {
            await captureScopedAlertsScenes()
            log("scoped-alerts screenshots complete")
            return
        }

        // Focused proof run for the scoped-menu-bar work: the dropdown listing
        // every window (5h / 7d / each scoped) and the pickable icon driver
        // pointed at a scoped window. Writes only the `scoped-menubar-*` shots
        // (run with PACER_SCREENSHOT_DIR → docs/mockups).
        if ProcessInfo.processInfo.environment["PACER_SCREENSHOT_MENUBAR_ONLY"] == "1" {
            await captureScopedMenuBar(container: container)
            log("scoped-menubar screenshots complete")
            return
        }

        // Focused proof run for issue #125 — a window sitting AT 100%. The
        // ordinary seed clamps to 99 (`min(99, pct)`), so the three-digit case
        // was literally not renderable by the harness, which is part of why it
        // shipped: every scene that could have shown the overflow was capped
        // one point below it.
        if ProcessInfo.processInfo.environment["PACER_SCREENSHOT_AT_LIMIT_ONLY"] == "1" {
            await captureAtLimitScenes()
            log("at-limit screenshots complete")
            return
        }

        // Focused proof run for the menu-bar-polish work: the activity-rings
        // icon with 2 vs 3 windows, and the Menu-bar settings card showing the
        // explicit driver picker (no "Auto") and the ring-window picker. Writes
        // only the `menubar-polish-*` shots (run with PACER_SCREENSHOT_DIR →
        // docs/mockups).
        if ProcessInfo.processInfo.environment["PACER_SCREENSHOT_MENUBAR_POLISH_ONLY"] == "1" {
            await captureMenuBarPolish(container: container)
            log("menubar-polish screenshots complete")
            return
        }

        // Focused proof run for the dynamic widget window-picker work: render
        // only the `widget-picker-*` scenes and return, so `docs/mockups` gets
        // just those without the README scenes.
        if ProcessInfo.processInfo.environment["PACER_SCREENSHOT_WIDGET_PICKER_ONLY"] == "1" {
            await captureWidgetPickerScenes()
            log("widget-picker screenshots complete")
            return
        }

        // Focused proof run for the scoped-menu-bar-CHIP work: the status-item
        // label carrying a scoped per-model window chip ("5h 32%  Fable 49%"),
        // and the Menu-bar settings card with a scoped chip enabled (plus a
        // dormant one) and the live scoped windows offered in the Add list.
        // Writes only the `menubar-chips-*` shots (run with PACER_SCREENSHOT_DIR
        // → docs/mockups).
        // Proof run for the multi-account menu bar: the popover grouped by
        // account (concurrent mode), a status label carrying an account-pinned
        // chip, and the Menu-bar settings card offering those chips in its Add
        // list. Needs a fixture that is genuinely concurrent, which the README
        // seed is not — see `seedConcurrentAccounts`.
        if ProcessInfo.processInfo.environment["PACER_SCREENSHOT_ACCOUNTS_ONLY"] == "1" {
            await captureAccountMenuBarScenes(container: container)
            log("account menu-bar screenshots complete")
            return
        }

        // Proof run for #241: an account that is active before its first
        // rate-limit reading. Every rate-limit surface must say "no reading",
        // never 0% and never the other account's number. Run with
        // PACER_ISOLATED_DEFAULTS=1 — it sets the active-account mirror.
        if ProcessInfo.processInfo.environment["PACER_SCREENSHOT_NO_READING_ONLY"] == "1" {
            await captureNoReadingScenes()
            log("no-reading screenshots complete")
            return
        }

        if ProcessInfo.processInfo.environment["PACER_SCREENSHOT_MENUBAR_CHIPS_ONLY"] == "1" {
            await captureMenuBarChips(container: container)
            log("menubar-chips screenshots complete")
            return
        }

        // Focused proof run for the scoped-history work: the pace card over a
        // scoped window seeded at the real poll cadence with the real
        // sub-second `resets_at` jitter — the regression proof that the scoped
        // actual line plots its whole cycle and not just the newest reading.
        if ProcessInfo.processInfo.environment["PACER_SCREENSHOT_SCOPED_HISTORY_ONLY"] == "1" {
            await captureScopedHistoryScenes()
            log("scoped-history screenshots complete")
            return
        }

        // Warm an intelligence engine over the seeded in-memory store so the
        // engine-powered cards (intelligence card, projected EOD/month tiles,
        // burn rows) render real answers instead of their warming-up states.
        let engine = UsageIntelligenceEngine(modelContainer: container)
        await engine.recompute(now: Date())
        screenshotEngine = engine

        // The app's own dashboard window — the one `Window("Pacer", id: "main")`
        // makes at launch, hosting the real `ContentView` over this fixture's
        // container. Kept for the window scenes (see `captureRealWindow`);
        // every other window SwiftUI made is ordered out so nothing flashes.
        sceneWindow = NSApp.windows.first { MainWindowPlacement.isDashboard($0) }
        sceneContainer = container
        for window in NSApp.windows { window.orderOut(nil) }
        log(sceneWindow == nil ? "⚠️ no scene window — window scenes will fail"
                               : "scene window: \(sceneWindow!.identifier?.rawValue ?? "-")")
        // The real window's forecasts come from the app's own engines, the
        // ones `PacerApp` injects: all-accounts, and each account's, because
        // on "all accounts" the pace card asks every account's own fit and an
        // unwarmed one draws no forecast at all.
        //
        // Settled, not just fitted once (#396). One direct refit per account
        // raced the warm-up `engine(for:)` starts, and which reached the
        // engine first decided whether the weekly hit claim had held on one
        // refit or two: "may hit limit in 3 days" or "limit in 3 days", from
        // run to run, in six README images. `settleForRender` scopes every
        // engine before anything fits it, waits out the warm-ups, and refits
        // each as many times as a claim needs to be confirmed, so the run
        // shows what the app shows on this data once it has been running.
        if let sceneEngines {
            let accounts = (try? ModelContext(container).fetch(FetchDescriptor<Account>())) ?? []
            await sceneEngines.settleForRender(accounts: accounts.map(\.id),
                                               active: accounts.first(where: \.isActive)?.id,
                                               now: Date())
            // What the app posts after a refit. The real window's cards were
            // built at launch, asked a cold engine once, and got "not enough
            // data" — the Today tile's end-of-day bar and outlook chip and the
            // header's "yesterday" badge were missing from every render until
            // this told them to ask again.
            NotificationCenter.default.post(name: .pacerEngineDidRecompute, object: nil)
        }

        // A richer menu-bar readout for the status-bar shot than the default
        // (icon + 5-hour %): the icon, both fixed windows, and the seeded
        // per-model "Fable" scoped window — so the label showcases a scoped
        // chip alongside 5h/7d (the popover lists the same window automatically).
        PacerSettings.store.set(
            "icon,five_hour_pct,seven_day_pct,scoped_pct:weekly_scoped|Fable|",
            forKey: PacerSettings.Key.menuBarChips
        )
        // The label reads its settings through a watch that lands a moment
        // later; the shot must not race it (every `capture` reloads too).
        MenuBarLabelSettings.shared.reloadNow()

        // Iterating on the window scenes alone: skips the minutes of view
        // renders around them.
        let windowsOnly = ProcessInfo.processInfo.environment["PACER_SCREENSHOT_WINDOWS_ONLY"] == "1"

        // Window scenes — the app's real window, captured by the window server
        // (#128). Title bar, traffic lights, toolbar capsules, sidebar and
        // shadow are whatever macOS draws for Pacer, so they cannot drift from
        // the app the way the hand-drawn `MacWindowChrome` did.
        await captureRealWindow("dashboard", size: CGSize(width: 1280, height: 912), scheme: .light, tab: .dashboard)
        await captureRealWindow("dashboard-dark", size: CGSize(width: 1280, height: 912), scheme: .dark, tab: .dashboard)
        await captureRealWindow("history", size: CGSize(width: 1280, height: 892), scheme: .light, tab: .history,
                                sidebarHidden: true)
        await captureRealWindow("models", size: CGSize(width: 1280, height: 952), scheme: .light, tab: .models,
                                sidebarHidden: true)
        await captureRealWindow("projects-collections", size: CGSize(width: 1280, height: 952),
                                scheme: .light, tab: .projects)
        // Scoped into a nested collection — shows the composition breakdown.
        await captureRealWindow("projects-collections-scoped", size: CGSize(width: 1280, height: 992),
                                scheme: .light, tab: .projects, projectsScope: "client", sidebarHidden: true)
        // Scoped windows as first-class pace items — the dashboard's pace card
        // with 5h + 7d + per-model windows, cropped from the real window (light
        // + dark). The large widgets showing the same set are WidgetKit
        // Simulator's (`scoped-firstclass-widget.png`, bin/widgetkit-sim-shots.sh).
        await captureRealWindow("scoped-firstclass-dashboard", size: CGSize(width: 1280, height: 1100),
                                scheme: .light, tab: .dashboard, sidebarHidden: true, crop: "pace")
        await captureRealWindow("scoped-firstclass-dashboard-dark", size: CGSize(width: 1280, height: 1100),
                                scheme: .dark, tab: .dashboard, sidebarHidden: true, crop: "pace")

        // Projects ▸ Collections — the real manager, and its real editor on a
        // seeded collection, as sheets on the real window (see
        // `presentCollectionsSheets` for why not through SwiftUI's `.sheet`).
        await captureRealWindow("collections-manager", size: CGSize(width: 1280, height: 952),
                                scheme: .light, tab: .projects, sheet: .manager)
        await captureRealWindow("collections-editor", size: CGSize(width: 1280, height: 952),
                                scheme: .light, tab: .projects, sheet: .editor(collectionID: "acme"))

        if windowsOnly {
            log("window screenshots complete")
            return
        }
        sceneWindow?.orderOut(nil)


        // The home-screen widgets (`widgets.png`) are not rendered here: they
        // are the real extension, rendered by WidgetKit Simulator over
        // `WidgetFixtures` after this process exits (bin/widgetkit-sim-shots.sh,
        // CI only).

        // The share-image export — the exact ImageRenderer output the
        // in-app "Share…" action produces, for the README's share showcase.
        captureShareCard(container: container)

        // Last: the dark one switches the whole system to dark mode.
        //
        // The menu bar's clock is pinned to 9:41 before either scene installs
        // the status item, and stays pinned across both. Everything this
        // process places — the menu, and the rectangle the helper crops — is
        // worked out from where the item sits *now*, so the bar has to be in
        // its photographed state first. Pinned only for the photo, the bar
        // re-laid out under an already-open menu and the item moved by however
        // wide the runner's real date was (#238).
        let clockPinned = await pinMenuBarClock(true)
        await captureRealMenuBar("menubar", dark: false, installStatusItem: installStatusItem)
        await captureRealMenuBar("menubar-dark", dark: true, installStatusItem: installStatusItem)
        if clockPinned { _ = await pinMenuBarClock(false) }

        log("screenshots complete")
    }

    /// The multi-account menu bar, in the mode that actually needs it.
    ///
    /// `AccountParallelism` reports `.concurrent` only for a session-mode
    /// config root or genuinely overlapping activation spans, so this seeds an
    /// overlap — two logins live at the same instant, which is what a user
    /// running `cswap run` in two terminals has. Without it the popover
    /// correctly shows one account and there is nothing to photograph.
    @MainActor
    private static func captureAccountMenuBarScenes(container: ModelContainer) async {
        let ctx = ModelContext(container)
        let now = Date()
        // Overlapping spans: work live for two hours, personal starting an hour
        // in and still open. That is the definition of concurrent.
        ctx.insert(AccountActivation(
            accountId: fixtureActiveAccountId, startedAt: now.addingTimeInterval(-7_200),
            endedAt: nil, rootPath: nil, source: "screenshot"))
        ctx.insert(AccountActivation(
            accountId: fixtureOtherAccountId, startedAt: now.addingTimeInterval(-3_600),
            endedAt: nil, rootPath: nil, source: "screenshot"))
        try? ctx.save()

        // A chip pinned to the account that is *not* signed in — the case the
        // feature exists for, and the one a screenshot has to show.
        let store = PacerPreferences.store
        let previousChips = store.string(forKey: PacerSettings.Key.menuBarChips)
        // Its weekly window: the pinned account is the fixture's Ultra, which
        // has no 5-hour one.
        store.set("icon,five_hour_pct,account_pct:\(fixtureOtherAccountId)|seven_day",
                  forKey: PacerSettings.Key.menuBarChips)
        defer { store.set(previousChips, forKey: PacerSettings.Key.menuBarChips) }

        await capture("accounts-menubar", width: nil, height: nil, scheme: .light,
                      card: false, container: container) { MenuBarExperience() }
        await capture("accounts-menubar-dark", width: nil, height: nil, scheme: .dark,
                      card: false, container: container) { MenuBarExperience() }
        await capture("accounts-menubar-settings", width: 620, height: nil, scheme: .light,
                      card: true, container: container) { MenuBarSettingsMock() }
    }

    /// Fail the render when the fixture violates something the app relies on.
    ///
    /// Every drift in this harness has been the same shape: it re-implements
    /// something the app already does — a width, a caption, a query, a scope
    /// resolution — and the copy is the thing that rots. The copies get fixed
    /// one at a time; this catches the *consequences* generically, so the next
    /// one fails loudly instead of rendering a plausible-looking lie.
    ///
    /// This covers what is in the *store*. It does not, on its own, cover what
    /// the harness then does with it: the share-card drift lived in a fetch of
    /// its own, and the rows it mixed were individually fine. Verified by
    /// re-breaking that bug — this check passed. `note(_:)` is the other half,
    /// for series the harness assembles itself.
    ///
    /// Cheap enough to run every time — a few thousand rows, once per render.
    /// Problems found while rendering, not while seeding — anything the
    /// harness builds for itself can report here, and the run fails at the end.
    nonisolated(unsafe) private(set) static var renderProblems: [String] = []

    static func note(_ problem: String) {
        renderProblems.append(problem)
        log("⚠️ fixture: \(problem)")
    }

    /// Utilisation only climbs inside a cycle, so a series that falls is two
    /// things spliced together — two accounts, or two cycles. The check the
    /// share card needed and did not have.
    static func checkMonotonic(_ points: [(Date, Double)], _ name: String) {
        let ordered = points.sorted { $0.0 < $1.0 }
        guard let drop = zip(ordered, ordered.dropFirst()).first(where: { $1.1 < $0.1 - 0.001 })
        else { return }
        note("\(name) falls from \(drop.0.1)% to \(drop.1.1)% — "
             + "a cycle's utilisation only climbs, so this is two series spliced together")
    }

    @discardableResult
    static func validateFixture(_ container: ModelContainer) -> Bool {
        let ctx = ModelContext(container)
        var problems: [String] = []

        // The clock is part of the fixture: the seeds and every label are
        // drawn from it. Off it, the images vary with the hour of the run and
        // every PR commits a new set that changed nothing (#154).
        if let clock = ScreenshotClock.problem() { problems.append(clock) }

        let accounts = (try? ctx.fetch(FetchDescriptor<Account>())) ?? []
        let active = accounts.filter(\.isActive)
        if accounts.count > 1, active.count != 1 {
            problems.append("expected exactly one active account, found \(active.count)")
        }

        let rate = (try? ctx.fetch(FetchDescriptor<RateLimitSample>())) ?? []
        // Matches `make verify-data`'s rule for the real store: a row nobody
        // owns is invisible to every scoped read.
        let orphans = rate.filter { $0.accountId == nil }.count
        if !accounts.isEmpty, orphans > 0 {
            problems.append("\(orphans) rate-limit row(s) carry no account")
        }
        // The active account must actually have history, or every scoped read
        // — the engine's included — comes back empty and the scene renders
        // "collecting…" with no forecast.
        if let id = active.first?.id, !rate.contains(where: { $0.accountId == id }) {
            problems.append("the active account has no rate-limit history")
        }

        // Utilisation only climbs inside a cycle. A series that goes *down* is
        // two things spliced together — two accounts, or two cycles.
        var byKey: [String: [(Date, Double)]] = [:]
        for r in rate {
            byKey["\(r.accountId ?? "-")|\(r.window)|\(r.resetsAt?.timeIntervalSince1970 ?? 0)",
                  default: []].append((r.sampledAt, r.usedPercentage))
        }
        for (key, points) in byKey {
            let ordered = points.sorted { $0.0 < $1.0 }
            if let drop = zip(ordered, ordered.dropFirst()).first(where: { $1.1 < $0.1 - 0.001 }) {
                problems.append("\(key) falls from \(drop.0.1)% to \(drop.1.1)% — "
                                + "a cycle's utilisation only climbs")
                break
            }
        }

        for problem in problems { log("⚠️ fixture: \(problem)") }
        return problems.isEmpty && renderProblems.isEmpty
    }

    /// Render the branded 7-day pace share card the same way the in-app
    /// share action does (`App/Share`), from the seeded rate-limit trail,
    /// in light + dark. Documents the share feature and stays in sync via
    /// `make screenshots`. Unlike the window scenes, this needs no
    /// off-screen hosting: the card takes inline data, so a one-shot
    /// `ImageRenderer` pass (what the real export uses) is faithful.
    private static func captureShareCard(container: ModelContainer) {
        let ctx = ModelContext(container)
        let duration: TimeInterval = 7 * 86_400
        // Scoped to one account, which it was not.
        //
        // The live share action builds its payload from the pace card's
        // already-scoped per-account series, so it was never affected. This
        // standalone fetch was not scoped, and the moment the fixture gained a
        // second account it returned both — sorted by time, so the series
        // alternated between one account's 62% and the other's 20% on every
        // step. The card rendered as a red-and-green picket fence and the
        // header quoted whichever account happened to sort last.
        let account = fixtureActiveAccountId
        let descriptor = FetchDescriptor<RateLimitSample>(
            predicate: #Predicate { $0.window == "seven_day" && $0.accountId == account },
            sortBy: [SortDescriptor(\.sampledAt)]
        )
        guard let samples = try? ctx.fetch(descriptor),
              let latest = samples.last, let resets = latest.resetsAt else {
            log("⚠️ share-card: no seven_day samples"); return
        }
        let cycleStart = resets.addingTimeInterval(-duration)
        let now = Date()
        var points = samples
            .filter { $0.sampledAt >= cycleStart && $0.sampledAt <= now }
            .map { PaceChartView.Data.Point(time: $0.sampledAt, value: $0.usedPercentage) }
        let tailTime = min(now, resets)
        if points.last?.time != tailTime {
            points.append(.init(time: tailTime, value: latest.usedPercentage))
        }
        checkMonotonic(points.map { ($0.time, $0.value) }, "share card 7-day series")
        let data = PaceChartView.Data(
            cycleStart: cycleStart, resetsAt: resets,
            durationSeconds: duration, points: points, usedPct: latest.usedPercentage
        )
        let cycle = DisplayCycle.resolve(resetsAt: resets, duration: duration, now: now)
        let payload = PaceSharePayload(
            title: "7-Day Usage Pace", data: data, duration: duration, resetsAt: resets,
            usedPct: latest.usedPercentage, paceEndPct: cycle.paceFraction * 100,
            fileName: "pacer-7-day-pace.png"
        )
        // Transparent margin + soft drop shadow so it drops into the README
        // alongside the window-chrome scenes (same treatment as `card:`).
        for scheme in [ColorScheme.light, .dark] {
            let framed = PaceShareCard(payload: payload, scheme: scheme)
                .shadow(color: .black.opacity(scheme == .dark ? 0.45 : 0.18), radius: 22, x: 0, y: 12)
                .padding(40)
            let name = scheme == .dark ? "share-card-dark" : "share-card"
            if let png = ChartImageRenderer.pngData(for: framed, scale: 2) {
                try? png.write(to: outputDirectory.appendingPathComponent("\(name).png"))
                log("✓ \(name).png (\(png.count) bytes)")
            } else {
                log("⚠️ share-card: render failed for \(name)")
            }
        }
    }

    // MARK: - Scoped-alerts proof scene

    /// Render the Rate-limit alerts settings card with the fixed 5h/7d windows
    /// plus a couple of scoped per-model windows (one configured, one dormant),
    /// in light + dark. Seeds a fresh in-memory container (scoped
    /// `UsageLimitSample` rows + `AlertRule` threshold rows) and temporarily
    /// sets the notification prefs on the shared store, restoring them after so
    /// the run never mutates the user's real settings.
    private static func captureScopedAlertsScenes() async {
        guard let container = try? PacerStore.makeInMemoryContainer() else {
            log("⚠️ scoped-alerts: container creation failed"); return
        }
        let ctx = ModelContext(container)
        let now = Date()
        // Scoped windows (Haiku/Opus/Fable/Sonnet weekly) as first-class rows.
        seedUsageLimits(ctx, now: now)
        // Configured scoped alerts: Haiku 80% + 95%, Fable 75%, plus a dormant
        // "Cowork" window (has a rule but no live sample ⇒ paused).
        let scopedRules: [(id: String, name: String, pcts: [Double])] = [
            ("weekly_scoped|Haiku|",  "Haiku",  [80, 95]),
            ("weekly_scoped|Fable|",  "Fable",  [75]),
            ("weekly_scoped|Cowork|", "Cowork", [85]),   // dormant (not in poll)
        ]
        for r in scopedRules {
            for pct in r.pcts {
                ctx.insert(AlertRule(name: r.name, metric: AlertRuleMetric.rateLimitPct,
                                     thresholdValue: pct, scopedWindow: r.id))
            }
        }
        do { try ctx.save() } catch { log("⚠️ scoped-alerts: seed save failed: \(error)") }
        // Views already on screen reload off this, not off the save.
        RateLimitWriteSignal.shared.seed(from: ctx)

        // Temporarily present a healthy notification config on the shared store.
        let store = PacerSettings.store
        let saved: [String: Any?] = [
            PacerSettings.Key.notificationsEnabled: store.object(forKey: PacerSettings.Key.notificationsEnabled),
            PacerSettings.Key.fiveHourThresholdsCSV: store.object(forKey: PacerSettings.Key.fiveHourThresholdsCSV),
            PacerSettings.Key.sevenDayThresholdsCSV: store.object(forKey: PacerSettings.Key.sevenDayThresholdsCSV),
        ]
        store.set(true, forKey: PacerSettings.Key.notificationsEnabled)
        store.set("75", forKey: PacerSettings.Key.fiveHourThresholdsCSV)
        store.set("50,80", forKey: PacerSettings.Key.sevenDayThresholdsCSV)

        for scheme in [ColorScheme.light, .dark] {
            let name = scheme == .dark ? "scoped-alerts-dark" : "scoped-alerts"
            await capture(name, width: 620, height: nil, scheme: scheme,
                          card: true, container: container) {
                VStack(alignment: .leading, spacing: 10) {
                    Text("NOTIFICATIONS")
                        .font(.system(size: 12, weight: .semibold))
                        .tracking(0.6)
                        .foregroundStyle(.secondary)
                        .padding(.leading, 4)
                    RateLimitAlertsCard(activeAccountId: UsageScope.storedActiveAccountId)
                }
                .padding(20)
            }
        }

        // Restore the user's real prefs.
        for (key, value) in saved {
            if let value { store.set(value, forKey: key) }
            else { store.removeObject(forKey: key) }
        }
    }

    // MARK: - Scoped menu-bar proof scenes

    /// Render the scoped-menu-bar captures: the dropdown listing every current
    /// window (5h, 7d, and each scoped per-model window from the seed) and the
    /// pickable icon driver pointed at a scoped window (so the status glyph
    /// itself reflects that window's usage instead of the 5-hour default). The
    /// menu-bar chips + icon-driver preference are toggled per shot and restored
    /// to the default afterward so nothing non-default is left persisted.
    private static func captureScopedMenuBar(container: ModelContainer) async {
        try? FileManager.default.createDirectory(
            at: outputDirectory, withIntermediateDirectories: true)

        // Warm the engine so the dropdown's outlook captions ("limit in N hr")
        // render real answers, matching the live menu.
        let engine = UsageIntelligenceEngine(modelContainer: container)
        await engine.recompute(now: Date())
        screenshotEngine = engine
        for window in NSApp.windows { window.orderOut(nil) }

        // Bar readout: icon + both fixed percents so the glyph and numbers read
        // together above the dropdown.
        PacerSettings.store.set(
            "icon,five_hour_pct,seven_day_pct",
            forKey: PacerSettings.Key.menuBarChips)

        // (1) Dropdown listing every window — icon on Auto (the 5-hour window).
        PacerSettings.store.set(
            MenuBarWindows.autoDriverKey, forKey: PacerSettings.Key.menuBarIconDriver)
        await capture("scoped-menubar-dropdown", width: nil, height: nil, scheme: .light,
                      card: false, container: container) { MenuBarExperience() }
        await capture("scoped-menubar-dropdown-dark", width: nil, height: nil, scheme: .dark,
                      card: false, container: container) { MenuBarExperience() }

        // (2) Pickable icon driver — point the icon at the hottest scoped window
        // (Haiku, 93%, in effect) so the status glyph reflects that window.
        PacerSettings.store.set(
            "weekly_scoped|Haiku|", forKey: PacerSettings.Key.menuBarIconDriver)
        await capture("scoped-menubar-icon-driver", width: nil, height: nil, scheme: .light,
                      card: false, container: container) { MenuBarExperience() }

        // Never leave a non-default driver persisted in the shared suite.
        PacerSettings.store.set(
            MenuBarWindows.autoDriverKey, forKey: PacerSettings.Key.menuBarIconDriver)
    }

    // MARK: - At-the-limit proof scene (issue #125)

    /// Render the menu-bar dropdown with the 5-hour window at **100%**, which
    /// is what issue #125 reported: the three-digit percentage overflows the
    /// gauge and wraps the value column onto two lines.
    ///
    /// Mirrors the reporter's screenshot — 5h at 100, 7d at 50, one scoped
    /// per-model window at 11 — so the fix can be judged against the same
    /// shape it was reported in.
    private static func captureAtLimitScenes() async {
        guard let container = try? PacerStore.makeInMemoryContainer() else {
            log("⚠️ at-limit: container creation failed"); return
        }
        let ctx = ModelContext(container)
        let now = Date()
        seedRateLimits(ctx, now: now)
        seedLayoutScoped(ctx, now: now, scoped: [
            .init(model: "Fable", group: "weekly", pct: 11, active: false, severity: "normal"),
        ])
        // Push the fixed windows to the reported readings. Appended AFTER the
        // trail so these are the latest samples the dropdown reads, and so the
        // seed's own 99 clamp doesn't apply.
        for (window, pct, reset) in [
            ("five_hour", 100.0, now.addingTimeInterval(2 * 3_600)),
            ("seven_day", 50.0, now.addingTimeInterval(3 * 86_400)),
        ] {
            // One second AFTER the trail's last point. At an identical
            // timestamp the ordering between these and the seeded trail is
            // undefined, and the 7-day row rendered 63% in one run and 50% in
            // the next — a scene that doesn't render the same twice can't be
            // before/after evidence.
            ctx.insert(RateLimitSample(
                sampledAt: now.addingTimeInterval(1), window: window,
                usedPercentage: pct, resetsAt: reset, source: "oauth",
                accountId: fixtureLimitAccount))
        }
        do { try ctx.save() } catch { log("⚠️ at-limit: seed save failed: \(error)") }
        // Views already on screen reload off this, not off the save.
        RateLimitWriteSignal.shared.seed(from: ctx)

        let engine = UsageIntelligenceEngine(modelContainer: container)
        await engine.recompute(now: now)
        screenshotEngine = engine
        for window in NSApp.windows { window.orderOut(nil) }

        PacerSettings.store.set(
            "icon,five_hour_pct,seven_day_pct", forKey: PacerSettings.Key.menuBarChips)
        PacerSettings.store.set(
            MenuBarWindows.autoDriverKey, forKey: PacerSettings.Key.menuBarIconDriver)

        await capture("at-limit-dropdown", width: nil, height: nil, scheme: .dark,
                      card: false, container: container) { MenuBarExperience() }
    }

    // MARK: - No-reading proof scenes (#241)

    /// An account Pacer has just seen — created by the login watcher before
    /// any usage reading exists for it — is the active login, while the other
    /// account has a full set of readings. Renders each rate-limit surface for
    /// that state, plus the same surfaces with a genuine 0% reading beside it,
    /// so the two can be told apart:
    ///   - `no-reading-menubar` / `zero-reading-menubar`: the status-item
    ///     label (gauge icon + 5h + 7d chips) and the dropdown;
    ///   - `no-reading-menubar-rings`: the activity-rings icon;
    ///   - `no-reading-pace`: the dashboard's pace card;
    ///   - `no-reading-widget-small` / `-medium`, `zero-reading-widget-medium`:
    ///     the rate-limit gauges widget.
    ///
    /// Sets the active-account mirror, so it refuses to run against real
    /// defaults: launch with `PACER_ISOLATED_DEFAULTS=1`.
    private static func captureNoReadingScenes() async {
        guard PacerPreferences.isTestProcess else {
            log("⚠️ no-reading: run with PACER_ISOLATED_DEFAULTS=1 — this scene sets the active account")
            return
        }
        let seen = fixtureOtherAccountId      // just signed in; no reading
        let other = fixtureActiveAccountId    // signed out of; has readings
        let now = Date()

        func makeContainer(zeroReading: Bool) -> ModelContainer? {
            guard let container = try? PacerStore.makeInMemoryContainer() else { return nil }
            let ctx = ModelContext(container)
            ctx.insert(Account(
                id: other, organizationId: other, displayName: "Acme", isActive: false,
                firstSeenAt: now.addingTimeInterval(-30 * 86_400), lastSeenAt: now,
                subscriptionType: "max", emailAddress: "dev@acme.example",
                latestFiveHourPct: 87, latestSevenDayPct: 64, latestPolledAt: now))
            // What `Account.ensure` makes: identity and label, no readings.
            ctx.insert(Account(
                id: seen, organizationId: seen, displayName: "Globex", isActive: true,
                firstSeenAt: now, lastSeenAt: now, emailAddress: "dev@globex.example"))
            for (window, pct, reset) in [
                ("five_hour", 87.0, now.addingTimeInterval(2 * 3_600)),
                ("seven_day", 64.0, now.addingTimeInterval(3 * 86_400)),
            ] {
                ctx.insert(RateLimitSample(
                    sampledAt: now.addingTimeInterval(-60), window: window,
                    usedPercentage: pct, resetsAt: reset, source: "oauth", accountId: other))
                if zeroReading {
                    ctx.insert(RateLimitSample(
                        sampledAt: now.addingTimeInterval(-30), window: window,
                        usedPercentage: 0, resetsAt: nil, source: "oauth", accountId: seen))
                }
            }
            do { try ctx.save() } catch { log("⚠️ no-reading: seed save failed: \(error)") }
            RateLimitWriteSignal.shared.seed(from: ctx)
            return container
        }

        guard let noReading = makeContainer(zeroReading: false),
              let zeroReading = makeContainer(zeroReading: true) else {
            log("⚠️ no-reading: container creation failed"); return
        }
        UsageScope.shared.republishActiveAccount(seen)
        UsageScope.shared.selectEphemeral(nil)
        screenshotEngine = nil
        for window in NSApp.windows { window.orderOut(nil) }

        let store = PacerSettings.store
        store.set("icon,five_hour_pct,seven_day_pct", forKey: PacerSettings.Key.menuBarChips)
        store.set(MenuBarWindows.autoDriverKey, forKey: PacerSettings.Key.menuBarIconDriver)
        store.set(PacerSettings.MenuBarIconStyle.gaugeNeedle.rawValue,
                  forKey: PacerSettings.Key.menuBarIconStyle)
        await capture("no-reading-menubar", width: nil, height: nil, scheme: .dark,
                      card: false, container: noReading) { MenuBarExperience() }
        await capture("zero-reading-menubar", width: nil, height: nil, scheme: .dark,
                      card: false, container: zeroReading) { MenuBarExperience() }

        store.set("icon", forKey: PacerSettings.Key.menuBarChips)
        store.set(PacerSettings.MenuBarIconStyle.activityRings.rawValue,
                  forKey: PacerSettings.Key.menuBarIconStyle)
        store.set("five_hour,seven_day", forKey: PacerSettings.Key.menuBarRingWindows)
        await capture("no-reading-menubar-rings", width: nil, height: nil, scheme: .dark,
                      card: false, container: noReading) {
            HStack(spacing: 18) {
                Spacer(minLength: 40)
                MenuBarLabel()
            }
            .padding(.horizontal, 16)
            .frame(width: 160, height: 30)
            .background(Color.black.opacity(0.88))
            .clipShape(RoundedRectangle(cornerRadius: 7, style: .continuous))
            .environment(\.colorScheme, .dark)
        }

        await capture("no-reading-pace", width: 1100, height: nil, scheme: .dark,
                      card: true, container: noReading) { PaceChartCard() }

        let empty = PaceGaugesEntry(date: now, fiveHour: nil, sevenDay: nil,
                                    primaryKey: "five_hour", secondaryKey: "seven_day")
        let zero = PaceGaugesEntry(date: now, fiveHour: .init(usedPct: 0, resetsAt: nil),
                                   sevenDay: .init(usedPct: 0, resetsAt: nil),
                                   primaryKey: "five_hour", secondaryKey: "seven_day")
        await captureWidgetTile("no-reading-widget-small", w: 158, h: 158) {
            PaceGaugesWidgetView(entry: empty, forcedFamily: .systemSmall)
        }
        await captureWidgetTile("no-reading-widget-medium", w: 348, h: 158) {
            PaceGaugesWidgetView(entry: empty, forcedFamily: .systemMedium)
        }
        await captureWidgetTile("zero-reading-widget-medium", w: 348, h: 158) {
            PaceGaugesWidgetView(entry: zero, forcedFamily: .systemMedium)
        }
    }

    // MARK: - Menu-bar-polish proof scenes

    /// Render the menu-bar-polish captures:
    ///   - `menubar-polish-rings-2` / `-3`: the `.activityRings` icon with a
    ///     2-window (5h+7d, the default) and a 3-window (5h+7d+Haiku) set —
    ///     the real `MenuBarLabel` at status-item size plus an enlarged swatch
    ///     and per-ring legend.
    ///   - `menubar-polish-settings-driver`: the Menu-bar settings card with a
    ///     single-glyph style, so the explicit driver picker shows (no "Auto"),
    ///     pointed at a scoped window (fallback note visible).
    ///   - `menubar-polish-settings-rings`: the same card with the Activity-rings
    ///     style, so the ring-window picker shows (2 selected + add affordance).
    ///
    /// Snapshots and restores the touched prefs so nothing non-default is left
    /// persisted in the shared suite.
    private static func captureMenuBarPolish(container: ModelContainer) async {
        try? FileManager.default.createDirectory(
            at: outputDirectory, withIntermediateDirectories: true)

        let engine = UsageIntelligenceEngine(modelContainer: container)
        await engine.recompute(now: Date())
        screenshotEngine = engine
        for window in NSApp.windows { window.orderOut(nil) }

        let store = PacerSettings.store
        let keys = [
            PacerSettings.Key.menuBarChips,
            PacerSettings.Key.menuBarIconStyle,
            PacerSettings.Key.menuBarIconDriver,
            PacerSettings.Key.menuBarRingWindows,
        ]
        let saved: [String: Any?] = Dictionary(uniqueKeysWithValues: keys.map { ($0, store.object(forKey: $0)) })
        defer {
            for (key, value) in saved {
                if let value { store.set(value, forKey: key) } else { store.removeObject(forKey: key) }
            }
        }

        // The rings icon reads the store: activity-rings style, icon chip on.
        store.set("icon", forKey: PacerSettings.Key.menuBarChips)
        store.set(PacerSettings.MenuBarIconStyle.activityRings.rawValue, forKey: PacerSettings.Key.menuBarIconStyle)

        // (1) Two-ring default (outer 5h ≈32%, inner 7d ≈62%).
        store.set("five_hour,seven_day", forKey: PacerSettings.Key.menuBarRingWindows)
        await capture("menubar-polish-rings-2", width: nil, height: nil, scheme: .light,
                      card: true, container: container) {
            RingIconMock(title: "Activity rings — 2 windows",
                         windows: [("5-hour", 32), ("7-day", 62)])
        }

        // (2) Three-ring set (adds the hottest scoped window, Haiku 93%).
        store.set("five_hour,seven_day,weekly_scoped|Haiku|", forKey: PacerSettings.Key.menuBarRingWindows)
        await capture("menubar-polish-rings-3", width: nil, height: nil, scheme: .light,
                      card: true, container: container) {
            RingIconMock(title: "Activity rings — 3 windows",
                         windows: [("5-hour", 32), ("7-day", 62), ("Haiku", 93)])
        }

        // (3) Settings card — explicit driver picker (single-glyph style), driver
        // pointed at a scoped window so the fallback note shows.
        store.set("icon,five_hour_pct", forKey: PacerSettings.Key.menuBarChips)
        store.set(PacerSettings.MenuBarIconStyle.gaugeNeedle.rawValue, forKey: PacerSettings.Key.menuBarIconStyle)
        store.set("weekly_scoped|Haiku|", forKey: PacerSettings.Key.menuBarIconDriver)
        await capture("menubar-polish-settings-driver", width: 620, height: nil, scheme: .light,
                      card: true, container: container) {
            MenuBarSettingsMock()
        }

        // (4) Settings card — ring-window picker (activity-rings style), 2 rings
        // selected so the add affordance is visible too.
        store.set(PacerSettings.MenuBarIconStyle.activityRings.rawValue, forKey: PacerSettings.Key.menuBarIconStyle)
        store.set("five_hour,seven_day", forKey: PacerSettings.Key.menuBarRingWindows)
        await capture("menubar-polish-settings-rings", width: 620, height: nil, scheme: .light,
                      card: true, container: container) {
            MenuBarSettingsMock()
        }
    }

    // MARK: - Scoped menu-bar-chip proof scenes

    /// Render the scoped-menu-bar-chip captures:
    ///   - `menubar-chips-label` / `-dark`: the whole menu-bar experience with a
    ///     scoped per-model window chip in the status-item label — the label
    ///     reads "5h 32%  Fable 49%" (icon + 5-hour % + the "Fable" scoped
    ///     window chip), with the dropdown beneath.
    ///   - `menubar-chips-settings` / `-dark`: the Menu-bar settings card with a
    ///     scoped chip enabled (Fable, live) plus a dormant one (Cowork, not in
    ///     the current poll ⇒ "paused"), and the live scoped windows (Haiku /
    ///     Opus / Sonnet) offered in the Add list.
    ///
    /// Snapshots and restores the touched prefs so nothing non-default is left
    /// persisted in the shared suite.
    private static func captureMenuBarChips(container: ModelContainer) async {
        try? FileManager.default.createDirectory(
            at: outputDirectory, withIntermediateDirectories: true)

        // Warm the engine so the dropdown's outlook captions render real
        // answers, matching the live menu.
        let engine = UsageIntelligenceEngine(modelContainer: container)
        await engine.recompute(now: Date())
        screenshotEngine = engine
        for window in NSApp.windows { window.orderOut(nil) }

        let store = PacerSettings.store
        let keys = [
            PacerSettings.Key.menuBarChips,
            PacerSettings.Key.menuBarIconStyle,
            PacerSettings.Key.menuBarIconDriver,
        ]
        let saved: [String: Any?] = Dictionary(uniqueKeysWithValues: keys.map { ($0, store.object(forKey: $0)) })
        defer {
            for (key, value) in saved {
                if let value { store.set(value, forKey: key) } else { store.removeObject(forKey: key) }
            }
        }
        // Gauge icon painted by the 5-hour window (the default driver).
        store.set(PacerSettings.MenuBarIconStyle.gaugeNeedle.rawValue, forKey: PacerSettings.Key.menuBarIconStyle)
        store.set(MenuBarWindows.defaultDriverKey, forKey: PacerSettings.Key.menuBarIconDriver)

        // (1) Label with a scoped chip: icon + 5-hour % + the "Fable" scoped
        // window chip ⇒ "5h 32%  Fable 49%" (5h prefixed because a named chip
        // is alongside it).
        store.set("icon,five_hour_pct,scoped_pct:weekly_scoped|Fable|",
                  forKey: PacerSettings.Key.menuBarChips)
        await capture("menubar-chips-label", width: nil, height: nil, scheme: .light,
                      card: false, container: container) { MenuBarExperience() }
        await capture("menubar-chips-label-dark", width: nil, height: nil, scheme: .dark,
                      card: false, container: container) { MenuBarExperience() }

        // (2) Settings card: Fable enabled (live) + Cowork enabled (dormant —
        // not in the seeded poll ⇒ "paused"), the rest of the scoped windows in
        // the Add list.
        store.set("icon,five_hour_pct,scoped_pct:weekly_scoped|Fable|,scoped_pct:weekly_scoped|Cowork|",
                  forKey: PacerSettings.Key.menuBarChips)
        await capture("menubar-chips-settings", width: 620, height: nil, scheme: .light,
                      card: true, container: container) { MenuBarSettingsMock() }
        await capture("menubar-chips-settings-dark", width: 620, height: nil, scheme: .dark,
                      card: true, container: container) { MenuBarSettingsMock() }
    }

    // MARK: - Pace-layout proof scenes

    /// One scoped window to seed for a layout scene.
    private struct LayoutScoped {
        let model: String
        let group: String     // "session" / "weekly" (drives the ordering side)
        let pct: Double
        let active: Bool
        let severity: String
    }

    /// Render the `pace-layout-*` proof captures for the pace-card layout work:
    /// the two-window (unchanged 5h/7d) case, the session-vs-weekly sort with
    /// the heroes glued in the middle, the 4/5/6-window balancing (2+2 / 3+2 /
    /// 3+3 at a width that fits three across), and a narrow-width capture that
    /// drops to two columns (2+2+2). Each scene seeds its own tiny in-memory
    /// container so the window count is controlled independent of the shared
    /// marketing seed. Widths are chosen against the card's 20pt padding so the
    /// grid's content width lands three-across at 940 and two-across at 640.
    private static func captureLayoutScenes() async {
        // Weekly-only ladders for the balance proofs (hottest first, one active
        // + elevated to exercise the dot + severity chip).
        let w4: [LayoutScoped] = [
            .init(model: "Haiku", group: "weekly", pct: 93, active: true,  severity: "warning"),
            .init(model: "Opus",  group: "weekly", pct: 84, active: false, severity: "normal"),
        ]
        let w5 = w4 + [.init(model: "Fable",  group: "weekly", pct: 49, active: false, severity: "normal")]
        let w6 = w5 + [.init(model: "Sonnet", group: "weekly", pct: 22, active: false, severity: "normal")]

        // (a) exactly 5h + 7d — the unchanged two-column HStack.
        await captureLayoutScene("pace-layout-2-fixed", width: 940, scoped: [])
        // (b) sort: one session-scoped + one weekly-scoped ⇒ [Fable, 5h, 7d, Opus].
        await captureLayoutScene("pace-layout-sort", width: 940, scoped: [
            .init(model: "Fable", group: "session", pct: 44, active: false, severity: "normal"),
            .init(model: "Opus",  group: "weekly",  pct: 68, active: true,  severity: "warning"),
        ])
        // (c) balance at a width that fits three across: 4→2+2, 5→3+2, 6→3+3.
        await captureLayoutScene("pace-layout-4", width: 940, scoped: w4)
        await captureLayoutScene("pace-layout-5", width: 940, scoped: w5)
        await captureLayoutScene("pace-layout-6", width: 940, scoped: w6)
        // (d) narrow width — same six windows drop to two columns (2+2+2).
        await captureLayoutScene("pace-layout-narrow", width: 640, scoped: w6)
    }

    /// Seed a fresh in-memory container with the fixed 5h/7d trail plus the
    /// given scoped windows, warm an engine over it, and capture `PaceChartCard`
    /// at `width`. Swaps `screenshotEngine` to this scene's engine for the
    /// capture so the columns forecast against their own data.
    private static func captureLayoutScene(_ name: String, width: CGFloat, scoped: [LayoutScoped]) async {
        guard let container = try? PacerStore.makeInMemoryContainer() else {
            log("⚠️ \(name): container creation failed"); return
        }
        let ctx = ModelContext(container)
        let now = Date()
        seedRateLimits(ctx, now: now)
        seedLayoutScoped(ctx, now: now, scoped: scoped)
        do { try ctx.save() } catch { log("⚠️ \(name): seed save failed: \(error)") }
        // Views already on screen reload off this, not off the save.
        RateLimitWriteSignal.shared.seed(from: ctx)

        let engine = UsageIntelligenceEngine(modelContainer: container)
        await engine.recompute(now: now)
        let previous = screenshotEngine
        screenshotEngine = engine
        await capture(name, width: width, height: nil, scheme: .light,
                      card: true, container: container) { PaceChartCard() }
        screenshotEngine = previous
    }

    // MARK: - Scoped-history proof scene

    /// Render the `scoped-history-*` proof capture for the scoped pace line.
    ///
    /// Every other seeder writes scoped rows the *tidy* way — one row an hour
    /// with a byte-identical `resetsAt` on all of them. The real server is
    /// neither: it is polled about once a minute (adaptive polling, #120) and
    /// its `resets_at` jitters by a few hundred milliseconds from poll to poll,
    /// so a single weekly cycle carries a couple thousand rows with a couple
    /// thousand *distinct* reset instants. Both properties matter — an exact
    /// `resetsAt ==` cycle filter drops the whole history, and a small row cap
    /// clips the tail to the last few hours — so this scene seeds them and
    /// captures the pace card as the regression proof for both.
    private static func captureScopedHistoryScenes() async {
        await captureScopedHistoryScene("scoped-history-fable", width: 940)
    }

    private static func captureScopedHistoryScene(_ name: String, width: CGFloat) async {
        guard let container = try? PacerStore.makeInMemoryContainer() else {
            log("⚠️ \(name): container creation failed"); return
        }
        let ctx = ModelContext(container)
        let now = Date()
        seedRateLimits(ctx, now: now)
        seedRealisticScoped(ctx, now: now)
        do { try ctx.save() } catch { log("⚠️ \(name): seed save failed: \(error)") }
        // Views already on screen reload off this, not off the save.
        RateLimitWriteSignal.shared.seed(from: ctx)

        let engine = UsageIntelligenceEngine(modelContainer: container)
        await engine.recompute(now: now)
        let previous = screenshotEngine
        screenshotEngine = engine
        await capture(name, width: width, height: nil, scheme: .dark,
                      card: true, container: container) { PaceChartCard() }
        screenshotEngine = previous
    }

    /// Seed one scoped weekly window (plus the two account-wide rows that ride
    /// along in every real `limits[]` response) at the real poll cadence and
    /// with the real sub-second `resets_at` jitter. ~22% into the cycle, a
    /// bursty monotone climb to 15% — i.e. the shape of the chart that exposed
    /// the bug.
    private static func seedRealisticScoped(_ ctx: ModelContext, now: Date) {
        let duration: TimeInterval = 7 * 86_400
        let elapsedFraction = 0.22
        let cycleStart = now.addingTimeInterval(-duration * elapsedFraction)
        let resetsAt = cycleStart.addingTimeInterval(duration)
        // Real cadence: adaptive polling settles around one call a minute.
        let interval: TimeInterval = 55
        let sessionReset = now.addingTimeInterval(2 * 3_600 + 19 * 60)

        var t = cycleStart
        var i = 0
        var scopedLast = 0.0
        while t <= now {
            // Sub-second reset jitter — the server re-serializes `resets_at`
            // per response, so consecutive polls disagree in the milliseconds.
            let jitter = (noise(i &* 31) - 0.5)
            let scopedReset = resetsAt.addingTimeInterval(jitter)
            let frac = t.timeIntervalSince(cycleStart) / (now.timeIntervalSince(cycleStart))
            // Bursty: two working sessions separated by a quiet stretch.
            let shape = frac < 0.35 ? frac * 1.7
                      : frac < 0.62 ? 0.60 + (frac - 0.35) * 0.25
                      : 0.67 + (frac - 0.62) * 0.87
            var pct = (15.0 * shape).rounded()
            pct = max(scopedLast, pct)
            scopedLast = pct
            ctx.insert(UsageLimitSample(
                sampledAt: t, identity: "weekly_scoped|Fable|", kind: "weekly_scoped",
                group: "weekly", label: "Fable", percent: pct, resetsAt: scopedReset,
                severity: "normal", isActive: true,
                modelId: nil, modelDisplayName: "Fable", surface: nil, source: "oauth", accountId: fixtureLimitAccount))
            // The account-wide rows every poll also carries — they share the
            // row budget with the scoped window, which is what made a flat
            // fetch cap clip the scoped tail so aggressively.
            ctx.insert(UsageLimitSample(
                sampledAt: t, identity: "session||", kind: "session", group: "session",
                label: "All models", percent: 39, resetsAt: sessionReset.addingTimeInterval(jitter),
                severity: "normal", isActive: false,
                modelId: nil, modelDisplayName: nil, surface: nil, source: "oauth", accountId: fixtureLimitAccount))
            ctx.insert(UsageLimitSample(
                sampledAt: t, identity: "weekly_all||", kind: "weekly_all", group: "weekly",
                label: "All models", percent: 71, resetsAt: resetsAt.addingTimeInterval(jitter),
                severity: "normal", isActive: false,
                modelId: nil, modelDisplayName: nil, surface: nil, source: "oauth", accountId: fixtureLimitAccount))
            t = t.addingTimeInterval(interval)
            i += 1
        }
    }

    // MARK: - Widget window-picker proof scenes

    /// Render the `widget-picker-*` mockups for the dynamic window-selection
    /// work: the small family showing a single scoped window (Fable), the
    /// medium family showing 5h+7d and 5h+Fable (the unchanged two-card layout
    /// with a swappable second card), and the large family (unchanged
    /// all-windows view). Entries are hand-built with the primary/secondary
    /// keys the "Edit Widget" sheet would store, since the headless harness
    /// can't drive the App-Intents configuration sheet directly.
    private static func captureWidgetPickerScenes() async {
        await captureWidgetTile("widget-picker-small-scoped", w: 158, h: 158) {
            PaceChartWidgetView(
                entry: WidgetFixtures.paceChartPicker(primaryKey: WidgetFixtures.fableKey, secondaryKey: "seven_day"),
                forcedFamily: .systemSmall)
        }
        await captureWidgetTile("widget-picker-medium-5h-7d", w: 348, h: 158) {
            PaceChartWidgetView(
                entry: WidgetFixtures.paceChartPicker(primaryKey: "five_hour", secondaryKey: "seven_day"),
                forcedFamily: .systemMedium)
        }
        await captureWidgetTile("widget-picker-medium-5h-fable", w: 348, h: 158) {
            PaceChartWidgetView(
                entry: WidgetFixtures.paceChartPicker(primaryKey: "five_hour", secondaryKey: WidgetFixtures.fableKey),
                forcedFamily: .systemMedium)
        }
        await captureWidgetTile("widget-picker-large", w: 340, h: 384) {
            PaceChartWidgetView(entry: WidgetFixtures.paceChartScopedLarge, forcedFamily: .systemLarge)
        }
    }

    /// Frame a single widget view like the desktop (card fill, rounded corners,
    /// soft shadow on a transparent margin) and capture it at native size. The
    /// widget views take hand-built entries and never read the store, so any
    /// in-memory container satisfies the `capture` driver's `.modelContainer`.
    private static func captureWidgetTile(
        _ name: String, w: CGFloat, h: CGFloat,
        @ViewBuilder _ content: () -> some View
    ) async {
        guard let container = try? PacerStore.makeInMemoryContainer() else {
            log("⚠️ \(name): container creation failed"); return
        }
        let tile = content()
            .frame(width: w, height: h)
            .background(PacerDesign.cardBackground)
            .clipShape(RoundedRectangle(cornerRadius: 22, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 22, style: .continuous)
                    .strokeBorder(Color.primary.opacity(0.06), lineWidth: 1)
            )
            .shadow(color: .black.opacity(0.20), radius: 14, x: 0, y: 7)
        await capture(name, width: nil, height: nil, scheme: .light,
                      card: false, container: container) { tile }
    }

    /// Seed a full current-cycle history (a monotone concave climb to `pct`)
    /// for each scoped window, plus a `now`-anchored latest-batch row, mirroring
    /// `seedUsageLimits` but for an arbitrary session/weekly set.
    private static func seedLayoutScoped(_ ctx: ModelContext, now: Date, scoped: [LayoutScoped]) {
        for (idx, s) in scoped.enumerated() {
            // Fully qualified: a private `ScreenshotMode.WindowSpec` shadows the
            // PacerCore type inside this file.
            let duration = PacerCore.WindowSpec.scopedDuration(group: s.group)
            // Reset offsets: session +2h19m (8_340s), weekly +2d4h (187_200s).
            let isSession = s.group.lowercased() == "session"
            let resetOffset: TimeInterval = isSession ? 8_340 : 187_200
            let reset = now.addingTimeInterval(resetOffset)
            let kind = "\(s.group)_scoped"
            let identity = "\(kind)|\(s.model)|"
            let cycleStart = reset.addingTimeInterval(-duration)
            let elapsed = max(1, now.timeIntervalSince(cycleStart))
            let interval = duration / 60
            func insert(at t: Date, pct: Double) {
                ctx.insert(UsageLimitSample(
                    sampledAt: t, identity: identity, kind: kind, group: s.group,
                    label: s.model, percent: pct, resetsAt: reset,
                    severity: s.severity, isActive: s.active,
                    modelId: nil, modelDisplayName: s.model, surface: nil, source: "oauth", accountId: fixtureLimitAccount))
            }
            var t = cycleStart
            var i = 0
            var last = 0.0
            while t < now {
                let frac = max(0, min(1, t.timeIntervalSince(cycleStart) / elapsed))
                var pct = s.pct * (frac * (1.08 - 0.08 * frac))
                if frac > 0.02, frac < 0.98 { pct += noise(i &* 13 &+ idx &* 7) * 1.2 }
                pct = max(last, min(s.pct, pct))
                last = pct
                insert(at: t, pct: pct)
                t = t.addingTimeInterval(interval)
                i += 1
            }
            insert(at: now, pct: s.pct)
        }
    }

    /// Host `content` in an off-screen window, let the SwiftUI lifecycle
    /// run, then snapshot it to a PNG with transparency preserved.
    ///
    /// `card: true` frames the content like a macOS window screenshot —
    /// an opaque window-colored backing (which is also what keeps
    /// dark-mode white text from ghosting against a transparent backing),
    /// rounded corners, a hairline border, and a drop shadow on a
    /// transparent margin. `card: false` renders the content as-is on a
    /// transparent canvas (for views that decorate themselves, like the
    /// widget gallery and the status-bar readout).
    ///
    /// `nil` for `width`/`height` means "size to the content's intrinsic
    /// dimension" (measured via `fittingSize`).
    private static func capture(
        _ name: String,
        width: CGFloat?,
        height: CGFloat?,
        scheme: ColorScheme,
        card: Bool,
        cornerRadius: CGFloat = 14,
        /// What shows through a view with no background of its own. Cards sit
        /// on the page behind grouped content; a sheet sits on the window
        /// background, which is what the app puts behind the collection
        /// sheets — `underPageBackgroundColor` there rendered them as a flat
        /// grey slab on the CI runner.
        backdrop: NSColor = .underPageBackgroundColor,
        container: ModelContainer,
        @ViewBuilder _ content: () -> some View
    ) async {
        let margin: CGFloat = card ? 56 : 28
        // Both engine keys. Views migrated to the per-scope `EngineHost`
        // during the account work and the scenes only ever set the older
        // single-engine key, so their forecasts quietly disappeared. Preseeded
        // so the host uses this scene's already-fitted engine rather than
        // warming a fresh one against a capture deadline.
        //
        // With an active account in the fixture, its own engine too, fitted
        // here: the all-accounts engine fits no rate limits while an account
        // is active (#303), so the menu bar's "all accounts" captions come
        // from `EngineHost.rateLimitEngine`, and a lazily warmed one would race
        // the capture.
        var preseeded: [EngineScope: UsageIntelligenceEngine] = [:]
        let active = Account.activeId(in: ModelContext(container))
        if let screenshotEngine {
            preseeded[.allAccounts] = screenshotEngine
            if let active {
                let accountEngine = UsageIntelligenceEngine(modelContainer: container)
                await accountEngine.adopt(scope: .account(active))
                await accountEngine.recompute(now: Date())
                preseeded[.account(active)] = accountEngine
            }
        }
        let host = preseeded.isEmpty ? nil
            : EngineHost(container: container, preseeded: preseeded, activeAccountId: active)
        let inner = content()
            .modelContainer(container)
            .environment(\.usageEngine, screenshotEngine)
            .environment(\.usageEngines, host)
            .frame(width: width, height: height)

        let framed = AnyView(inner)

        let decorated: AnyView
        if card {
            decorated = AnyView(
                framed
                    // `underPageBackgroundColor`, not `windowBackgroundColor`.
                    // The latter now resolves to exactly the card fill on
                    // macOS 26+, so every screenshot rendered cards onto a
                    // canvas of their own colour and the card edges vanished —
                    // the renders looked flatter than the running app, which
                    // paints a material here and still separates. This is the
                    // semantic "surface behind grouped content" and stays
                    // distinct in both appearances.
                    .background(Color(nsColor: backdrop))
                    .clipShape(RoundedRectangle(cornerRadius: cornerRadius, style: .continuous))
                    .overlay(
                        RoundedRectangle(cornerRadius: cornerRadius, style: .continuous)
                            .strokeBorder(Color.primary.opacity(0.08), lineWidth: 1)
                    )
                    .shadow(color: .black.opacity(0.28), radius: 24, x: 0, y: 12)
            )
        } else {
            decorated = framed
        }
        let root = AnyView(decorated.padding(margin).preferredColorScheme(scheme))

        // Scenes write the menu-bar settings they draw just before capturing;
        // the label reads them through a watch that lands a moment later
        // (`MenuBarLabelSettings`), so read them now, before anything is
        // measured at the old size.
        MenuBarLabelSettings.shared.reloadNow()

        // Always size from the SwiftUI ideal size — accounts for the
        // titlebar and any intrinsic (nil) dimension without per-scene math.
        let hosting = NSHostingView(rootView: root)
        hosting.frame = NSRect(x: 0, y: 0, width: 5000, height: 5000)
        hosting.layoutSubtreeIfNeeded()
        let fit = hosting.fittingSize
        let finalSize = CGSize(width: ceil(fit.width), height: ceil(fit.height))
        await snapshot(hosting, size: finalSize, name: name, scheme: scheme)
    }

    /// Realize `hosting` in an off-screen, never-activated, non-opaque
    /// window (so transparency is preserved), let the SwiftUI lifecycle
    /// run, then write a PNG.
    private static func snapshot(
        _ hosting: NSHostingView<AnyView>, size: CGSize, name: String, scheme: ColorScheme
    ) async {
        hosting.frame = NSRect(origin: .zero, size: size)
        let window = NSWindow(
            contentRect: NSRect(x: -60_000, y: -60_000, width: size.width, height: size.height),
            styleMask: [.borderless], backing: .buffered, defer: false
        )
        window.isReleasedWhenClosed = false
        window.isOpaque = false
        window.backgroundColor = .clear
        window.appearance = NSAppearance(named: scheme == .dark ? .darkAqua : .aqua)
        window.contentView = hosting
        window.orderFrontRegardless()

        // Spin the run loop so SwiftUI mounts, @Query fetches land, the
        // @State scan-tick caches refresh, and Charts lay out.
        await settle(seconds: 2.6)
        await OffscreenRenderer.awaitLoads(name)
        hosting.layoutSubtreeIfNeeded()
        hosting.displayIfNeeded()
        await settle(seconds: 1.0)

        guard let rep = hosting.bitmapImageRepForCachingDisplay(in: hosting.bounds) else {
            log("⚠️ could not allocate bitmap for \(name)")
            window.orderOut(nil)
            return
        }
        hosting.cacheDisplay(in: hosting.bounds, to: rep)

        guard let png = rep.representation(using: .png, properties: [:]) else {
            log("⚠️ could not encode PNG for \(name)")
            window.orderOut(nil)
            return
        }
        do {
            try png.write(to: outputDirectory.appendingPathComponent("\(name).png"))
            log("✓ \(name).png (\(rep.pixelsWide)×\(rep.pixelsHigh))")
        } catch {
            log("⚠️ write failed for \(name): \(error)")
        }
        window.orderOut(nil)
    }

    // MARK: - Real-window scenes (#128)

    /// The app's dashboard window, kept by `captureAll` for the window scenes.
    @MainActor private static var sceneWindow: NSWindow?
    /// The fixture store the scene window shows, for views the run hosts itself.
    @MainActor private static var sceneContainer: ModelContainer?

    /// The collection the Projects tab opens scoped to — nil except while the
    /// `projects-collections-scoped` scene renders. A static, not an
    /// environment value, because the real window's environment is `PacerApp`'s
    /// rather than the harness's; `ContentView` reads it when it builds the tab.
    @MainActor static var projectsInitialScope: String?

    /// This run photographs the app's real window (a README run with the
    /// capture helper), rather than only rendering views off-screen.
    static var capturesRealWindow: Bool {
        isActive && !LiveRenderMode.isActive && captureDirectory != nil
    }

    /// On a CI runner the window is made key — colour traffic lights — which
    /// means activating the app. Never anywhere else.
    static var activatesForCapture: Bool {
        capturesRealWindow && ProcessInfo.processInfo.environment["CI"] == "true"
    }

    /// True for a window placed by `place` beneath the desktop picture —
    /// covered on every display, so the one place a local run may show it.
    @MainActor static func isBeneathWallpaper(_ window: NSWindow) -> Bool {
        window.level.rawValue < Int(CGWindowLevelForKey(.desktopWindow))
    }

    /// Where `bin/pacer-screenshot-capture.swift` listens for requests. Set by
    /// `make screenshots`, which starts it; without it there is nothing to
    /// capture a window with, and the window scenes fail.
    private static var captureDirectory: URL? {
        guard let dir = ProcessInfo.processInfo.environment["PACER_SCREENSHOT_CAPTURE_DIR"],
              !dir.isEmpty else { return nil }
        return URL(fileURLWithPath: dir, isDirectory: true)
    }

    /// Render a window scene in the app's **real** window and have the capture
    /// helper photograph it through the window server.
    ///
    /// This replaces `MacWindowChrome`, a hand-drawn title bar that drifted
    /// from the real one six times (see #128) and could not draw what macOS
    /// composites — the toolbar capsules, vibrant label colours, the shadow.
    /// Everything in the frame is now the shipped window: `ContentView` inside
    /// `Window("Pacer", id: "main")`, over this run's fixture container.
    @MainActor
    private static func captureRealWindow(
        _ name: String, size: CGSize, scheme: ColorScheme,
        tab: ContentView.Destination, projectsScope: String? = nil,
        /// A README that only ever shows the sidebar open hides that it can be
        /// closed. (Narrowing was tried: the sidebar's minimum is its widest
        /// label, so a "narrow" one looked the same as a normal one.)
        sidebarHidden: Bool = false,
        /// Put one of the Projects tab's Collections sheets on the window first;
        /// the capture is the window with it attached.
        sheet: CollectionsSheet? = nil,
        /// Crop the window to the view `LayoutShiftProbe` names this (plus a
        /// margin of the window around it) — one card, still the real window.
        crop: String? = nil
    ) async {
        guard let window = sceneWindow else { note("capture \(name): the app made no scene window"); return }
        guard let dir = captureDirectory else {
            note("capture \(name): no capture helper — run through `make screenshots`")
            return
        }
        // App-wide, not just the window's: the scene's SwiftUI content follows
        // the app's appearance and ignored `window.appearance`, so every scene
        // came out in whatever the machine was set to — the CI "dark" dashboard
        // was light, and a local "light" one dark.
        let appearance = NSAppearance(named: scheme == .dark ? .darkAqua : .aqua)
        NSApp.appearance = appearance
        window.appearance = appearance
        guard await place(window, size: size, captureDirectory: dir) else {
            note("capture \(name): could not place the window where it can be captured unseen")
            return
        }
        // Leave the tab and come back, always, once the window is on screen.
        // Projects reads its scope when the tab is built; and SwiftUI attaches
        // the toolbar and navigation title on an update after the window's
        // first appearance — the first scene, already on its tab, had none and
        // captured a bare "Pacer" title bar with no toolbar.
        projectsInitialScope = projectsScope
        // The Projects filter and search outlive the view now (they survive the
        // midnight rebuild), so each scene sets them outright rather than
        // inheriting the previous scene's.
        ProjectsPageState.shared.collectionFilter = projectsScope ?? ""
        ProjectsPageState.shared.searchText = ""
        let away: ContentView.Destination = tab == .settings ? .dashboard : .settings
        NotificationCenter.default.post(name: .pacerSelectDestination, object: away)
        await settle(seconds: 0.3)
        NotificationCenter.default.post(name: .pacerSelectDestination, object: tab)
        NotificationCenter.default.post(name: .pacerScreenshotSidebar, object: sidebarHidden)
        // SwiftUI attaches the toolbar and the navigation title when the window
        // is ordered in — but not on the first order-in after launch, since the
        // run orders the scene window out while SwiftUI is still setting it up.
        // Neither a tab switch nor an appearance change brings it; ordering out
        // and back in does. Without this the first scene of every run captured
        // a bare "Pacer" title bar with no toolbar.
        if window.toolbar == nil {
            window.orderOut(nil)
            await settle(seconds: 0.3)
            guard await place(window, size: size, captureDirectory: dir) else {
                note("capture \(name): could not re-place the window")
                return
            }
        }
        let attachDeadline = Deadline(seconds: 5)
        while !attachDeadline.passed, window.toolbar == nil || window.title == "Pacer" {
            await settle(seconds: 0.1)
        }
        // As long as the view-snapshot path waits: SwiftUI mounts, @Query
        // fetches land, caches refresh, Charts lay out, the engine answers.
        await settle(seconds: 3.6)
        await OffscreenRenderer.awaitLoads(name)

        log("\(name): title=\"\(window.title)\" subtitle=\"\(window.subtitle)\" toolbar=\(window.toolbar.map { "\($0.items.count) item(s), visible \($0.isVisible)" } ?? "none") style=\(window.toolbarStyle.rawValue) key=\(window.isKeyWindow) policy=\(NSApp.activationPolicy().rawValue)")
        var sheets: [NSWindow] = []
        if let sheet {
            guard let container = sceneContainer else {
                note("capture \(name): no scene container"); window.orderOut(nil); return
            }
            sheets = presentCollectionsSheets(sheet, on: window, container: container)
            await settle(seconds: 1.5)   // the sheet's slide-in, and its content
            // The capture is still the window, not the sheet: the window server
            // captures a window with its attached sheets, and asked for the
            // sheet it returned that same composite squeezed to the sheet's size.
            guard let top = sheets.last, top.isSheet, top.sheetParent != nil else {
                note("capture \(name): the sheet did not attach")
                closeSheets(sheets); window.orderOut(nil); return
            }
        }
        let png = outputDirectory.appendingPathComponent("\(name).png")
        let failed = dir.appendingPathComponent("\(name).failed")
        try? FileManager.default.removeItem(at: png)
        try? FileManager.default.removeItem(at: failed)
        var request: [String: Any] = ["windowID": window.windowNumber,
                                      "scale": window.backingScaleFactor,
                                      "png": png.path]
        if let crop {
            guard let frame = viewFrames[crop] else {
                note("capture \(name): no frame recorded for \(crop)")
                window.orderOut(nil)
                return
            }
            let bounds = CGRect(origin: .zero, size: window.frame.size)
            let r = frame.insetBy(dx: -16, dy: -16).intersection(bounds).integral
            log("\(name): crop \(crop) \(frame) → \(r) of \(bounds)")
            request["crop"] = [r.minX, r.minY, r.width, r.height]
        }
        if let data = SafeJSON.data(request) {
            // Atomic: the capture helper polls this directory every 100 ms, and
            // a plain write let it read a request half-written — "The data
            // couldn't be read because it isn't in the correct format" — and
            // drop the scene.
            try? data.write(to: dir.appendingPathComponent("\(name).request"), options: .atomic)
        }
        let deadline = Deadline(seconds: 30)
        while !deadline.passed,
              !FileManager.default.fileExists(atPath: png.path),
              !FileManager.default.fileExists(atPath: failed.path) {
            await settle(seconds: 0.1)
        }
        if FileManager.default.fileExists(atPath: png.path) {
            log("✓ \(name).png (real window, @\(Int(window.backingScaleFactor))×)")
        } else {
            let why = (try? String(contentsOf: failed, encoding: .utf8)) ?? "timed out"
            note("capture \(name): \(why)")
        }
        closeSheets(sheets)
        window.orderOut(nil)
    }

    enum CollectionsSheet {
        case manager
        /// The manager with its editor on top, open on this collection — as
        /// "Edit collection" opens it.
        case editor(collectionID: String)
    }

    /// The real Collections views, as real sheets on the real window.
    ///
    /// Why not SwiftUI's `.sheet`, which is how the app opens them: on the
    /// runner, flipping `ProjectsView`'s `showingCollectionsManager` (the state
    /// the "Manage…" button sets) left SwiftUI never even building the sheet's
    /// content — app active, window key, no modal, 10 s. The run moves the
    /// window in and out with AppKit calls, which SwiftUI does not follow. A
    /// SwiftUI sheet on macOS *is* its view in a hosting controller, attached
    /// with `beginSheet`, so this is that, done directly: the same views over
    /// the same store, in the system's own sheet chrome.
    @MainActor private static func presentCollectionsSheets(
        _ sheet: CollectionsSheet, on window: NSWindow, container: ModelContainer
    ) -> [NSWindow] {
        func attach(_ view: some View, to parent: NSWindow) -> NSWindow {
            let host = NSHostingController(rootView: view.modelContainer(container))
            let sheetWindow = NSWindow(contentViewController: host)
            parent.beginSheet(sheetWindow)
            return sheetWindow
        }
        let manager = attach(CollectionsManager(), to: window)
        guard case .editor(let id) = sheet else { return [manager] }
        let context = container.mainContext
        let collections = (try? context.fetch(FetchDescriptor<ProjectCollection>())) ?? []
        guard let collection = collections.first(where: { $0.id == id }) else {
            note("no collection \(id) to edit")
            return [manager]
        }
        // What `CollectionsManager` hands its editor.
        let paths = Set(((try? context.fetch(FetchDescriptor<ProjectDailyAggregate>())) ?? [])
            .map(\.projectPath)
            .filter { $0 != ProjectDailyAggregate.unknownProjectPath })
        let editor = attach(CollectionEditorSheet(
            draft: CollectionEditorDraft(from: collection),
            knownPaths: paths.sorted(),
            otherCollections: collections.filter { $0.id != id }
                .sorted { $0.sortOrder > $1.sortOrder }
                .map { ($0.id, $0.name) },
            onSave: { _ in }
        ), to: manager)
        return [manager, editor]
    }

    @MainActor private static func closeSheets(_ sheets: [NSWindow]) {
        for sheet in sheets.reversed() {
            sheet.sheetParent?.endSheet(sheet)
            sheet.orderOut(nil)
        }
    }

    /// The menu bar with Pacer's real menu open, photographed by the helper.
    ///
    /// Replaces `MenuBarExperience` for the README: a hand-drawn strip of menu
    /// bar with a hand-drawn popover under it — which was not even the right
    /// control. Pacer's dropdown is an `NSMenu` (native chrome, and native
    /// Open / Settings / Quit items the drawing left out), and this opens the
    /// real one on the real status item, over the fixture.
    ///
    /// CI only. It needs the app active — a menu will not open for an inactive
    /// app — and it needs the system menu bar, which cannot be captured without
    /// being on screen. A local preview skips it.
    @MainActor
    private static func captureRealMenuBar(
        _ name: String, dark: Bool, installStatusItem: @MainActor () -> NSStatusItem?
    ) async {
        guard activatesForCapture, let dir = captureDirectory else {
            log("skipping \(name) — the menu bar is captured in CI only")
            return
        }
        // The menu bar follows the *system* appearance, not the app's.
        if dark, !(await helperRequest(dir, "appearance", ["dark": true], timeout: 20)) {
            note("capture \(name): could not switch the system to dark mode")
            return
        }
        NSApp.appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
        guard let item = installStatusItem(), let button = item.button, let menu = item.menu else {
            note("capture \(name): the app made no status item")
            return
        }
        // The menu's content was just built and asked a cold engine once, like
        // the window's cards at launch ("Outlook —" in the first capture).
        NotificationCenter.default.post(name: .pacerEngineDidRecompute, object: nil)
        // Let the label lay out and its @Query fetches and engine answers land.
        await settle(seconds: 3.5)
        await OffscreenRenderer.awaitLoads(name)
        // One open and close first. The menu refreshes its content as it
        // opens, so the very first open shows what it had before — the light
        // image read "Outlook —" where the dark one, taken on a second open,
        // had the projection.
        if !menuWarmed {
            let warm = Timer(timeInterval: 0.6, repeats: false) { _ in menu.cancelTracking() }
            RunLoop.main.add(warm, forMode: .common)
            RunLoop.main.add(warm, forMode: .eventTracking)
            _ = menu.popUp(positioning: nil, at: NSPoint(x: 0, y: button.bounds.height + 4), in: button)
            menuWarmed = true
            await settle(seconds: 2)
        }

        let png = outputDirectory.appendingPathComponent("\(name).png")
        let failed = dir.appendingPathComponent("\(name).failed")
        try? FileManager.default.removeItem(at: png)
        try? FileManager.default.removeItem(at: failed)
        // The rectangle to photograph, in the window server's top-left points:
        // from a margin left of the status item to the display's right edge,
        // and from the top of the screen to a margin under the menu, which
        // drops from the item's left edge. Worked out here rather than found
        // by the helper: on macOS 26 the status item and menu windows are not
        // listed under the app's process, so searching for them failed.
        guard let itemFrame = button.window?.frame, let screen = button.window?.screen else {
            note("capture \(name): the status item has no window")
            return
        }
        // Tight around what the scene is about: the status item and the menu
        // that drops from its left edge, a margin of menu bar and wallpaper
        // around them, and the gap macOS leaves under the bar.
        let mainHeight = NSScreen.screens.first?.frame.height ?? screen.frame.maxY
        let margin: CGFloat = 20
        let left = max(screen.frame.minX, itemFrame.minX - margin)
        let right = min(screen.frame.maxX, max(itemFrame.maxX, itemFrame.minX + menu.size.width) + margin)
        let barTop = mainHeight - screen.frame.maxY
        let height = (screen.frame.maxY - itemFrame.minY) + 12 + menu.size.height + margin
        let request: [String: Any] = ["kind": "menubar",
                                      "rect": [left, barTop, right - left, height],
                                      "png": png.path]
        if let data = SafeJSON.data(request) {
            try? data.write(to: dir.appendingPathComponent("\(name).request"), options: .atomic)
        }
        // Opening the menu runs a tracking loop that does not return until it
        // closes, so the close is scheduled inside that loop: as soon as the
        // helper has the picture, or after a deadline.
        let deadline = Deadline(seconds: 25)
        let closer = Timer(timeInterval: 0.1, repeats: true) { timer in
            if FileManager.default.fileExists(atPath: png.path)
                || FileManager.default.fileExists(atPath: failed.path) || deadline.passed {
                menu.cancelTracking()
                timer.invalidate()
            }
        }
        RunLoop.main.add(closer, forMode: .common)
        RunLoop.main.add(closer, forMode: .eventTracking)
        log("\(name): active \(NSApp.isActive), item window \(button.window.map { "\($0.frame) level \($0.level.rawValue)" } ?? "none")")
        // The status item's own menu presentation — placement (the gap under
        // the bar) and the item's highlight exactly as a click gives them.
        // `popUpStatusItemMenu:` is deprecated, and the modern replacement
        // other menu-bar projects converged on for exactly this ("the click
        // highlights the item but no menu appears") is a real `performClick`
        // (tauri tray-icon 0.25.1, tauri-apps/tao#1324). It was tried here
        // three times on 2026-09-24, each confirmed against the actual CI
        // images rather than just "did a PNG land":
        //   1. `button.performClick(nil)` alone never opened the menu
        //      (`NSMenuDidBeginTrackingNotification` never fired for it).
        //   2. Falling back to `popUpStatusItemMenu:` right after — even
        //      with the button un-highlighted and a 0.3s pause first — came
        //      back with a PNG of an *empty* menu bar: the failed click
        //      hadn't just done nothing, it had left the item unable to
        //      present its menu again.
        //   3. Rebuilding the status item from scratch after the failed
        //      click (a brand new NSStatusItem/NSMenu, carrying no state
        //      from the old one) made no difference either — same empty
        //      result. Whatever `performClick` breaks isn't per-object.
        // So a synthesized `performClick` isn't attempted at all here — on
        // this runner, trying it doesn't just fail to open the menu, it
        // costs the one mechanism that does. `NSMenu.popUp` under the
        // button is the other fallback, if the selector is ever removed,
        // but it puts the menu flush against the bar rather than in the
        // native spot with its gap.
        let statusPopUp = NSSelectorFromString("popUpStatusItemMenu:")
        if item.responds(to: statusPopUp) {
            _ = item.perform(statusPopUp, with: menu)
        } else {
            _ = menu.popUp(positioning: nil, at: NSPoint(x: 0, y: button.bounds.height + 4), in: button)
        }
        closer.invalidate()
        if FileManager.default.fileExists(atPath: png.path) {
            log("✓ \(name).png (real menu bar and menu)")
        } else {
            let why = (try? String(contentsOf: failed, encoding: .utf8)) ?? "the menu did not open"
            note("capture \(name): \(why)")
        }
    }

    @MainActor private static var menuWarmed = false

    /// Ask the capture helper to pin the system clock (or put it back). CI
    /// only, like the menu bar scenes it serves; elsewhere it does nothing and
    /// returns false.
    @MainActor
    private static func pinMenuBarClock(_ pin: Bool) async -> Bool {
        guard activatesForCapture, let dir = captureDirectory else { return false }
        let ok = await helperRequest(dir, "clock", ["pin": pin], timeout: 20)
        if !ok { note("could not \(pin ? "pin" : "restore") the system clock for the menu bar scenes") }
        // The bar re-lays out around the new clock text. Each scene settles
        // again after installing its item; this covers an item that already
        // existed when the clock changed.
        if ok && pin { await settle(seconds: 1) }
        return ok
    }

    /// Ask the capture helper for something and wait for it to be done.
    @MainActor
    private static func helperRequest(
        _ dir: URL, _ kind: String, _ payload: [String: Any], timeout: TimeInterval
    ) async -> Bool {
        let name = "\(kind)-\(UUID().uuidString.prefix(8))"
        var body = payload
        body["kind"] = kind
        body["done"] = dir.appendingPathComponent("\(name).done").path
        guard let data = SafeJSON.data(body) else { return false }
        try? data.write(to: dir.appendingPathComponent("\(name).request"), options: .atomic)
        let deadline = Deadline(seconds: timeout)
        while !deadline.passed {
            if FileManager.default.fileExists(atPath: dir.appendingPathComponent("\(name).done").path) { return true }
            if FileManager.default.fileExists(atPath: dir.appendingPathComponent("\(name).failed").path) { return false }
            await settle(seconds: 0.1)
        }
        return false
    }

    /// Put the window somewhere it can be captured without anyone seeing it.
    ///
    /// - **CI**, where the helper made a 2× virtual display: there, frontmost
    ///   and key, so the traffic lights are in colour. The runner has nobody
    ///   whose focus this could take.
    /// - **A person's Mac** (`make screenshots APPROVED=1`, for previews):
    ///   a level beneath the desktop picture, never activated. The wallpaper
    ///   covers it on every display, so nothing appears; ScreenCaptureKit
    ///   still captures a covered window. It is shown only once the window
    ///   server confirms the wallpaper is above it — AppKit will otherwise
    ///   happily keep a window on screen where it was not meant to be.
    ///   Traffic lights are grey here: only the key window has colour.
    @MainActor
    private static func place(_ window: NSWindow, size: CGSize, captureDirectory dir: URL) async -> Bool {
        let displayFile = dir.appendingPathComponent("display")
        if let raw = try? String(contentsOf: displayFile, encoding: .utf8),
           let id = CGDirectDisplayID(raw.trimmingCharacters(in: .whitespacesAndNewlines)),
           let screen = NSScreen.screens.first(where: {
               ($0.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? CGDirectDisplayID) == id }) {
            window.level = .normal
            window.alphaValue = 1
            window.setFrame(NSRect(x: screen.frame.minX + 60, y: screen.frame.maxY - size.height - 60,
                                   width: size.width, height: size.height), display: true)
            NSApp.setActivationPolicy(.regular)
            NSApp.activate(ignoringOtherApps: true)
            // `orderFrontRegardless` first: straight after the policy change
            // `makeKeyAndOrderFront` alone left the window off screen on the
            // runner — no toolbar, and a capture of whatever its buffer held.
            window.orderFrontRegardless()
            window.makeKeyAndOrderFront(nil)
            await settle(seconds: 0.3)
            if !window.isKeyWindow {
                NSApp.activate(ignoringOtherApps: true)
                window.makeKeyAndOrderFront(nil)
            }
            return window.isVisible
        }

        guard ProcessInfo.processInfo.environment["PACER_SCREENSHOT_LOCAL_APPROVED"] == "1" else { return false }
        // A display the whole window fits on: on a smaller one AppKit shrinks
        // it, and the scene renders at the wrong size.
        let fits = NSScreen.screens.filter {
            $0.visibleFrame.width >= size.width && $0.visibleFrame.height >= size.height }
        guard let screen = fits.max(by: { $0.backingScaleFactor < $1.backingScaleFactor }) else {
            log("⚠️ no display is \(Int(size.width))×\(Int(size.height)) pt or larger")
            return false
        }
        let desktopLevel = Int(CGWindowLevelForKey(.desktopWindow))
        // The wallpaper sits at desktop − 1 and each display's backstop at
        // desktop − 3; between them is covered everywhere and still composited.
        window.level = NSWindow.Level(rawValue: desktopLevel - 2)
        window.alphaValue = 0.001
        let frame = NSRect(x: screen.frame.midX - size.width / 2, y: screen.frame.midY - size.height / 2,
                           width: size.width, height: size.height)
        window.setFrame(frame, display: false)
        window.orderFrontRegardless()
        await settle(seconds: 0.3)   // the order-in reaches the window server on a run-loop turn

        let mainHeight = NSScreen.screens.first?.frame.height ?? 0
        let mine = CGRect(x: window.frame.minX, y: mainHeight - window.frame.maxY,
                          width: window.frame.width, height: window.frame.height)
        let above = CGWindowListCopyWindowInfo([.optionOnScreenAboveWindow], CGWindowID(window.windowNumber))
            as? [[String: Any]] ?? []
        let covered = above.contains { info in
            guard let layer = info[kCGWindowLayer as String] as? Int, layer <= desktopLevel,
                  let bounds = info[kCGWindowBounds as String] as? NSDictionary,
                  let rect = CGRect(dictionaryRepresentation: bounds) else { return false }
            return rect.contains(mine)
        }
        guard covered else {
            window.orderOut(nil)
            log("⚠️ the window was not under the wallpaper — withdrawn before it was shown")
            return false
        }
        window.alphaValue = 1
        return true
    }

    /// Yield to the main run loop for `seconds` without blocking it, so
    /// SwiftUI updates and async fetches can make progress.
    private static func settle(seconds: Double) async {
        try? await Task.sleep(nanoseconds: UInt64(seconds * 1_000_000_000))
    }

    /// A timeout on the monotonic clock. The wall clock stands still for the
    /// whole run (`ScreenshotClock`, #154), so a `Date()` deadline would never
    /// pass and a capture that never answered would hang the run instead of
    /// failing it.
    private struct Deadline {
        let end: ContinuousClock.Instant
        init(seconds: Double) { end = .now + .milliseconds(Int(seconds * 1000)) }
        var passed: Bool { ContinuousClock.now >= end }
    }

    private static func log(_ message: String) {
        // lint:allow stderr-write diagnostic mode only (never the user's app): its output is the terminal that started the run
        FileHandle.standardError.write(Data("[Pacer screenshots] \(message)\n".utf8))
    }
}

// MARK: - Synthetic data

extension ScreenshotMode {
    // Model mix mirrors a real heavy Claude Code user: overwhelmingly
    // Opus, a little Sonnet, a sliver of Haiku.
    // "Today" / session / hourly surfaces use the current flagships.
    private static let opus = "claude-opus-4-8"
    private static let sonnet = "claude-sonnet-5"
    private static let haiku = "claude-haiku-4-5"

    /// A realistic multi-family, multi-version mix for the six-month daily
    /// rollups, so the Models tab (list, share donut, trend) and the
    /// dashboard's per-model card show the curated family/version colors and
    /// pretty names. Each model is "active" over a window of day-offsets from
    /// today (0 = today): newer Opus sub-versions arrive as older ones fade,
    /// Sonnet rolls 4-6 → 5, and Fable/Mythos appear as recent slivers.
    private struct SeedModel { let id: String; let weight: Double; let active: ClosedRange<Int> }
    private static let seedModels: [SeedModel] = [
        SeedModel(id: "claude-opus-4-6",   weight: 0.50, active: 62...150),
        SeedModel(id: "claude-opus-4-7",   weight: 0.80, active: 20...130),
        SeedModel(id: "claude-opus-4-8",   weight: 0.90, active: 0...40),
        SeedModel(id: "claude-sonnet-4-6", weight: 0.10, active: 6...182),
        SeedModel(id: "claude-sonnet-5",   weight: 0.16, active: 0...4),
        SeedModel(id: "claude-haiku-4-5",  weight: 0.05, active: 0...182),
        SeedModel(id: "claude-fable-5",    weight: 0.09, active: 0...30),
        SeedModel(id: "claude-mythos-5",   weight: 0.06, active: 0...16),
    ]

    /// Fill an (in-memory) container with deterministic, healthy-looking
    /// usage so every dashboard / history / menu-bar card renders
    /// populated. All dates are relative to "now" so the time-windowed
    /// `@Query` predicates (today, last 30 days, last six months) match.
    static func seed(into container: ModelContainer) {
        let ctx = ModelContext(container)
        let now = Date()
        let cal = Calendar.current
        let startOfToday = cal.startOfDay(for: now)

        seedDailyAggregates(ctx, startOfToday: startOfToday, cal: cal)
        seedPriorHourly(ctx, startOfToday: startOfToday, cal: cal)
        seedTodayHourly(ctx, today: TokenSample.formatDate(startOfToday), now: now, cal: cal)
        seedRateLimits(ctx, now: now)
        // One tasteful scoped per-model window for the README dashboard / menu-bar
        // / widgets: a weekly "Fable" cap sitting at a healthy ~52% alongside the
        // fixed 5h/7d heroes, so the pace grid shows a scoped column without
        // crowding. (The richer multi-window set stays the default for the gated
        // design-mockup scenes.)
        seedUsageLimits(ctx, now: now, scoped: [("Fable", 52, false, "normal")])
        seedSessions(ctx, now: now)
        seedRecentTokens(ctx, now: now)
        seedCollections(ctx, startOfToday: startOfToday, cal: cal)
        seedAccounts(ctx, now: now)
        seedSecondAccountLimits(ctx, now: now)
        publishAccountTotals(now: now)

        ctx.insert(ClaudeCodeMeta(
            key: ClaudeCodeMetaKey.lastIncrementalScanAt,
            value: iso8601(now)
        ))

        do {
            try ctx.save()
            RateLimitWriteSignal.shared.seed(from: ctx)
            log("seeded synthetic usage")
            // The real window's title and account menu read the fixture's
            // accounts through `AccountList`, which reads on this.
            AccountWriteSignal.post()
        } catch {
            log("⚠️ seed save failed: \(error)")
        }
    }

    /// Today's mid-day cost-so-far. Heavy-but-not-extreme, in the spirit
    /// of a real power user (whose days run higher still).
    private static let todayCost = 124.0

    /// Six months of per-model daily rollups, shaped from real heavy-user
    /// trends: weekday-driven with a Tue/Wed midweek peak and much quieter
    /// weekends, high day-to-day variance, the odd big spike day, and
    /// occasional gap days — so the heatmap and 30-day chart look lived-in.
    private static func seedDailyAggregates(
        _ ctx: ModelContext, startOfToday: Date, cal: Calendar
    ) {
        for d in 0..<182 {
            guard let day = cal.date(byAdding: .day, value: -d, to: startOfToday) else { continue }
            // ~12% gap days (no usage), but today always has data.
            if d != 0 && noise(d &* 7 &+ 5) < 0.12 { continue }

            let ds = TokenSample.formatDate(day)
            let weekday = cal.component(.weekday, from: day)   // 1=Sun … 7=Sat
            let isWeekend = (weekday == 1 || weekday == 7)
            let isMidweek = (weekday == 3 || weekday == 4)     // Tue/Wed peak
            let r = noise(d)
            let ramp = 0.85 + 0.3 * Double(182 - d) / 182.0    // slight recent uptick

            var dayCost = (isWeekend ? 30.0 : 110.0) * (0.55 + 0.9 * r) * ramp
            if isMidweek { dayCost *= 1.25 }
            // Occasional spike day (a long heads-down session).
            if !isWeekend && noise(d &* 13 &+ 1) > 0.94 { dayCost *= 3.0 }
            if d == 0 { dayCost = todayCost }

            // Spread the day's cost across the models active on this day,
            // by weight (Opus-dominant), with a little per-model jitter so
            // the trend has texture rather than flat bands.
            let active = seedModels.filter { $0.active.contains(d) }
            let totalW = active.reduce(0.0) { $0 + $1.weight }
            guard totalW > 0 else { continue }
            for m in active {
                let jitter = 0.8 + 0.4 * noise(d &* 17 &+ m.id.count)
                let cost = dayCost * (m.weight / totalW) * jitter
                if cost >= 0.05 { insertDaily(ctx, date: ds, model: m.id, cost: cost) }
            }
        }
    }

    /// Fake project rollups + a few collections so the Projects ▸
    /// Collections lane, tree, detail, and manager render populated. The
    /// leaf paths are absolute (tilde-expanded) so the folder rule matches
    /// them. Fictional placeholder names only. Demonstrates all three
    /// membership kinds plus overlap (firmware is in Acme Corp via rule
    /// AND Side Projects by hand) and nesting (the Globex client
    /// collection contains Acme Corp).
    private static func seedCollections(
        _ ctx: ModelContext, startOfToday: Date, cal: Calendar
    ) {
        let home = NSHomeDirectory()
        let workRoot = "\(home)/Code/work/acme-corp"
        // (path, per-day cost base)
        let leaves: [(String, Double)] = [
            ("\(workRoot)/api", 16),
            ("\(workRoot)/firmware", 9),
            ("\(workRoot)/web-dashboard", 7),
            ("\(workRoot)/cloud-infra", 5),
            ("\(home)/Code/personal/notes-app", 8),
            ("\(home)/Projects/home-sensors", 4),
            ("\(home)/Code/oss/pacer", 12),
            ("\(home)/Code/personal/dotfiles", 2),
        ]
        // On a CI runner — disposable, and where the README images come from —
        // the folders exist, so the Projects rows don't all carry the "missing"
        // badge a path that isn't on disk gets. Never on a person's Mac.
        if ProcessInfo.processInfo.environment["CI"] == "true" {
            for (path, _) in leaves {
                try? FileManager.default.createDirectory(atPath: path, withIntermediateDirectories: true)
            }
        }
        for (li, leaf) in leaves.enumerated() {
            let (path, base) = leaf
            for d in 0..<42 {
                guard let day = cal.date(byAdding: .day, value: -d, to: startOfToday) else { continue }
                if d != 0 && noise(d &* 11 &+ li &* 3) < 0.18 { continue }   // gap days
                let ds = TokenSample.formatDate(day)
                let cost = base * (0.45 + 1.1 * noise(d &* 7 &+ li))
                let input = Int64(cost * 9_000)
                let output = Int64(cost * 2_400)
                let row = ProjectDailyAggregate(
                    projectPath: path,
                    date: ds,
                    inputTokens: input,
                    outputTokens: output,
                    cacheReadTokens: input * 6,
                    totalCostUSD: cost,
                    sessionCount: 1 + Int(noise(d &+ li) * 3),
                    modelCount: 2,
                    lastActive: day
                )
                seedParts(row, tokens: TokenBreakdown(inputTokens: input, outputTokens: output,
                                                      cacheReadTokens: input * 6))
                ctx.insert(row)
            }
        }

        let collections = [
            ProjectCollection(
                id: "acme", name: "Acme Corp", sortOrder: 40,
                rules: [workRoot]
            ),
            ProjectCollection(
                id: "side", name: "Side Projects", sortOrder: 30,
                includePaths: [
                    "\(home)/Code/personal/notes-app",
                    "\(home)/Projects/home-sensors",
                    "\(workRoot)/firmware",   // overlaps Acme Corp on purpose
                ]
            ),
            ProjectCollection(
                id: "oss", name: "Open Source", sortOrder: 20,
                includePaths: ["\(home)/Code/oss/pacer"]
            ),
            ProjectCollection(
                id: "client", name: "Client: Globex", sortOrder: 50,
                includePaths: ["\(home)/Code/oss/pacer"],
                childCollectionIDs: ["acme"]   // nesting
            ),
        ]
        collections.forEach { ctx.insert($0) }
    }

    /// Prior days' hourly rollups (~70 days) so the intelligence engine has
    /// the day-shape history it learns from — without these it reports
    /// "0 days observed" in the screenshots. Mirrors the daily seeder's
    /// weekday/weekend rhythm with a midday plateau; total per day tracks
    /// the same noise so daily and hourly stay roughly consistent.
    private static func seedPriorHourly(
        _ ctx: ModelContext, startOfToday: Date, cal: Calendar
    ) {
        for d in 1..<70 {
            guard let day = cal.date(byAdding: .day, value: -d, to: startOfToday) else { continue }
            if noise(d &* 7 &+ 5) < 0.12 { continue }          // same gap days as daily
            let ds = TokenSample.formatDate(day)
            let weekday = cal.component(.weekday, from: day)
            let isWeekend = (weekday == 1 || weekday == 7)
            let r = noise(d)
            var dayCost = (isWeekend ? 30.0 : 110.0) * (0.55 + 0.9 * r)
            if weekday == 3 || weekday == 4 { dayCost *= 1.25 }
            // Spread over 8am–8pm with the same broad midday plateau.
            var weights: [Double] = []
            for h in 8...20 {
                let dist = abs(Double(h) - 13.5)
                weights.append(max(0.15, min(1.0, 1.15 - dist / 7.0)) * (0.7 + 0.6 * noise(h &+ d)))
            }
            let totalW = weights.reduce(0, +)
            for (i, h) in (8...20).enumerated() {
                let share = dayCost * weights[i] / totalW
                insertHourly(ctx, date: ds, hour: h, model: opus, cost: share * 0.9)
                insertHourly(ctx, date: ds, hour: h, model: sonnet, cost: share * 0.1)
            }
        }
    }

    /// Today's hourly breakdown for the timeline card — active ~7am to
    /// now, a broad midday plateau (noon–4pm peak) rather than a sharp
    /// triangle, matching the real hourly distribution. Only seed hours
    /// up to *now* — the Live Activity card sums the current + previous
    /// hour buckets for its "last hour" rate and end-of-day projection,
    /// so seeding future hours would inflate both.
    private static func seedTodayHourly(
        _ ctx: ModelContext, today: String, now: Date, cal: Calendar
    ) {
        let endHour = cal.component(.hour, from: now)
        let startHour = endHour >= 7 ? 7 : max(0, endHour - 2)
        guard startHour <= endHour else { return }
        for h in startHour...endHour {
            // Broad midday plateau: flat-ish 11–16, tapering at the edges.
            let dist = abs(Double(h) - 13.5)
            let intensity = max(0.2, min(1.0, 1.15 - dist / 7.0))
            let opusCost = 13.0 * intensity * (0.7 + 0.6 * noise(h))
            let sonnetCost = 1.4 * intensity * (0.7 + noise(h &+ 99))
            insertHourly(ctx, date: today, hour: h, model: opus, cost: opusCost)
            insertHourly(ctx, date: today, hour: h, model: sonnet, cost: sonnetCost)
        }
    }

    /// Rate-limit trails for both windows.
    ///
    /// The chart plots utilization across the whole cycle (cycleStart →
    /// reset) against a straight 0→100% "ideal burn" reference line, so
    /// the seed has to (a) span the full cycle starting at 0% at
    /// `cycleStart`, and (b) tell a story worth showing. Utilization is
    /// cumulative within a cycle, so it only ever climbs — "falling back
    /// within pace" means going *flat* while the reference line keeps
    /// rising. The keyframes below trace exactly that: a burst that
    /// overshoots the pace line (ahead), a plateau that lets pace catch
    /// up (back behind), then another climb — so the colour bands all
    /// show up instead of a single straight diagonal.
    ///
    /// `now` lands partway through each cycle (≈60% of the 5-hour, ≈57%
    /// of the 7-day), and the final keyframe is the value the hero
    /// tiles / gauges / menu-bar readout display (42% and 61%).
    /// The account id every synthetic rate-limit and scoped-limit row is
    /// stamped with.
    ///
    /// The fixture used to leave these nil, which was fine while the reads
    /// were unscoped and silently wrong once they were not: `LimitScope`
    /// resolves an account for every limit read, so unstamped rows match
    /// nothing and the pace card renders its cold-start empty state. That is
    /// how the README's flagship dashboard screenshot came back saying
    /// "Waiting for the first rate-limit reading".
    ///
    /// It follows whatever this process resolves rather than inventing an id,
    /// because the surrounding views read the same scope — an id of our own
    /// would only move the mismatch. `nil` (a machine that has never polled)
    /// reads everything, which is the pre-account behaviour and still correct.
    ///
    /// The real store obeys this invariant too; `make verify-data` asserts it
    /// ("every rate-limit row carries an account").
    private static var fixtureLimitAccount: String? {
        // The fixture's own active account, not whatever the renderer's
        // defaults happen to hold.
        //
        // This used to read `UsageScope.storedLimitAccountId`, which is nil in
        // the screenshot process — fine while the fixture had no `Account`
        // rows, because an engine with no active account reads unscoped. The
        // moment two accounts were seeded it stopped being fine: the engine
        // scopes to `Account.activeId`, found the Acme row, and matched none
        // of these nil-attributed samples. Every forecast vanished from the
        // screenshots — no "≈52% at reset", no "limit in 2 days", no dashed
        // projection lines — while the raw percentages carried on looking
        // perfectly correct. Exactly the silent half of scoping the handoff
        // doc warns about.
        fixtureActiveAccountId
    }

    /// The account the fixture is signed into. Fictional, and obviously so.
    static let fixtureActiveAccountId = "acct-acme-0000-0000-000000000001"
    static let fixtureOtherAccountId = "acct-globex-0000-0000-00000000002"

    /// Two accounts, because one is the case where the account UI is invisible.
    ///
    /// The pace card's per-account headers and the toolbar's
    /// `AccountScopeControl` both render only
    /// when `accounts.count > 1` — correctly, since a single-account user
    /// should not be shown a switcher. But the fixture created no `Account`
    /// rows at all, so every committed screenshot showed the app as if
    /// multi-account support did not exist. The headline feature was missing
    /// from its own README.
    ///
    /// Names are fictional and obviously so. Rate-limit and usage rows stay
    /// attributed as they were: the scope defaults to "all accounts", so the
    /// numbers on screen are unchanged, and only the account surfaces appear.
    /// Rate-limit history for the account that is *not* signed in.
    ///
    /// "All accounts" draws a pace column set per account, and without this the
    /// second account renders "resets unknown / collecting…" — which is what a
    /// never-polled account genuinely looks like, but not what a user with two
    /// live accounts sees. Lower and flatter than the active account's, because
    /// it is the one being used less.
    private static func seedSecondAccountLimits(_ ctx: ModelContext, now: Date) {
        // Weekly only: this account is the fixture's verified Ultra, which
        // since 2026-10-30 has no 5-hour window, so its polls carry
        // `seven_day` alone.
        let sevenDay = WindowSpec(
            window: "seven_day",
            resetsAt: now.addingTimeInterval(4 * 86_400),
            duration: 7 * 86_400,
            keyframes: [(0, 0), (0.12, 6), (0.25, 12), (0.36, 17),
                        (0.45, 21), (0.52, 26), (0.57, 30)])
        let interval: TimeInterval = 5 * 60
        var t = sevenDay.cycleStart
        var last: [String: Double] = [:]
        while t <= now {
            for spec in [sevenDay] where t >= spec.cycleStart {
                let nowFrac = now.timeIntervalSince(spec.cycleStart) / spec.duration
                let frac = min(nowFrac, max(0, t.timeIntervalSince(spec.cycleStart) / spec.duration))
                var pct = interpolateKeyframes(spec.keyframes, at: frac)
                pct = max(last[spec.window] ?? 0, min(99, pct))
                last[spec.window] = pct
                ctx.insert(RateLimitSample(
                    sampledAt: t, window: spec.window, usedPercentage: pct,
                    resetsAt: spec.resetsAt, source: "oauth",
                    accountId: fixtureOtherAccountId))
            }
            t = t.addingTimeInterval(interval)
        }
    }

    /// Turn counts and date spans, which the pace card's per-account header
    /// shows beside the plan. Normally published by a background pass that the
    /// renderer never runs.
    @MainActor
    private static func publishAccountTotals(now: Date) {
        let cal = Calendar.current
        AccountTotalsStatus.shared.publish([
            AccountTotals(accountId: fixtureActiveAccountId, turns: 18_402,
                          firstTurnAt: cal.date(byAdding: .day, value: -161, to: now),
                          lastTurnAt: now),
            AccountTotals(accountId: fixtureOtherAccountId, turns: 2_137,
                          firstTurnAt: cal.date(byAdding: .day, value: -38, to: now),
                          lastTurnAt: cal.date(byAdding: .minute, value: -25, to: now)),
        ], at: now)
    }

    private static func seedAccounts(_ ctx: ModelContext, now: Date) {
        // One of each plan the README has to show since 2026-10-30: a Max
        // account (5-hour and weekly windows) and a verified Ultra one, which
        // has no 5-hour window at all — so the pace card, menu bar and
        // widgets photograph both shapes side by side.
        let accounts: [(id: String, email: String, org: String, active: Bool,
                        tier: String, five: Double?, seven: Double)] = [
            // Distinct local parts on purpose: `Account.shortLabel` is the
            // email's local part, so "you@acme" and "you@globex" both render
            // as "you" and the two accounts become indistinguishable in every
            // header that uses it.
            (fixtureActiveAccountId, "work@acme.example",
             "Acme's Organization", true, "default_claude_max_5x", 32, 62),
            (fixtureOtherAccountId, "personal@globex.example",
             "Globex's Organization", false, "default_claude_max_20x", nil, 30),
        ]
        for a in accounts {
            ctx.insert(Account(
                id: a.id,
                organizationId: a.id,
                displayName: Account.defaultName(forOrg: a.id, subscriptionType: "max"),
                isActive: a.active,
                firstSeenAt: now.addingTimeInterval(-90 * 86_400),
                lastSeenAt: a.active ? now : now.addingTimeInterval(-25 * 60),
                subscriptionType: "max",
                // The tier, not just the family: the fixture should show what
                // a real install shows, and it is what the plan badge reads.
                rateLimitTier: a.tier,
                emailAddress: a.email,
                organizationName: a.org,
                latestFiveHourPct: a.five,
                latestFiveHourResetsAt: a.five == nil ? nil : now.addingTimeInterval(2 * 3_600),
                latestSevenDayPct: a.seven,
                latestSevenDayResetsAt: now.addingTimeInterval(2 * 86_400),
                latestPolledAt: a.active ? now.addingTimeInterval(-40)
                                         : now.addingTimeInterval(-25 * 60)))
        }
    }

    private static func seedRateLimits(_ ctx: ModelContext, now: Date) {
        // 5-hour: a steady, near-linear climb with a recent uptick, ending
        // ~32%. In real data the 5-hour window is rarely stressed (it
        // climbs a few points per decile and seldom nears the cap), so
        // here it stays comfortably behind the pace line — a healthy green
        // "you're fine" reading. `now` sits ≈60% through the cycle.
        let fiveHour = WindowSpec(
            window: "five_hour",
            resetsAt: now.addingTimeInterval(2 * 3_600),
            duration: 5 * 3_600,
            keyframes: [(0, 0), (0.12, 6), (0.25, 12), (0.38, 17),
                        (0.50, 22), (0.56, 26), (0.60, 32)]
        )
        // 7-day: the window that actually tells a story. Front-loaded —
        // a heavy first couple of days pull *ahead* of pace — then a
        // quiet midweek lets the pace line catch up (it falls back within
        // pace), then a recent push pulls ahead again, ending ~62% with
        // `now` ≈57% through. Mirrors the real weekly pattern (early-week
        // climb, midweek lull, late-week resurgence) and shows every pace
        // band: ahead → on-pace → behind → ahead.
        let sevenDay = WindowSpec(
            window: "seven_day",
            resetsAt: now.addingTimeInterval(3 * 86_400),
            duration: 7 * 86_400,
            // The last few keyframes are deliberately steep. The forecast is
            // fitted from the recent slope, and this window is the one that
            // demonstrates the *escalated* caption — "limit in 3 days" with a
            // red projection crossing 100% — which is the single most useful
            // thing the pace card says and the reason anyone opens it. The
            // claim needs two refits to agree (#304), which is why the README
            // run settles its engines (`EngineHost.settleForRender`, #396).
            //
            // It used to land there by luck: the projection came out at ~101%
            // and tipped over, until a re-render put it at 97% and the whole
            // state quietly disappeared from every screenshot. A demonstration
            // that depends on rounding is not a demonstration.
            keyframes: [(0, 0), (0.08, 14), (0.18, 29), (0.26, 34),
                        (0.36, 36), (0.46, 39), (0.52, 50), (0.55, 58), (0.57, 65)]
        )

        // Walk a single 5-minute grid (the real OAuth poll cadence, which
        // returns BOTH windows at once) from the earliest cycle start to
        // now, emitting each window's sample at the same timestamps. This
        // matters: the menu-bar popover / hero tiles read the most-recent
        // samples with a small fetch limit, so if one window were sampled
        // far less often it'd fall out of that window and read "collecting".
        let interval: TimeInterval = 5 * 60
        let start = min(fiveHour.cycleStart, sevenDay.cycleStart)
        var t = start
        var i = 0
        var last: [String: Double] = [:]
        while t <= now {
            for spec in [fiveHour, sevenDay] where t >= spec.cycleStart {
                let nowFrac = now.timeIntervalSince(spec.cycleStart) / spec.duration
                let frac = min(nowFrac, max(0, t.timeIntervalSince(spec.cycleStart) / spec.duration))
                var pct = interpolateKeyframes(spec.keyframes, at: frac)
                if frac > 0, frac < nowFrac { pct += noise(i &* 17 &+ spec.window.count) * 0.8 }
                pct = max(last[spec.window] ?? 0, min(99, pct))
                last[spec.window] = pct
                ctx.insert(RateLimitSample(
                    sampledAt: t, window: spec.window, usedPercentage: pct,
                    resetsAt: spec.resetsAt, source: "oauth",
                    accountId: fixtureLimitAccount
                ))
            }
            t = t.addingTimeInterval(interval)
            i += 1
        }
    }

    /// Seed the scoped `limits[]` rows that become first-class pace columns.
    /// Fake data only. The two account-wide windows (a session + a weekly "All
    /// models") get a single latest-poll row — the fixed 5h/7d hero columns
    /// already own those, so the scoped column set filters them out. The
    /// per-model weekly windows each get a **full current-cycle history** (an
    /// hourly climb to their target), so every scoped column shows a real
    /// climbing actual line and the engine can forecast it — exactly like the
    /// 5h/7d hero windows. The hottest (Haiku) is flagged as the window
    /// currently in effect and carries an elevated severity, exercising the
    /// active dot + severity chip. More than two scoped windows also drives the
    /// N-column responsive grid.
    /// The full scoped per-model weekly set used by the richer design-mockup
    /// scenes (scoped-alerts / menu-bar chips / polish), which want several
    /// windows in play. (model, target%, active/in-effect, severity.) The
    /// default README seed opts into just one of these (a single "Fable" cap)
    /// so the dashboard pace grid reads uncluttered — see `seed(into:)`.
    ///
    /// **These are deliberately unreal and must not reach `docs/screenshots`.**
    /// Anthropic reports exactly one per-model window today; the extra caps
    /// exist only to put several windows in play for a layout proof, and they
    /// go to `docs/mockups` (untracked apart from two issue-125 images). A
    /// committed screenshot is a claim about what a user gets — one of these
    /// sets did reach `scoped-firstclass-widget.png` and advertised Haiku,
    /// Opus and Sonnet caps that do not exist.
    private static let mockupScopedWindows:
        [(model: String, target: Double, active: Bool, severity: String)] = [
            ("Haiku",  93, true,  "warning"),
            ("Opus",   84, false, "normal"),
            ("Fable",  49, false, "normal"),
            ("Sonnet", 22, false, "normal"),
        ]

    private static func seedUsageLimits(
        _ ctx: ModelContext, now: Date,
        scoped: [(model: String, target: Double, active: Bool, severity: String)] = mockupScopedWindows
    ) {
        let sessionReset = now.addingTimeInterval(2 * 3600 + 19 * 60)
        let weeklyReset = now.addingTimeInterval(2 * 86_400 + 4 * 3600)
        let weeklyDuration: TimeInterval = 7 * 86_400

        // Account-wide windows — one latest-poll row each (excluded from the
        // scoped columns; they duplicate the 5h/7d hero windows).
        let accountWide: [(kind: String, group: String, pct: Double, reset: Date)] = [
            ("session",    "session", 39, sessionReset),
            ("weekly_all", "weekly",  71, weeklyReset),
        ]
        for a in accountWide {
            ctx.insert(UsageLimitSample(
                sampledAt: now, identity: "\(a.kind)||", kind: a.kind, group: a.group,
                label: "All models", percent: a.pct, resetsAt: a.reset,
                severity: "normal", isActive: false,
                modelId: nil, modelDisplayName: nil, surface: nil, source: "oauth", accountId: fixtureLimitAccount))
        }

        // Scoped per-model weekly windows — the first-class pace columns.
        // (model, target%, active/in-effect, severity)
        let cycleStart = weeklyReset.addingTimeInterval(-weeklyDuration)
        let elapsed = now.timeIntervalSince(cycleStart)
        let interval: TimeInterval = 3600
        for (idx, s) in scoped.enumerated() {
            let identity = "weekly_scoped|\(s.model)|"
            func insert(at t: Date, pct: Double) {
                ctx.insert(UsageLimitSample(
                    sampledAt: t, identity: identity, kind: "weekly_scoped", group: "weekly",
                    label: s.model, percent: pct, resetsAt: weeklyReset,
                    severity: s.severity, isActive: s.active,
                    modelId: nil, modelDisplayName: s.model, surface: nil, source: "oauth", accountId: fixtureLimitAccount))
            }
            var t = cycleStart
            var i = 0
            var last = 0.0
            while t < now {
                let frac = max(0, min(1, t.timeIntervalSince(cycleStart) / elapsed))
                // Mild concave ramp toward the target, monotonic, small jitter.
                var pct = s.target * (frac * (1.08 - 0.08 * frac))
                if frac > 0.02, frac < 0.98 { pct += noise(i &* 13 &+ idx &* 7) * 1.2 }
                pct = max(last, min(s.target, pct))
                last = pct
                insert(at: t, pct: pct)
                t = t.addingTimeInterval(interval)
                i += 1
            }
            // Final sample pinned to exactly `now` at the target — the
            // latest-batch anchor so the column/engine see this identity.
            insert(at: now, pct: s.target)
        }
    }

    private struct WindowSpec {
        let window: String
        let resetsAt: Date
        let duration: TimeInterval
        let keyframes: [(Double, Double)]
        var cycleStart: Date { resetsAt.addingTimeInterval(-duration) }
    }

    /// Piecewise-linear lookup over `(x, y)` keyframes sorted by `x`.
    private static func interpolateKeyframes(_ kf: [(Double, Double)], at x: Double) -> Double {
        guard let first = kf.first, let lastKf = kf.last else { return 0 }
        if x <= first.0 { return first.1 }
        if x >= lastKf.0 { return lastKf.1 }
        for j in 1..<kf.count where x <= kf[j].0 {
            let (x0, y0) = kf[j - 1]
            let (x1, y1) = kf[j]
            let f = (x1 == x0) ? 0 : (x - x0) / (x1 - x0)
            return y0 + (y1 - y0) * f
        }
        return lastKf.1
    }

    /// A handful of sessions across recent projects. Real sessions run
    /// long (hours) and are overwhelmingly Opus; the first is "active"
    /// (last write seconds ago) so the freshness pill reads live.
    private static func seedSessions(_ ctx: ModelContext, now: Date) {
        let sessions: [(path: String, model: String, ageSeconds: Double, hours: Double, cost: Double)] = [
            ("/Users/dev/code/atlas-api", opus, 25, 6.5, 142.0),
            ("/Users/dev/code/web-dashboard", opus, 3 * 3_600, 4.0, 71.0),
            ("/Users/dev/code/ml-pipeline", opus, 9 * 3_600, 8.5, 96.0),
            ("/Users/dev/code/infra-terraform", sonnet, 26 * 3_600, 3.0, 38.0),
            ("/Users/dev/code/payments-svc", opus, 40 * 3_600, 5.5, 64.0),
            ("/Users/dev/dotfiles", haiku, 60 * 3_600, 1.5, 9.0),
        ]
        for (idx, s) in sessions.enumerated() {
            let last = now.addingTimeInterval(-s.ageSeconds)
            let first = last.addingTimeInterval(-s.hours * 3_600)
            let t = tokens(forCost: s.cost)
            let row = SessionInfo(
                sessionId: "screenshot-session-\(idx)",
                firstSeenAt: first,
                lastSeenAt: last,
                projectPath: s.path,
                ccVersion: "1.0.0",
                cumulativeCostUSD: s.cost,
                cumulativeInputTokens: t.input,
                cumulativeOutputTokens: t.output,
                cumulativeCacheReadTokens: t.cacheRead,
                cumulativeCacheCreation5mTokens: t.cache5m,
                cumulativeCacheCreation1hTokens: 0,
                topModel: s.model
            )
            seedParts(row, tokens: TokenBreakdown(inputTokens: t.input, outputTokens: t.output,
                                                  cacheReadTokens: t.cacheRead, cacheCreation5mTokens: t.cache5m))
            ctx.insert(row)
        }
    }

    /// A few token samples timestamped in the last minute so freshness /
    /// live-activity surfaces read "active". Cache-heavy, output > input.
    private static func seedRecentTokens(_ ctx: ModelContext, now: Date) {
        let today = TokenSample.formatDate(now)
        for i in 0..<5 {
            let t = now.addingTimeInterval(-Double(i) * 30 - 25)
            ctx.insert(TokenSample(
                sampledAt: t,
                date: today,
                model: opus,
                inputTokens: 380,
                outputTokens: 9_400,
                cacheReadTokens: 2_900_000,
                cacheCreation5mTokens: 34_000,
                cacheCreation1hTokens: 0,
                sourceCostUSD: 2.1,
                dedupKey: "screenshot-token-\(i)",
                sessionId: "screenshot-session-0",
                projectPath: "/Users/dev/code/atlas-api"
            ))
        }
    }

    // MARK: helpers

    /// Split a seeded row's total across the five priced parts (#225), the
    /// way the rebuild splits a stored cost: weighted by a standard rate card
    /// (input 1×, output 5×, cache read 0.1×, 5m write 1.25×, 1h write 2×) over
    /// the row's tokens. Without it every part is zero, and the cost-breakdown
    /// card and the Models tab's Mix bars render empty in the README shots.
    private static func seedParts<R: RollupCostColumns>(_ row: R, tokens b: TokenBreakdown) {
        let weights = CostComponents(
            input: Double(b.inputTokens), output: Double(b.outputTokens) * 5,
            cacheRead: Double(b.cacheReadTokens) * 0.1,
            cacheWrite5m: Double(b.cacheCreation5mTokens) * 1.25,
            cacheWrite1h: Double(b.cacheCreation1hTokens) * 2)
        row.costComponents = CostComponents.apportion(row.rollupTotalCostUSD, like: weights, tokens: b)
    }

    /// Token breakdown for a given dollar cost, shaped from real usage:
    /// prompt caching dominates (cache reads ≈ 280× input+output), and
    /// the *non-cached* input is tiny next to the generated output
    /// (output ≈ 30× input). The "Today's traffic" card and the cache
    /// hit-rate (~99.6%) fall straight out of these ratios.
    private static func tokens(forCost c: Double)
        -> (input: Int64, output: Int64, cacheRead: Int64, cache5m: Int64) {
        (Int64(c * 140), Int64(c * 4_200), Int64(c * 1_300_000), Int64(c * 15_000))
    }

    private static func insertDaily(
        _ ctx: ModelContext, date: String, model: String, cost: Double
    ) {
        let t = tokens(forCost: cost)
        let row = DailyAggregate(
            date: date, model: model,
            inputTokens: t.input, outputTokens: t.output,
            cacheReadTokens: t.cacheRead, cacheCreation5mTokens: t.cache5m,
            cacheCreation1hTokens: 0, totalCostUSD: cost
        )
        seedParts(row, tokens: TokenBreakdown(inputTokens: t.input, outputTokens: t.output,
                                              cacheReadTokens: t.cacheRead, cacheCreation5mTokens: t.cache5m))
        ctx.insert(row)
    }

    private static func insertHourly(
        _ ctx: ModelContext, date: String, hour: Int, model: String, cost: Double
    ) {
        let t = tokens(forCost: cost)
        let row = HourlyAggregate(
            date: date, hour: hour, model: model,
            inputTokens: t.input, outputTokens: t.output,
            cacheReadTokens: t.cacheRead, cacheCreation5mTokens: t.cache5m,
            cacheCreation1hTokens: 0, totalCostUSD: cost,
            sampleCount: 4 + Int(cost / 2)
        )
        seedParts(row, tokens: TokenBreakdown(inputTokens: t.input, outputTokens: t.output,
                                              cacheReadTokens: t.cacheRead, cacheCreation5mTokens: t.cache5m))
        ctx.insert(row)
    }

    /// Deterministic [0,1) pseudo-noise — no `Math.random`, so a re-run
    /// produces byte-identical data (modulo the absolute clock).
    private static func noise(_ seed: Int) -> Double {
        var x = UInt64(bitPattern: Int64(seed &* 2_654_435_761 &+ 1))
        x ^= x >> 33
        x = x &* 0xff51_afd7_ed55_8ccd
        x ^= x >> 33
        return Double(x % 10_000) / 10_000.0
    }

    private static func iso8601(_ date: Date) -> String {
        let f = ISO8601DateFormatter()
        f.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        return f.string(from: date)
    }
}


/// The whole menu-bar experience in one image: a slice of the macOS menu
/// bar carrying Pacer's readout (`MenuBarLabel`), with the click-down
/// popover (`MenuStatusContent`) hanging beneath it, right-aligned the way
/// it drops on screen. The bar is always dark (as the macOS menu bar is on
/// most setups); the popover follows the capture's colour scheme.
private struct MenuBarExperience: View {
    var body: some View {
        VStack(alignment: .trailing, spacing: 10) {
            HStack(spacing: 18) {
                Spacer(minLength: 40)
                MenuBarLabel()
            }
            .padding(.horizontal, 16)
            .frame(height: 30)
            .background(Color.black.opacity(0.88))
            .clipShape(RoundedRectangle(cornerRadius: 7, style: .continuous))
            .environment(\.colorScheme, .dark)   // light chips on the dark bar

            MenuStatusContent()
                // Deliberately not a width of its own: `MenuStatusContent`
                // sets `popoverWidth`, and a second number here only ever
                // drifts from it.
                .background(Color(nsColor: .windowBackgroundColor))
                .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                        .strokeBorder(Color.primary.opacity(0.08), lineWidth: 1)
                )
                .shadow(color: .black.opacity(0.28), radius: 18, x: 0, y: 10)
                .padding(.trailing, 6)
        }
    }
}

/// A menu-bar-polish mock for the activity-rings icon: the real `MenuBarLabel`
/// at status-item size on a dark bar slice (reading the seeded store + the
/// ring-window pref this scene set), an enlarged copy of the same rings for
/// legibility, and a per-ring legend (outer → inner) with each window's
/// band-colored dot and live %.
private struct RingIconMock: View {
    let title: String
    /// Outer → inner. (label, usedPercentage 0–100.)
    let windows: [(label: String, pct: Double)]

    private var rings: [ActivityRings.Ring] {
        windows.map { ActivityRings.Ring(progress: $0.pct / 100,
                                         color: UsageBand(percentage: $0.pct).color) }
    }

    var body: some View {
        VStack(spacing: 20) {
            Text(title)
                .font(.system(size: 15, weight: .semibold))
                .foregroundStyle(.secondary)
            HStack(alignment: .center, spacing: 44) {
                VStack(spacing: 8) {
                    ZStack {
                        RoundedRectangle(cornerRadius: 7, style: .continuous)
                            .fill(Color.black.opacity(0.88))
                            .frame(width: 64, height: 30)
                        MenuBarLabel()
                            .environment(\.colorScheme, .dark)
                    }
                    Text("actual size").font(.system(size: 11)).foregroundStyle(.tertiary)
                }
                VStack(spacing: 8) {
                    ActivityRings(rings: rings).frame(width: 120, height: 120)
                    Text("enlarged").font(.system(size: 11)).foregroundStyle(.tertiary)
                }
            }
            VStack(alignment: .leading, spacing: 7) {
                ForEach(Array(windows.enumerated()), id: \.offset) { idx, w in
                    HStack(spacing: 8) {
                        Circle().fill(UsageBand(percentage: w.pct).color).frame(width: 10, height: 10)
                        Text("Ring \(idx + 1) · \(w.label)").font(.system(size: 13))
                        Spacer()
                        Text("\(Int(w.pct))%").font(.system(size: 13, weight: .semibold).monospacedDigit())
                    }
                }
            }
            .frame(width: 220)
        }
        .padding(28)
    }
}

/// The Menu-bar settings card rendered in isolation for the polish mockups —
/// the explicit driver picker (single-glyph style) or the ring-window picker
/// (activity-rings style), depending on the prefs this scene set.
private struct MenuBarSettingsMock: View {
    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("GENERAL")
                .font(.system(size: 12, weight: .semibold))
                .tracking(0.6)
                .foregroundStyle(.secondary)
                .padding(.leading, 4)
            MenuBarCard()
        }
        .padding(20)
    }
}

