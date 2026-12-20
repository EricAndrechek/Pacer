import Foundation
import PacerClient
import PacerCore
@testable import PacerFeed
import PacerTestSandbox
import PacerUI
import Testing

/// The details of a day and of a session.
@Suite struct DetailTests {
    private static let acme = #"[{"id":"git:example.com/acme/app","name":"app","path":"/w/acme/app"}]"#

    @Test func aDayHasItsHoursItsModelsItsProjectsAndItsSessions() async throws {
        let nine = Said.morning(2026, 12, 18).formatted(.iso8601)
        let (day, questions) = try await Said.asking({ path in
            if path.contains("grain=hour") { return Said.usage([Said.row(["at": nine], usd: 4)]) }
            if path.contains("by=model") {
                return Said.usage([Said.row(["model": "claude-opus-5"], usd: 4)])
            }
            if path.contains("by=project") {
                return Said.usage([Said.row(["project": "git:example.com/acme/app"], usd: 3, sessions: 2),
                                   Said.row([:], usd: 1)], projects: Self.acme)
            }
            return Said.usage(
                [Said.row(["session": "s1"], usd: 4)], projects: Self.acme,
                sessions: #"[{"id":"s1","model":"claude-opus-5","project":"git:example.com/acme/app"}]"#)
        }) {
            try await DayUsed($0, .init(account: "a1", day: "2026-12-18"), now: Said.morning(2026, 12, 19))
        }
        #expect(questions.count == 4)
        #expect(questions.allSatisfy { $0.contains("from=2026-12-18&to=2026-12-18") && $0.hasSuffix("account=a1") })
        #expect(day.summary.breakdown.total == 4)
        #expect(day.summary.activity.cells.map(\.cost) == (0..<24).map { $0 == 9 ? 4 : 0 })
        #expect(day.summary.stats.map(\.value) == ["1", "1", "2"])
        #expect(day.models.map(\.label) == ["Opus 5"])
        #expect(day.projects.map(\.label) == ["app", "(unknown)"])
        #expect(day.projects.map(\.extra.sessions) == [2, 1])
        #expect(day.sessions.map(\.extra.projectPath) == ["/w/acme/app"])
    }

    @Test func aDayWithoutUseIsThereWithTwentyFourEmptyHours() async throws {
        let day = try await Said.asking({ _ in Said.usage([]) }) {
            try await DayUsed($0, .init(account: nil, day: "2026-12-18"))
        }.0
        #expect(day.isEmpty)
        #expect(day.summary.activity.slots == 24)
        #expect(day.summary.activity.active == 0)
    }

    @Test func aSessionIsAskedForByItsId() async throws {
        let recorded = URL(filePath: #filePath)
            .appending(path: "../../../../core/crates/pacer/tests/screens/usage-of-sessions.json").standardizedFileURL
        let answer = try String(contentsOf: recorded, encoding: .utf8)
        let (session, questions) = try await Said.asking({ _ in answer }) {
            try await SessionUsed.read($0, .init(account: "a1", session: "s-busy"))
        }
        #expect(questions == ["/v1/usage?grain=all&by=session,agent&account=a1&session=s-busy"])
        let busy = try #require(session)
        #expect(abs(busy.used.total - 0.404489) < 1e-9)
        #expect(busy.lastAt.timeIntervalSince(busy.firstAt) == 5 * 3600 + 53 * 60)
        #expect(busy.place?.hasPrefix("/work/") == true)
    }

    @Test func aSessionThatTheAccountUsedNothingInIsNone() async throws {
        let session = try await Said.asking({ _ in Said.usage([]) }) {
            try await SessionUsed.read($0, .init(account: "a2", session: "s1"))
        }.0
        #expect(session == nil)
    }
}
