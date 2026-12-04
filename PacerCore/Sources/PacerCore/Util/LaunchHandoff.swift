import Foundation

/// What a diagnostic run does with an open that Launch Services delivered to
/// it instead of to the user's own Pacer.
///
/// **Why it happens.** A diagnostic run (`LaunchMode`) is a process of the
/// same bundle, and Launch Services routes an open of the bundle to a running
/// process of it. On 2026-12-04 the owner quit Pacer during a `make
/// render-live` and opened it from Raycast, then from the Dock: both opens
/// went to the render (it was the only process of the bundle left, and Launch
/// Services moved it from background-only to UI element and put it in
/// front), which has no window, so nothing appeared for a minute, until the
/// render's script reopened Pacer on its way out. Anything else that opens the
/// bundle while a diagnostic runs (`make install`'s reopen, Sparkle's
/// relaunch, a widget tap) went the same way.
///
/// **What it does instead.** A reopen (the Dock, Raycast, Spotlight, Finder,
/// `open`), a `pacer://` URL or an activation reaching a diagnostic run is
/// handed on: to the user's Pacer if it is running (told to show its
/// dashboard, and brought forward if the open asked for that), otherwise to a
/// new instance of the installed app. The diagnostic itself never shows a
/// window and never takes focus. A mode that needs the app down (the archive
/// modes, account assignment: `LaunchMode.runsBesideTheApp`) holds the
/// request until its work is done and starts the app on its way out.
///
/// It brings an app forward only for an open that asked for that: a Dock or
/// Raycast click activates the process it lands on, `open -g` does not
/// (`Request.activate`). AGENTS.md, "Never take over the machine": this is the
/// user's own click, passed to the process they meant.
public enum LaunchHandoff {

    public enum Trigger: Equatable, Sendable {
        /// `kAEReopenApplication`: Launch Services' "open this app" for an
        /// app that is running.
        case reopen
        /// URLs opened with the app (a widget tap, `pacer://…`).
        case open([URL])
        /// The process became active.
        case activated
    }

    /// One user action, which arrives as several events (a Dock click is a
    /// reopen and an activation, in either order).
    public struct Request: Equatable, Sendable {
        public var urls: [URL]
        /// Bring the app forward: the open came with an activation.
        public var activate: Bool

        public init(urls: [URL] = [], activate: Bool) {
            self.urls = urls
            self.activate = activate
        }
    }

    public enum Action: Equatable, Sendable {
        /// The user's Pacer is running: ask it to show its dashboard.
        case showRunning(pid: Int32, Request)
        /// None is: start a new instance of `app`.
        case launchNew(app: URL, Request)
        /// None is, and this run needs it down: start it when the run ends.
        case launchAtExit(app: URL, Request)
    }

    /// What to do with a request, given the user's Pacer if one runs.
    public static func action(for request: Request, realInstance: Int32?, app: URL,
                              runsBesideTheApp: Bool) -> Action {
        if let realInstance { return .showRunning(pid: realInstance, request) }
        return runsBesideTheApp ? .launchNew(app: app, request) : .launchAtExit(app: app, request)
    }

    /// The user's Pacer: the pid the instance lock's holder recorded, if that
    /// process is still a running Pacer and is not this one. The lock itself
    /// is never tried from here: a diagnostic that took it, even for an
    /// instant, could make a real launch at that instant exit.
    public static func realInstance(recorded: Int32?, own: Int32,
                                    isRunningPacer: (Int32) -> Bool) -> Int32? {
        guard let recorded, recorded != own, isRunningPacer(recorded) else { return nil }
        return recorded
    }

    /// The app a new instance is started from: the installed one when there
    /// is one, not necessarily this process's bundle. A diagnostic can run
    /// from a build folder (`make screenshots`), and starting that build as
    /// the user's Pacer would open, and maybe migrate, their store with code
    /// they never installed.
    public static func appToLaunch(own: URL, installed: URL?) -> URL {
        installed ?? own
    }
}

/// Gathers the events of one user action into one request.
///
/// Each event starts or joins a batch; the batch is closed a moment later
/// (`collectFor`) and handed on once. After that, events are dropped for a
/// short while (`coolDown`): the app just started or asked takes a moment to
/// come up, and a second click in that moment, or the app's own reopen
/// reaching this process again, must not start a second one.
public struct LaunchHandoffBatch: Sendable {

    public enum Outcome: Equatable, Sendable {
        /// The first event of a new batch: close it after `collectFor`.
        case startBatch
        /// Joined the open batch.
        case joinedBatch
        case ignored(IgnoreReason)
    }

    public enum IgnoreReason: Equatable, Sendable {
        /// An activation alone, in a mode that can be activated by something
        /// other than an open (see `activationsComeFromUser`).
        case activationNotFromUser
        /// Within `coolDown` of the last hand-off.
        case coolingDown
    }

    public static let collectFor: Duration = .milliseconds(250)
    public static let coolDown: TimeInterval = 2

    /// An activation on its own is a user's open only in a process that
    /// cannot activate itself: a `.prohibited` one, which only Launch
    /// Services, routing an open, makes active. A `.accessory` diagnostic can
    /// be activated at launch, and the README run on CI activates itself.
    public let activationsComeFromUser: Bool

    private var open: Pending?
    private var lastHandOff: Date?

    private struct Pending {
        var urls: [URL] = []
        var sawActivation = false
    }

    public init(activationsComeFromUser: Bool) {
        self.activationsComeFromUser = activationsComeFromUser
    }

    public var isOpen: Bool { open != nil }

    public mutating func note(_ trigger: LaunchHandoff.Trigger, at now: Date) -> Outcome {
        if open == nil {
            if let lastHandOff, now.timeIntervalSince(lastHandOff) < Self.coolDown {
                return .ignored(.coolingDown)
            }
            if trigger == .activated, !activationsComeFromUser {
                return .ignored(.activationNotFromUser)
            }
        }
        let started = open == nil
        var batch = open ?? Pending()
        switch trigger {
        case .reopen: break
        case .open(let urls): batch.urls.append(contentsOf: urls)
        case .activated: batch.sawActivation = true
        }
        open = batch
        return started ? .startBatch : .joinedBatch
    }

    /// Close the open batch. `frontmostIsSelf`: Launch Services has put this
    /// process in front, which it does for an open that asked to activate,
    /// whether or not AppKit has told this process yet.
    public mutating func close(at now: Date, frontmostIsSelf: Bool) -> LaunchHandoff.Request? {
        guard let batch = open else { return nil }
        open = nil
        lastHandOff = now
        return LaunchHandoff.Request(urls: batch.urls, activate: batch.sawActivation || frontmostIsSelf)
    }
}

/// The process-level calls a hand-off makes; the app implements them with
/// `NSWorkspace` and `NSRunningApplication`, tests with a recorder.
@MainActor
public protocol LaunchHandoffWorkspace: AnyObject {
    var ownPID: Int32 { get }
    var ownApp: URL { get }
    /// The pid the instance lock's holder recorded (`InstanceLock`).
    func recordedRealInstance() -> Int32?
    /// A running, not terminated process of this bundle.
    func isRunningPacer(_ pid: Int32) -> Bool
    /// The installed app (`/Applications/Pacer.app`), if it is this bundle.
    func installedApp() -> URL?
    /// Launch Services has this process in front.
    func frontmostIsSelf() -> Bool
    func showRunning(pid: Int32, _ request: LaunchHandoff.Request)
    /// Start a new instance (never Launch Services' "the running one", which
    /// would be this process again). Returns once Launch Services answers.
    func launchNew(app: URL, _ request: LaunchHandoff.Request) async
    func schedule(after delay: Duration, _ work: @escaping @MainActor () -> Void)
    func log(_ line: String)
}

/// Runs the hand-off in a diagnostic process: batches the events
/// (`LaunchHandoffBatch`), decides (`LaunchHandoff.action`), and acts.
@MainActor
public final class LaunchHandoffCoordinator {

    private let workspace: LaunchHandoffWorkspace
    private let runsBesideTheApp: Bool
    private let now: () -> Date
    private var batch: LaunchHandoffBatch
    /// A request held for the end of a run that needs the app down.
    public private(set) var heldForExit: (app: URL, request: LaunchHandoff.Request)?
    /// Scheduled flushes, which `finishBeforeExit` waits for: a launch still
    /// on its way to Launch Services when the process exits can be lost.
    private var inFlight: [Task<Void, Never>] = []

    public init(workspace: LaunchHandoffWorkspace, activationsComeFromUser: Bool,
                runsBesideTheApp: Bool, now: @escaping () -> Date = Date.init) {
        self.workspace = workspace
        self.runsBesideTheApp = runsBesideTheApp
        self.now = now
        self.batch = LaunchHandoffBatch(activationsComeFromUser: activationsComeFromUser)
    }

    /// An event the delegate received. Never acts at once: see the batch.
    public func handle(_ trigger: LaunchHandoff.Trigger) {
        switch batch.note(trigger, at: now()) {
        case .startBatch:
            workspace.log("\(Self.describe(trigger)) reached this diagnostic run; handing it on")
            workspace.schedule(after: LaunchHandoffBatch.collectFor) { [weak self] in
                guard let self else { return }
                inFlight.append(Task { await self.flush() })
            }
        case .joinedBatch:
            break
        case .ignored(.coolingDown):
            workspace.log("\(Self.describe(trigger)) reached this diagnostic run just after a hand-off; ignored")
        case .ignored(.activationNotFromUser):
            break
        }
    }

    /// Close the batch and act on it. Returns what it did, for tests.
    @discardableResult
    public func flush() async -> LaunchHandoff.Action? {
        guard let request = batch.close(at: now(), frontmostIsSelf: workspace.frontmostIsSelf()) else { return nil }
        let real = LaunchHandoff.realInstance(recorded: workspace.recordedRealInstance(),
                                              own: workspace.ownPID,
                                              isRunningPacer: workspace.isRunningPacer)
        let app = LaunchHandoff.appToLaunch(own: workspace.ownApp, installed: workspace.installedApp())
        let action = LaunchHandoff.action(for: request, realInstance: real, app: app,
                                          runsBesideTheApp: runsBesideTheApp)
        switch action {
        case .showRunning(let pid, let request):
            workspace.log("asking the running Pacer (pid \(pid)) to show its dashboard"
                          + (request.activate ? "" : " (in the background)"))
            workspace.showRunning(pid: pid, request)
        case .launchNew(let app, let request):
            workspace.log("no Pacer running; starting one" + (request.activate ? "" : " in the background"))
            await workspace.launchNew(app: app, request)
        case .launchAtExit(let app, let request):
            workspace.log("no Pacer running; starting it when this run ends (it needs Pacer closed)")
            var held = heldForExit?.request ?? LaunchHandoff.Request(activate: false)
            held.urls.append(contentsOf: request.urls)
            held.activate = held.activate || request.activate
            heldForExit = (app, held)
        }
        return action
    }

    /// Before the run exits: act on a batch still collecting, wait for a
    /// hand-off under way, then start the app a held request asked for,
    /// unless the user's Pacer is running by now.
    public func finishBeforeExit() async {
        await flush()
        while !inFlight.isEmpty {
            await inFlight.removeFirst().value
        }
        guard let held = heldForExit else { return }
        heldForExit = nil
        if let pid = LaunchHandoff.realInstance(recorded: workspace.recordedRealInstance(),
                                                own: workspace.ownPID,
                                                isRunningPacer: workspace.isRunningPacer) {
            workspace.showRunning(pid: pid, held.request)
            return
        }
        workspace.log("run finished; starting the Pacer asked for during it")
        await workspace.launchNew(app: held.app, held.request)
    }

    private static func describe(_ trigger: LaunchHandoff.Trigger) -> String {
        switch trigger {
        case .reopen: "an open of Pacer"
        case .open(let urls): "a URL open (\(urls.count))"
        case .activated: "an activation"
        }
    }
}
