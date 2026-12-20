import Foundation
import PacerClient
import PacerCore
@testable import PacerFeed
import PacerTestSandbox
import PacerUI
import Testing

/// What the picture of a pace chart says. It goes to people who do not know Pacer.
@Suite struct PaceSharePayloadTests {
    private static let now = Say.at("15 20:00")

    private static func window(_ identity: String, _ label: String, _ used: Int, resets: String, hours: Int) -> String {
        """
        {"identity":"\(identity)","label":"\(label)","group":"\(hours == 5 ? "session" : "weekly")","usedPercent":\(used),
        "sampledAt":"2026-10-15T19:55:00Z","resetsAt":"\(Say.iso(resets))","lengthSeconds":\(hours * 3600)}
        """
    }

    /// Those of an account whose five hours are four fifths over and whose week is not half.
    private func pictures(session: Int = 80, week: Int = 20, at now: Date = now) async throws -> [PaceSharePayload] {
        let hours = Self.window("five_hour", "5-hour", session, resets: "15 21:00", hours: 5)
        let days = Self.window("seven_day", "7-day", week, resets: "19 15:00", hours: 168)
        let fable = Self.window("weekly_scoped|Fable 5|", "Fable 5", 95, resets: "19 15:00", hours: 168)
        let limits = #"{"fiveHour":\#(hours),"sevenDay":\#(days),"scoped":[\#(fable)]}"#
        let all = #"{"generatedAt":"2026-10-15T20:00:00Z","accounts":[{"account":"globex","limits":\#(limits)}]}"#
        let readings = [("five_hour", "15 21:00"), ("seven_day", "19 15:00"), ("weekly_scoped|Fable 5|", "19 15:00")]
            .map { #"{"window":"\#($0)","at":"2026-10-15T19:30:00Z","usedPercent":10,"resetsAt":"\#(Say.iso($1))"}"# }
            .joined(separator: ",")
        let line = #"{"generatedAt":"2026-10-15T20:00:00Z","readings":[\#(readings)],"windows":[]}"#
        let card = try await Asked({ request in
            if request.path == "/v1/accounts" { return request.answer(body: Say.accounts(["Globex"])) }
            request.answer(body: request.path == "/v1/limits" ? all : line)
        }) { try await PaceCard($0, scope: nil, now: Self.now) }.value
        return card.accounts.flatMap(\.limits).compactMap { PaceSharePayload($0, at: now) }
    }

    @Test func itIsNamedByItsLimitAndNeverByItsAccount() async throws {
        let pictures = try await pictures()
        #expect(pictures.map(\.title) == ["5-Hour Usage Pace", "7-Day Usage Pace", "Fable 5 Usage Pace"])
        #expect(pictures.map(\.fileName)
            == ["pacer-5-hour-pace.png", "pacer-7-day-pace.png", "pacer-fable-5-pace.png"])
        let words = pictures.flatMap { [$0.title, $0.fileName, $0.used, $0.evenPace, $0.standing, $0.caption(at: Self.now)] }
        #expect(!words.contains { $0.localizedCaseInsensitiveContains("globex") })
    }

    @Test func itSaysInWordsWhatTheCardSaysInAColor() async throws {
        let pictures = try await pictures()
        #expect(pictures.map(\.used) == ["80%", "20%", "95%"])
        #expect(pictures.map(\.evenPace) == ["/ 80% pace", "/ 46% pace", "/ 46% pace"])
        #expect(pictures.map(\.standing) == ["On pace", "Under pace", "Near the limit"])
        #expect(try await self.pictures(session: 88).first?.standing == "Ahead of pace")
    }

    /// The hour of the same day, or the day of the week.
    @Test func itSaysWhenTheLimitResets() async throws {
        let pictures = try await pictures()
        #expect(pictures[0].caption(at: Self.now) == "Resets \(pacerClockTime(Say.at("15 21:00"))) · in 1 hour")
        #expect(pictures[1].caption(at: Self.now) == "Resets \(pacerWeekdayClock(Say.at("19 15:00"))) · in 3 days")
    }

    @Test func aLimitWithoutALineHasNoPicture() async throws {
        let titles = try await pictures(at: Say.at("15 21:01")).map(\.title)
        #expect(titles == ["7-Day Usage Pace", "Fable 5 Usage Pace"])
    }
}
