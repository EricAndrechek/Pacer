import Foundation
import PacerClient
import PacerCore
import PacerUI
import SwiftUI

// What stands out in how much was used, as a chip says it. There are few, and each is there only
// when it is clearly so: with many, nobody would read them.

/// A chip, and the sentence behind it.
public struct Remark: Equatable, Sendable, Identifiable {
    public let text: String
    public let symbol: String
    public let tint: Color
    public let help: String

    public var id: String { text }
}

/// The chips beside the dashboard's title.
public struct DashboardRemarks: Equatable, Sendable {
    public let remarks: [Remark]

    public init(_ daemon: PacerClient, account: String?, now: Date = PacerClock.now,
                calendar: Calendar = .current) async throws {
        let first = DayKey.of(calendar.date(byAdding: .day, value: -6, to: now) ?? now, in: calendar)
        let week = try await daemon.usage(UsageQuestion(
            from: .day(first), grain: .day, by: [.model], only: .ofAccount(account))).rows
        let today = week.filter { $0.date == DayKey.of(now, in: calendar) }
        let compared = try await daemon.compared(account: account)
        remarks = [
            compared?.yesterday.flatMap(Self.rank),
            compared?.today.flatMap { Self.pace($0, day: PaceLadder.day(now, calendar), set: PaceLadder.set(now, calendar)) },
            Self.premium(today, week: week), Self.cache(today),
        ].compactMap(\.self)
    }

    /// Today, from the top two steps of 0.9's ladder: among the heaviest of one's days so far. And
    /// above the usual by the Today tile's measure too, which would otherwise say "on your usual
    /// pace" beside it of a week whose days were all alike. It says the share of days it is busier
    /// than, where the engine compared with ten or more; 0.9's two phrases otherwise.
    static func pace(_ today: UsageCompared.Today, day: String, set: PaceLadder.DaySet) -> Remark? {
        guard let percentile = today.percentile, PaceLadder.step(percentile) >= 3, today.ratio >= 1.3
        else { return nil }
        let sheet = PaceLadder.help(percentile, set: set)
        switch PaceLadder.Place(today, set: set) {
        case let .busiest(days, set)?:
            return Remark(
                text: "Busiest of your last \(days) \(set.plural)", symbol: "speedometer", tint: .orange,
                help: "Today's spend by this hour is above \(days) of your last \(days) \(set.plural).")
        case let .busier(percent, set)?:
            let above = SafeInt.value(percentile * Double(today.days), rounding: .toNearestOrAwayFromZero)
            return Remark(
                text: "Busier than \(percent)% of \(set.plural)", symbol: "speedometer", tint: .orange,
                help: "Today's spend by this hour is above \(above) of your last \(today.days) \(set.plural).")
        default:
            return Remark(
                text: percentile >= 0.95 ? "Heaviest pace in weeks" : "Heavier day than usual",
                symbol: "speedometer", tint: .orange, help: sheet)
        }
    }

    /// Yesterday, when it was among the three that cost most or in the top tenth.
    private static func rank(_ yesterday: UsageCompared.Yesterday) -> Remark? {
        let (rank, of) = (yesterday.rank, yesterday.of)
        guard of >= 14, rank <= max(3, of / 10) else { return nil }
        let weeks = max(1, SafeInt.value(Double(of) / 7, rounding: .toNearestOrAwayFromZero))
        return Remark(
            text: "Yesterday: \(ordinal(rank))-highest in \(weeks)w", symbol: "chart.bar.fill",
            tint: rank == 1 ? .orange : .secondary,
            help: "\(pacerCostExact(yesterday.costUSD)) — higher than \(of - rank) of your \(of) tracked days.")
    }

    static func ordinal(_ number: Int) -> String {
        let format = NumberFormatter()
        // As the words around it.
        format.locale = Locale(identifier: "en_US")
        format.numberStyle = .ordinal
        return format.string(from: NSNumber(value: number)) ?? "\(number)"
    }

    /// Most of a day's cost is of the dear models, and Sonnet was used this week. To somebody who
    /// never tried it nothing is said.
    private static func premium(_ today: [Usage.Row], week: [Usage.Row]) -> Remark? {
        func has(_ names: [String], _ row: Usage.Row) -> Bool {
            let model = row.model?.lowercased() ?? ""
            return names.contains(where: model.contains)
        }
        let cost = today.reduce(0) { $0 + ($1.costUSD ?? 0) }
        let dear = today.filter { has(["opus", "fable", "mythos"], $0) }.reduce(0) { $0 + ($1.costUSD ?? 0) }
        guard cost >= 5, dear / cost >= 0.7, week.contains(where: { has(["sonnet"], $0) && $0.tokens > 0 })
        else { return nil }
        return Remark(
            text: "Mostly premium models", symbol: "cpu", tint: .orange,
            help: "Sonnet 4.6 handles most coding tasks at a fraction of the per-token cost of Opus, Fable, or Mythos. "
                + "Today's premium-model spend so far: \(pacerCost(dear)).")
    }

    /// A day of Claude Code reads 97 to 99% of its prompts from the cache, as each turn writes only
    /// what is new.
    private static func cache(_ today: [Usage.Row]) -> Remark? {
        // Of what an agent does not say, nobody knows whether a cache served it.
        let tokens = today.filter { $0.inputMixed == nil }.reduce(TokenBreakdown.zero) { $0 + $1.breakdown.tokens }
        guard tokens.all >= 100_000, let ratio = tokens.cacheHitRatio, ratio < 0.9 else { return nil }
        return Remark(
            text: "Low cache hit rate", symbol: "bolt.horizontal", tint: .yellow,
            help: "The cache expires after 5 idle minutes (an hour on the 1-hour tier), "
                + "so long pauses between turns write the whole context again.")
    }
}

/// What today cost so far beside the same day of the weeks before, by this hour.
public struct TodaysPace: Equatable, Sendable {
    /// Nil where there are too few such days.
    public let remark: Remark?

    public init(_ daemon: PacerClient, account: String?, now: Date = PacerClock.now,
                calendar: Calendar = .current) async throws {
        let (day, set) = (PaceLadder.day(now, calendar), PaceLadder.set(now, calendar))
        remark = try await daemon.compared(account: account)?.today.flatMap { Self.remark($0, on: day, set: set) }
    }

    /// Beside the usual spend by now, as 0.9 put it first; where nothing was spent yet, where
    /// today stands on 0.9's ladder.
    private static func remark(_ today: UsageCompared.Today, on day: String, set: PaceLadder.DaySet) -> Remark? {
        guard today.ratio > 0 else {
            guard let percentile = today.percentile else { return nil }
            return Remark(
                text: PaceLadder.words(step: PaceLadder.step(percentile), day: day), symbol: "waveform.path.ecg",
                tint: .secondary, help: PaceLadder.help(percentile, set: set))
        }
        let isLess = today.ratio <= 0.7 && today.costUSD > 1
        guard today.ratio >= 1.3 || isLess else {
            return Remark(
                text: "on your usual \(set.singular) pace", symbol: "equal", tint: .secondary,
                help: "Spend so far vs the median spend by this hour on your \(set.plural)")
        }
        let times = String(format: today.ratio >= 10 ? "%.0f×" : "%.1f×", today.ratio)
        return Remark(
            text: "\(times) usual \(set.singular) spend", symbol: isLess ? "arrow.down.right" : "arrow.up.right",
            tint: isLess ? .green : today.ratio >= 3 ? .red : .orange,
            help: "Dollars spent so far today vs the median spent by this hour on your \(set.plural)")
    }
}
