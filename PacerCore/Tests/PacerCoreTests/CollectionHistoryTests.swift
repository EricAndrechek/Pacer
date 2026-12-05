import Foundation
import SwiftData
import Testing
@testable import PacerCore

/// The scoped History tab's data (#200): a collection's days are the sum of
/// its member projects' `ProjectDailyAggregate` rows, split by model.

private func breakdown(_ tokens: Int64, _ cost: Double) -> CostBreakdown {
    CostBreakdown(
        cost: CostComponents(input: cost, output: 0, cacheRead: 0, cacheWrite5m: 0, cacheWrite1h: 0),
        tokens: TokenBreakdown(inputTokens: tokens, outputTokens: 0, cacheReadTokens: 0,
                               cacheCreation5mTokens: 0, cacheCreation1hTokens: 0))
}

private func projectDay(_ path: String, _ date: String,
                        _ models: [String: CostBreakdown]) -> ProjectDailyAggregate {
    let total = models.values.reduce(CostBreakdown.zero) { var s = $0; s += $1; return s }
    let row = ProjectDailyAggregate(
        projectPath: path, date: date,
        inputTokens: total.tokens.inputTokens, totalCostUSD: total.total,
        modelCount: models.count,
        lastActive: Date(timeIntervalSince1970: 1_750_000_000),
        modelBreakdownJSON: ProjectModelBreakdowns.encode(models))
    row.costComponents = total.cost
    return row
}

@Test func collectionDailyTotalIsTheSumOfItsProjectsRows() {
    let rows: [any ProjectDailyReadable] = [
        projectDay("/p/a", "2026-06-01", ["opus": breakdown(100, 1.0), "sonnet": breakdown(50, 0.25)]),
        projectDay("/p/b", "2026-06-01", ["opus": breakdown(10, 0.5)]),
        projectDay("/p/a", "2026-06-02", ["sonnet": breakdown(7, 0.125)]),
        projectDay("/p/outside", "2026-06-01", ["opus": breakdown(9999, 99)]),
    ]
    let daily = CollectionHistory.dailyRows(from: rows, members: ["/p/a", "/p/b"])

    // Per day, the sum over models equals the sum of the members' project rows.
    for day in ["2026-06-01", "2026-06-02"] {
        let fromDaily = daily.filter { $0.date == day }.reduce(0.0) { $0 + $1.totalCostUSD }
        let fromProjects = rows.filter { $0.date == day && ["/p/a", "/p/b"].contains($0.projectPath) }
            .reduce(0.0) { $0 + $1.totalCostUSD }
        #expect(abs(fromDaily - fromProjects) < 1e-9)
    }
    #expect(daily.first { $0.date == "2026-06-01" && $0.model == "opus" }?.inputTokens == 110)
    // Not a member: not counted.
    #expect(daily.reduce(Int64(0)) { $0 + $1.inputTokens } == 167)
}

@Test func rowWithoutASplitStillCountsUnderUnknownModel() {
    let row = ProjectDailyAggregate(
        projectPath: "/p/a", date: "2026-06-01", inputTokens: 40, totalCostUSD: 2,
        lastActive: Date(timeIntervalSince1970: 1_750_000_000))
    row.costComponents = CostComponents(input: 2, output: 0, cacheRead: 0, cacheWrite5m: 0, cacheWrite1h: 0)
    let daily = CollectionHistory.dailyRows(from: [row], members: ["/p/a"])
    #expect(daily.count == 1)
    #expect(daily[0].model == CollectionHistory.unknownModel)
    #expect(daily[0].totalCostUSD == 2 && daily[0].inputTokens == 40)
}

@Test func loadResolvesTheCollectionAndSumsItsProjects() throws {
    let container = try PacerStore.makeInMemoryContainer()
    let ctx = ModelContext(container)
    ctx.insert(projectDay("/p/a", "2026-06-01", ["opus": breakdown(100, 1.0)]))
    ctx.insert(projectDay("/p/b", "2026-06-01", ["opus": breakdown(10, 0.5)]))
    ctx.insert(projectDay("/q/c", "2026-06-01", ["opus": breakdown(1, 5)]))
    let c = ProjectCollection(name: "P", rules: ["/p"])
    ctx.insert(c)
    try ctx.save()

    let data = CollectionHistory.load(
        container: container, collectionId: c.id, accountId: nil, since: nil)
    #expect(data.members == ["/p/a", "/p/b"])
    #expect(abs(data.rows.reduce(0.0) { $0 + $1.totalCostUSD } - 1.5) < 1e-9)
    #expect(Set(data.projectDays.map(\.path)) == ["/p/a", "/p/b"])
    // A different scope is a different key: a late read for another
    // collection cannot be mistaken for this one.
    #expect(data.key.collectionId == c.id)
}

/// History draws a read only while its key equals the current selection, which
/// is what makes a scope switch on an idle machine (no scan, no write) show the
/// new scope's numbers rather than the old: any one input differing misses.
@Test func readKeyMissesOnAnyChangedInput() {
    let base = CollectionHistoryData.Key(collectionId: "a", accountId: nil, since: "2026-01-01")
    #expect(base == .init(collectionId: "a", accountId: nil, since: "2026-01-01"))
    #expect(base != .init(collectionId: "b", accountId: nil, since: "2026-01-01"))
    #expect(base != .init(collectionId: "a", accountId: "acct", since: "2026-01-01"))
    #expect(base != .init(collectionId: "a", accountId: nil, since: nil))
}
