import Foundation
import PacerClient
import PacerCore
import PacerUI

// The cards of the dashboard that are about days. Those that stand under one another and are of
// the same days share one question, so that their numbers are always of the same moment.

/// What today was made of: by kind of token, by the hour and by model.
public struct TodaysParts: Equatable, Sendable {
    /// Nil for all of them together.
    public let account: String?
    /// As `2026-12-18`.
    public let day: String
    public let whole: CostBreakdown
    public let models: [ModelUsageRow]
    /// All 24, the quiet ones too.
    public let hours: [PacerChartBucket]
    /// The one that cost most.
    public let peakHour: Int?

    public var isEmpty: Bool { whole.tokens.all == 0 }

    public init(_ daemon: PacerClient, account: String?, now: Date = PacerClock.now,
                calendar: Calendar = .current) async throws {
        self.account = account
        day = DayKey.of(now, in: calendar)
        let usage = try await daemon.usage(UsageQuestion(
            from: .day(day), grain: .hour, by: [.model], only: .ofAccount(account)))
        whole = usage.rows.reduce(.zero) { $0 + $1.breakdown }
        models = usage.modelRows
        var bars = PacerChartBucketBuilder()
        for row in usage.rows {
            guard let at = row.at else { continue }
            bars.add(PacerChartBucket.hourKey(calendar.component(.hour, from: at)), row.breakdown,
                     model: row.model ?? Usage.unknown, pending: row.pendingModels)
        }
        hours = bars.buckets(keys: PacerChartBucket.allHourKeys)
        // Of two the later one, which is the bar that the chart writes its cost on.
        peakHour = hours.filter { $0.total > 0 }
            .max { ($0.total, $0.id) < ($1.total, $1.id) }
            .flatMap { Int($0.id) }
    }
}

/// The last 30 days as bars, the last 7 of them beside the 7 before, and this month.
public struct LastDays: Equatable, Sendable {
    public struct Week: Equatable, Sendable {
        public private(set) var whole = CostBreakdown.zero
        /// On how many of the days something was used.
        public private(set) var activeDays = 0
        /// The models in it that have no price yet (`PacerPricePending`).
        public private(set) var pricePendingModels: [String] = []

        public var costUSD: Double { whole.total }
        public var tokens: Int64 { whole.tokens.all }
        /// Over every kind of token. Most of them were read from a cache and cost little, so it
        /// is well under what a model asks for input.
        public var costPerMillionTokens: Double? {
            tokens > 0 ? costUSD / (Double(tokens) / 1_000_000) : nil
        }

        init(_ days: [PacerChartBucket]) {
            whole = days.reduce(.zero) { $0 + $1.breakdown }
            activeDays = days.count
            pricePendingModels = days.pricePendingModels
        }
    }

    public let account: String?
    /// One for each day on which something was used.
    public let days: [PacerChartBucket]
    public let costUSD: Double
    public let thisWeek: Week
    public let weekBefore: Week
    public let month: PacerMonthSummary.Model

    public init(_ daemon: PacerClient, account: String?, now: Date = PacerClock.now,
                calendar: Calendar = .current) async throws {
        self.account = account
        func day(_ ago: Int) -> String {
            DayKey.of(calendar.date(byAdding: .day, value: -ago, to: now) ?? now, in: calendar)
        }
        // Whatever calendar the Mac has: the days are named by this one.
        var gregorian = Calendar.pacerGregorian
        gregorian.timeZone = calendar.timeZone
        let monthBegan = DayKey.of(gregorian.dateInterval(of: .month, for: now)?.start ?? now, in: calendar)
        // On the 31st the month is longer than the 30 days.
        let usage = try await daemon.usage(UsageQuestion(
            from: .day(min(day(29), monthBegan)), grain: .day, by: [.model], only: .ofAccount(account)))
        var bars = PacerChartBucketBuilder()
        for row in usage.rows {
            guard let date = row.date else { continue }
            bars.add(date, row.breakdown, model: row.model ?? Usage.unknown, pending: row.pendingModels)
        }
        let all = bars.buckets()
        // Days written so sort as they come.
        days = all.filter { $0.id >= day(29) }
        costUSD = days.reduce(0) { $0 + $1.total }
        let (week, before) = (day(6), day(13))
        thisWeek = Week(days.filter { $0.id >= week })
        weekBefore = Week(days.filter { $0.id >= before && $0.id < week })
        month = Self.month(all.filter { $0.id >= monthBegan }, now, gregorian)
    }
}

private extension LastDays {
    static func month(_ days: [PacerChartBucket], _ now: Date, _ calendar: Calendar) -> PacerMonthSummary.Model {
        let length = calendar.range(of: .day, in: .month, for: now)?.count ?? 30
        return PacerMonthSummary.Model(
            name: now.formatted(Date.FormatStyle(timeZone: calendar.timeZone).month(.wide)),
            daysLeft: max(0, length - calendar.component(.day, from: now)),
            breakdown: days.reduce(.zero) { $0 + $1.breakdown }, activeDays: days.count,
            pricePendingModels: days.pricePendingModels)
    }
}

extension [UsageQuestion.Part: [String]] {
    /// Only what is of `account`, or everything without one.
    static func ofAccount(_ account: String?) -> Self {
        account.map { [.account: [$0]] } ?? [:]
    }
}
