import PacerClient
import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// Combined rate-limit alerts card: the switch for every alert of this Mac, whether the thresholds
/// are judged on the daemon's estimates between two readings too, and for each limit the
/// percentages at which it is told of.
struct LimitAlertsCard: View {
    let alerts: AlertSettings?
    let edits: SettingEdits
    /// Nil until macOS was asked.
    let permission: NoticePermission?
    let ask: () -> Void

    var body: some View {
        let isOn = edits.isOn(.alertsOn, in: alerts?.settings)
        PacerCard("Rate-limit alerts", content: {
            VStack(alignment: .leading, spacing: 14) {
                Toggle("Enable notifications", isOn: Binding(get: { isOn }, set: { wanted in
                    if wanted { ask() }
                    edits.turn(.alertsOn, wanted, in: alerts?.settings)
                }))
                if isOn {
                    switch permission {
                    case .refused:
                        NeedsYouLine(text: "macOS does not let Pacer show them.", button: "Open System Settings") {
                            Notices.openSystemSettings()
                        }
                    case .notAsked: NeedsYouLine(text: "macOS has not asked you yet.", button: "Allow…", action: ask)
                    case .allowed, nil: EmptyView()
                    }
                }
                // 0.9's choice, in its words. Off where nothing was said: an estimate can be wrong.
                Picker("Alert from", selection: Binding(
                    get: { edits.isOn(.alertEstimates, in: alerts?.settings) },
                    set: { edits.turnField(.alertEstimates, $0, in: alerts?.settings) })) {
                    Text("Anthropic's readings").tag(false)
                    Text("Readings and live estimates").tag(true)
                }
                .disabled(!isOn)
                TroubleLine(text: edits.trouble(of: "alerts.on", "alert.estimates", "alert.limit"))
                ForEach(alerts?.limits ?? []) { limit in
                    Divider().opacity(0.4)
                    let said = edits.value(limit.name, said: limit.said, revision: alerts?.settings.revision)
                    LimitLevelsRow(limit: limit, levels: LimitLevels(said), enabled: isOn) { levels in
                        edits.set(limit.name, to: levels.json)
                    }
                }
            }
        }, footer: {
            VStack(alignment: .leading, spacing: 8) {
                Text("Pacer fires a banner each time usage crosses a threshold upward (e.g. 50%, 75%, 90% in one cycle). Each banner fires at most once per cycle. The switch is for every alert on this Mac.")
                Text("With live estimates, a banner can come up to one reading earlier and says it is an estimate. Reset banners always wait for a reading.")
                Text("Per-model windows (e.g. a weekly Fable cap) appear automatically when your account reports them, and start with no alert. A window that stops being reported keeps its alerts but pauses until it returns.")
                // Only with more than one account. These thresholds are watched on every account,
                // including the one you are not signed into, and there is nothing on screen that
                // would tell you.
                if alerts?.accounts.count ?? 0 > 1 {
                    Text("These thresholds apply to every account, including the one you're not signed into. Banners say which account they're about.")
                }
                HStack(spacing: 8) {
                    Text("Not seeing banners?")
                    Button("Open System Settings → Notifications") { Notices.openSystemSettings() }
                        .pacerDenseControl()
                }
                Text("Pacer's banner style is set there — choose **Banners** or **Alerts** rather than **None**.")
            }
        })
        .disabled(alerts == nil)
    }
}

/// One window's threshold list: small uppercase label on top with an "Add" button trailing,
/// followed by a slider for each.
private struct LimitLevelsRow: View {
    let limit: AlertSettings.Limit
    let levels: LimitLevels
    let enabled: Bool
    let change: (LimitLevels) -> Void

    var body: some View {
        // With its levels kept, which come back with it.
        let isOff = levels.isOff && !levels.at.isEmpty
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Eyebrow(text: limit.title)
                if let why = !limit.isPresent ? "paused — not in current usage" : isOff ? "off" : nil {
                    Text(why)
                        .font(.system(size: 10, weight: .semibold))
                        .foregroundStyle(.tertiary)
                }
                Spacer()
                Group {
                    if isOff {
                        Button("Turn on") { change(levels.turnedOn()) }
                    } else {
                        Button { change(levels.withOneMore()) } label: {
                            Label("Add threshold", systemImage: "plus.circle.fill")
                                .labelStyle(.titleAndIcon)
                        }
                    }
                }
                .pacerDenseControl()
                .disabled(!enabled)
            }
            if levels.at.isEmpty {
                Text(limit.isOfOneModel ? "No alert — Pacer won't notify for this window."
                     : "No thresholds — Pacer won't notify for this window.")
                    .font(.caption)
                    .foregroundStyle(.tertiary)
                    .padding(.vertical, 2)
            } else {
                ForEach(Array(levels.at.enumerated()), id: \.offset) { index, level in
                    LevelRow(level: level, enabled: enabled && limit.isPresent && !isOff) {
                        change(levels.with($0, at: index))
                    } remove: {
                        change(levels.without(index))
                    }
                }
            }
        }
    }
}

/// Slider fills the available width; the value is shown to the right alongside a delete button.
private struct LevelRow: View {
    let level: Int
    let enabled: Bool
    let move: (Int) -> Void
    let remove: () -> Void
    /// While it is pulled: one that passes another would else change places with it.
    @State private var pulled: Double?

    var body: some View {
        let shown = pulled ?? Double(level)
        HStack(spacing: 10) {
            Slider(value: Binding(get: { shown }, set: { pulled = $0.rounded() }), in: 1...99) { isPulling in
                guard !isPulling, let pulled else { return }
                if Int(pulled) != level { move(Int(pulled)) }
                self.pulled = nil
            }
            .pacerDenseControl()
            .disabled(!enabled)
            Text("\(Int(shown))%")
                .font(.callout)
                .fontWeight(.semibold)
                .fontDesign(.rounded)
                .monospacedDigit()
                .frame(width: 44, alignment: .trailing)
                .foregroundStyle(enabled ? .primary : .secondary)
            Button(role: .destructive, action: remove) {
                Image(systemName: "minus.circle.fill")
                    .foregroundStyle(.secondary)
            }
            .buttonStyle(.borderless)
            .help("Remove threshold")
        }
    }
}
