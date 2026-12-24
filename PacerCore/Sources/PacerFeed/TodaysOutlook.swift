import Foundation
import PacerClient
import PacerCore
import PacerUI

// Where today stands and where it will likely end, in Pacer 0.9's words: the Today tile's
// "≈$700 by tonight" bar, the menu's Outlook row and the pace chips. The engine works out every
// number (`/v1/usage/forecast`, `/v1/usage/compared`); this only says them.

/// 0.9's five steps of where today stands among one's own days so far, from `today.percentile`.
public enum PaceLadder {
    /// Where each step begins.
    static let bounds = [0.25, 0.60, 0.85, 0.95]

    /// 0 to 4.
    public static func step(_ percentile: Double) -> Int {
        bounds.filter { percentile >= $0 }.count
    }

    /// Safe at any hour: they speak of the pace, not of the whole day.
    public static func words(step: Int, day: String) -> String {
        switch step {
        case ...0: "a quiet \(day) so far"
        case 1: "tracking a typical \(day)"
        case 2: "ahead of your usual \(day)"
        case 3: "one of your heavier days"
        default: "your heaviest pace in weeks"
        }
    }

    /// "Thursday", of the calendar that the day is counted in.
    static func day(_ now: Date, _ calendar: Calendar) -> String {
        now.formatted(Date.FormatStyle(timeZone: calendar.timeZone).weekday(.wide))
    }

    /// The days the engine compares today with: weekend days beside a weekend day, otherwise the
    /// days from Monday to Friday (`beside_usual` in the daemon). It is not the same weekday: the
    /// Today tile used to say "Thursday" for it.
    public struct DaySet: Equatable, Sendable {
        /// "weekday", "weekend day".
        public let singular: String
        /// "weekdays", "weekend days".
        public let plural: String

        static let weekdays = DaySet(singular: "weekday", plural: "weekdays")
        static let weekend = DaySet(singular: "weekend day", plural: "weekend days")
    }

    /// Of the calendar that the day is counted in, as the engine counts it (Saturday and Sunday).
    static func set(_ now: Date, _ calendar: Calendar) -> DaySet {
        let weekday = calendar.component(.weekday, from: now)
        return weekday == 1 || weekday == 7 ? .weekend : .weekdays
    }

    /// "Today's spend so far sits at the 92nd percentile of your weekdays by this hour."
    static func help(_ percentile: Double, set: DaySet) -> String {
        let place = SafeInt.value(percentile * 100, rounding: .toNearestOrAwayFromZero)
        return "Today's spend so far sits at the \(DashboardRemarks.ordinal(place)) percentile of your \(set.plural) by this hour."
    }

    /// Where today stands among the days it is compared with, in counts that can be checked. Only
    /// of ten days or more: of fewer, a share says more than they hold, and the ladder's words stay.
    public enum Place: Equatable, Sendable {
        case busiest(days: Int, set: DaySet)
        case quietest(days: Int, set: DaySet)
        /// 50 to 99: the share of days it is busier than.
        case busier(percent: Int, set: DaySet)
        /// 1 to 50: the share of days it is quieter than.
        case quieter(percent: Int, set: DaySet)

        static let fewestDays = 10

        init?(_ today: UsageCompared.Today?, set: DaySet) {
            guard let today, let percentile = today.percentile, percentile.isFinite,
                  (0...1).contains(percentile), today.days >= Self.fewestDays else { return nil }
            // The engine's four places, as whole ten-thousandths: 0.29 is not 28.999… percent.
            let units = SafeInt.value(percentile * 10_000, rounding: .toNearestOrAwayFromZero)
            switch units {
            case 10_000: self = .busiest(days: today.days, set: set)
            case 0: self = .quietest(days: today.days, set: set)
            case 5_000...: self = .busier(percent: units / 100, set: set)
            default: self = .quieter(percent: 100 - (units + 99) / 100, set: set)
            }
        }

        /// "busier than 90% of weekdays", for a row.
        public var words: String {
            switch self {
            case let .busiest(days, set): "the busiest of your last \(days) \(set.plural)"
            case let .quietest(days, set): "the quietest of your last \(days) \(set.plural)"
            case let .busier(percent, set): "busier than \(percent)% of \(set.plural)"
            case let .quieter(percent, set): "quieter than \(percent)% of \(set.plural)"
            }
        }

        /// "Busier than 90% of your weekdays by this hour.", for a spoken answer.
        var sentence: String {
            switch self {
            case let .busiest(days, set): "The busiest of your last \(days) \(set.plural) by this hour."
            case let .quietest(days, set): "The quietest of your last \(days) \(set.plural) by this hour."
            case let .busier(percent, set): "Busier than \(percent)% of your \(set.plural) by this hour."
            case let .quieter(percent, set): "Quieter than \(percent)% of your \(set.plural) by this hour."
            }
        }
    }
}

/// "≈$700 by tonight": where today will likely end, as the engine says it, and what is behind
/// that one step in. Nil where the engine says nothing, as 0.9 showed nothing then.
public struct ByTonight: Equatable, Sendable {
    /// Never under what was spent.
    public let projectedUSD: Double
    /// "≈$700 by tonight". Two figures: the record backs no more.
    public let label: String
    /// The exact point, the calibrated range in words and the record:
    /// "$702.40 · at least $610 · could reach $910 on a heavy day · projections at this hour have
    /// landed within ~12% for you (40 days scored)".
    public let help: String
    /// "Likely $610–$910 by midnight", where a range was said. For the menu, whose row has only
    /// the point.
    public let likely: String?

    /// `spent` is what the page shows as spent, which can be newer than what the engine went by.
    /// One of a day that ended says nothing.
    public init?(_ forecast: SpendForecast?, spent: Double? = nil, now: Date = PacerClock.now) {
        guard let forecast, forecast.endsAt > now, let at = forecast.atMidnightUSD, at.isFinite, at > 0
        else { return nil }
        let projected = max(at, spent ?? 0)
        projectedUSD = projected
        label = "≈\(Self.approx(projected)) by tonight"
        var parts = [pacerCostExact(projected)]
        var likely: String?
        if let low = forecast.lowUSD, let high = forecast.highUSD, low.isFinite, high.isFinite, high > low {
            // Outward, so that the range written is never narrower than the one that held.
            let (from, to) = (Self.rounded(low, up: false), Self.rounded(high, up: true))
            parts.append("at least \(pacerCost(from)) · could reach \(pacerCost(to)) on a heavy day")
            likely = "Likely \(pacerCost(from))–\(pacerCost(to)) by midnight"
        }
        if let miss = forecast.typicalMissPercent, miss.isFinite, let days = forecast.days, days > 0 {
            let within = max(1, SafeInt.value(miss, rounding: .toNearestOrAwayFromZero))
            parts.append("projections at this hour have landed within ~\(within)% for you "
                + "(\(days) day\(days == 1 ? "" : "s") scored)")
        }
        help = parts.joined(separator: " · ")
        self.likely = likely
    }

    /// To two significant figures, as house money: "$700", "$1.2k", "$0.61".
    static func approx(_ usd: Double) -> String { pacerCost(rounded(usd, up: nil)) }

    /// To two significant figures; nil to the nearer, else up or down.
    static func rounded(_ value: Double, up: Bool?) -> Double {
        guard value > 0, value.isFinite else { return value }
        let step = pow(10, floor(log10(value)) - 1)
        let scaled = value / step
        switch up {
        case true?: return scaled.rounded(.up) * step
        case false?: return scaled.rounded(.down) * step
        case nil: return scaled.rounded() * step
        }
    }
}

/// What the engine says of where today ends, of an account or of all of them.
public struct TodaysForecast: Equatable, Sendable {
    /// Nil of an engine that does not know the question.
    public let forecast: SpendForecast?

    public init(_ daemon: PacerClient, account: String?) async throws {
        do {
            forecast = try await daemon.usageForecast(account: account)
        } catch PacerClientError.notFound {
            forecast = nil
        }
    }

    public init(_ forecast: SpendForecast?) { self.forecast = forecast }
}

/// The menu's Outlook row, under Today: "≈$700 by tonight" where the engine says it, where today
/// stands among one's days before that, and "—" until either is known. Always one row, as the menu
/// takes its size as it opens.
public struct TodaysOutlook: Equatable, Sendable {
    public struct Question: Equatable, Sendable {
        /// Nil for all of them together.
        public var account: String?
        /// How often the menu was opened, as each time asks anew.
        public var opening: Int

        public init(account: String?, opening: Int = 0) {
            self.account = account
            self.opening = opening
        }
    }

    public let value: String
    /// The range behind the point, or the sentence behind the words.
    public let help: String

    public static let unknown = TodaysOutlook(value: "—", help: "")

    public init(value: String, help: String) {
        self.value = value
        self.help = help
    }

    public init(_ daemon: PacerClient, _ question: Question, now: Date = PacerClock.now,
                calendar: Calendar = .current) async throws {
        let forecast = try await TodaysForecast(daemon, account: question.account).forecast
        if let said = ByTonight(forecast, now: now) {
            self.init(value: said.label, help: said.likely ?? said.label)
            return
        }
        let today = try await daemon.compared(account: question.account)?.today
        self = Self.said(today, day: PaceLadder.day(now, calendar), set: PaceLadder.set(now, calendar))
    }

    /// Where today stands, where there is no forecast.
    static func said(_ today: UsageCompared.Today?, day: String, set: PaceLadder.DaySet) -> TodaysOutlook {
        guard let percentile = today?.percentile, percentile.isFinite else { return .unknown }
        let help = PaceLadder.help(percentile, set: set)
        if let place = PaceLadder.Place(today, set: set) { return TodaysOutlook(value: place.words, help: help) }
        return TodaysOutlook(value: PaceLadder.words(step: PaceLadder.step(percentile), day: day), help: help)
    }
}

extension PacerClient {
    /// Nil from an engine that does not know the question yet, which is no trouble of what asks it.
    func compared(account: String?) async throws -> UsageCompared? {
        do {
            return try await usageCompared(account: account)
        } catch PacerClientError.notFound {
            return nil
        }
    }
}
