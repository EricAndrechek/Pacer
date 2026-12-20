import PacerClient
import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// What a project may cost in a day and in a week, and how much of it is used. There is no button
/// to save: the switch saves, and so does a limit when its field is left or Return is pressed.
/// With no limit at all there is no budget, whatever the switch says.
struct ProjectBudgetCard: View {
    let project: Projects.Project

    @State private var on = false
    @State private var day = ""
    @State private var week = ""
    @State private var trouble: String?
    @FocusState private var field: Field?

    private enum Field { case day, week }

    var body: some View {
        let budget = project.budget
        let trouble = trouble
        PacerCard("Budget", content: {
            VStack(alignment: .leading, spacing: 14) {
                Toggle("Enable budget for this project", isOn: Binding(get: { on }, set: { wanted in
                    on = wanted
                    save()
                    Analytics.capture(.controlChanged(card: "project_budget", control: "enabled",
                                                      value: wanted ? "true" : "false"))
                }))
                HStack(spacing: 16) {
                    limit("Daily limit", $day, .day)
                    limit("Weekly limit", $week, .week)
                }
                .disabled(!on)
                .opacity(on ? 1 : 0.5)
                if let budget, budget.on {
                    if let limit = budget.dayUSD { BudgetBar(label: "Today", used: budget.usedTodayUSD, limit: limit) }
                    if let limit = budget.weekUSD { BudgetBar(label: "Last 7 days", used: budget.usedInWeekUSD, limit: limit) }
                }
                if let trouble {
                    Text(trouble).font(.caption).foregroundStyle(.red)
                }
            }
        }, footer: {
            Text("Set a daily or weekly cap to trigger a Pacer notification when this project's cost exceeds the limit. Master notifications must also be enabled in Settings.")
        })
        .onChange(of: BudgetDraft(budget), initial: true) { _, saved in fill(saved) }
        .onChange(of: field) { save() }
    }

    private func limit(_ label: String, _ text: Binding<String>, _ which: Field) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(label.uppercased())
                .font(.system(size: 10, weight: .semibold, design: .rounded))
                .foregroundStyle(.secondary)
                .tracking(0.5)
            HStack(spacing: 4) {
                Text("$")
                    .foregroundStyle(.secondary)
                TextField("0", text: text)
                    .textFieldStyle(.roundedBorder)
                    .multilineTextAlignment(.trailing)
                    .monospacedDigit()
                    .frame(width: 80)
                    .focused($field, equals: which)
                    .onSubmit { save() }
            }
        }
    }

    /// What the daemon holds, but for a field that somebody is typing in.
    private func fill(_ saved: BudgetDraft) {
        func text(_ usd: Double?) -> String { usd.map { String(format: "%.2f", $0) } ?? "" }
        // Without a limit nothing is saved, and the switch may wait for one that is about to come.
        if saved.hasLimit { on = saved.on }
        if field != .day { day = text(saved.dayUSD) }
        if field != .week { week = text(saved.weekUSD) }
    }

    private func save() {
        func usd(_ text: String) -> Double? {
            // In cents, as it is shown again.
            Double(text.trimmingCharacters(in: .whitespaces)).map { ($0 * 100).rounded() / 100 }
                .flatMap { $0 > 0 && $0.isFinite ? $0 : nil }
        }
        let draft = BudgetDraft(on: on, dayUSD: usd(day), weekUSD: usd(week))
        // Switched on, and the limit comes next: there is nothing to save yet.
        guard draft != BudgetDraft(project.budget), draft.hasLimit || project.budget != nil else { return }
        Task {
            trouble = await CoreFeed.shared.client.trying { [id = project.id] in try await $0.setBudget(draft, of: id) }
            if trouble != nil { fill(BudgetDraft(project.budget)) }
        }
    }
}

private struct BudgetBar: View {
    let label: String
    let used: Double
    let limit: Double

    var body: some View {
        let share = limit > 0 ? used / limit : 0
        let tint: Color = share >= 1 ? .red : share >= 0.8 ? .orange : .green
        VStack(alignment: .leading, spacing: 4) {
            HStack {
                Text(label)
                    .font(.system(size: 11, weight: .medium))
                    .foregroundStyle(.secondary)
                Spacer()
                Text("\(pacerCost(used)) / \(pacerCost(limit))")
                    .font(.system(size: 11))
                    .foregroundStyle(.secondary)
                    .monospacedDigit()
                    .help("\(pacerCostExact(used)) of \(pacerCostExact(limit))")
                Text("\(SafeInt.value(share * 100, rounding: .toNearestOrAwayFromZero))%")
                    .font(.system(size: 11, weight: .semibold, design: .rounded))
                    .foregroundStyle(tint)
                    .monospacedDigit()
                    .frame(width: 44, alignment: .trailing)
            }
            GeometryReader { space in
                ZStack(alignment: .leading) {
                    RoundedRectangle(cornerRadius: 2)
                        .fill(Color.primary.opacity(0.08))
                        .frame(height: 4)
                    RoundedRectangle(cornerRadius: 2)
                        .fill(tint)
                        .frame(width: space.size.width * min(1, max(0, share)), height: 4)
                }
            }
            .frame(height: 4)
        }
    }
}
