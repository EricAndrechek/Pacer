import Darwin
import Foundation
import PacerCore
import Synchronization
// `_spi(Private)` for the two things Sentry's own hang tracker uses to build
// its event: every thread's stack (`threadInspector`) and the binary images
// those stacks need for symbolication (`debugImageProvider`). Both are in the
// shipped xcframework's private interface from 9.30 to 9.33; if a release
// renames them, this file stops compiling rather than reporting less.
@_spi(Private) @preconcurrency import Sentry

/// Turns `HangWatch` events into Sentry reports. Sentry's own hang tracking is
/// off (`TelemetryController.configure`); this replaces it. Why, and how a
/// hang is detected: `HangWatch`.
///
/// - `.began` (the main thread stuck for 2 s and still stuck): an
///   "App Hanging" event with every thread's stack, sent at once, so it
///   reaches Sentry even if the app never gets free. It is the event Sentry's
///   tracker built (same type, mechanism and message), so it joins the same
///   issues, plus a `hang.phase` tag (`launch` or `running`). A marker goes on
///   disk (`HangMarker`).
/// - `.continuing`, every 5 s: the marker's "last seen" moves on.
/// - `.ended`: the length as `main_thread.hang_ms` (`ended=recovered`), a
///   breadcrumb and a log line; the marker goes.
/// - Next launch, marker still there: the app ended while hung (force quit,
///   an update replacing it, a crash): `main_thread.hang_ms` with
///   `ended=terminated` and the length it had reached, with the version that
///   hung.
///
/// Volume: one event per hang, under the `.hang` cap in `beforeSend` (10 a day,
/// 3 on a Debug build); the metric under the per-name metric cap. Nothing runs
/// while the main thread is responsive. A hang nobody could feel (every
/// display asleep, or the screen locked with nothing of Pacer on screen) sends
/// no event and is counted instead (`HangReportPolicy`, #616).
enum HangReporter {

    /// Started at `.began`, read at `.ended`: the process's ledger over the
    /// stuck stretch. The "App Hanging" event goes out at `.began`, before there
    /// is a span to judge, so the verdict rides the end-of-hang metric and log
    /// line, not the event's tags. A lock: `HangWatch`'s queue writes it.
    private static let span = Mutex<WorkMeter?>(nil)

    /// How macOS was treating Pacer while it was stuck (#598): a reading at
    /// `.began` and one per heartbeat, summed for the end-of-hang line and
    /// metric. Same lifetime and lock discipline as `span`.
    private static let scheduling = Mutex<HangSchedulingTally?>(nil)

    static let threshold: TimeInterval = 2
    static let heartbeat: TimeInterval = 5

    /// The message Sentry's tracker used, so existing issues keep grouping.
    static let message = "App hanging for at least \(Int(threshold * 1000)) ms."

    /// Called on `HangWatch`'s queue.
    static func handle(_ event: HangWatch.Event) {
        switch event {
        case .began(let hang):
            guard !isBeingTraced else { return }
            // The window server is asked on its own thread: if it is what is
            // stuck, the marker and the report must not wait for it. It is
            // collected after both, with a short wait; unknown if it is not in.
            let lockRead = ScreenLock.PendingRead.start()
            writeMarker(for: hang)
            span.withLock { $0 = WorkMeter() }
            // While it is stuck: App-Napped or not, the main thread's priority
            // and ceiling, runnable or waiting, what of Pacer is on screen,
            // whether the screen is locked. Off the main thread by
            // construction (this is `HangWatch`'s queue).
            let reading = SchedulingSnapshot.read()
            let presence = AppPresence.current
            // Every thread's stack, once, for both the send and the log. The
            // log line is written for every hang, sent or not: Sentry's daily
            // cap leaves most hangs with no stack anywhere otherwise.
            // Only while the SDK runs: with crash reports off, in a diagnostic
            // launch or with PACER_TELEMETRY=off it was never started, and its
            // internals are not something to reach into mid-hang. The line is
            // then written without frames.
            let threads = SentrySDK.isEnabled
                ? SentryDependencyContainer.sharedInstance().threadInspector.getCurrentThreadsWithStackTrace()
                : []
            var tally = HangSchedulingTally()
            tally.add(reading, presence: presence, screenLocked: lockRead.value(waitingUpTo: 0.1),
                      dataPathHeld: DataPathActivity.shared.isHeld)
            scheduling.withLock { $0 = tally }
            // Displays asleep, or the screen locked with nothing of Pacer on
            // screen (#616): nobody could feel it, so counted, not sent
            // (`HangReportPolicy`). Decided from this first reading, the one
            // the event's tags carry; a lock read not in yet is unclear, and
            // sent. The marker and log line stay, so a real force-quit is
            // still reported.
            let decision = HangReportPolicy.decide(displaysAsleep: HangReportPolicy.displaysAsleepNow(), tally: tally)
            if TelemetryController.crashAllowed, HangReportPolicy.admit(decision) {
                capture(hang, threads: threads, schedulingTags: HangMacState.scheduling(tally, prefix: "hang."))
            }
            Log.write("Hang", "main thread stuck \(Int(hang.duration * 1000)) ms and counting (\(phase(hang)))"
                      + macSuffix(verdict: nil)
                      + SchedulingLog.hangFragment(tally, thermal: ProcessInfo.processInfo.thermalState)
                      + (topFrames(of: threads).map { " · top frames: \($0)" } ?? ""))
        case .continuing:
            // One more reading per heartbeat (5 s), only while stuck.
            let reading = SchedulingSnapshot.read()
            let presence = AppPresence.current
            let held = DataPathActivity.shared.isHeld
            let lockRead = ScreenLock.PendingRead.start()
            // The marker first: it is what a force-quit leaves behind, and the
            // window server is the one thing a hang may be waiting on.
            if let url = HangMarker.defaultURL(), var marker = HangMarker.read(at: url) {
                marker.lastSeenAt = Date()
                try? marker.write(to: url)
            }
            let locked = lockRead.value(waitingUpTo: 0.5)
            scheduling.withLock { $0?.add(reading, presence: presence, screenLocked: locked, dataPathHeld: held) }
        case .ended(let hang):
            if let url = HangMarker.defaultURL() { HangMarker.remove(at: url) }
            let ms = hang.duration * 1000
            // Only the stretch since `.began` (the first 2 s are not measured),
            // and omitted if no `.began` reached this process.
            let verdict = span.withLock { meter -> WorkVerdict? in
                defer { meter = nil }
                return meter?.finish().verdict
            }
            var attributes: Telemetry.Attributes = ["phase": .string(phase(hang)), "ended": .string("recovered")]
            if let verdict { attributes["verdict"] = .string(verdict.rawValue) }
            // Every reading was taken while it was stuck, never now: an unlock
            // lifts the nap and uncovers the windows as it frees the thread.
            // Omitted, like the verdict, if no `.began` reached this process.
            let tally = scheduling.withLock { tally -> HangSchedulingTally? in
                defer { tally = nil }
                return tally
            }
            var schedulingSuffix = ""
            if let tally {
                for (key, value) in HangMacState.scheduling(tally) { attributes[key] = .string(value) }
                schedulingSuffix = SchedulingLog.hangFragment(tally, thermal: ProcessInfo.processInfo.thermalState)
            }
            Telemetry.distribution("main_thread.hang_ms", ms, unit: .millisecond, attributes: attributes)
            Telemetry.breadcrumb("hang", "\(Int(ms)) ms (\(phase(hang)))")
            Log.write("Hang", "main thread was stuck \(Int(ms)) ms (\(phase(hang)))" + macSuffix(verdict: verdict)
                      + schedulingSuffix)
        }
    }

    /// A marker the previous process left: it ended while its main thread was
    /// stuck. Its "began" event went when the hang passed 2 s; this adds that
    /// it never came out. Call once at launch, after the sink is installed and
    /// before this process's own watch starts.
    static func reportLeftover() {
        guard let url = HangMarker.defaultURL(), let marker = HangMarker.takeLeftover(at: url) else { return }
        let ms = marker.duration * 1000
        let phase = marker.atLaunch ? "launch" : "running"
        Telemetry.distribution("main_thread.hang_ms", ms, unit: .millisecond,
                               attributes: ["phase": .string(phase), "ended": .string("terminated"),
                                            "version": .string(TelemetryScrubber.scrub(marker.version))])
        Telemetry.breadcrumb("hang", "previous run ended while stuck, \(Int(ms)) ms or more (\(phase))")
        Log.write("Hang", "previous run (\(marker.version)) ended while its main thread was stuck, \(Int(ms)) ms or more (\(phase))")
    }

    private static func macSuffix(verdict: WorkVerdict?) -> String {
        HangMacState.logSuffix(load: .current(), pressure: MemoryPressure.shared.level,
                               displaysAsleep: HangReportPolicy.displaysAsleepNow(), verdict: verdict)
    }

    private static func phase(_ hang: HangWatch.Hang) -> String { hang.atLaunch ? "launch" : "running" }

    private static func writeMarker(for hang: HangWatch.Hang) {
        guard let url = HangMarker.defaultURL() else { return }
        let now = Date()
        let marker = HangMarker(startedAt: now.addingTimeInterval(-hang.duration), lastSeenAt: now,
                                atLaunch: hang.atLaunch, version: AnalyticsController.appVersion)
        try? marker.write(to: url)
    }

    /// The event `SentryHangTrackingIntegration.anrDetected` builds on macOS,
    /// with a phase tag. Sent even without stacks: a hang with no stack still
    /// says that and when it happened.
    private static func capture(_ hang: HangWatch.Hang, threads: [SentryThread], schedulingTags: [String: String]) {
        let container = SentryDependencyContainer.sharedInstance()
        // Index 0 is the main thread (the inspector puts it first).
        let exception = Exception(value: message, type: "App Hanging")
        exception.mechanism = Mechanism(type: "AppHang")
        if let main = threads.first {
            exception.stacktrace = main.stacktrace
            exception.stacktrace?.snapshot = true
        }
        for (index, thread) in threads.enumerated() { thread.current = NSNumber(value: index == 0) }
        let event = Event(level: .error)
        event.exceptions = [exception]
        if !threads.isEmpty {
            event.threads = threads
            event.debugMeta = container.debugImageProvider.getDebugImagesFromCacheForThreads(threads: threads)
        }
        // Off the main thread, which is stuck: `MachineLoad` is sysctl and host
        // calls, `MemoryPressure.level` is behind its own lock, the display state
        // is a Mutex. Nothing here needs the main actor.
        var tags = HangMacState.tags(load: .current(), pressure: MemoryPressure.shared.level,
                                     displaysAsleep: HangReportPolicy.displaysAsleepNow())
        tags["hang.phase"] = phase(hang)
        // `hang.nap` and `hang.visible` (#598), fixed words.
        tags.merge(schedulingTags) { _, new in new }
        // Idle main thread (#507): the process was not scheduled, so one issue
        // for all of them instead of one per set of system frames.
        let frames = threads.first?.stacktrace?.frames.map {
            HangFingerprint.Frame(function: $0.function,
                                  address: $0.instructionAddress.flatMap(HangStackSummary.address),
                                  image: $0.package, inApp: $0.inApp?.boolValue)
        } ?? []
        let idle = HangIdleMain.isIdle(frames: frames)
        tags[HangIdleMain.tagKey] = idle ? HangIdleMain.idleTag : HangIdleMain.busyTag
        event.tags = tags
        // Sentry groups by the in-app frames; a hang spent wholly in system
        // code has only the entry point there, so those are split by what the
        // run loop was running (#437). It decides from Sentry's in-app marks
        // before naming any frame, then names only Pacer's entry point and
        // the system-library frames it keys on (`package` is the image path).
        if idle {
            event.fingerprint = HangIdleMain.fingerprint
        } else if !frames.isEmpty {
            event.fingerprint = HangFingerprint.fingerprint(frames: frames)
        }
        SentrySDK.capture(event: event)
    }

    /// The main thread's innermost frames, names only (`HangStackSummary`).
    private static func topFrames(of threads: [SentryThread]) -> String? {
        guard let frames = threads.first?.stacktrace?.frames else { return nil }
        return HangStackSummary.format(frames: frames.map { ($0.function, $0.instructionAddress) })
    }

    /// A debugger stopped at a breakpoint is not a hang.
    private static var isBeingTraced: Bool { DebuggerProbe.isAttached }
}
