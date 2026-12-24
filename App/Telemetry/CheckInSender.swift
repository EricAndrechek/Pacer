import Darwin
import PacerClient
import PacerCore
import PacerFeed
import WidgetKit

/// Sends the check-in (`CheckIn`) once on each day that the app runs, and once more after an update,
/// so that its adoption shows at once. To PostHog whole, under "Usage data", and to Sentry the few
/// fields that say how many Macs a version runs on, under "Crash reports and performance".
@MainActor
final class CheckInSender {
    static let shared = CheckInSender()

    private let launchedAt = Date()
    private var cpuBefore = 0.0
    private var isStarted = false

    /// The launch comes first.
    private static let launchDelay: Duration = .seconds(30)
    private static let between: Duration = .seconds(3_600)

    /// For as long as the app runs. A look is two reads of the defaults, unless it is time. An hourly
    /// one needs no midnight, which a Mac that sleeps or shows nothing does not have.
    func start() {
        guard !isStarted, LaunchMode.isNormalLaunch else { return }
        isStarted = true
        Task {
            try? await Task.sleep(for: Self.launchDelay)
            while !Task.isCancelled {
                await sendIfDue()
                try? await Task.sleep(for: Self.between, tolerance: .seconds(600))
            }
        }
    }

    private func sendIfDue() async {
        MainThreadTrail.mark("check-in")
        let toSentry = TelemetryController.shared.isRunning && TelemetryController.performanceAllowed
        let toPostHog = AnalyticsController.shared.isRunning && TelemetryController.analyticsAllowed
        guard toSentry || toPostHog else { return }
        let store = PacerPreferences.store
        let (now, release) = (Date(), TelemetryController.release)
        let today = DayKey.of(now)
        guard let reason = CheckInSchedule.due(
            lastDay: store.string(forKey: CheckInSchedule.lastDayKey),
            lastRelease: store.string(forKey: CheckInSchedule.lastReleaseKey),
            today: today, release: release) else { return }
        if toPostHog { await waitForTheEngine() }
        // Before the work: whatever goes wrong below, once a day is once a day.
        store.set(today, forKey: CheckInSchedule.lastDayKey)
        store.set(release, forKey: CheckInSchedule.lastReleaseKey)

        let placed = await Self.placedWidgets()
        let counters = TelemetryCounters.drain()
        let cpu = Self.cpuSeconds()
        var parts = await macParts(now: now)
        parts += [
            CheckIn.widgets(placed), CheckIn.background(await Engine.agent.status().registration),
            ["build.config": .string(TelemetryController.buildConfig),
             "energy.cpu_seconds": .double(((cpu - cpuBefore) * 10).rounded() / 10)],
        ]
        let yesterday = Self.day(before: now)
        // Nothing of it goes to Sentry, so nobody is asked for Sentry alone.
        if toPostHog { parts.append(await Self.answers(of: DayKey.of(yesterday.start))) }
        let checkIn = CheckIn(day: today, reason: reason, parts, counters: counters)

        // What was counted yesterday went with the first one of today. Off the main actor: the
        // file is up to `WidgetRefreshLog.byteCap` of lines, each with a date to parse, and on the
        // main thread that took 2.9 s of a napped Mac behind the lock screen.
        let widgets = reason == .day
            ? await Task.detached(priority: .utility) { WidgetRefreshLog.entries() }.value
            : []
        if toPostHog { tellPostHog(checkIn, placed, widgets, yesterday) }
        if toSentry { tellSentry(checkIn, began: now, counters, widgets, yesterday, cpu: cpu - cpuBefore) }
        cpuBefore = cpu
    }

    /// Some minutes at most: just after an update it may still be starting. Then what it knows is
    /// left out.
    private func waitForTheEngine() async {
        for _ in 0..<20 {
            if case .answering = CoreFeed.shared.engine { return }
            try? await Task.sleep(for: .seconds(15))
        }
    }

    private func tellPostHog(_ checkIn: CheckIn, _ placed: [WidgetInventory.Item],
                             _ log: [WidgetRefreshLog.Entry], _ yesterday: DateInterval) {
        let event = checkIn.event(person: AnalyticsUsage.personProperties())
        // Every later event says this of the Mac too. What did not answer today is as it was.
        AnalyticsProfile.shared.save(AnalyticsProfile.shared.saved().merging(event.set) { _, new in new })
        Analytics.capture(event)
        let drawn = WidgetInventory.refreshCounts(log, since: yesterday.start, until: yesterday.end)
        Analytics.capture(WidgetInventory.event(placed, refreshes: drawn))
    }

    private func tellSentry(_ checkIn: CheckIn, began: Date, _ counters: [String: Int],
                            _ log: [WidgetRefreshLog.Entry], _ yesterday: DateInterval, cpu: Double) {
        Telemetry.count("checkin.snapshot", 1, attributes: checkIn.core)
        // With a child and a length: one without either was dropped on its way to Sentry.
        let end = Date()
        Telemetry.span(.init(
            op: "pacer.checkin", name: "daily check-in", start: began, end: end, attributes: checkIn.core,
            children: [.init(op: "checkin.gather", name: "checkin.gather", start: began, end: end)]))
        for (key, count) in counters where !CounterRouting.isUsage(key) { Telemetry.count(key, count) }
        Telemetry.gauge("energy.cpu_seconds", cpu, unit: .second)
        // The widgets have no network, and write down how long they took.
        for took in WidgetRefreshLog.durations(entries: log, since: yesterday.start, until: yesterday.end) {
            for ms in TelemetryBands.thinned(took.ms, limit: 200) {
                Telemetry.distribution("widget.timeline_ms", Double(ms), unit: .millisecond,
                                       attributes: ["kind": .string(took.kind), "family": .string(took.family)])
            }
        }
    }

    // MARK: - What is so

    private func macParts(now: Date) async -> [Telemetry.Attributes] {
        let (launches, unclean) = AppLaunch.takeCounts()
        let launchedAt = launchedAt
        // Asks another process, which has taken seconds (PACER-N).
        let isLoginItem = await LoginItemController.statusOffMain() == .enabled
        return await Task.detached(priority: .utility) {
            let store = PacerPreferences.store
            let sparkle = UserDefaults.standard.object(forKey: "SULastCheckTime") as? Date
            return [
                CheckIn.choices(store, menuBar: .atLaunch(copy: PacerPreferences.privateStore, before: store)),
                CheckIn.install(store, now: now),
                CheckIn.life(store, launches: launches, uncleanExits: unclean, launchedAt: launchedAt,
                             isLoginItem: isLoginItem, sparkleChecked: sparkle, now: now),
                CheckIn.mac(logs: .homeDirectory.appending(path: "Library/Logs/Pacer")),
            ]
        }.value
    }

    private static func answers(of yesterday: String) async -> Telemetry.Attributes {
        let answers = await CheckInAnswers(of: yesterday, CoreFeed.shared.client) {
            try await MacSetup.program.lookAtSetup(for: SetupWish(limits: true, agents: true, requests: true))
        }
        return await Task.detached(priority: .utility) {
            answers.fields(oldHistory: OldHistory.ofThisMac?.isThere == true, oldSkill: OldSkill())
        }.value
    }

    private static func day(before now: Date) -> DateInterval {
        let today = Calendar.current.startOfDay(for: now)
        return DateInterval(start: Calendar.current.date(byAdding: .day, value: -1, to: today) ?? today, end: today)
    }

    /// Of the app itself, since it started.
    private static func cpuSeconds() -> Double {
        var usage = rusage()
        guard getrusage(RUSAGE_SELF, &usage) == 0 else { return 0 }
        return [usage.ru_utime, usage.ru_stime].reduce(0) { $0 + Double($1.tv_sec) + Double($1.tv_usec) / 1_000_000 }
    }

    /// With what somebody chose for each, in words of ours: which kinds of window, how far back,
    /// whether it is about one project, and never which.
    private static func placedWidgets() async -> [WidgetInventory.Item] {
        await withCheckedContinuation { continuation in
            WidgetCenter.shared.getCurrentConfigurations { result in
                let placed = (try? result.get()) ?? []
                continuation.resume(returning: placed.map {
                    WidgetInventory.Item(kind: $0.kind, family: "\($0.family)", fields: choices($0))
                })
            }
        }
    }

    nonisolated private static func choices(_ widget: WidgetInfo) -> [String: String] {
        func windows(_ first: PaceWindowEntity?, _ second: PaceWindowEntity?) -> [String: String] {
            ["primary_window": WidgetInventory.windowField(first?.id),
             "secondary_window": WidgetInventory.windowField(second?.id)]
        }
        if let chose = widget.widgetConfigurationIntent(of: PaceChartConfigurationIntent.self) {
            return windows(chose.primaryWindow, chose.secondaryWindow)
        }
        if let chose = widget.widgetConfigurationIntent(of: PaceGaugesConfigurationIntent.self) {
            return windows(chose.primaryWindow, chose.secondaryWindow)
        }
        if let chose = widget.widgetConfigurationIntent(of: DailyChartConfigurationIntent.self) {
            return ["range": WidgetInventory.rangeField(chose.range.rawValue)]
        }
        if let chose = widget.widgetConfigurationIntent(of: TopProjectsConfigurationIntent.self) {
            return ["range": WidgetInventory.rangeField(chose.range.rawValue),
                    "pinned_project": chose.pinnedProject == nil ? "false" : "true"]
        }
        return [:]
    }
}
