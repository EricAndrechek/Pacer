import Foundation
import PacerClient
import PacerCore
@testable import PacerFeed
import PacerTestSandbox
import PacerUI
import Testing

@Suite struct ModelsUsedTests {
    private func models(_ rows: [String], range: TimeRange = .sevenDays) async throws -> (ModelsUsed, Set<String>) {
        try await Said.asking({ _ in Said.usage(rows) }) {
            try await ModelsUsed($0, .init(account: nil, range: range), now: Said.morning(2026, 12, 18))
        }
    }

    private let rows = [
        Said.row(["date": "2026-12-17", "model": "claude-opus-4-8"], usd: 3, output: 10),
        Said.row(["date": "2026-12-17", "model": "claude-opus-5"], usd: nil, output: 510, unpriced: 1),
        Said.row(["date": "2026-12-18", "model": "claude-opus-4-8"], usd: 1, output: 10),
        Said.row(["date": "2026-12-18", "model": "claude-sonnet-5"], usd: 2, output: 20),
    ]

    @Test func eachModelWithItsDaysAndWhenItWasUsedLast() async throws {
        let (used, questions) = try await models(rows)
        #expect(questions == ["/v1/usage?from=2026-12-12&grain=day&by=model"])
        let split = used.split(.none)
        #expect(split.rows.map(\.label) == ["Opus 4.8", "Sonnet 5", "Opus 5"])
        #expect(split.rows.map(\.cost) == [4, 2, 0])
        #expect(split.rows.map(\.extra.activeDays) == [2, 1, 1])
        #expect(split.rows.map(\.extra.lastSeen) == ["2026-12-18", "2026-12-18", "2026-12-17"])
        #expect(split.rows.map(\.pricePendingModels) == [[], [], ["claude-opus-5"]])
    }

    @Test func aClassIsAllItsVersionsAsOne() async throws {
        let split = try await models(rows).0.split(.family)
        #expect(split.rows.map(\.label) == ["Opus", "Sonnet"])
        #expect(split.rows.map(\.subtitle) == ["2 versions", "1 version"])
        #expect(split.rows.map(\.tokens.all) == [800, 110])
        #expect(split.rows.map(\.extra.model) == ["", ""])
        #expect(split.rows.map(\.color) == [PacerModelPalette.classColor(.opus), PacerModelPalette.classColor(.sonnet)])
    }

    @Test func theTrendIsInTheOrderOfTimeAndADayHasItsModelsTheMostUsedFirst() async throws {
        let trend = try await models(rows).0.byModel.trend
        #expect(trend.marks.map(\.id) == [
            "2026-12-17|Opus 4.8", "2026-12-17|Opus 5", "2026-12-18|Opus 4.8", "2026-12-18|Sonnet 5"])
        #expect(trend.days["2026-12-17"]?.tokens == 700)
        #expect(trend.days["2026-12-17"]?.parts.map(\.name) == ["Opus 5", "Opus 4.8"])
        #expect(trend.names == ["Opus 4.8", "Opus 5", "Sonnet 5"])
        #expect(trend.colors == trend.names.map(pacerModelColor))
    }

    @Test func allOfTheTimeHasNoBeginning() async throws {
        let (used, questions) = try await models([], range: .all)
        #expect(questions == ["/v1/usage?grain=day&by=model"])
        #expect(used.byModel.rows.isEmpty)
    }
}
