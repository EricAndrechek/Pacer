import PacerClient
import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// Alerts of somebody's own, for what has no switch.
struct CustomAlertsCard: View {
    let alerts: AlertSettings?
    let edits: SettingEdits

    @State private var measure = AlertRule.Measure.weekCost
    @State private var name = ""
    @State private var above = 100.0
    /// Nil is every account, which stays the default: a spend cap should not narrow itself the day
    /// a second login appears.
    @State private var account: String?
    /// Until an answer has them.
    @State private var added: [SettingName] = []

    private var accounts: [ScopeChoice] { alerts?.accounts ?? [] }

    private var rules: [AlertRule] {
        let said = alerts?.settings.named("alert.rule").map(\.name) ?? []
        return (said + added.filter { !said.contains($0) }).compactMap { name in
            AlertRule(name, edits.value(name, in: alerts?.settings))
        }
    }

    var body: some View {
        PacerCard("Custom alerts", content: {
            VStack(alignment: .leading, spacing: 12) {
                ForEach(rules) { rule in
                    RuleRow(rule: rule, account: accountName(rule.account)) { on in
                        edits.turn(rule.setting, on, in: alerts?.settings)
                    } remove: {
                        edits.set(rule.setting, to: nil)
                    }
                    Divider().opacity(0.3)
                }
                addRow
                TroubleLine(text: edits.trouble(of: "alert.rule"))
            }
        }, footer: {
            Text("Add rules for metrics not covered by the built-in toggles — weekly cost, daily tokens, etc. Each fires at most once per day per rule.")
        })
        .disabled(alerts == nil)
    }

    /// Nil on a single-account machine, or for a rule that watches every account: in both cases
    /// there is nothing worth saying.
    private func accountName(_ id: String?) -> String? {
        guard let id, accounts.count > 1 else { return nil }
        return accounts.first { $0.id == id }?.name
    }

    private var trimmed: String { name.trimmingCharacters(in: .whitespaces) }

    private var addRow: some View {
        HStack(spacing: 12) {
            TextField("Name", text: $name)
                .textFieldStyle(.roundedBorder)
                .frame(minWidth: 120)
            Picker("", selection: $measure) {
                ForEach(AlertRule.Measure.allCases) { Text($0.label).tag($0) }
            }
            .labelsHidden()
            .frame(width: 180)
            if accounts.count > 1 {
                Picker("", selection: $account) {
                    Text("All accounts").tag(String?.none)
                    ForEach(accounts) { Text($0.name).tag(String?.some($0.id)) }
                }
                .labelsHidden()
                .frame(width: 150)
            }
            thresholdField
            Spacer()
            Button("Add", action: add)
                .buttonStyle(.borderedProminent)
                .disabled(trimmed.isEmpty || above <= 0)
        }
    }

    private func add() {
        guard !trimmed.isEmpty, above > 0 else { return }
        let rule = AlertRule(name: trimmed, measure: measure, above: above, account: account)
        added.append(rule.setting)
        edits.set(rule.setting, to: rule.json)
        name = ""
        above = 100
    }

    private var thresholdField: some View {
        HStack(spacing: 2) {
            if measure.isMoney { Text("$").foregroundStyle(.secondary) }
            TextField("Threshold", value: $above, format: .number)
                .textFieldStyle(.roundedBorder)
                .multilineTextAlignment(.trailing)
                .frame(width: measure.isMoney ? 80 : 100)
        }
    }
}

private struct RuleRow: View {
    let rule: AlertRule
    let account: String?
    let turn: (Bool) -> Void
    let remove: () -> Void

    var body: some View {
        HStack(spacing: 12) {
            Toggle("", isOn: Binding(get: { rule.on }, set: { turn($0) }))
                .labelsHidden()
            VStack(alignment: .leading, spacing: 2) {
                Text(rule.name)
                    .font(.system(size: 13, weight: .medium))
                Text(subtitle)
                    .font(.system(size: 11))
                    .foregroundStyle(.secondary)
                    .monospacedDigit()
            }
            Spacer()
            Button(role: .destructive, action: remove) {
                Image(systemName: "minus.circle.fill")
                    .foregroundStyle(.secondary)
            }
            .buttonStyle(.borderless)
            .help("Remove rule")
        }
    }

    private var subtitle: String {
        let amount = rule.measure.isMoney ? pacerCost(rule.above) : pacerTokens(Int64(SafeInt.value(rule.above, orElse: .max)))
        return ["\(rule.measure.label) ≥ \(amount)", account].compactMap { $0 }.joined(separator: " · ")
    }
}
