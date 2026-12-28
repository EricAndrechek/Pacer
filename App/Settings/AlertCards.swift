import PacerClient
import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// Everything that Pacer can tell somebody of. What there is to say is a setting in the daemon,
/// which says it also while the app is closed; the app asks macOS whether it may.
struct AlertCards: View {
    /// Nil in it while nobody knows yet what the alerts can be about.
    @State private var read = Answer<AlertSettings?>()
    @State private var subjects = Answer<AlertSubjects>()
    @State private var edits = SettingEdits.ofTheApp()
    @State private var permission: NoticePermission?

    var body: some View {
        let alerts = read.value ?? nil
        VStack(alignment: .leading, spacing: PacerDesign.sectionSpacing) {
            LimitAlertsCard(alerts: alerts, edits: edits, permission: permission) {
                Task { permission = await Notices.ask() }
            }
            // Each says nothing while the switch above is off.
            VStack(alignment: .leading, spacing: PacerDesign.sectionSpacing) {
                DailyCostAlertCard(alerts: alerts, edits: edits)
                ResetAlertCard(alerts: alerts, edits: edits)
                LoginAlertCard(settings: alerts?.settings, edits: edits)
                CustomAlertsCard(alerts: alerts, edits: edits)
                DailySummaryCard(alerts: alerts, edits: edits)
            }
            .disabled(!edits.isOn(.alertsOn, in: alerts?.settings))
            NoticeTestCard()
        }
        // The settings when somebody changed one, and when the limits or accounts they are about
        // are others. They came with every reading before: 160 kB, 22 times a minute, each another
        // answer by its revision alone, so that all of these cards were drawn again each time.
        .reads($read, on: [.settings], for: subjects.value, atMostEvery: .seconds(2)) { daemon, subjects in
            guard let subjects else { return nil }
            return try await AlertSettings(daemon, about: subjects)
        }
        // Which limits and accounts there are: asked as they are read, and mostly what it was.
        .background {
            Color.clear.reads($subjects, on: [.limits, .accounts], for: 0, atMostEvery: .seconds(30)) { daemon, _ in
                try await AlertSubjects(daemon)
            }
        }
        .onReturn {
            guard !LaunchMode.isDiagnosticRun else { return }
            Task { permission = await Notices.permission() }
        }
    }
}

extension SettingEdits {
    static func ofTheApp() -> SettingEdits {
        SettingEdits(client: CoreFeed.shared.client) { name, on in
            guard let key = telemetryNames[name.word] else { return }
            Analytics.capture(.settingChanged(key: key, value: on ? "true" : "false"))
        }
    }

    /// As they were called when they were in the app's defaults, so that each series goes on.
    private static let telemetryNames = [
        "alerts.on": "notifications", "alert.day_cost": "notifications_daily_cost",
        "alert.reset": "notifications_reset", "alert.early_reset": "notifications_global_reset",
        "alert.day_summary": "notifications_daily_summary", "alert.login": "notifications_login",
        "api.port": "api_server",
        "online.limits": "online_limits", "online.keychain": "online_keychain", "online.prices": "online_prices",
        "online.desktop": "online_desktop",
    ]
}

// MARK: - Daily cost

private struct DailyCostAlertCard: View {
    let alerts: AlertSettings?
    let edits: SettingEdits

    var body: some View {
        let settings = alerts?.settings
        let isOn = edits.isOn(.alertDayCost, in: settings)
        // Always USD: what a request costs is in dollars, whatever the Mac's own currency is.
        let usd = Binding {
            edits.value(.alertDayCost, in: settings)?["usd"]?.number ?? 50
        } set: { amount in
            edits.change(.alertDayCost, in: settings) { $0["usd"] = .number(max(0.01, amount)) }
        }
        PacerCard("Daily cost alert") {
            VStack(alignment: .leading, spacing: 12) {
                Toggle("Notify when today's cost exceeds threshold", isOn: Binding(
                    get: { isOn }, set: { edits.turn(.alertDayCost, $0, in: settings) }))
                LabeledControlRow(label: "Cost threshold") {
                    HStack(spacing: 4) {
                        TextField("Amount", value: usd, format: .currency(code: "USD"))
                            .multilineTextAlignment(.trailing)
                            .frame(width: 110)
                        Stepper("", value: usd, in: 1...10_000, step: 5)
                            .labelsHidden()
                    }
                    .disabled(!isOn)
                }
                TroubleLine(text: edits.trouble(of: "alert.day_cost"))
            }
        }
        .disabled(settings == nil)
    }
}

// MARK: - Resets

private struct ResetAlertCard: View {
    let alerts: AlertSettings?
    let edits: SettingEdits

    var body: some View {
        let settings = alerts?.settings
        PacerCard("Reset notifications", content: {
            VStack(alignment: .leading, spacing: 12) {
                Toggle("Notify when a rate-limit window resets", isOn: Binding(
                    get: { edits.isOn(.alertReset, in: settings) }, set: { edits.turn(.alertReset, $0, in: settings) }))
                Toggle("Notify when Anthropic resets limits early", isOn: Binding(
                    get: { edits.isOn(.alertEarlyReset, in: settings) },
                    set: { edits.turn(.alertEarlyReset, $0, in: settings) }))
                TroubleLine(text: edits.trouble(of: "alert.reset", "alert.early_reset"))
            }
        }, footer: {
            Text("The first fires on a normal rollover — the 5-hour or 7-day window rolling over on schedule. The second fires when a limit is reset ahead of schedule, and says whether that seems to be Anthropic's doing or your own. Pacer waits for the drop to hold across a few minutes of polling, so a transient blip won't trigger it.")
        })
        .disabled(settings == nil)
    }
}

// MARK: - Logins

/// A login lasts about a month and only signing in again renews it, so the daemon tells of every
/// account's, also of those not in use. Settings shows it beside the other notices.
struct LoginAlertCard: View {
    let settings: SaidSettings?
    let edits: SettingEdits

    var body: some View {
        // An engine that has no such notices lists no such setting: then there is nothing to turn.
        if settings == nil || settings?[.alertLogin] != nil {
            PacerCard("Login notifications", content: {
                VStack(alignment: .leading, spacing: 12) {
                    Toggle("Login ending or signed out", isOn: Binding(
                        get: { edits.isOn(.alertLogin, in: settings) }, set: { edits.turn(.alertLogin, $0, in: settings) }))
                    TroubleLine(text: edits.trouble(of: "alert.login"))
                }
            }, footer: {
                Text("For every account, the ones not in use too: three days and a day before its login ends, and when it is signed out.")
            })
            .disabled(settings == nil)
        }
    }
}

// MARK: - Daily summary

private struct DailySummaryCard: View {
    let alerts: AlertSettings?
    let edits: SettingEdits

    var body: some View {
        let settings = alerts?.settings
        let isOn = edits.isOn(.alertDaySummary, in: settings)
        let hour = Binding {
            edits.value(.alertDaySummary, in: settings)?["hour"]?.number.map { Int($0) } ?? 21
        } set: { hour in
            edits.change(.alertDaySummary, in: settings) { $0["hour"] = .number(Double(hour)) }
        }
        PacerCard("Daily summary", content: {
            VStack(alignment: .leading, spacing: 12) {
                Toggle("Send a daily summary banner", isOn: Binding(
                    get: { isOn }, set: { edits.turn(.alertDaySummary, $0, in: settings) }))
                LabeledControlRow(label: "Send at") {
                    Picker("Send at", selection: hour) {
                        ForEach(0..<24, id: \.self) { h in
                            Text(pacerHourLabel(h)).tag(h)
                        }
                    }
                    .labelsHidden()
                    .frame(width: 130)
                    .disabled(!isOn)
                }
                TroubleLine(text: edits.trouble(of: "alert.day_summary"))
            }
        }, footer: {
            Text("Quiet, informational banner showing today's spend and top model. Fires once per day after the chosen time, only if you've used Claude Code that day.")
        })
        .disabled(settings == nil)
    }
}

// MARK: - Test

/// Shows whether macOS puts Pacer's notices where somebody sees them.
private struct NoticeTestCard: View {
    private enum Outcome { case sending, sent, refused, failed(String) }
    @State private var outcome: Outcome?

    var body: some View {
        PacerCard("Notification test") {
            HStack {
                Button("Send test notification") {
                    outcome = .sending
                    Task {
                        do {
                            outcome = try await Notices.sendTest() ? .sent : .refused
                        } catch {
                            outcome = .failed(error.localizedDescription)
                        }
                    }
                }
                .disabled(isSending)
                if let label {
                    Text(label.text)
                        .font(.caption)
                        .foregroundStyle(label.color)
                }
                Spacer()
            }
        }
    }

    private var isSending: Bool { if case .sending = outcome { true } else { false } }

    private var label: (text: String, color: Color)? {
        switch outcome {
        case nil: nil
        case .sending: ("sending…", .secondary)
        case .sent: ("sent", .green)
        case .refused: ("system denied; check System Settings → Notifications → Pacer", .orange)
        case .failed(let why): ("failed: \(why)", .orange)
        }
    }
}
