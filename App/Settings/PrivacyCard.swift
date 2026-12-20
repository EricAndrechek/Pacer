import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// The two telemetry toggles (docs/telemetry-plan.md). Both default to on; they are read on every
/// send, so a change applies at once. "Crash reports and performance" is Sentry, "Usage data" is
/// PostHog (`TelemetryConsent`). They are the engine's too, which sends what it knows itself
/// (`EngineSwitches`). Terse by design: the README's privacy section lists exactly what is sent.
struct PrivacyCard: View {
    var body: some View {
        PacerCard("Sharing with Pacer") {
            VStack(alignment: .leading, spacing: 10) {
                PrivacySwitches()
                HStack {
                    Button(FeedbackCopy.menuItem) { FeedbackWindow.shared.show(from: .settings) }
                        .pacerDenseControl()
                    Spacer()
                    Link("What is sent", destination: PrivacySwitches.whatIsSent)
                        .font(.caption)
                }
            }
        }
    }
}

/// In Settings, and behind "Change" in the screen that sets Pacer up.
struct PrivacySwitches: View {
    static let whatIsSent = URL(string: "https://github.com/ericandrechek/Pacer#privacy")!

    @AppStorage(PacerSettings.Key.telemetryCrashReports, store: PacerSettings.store)
    private var crashReports: Bool = true
    @AppStorage(PacerSettings.Key.telemetryUsageData, store: PacerSettings.store)
    private var usageData: Bool = true

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Toggle("Crash reports and performance", isOn: userChange($crashReports))
                .onChange(of: crashReports) { _, isOn in
                    if isOn { CrashReportForwardingService.beginAnew() }
                }
            Toggle("Usage data", isOn: userChange($usageData))
            TroubleLine(text: EngineSwitches.shared.trouble.map { "Pacer's engine did not hear of it yet. \($0)" })
        }
    }

    /// A change by the user ends the one-time migration hold, so the toggles go through bindings
    /// that say so.
    private func userChange(_ binding: Binding<Bool>) -> Binding<Bool> {
        Binding(get: { binding.wrappedValue }, set: { on in
            binding.wrappedValue = on
            TelemetryConsent.userChangedToggle(store: PacerSettings.store)
            // Read back here, on main, from the store just written: sends on other threads then see
            // a toggle turned off at once, and the session and PostHog link follow without waiting
            // for the store's notification (#505).
            TelemetryConsent.noteToggleWritten(store: PacerSettings.store)
            TelemetryController.shared.togglesWritten()
            AnalyticsController.shared.toggleWritten()
            EngineSwitches.shared.bring()
        })
    }
}
