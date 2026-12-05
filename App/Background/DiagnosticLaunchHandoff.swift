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
    func launchNew(app: URL, _ request: LaunchHandoff.Request) async {
        let configuration = NSWorkspace.OpenConfiguration()
        configuration.createsNewApplicationInstance = true
        configuration.activates = request.activate
        configuration.addsToRecentItems = false
        if request.activate, let id = Bundle.main.bundleIdentifier {
            NSApp.yieldActivation(toApplicationWithBundleIdentifier: id)
        }
        do {
            let launched = request.urls.isEmpty
                ? try await NSWorkspace.shared.openApplication(at: app, configuration: configuration)
                : try await NSWorkspace.shared.open(request.urls, withApplicationAt: app, configuration: configuration)
            log("started Pacer (pid \(launched.processIdentifier))")
        } catch {
            log("could not start Pacer: \(error.localizedDescription)")
        }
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
