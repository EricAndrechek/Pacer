import AppKit
import Foundation
import PacerCore

/// Logs when the main thread goes longer than a frame budget without being
/// able to handle input.
///
/// Added because "switching accounts takes about five seconds" could not be
/// explained by anything measurable: the pace chart's own load was 578 ms and
/// already off the main actor, and every other query on the dashboard reads a
/// table of a few hundred rows. Guessing produced three plausible culprits and
/// no evidence. This produces evidence — a timestamped duration for every main
/// thread stall, so a slow interaction says how long it blocked and when.
///
/// **It watches the run loop, not a timer.** The first version ran a 20 Hz
/// timer and logged whenever a tick came late. macOS throttles a background
/// app's timers, so while the user was working in another app every tick came
/// late and logged: ~16,000 lines an hour, for four days, while clicks in the
/// same hours were delivered in 2–4 ms (#168). Observers are only called when
/// the loop runs, so throttling cannot fake a stall, and there is no timer
/// waking the app twenty times a second to look.
///
/// The observing and the accounting are `RunLoopStallObserver` and
/// `RunLoopStallMeter` in PacerCore, where a unit test runs them against a real
/// run loop.
@MainActor
final class MainThreadStallWatchdog {
    static let shared = MainThreadStallWatchdog()

    private var observer: RunLoopStallObserver?

    /// Whether every display is asleep, so a stall line says whether anyone
    /// could have felt it.
    ///
    /// The rate of these lines depends far more on this than on any build.
    /// Over 141 hours of one Mac's log before #403, hours with the displays
    /// asleep ran about 1,460 stalls an hour and hours with them awake about
    /// 300. Asleep, the whole process ran slower, not just the main thread:
    /// on #403 the same forecast refit took a median 15 s of CPU against 6 s
    /// awake, and the stalls were 80-95% waiting rather than working.
    /// Comparing two builds across a change of display state read as a 4x
    /// regression (#403) that was not one.
    ///
    /// Mirrored into `DisplaySleepState`, which `HangReporter` reads from
    /// another queue to hold back hang events nobody could feel, and reported
    /// to `ViewRefreshGate`, which holds the dashboard's refreshes while every
    /// display is asleep (#407) once CoreGraphics confirms every online
    /// display is.
    private var displaysAsleep = false {
        didSet {
            DisplaySleepState.set(asleep: displaysAsleep)
            ViewRefreshGate.shared.displaysReported(asleep: displaysAsleep)
        }
    }
    private var sleepObservers: [NSObjectProtocol] = []
    /// loginwindow's lock and unlock notices, reported to `ViewRefreshGate`,
    /// which holds what is drawn while the screen is locked (#616).
    private let lockNotices = ScreenLockNotices()
    /// Signs that someone may be back at the screen, so the gate can check a
    /// lock it holds for against the window server (#616).
    private var lookingObservers: [NSObjectProtocol] = []

    private init() {}

    func start() {
        guard observer == nil else { return }
        // On main, so stall and hang lines can say how the kernel was
        // treating the main thread (#598). The telemetry controller captured
        // it already if it started; this covers a launch with telemetry off.
        MainThreadIdentity.capture()
        // Seeded from the main display: a launch while the displays sleep (an
        // install over a locked screen) gets no `screensDidSleep` of its own.
        displaysAsleep = CGDisplayIsAsleep(CGMainDisplayID()) != 0
        let workspace = NSWorkspace.shared.notificationCenter
        sleepObservers = [
            workspace.addObserver(forName: NSWorkspace.screensDidSleepNotification,
                                  object: nil, queue: .main) { _ in
                MainActor.assumeIsolated { MainThreadStallWatchdog.shared.displaysAsleep = true }
            },
            workspace.addObserver(forName: NSWorkspace.screensDidWakeNotification,
                                  object: nil, queue: .main) { _ in
                MainActor.assumeIsolated { MainThreadStallWatchdog.shared.displaysAsleep = false }
            },
        ]
        // A display added or removed (an external screen, Sidecar, a screen
        // sharing session's virtual display) can end "every display asleep"
        // without a wake notification. Called twice per change; the second,
        // without `beginConfigurationFlag`, is after it.
        CGDisplayRegisterReconfigurationCallback({ _, flags, _ in
            guard !flags.contains(.beginConfigurationFlag) else { return }
            DispatchQueue.main.async {
                MainActor.assumeIsolated { ViewRefreshGate.shared.displaysMayHaveChanged() }
            }
        }, nil)
        // The screen lock (#616): behind it the lock screen covers every
        // window while the displays stay lit, and drawing for nobody is what
        // the napped main thread spent its turns on. Seeded from the window
        // server, since a launch behind a locked screen (an install or a crash
        // relaunch) gets no notice of its own; nil there is unlocked. Asked
        // away from the main thread, as every look of the gate's is.
        ViewRefreshGate.shared.seedScreenLock()
        lockNotices.start()
        // Someone may be back: the app's windows, status item included,
        // turning visible, the app becoming active, a window becoming key.
        // None of that happens behind the lock screen, so the gate asks the
        // window server again and delivers unless it still says locked: an
        // unlock notice that never arrived cannot leave a view held in front
        // of anyone. A no-op while no lock holds. AppKit posts all three on
        // main.
        let center = NotificationCenter.default
        lookingObservers = [
            center.addObserver(forName: NSApplication.didChangeOcclusionStateNotification,
                               object: nil, queue: .main) { _ in
                MainActor.assumeIsolated {
                    guard NSApp.occlusionState.contains(.visible) else { return }
                    ViewRefreshGate.shared.screenMayBeUnlocked("app visible")
                }
            },
            center.addObserver(forName: NSApplication.didBecomeActiveNotification,
                               object: nil, queue: .main) { _ in
                MainActor.assumeIsolated { ViewRefreshGate.shared.screenMayBeUnlocked("app active") }
            },
            center.addObserver(forName: NSWindow.didBecomeKeyNotification,
                               object: nil, queue: .main) { _ in
                MainActor.assumeIsolated { ViewRefreshGate.shared.screenMayBeUnlocked("window key") }
            },
        ]
        // `cpu` is the main thread's own CPU time in the stretch. Close to the
        // wall time means it was working; far below means it was waiting (a
        // lock, a fetch blocked on another context's write) or throttled.
        observer = RunLoopStallObserver(runLoop: CFRunLoopGetMain(), threshold: 0.1) { stall in
            // The observer fires on the main run loop, so this is the main actor.
            // `ran` is what Pacer marked starting work in the stretch
            // (`MainThreadTrail`, #428), oldest first: the cause, where the
            // log line before a stall was only its neighbour.
            let end = ProcessInfo.processInfo.systemUptime
            let (asleep, holding, lockHeld, ran) = MainActor.assumeIsolated {
                (MainThreadStallWatchdog.shared.displaysAsleep, ViewRefreshGate.shared.isHolding,
                 ViewRefreshGate.shared.isHoldingForLock,
                 MainThreadTrail.tags(from: end - stall.wall, to: end))
            }
            // ` · displays asleep` stays the prefix the asleep rate is counted
            // by (#407: it should fall towards the awake rate). ` · views live`
            // marks the rare stretch the system reported sleep but a display
            // was still on, so the dashboard kept refreshing. ` · views held
            // (screen locked)` marks a stall behind the lock screen with the
            // displays lit, where the gate holds them too (#616): what it ran
            // should no longer be drawing. ` · ran: …` goes last, so neither
            // prefix moves.
            // A stall of 2 s or more also says how macOS was treating Pacer
            // (#598): App-Napped or not, the main thread's priority and
            // ceiling, what of Pacer was on screen, the thermal state.
            // Read here, on main, just after the stall: a few syscalls,
            // and only for stalls this long. If the nap ended with the
            // stall (an unlock lifts it), `nap` reads no and the `[Hang]`
            // line, which read it while stuck, has the answer. Before
            // ` · ran: …`, after the displays part, so neither prefix moves.
            let head = "stalled \(Int(stall.wall * 1000))ms (cpu \(Int(stall.cpu * 1000))ms)"
                + (asleep ? " · displays asleep" + (holding ? "" : " · views live") : "")
                + (!asleep && lockHeld ? " · views held (screen locked)" : "")
            let tail = ran.isEmpty ? "" : " · ran: " + ran.joined(separator: ", ")
            if stall.wall >= SchedulingLog.stallThreshold {
                let snapshot = SchedulingSnapshot.read()
                let presence = AppPresence.current
                let thermal = ProcessInfo.processInfo.thermalState
                // Whether the screen is locked is a round trip to the window
                // server, which the main thread is not to wait for: behind a
                // lock it is napped, and this is the line about a stall it
                // just had. Asked as the hang reporter asks, on a thread of
                // its own with one in flight at most, and the line is written
                // from here once it answered, or after 2 s with `screen ?`.
                let lock = ScreenLock.PendingRead.start()
                DispatchQueue.global(qos: .utility).async {
                    let sched = SchedulingLog.stallFragment(
                        snapshot, presence: presence, screenLocked: lock.value(waitingUpTo: 2), thermal: thermal)
                    Log.write("MainThread", head + sched + tail)
                }
            } else {
                Log.write("MainThread", head + tail)
            }
            // The log keeps every stall over 100 ms; telemetry sends only the
            // ones a person would feel (250 ms and up). The rest are one
            // in-memory tally, drained into the daily check-in.
            if stall.wall >= 0.25 {
                // Busy (working) vs waiting (a lock or throttled), in thirds.
                let busy = stall.wall > 0 ? stall.cpu / stall.wall : 0
                let cpuBucket = busy >= 0.66 ? "busy" : busy >= 0.33 ? "mixed" : "waiting"
                let pressure = MemoryPressure.shared.level.name
                let ms = stall.wall * 1000
                // Sent off main: a send runs the SDK's hooks and the send
                // budget, and recording a stall on main once caused the next
                // one (Sentry PACER-1R).
                DispatchQueue.global(qos: .utility).async {
                    Telemetry.distribution("main_thread.stall_ms", ms, unit: .millisecond,
                                           attributes: ["cpu": .string(cpuBucket), "pressure": .string(pressure)])
                    Telemetry.breadcrumb("stall", "\(Int(ms)) ms")
                }
            } else {
                TelemetryCounters.add("main_thread.stall_100ms")
            }
        }
    }
}

/// loginwindow's lock and unlock notices, passed to `ViewRefreshGate` (#616).
///
/// Registered with `.deliverImmediately` through the selector form, which is
/// the only one that takes a suspension behaviour: AppKit suspends
/// distributed notifications to an app that is not active, which Pacer nearly
/// always is not, and the default (coalesce) would hand over a lock notice
/// only when Pacer was next activated, after the unlock.
/// (`DiagnosticLaunchHandoff` posts its own with `deliverImmediately` for the
/// same reason; loginwindow's posts are not ours to set.)
private final class ScreenLockNotices: NSObject {
    func start() {
        let center = DistributedNotificationCenter.default()
        center.addObserver(self, selector: #selector(locked(_:)), name: ScreenLock.lockedNotice,
                           object: nil, suspensionBehavior: .deliverImmediately)
        center.addObserver(self, selector: #selector(unlocked(_:)), name: ScreenLock.unlockedNotice,
                           object: nil, suspensionBehavior: .deliverImmediately)
    }

    @objc private func locked(_ note: Notification) { report(locked: true) }
    @objc private func unlocked(_ note: Notification) { report(locked: false) }

    /// In the notice's own turn on main, which is where the distributed center
    /// delivers, so an unlock's delivery runs before anything else waiting
    /// there, as a wake's does. A delivery on another thread is hopped over.
    private func report(locked: Bool) {
        guard Thread.isMainThread else {
            DispatchQueue.main.async {
                MainActor.assumeIsolated { ViewRefreshGate.shared.screenLockReported(locked: locked) }
            }
            return
        }
        MainActor.assumeIsolated { ViewRefreshGate.shared.screenLockReported(locked: locked) }
    }
}
