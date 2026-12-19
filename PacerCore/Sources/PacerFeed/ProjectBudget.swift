import PacerClient

/// What a project may cost, as the card of it is filled in.
public struct BudgetDraft: Equatable, Sendable {
    public var on: Bool
    /// Nil for no limit.
    public var dayUSD: Double?
    public var weekUSD: Double?

    public init(on: Bool = false, dayUSD: Double? = nil, weekUSD: Double? = nil) {
        self.on = on
        self.dayUSD = dayUSD
        self.weekUSD = weekUSD
    }

    public var hasLimit: Bool { dayUSD != nil || weekUSD != nil }

    public init(_ budget: Projects.Budget?) {
        self.init(on: budget?.on ?? false, dayUSD: budget?.dayUSD, weekUSD: budget?.weekUSD)
    }
}

public extension PacerClient {
    /// One without any limit is none, on or not.
    func setBudget(_ budget: BudgetDraft, of project: String) async throws {
        let name = SettingName.projectBudget(project)
        guard budget.hasLimit else {
            try await remove(name)
            return
        }
        try await change(name) {
            $0["on"] = .bool(budget.on)
            $0["day_usd"] = budget.dayUSD.map(JSON.number)
            $0["week_usd"] = budget.weekUSD.map(JSON.number)
        }
    }
}
