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
        let day = "Thursday"
        func said(_ percentile: Double) -> String { PaceLadder.words(step: PaceLadder.step(percentile), day: day) }
        #expect(said(0) == "a quiet Thursday so far")
        #expect(said(0.2499) == "a quiet Thursday so far")
        #expect(said(0.25) == "tracking a typical Thursday")
        #expect(said(0.6) == "ahead of your usual Thursday")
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

    private static func compared(_ percentile: Double?) -> String {
        let place = percentile.map { #","percentile":\#($0)"# } ?? ""
        return """
        {"today":{"date":"2026-10-15","costUsd":3.1,"usualByNowUsd":4,"ratio":0.78,"days":12\(place)}}
        """
    }

    @Test func theOutlookIsThePointWhereThereIsOne() async throws {
        let asked = try await outlook(forecast: Self.said, compared: Self.compared(0.5), account: "acme")
        #expect(asked.value == TodaysOutlook(value: "≈$700 by tonight", help: "Likely $610–$910 by midnight"))
        // Nothing else is asked.
        #expect(asked.questions == ["/v1/usage/forecast?account=acme"])
    }

    @Test func beforeThatItIsWhereTodayStands() async throws {
        let day = Self.now.formatted(Date.FormatStyle(timeZone: Say.calendar.timeZone).weekday(.wide))
        let asked = try await outlook(forecast: Self.early, compared: Self.compared(0.5))
        #expect(asked.value.value == "tracking a typical \(day)")
        #expect(asked.value.help == "Today's spend so far sits at the 50th percentile of your \(day)s by this hour.")
        #expect(asked.questions == ["/v1/usage/forecast", "/v1/usage/compared"])
    }

    @Test func untilEitherIsKnownItIsADash() async throws {
        #expect(try await outlook(forecast: Self.early, compared: Self.compared(nil)).value == .unknown)
        #expect(try await outlook(forecast: Self.early, compared: "{}").value == .unknown)
        // An engine older than both.
        #expect(try await outlook(forecast: nil, compared: nil).value == .unknown)
        #expect(TodaysOutlook.unknown.value == "—")
    }
}
