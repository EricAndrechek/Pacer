import AppKit
import PacerCore

/// The process side of `LaunchHandoff`: how a diagnostic run hands an open
/// that reached it on to the user's Pacer, and how the user's Pacer takes it.
///
/// The decisions (which events are the user's open, where it goes) are in
/// PacerCore and tested there; this file only makes the calls.
@MainActor
final class DiagnosticLaunchHandoff: LaunchHandoffWorkspace {

    /// The distributed notification the dashboard already takes requests on
    /// (`PacerAppDelegate.observeExternalWindowRequests`), with the object
    /// `handoffRequest` and a user info of `activateKey` and `urlsKey`.
    nonisolated static let requestName = Notification.Name("com.ericandrechek.pacer.dashboardWindow")
    nonisolated static let handoffRequest = "handoff"
    nonisolated static let activateKey = "activate"
    nonisolated static let urlsKey = "urls"

    /// For a diagnostic run, nil otherwise.
    static func makeCoordinator() -> LaunchHandoffCoordinator? {
        guard LaunchMode.isDiagnosticRun else { return nil }
        return LaunchHandoffCoordinator(
            workspace: DiagnosticLaunchHandoff(),
            runsBesideTheApp: LaunchMode.runBesideTheApp(LaunchMode.current))
    }

    /// The activation policy this run launched with, which it returns to
    /// after a hand-off: the same branches `applicationDidFinishLaunching`
    /// sets it in, plus the tooltip self-test's own `.accessory`. `.prohibited`
    /// for the live render, the headless screenshot run and the cold-start
    /// probe; `.regular` for the README run on CI (it activates itself to
    /// capture); `.accessory` for the tooltip self-test (it owns a status
    /// item) and the archive and account modes.
    static var launchPolicy: NSApplication.ActivationPolicy {
        if ScreenshotMode.isActive {
            if ScreenshotMode.activatesForCapture { return .regular }
            return MenuBarTooltipSelfTest.isActive ? .accessory : .prohibited
        }
        return ColdStartProbe.isActive ? .prohibited : .accessory
    }

    let ownPID = ProcessInfo.processInfo.processIdentifier
    let ownApp = Bundle.main.bundleURL

    private init() {
        // Launch Services lowers a `.prohibited` run to a UI element when it
        // routes an open to it, and the run may be in front then. Each time
        // it leaves the front, put the policy back: that is the moment the
        // app it handed to has taken the front (`restoreActivationPolicy`).
        NotificationCenter.default.addObserver(
            forName: NSApplication.didResignActiveNotification, object: nil, queue: nil
        ) { [weak self] _ in
            Task { @MainActor in self?.applyLaunchPolicy() }
        }
    }

    func recordedRealInstance() -> Int32? {
        guard let url = try? InstanceLock.defaultURL() else { return nil }
        return InstanceLock.recordedHolder(at: url)
    }

    func isRunningPacer(_ pid: Int32) -> Bool {
        guard let app = NSRunningApplication(processIdentifier: pid), !app.isTerminated else { return false }
        return app.bundleIdentifier == Bundle.main.bundleIdentifier
    }

    /// `/Applications/Pacer.app`, where `make install` and releases put it,
    /// when it is this bundle. `make render-live` and the probes run from
    /// there already; a build-folder run (`make screenshots`) hands on to it.
    func installedApp() -> URL? {
        let url = URL(fileURLWithPath: "/Applications/Pacer.app", isDirectory: true)
        guard let id = Bundle(url: url)?.bundleIdentifier, id == Bundle.main.bundleIdentifier else { return nil }
        return url
    }

    func frontmostIsSelf() -> Bool {
        NSWorkspace.shared.frontmostApplication?.processIdentifier == ownPID
    }

    /// Ask the running Pacer to show its dashboard. When the open asked for
    /// the front, Launch Services gave it to this process: pass it on (yield,
    /// then ask for the other's activation from this one). This process never
    /// calls `NSApp.activate()`, which would cancel the yield.
    func showRunning(pid: Int32, _ request: LaunchHandoff.Request) {
        guard let app = NSRunningApplication(processIdentifier: pid) else { return }
        if request.activate { NSApp.yieldActivation(to: app) }
        var info: [String: Any] = [Self.activateKey: request.activate]
        if !request.urls.isEmpty { info[Self.urlsKey] = request.urls.map(\.absoluteString) }
        // `deliverImmediately`: AppKit suspends distributed notifications to
        // an app that is not active, which the user's Pacer usually is not.
        DistributedNotificationCenter.default().postNotificationName(
            Self.requestName, object: Self.handoffRequest, userInfo: info, deliverImmediately: true)
        if request.activate { _ = app.activate(from: .current, options: []) }
    }

    /// A new instance, so Launch Services does not route the open back here.
    /// The new one passes the single-instance gate: a run beside the app
    /// never holds `InstanceLock`, and one that needs the app closed starts
    /// it only at exit, after giving the lock up (`DiagnosticInstanceGate`).
    ///
    /// Through `/usr/bin/open` with this run's environment minus every
    /// launch-mode variable, not `NSWorkspace`: Launch Services gives the app
    /// it launches its caller's environment, and `OpenConfiguration.environment`
    /// only adds to that. Started through `NSWorkspace`, the user's Pacer came
    /// up as another render (#570; `LaunchMode.environmentForRealLaunch`).
    func launchNew(app: URL, _ request: LaunchHandoff.Request) async {
        let command = LaunchHandoff.openCommand(app: app, request)
        let id = Bundle.main.bundleIdentifier
        let before = Set(id.map { NSRunningApplication.runningApplications(withBundleIdentifier: $0) }?
            .map(\.processIdentifier) ?? [])
        if request.activate, let id {
            NSApp.yieldActivation(toApplicationWithBundleIdentifier: id)
        }
        let process = Process()
        process.executableURL = URL(fileURLWithPath: command[0])
        process.arguments = Array(command.dropFirst())
        process.environment = LaunchMode.environmentForRealLaunch(from: ProcessInfo.processInfo.environment)
        process.standardInput = FileHandle.nullDevice
        process.standardOutput = FileHandle.nullDevice
        let errors = Pipe()
        process.standardError = errors
        // Read on the termination handler's thread, not the main actor.
        let ended: (status: Int32, said: String)? = await withCheckedContinuation { continuation in
            process.terminationHandler = { done in
                let said = String(decoding: errors.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
                continuation.resume(returning: (done.terminationStatus, said))
            }
            do {
                // `run()` closes this process's end of the pipe itself, so the
                // read sees end-of-file when `open` exits. Closing it again
                // here could close a descriptor some other thread just reused.
                try process.run()
            } catch {
                process.terminationHandler = nil
                continuation.resume(returning: nil)
            }
        }
        guard let ended else {
            log("could not start Pacer: /usr/bin/open did not run")
            return
        }
        guard ended.status == 0 else {
            let said = ended.said.trimmingCharacters(in: .whitespacesAndNewlines)
            log("could not start Pacer: open exited \(ended.status)" + (said.isEmpty ? "" : " (\(said))"))
            return
        }
        // For the log only: `open` does not say which process it started.
        let started = (id.map { NSRunningApplication.runningApplications(withBundleIdentifier: $0) } ?? [])
            .map(\.processIdentifier)
            .filter { $0 != ownPID && !before.contains($0) }
        log(started.isEmpty
            ? "started Pacer (without this run's launch-mode variables)"
            : "started Pacer (pid \(started.map(String.init).joined(separator: ", ")); without this run's launch-mode variables)")
    }

    /// Not while this process is active: changing the policy then can
    /// deactivate it before the app it handed to takes the front, and macOS
    /// would give the front to some other app. The resign observer above does
    /// it once that app has it.
    func restoreActivationPolicy() {
        guard !NSApp.isActive else { return }
        applyLaunchPolicy()
    }

    private func applyLaunchPolicy() {
        let policy = Self.launchPolicy
        guard NSApp.activationPolicy() != policy else { return }
        NSApp.setActivationPolicy(policy)
        log("activation policy back to \(Self.describe(policy)), as launched")
    }

    private static func describe(_ policy: NSApplication.ActivationPolicy) -> String {
        switch policy {
        case .regular: "regular"
        case .accessory: "accessory"
        case .prohibited: "prohibited"
        @unknown default: "\(policy.rawValue)"
        }
    }

    func schedule(after delay: Duration, _ work: @escaping @MainActor () -> Void) {
        Task { @MainActor in
            try? await Task.sleep(for: delay)
            work()
        }
    }

    func log(_ line: String) {
        Log.write("Handoff", line)
    }
}
