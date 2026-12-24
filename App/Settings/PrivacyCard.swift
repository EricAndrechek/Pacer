import PacerClient
import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// The two telemetry toggles (docs/telemetry-plan.md). Both default to on; they are read on every
/// send, so a change applies at once. "Crash reports and performance" is Sentry, "Usage data" is
/// PostHog (`TelemetryConsent`). They are the engine's settings, and it sends what it knows itself
/// by them too. Terse by design: the README's privacy section lists exactly what is sent.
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

/// In Settings, and behind "Change" in the screen that sets Pacer up. The switches are the engine's
/// settings `telemetry.crashes` and `telemetry.usage`, for every computer of the person's: what is
/// turned here holds for the engine too, and what is turned at a terminal (`pacer telemetry off`) or
/// in the settings file holds here (`AppSettingsFollower`, which turns them for this card too).
struct PrivacySwitches: View {
    static let whatIsSent = URL(string: "https://github.com/ericandrechek/Pacer#privacy")!

    @State private var read = Answer<SaidSettings>()
    private var follower: AppSettingsFollower { .shared }

    var body: some View {
        let settings = read.value
        VStack(alignment: .leading, spacing: 10) {
            toggle("Crash reports and performance", .telemetryCrashes, settings)
            toggle("Usage data", .telemetryUsage, settings)
            TroubleLine(text: follower.trouble)
        }
        .reads($read, on: [.settings], for: 0, atMostEvery: .seconds(2)) { daemon, _ in try await daemon.settings() }
    }

    /// Off can always be turned, also while the engine does not answer: it holds in the app at once.
    /// On waits for the engine, which has to say that it holds.
    private func toggle(_ title: String, _ name: SettingName, _ settings: SaidSettings?) -> some View {
        let isOn = follower.shows(name, in: settings)
        return Toggle(title, isOn: Binding(get: { isOn }, set: { turn(name, $0) }))
            .disabled(settings == nil && !isOn)
    }

    /// A change by the user ends the one-time migration hold.
    private func turn(_ name: SettingName, _ on: Bool) {
        TelemetryConsent.userChangedToggle(store: PacerSettings.store)
        follower.turn(name, on)
        TelemetryController.shared.togglesWritten()
        AnalyticsController.shared.toggleWritten()
    }
}
