import Foundation
import PacerClient
import PacerCore

/// A year of days as weeks beside each other, Monday at the top and this week at the right: what
/// each day cost, its tokens and its sessions.
public struct Heatmap: Equatable, Sendable {
    /// What the days are coloured by. The raw values are kept in the defaults.
    public enum Metric: String, CaseIterable, Identifiable, Sendable {
        case cost, tokens, sessions

        public var id: String { rawValue }
        public var label: String {
            switch self {
            case .cost: "Cost"
            case .tokens: "Tokens"
            case .sessions: "Sessions"
            }
        }
    }

    public struct Day: Equatable, Identifiable, Sendable {
        /// `2026-12-18`.
        public var id: String
        /// "Fri, Dec 18, 2026"
        public var name: String
        public var cost = 0.0
        public var tokens = 0
        public var sessions = 0

        public func value(_ metric: Metric) -> Double {
            switch metric {
            case .cost: cost
            case .tokens: Double(tokens)
            case .sessions: Double(sessions)
            }
        }
    }

    /// The whole year by one metric.
    public struct Scale: Equatable, Sendable {
        /// From here on a day has the strongest colour. One day in twenty is above it, so that a
        /// single big one does not make all the others pale.
        public var cap = 1.0
        public var total = 0.0
        /// On which there was any.
        public var days = 0

        /// 1 to 5, and 0 for nothing.
        public func level(of value: Double) -> Int {
            value > 0 ? min(5, Int(value / cap * 5) + 1) : 0
        }
    }

    static let weekCount = 52

    /// The oldest first, and in each its seven days. Nil is a day to come.
    public var weeks: [[Day?]] = []
    /// What stands above each week: the name of a month over the first one of it.
    public var months: [String?] = []
    public var scales: [Metric: Scale] = [:]
    /// Of the whole year. With any, its sum is of less than was used.
    public var pricePendingModels: [String] = []

    public func scale(_ metric: Metric) -> Scale { scales[metric] ?? Scale() }

    /// - Parameters:
    ///   - days: of `grain: .day`, by whatever there is, for cost and tokens.
    ///   - sessions: of `grain: .day` by nothing, as sessions do not add up over rows.
    public init(days: [Usage.Row], sessions: [Usage.Row], now: Date) {
        var known: [String: Day] = [:]
        for row in days {
            guard let date = row.date else { continue }
            known[date, default: Day(id: date, name: "")].cost += row.costUSD ?? 0
            known[date]?.tokens += row.tokens
        }
        for row in sessions {
            guard let date = row.date else { continue }
            known[date, default: Day(id: date, name: "")].sessions = row.sessions
        }
        let calendar = Self.calendar, today = calendar.startOfDay(for: now), first = Self.firstDay(now: now)
        var lastMonth = 0
        for week in 0..<Self.weekCount {
            var column: [Day?] = []
            for weekday in 0..<7 {
                guard let date = calendar.date(byAdding: .day, value: week * 7 + weekday, to: first),
                      date <= today else { column.append(nil); continue }
                let key = DayKey.of(date)
                var day = known[key] ?? Day(id: key, name: "")
                day.name = Self.name.string(from: date)
                column.append(day)
                if weekday == 0 {
                    let month = calendar.component(.month, from: date)
                    months.append(month == lastMonth ? nil : Self.monthNames[month - 1])
                    lastMonth = month
                }
            }
            weeks.append(column)
        }
        leaveOutCrowdedMonths()
        let all = weeks.joined().compactMap { $0 }
        for metric in Metric.allCases { scales[metric] = Self.scale(of: all.map { $0.value(metric) }) }
        let oldest = DayKey.of(first)
        pricePendingModels = days.filter { ($0.date ?? "") >= oldest }.pendingModels
    }

    /// The Monday that it begins with.
    public static func firstDay(now: Date) -> Date {
        let monday = calendar.date(from: calendar.dateComponents([.yearForWeekOfYear, .weekOfYear], from: now)) ?? now
        return calendar.date(byAdding: .weekOfYear, value: 1 - weekCount, to: monday) ?? now
    }

    /// A name is wider than a week. Two in three weeks happen only at the left end, where the
    /// grid opens on the last days of a month, and the whole month is the one worth its name.
    private mutating func leaveOutCrowdedMonths() {
        var last: Int?
        for index in months.indices where months[index] != nil {
            if let last, index - last < 3 { months[last] = nil }
            last = index
        }
    }

    private static func scale(of values: [Double]) -> Scale {
        let used = values.filter { $0 > 0 }.sorted(by: >)
        guard let most = used.first else { return Scale() }
        return Scale(cap: used.count >= 20 ? used[used.count / 20] : most,
                     total: used.reduce(0, +), days: used.count)
    }

    /// Whose weeks begin on Monday. Made anew, as it keeps the time zone that it was made in.
    private static var calendar: Calendar { Calendar(identifier: .iso8601) }
    private static let monthNames =
        ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"]
    /// Not changed after it is made, which makes it safe on any thread.
    nonisolated(unsafe) private static let name: DateFormatter = {
        let formatter = DateFormatter()
        formatter.dateFormat = "EEE, MMM d, yyyy"
        return formatter
    }()
}
