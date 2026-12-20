import Foundation
import PacerClient
import PacerCore
@testable import PacerFeed
import PacerTestSandbox
import PacerUI
import Testing

@Suite struct HeatmapTests {
    /// A Friday.
    private let now = Said.morning(2026, 12, 18)

    private func heatmap(days: [String] = [], sessions: [String] = []) async throws -> Heatmap {
        let rows = { (said: [String]) in
            try await Said.asking({ _ in Said.usage(said) }) { try await $0.usage(UsageQuestion()).rows }.0
        }
        return Heatmap(days: try await rows(days), sessions: try await rows(sessions), now: now)
    }

    @Test func aYearOfWeeksThatEndsToday() async throws {
        let year = try await heatmap()
        #expect(year.weeks.count == 52)
        #expect(year.weeks.allSatisfy { $0.count == 7 })
        #expect(year.weeks.first?.first??.id == "2025-12-22")
        #expect(DayKey.of(Heatmap.firstDay(now: now)) == "2025-12-22")
        #expect(year.weeks.last?.map { $0?.id } == [
            "2026-12-14", "2026-12-15", "2026-12-16", "2026-12-17", "2026-12-18", nil, nil])
        #expect(year.scale(.cost) == Heatmap.Scale())
    }

    /// The last two weeks of December and the first of January are within three.
    @Test func twoMonthsThatWouldStandOnEachOtherAreOne() async throws {
        let months = try await heatmap().months
        #expect(months.count == 52)
        #expect(months.prefix(3) == [nil, nil, "Jan"])
        #expect(months.compactMap { $0 }.count == 12)
    }

    @Test func aDayHasWhatAllModelsUsedAndItsSessionsOnce() async throws {
        let year = try await heatmap(
            days: [Said.row(["date": "2026-12-17", "model": "a"], usd: 2, sessions: 3),
                   Said.row(["date": "2026-12-17", "model": "b"], usd: 1.5, sessions: 3)],
            sessions: [Said.row(["date": "2026-12-17"], sessions: 4)])
        let day = try #require(year.weeks.last?[3])
        #expect([day.cost, Double(day.tokens), Double(day.sessions)] == [3.5, 200, 4])
        #expect(year.scale(.sessions) == Heatmap.Scale(cap: 4, total: 4, days: 1))
    }

    /// And nothing is said of a day that is not drawn any more.
    @Test func aModelWithoutAPriceIsMissingInItsSum() async throws {
        let year = try await heatmap(
            days: [Said.row(["date": "2026-12-17", "model": "a"], usd: 2),
                   Said.row(["date": "2026-12-16", "model": "claude-nimbus-1"], unpriced: 2),
                   Said.row(["date": "2025-12-01", "model": "claude-cirrus-1"], unpriced: 1)])
        #expect(year.pricePendingModels == ["claude-nimbus-1"])
        #expect(try await heatmap(days: [Said.row(["date": "2026-12-17"], usd: 2)]).pricePendingModels.isEmpty)
    }

    /// One day in twenty is above the strongest colour's beginning.
    @Test func aSingleBigDayDoesNotMakeTheOthersPale() async throws {
        let days = (1...20).map { day in
            Said.row(["date": String(format: "2026-11-%02d", day)], usd: day == 20 ? 1000 : Double(day))
        }
        let scale = try await heatmap(days: days).scale(.cost)
        #expect(scale.cap == 19)
        #expect(scale.days == 20)
        #expect([0, 1, 5, 18, 1000].map(scale.level) == [0, 1, 2, 5, 5])
    }
}

@Suite struct TopDaysTests {
    @Test func aDayIsOneRowOfAllItsModels() async throws {
        let said = [Said.row(["date": "2026-12-17", "model": "claude-opus-5"], usd: 2),
                    Said.row(["date": "2026-12-18", "model": "claude-opus-5"], usd: 5),
                    Said.row(["date": "2026-12-17", "model": "new"], usd: nil, unpriced: 1)]
        let days = try await Said.asking({ _ in Said.usage(said) }) {
            ModelUsageRow.days(try await $0.usage(UsageQuestion()).rows)
        }.0
        #expect(days.map(\.id) == ["2026-12-17", "2026-12-18"])
        #expect(days.map(\.cost) == [2, 5])
        #expect(days.map(\.tokens.all) == [200, 100])
        #expect(days.map(\.pricePendingModels) == [["new"], []])
        let byDate = PacerUsageSort(TopDaysSort.date.column, descending: true)
        #expect(days.sortedForUsageTable(byDate).map(\.id) == ["2026-12-18", "2026-12-17"])
    }

    @Test func theStoredSortsCarryOverAndEachIsAColumn() {
        #expect(TopDaysSort(rawValue: "date") == .date)
        #expect(TopDaysSort(rawValue: "tokens") == .tokens)
        #expect(TopDaysSort(rawValue: "cost") == .cost)
        #expect(TopDaysSort(stored: "writeShare") == .hitRate)
        #expect(TopDaysSort(stored: "nonsense") == .cost)
        for sort in TopDaysSort.allCases { #expect(TopDaysSort(column: sort.column) == sort) }
        #expect(Set(TopDaysSort.allCases.map(\.column)) == Set(UsageColumn.allCases))
    }
}
