import Foundation
import PacerClient
import PacerCore
import PacerUI

/// The detail of one project: what it used in the range of the page it was opened from.
public struct ProjectNumbers: Equatable, Sendable {
    public struct Question: Hashable, Sendable {
        public var id: String
        /// Nil for all of them together.
        public var account: String?
        public var range: TimeRange

        public init(id: String, account: String?, range: TimeRange) {
            self.id = id
            self.account = account
            self.range = range
        }
    }

    /// What people call it and set for it. Nil for one that the daemon does not know any more.
    public let project: Projects.Project?
    public let summary: PacerSummaryModel
    /// The days that had any use, each with its models.
    public let days: [PacerChartBucket]
    public let models: [ModelUsageRow]
    /// Where in the project agents ran.
    public let folders: [PathUsageRow]
    public let sessions: [PacerSessionsTable.Row]

    public init(_ daemon: PacerClient, _ question: Question) async throws {
        let now = PacerClock.now
        var only: [UsageQuestion.Part: [String]] = [.project: [question.id]]
        if let account = question.account { only[.account] = [account] }
        let since = question.range.since(now: now).map { DayKey.of($0) }
        func used(_ grain: UsageQuestion.Grain = .all, by part: UsageQuestion.Part) async throws -> Usage {
            try await daemon.usage(UsageQuestion(from: since.map { .day($0) }, grain: grain, by: [part], only: only))
        }
        project = try await daemon.projects().projects.first { $0.id == question.id }
        days = try await used(.day, by: .model).dayBuckets
        models = try await used(by: .model).modelRows
        folders = try await used(by: .subfolder).subfolderRows
        sessions = try await used(by: .session).sessionRows
        summary = Self.summary(days: days, models: models.count, sessions: sessions.count,
                               since: since, now: now)
    }

    /// The first card: what the range cost, two counts and a mean, and its days as a strip. All
    /// time begins with the first day of use.
    static func summary(days: [PacerChartBucket], models: Int, sessions: Int,
                        since: String?, now: Date) -> PacerSummaryModel {
        let whole = days.reduce(into: CostBreakdown.zero) { $0 += $1.breakdown }
        let each = days.isEmpty ? nil : whole.total / Double(days.count)
        let stats = [
            PacerSummaryFact("sessions", "\(sessions)"),
            PacerSummaryFact("models", "\(models)"),
            PacerSummaryFact("per active day", each.map { pacerCost($0) } ?? "–",
                             help: each.map { pacerCostExact($0) }),
        ]
        let today = DayKey.of(now)
        guard let start = since ?? days.first?.id else {
            return PacerSummaryModel(breakdown: whole, stats: stats, activity: .empty)
        }
        let costs = Dictionary(days.map { ($0.id, $0.total) }) { first, _ in first }
        let activity = PeriodActivity.days(active: Set(costs.keys), cost: costs, from: start,
                                           through: max(today, days.last?.id ?? today))
        let year = Calendar.current.component(.year, from: now)
        return PacerSummaryModel(
            breakdown: whole, stats: stats, activity: activity,
            span: pacerActivitySpan(activity) { pacerFactDay($0, currentYear: year) },
            axis: pacerDayAxis(activity, today: today, currentYear: year),
            cellHelp: pacerActivityCellHelp(activity, currentYear: year))
    }
}

public extension Usage {
    /// One for each day of an answer `grain: .day, by: [.model]`, the oldest first.
    var dayBuckets: [PacerChartBucket] {
        var days = PacerChartBucketBuilder()
        for row in rows {
            guard let day = row.date else { continue }
            days.add(day, row.breakdown, model: row.model ?? Self.unknown)
        }
        return days.buckets()
    }

    /// One for each place in a project, of an answer `by: [.subfolder]`.
    var subfolderRows: [PathUsageRow] {
        let known = Dictionary((subfolders ?? []).map { ($0.id, $0) }) { first, _ in first }
        return rows.map { row in
            let id = row.subfolder ?? ""
            let trees = known[id]?.worktrees ?? 0
            let used = row.breakdown
            return PacerUsageRow(
                id: id, label: row.subfolder.map { $0.isEmpty ? "(root)" : $0 } ?? Self.unknown,
                subtitle: trees == 0 ? nil : "+\(trees) worktree\(trees == 1 ? "" : "s")",
                tokens: used.tokens, costParts: used.cost, cost: row.costUSD ?? 0,
                extra: PacerPathExtra(sessions: row.sessions, path: known[id]?.path))
        }
    }
}
