import Foundation

/// What was used, as the widgets show it at one moment: of the account that was chosen in the
/// app, or of all of them together.
public struct WidgetUsage: Equatable, Sendable {
    public struct Today: Equatable, Sendable {
        public let costUSD: Double
        public let tokens: Int64
        public let models: Int
    }

    /// What was paid on the days of a stretch of time, the oldest first and without those on
    /// which nothing was used.
    public struct Days: Equatable, Sendable {
        public struct Day: Equatable, Identifiable, Sendable {
            public let date: String
            public let costUSD: Double
            public let isToday: Bool

            public var id: String { date }
        }

        public let days: [Day]

        public var totalUSD: Double { days.reduce(0) { $0 + $1.costUSD } }
        /// Of a day on which something was used.
        public var averageUSD: Double { totalUSD / Double(max(1, days.count)) }
        public var dearestUSD: Double { days.map(\.costUSD).max() ?? 0 }
        public var todayUSD: Double { days.last { $0.isToday }?.costUSD ?? 0 }
    }

    public struct Project: Equatable, Identifiable, Sendable {
        public let id: String
        public let name: String
        public let costUSD: Double
    }

    /// The one that was used last.
    public let session: WidgetFile.Session?
    /// Whether the file knows of the account, or of anybody. Where it does not, or is not there,
    /// nothing is known, which is not "nothing was used": the daemon writes it before it has read
    /// anything, and the app's choice can be of an account that it does not know yet.
    public var isKnown: Bool { !accounts.isEmpty }

    private let accounts: [WidgetFile.Account]
    private let names: [String: String]
    private let moment: Date
    private let calendar: Calendar

    public init(_ file: WidgetFile?, account: String?, at moment: Date, calendar: Calendar = .current) {
        let accounts = (file?.accounts ?? []).filter { account == nil || $0.id == account }
        self.accounts = accounts
        self.moment = moment
        self.calendar = calendar
        names = Dictionary((file?.projects ?? []).map { ($0.id, $0.name) }) { one, _ in one }
        session = accounts.compactMap(\.session).max { $0.lastActiveAt < $1.lastActiveAt }
    }

    /// Nil where nothing is known.
    public var today: Today? {
        guard isKnown else { return nil }
        let days = used(inLast: 1)
        return Today(
            costUSD: days.reduce(0) { $0 + $1.costUSD },
            tokens: days.reduce(0) { $0 + $1.totalTokens },
            models: Set(days.flatMap(\.models.keys)).count)
    }

    /// Of today and the days before it, `count` in all.
    public func days(_ count: Int) -> Days {
        sum(used(inLast: count).map { ($0.date, $0.costUSD) })
    }

    /// The same of one project, on the days on which it was worked on.
    public func days(_ count: Int, of project: String) -> Days {
        sum(used(inLast: count).compactMap { day in day.projects[project].map { (day.date, $0) } })
    }

    /// The dearest first.
    public func projects(inLast count: Int) -> [Project] {
        var costs: [String: Double] = [:]
        for day in used(inLast: count) {
            for (id, cost) in day.projects { costs[id, default: 0] += cost }
        }
        return costs.filter { $0.value > 0 }
            .map { Project(id: $0.key, name: names[$0.key] ?? $0.key, costUSD: $0.value) }
            .sorted { ($1.costUSD, $0.name, $0.id) < ($0.costUSD, $1.name, $1.id) }
    }

    private func used(inLast count: Int) -> [WidgetFile.Day] {
        // A day that begins at another hour, as where the clocks change, has the same date.
        let first = calendar.date(byAdding: .day, value: 1 - count, to: moment) ?? moment
        let days = DayKey.of(first, in: calendar)...DayKey.of(moment, in: calendar)
        return accounts.flatMap(\.days).filter { days.contains($0.date) }
    }

    private func sum(_ costs: [(date: String, costUSD: Double)]) -> Days {
        let today = DayKey.of(moment, in: calendar)
        let days = Dictionary(costs.map { ($0.date, $0.costUSD) }, uniquingKeysWith: +)
        return Days(days: days.sorted { $0.key < $1.key }
            .map { Days.Day(date: $0.key, costUSD: $0.value, isToday: $0.key == today) })
    }

    /// When "today" is another day.
    public var dayChanges: [Date] {
        [calendar.dateInterval(of: .day, for: moment)?.end].compactMap { $0 }
    }

    /// When the last session stops being at work, and then being recent.
    public var sessionChanges: [Date] {
        guard let last = session?.lastActiveAt else { return [] }
        // It is so up to and with that second.
        return [LiveSessionActivity.activeThreshold, LiveSessionActivity.recentThreshold]
            .map { last.addingTimeInterval($0 + 1) }
            .filter { $0 > moment }
    }
}
