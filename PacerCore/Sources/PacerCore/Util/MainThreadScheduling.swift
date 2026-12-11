import CoreGraphics
import Darwin
import Foundation
import Synchronization

/// The main thread, as the kernel knows it: captured once on the main thread so
/// a reader on another thread (the hang reporter, while the main thread is
/// stuck) can ask about it (#598).
///
/// Stored as bit patterns rather than a `pthread_t`, which is a pointer and not
/// `Sendable`. The main thread lives as long as the process, so neither value
/// goes stale.
public enum MainThreadIdentity {
    private struct Handle: Sendable {
        let pthread: UInt
        let port: mach_port_t
    }

    private static let handle = Mutex<Handle?>(nil)

    /// Record the main thread. Does nothing off the main thread or after the
    /// first call, so every early caller can make it.
    public static func capture() {
        guard pthread_main_np() != 0 else { return }
        let me = pthread_self()
        let captured = Handle(pthread: UInt(bitPattern: me), port: pthread_mach_thread_np(me))
        handle.withLock { if $0 == nil { $0 = captured } }
    }

    static var port: mach_port_t? { handle.withLock { $0?.port } }
    static var pthread: pthread_t? { handle.withLock { $0 }.flatMap { pthread_t(bitPattern: $0.pthread) } }
}

/// How macOS was treating Pacer at one moment: whether it had App-Napped the
/// process, what role it gave the app, and the main thread's priority, ceiling,
/// run state and requested QoS (#598).
///
/// **Why.** Under heavy load the main thread starved for minutes: 391 s with
/// 208 ms of CPU, displays awake. All 40 hangs of 10 s or more in the owner's
/// logs had the main thread on 7% of a core or less (most under 1%), and the
/// stack taken 2 s in was usually in Pacer's own code, so it was ready to run
/// and not given a core. Wall and CPU time cannot say why. The system log
/// could, afterwards: `runningboardd` had set Pacer's App Nap state to active
/// (`priority:Y cpu:Y`) 20 s before that hang, a minute after the screen
/// locked, and every one of the 40 fell while the screen was locked, the screen
/// saver was up or the displays slept. A napped process has every thread
/// clamped to priority 4, the background band (46 for an app on screen but not
/// in front, 47 for the front one), and a thread at 4 on a loaded Mac gets
/// almost nothing. These reads put that in Pacer's own log line, so the next
/// hang needs no trip through the system log.
///
/// **Cost.** A few syscalls, about a microsecond each, made only while a stall
/// or a hang is being reported, never per tick. All of it is safe off the main
/// thread.
///
/// **What each read is.**
/// - `napped`: `PROC_FLAG_SUPPRESSED` in `proc_pidinfo(PROC_PIDTBSDINFO)`'s
///   flags, defined in the public `mach/task_policy.h` as "Process is
///   suppressed". App Nap is the system suppressing the process; napped apps
///   carry the flag and their threads' ceiling is 4. Apple documents no API
///   for "am I napped", so this is the stable signal there is. Nil if the
///   call fails.
/// - `role`: `task_policy_get(TASK_CATEGORY_POLICY)`, the role the system has
///   given the process, in `mach/task_policy.h`'s terms: `foreground` and
///   `background` are a UI app in front and not in front.
/// - the main thread's `thread_info(THREAD_EXTENDED_INFO)`: base priority, its
///   ceiling (`maxPriority`, 63 normally, 4 when napped) and run state
///   (`runnable` covers running and ready to run: a starved thread is
///   runnable, a blocked one is waiting).
/// - `qos`: the QoS class the main thread asked for
///   (`pthread_get_qos_class_np`). It does not move with a clamp; the priority
///   and ceiling do, which is why both are read.
public struct SchedulingSnapshot: Sendable, Equatable {

    public enum RunState: String, Sendable, Equatable {
        case runnable, waiting, other
    }

    public var napped: Bool?
    public var role: String?
    public var runState: RunState?
    public var basePriority: Int?
    public var maxPriority: Int?
    public var qos: String?

    public init(napped: Bool? = nil, role: String? = nil, runState: RunState? = nil,
                basePriority: Int? = nil, maxPriority: Int? = nil, qos: String? = nil) {
        self.napped = napped; self.role = role; self.runState = runState
        self.basePriority = basePriority; self.maxPriority = maxPriority; self.qos = qos
    }

    /// Read now. The main thread's part is empty until `MainThreadIdentity`
    /// has captured it.
    public static func read() -> SchedulingSnapshot {
        var snapshot = SchedulingSnapshot(napped: readNapped(), role: readRole())
        if let port = MainThreadIdentity.port {
            var info = thread_extended_info_data_t()
            var count = mach_msg_type_number_t(
                MemoryLayout<thread_extended_info_data_t>.size / MemoryLayout<natural_t>.size)
            let result = withUnsafeMutablePointer(to: &info) {
                $0.withMemoryRebound(to: integer_t.self, capacity: Int(count)) {
                    thread_info(port, thread_flavor_t(THREAD_EXTENDED_INFO), $0, &count)
                }
            }
            if result == KERN_SUCCESS {
                snapshot.basePriority = Int(info.pth_priority)
                snapshot.maxPriority = Int(info.pth_maxpriority)
                snapshot.runState = runState(info.pth_run_state)
            }
        }
        if let thread = MainThreadIdentity.pthread {
            var qos = QOS_CLASS_UNSPECIFIED
            var relative: Int32 = 0
            if pthread_get_qos_class_np(thread, &qos, &relative) == 0 {
                snapshot.qos = qosName(qos)
            }
        }
        return snapshot
    }

    static func readNapped() -> Bool? {
        var info = proc_bsdinfo()
        let size = Int32(MemoryLayout<proc_bsdinfo>.size)
        guard proc_pidinfo(getpid(), PROC_PIDTBSDINFO, 0, &info, size) == size else { return nil }
        return info.pbi_flags & UInt32(PROC_FLAG_SUPPRESSED) != 0
    }

    static func readRole() -> String? {
        var policy = task_category_policy_data_t()
        var count = mach_msg_type_number_t(
            MemoryLayout<task_category_policy_data_t>.size / MemoryLayout<integer_t>.size)
        var getDefault: boolean_t = 0
        let result = withUnsafeMutablePointer(to: &policy) {
            $0.withMemoryRebound(to: integer_t.self, capacity: Int(count)) {
                task_policy_get(mach_task_self_, task_policy_flavor_t(TASK_CATEGORY_POLICY), $0, &count, &getDefault)
            }
        }
        guard result == KERN_SUCCESS else { return nil }
        return roleName(policy.role.rawValue)
    }

    /// Our own words for `task_role_t`, so a log line never carries a raw enum.
    static func roleName(_ raw: Int32) -> String {
        switch raw {
        case TASK_FOREGROUND_APPLICATION.rawValue: return "foreground"
        case TASK_BACKGROUND_APPLICATION.rawValue: return "background"
        case TASK_DEFAULT_APPLICATION.rawValue: return "default"
        case TASK_NONUI_APPLICATION.rawValue: return "nonui"
        case TASK_DARWINBG_APPLICATION.rawValue: return "darwinbg"
        case TASK_THROTTLE_APPLICATION.rawValue: return "throttled"
        case TASK_UNSPECIFIED.rawValue: return "unspecified"
        default: return "other"
        }
    }

    static func runState(_ raw: Int32) -> RunState {
        switch raw {
        case TH_STATE_RUNNING: return .runnable
        case TH_STATE_WAITING, TH_STATE_UNINTERRUPTIBLE: return .waiting
        default: return .other
        }
    }

    static func qosName(_ qos: qos_class_t) -> String {
        switch qos {
        case QOS_CLASS_USER_INTERACTIVE: return "user-interactive"
        case QOS_CLASS_USER_INITIATED: return "user-initiated"
        case QOS_CLASS_DEFAULT: return "default"
        case QOS_CLASS_UTILITY: return "utility"
        case QOS_CLASS_BACKGROUND: return "background"
        default: return "unspecified"
        }
    }

    /// For a stall line: ` · nap no · main pri 46 max 63 qos user-interactive role background`.
    /// A part that could not be read is `?`.
    public var logFragment: String {
        let nap = napped.map { $0 ? "yes" : "no" } ?? "?"
        return " · nap \(nap) · main pri \(basePriority.map(String.init) ?? "?")"
            + " max \(maxPriority.map(String.init) ?? "?")"
            + " qos \(qos ?? "?") role \(role ?? "?")"
    }

    /// The enumerable telemetry value: `yes`, `no` or `unknown`.
    public var napAttribute: String { napped.map { $0 ? "yes" : "no" } ?? "unknown" }
}

/// What a hang looked like across its length: one reading when it passed 2 s and
/// one at every heartbeat (5 s) while it lasted, summed (#598).
///
/// One reading cannot tell "napped for the whole 391 s" from "napped when it
/// began, then the load came", and the end of a hang is the wrong moment to
/// ask: an unlock lifts the nap and uncovers the windows in the same tenth of
/// a second that frees the thread. Every reading here is taken while it is
/// stuck, and costs a few syscalls every 5 s only then.
public struct HangSchedulingTally: Sendable, Equatable {
    public private(set) var checks = 0
    public private(set) var napped = 0
    /// Checks where the nap flag could not be read.
    public private(set) var napUnknown = 0
    public private(set) var runnable = 0
    public private(set) var waiting = 0
    public private(set) var lowestPriority: Int?
    public private(set) var highestPriority: Int?
    /// The lowest ceiling seen: 4 means the thread was clamped at some point.
    public private(set) var lowestCeiling: Int?
    /// Roles seen, in order, each once.
    public private(set) var roles: [String] = []
    public private(set) var qos: String?
    /// Checks by what of Pacer was on screen.
    public private(set) var sawDashboard = 0
    public private(set) var sawMenubar = 0
    public private(set) var sawNothing = 0
    /// Checks before the app had reported what is on screen (a hang at launch).
    public private(set) var sawUnknown = 0
    public private(set) var locked = 0
    /// Checks where the window server did not say whether the screen was locked.
    public private(set) var lockUnknown = 0
    /// Checks where some data work held the activity that lifts App Nap
    /// (`DataPathActivity`): napped and held at once means it is not lifting.
    public private(set) var dataPathHeld = 0
    /// Checks where that activity was turned off.
    public private(set) var dataPathOff = 0
    /// The mirror at the first reading: what the main thread last wrote before
    /// it stuck. It cannot change while the thread is stuck, and by the time
    /// the hang's end is reported the freed thread may have rewritten it.
    public private(set) var presence: AppPresence?

    public init() {}

    public mutating func add(_ s: SchedulingSnapshot, presence: AppPresence, screenLocked: Bool?,
                             dataPathHeld held: Bool? = false) {
        checks += 1
        switch held {
        case true?: dataPathHeld += 1
        case false?: break
        case nil: dataPathOff += 1
        }
        switch s.napped {
        case true?: napped += 1
        case false?: break
        case nil: napUnknown += 1
        }
        switch s.runState {
        case .runnable?: runnable += 1
        case .waiting?: waiting += 1
        default: break
        }
        if let p = s.basePriority {
            lowestPriority = min(lowestPriority ?? p, p)
            highestPriority = max(highestPriority ?? p, p)
        }
        if let c = s.maxPriority { lowestCeiling = min(lowestCeiling ?? c, c) }
        if let r = s.role, !roles.contains(r) { roles.append(r) }
        if qos == nil { qos = s.qos }
        switch presence.visible(screenLocked: screenLocked) {
        case .dashboard?: sawDashboard += 1
        case .menubar?: sawMenubar += 1
        case .nothing?: sawNothing += 1
        case nil: sawUnknown += 1
        }
        switch screenLocked {
        case true?: locked += 1
        case false?: break
        case nil: lockUnknown += 1
        }
        if self.presence == nil { self.presence = presence }
    }

    /// `yes` when every check that could read it found the process napped,
    /// `partly` when some did, `no` when none did, `unknown` with no reading.
    public var napAttribute: String {
        let known = checks - napUnknown
        guard known > 0 else { return "unknown" }
        if napped == known { return "yes" }
        return napped > 0 ? "partly" : "no"
    }

    /// The most of Pacer that was on screen at any check: a hang someone could
    /// have seen part of counts as seen. Nil with no reading, or when no
    /// reading knew (a hang at launch, before the app reported anything).
    public var visible: AppPresence.Visible? {
        if sawDashboard > 0 { return .dashboard }
        if sawMenubar > 0 { return .menubar }
        return sawNothing > 0 ? .nothing : nil
    }

    /// For the hang lines:
    /// ` · nap 12/12 · main runnable 12/12 pri 4 max 4 qos user-interactive role background`
    /// ` · visible none 12/12 · screen locked 12/12 · data path held 0/12`
    /// ` · app regular inactive · dashboard occluded · menu closed`.
    /// A priority that moved reads `4–46`; a hang seen for part of its length
    /// reads `visible dashboard 2 none 10`.
    public var logFragment: String {
        guard checks > 0 else { return " · sched unread" }
        let nap = napUnknown == checks ? "?" : "\(napped)/\(checks - napUnknown)"
        let pri: String
        switch (lowestPriority, highestPriority) {
        case let (lo?, hi?) where lo != hi: pri = "\(lo)–\(hi)"
        case let (lo?, _): pri = String(lo)
        default: pri = "?"
        }
        var parts = " · nap \(nap) · main runnable \(runnable)/\(checks)"
        if waiting > 0 { parts += " waiting \(waiting)" }
        parts += " pri \(pri) max \(lowestCeiling.map(String.init) ?? "?") qos \(qos ?? "?")"
        parts += " role \(roles.isEmpty ? "?" : roles.joined(separator: ">"))"

        let seen = [("dashboard", sawDashboard), ("menubar", sawMenubar), ("none", sawNothing), ("?", sawUnknown)]
            .filter { $0.1 > 0 }
        if seen.count == 1 {
            parts += " · visible \(seen[0].0) \(seen[0].1)/\(checks)"
        } else {
            parts += " · visible " + seen.map { "\($0.0) \($0.1)" }.joined(separator: " ")
        }
        parts += lockUnknown == checks ? " · screen ?" : " · screen locked \(locked)/\(checks - lockUnknown)"
        parts += dataPathOff == checks ? " · data path off" : " · data path held \(dataPathHeld)/\(checks - dataPathOff)"
        if let presence { parts += presence.stateFragment }
        return parts
    }
}

/// What the person can see of Pacer, mirrored from the main thread for readers
/// on other threads: the hang reporter, which runs while the main thread is
/// stuck and cannot ask AppKit (#598). Written by the app on events (a window's
/// or the app's occlusion changing, activation, the menu opening), never
/// polled.
///
/// **`displays awake` is not "someone is looking".** The screen saver and the
/// lock screen cover every window while the displays stay lit, for as long as
/// the display-sleep timer takes. All 19 "awake" hangs of 10 s or more in the
/// owner's logs were in that state. Occlusion is the signal that knows: with
/// nothing of the app visible, macOS may nap it.
public struct AppPresence: Sendable, Equatable {
    public enum Dashboard: String, Sendable, Equatable {
        /// On screen and at least partly uncovered.
        case visible
        /// Open, but covered, minimized, on another Space, or behind the
        /// screen saver or lock screen.
        case occluded
        case closed
    }

    /// What of Pacer is on screen, as one word for telemetry.
    public enum Visible: String, Sendable, Equatable {
        /// The dashboard window, at least partly.
        case dashboard
        /// Only the menu bar item: the dashboard is closed or covered.
        case menubar
        /// Nothing: the screen is locked, the screen saver is up, or every
        /// display is asleep. Not named `none`, which an optional of this
        /// type would read as its own.
        case nothing = "none"
    }

    /// The activation policy: `regular`, `accessory` or `prohibited`.
    public var policy: String
    /// Pacer is the active (front) app.
    public var active: Bool
    public var dashboard: Dashboard
    /// `NSApp.occlusionState` has `.visible`: some window of the app, the
    /// status item included, is at least partly on screen.
    public var appVisible: Bool
    public var menuOpen: Bool
    /// The app has reported its state at least once. Before that (a launch
    /// stuck in a store migration) the mirror knows nothing, and "nothing on
    /// screen" would be a claim it cannot make.
    public var reported: Bool

    public init(policy: String = "unknown", active: Bool = false, dashboard: Dashboard = .closed,
                appVisible: Bool = false, menuOpen: Bool = false, reported: Bool = true) {
        self.policy = policy; self.active = active; self.dashboard = dashboard
        self.appVisible = appVisible; self.menuOpen = menuOpen; self.reported = reported
    }

    /// The mirror before the app's first report.
    public static let unreported = AppPresence(reported: false)

    public var visible: Visible {
        if dashboard == .visible { return .dashboard }
        return appVisible ? .menubar : .nothing
    }

    /// `visible`, corrected by the lock screen: behind it nothing is on screen,
    /// whatever the mirror last heard. The mirror is as of the last event the
    /// main thread handled, and a main thread already stuck when the screen
    /// locks never hears that its windows were covered. Nil when the app has
    /// reported nothing yet and the screen is not known to be locked.
    public func visible(screenLocked: Bool?) -> Visible? {
        if screenLocked == true { return .nothing }
        return reported ? visible : nil
    }

    private static let state = Mutex(AppPresence.unreported)
    public static var current: AppPresence { state.withLock { $0 } }
    public static func update(_ body: (inout AppPresence) -> Void) {
        state.withLock { body(&$0) }
    }

    /// ` · app regular inactive · dashboard occluded · menu closed`
    public var stateFragment: String {
        " · app \(policy) \(active ? "active" : "inactive") · dashboard \(dashboard.rawValue)"
            + " · menu \(menuOpen ? "open" : "closed")"
    }
}

/// Whether the screen is locked, asked of the window server at the moment of
/// the report, on whatever thread is reporting (#598).
///
/// It is here because `displays awake` was read as "someone is looking" and
/// was wrong 19 times out of 19: the lock screen and the screen saver cover
/// every window while the displays stay lit. `AppPresence` knows that only
/// through the main thread, which is the thread being reported on.
///
/// `CGSessionCopyCurrentDictionary` is public; the `CGSSessionScreenIsLocked`
/// key is not among its documented ones, though it has been set this way for
/// many releases and is widely relied on. It is in the dictionary only while
/// locked, so a system that stopped setting it would read `unlocked`, and a
/// screen saver that does not lock leaves it unset too: in both cases
/// `AppPresence.visible`, from the windows' own occlusion, is what says
/// nothing was on screen. (Read here only on an unlocked screen; seeing it
/// locked means locking someone's Mac.)
public enum ScreenLock {
    /// loginwindow's distributed notices as the screen locks and unlocks,
    /// which `ViewRefreshGate` holds what is drawn on (#616). Undocumented,
    /// like the session key below, and posted this way for as many releases.
    /// The gate holds only once `isLocked()` agrees with a lock notice, and
    /// asks it again at every refresh while it holds, so a notice that stops
    /// coming costs the hold, never a stale view in front of someone.
    public static let lockedNotice = Notification.Name("com.apple.screenIsLocked")
    public static let unlockedNotice = Notification.Name("com.apple.screenIsUnlocked")

    /// Nil when the window server gives no session (a login-window context).
    public static func isLocked() -> Bool? {
        guard let session = CGSessionCopyCurrentDictionary() as? [String: Any] else { return nil }
        return (session["CGSSessionScreenIsLocked"] as? Bool) ?? false
    }

    /// A reading started on its own thread, so asking the window server never
    /// holds the caller: a hang caused by a stuck window server must not hold
    /// back the report or the marker. `reader` is injected for the test.
    public final class PendingRead: Sendable {
        private let result = Mutex<Bool??>(nil)
        private let done = DispatchSemaphore(value: 0)

        public init(reader: @escaping @Sendable () -> Bool? = { ScreenLock.isLocked() }) {
            Thread.detachNewThread { [self] in
                let value = reader()
                result.withLock { $0 = .some(value) }
                done.signal()
            }
        }

        /// The reading, or nil if it is not in yet after `timeout` (or the
        /// window server gave no session): "unknown" either way.
        public func value(waitingUpTo timeout: TimeInterval) -> Bool? {
            if done.wait(timeout: .now() + timeout) == .success { done.signal() }
            let reading: Bool?? = result.withLock { $0 }
            return reading.flatMap { $0 }
        }

        /// The reader has answered.
        var isDone: Bool { result.withLock { $0 != nil } }

        /// At most one reading in flight. The hang reporter asks on every 5 s
        /// heartbeat; a stuck window server is the case these readings exist
        /// for, and a new thread per heartbeat would pile up blocked threads
        /// for as long as it stays stuck. A heartbeat therefore takes the read
        /// still waiting, and starts a new one only once that one has answered.
        private static let inFlight = Mutex<PendingRead?>(nil)

        /// A reading to collect later: the one still in flight, or a new one.
        public static func start(
            reader: @escaping @Sendable () -> Bool? = { ScreenLock.isLocked() }
        ) -> PendingRead {
            inFlight.withLock { current in
                if let running = current, !running.isDone { return running }
                let read = PendingRead(reader: reader)
                current = read
                return read
            }
        }
    }

    static func word(_ locked: Bool?) -> String {
        locked.map { $0 ? "locked" : "unlocked" } ?? "?"
    }
}

/// The scheduling part of a `[MainThread] stalled` line of 2 s or more and of the
/// `[Hang]` lines (#598). Pure, so the shape is tested.
public enum SchedulingLog {
    /// Stalls this long or longer carry the scheduling fragment.
    public static let stallThreshold: TimeInterval = 2

    /// For a stall line: one reading, taken on the main thread just after the
    /// stall. `dataPath` is `DataPathActivity.word`: held, idle or off.
    /// ` · nap no · main pri 46 max 63 qos user-interactive role background`
    /// ` · visible dashboard · screen unlocked · data path idle`
    /// ` · app regular inactive · dashboard visible · menu closed · thermal nominal`
    public static func stallFragment(_ snapshot: SchedulingSnapshot, presence: AppPresence,
                                     screenLocked: Bool?, dataPath: String,
                                     thermal: ProcessInfo.ThermalState) -> String {
        snapshot.logFragment
            + " · visible \(presence.visible(screenLocked: screenLocked)?.rawValue ?? "?")"
            + " · screen \(ScreenLock.word(screenLocked))"
            + " · data path \(dataPath)"
            + presence.stateFragment + " · thermal \(thermal.telemetryName)"
    }

    /// For a hang line, from the readings taken while it was stuck.
    public static func hangFragment(_ tally: HangSchedulingTally, thermal: ProcessInfo.ThermalState) -> String {
        tally.logFragment + " · thermal \(thermal.telemetryName)"
    }
}
