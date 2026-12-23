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
/// in the settings file holds here (`AppSettingsFollower`).
struct PrivacySwitches: View {
    static let whatIsSent = URL(string: "https://github.com/ericandrechek/Pacer#privacy")!

    @State private var read = Answer<SaidSettings>()
    @State private var edits = SettingEdits.ofTheApp()

    var body: some View {
        let settings = read.value
        VStack(alignment: .leading, spacing: 10) {
            Toggle("Crash reports and performance", isOn: switched(.telemetryCrashes, settings))
            Toggle("Usage data", isOn: switched(.telemetryUsage, settings))
            TroubleLine(text: edits.trouble(of: SettingName.telemetryCrashes.word, SettingName.telemetryUsage.word))
        }
        .disabled(settings == nil)
        .reads($read, on: [.settings], for: 0, atMostEvery: .seconds(2)) { daemon, _ in try await daemon.settings() }
    }

    /// What it shows: what was just turned here, or the engine's. One that nobody said is off, as
    /// the app sends nothing for it (`AppSettingsFollower.isOn`); before the engine was read, the
    /// copy that sends read.
    private func shown(_ name: SettingName, _ settings: SaidSettings?) -> JSON? {
        guard let settings else {
            let store = PacerSettings.store
            let copy = name == .telemetryCrashes ? PacerPreferences.telemetryCrashes(from: store)
                : PacerPreferences.telemetryUsage(from: store)
            return .bool(copy ?? false)
        }
        let said = settings[name]
        let value: JSON? = said?.saidAt == nil || said?.problem != nil ? .bool(false) : said?.value
        return edits.value(name, said: value, revision: settings.revision)
    }

    private func switched(_ name: SettingName, _ settings: SaidSettings?) -> Binding<Bool> {
        Binding(get: { shown(name, settings)?.bool == true }, set: { on in turn(name, on, settings) })
    }

    /// A change by the user ends the one-time migration hold. A switch turned off holds at once,
    /// before the engine has answered; one turned on waits for the engine's word.
    private func turn(_ name: SettingName, _ on: Bool, _ settings: SaidSettings?) {
        edits.turn(name, on, from: shown(name, settings))
        TelemetryConsent.userChangedToggle(store: PacerSettings.store)
        if !on {
            let store = PacerSettings.store
            let crashes = name != .telemetryCrashes && PacerPreferences.telemetryCrashes(from: store) == true
            let usage = name != .telemetryUsage && PacerPreferences.telemetryUsage(from: store) == true
            _ = TelemetryConsent.follow(crashes: crashes, usage: usage, store: store)
        }
        TelemetryController.shared.togglesWritten()
        AnalyticsController.shared.toggleWritten()
    }
}
