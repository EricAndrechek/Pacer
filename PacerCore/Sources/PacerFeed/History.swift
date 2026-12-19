import Foundation
import PacerClient
import PacerCore
import PacerUI

/// What the History tab draws: a range as a whole, the last year day by day, the last twelve
/// months, and the days of the range to be ranked.
///
/// One value for all four, so that they never show two moments or two accounts beside each other.
public struct History: Equatable, Sendable {
    public struct Question: Equatable, Sendable {
        /// Nil for all of them together.
        public var account: String?
        /// Of the first card and of the top days. The year and the months are always that.
        public var range: TimeRange
        /// Only what its projects used, or nil for everything.
        public var collection: String?

        public init(account: String?, range: TimeRange, collection: String? = nil) {
            self.account = account
            self.range = range
            self.collection = collection
        }
    }

    public var range: TimeRange
    public var collections: [PacerCollectionFilterBar.Chip]
    /// The one of the question, or nil when there is none with that id any more.
    public var collection: String?
    /// Nil when nothing was used in the range.
    public var summary: PacerSummaryModel?
    public var year: Heatmap
    /// The last twelve, less those that nothing was used in.
    public var months: [PacerChartBucket]
    public var monthsCost: Double
    /// Of the range, one row each, the oldest first.
    public var days: [ModelUsageRow]

    public init(_ daemon: PacerClient, _ question: Question, now: Date = PacerClock.now) async throws {
        range = question.range
        let all = try await daemon.collections().collections
        let chosen = question.collection.flatMap { id in all.first { $0.id == id } }
        collections = all.map { PacerCollectionFilterBar.Chip($0) }
        collection = chosen?.id

        var only: [UsageQuestion.Part: [String]] = question.account.map { [.account: [$0]] } ?? [:]
        if let chosen { only[.project] = chosen.holds }
        // One without a project would ask for everything.
        let used = chosen?.holds.isEmpty == true
            ? Used(days: [], sessions: [], whole: nil, projects: 0)
            : try await Used(daemon, only: only, range: question.range, now: now)

        let first = question.range.since(now: now).map { DayKey.of($0) }
        let inRange = used.days.filter { ($0.date ?? "") >= first ?? "" }
        summary = PacerSummaryModel.days(inRange, from: first, stats: [
            PacerSummaryFact("sessions", (used.whole?.sessions ?? 0).formatted()),
            PacerSummaryFact("projects", used.projects.formatted()),
            PacerSummaryFact("models", Set(inRange.map(\.model)).count.formatted()),
        ], now: now)
        year = Heatmap(days: used.days, sessions: used.sessions, now: now)
        var byMonth = PacerChartBucketBuilder()
        let firstMonth = DayKey.of(Self.firstMonth(now: now))
        for row in used.days {
            guard let day = row.date, day >= firstMonth, let month = PacerChartBucket.monthKey(day) else { continue }
            byMonth.add(month, row.breakdown, model: row.model ?? Usage.unknown)
        }
        months = byMonth.buckets()
        monthsCost = months.reduce(0) { $0 + $1.total }
        days = ModelUsageRow.days(inRange)
    }

    /// The first day of twelve months of which this one is the last.
    fileprivate static func firstMonth(now: Date) -> Date {
        let calendar = Calendar.current
        let month = calendar.date(from: calendar.dateComponents([.year, .month], from: now)) ?? now
        return calendar.date(byAdding: .month, value: -11, to: month) ?? now
    }
}

/// What was asked for it.
private struct Used {
    /// By day and model, as far back as the longest of the four goes.
    var days: [Usage.Row]
    /// By day, for the year's count of sessions.
    var sessions: [Usage.Row]
    /// The range in one row.
    var whole: Usage.Row?
    /// How many had something used in them in the range.
    var projects: Int
}

private extension Used {
    init(_ daemon: PacerClient, only: [UsageQuestion.Part: [String]], range: TimeRange, now: Date) async throws {
        let year = DayKey.of(Heatmap.firstDay(now: now)), month = DayKey.of(History.firstMonth(now: now))
        // Nil is everything there ever was.
        let since = range.since(now: now).map { DayKey.of($0) }
        let longest = since.map { min($0, year, month) }
        let ofDays = UsageQuestion(from: longest.map(When.day), grain: .day, by: [.model], only: only)
        let ofSessions = UsageQuestion(from: .day(year), grain: .day, only: only)
        let ofAll = UsageQuestion(from: since.map(When.day), only: only)
        let ofProjects = UsageQuestion(from: since.map(When.day), by: [.project], only: only)

        async let days = daemon.usage(ofDays)
        async let sessions = daemon.usage(ofSessions)
        async let whole = daemon.usage(ofAll)
        async let projects = daemon.usage(ofProjects)
        self.init(days: try await days.rows, sessions: try await sessions.rows,
                  whole: try await whole.rows.first,
                  projects: try await projects.rows.count { $0.project != nil })
    }
}

public extension PacerCollectionFilterBar.Chip {
    init(_ collection: Collections.Collection, cost: Double? = nil) {
        self.init(id: collection.id, name: collection.name,
                  hue: pacerCollectionColor(seed: collection.name, hex: collection.hex), cost: cost)
    }
}
