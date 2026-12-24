import Foundation
import PacerClient
import PacerCore
@testable import PacerFeed
import PacerTestSandbox
import PacerUI
import Testing

/// "≈$700 by tonight" and where today stands, in Pacer 0.9's words, from what the engine says.
@Suite struct TodaysOutlookTests {
    /// A Thursday.
    private static let now = Say.at("15 20:00")
    private static let midnight = Say.at("16 00:00")

    private static func forecast(
        at: Double? = 702.4, low: Double? = 610, high: Double? = 905.25, miss: Double? = 12.3,
        days: Int? = 84, why: String? = nil, endsAt: Date = midnight
    ) -> SpendForecast {
        SpendForecast(date: "2026-10-15", endsAt: endsAt, costUSD: 489.1, atMidnightUSD: at, lowUSD: low,
                      highUSD: high, typicalMissPercent: miss, days: days, why: why)
    }

    // MARK: - By tonight

    @Test func thePointIsSaidAndWhatIsBehindItIsInTheTooltip() throws {
        let said = try #require(ByTonight(Self.forecast(), spent: 489.1, now: Self.now))
        #expect(said.projectedUSD == 702.4)
        // Two figures: the record backs no more.
        #expect(said.label == "≈$700 by tonight")
        #expect(said.help == "\(pacerCostExact(702.4)) · at least $610 · could reach $910 on a heavy day · "
            + "projections at this hour have landed within ~12% for you (84 days scored)")
        // Outward: never narrower than the range that held.
        #expect(said.likely == "Likely $610–$910 by midnight")
    }

    @Test func withoutARangeOrARecordOnlyThePointIsSaid() throws {
        let bare = try #require(ByTonight(Self.forecast(low: nil, miss: nil), now: Self.now))
        #expect(bare.help == pacerCostExact(702.4))
        #expect(bare.likely == nil)
        let small = try #require(ByTonight(Self.forecast(miss: 0.3, days: 1), now: Self.now))
        #expect(small.help.hasSuffix("within ~1% for you (1 day scored)"))
    }

    @Test func neverUnderWhatThePageShowsAsSpent() throws {
        let behind = try #require(ByTonight(Self.forecast(at: 0.61, low: nil), spent: 0.7, now: Self.now))
        #expect(behind.projectedUSD == 0.7)
        #expect(behind.label == "≈$0.70 by tonight")
        #expect(ByTonight(Self.forecast(at: 1234), now: Self.now)?.label == "≈$1.2k by tonight")
    }

    /// As 0.9: where the engine says nothing, nothing is shown.
    @Test func whereTheEngineSaysNothingNothingIsShown() {
        #expect(ByTonight(nil, now: Self.now) == nil)
        for why in ["building", "unpriced", "early", "firstDays", "noBetterThanPace", "failed"] {
            #expect(ByTonight(Self.forecast(at: nil, low: nil, high: nil, miss: nil, days: nil, why: why), now: Self.now) == nil)
        }
        // Of a day that ended.
        #expect(ByTonight(Self.forecast(endsAt: Self.now), now: Self.now) == nil)
    }

    // MARK: - The ladder

    @Test func theLadderIsZeroFilledAsIn09() {
        func said(_ percentile: Double, _ set: PaceLadder.DaySet = .weekdays) -> String {
            PaceLadder.words(step: PaceLadder.step(percentile), set: set)
        }
        #expect(said(0) == "a quiet weekday so far")
        #expect(said(0.2499) == "a quiet weekday so far")
        #expect(said(0.25) == "tracking a typical weekday")
        #expect(said(0.6) == "ahead of your usual weekday")
        #expect(said(0.6, .weekend) == "ahead of your usual weekend day")
        #expect(said(0, .weekend) == "a quiet weekend day so far")
        #expect(said(0.85) == "one of your heavier days")
        #expect(said(0.95) == "your heaviest pace in weeks")
        #expect(said(1) == "your heaviest pace in weeks")
    }

    // MARK: - The menu's Outlook row

    private func outlook(forecast: String?, compared: String?, account: String? = nil) async throws -> Asked<TodaysOutlook> {
        try await Asked({ request in
            let body = request.path.hasPrefix("/v1/usage/forecast") ? forecast : compared
            guard let body else { return request.answer("404 Not Found", body: "No such route") }
            request.answer(body: body)
        }) { try await TodaysOutlook($0, .init(account: account), now: Self.now, calendar: Say.calendar) }
    }

    private static let said = """
        {"date":"2026-10-15","endsAt":"2026-10-16T00:00:00Z","costUSD":489.1,"atMidnightUSD":702.4,
        "lowUSD":610,"highUSD":905.25,"typicalMissPercent":12.3,"days":84}
        """
    private static let early = #"{"date":"2026-10-15","endsAt":"2026-10-16T00:00:00Z","costUSD":3.1,"why":"early"}"#

    private static func compared(_ percentile: Double?, days: Int = 12) -> String {
        let place = percentile.map { #","percentile":\#($0)"# } ?? ""
        return """
        {"today":{"date":"2026-10-15","costUsd":3.1,"usualByNowUsd":4,"ratio":0.78,"days":\(days)\(place)}}
        """
    }

    @Test func theOutlookIsThePointWhereThereIsOne() async throws {
        let asked = try await outlook(forecast: Self.said, compared: Self.compared(0.5), account: "acme")
        #expect(asked.value == TodaysOutlook(value: "≈$700 by tonight", help: "Likely $610–$910 by midnight"))
        // Nothing else is asked.
        #expect(asked.questions == ["/v1/usage/forecast?account=acme"])
    }

    @Test func beforeThatItIsWhereTodayStands() async throws {
        let asked = try await outlook(forecast: Self.early, compared: Self.compared(0.5))
        #expect(asked.value.value == "busier than 50% of weekdays")
        #expect(asked.value.help == "Today's spend so far sits at the 50th percentile of your weekdays by this hour.")
        #expect(asked.questions == ["/v1/usage/forecast", "/v1/usage/compared"])
    }

    @Test func theRowSaysTheShareOfLikeDays() async throws {
        func said(_ percentile: Double, days: Int = 12) async throws -> String {
            try await outlook(forecast: Self.early, compared: Self.compared(percentile, days: days)).value.value
        }
        #expect(try await said(0) == "the quietest of your last 12 weekdays")
        #expect(try await said(0.4) == "quieter than 60% of weekdays")
        #expect(try await said(0.4999) == "quieter than 50% of weekdays")
        #expect(try await said(0.0833) == "quieter than 91% of weekdays")
        #expect(try await said(0.5) == "busier than 50% of weekdays")
        #expect(try await said(0.29) == "quieter than 71% of weekdays")
        #expect(try await said(0.85) == "busier than 85% of weekdays")
        #expect(try await said(0.9091, days: 44) == "busier than 90% of weekdays")
        #expect(try await said(1, days: 44) == "the busiest of your last 44 weekdays")
        // Of fewer than ten days, the ladder's words.
        #expect(try await said(0.9091, days: 9) == "one of your heavier days")
        #expect(try await said(0.5, days: 9) == "tracking a typical weekday")
        #expect(try await said(1, days: 9) == "your heaviest pace in weeks")
    }

    @Test func theSetIsTheEnginesNotTheWeekday() {
        #expect(PaceLadder.set(Self.now, Say.calendar) == .weekdays)
        // 2026-10-17 is a Saturday.
        #expect(PaceLadder.set(Say.at("17 12:00"), Say.calendar) == .weekend)
        #expect(PaceLadder.set(Say.at("18 12:00"), Say.calendar).plural == "weekend days")
        #expect(PaceLadder.set(Say.at("19 12:00"), Say.calendar) == .weekdays)
    }

    @Test func untilEitherIsKnownItIsADash() async throws {
        #expect(try await outlook(forecast: Self.early, compared: Self.compared(nil)).value == .unknown)
        #expect(try await outlook(forecast: Self.early, compared: "{}").value == .unknown)
        // An engine older than both.
        #expect(try await outlook(forecast: nil, compared: nil).value == .unknown)
        #expect(TodaysOutlook.unknown.value == "—")
    }
}
