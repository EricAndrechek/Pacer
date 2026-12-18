import Foundation
import Observation
import PacerCore
import Synchronization
@preconcurrency import Sentry

/// Crash reports and performance data, sent to Pacer's Sentry project.
/// Product usage events go to PostHog instead (`AnalyticsController`). The plan,
/// the decisions behind it and every signal are in docs/telemetry-plan.md;
/// the rules for adding a signal are in AGENTS.md → Telemetry.
///
/// **When it runs**: the user's own app only (`LaunchMode.isNormalLaunch`),
/// with a DSN in Info.plist (`PacerSentryDSN`; empty for builds from source),
/// unless `PACER_TELEMETRY=off`, and only when at least one of the two
/// Settings → Privacy toggles is on. Both default to on. What each toggle
/// allows, and the migration from the first release's meaning, is
/// `TelemetryConsent`.
///
/// **The toggles are read on every send**, not at start: turning one off stops
/// that kind of data immediately without restarting the SDK (sentry-cocoa does
/// not document start-after-close as supported). With both off at launch the
/// SDK never starts.
///
/// **What it never does**: automatic network, file or Core Data capture (the
/// OAuth poller carries a bearer token, and file spans carry paths), screenshots,
/// view hierarchies, forwarding `Log` lines. Everything that leaves goes through
/// `TelemetryScrubber`.
@MainActor
final class TelemetryController {

    static let shared = TelemetryController()

    private(set) var isRunning = false
    private var sessionDay: String?
    /// Whether the scope carries the PostHog person link; nil until first set.
    private var postHogLinked: Bool?
    /// Held for the life of the process; see `HangReporter`.
    private var hangWatch: HangWatch?
    private var observers: [NSObjectProtocol] = []

    // MARK: - Start

    func startIfAllowed() {
        guard !isRunning, LaunchMode.isNormalLaunch else { return }
        guard ProcessInfo.processInfo.environment["PACER_TELEMETRY"] != "off" else { return }
        guard let dsn = Self.dsn else { return }
        let store = PacerPreferences.store
        TelemetryConsent.migrate(store: store)
        guard PacerPreferences.telemetryCrashReportsEnabled(from: store)
                || PacerPreferences.telemetryUsageDataEnabled(from: store) else { return }

        // Debug builds get the tighter send caps (TelemetryBudget.Limits).
        #if DEBUG
        TelemetryBudget.shared.useLimits(.debug)
        #endif
        SentrySDK.start { options in
            Self.configure(options, dsn: dsn)
        }
        isRunning = true
        Telemetry.install(SentryTelemetrySink())
        // Before the store opens (this runs in `PacerAppDelegate.init`), so a
        // migration that freezes the launch is caught while it is frozen.
        HangReporter.reportLeftover()
        // This is the main thread (`PacerAppDelegate.init`): record it, so the
        // hang reporter can ask the kernel about it from its own queue (#598).
        MainThreadIdentity.capture()
        hangWatch = HangWatch(runLoop: CFRunLoopGetMain(), threshold: HangReporter.threshold,
                              heartbeat: HangReporter.heartbeat, startsBusy: true,
                              handler: HangReporter.handle)
        tagScope()
        syncPostHogLink(on: Self.analyticsAllowed)
        if Self.performanceAllowed { startSession() }
        observe()
        // The budget's saved counts, read now off main rather than by the
        // first send, which may be the main thread's.
        Task.detached(priority: .utility) { TelemetryBudget.shared.preload() }
        Log.write("Telemetry", "started · \(Self.environment) · crash=\(Self.crashAllowed) performance=\(Self.performanceAllowed) usage=\(Self.analyticsAllowed)")
    }

    /// Ends the day's session and sends what is queued before the app quits.
    /// Bounded: quitting must not wait on the network.
    ///
    /// The wait happens off the main thread. On main, a slow network held it
    /// for the whole 2 s, which is `HangWatch`'s threshold: the quit itself
    /// was reported as a hang, and the process ending mid-"hang" left a marker
    /// the next launch reported again as `ended=terminated`.
    func prepareForTermination() async {
        guard isRunning else { return }
        if sessionDay != nil { SentrySDK.endSession() }
        sessionDay = nil
        // The budget flush waits on a `cfprefsd` write (`persistQueue.sync`), so
        // it runs here with the Sentry flush, not on main (PACER-1V). Still
        // before the final Sentry flush.
        await Task.detached(priority: .userInitiated) {
            TelemetryBudget.shared.flush()
            SentrySDK.flush(timeout: 2)
        }.value
    }

    /// Send what is queued now, waiting at most `timeout`: for a report made
    /// just before the app ends itself (the store alert's `exit`), which
    /// would otherwise wait on disk for a next launch that may never come.
    func flush(timeout: TimeInterval) {
        guard isRunning else { return }
        SentrySDK.flush(timeout: timeout)
    }

    /// Scope tags every crash, hang and MetricKit report carries.
    /// `arena.cpu_mode` follows the arena's governor (full core when plugged
    /// in and idle, a fifth otherwise, `multi` under Speed up, `paused` at critical memory pressure), so a report says which was on when it was sent.
    /// When each busy mode was on is kept too (`ArenaBusyModeLog`), for a CPU
    /// report that arrives after it ended. PacerCore only calls the closure on
    /// a change, off the main thread; here it is a tag write and, as a busy
    /// mode starts or ends, a small defaults write.
    private func tagScope() {
        SentrySDK.configureScope { $0.setTag(value: Self.buildConfig, key: "build.config") }
        let busyModes = ArenaBusyModeLog.shared
        let tag: @Sendable (String) -> Void = { mode in
            SentrySDK.configureScope { $0.setTag(value: mode, key: "arena.cpu_mode") }
            busyModes.note(mode)
        }
        ArenaBudgetGovernor.onModeChange = tag
        if let mode = ArenaBudgetGovernor.lastModeName { tag(mode) }
    }

    /// Every Sentry event links to the same Mac's PostHog person page
    /// (`PostHogPersonLink`): one install id names the Mac in both tools.
    /// Only while Usage data is on; with it off there is no PostHog person.
    ///
    /// A context, not a tag: Sentry shows a context's URL value as a link
    /// that opens the page, while a tag value is a search filter, and tags
    /// are run through the scrubber, whose long-token rule needed an
    /// exemption for this URL (which it now has, tested, in case the link is
    /// ever quoted anywhere that is scrubbed).
    private func syncPostHogLink(on: Bool) {
        guard on != postHogLinked else { return }
        postHogLinked = on
        if on, let id = AnalyticsIdentity.installId(in: URL(fileURLWithPath: Self.cacheDirectory)) {
            let url = PostHogPersonLink.url(installId: id)
            SentrySDK.configureScope { $0.setContext(value: ["url": url], key: "posthog") }
        } else {
            SentrySDK.configureScope { $0.removeContext(key: "posthog") }
        }
    }

    // MARK: - Options

    private static func configure(_ o: Options, dsn: String) {
        o.dsn = dsn
        o.releaseName = release
        o.environment = environment
        // Eric's decision (2026-10-21): collect the IP so Sentry can say where
        // users are (country/city). It also attaches Sentry's install id to
        // logs and metrics, which is what counts distinct Macs.
        o.sendDefaultPii = true
        // Shared with nothing today, but in the App Group so cache cleaners do
        // not reset the install id and the CLI can read it for problem reports.
        o.cacheDirectoryPath = cacheDirectory
        // Sessions are one per Mac per day, managed below. Sentry's automatic
        // ones start when the app becomes active, which a menu-bar app rarely
        // is, so they would count window opens instead of running Macs.
        o.enableAutoSessionTracking = false

        o.enableUncaughtNSExceptionReporting = true
        // Hangs are Pacer's own (`HangWatch`, `HangReporter`), which sends the
        // same event. On macOS the SDK has only its first tracker: it records
        // nothing when its own thread wakes late, says "at least 2000 ms" for a
        // one-minute freeze, keeps hangs that end in a kill to iOS, and wakes
        // 2.5 times a second while the app idles. A user's frozen 0.8.1
        // launches (2026-11-05) reached Sentry as sessions and nothing else.
        o.enableAppHangTracking = false
        o.enableMetricKit = true

        // Off: everything automatic that could carry a token, a path or a
        // project name. (Screenshots, view hierarchies and UI-interaction
        // tracing are iOS-only options; the macOS SDK has none to turn off.)
        o.enableSwizzling = false
        o.enableNetworkTracking = false
        o.enableNetworkBreadcrumbs = false
        o.enableCaptureFailedRequests = false
        o.tracePropagationTargets = []
        o.enableFileIOTracing = false
        o.enableCoreDataTracing = false
        o.enableAutoBreadcrumbTracking = false
        o.enableAutoPerformanceTracing = false
        o.enableLogs = false
        o.maxBreadcrumbs = 50

        // Only transactions we start ourselves exist, and each says whether it
        // is sampled (`SentryTelemetrySink`); everything else is dropped.
        // This is also where transactions are capped: a root transaction over
        // today's budget is sampled at 0 and never built (TelemetryBudget).
        o.tracesSampler = { context in
            guard let sample = context.customSamplingContext?[SentryTelemetrySink.sampleKey] as? NSNumber,
                  sample.doubleValue > 0 else { return 0 }
            let op = context.transactionContext.operation
            return TelemetryBudget.shared.takeTransaction(op: op) ? sample : 0
        }

        o.beforeSend = { event in
            guard TelemetryController.crashAllowed else { return nil }
            // Transactions arrive here too and are budgeted in `tracesSampler`;
            // feedback is budgeted where it is sent (FeedbackView); a problem
            // event the sink already budgeted (`takePrebudgeted`) spends nothing here.
            if !TelemetryController.takePrebudgeted(event),
               let kind = TelemetryController.budgetKind(event), !TelemetryBudget.shared.take(kind) {
                return nil
            }
            TelemetryController.demoteGraderCPUReport(event)
            TelemetryController.scrub(event)
            return event
        }
        o.beforeBreadcrumb = { crumb in
            if let message = crumb.message { crumb.message = TelemetryScrubber.scrub(message) }
            return crumb
        }
        o.beforeSendSpan = { span in
            // Spans arrive only inside transactions we built; scrub their data
            // anyway, since a description can quote an error.
            if let description = span.spanDescription { span.spanDescription = TelemetryScrubber.scrub(description) }
            return span
        }
        o.beforeSendMetric = { metric in
            guard TelemetryController.performanceAllowed,
                  TelemetryBudget.shared.takeMetric(metric.name) else { return nil }
            return metric
        }
    }

    /// Events whose budget was spent where they were made (`Telemetry.problem`,
    /// which reports whether it was taken), by event id, so `beforeSend`
    /// does not spend it twice.
    nonisolated private static let prebudgeted = Mutex<Set<String>>([])

    nonisolated static func notePrebudgeted(_ event: Event) {
        let id = event.eventId.sentryIdString
        prebudgeted.withLock { _ = $0.insert(id) }
    }

    /// True once for an event noted above, which is then forgotten.
    nonisolated static func takePrebudgeted(_ event: Event) -> Bool {
        let id = event.eventId.sentryIdString
        return prebudgeted.withLock { $0.remove(id) != nil }
    }

    /// Which daily budget an event spends (`TelemetryBudget.kind`); nil for
    /// transactions and feedback, which are budgeted elsewhere.
    nonisolated static func budgetKind(_ event: Event) -> TelemetryBudget.Kind? {
        let mechanism = event.exceptions?.first?.mechanism
        return TelemetryBudget.kind(eventType: event.type, mechanism: mechanism?.type,
                                    fatal: event.level == .fatal,
                                    handled: mechanism?.handled?.boolValue)
    }

    /// A CPU report the forecast grader plausibly caused (PACER-Z, PACER-C)
    /// is recorded at `info` under one fingerprint, so it neither emails nor
    /// reopens an issue each time. It still spends the MetricKit budget above.
    /// The evidence is the arena's mode in the report's own minutes and the CPU
    /// rate: frames carry no names here (`MetricKitCPUClassifier`).
    nonisolated private static func demoteGraderCPUReport(_ event: Event) {
        let exception = event.exceptions?.first
        guard exception?.mechanism?.type == MetricKitCPUClassifier.mechanism else { return }
        let decision = MetricKitCPUClassifier.decide(
            mechanism: exception?.mechanism?.type, exceptionValue: exception?.value, timestamp: event.timestamp,
            modes: ArenaBusyModeLog.shared.modes, cores: ProcessInfo.processInfo.activeProcessorCount)
        guard decision == .demoteAsArena else { return }
        event.level = .info
        event.fingerprint = MetricKitCPUClassifier.fingerprint
    }

    nonisolated private static func scrub(_ event: Event) {
        if let message = event.message?.formatted {
            event.message = SentryMessage(formatted: TelemetryScrubber.scrub(message))
        }
        for exception in event.exceptions ?? [] {
            if let value = exception.value { exception.value = TelemetryScrubber.scrub(value) }
        }
        for crumb in event.breadcrumbs ?? [] {
            if let message = crumb.message { crumb.message = TelemetryScrubber.scrub(message) }
        }
        if let extra = event.extra { event.extra = TelemetryScrubber.scrub(extra) }
        if let tags = event.tags { event.tags = tags.mapValues { TelemetryScrubber.scrub($0) } }
        // Symbol names resolved on the Mac (`HangFingerprint`).
        if let fingerprint = event.fingerprint { event.fingerprint = fingerprint.map { TelemetryScrubber.scrub($0) } }
    }

    // MARK: - Toggles, read live

    /// Each reads `TelemetryConsent.current`: the store's toggles ANDed with
    /// what Settings last wrote in this process, so a toggle turned off, in
    /// Settings or from outside, stops sends at once even where a read on a
    /// send's thread lags the write (#505).
    nonisolated static var crashAllowed: Bool {
        TelemetryConsent.current(store: PacerPreferences.store).crashes
    }
    /// Performance metrics and spans, sessions, forecast accuracy and the
    /// minimal check-in: the crash toggle, unless the migration holds them
    /// off for someone who had refused "usage data" before it meant PostHog.
    nonisolated static var performanceAllowed: Bool {
        TelemetryConsent.current(store: PacerPreferences.store).performance
    }
    /// PostHog usage events ("Usage data").
    nonisolated static var analyticsAllowed: Bool {
        TelemetryConsent.current(store: PacerPreferences.store).usage
    }

    // MARK: - Sessions: one per Mac per local day

    private func startSession() {
        // `startSession` ends the open one cleanly (`exited`) before starting,
        // so a day change is one call.
        SentrySDK.startSession()
        sessionDay = PacerToday.shared.key
    }

    private func observe() {
        // Day rollover: PacerToday already turns NSCalendarDayChanged and wake
        // into a published day key, so no timer of our own.
        trackDay()
        // The crash/performance toggle (and the migration hold): end the
        // session when it goes off, start one when it comes back on.
        let store = PacerPreferences.store
        // No queue, and a hop (#456): defaults post this on the writer's
        // thread, and the poller and the telemetry budget write off main;
        // `queue: .main` made each such write wait until main ran this.
        observers.append(NotificationCenter.default.addObserver(
            forName: UserDefaults.didChangeNotification, object: store, queue: nil
        ) { [weak self] _ in
            Task { @MainActor in self?.togglesMayHaveChanged() }
        })
    }

    /// Any write to the App Group defaults lands here (the send budget writes
    /// every ten seconds or so), and reading the toggles can be a synchronous
    /// round trip to `cfprefsd`: done on main, it hung the app (Sentry
    /// PACER-1S). So the toggles are read off main, and main only acts on
    /// what changed. A write during a read asks for one more read, so the last
    /// change is never missed.
    private var toggleRead: (pending: Bool, again: Bool) = (false, false)
    /// Settings changed a toggle: act on it now rather than waiting for the
    /// store's notification (#505).
    func togglesWritten() { togglesMayHaveChanged() }

    private func togglesMayHaveChanged() {
        guard !toggleRead.pending else { toggleRead.again = true; return }
        toggleRead = (true, false)
        Task { [weak self] in
            let (performance, usage) = await Task.detached(priority: .utility) {
                (Self.performanceAllowed, Self.analyticsAllowed)
            }.value
            guard let self else { return }
            self.syncSessionWithToggle(on: performance)
            self.syncPostHogLink(on: usage)
            let again = self.toggleRead.again
            self.toggleRead = (false, false)
            if again { self.togglesMayHaveChanged() }
        }
    }

    private func trackDay() {
        withObservationTracking {
            _ = PacerToday.shared.key
        } onChange: { [weak self] in
            Task { @MainActor in
                guard let self else { return }
                if self.sessionDay != nil, self.sessionDay != PacerToday.shared.key, Self.performanceAllowed {
                    self.startSession()
                }
                self.trackDay()
            }
        }
    }

    private func syncSessionWithToggle(on: Bool) {
        if on, sessionDay == nil {
            startSession()
        } else if !on, sessionDay != nil {
            SentrySDK.endSession()
            sessionDay = nil
        }
    }

    // MARK: - Identity

    nonisolated static var dsn: String? {
        guard let raw = Bundle.main.object(forInfoDictionaryKey: "PacerSentryDSN") as? String,
              raw.hasPrefix("https://") else { return nil }
        return raw
    }

    /// Debug builds are `make install` builds: they stay out of the real
    /// numbers. Their version is the last release's tag (bin/build-git-info.sh)
    /// and their build a timestamp, so neither says which build they are.
    nonisolated static var environment: String {
        #if DEBUG
        "development"
        #else
        "production"
        #endif
    }

    /// `debug` for `make install` builds, `release` for shipped ones.
    nonisolated static var buildConfig: String {
        #if DEBUG
        "debug"
        #else
        "release"
        #endif
    }

    nonisolated static var release: String {
        #if DEBUG
        // The build number is a per-build timestamp: each dev build is its own
        // release, so an issue can be "resolved in next release" and a
        // regression is seen (a bare `@dev` never could be).
        "com.ericandrechek.pacer@dev+\(Bundle.main.infoDictionary?["CFBundleVersion"] as? String ?? "0")"
        #else
        let info = Bundle.main.infoDictionary ?? [:]
        let version = info["CFBundleShortVersionString"] as? String ?? "0"
        let build = info["CFBundleVersion"] as? String ?? "0"
        return "com.ericandrechek.pacer@\(version)+\(build)"
        #endif
    }

    nonisolated static var cacheDirectory: String {
        if let group = try? PacerStore.sharedContainerURL().appendingPathComponent("Sentry", isDirectory: true) {
            try? FileManager.default.createDirectory(at: group, withIntermediateDirectories: true)
            return group.path
        }
        return NSSearchPathForDirectoriesInDomains(.cachesDirectory, .userDomainMask, true).first ?? ""
    }
}
