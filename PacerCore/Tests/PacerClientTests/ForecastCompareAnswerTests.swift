import Foundation
@testable import PacerClient
import PacerTestSandbox
import Testing

/// `/v1/limits/forecast/compare` as the client reads it: what is asked, and that an answer with
/// less in it, or with a rule it cannot read, still is one.
@Suite struct ForecastCompareAnswerTests {
    private func asked(_ body: String, account: String? = "acme", window: String = "seven_day")
        async throws -> (LimitsForecastCompare, [String]) {
        let daemon = FakeDaemon { $0.answer(body: body) }
        defer { daemon.stop() }
        let answer = try await PacerClient(socket: daemon.socket).limitsForecastCompare(account: account, window: window)
        return (answer, daemon.questions)
    }

    @Test func everything() async throws {
        let (answer, questions) = try await asked("""
            {"account":"acme","window":"seven_day","resetsAt":"2026-10-19T15:00:00Z","usedPercent":62.0,
             "ownWindows":6,"otherWindows":12,"rules":[
              {"rule":"past-recent-pace","atResetPercent":85.2,"lowPercent":80.1,"highPercent":93.0,
               "typicalMissPercent":4.1,"beatsPace":true,"shown":true},
              {"rule":"stays","atResetPercent":62.0}]}
            """)
        #expect(questions == ["/v1/limits/forecast/compare?account=acme&window=seven_day"])
        #expect(answer.account == "acme" && answer.window == "seven_day")
        #expect(answer.resetsAt == (try Date("2026-10-19T15:00:00Z", strategy: .iso8601)))
        #expect(answer.usedPercent == 62 && answer.ownWindows == 6 && answer.otherWindows == 12)
        #expect(answer.rules == [
            .init(rule: "past-recent-pace", atResetPercent: 85.2, lowPercent: 80.1, highPercent: 93,
                  typicalMissPercent: 4.1, beatsPace: true, shown: true),
            .init(rule: "stays", atResetPercent: 62),
        ])
        #expect(answer.why == nil)
    }

    /// A limit of one model, of nobody's: its name goes as it is, and no account is asked for.
    @Test func whatIsAsked() async throws {
        let (_, questions) = try await asked(#"{"rules":[]}"#, account: nil, window: "weekly_scoped|Fable|")
        #expect(questions == ["/v1/limits/forecast/compare?window=weekly_scoped%7CFable%7C"])
    }

    /// Withheld, with nothing beside it, and with fields of the wrong kind.
    @Test func withLessInIt() async throws {
        let (withheld, _) = try await asked(#"{"account":"acme","window":"seven_day","why":"building"}"#)
        #expect(withheld.rules.isEmpty && withheld.why == "building" && withheld.resetsAt == nil)
        let (bare, _) = try await asked("{}")
        #expect(bare.rules.isEmpty && bare.account == nil && bare.ownWindows == nil)
        let (odd, _) = try await asked(#"{"usedPercent":"lots","resetsAt":"soon","rules":{"no":1}}"#)
        #expect(odd.usedPercent == nil && odd.resetsAt == nil && odd.rules.isEmpty)
    }

    /// A rule without a name is left out, and the others stay; a field of the wrong kind is one
    /// that is not there.
    @Test func aRuleItCannotReadIsLeftOut() async throws {
        let (answer, _) = try await asked("""
            {"rules":[{"atResetPercent":70},{"rule":"average-pace","atResetPercent":71,"newField":[1,2]},
             {"rule":"last-eight","atResetPercent":66,"typicalMissPercent":"near"},"nonsense"]}
            """)
        #expect(answer.rules == [
            .init(rule: "average-pace", atResetPercent: 71), .init(rule: "last-eight", atResetPercent: 66),
        ])
    }

    @Test func nothingToCompareIsNotFound() async {
        let daemon = FakeDaemon { $0.answer("404 Not Found", body: "{}") }
        defer { daemon.stop() }
        await #expect(throws: PacerClientError.notFound) {
            try await PacerClient(socket: daemon.socket).limitsForecastCompare(account: "acme", window: "seven_day")
        }
    }
}
