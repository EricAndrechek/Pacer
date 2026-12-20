import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// What runs when somebody logs in: the window's app, and the engine that counts.
struct StartupCard: View {
    @Environment(\.openWindow) private var openWindow
    @State private var loginItem = LoginItemController.Status.unknown
    @State private var engine: BackgroundAgent.Status?
    @State private var countsInBackground = PacerPreferences.keepCounting()
    @State private var isBusy = false
    @State private var trouble: String?

    var body: some View {
        let line = BackgroundLine(engine, wanted: countsInBackground)
        PacerCard("Startup", content: {
            VStack(alignment: .leading, spacing: 10) {
                // `{ keepCounting($0) }` and not `keepCounting`, which the compiler of Xcode 26 crashes on.
                Toggle("Keep counting in the background",
                       isOn: Binding(get: { countsInBackground }, set: { keepCounting($0) }))
                    .disabled(isBusy)
                if let line {
                    NeedsYouLine(text: line.text, button: line.isInLoginItems ? "Open System Settings" : nil) {
                        BackgroundAgent.openLoginItems()
                    }
                }
                // On for `.requiresApproval` too: that is registered and waiting on the user, which
                // the warning below says. Reading it as off hid the choice.
                Toggle("Open Pacer at login", isOn: Binding(
                    get: { LoginItemController.isOn(loginItem) }, set: { openAtLogin($0) }))
                if loginItem == .requiresApproval {
                    NeedsYouLine(text: "Approval required.", button: "Open System Settings") {
                        LoginItemController.openSystemSettingsApproval()
                    }
                }
                TroubleLine(text: trouble)
                HStack {
                    Spacer(minLength: 8)
                    Button(SetupSession.shared.state == .done ? "Set Up Pacer Again…" : "Set Up Pacer…") { openWindow(id: SetupWindow.id) }
                        .pacerDenseControl()
                }
            }
        }, footer: {
            Text("Pacer's engine reads what Claude Code writes, and your limits. In the background it starts when you log in and counts while Pacer is closed. Otherwise it counts while Pacer is open, and catches up on what was used in between. At login Pacer opens without a window.")
        })
        // Both can be turned off in System Settings too, so they are looked at again on the way back.
        .onReturn(look)
    }

    /// Off the main thread: both ask another process, which can take seconds (Sentry PACER-N).
    private func look() {
        guard !LaunchMode.isDiagnosticRun else { return }
        Task {
            loginItem = await LoginItemController.statusOffMain()
            engine = await Engine.agent.status()
            countsInBackground = PacerPreferences.keepCounting()
        }
    }

    private func keepCounting(_ on: Bool) {
        countsInBackground = on
        isBusy = true
        PacerPreferences.store.set(on, forKey: PacerPreferenceKeys.keepCounting)
        Task {
            engine = await Engine.keepCounting()
            isBusy = false
        }
    }

    private func openAtLogin(_ on: Bool) {
        trouble = nil
        Task {
            do {
                // Records the choice, which launch re-applies if macOS drops the registration
                // (`LoginItemController.reconcileAtLaunch`).
                try await LoginItemController.setEnabled(on)
                // Not a defaults key, so the settings watch cannot see it.
                Analytics.capture(.settingChanged(key: "open_at_login", value: on ? "true" : "false"))
            } catch {
                trouble = "Could not \(on ? "register" : "unregister"): \(error.localizedDescription)"
            }
            loginItem = await LoginItemController.statusOffMain()
        }
    }
}
