import Foundation
import Observation
import Synchronization
import Testing
@testable import PacerCore

/// #505, third pass: a write to the App Group store that changes nothing the
/// menu bar label draws must not redraw it, and the telemetry send budget, the
/// store's busiest writer, keeps only the counts other processes share there.
@MainActor
@Suite("Quiet defaults")
struct QuietDefaultsTests {
    private let defaultsBag = TestDefaultsBag()

    /// A count the observation callback can bump from wherever it runs.
    final class Counter: @unchecked Sendable {
        private let lock = NSLock()
        private var _n = 0
        var n: Int { lock.withLock { _n } }
        func bump() { lock.withLock { _n += 1 } }
    }

    // MARK: - The label's settings

    @Test func anUnchangedValuePublishesNothingAndEachChangePublishesOnce() {
        let initial = MenuBarLabelSettings.Values.fallback
        let settings = MenuBarLabelSettings(values: initial)
        let observed = Counter()
        withObservationTracking { _ = settings.values } onChange: { observed.bump() }

        #expect(!settings.apply(initial))
        #expect(!settings.apply(MenuBarLabelSettings.Values.fallback))
        #expect(settings.publishes == 0)
        // Nothing a view observes moved.
        #expect(observed.n == 0)

        var changed = initial
        changed.chips = "icon,five_hour_pct,seven_day_pct"
        #expect(settings.apply(changed))
        #expect(!settings.apply(changed))
        changed.iconStyle = "ring_fill"
        #expect(settings.apply(changed))
        #expect(settings.publishes == 2)
        #expect(settings.values == changed)
    }

    /// The writer's own path, as Settings takes it: write, then say so. The
    /// keys are read at once, on this thread, from the store just written, so
    /// the assertions follow synchronously: no off-main read, no waiting.
    @Test func aWriterThatSaysSoPublishesOnlyARealChange() {
        let store = defaultsBag.make(prefix: "label-settings")
        store.set("icon,five_hour_pct", forKey: PacerPreferenceKeys.menuBarChips)
        let settings = MenuBarLabelSettings(values: .read(store))
        settings.watch(store)

        store.set(["day": 1, "counts": ["metric": 3]], forKey: "pacer.telemetry.budget")
        store.set("org-x", forKey: "pacer.unrelated.key")
        settings.noteChanged()
        #expect(settings.publishes == 0)

        store.set("icon,seven_day_pct", forKey: PacerPreferenceKeys.menuBarChips)
        settings.noteChanged()
        #expect(settings.values.chips == "icon,seven_day_pct")
        #expect(settings.publishes == 1)

        // The same value written again is no change.
        store.set("icon,seven_day_pct", forKey: PacerPreferenceKeys.menuBarChips)
        settings.noteChanged()
        #expect(settings.publishes == 1)
    }

    /// The fallback for any other writer: the store's notification starts an
    /// off-main read after a hop through the main actor. What that read finds
    /// is stood in for here, so the check is the handling, not whether a
    /// read on another thread sees the write yet (on macOS 15 it may not).
    @Test func theStoresNotificationStartsTheFallbackRead() async {
        let store = defaultsBag.make(prefix: "label-settings")
        let start = MenuBarLabelSettings.Values.fallback
        var next = start
        next.iconStyle = "ring_fill"
        let found = Mutex(start)
        let settings = MenuBarLabelSettings(values: start)
        settings.watch(store, offMainRead: { found.withLock { $0 } })

        // A write that changes nothing this reads: nothing published.
        NotificationCenter.default.post(name: UserDefaults.didChangeNotification, object: store)
        await Task { @MainActor in }.value
        await settings.settled()
        #expect(settings.publishes == 0)

        found.withLock { $0 = next }
        NotificationCenter.default.post(name: UserDefaults.didChangeNotification, object: store)
        // The handler's hop is a main-actor job queued before this one.
        await Task { @MainActor in }.value
        await settings.settled()
        #expect(settings.values == next)
        #expect(settings.publishes == 1)
    }

    // MARK: - Toggles

    /// Consent errs on privacy: a send needs the store AND, once Settings has
    /// written the toggles, what it wrote. Off in either is off.
    @Test func aSendNeedsTheStoreAndTheWrittenToggle() {
        TelemetryConsent.resetWritten()
        defer { TelemetryConsent.resetWritten() }
        func store(usage: Bool) -> UserDefaults {
            let s = defaultsBag.make(prefix: "consent")
            s.set(usage, forKey: PacerPreferenceKeys.telemetryUsageData)
            s.set(true, forKey: PacerPreferenceKeys.telemetryCrashReports)
            return s
        }
        // Nothing written yet: the store decides.
        #expect(TelemetryConsent.current(store: store(usage: true)).usage)
        #expect(!TelemetryConsent.current(store: store(usage: false)).usage)

        // Written on: an outside OFF (stored off) is honoured at once.
        TelemetryConsent.noteToggleWritten(store: store(usage: true))
        #expect(!TelemetryConsent.current(store: store(usage: false)).usage)
        // Both on: allowed.
        #expect(TelemetryConsent.current(store: store(usage: true)).usage)

        // Written off: a store read that still says on (stale) is not enough.
        TelemetryConsent.noteToggleWritten(store: store(usage: false))
        #expect(!TelemetryConsent.current(store: store(usage: true)).usage)
        // The other toggle is untouched.
        #expect(TelemetryConsent.current(store: store(usage: true)).crashes)
    }

    // MARK: - The send budget

    private let day = 20_500
    private var noon: Date { Date(timeIntervalSince1970: Double(day * 86_400 + 43_200)) }

    private func budget(own: UserDefaults, group: UserDefaults, app: Bool = true) -> TelemetryBudget {
        let now = noon
        return TelemetryBudget(store: own, sharedStore: group, carriesOverAppCounts: app,
                               limits: .release, persistInterval: 0, now: { now })
    }

    private func saved(_ store: UserDefaults) -> [String: Int]? {
        store.dictionary(forKey: "pacer.telemetry.budget")?["counts"] as? [String: Int]
    }

    /// The app's busy counts never touch the App Group store; the feedback
    /// count, which the CLI shares, does.
    @Test func onlyTheSharedFeedbackCountIsWrittenToTheAppGroupStore() {
        let own = defaultsBag.make(prefix: "budget-own")
        let group = defaultsBag.make(prefix: "budget-group")
        let app = budget(own: own, group: group)
        for _ in 0..<20 { _ = app.takeMetric("main_thread.stall_ms") }
        _ = app.take(.error)
        app.flush()
        #expect(group.dictionary(forKey: "pacer.telemetry.budget") == nil)
        #expect(saved(own)?["stall_ms"] == 20)

        _ = app.take(.feedback)
        app.flush()
        #expect(saved(group) == ["feedback": 1])
        #expect(saved(own)?["feedback"] == nil)
    }

    /// `pacer feedback` and the app's sheet spend one five a day between them.
    @Test func theAppAndTheCLIShareOneFeedbackCap() {
        let group = defaultsBag.make(prefix: "budget-group")
        let app = budget(own: defaultsBag.make(prefix: "budget-app"), group: group)
        for _ in 0..<3 { #expect(app.take(.feedback)) }
        app.flush()

        let cli = budget(own: defaultsBag.make(prefix: "budget-cli"), group: group, app: false)
        #expect(cli.take(.feedback))
        #expect(cli.take(.feedback))
        #expect(!cli.take(.feedback))
        cli.flush()
        #expect(saved(group)?["feedback"] == 5)
    }

    /// #514: the app loaded its count at launch; the CLI then spent some. The
    /// app's next send counts them and does not write its own count over them.
    @Test func theAppCountsWhatTheCLISpentSinceItLaunched() {
        let group = defaultsBag.make(prefix: "budget-group")
        let app = budget(own: defaultsBag.make(prefix: "budget-app"), group: group)
        #expect(app.take(.feedback))          // 1, loaded and saved
        app.flush()

        let cli = budget(own: defaultsBag.make(prefix: "budget-cli"), group: group, app: false)
        #expect(cli.take(.feedback))
        #expect(cli.take(.feedback))          // 3 in the store
        cli.flush()

        #expect(app.take(.feedback))          // the app's 2nd, the store's 4th
        app.flush()
        #expect(saved(group)?["feedback"] == 4)
        #expect(app.take(.feedback))          // 5
        #expect(!app.take(.feedback))         // the cap holds across both
        app.flush()
        #expect(saved(group)?["feedback"] == 5)
    }

    /// A refund also starts from the shared count, not the launch-time one.
    @Test func aRefundKeepsTheCLIsSends() {
        let group = defaultsBag.make(prefix: "budget-group")
        let app = budget(own: defaultsBag.make(prefix: "budget-app"), group: group)
        #expect(app.take(.feedback))
        app.flush()
        let cli = budget(own: defaultsBag.make(prefix: "budget-cli"), group: group, app: false)
        #expect(cli.take(.feedback)); cli.flush()
        app.refund(.feedback); app.flush()
        #expect(saved(group)?["feedback"] == 1)
    }

    /// The first launch after the upgrade: today's counts come over from the
    /// App Group store, are written to the app's own store, and only then is
    /// the old copy replaced by the shared count alone.
    @Test func todaysCountsCarryOverOnce() {
        let own = defaultsBag.make(prefix: "budget-own")
        let group = defaultsBag.make(prefix: "budget-group")
        group.set(["day": day, "counts": ["error": 7, "feedback": 2]], forKey: "pacer.telemetry.budget")
        let app = budget(own: own, group: group)
        #expect(app.used(.error) == 7)
        #expect(app.used(.feedback) == 2)
        app.flush()
        #expect(saved(own) == ["error": 7])
        #expect(saved(group) == ["feedback": 2])
    }

    /// A crash before the first save: nothing was moved, so the next launch
    /// finds today's counts where they were. The caps are never doubled.
    @Test func aCrashBeforeTheFirstSaveLosesNothing() {
        let own = defaultsBag.make(prefix: "budget-own")
        let group = defaultsBag.make(prefix: "budget-group")
        group.set(["day": day, "counts": ["error": 7, "feedback": 2]], forKey: "pacer.telemetry.budget")
        let first = budget(own: own, group: group)
        #expect(first.used(.error) == 7)
        // No flush: the process ends here.
        #expect(saved(group) == ["error": 7, "feedback": 2])

        let relaunched = budget(own: own, group: group)
        #expect(relaunched.used(.error) == 7)
        #expect(relaunched.used(.feedback) == 2)
    }

    /// The app's own store already has today's counts (a second launch): they
    /// stand, whatever the App Group store still holds.
    @Test func countsAlreadyInTheOwnStoreStand() {
        let own = defaultsBag.make(prefix: "budget-own")
        let group = defaultsBag.make(prefix: "budget-group")
        own.set(["day": day, "counts": ["error": 2]], forKey: "pacer.telemetry.budget")
        group.set(["day": day, "counts": ["error": 9, "feedback": 1]], forKey: "pacer.telemetry.budget")
        let app = budget(own: own, group: group)
        #expect(app.used(.error) == 2)
        #expect(app.used(.feedback) == 1)
    }

    /// The CLI started before the app on the day of the upgrade: it leaves the
    /// app's counts in the App Group store for the app to carry over.
    @Test func theCLILeavesTheAppsCountsForTheApp() {
        let group = defaultsBag.make(prefix: "budget-group")
        group.set(["day": day, "counts": ["error": 7]], forKey: "pacer.telemetry.budget")
        let cli = budget(own: defaultsBag.make(prefix: "budget-cli"), group: group, app: false)
        #expect(cli.used(.error) == 0)
        #expect(cli.take(.feedback))
        cli.flush()
        #expect(saved(group) == ["error": 7, "feedback": 1])

        let app = budget(own: defaultsBag.make(prefix: "budget-app"), group: group)
        #expect(app.used(.error) == 7)
        #expect(app.used(.feedback) == 1)
    }
}
