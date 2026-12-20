import Foundation
import PacerClient
import PacerCore
@testable import PacerFeed
import PacerTestSandbox
import PacerUI
import Testing

@Suite struct HistoryTests {
    private let now = Said.morning(2026, 12, 18)
    private static let collections = """
        {"collections":[
          {"id":"c1","name":"Acme","hex":"#eb5757","order":1,"projects":[],"inside":[],"except":[],"folders":[],
           "holds":["git:example.com/acme/app","git:example.com/acme/site"]},
          {"id":"c2","name":"Nothing yet","order":2,"projects":[],"inside":[],"except":[],"folders":[],"holds":[]}]}
        """

    /// A daemon with two models on two days, one of them a year ago and more.
    private func history(_ question: History.Question) async throws -> (History, Set<String>) {
        try await Said.asking({ path in
            if path == "/v1/collections" { return Self.collections }
            if path.contains("by=project") {
                return Said.usage([Said.row(["project": "git:example.com/acme/app"]), Said.row([:])])
            }
            if path.contains("by=model") {
                return Said.usage([Said.row(["date": "2025-11-30", "model": "claude-opus-4-8"], usd: 7),
                                   Said.row(["date": "2026-12-01", "model": "claude-opus-4-8"], usd: 3),
                                   Said.row(["date": "2026-12-17", "model": "claude-sonnet-5"], usd: 2)])
            }
            if path.contains("grain=day") { return Said.usage([Said.row(["date": "2026-12-17"], sessions: 6)]) }
            return Said.usage([Said.row([:], sessions: 1234)])
        }) { try await History($0, question, now: now) }
    }

    @Test func aRangeIsCutFromTheSameDaysThatTheYearAndTheMonthsShow() async throws {
        let (history, questions) = try await history(.init(account: "a1", range: .sevenDays))
        #expect(questions == [
            "/v1/collections",
            // The months begin with the first of January, the year's grid with a Monday before it.
            "/v1/usage?from=2025-12-22&grain=day&by=model&account=a1",
            "/v1/usage?from=2025-12-22&grain=day&account=a1",
            "/v1/usage?from=2026-12-12&grain=all&account=a1",
            "/v1/usage?from=2026-12-12&grain=all&by=project&account=a1",
        ])
        let summary = try #require(history.summary)
        #expect(summary.breakdown.total == 2)
        #expect(summary.activity.slots == 7)
        #expect(summary.stats.map(\.value) == [1234.formatted(), "1", "1"])
        #expect(history.days.map(\.id) == ["2026-12-17"])
        #expect(history.year.weeks.last?[3]?.sessions == 6)
        #expect(history.months.map(\.id) == ["2026-12"])
        #expect(history.monthsCost == 5)
        #expect(history.collection == nil)
        // The one that was made last is the first.
        #expect(history.collections.map(\.name) == ["Nothing yet", "Acme"])
    }

    @Test func aLifetimeHasNoBeginningAndBeginsWithItsFirstDay() async throws {
        let (history, questions) = try await history(.init(account: nil, range: .all))
        #expect(questions.contains("/v1/usage?grain=day&by=model"))
        #expect(history.summary?.breakdown.total == 12)
        #expect(history.summary?.activity.start == "2025-11-30")
        #expect(history.days.count == 3)
        // But no chart of twelve months reaches further back.
        #expect(history.months.map(\.id) == ["2026-12"])
    }

    @Test func aCollectionIsWhatItsProjectsUsed() async throws {
        let (history, questions) = try await history(.init(account: nil, range: .all, collection: "c1"))
        #expect(history.collection == "c1")
        let usage = questions.filter { $0.hasPrefix("/v1/usage") }
        #expect(usage.count == 4)
        #expect(usage.allSatisfy {
            $0.hasSuffix("&project=git:example.com/acme/app&project=git:example.com/acme/site")
        })
    }

    /// To ask for no project would be to ask for all of them.
    @Test func oneWithoutAProjectIsEmptyAndNobodyIsAsked() async throws {
        let (history, questions) = try await history(.init(account: nil, range: .all, collection: "c2"))
        #expect(questions == ["/v1/collections"])
        #expect(history.summary == nil)
        #expect(history.months.isEmpty)
        #expect(history.year.weeks.count == 52)
    }

    @Test func oneThatIsGoneIsAllOfThem() async throws {
        let history = try await history(.init(account: nil, range: .all, collection: "c9")).0
        #expect(history.collection == nil)
        #expect(history.summary?.breakdown.total == 12)
    }
}
