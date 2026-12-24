import Foundation
import PacerClient
import PacerCore
@testable import PacerFeed
import PacerTestSandbox
import Testing

/// What stands out about today and yesterday, as chips.
@Suite struct RemarksTests {
    /// A Thursday.
    private static let now = Say.at("15 20:00")
    private static let today = #""date":"2026-10-15""#
    private static let before = #""date":"2026-10-12""#
    private static let opus = #""model":"claude-opus-5-5""#
    private static let sonnet = #""model":"claude-sonnet-5""#

    private static func compared(_ parts: String) -> String {
        #"{"schemaVersion":1,"generatedAt":"2026-10-15T20:00:00Z"\#(parts)}"#
    }

    private static func yesterday(_ rank: Int, of: Int) -> String {
        #","yesterday":{"date":"2026-10-14","costUsd":2701.3,"rank":\#(rank),"of":\#(of)}"#
    }

    private static func today(_ ratio: Double, cost: Double = 489.1, percentile: Double? = nil, days: Int = 12) -> String {
        let place = percentile.map { #","percentile":\#($0)"# } ?? ""
        return """
        ,"today":{"date":"2026-10-15","costUsd":\(cost),"usualByNowUsd":305.2,"ratio":\(ratio),"days":\(days)\(place)}
        """
    }

    // MARK: - Beside the title

    /// `compared` is nil for an engine that does not know the question.
    private func remarks(_ rows: [String] = [], compared: String? = compared("")) async throws -> Asked<DashboardRemarks> {
        try await Asked({ request in
            guard request.path.hasPrefix("/v1/usage/compared") else { return request.answer(body: Say.usage(rows)) }
            guard let compared else { return request.answer("404 Not Found", body: "No such route") }
            request.answer(body: compared)
        }) { try await DashboardRemarks($0, account: "acme", now: Self.now, calendar: Say.calendar) }
    }

    @Test func aDayLikeOthersSaysNothing() async throws {
        let asked = try await remarks([Say.row("\(Self.today),\(Self.opus)", cost: 3)])
        #expect(asked.value.remarks == [])
        #expect(asked.questions == [
            "/v1/usage?from=2026-10-09&grain=day&by=model&account=acme", "/v1/usage/compared?account=acme",
        ])
    }

    @Test func yesterdayIsSaidWhenItWasOneOfTheMostExpensive() async throws {
        func said(_ rank: Int, of: Int) async throws -> Remark? {
            try await remarks(compared: Self.compared(Self.yesterday(rank, of: of))).value.remarks.first
        }
        let high = try #require(await said(16, of: 265))
        #expect(high.text == "Yesterday: 16th-highest in 38w")
        #expect(high.help == "$2,701.30 — higher than 249 of your 265 tracked days.")
        #expect(high.tint == .secondary)
        let highest = try #require(await said(1, of: 14))
        #expect(highest.text == "Yesterday: 1st-highest in 2w")
        #expect(highest.tint == .orange)
        // The top tenth, or the first three of few days.
        #expect(try await said(26, of: 265) != nil)
        #expect(try await said(27, of: 265) == nil)
        #expect(try await said(3, of: 20) != nil)
        #expect(try await said(4, of: 20) == nil)
        #expect(try await said(1, of: 13) == nil)
    }

    @Test func mostlyTheDearModelsIsSaidToWhoeverAlsoUsesSonnet() async throws {
        func texts(_ rows: [String]) async throws -> [String] { try await remarks(rows).value.remarks.map(\.text) }
        let usedSonnet = Say.row("\(Self.before),\(Self.sonnet)", cost: 1)
        let dear = Say.row("\(Self.today),\(Self.opus)", cost: 7)
        let cheap = Say.row("\(Self.today),\(Self.sonnet)", cost: 3)
        #expect(try await texts([usedSonnet, dear, cheap]) == ["Mostly premium models"])
        #expect(try await texts([dear]) == [])
        // Less than $5, and less than 70%.
        #expect(try await texts([usedSonnet, Say.row("\(Self.today),\(Self.opus)", cost: 4.9)]) == [])
        #expect(try await texts([dear, cheap, Say.row(#"\#(Self.today),"model":"claude-haiku-4-5""#, cost: 1)]) == [])
        let help = try await remarks([usedSonnet, dear, cheap]).value.remarks.first?.help
        #expect(help?.hasSuffix("Today's premium-model spend so far: $7.00.") == true)
    }

    @Test func aDayThatWritesItsContextAgainAndAgainIsSaid() async throws {
        func texts(read: Int, written: Int) async throws -> [String] {
            let row = """
            {\(Self.today),\(Self.opus),"requests":1,"sessions":1,"input":0,"output":0,"cacheRead":\(read),
            "cacheCreation5m":\(written),"cacheCreation1h":0,"costUSD":1,"unpriced":0}
            """
            return try await remarks([row]).value.remarks.map(\.text)
        }
        #expect(try await texts(read: 89_000, written: 11_000) == ["Low cache hit rate"])
        #expect(try await texts(read: 90_000, written: 10_000) == [])
        // Too few to say it of.
        #expect(try await texts(read: 50_000, written: 49_000) == [])
    }

    /// The share of its own kind of days, where there are ten or more.
    @Test func aHeavyDayIsSaidFromTheEightyFifthPlaceOn() async throws {
        func said(_ percentile: Double?, ratio: Double = 1.6, days: Int = 12) async throws -> Remark? {
            try await remarks(compared: Self.compared(Self.today(ratio, percentile: percentile, days: days))).value.remarks.first
        }
        // A Thursday is compared with the weekdays, not with Thursdays.
        let busy = try #require(await said(0.9583))
        #expect(busy.text == "Busier than 95% of weekdays")
        #expect(busy.symbol == "speedometer" && busy.tint == .orange)
        #expect(busy.help == "Today's spend by this hour is above 11 of your last 12 weekdays.")
        #expect(try await said(0.9091, days: 44)?.text == "Busier than 90% of weekdays")
        #expect(try await said(0.9091, days: 44)?.help == "Today's spend by this hour is above 40 of your last 44 weekdays.")
        let top = try #require(await said(1.0))
        #expect(top.text == "Busiest of your last 12 weekdays")
        #expect(top.help == "Today's spend by this hour is above 12 of your last 12 weekdays.")
        #expect(try await said(0.85)?.text == "Busier than 85% of weekdays")
        #expect(try await said(0.8499) == nil)
        // Beside "on your usual weekday pace" it would be two answers.
        #expect(try await said(0.99, ratio: 1.29) == nil)
        // An engine older than the percentile.
        #expect(try await said(nil) == nil)
        // Of fewer than ten days, 0.9's phrases.
        let few = try #require(await said(0.9091, days: 9))
        #expect(few.text == "Heavier day than usual")
        #expect(few.help == "Today's spend so far sits at the 91st percentile of your weekdays by this hour.")
        #expect(try await said(1.0, days: 9)?.text == "Heaviest pace in weeks")
        #expect(try await said(0.95, days: 9)?.text == "Heaviest pace in weeks")
        #expect(try await said(0.9091, days: 10)?.text == "Busier than 90% of weekdays")
        // After yesterday, before the models.
        let rows = [Say.row("\(Self.before),\(Self.sonnet)", cost: 1), Say.row("\(Self.today),\(Self.opus)", cost: 7)]
        let all = try await remarks(rows, compared: Self.compared(Self.yesterday(1, of: 20) + Self.today(2, percentile: 0.97)))
        #expect(all.value.remarks.map(\.text) == ["Yesterday: 1st-highest in 3w", "Busier than 97% of weekdays", "Mostly premium models"])
    }

    @Test func anOlderEngineLeavesOnlyYesterdayAway() async throws {
        let rows = [Say.row("\(Self.today),\(Self.opus)", cost: 7), Say.row("\(Self.before),\(Self.sonnet)", cost: 1)]
        #expect(try await remarks(rows, compared: nil).value.remarks.map(\.text) == ["Mostly premium models"])
    }

    // MARK: - In the Today tile

    private func pace(_ compared: String?) async throws -> Remark? {
        try await Asked({ request in
            guard let compared else { return request.answer("404 Not Found", body: "No such route") }
            request.answer(body: Self.compared(compared))
        }) { try await TodaysPace($0, account: nil, now: Self.now, calendar: Say.calendar) }.value.remark
    }

    @Test func todayIsSaidBesideTheSameDaysBefore() async throws {
        let day = Self.now.formatted(Date.FormatStyle(timeZone: Say.calendar.timeZone).weekday(.wide))
        let day0 = "weekday"
        func said(_ ratio: Double, cost: Double = 489.1) async throws -> String? {
            try await pace(Self.today(ratio, cost: cost)).map { "\($0.symbol) \($0.text)" }
        }
        #expect(try await said(1.6) == "arrow.up.right 1.6× usual \(day0) spend")
        #expect(try await said(12.4) == "arrow.up.right 12× usual \(day0) spend")
        #expect(try await said(0.7) == "arrow.down.right 0.7× usual \(day0) spend")
        #expect(try await said(1.29) == "equal on your usual \(day0) pace")
        #expect(try await said(0.71) == "equal on your usual \(day0) pace")
        // Of a day that just began, a small part says nothing.
        #expect(try await said(0.2, cost: 0.9) == "equal on your usual \(day0) pace")
        #expect(try await said(0) == nil)
        // Where nothing was spent yet, the ladder says it, as 0.9 did.
        let quiet = try await pace(Self.today(0, cost: 0, percentile: 0))
        #expect(quiet.map { "\($0.symbol) \($0.text)" } == "waveform.path.ecg a quiet \(day) so far")
        #expect(quiet?.help == "Today's spend so far sits at the 0th percentile of your weekdays by this hour.")
        // A ratio says it first.
        #expect(try await pace(Self.today(1.6, percentile: 0.97))?.text == "1.6× usual \(day0) spend")
        #expect(try await pace(Self.today(3))?.tint == .red)
        #expect(try await pace(Self.today(1.3))?.tint == .orange)
    }

    @Test func withTooFewDaysOrAnOlderEngineItSaysNothing() async throws {
        #expect(try await pace("") == nil)
        #expect(try await pace(nil) == nil)
    }
}
