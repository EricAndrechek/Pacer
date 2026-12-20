import PacerCore
import PacerFeed
import SwiftUI

/// The window "Set Up Pacer", for the first time only. It opens by itself until somebody has answered
/// it, and after "Not Now" from the banner of the dashboard. Closed without an answer, it is there
/// again at the next launch. Once it is done, Settings has a switch for each thing that it did.
struct SetupWindow: View {
    static let id = "setup"

    /// Whether this launch begins with it, and so without the dashboard.
    static let isAtLaunch = !LaunchMode.isDiagnosticRun && SetupState.now() == .due

    /// The window itself, while it is open and nobody has answered it yet.
    @MainActor static var unanswered: NSWindow? {
        guard isAtLaunch, SetupSession.shared.state == .due else { return nil }
        return NSApp.windows.first { $0.isVisible && $0.identifier?.rawValue.hasPrefix(id) == true }
    }

    @Environment(\.openWindow) private var openWindow
    @Environment(\.dismissWindow) private var dismissWindow

    var body: some View {
        let session = SetupSession.shared
        let run = session.run
        SetupView(
            screen: run?.screen(MacSetup.intake.progress) ?? SetupScreen(stage: .choosing, choices: .usual, found: .init()),
            isReady: run?.isReady ?? false, changes: run?.found.program.map(SetupChanges.init), actions: .init(
                choose: { run?.choose($0, $1) },
                press: { if let run { press($0, run) } },
                setUp: { session.setUp() },
                notNow: {
                    session.notNow()
                    leave()
                },
                openPacer: leave))
            .onAppear { session.begin() }
            // They come back from System Settings, or from macOS's question.
            .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
                Task { await run?.lookAgain() }
            }
    }

    private func leave() {
        openWindow(id: "main")
        dismissWindow(id: Self.id)
    }

    private func press(_ button: SetupScreen.Button, _ run: SetupRun) {
        switch button {
        case .openNoticeSettings: Notices.openSystemSettings()
        case .openLoginItems: BackgroundAgent.openLoginItems()
        case .tryAgain(let part): Task { await run.tryAgain(part) }
        // The view has them, as it shows them beside its button.
        case .showChanges: break
        }
    }
}

/// What the window shows, also while it is closed: what was begun goes on.
@MainActor
@Observable
final class SetupSession {
    static let shared = SetupSession()

    /// Nil until the window was open.
    private(set) var run: SetupRun?
    /// For whoever draws it. What is kept is read once, as only this changes it. Pictures are of a
    /// Pacer that is set up.
    private(set) var state = LaunchMode.isDiagnosticRun ? .done : SetupState.now()

    /// The window was opened. Things can have changed since it was open last.
    func begin() {
        MacSetup.intake.start()
        if case .working = run?.stage { return }
        let run = SetupRun(tools: MacSetup.tools, client: CoreFeed.shared.client)
        self.run = run
        Task { await run.look(first: await MacSetup.firstChoices()) }
    }

    func notNow() {
        if state == .due { say(.later) }
        MacSetup.intake.start()
    }

    private func say(_ state: SetupState) {
        state.keep()
        self.state = state
    }

    func setUp() {
        guard let run else { return }
        Log.write("Setup", "begins")
        Task {
            await run.setUp()
            say(.done)
            Log.write("Setup", "ended")
            // What an older Pacer kept, which waited for this.
            MacSetup.intake.start()
        }
    }
}
