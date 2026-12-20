import Foundation
import PacerClient
import PacerCore
@testable import PacerFeed
import PacerTestSandbox
import PacerUI
import Testing

/// The rows that tables, donuts and charts are made of, of answers that the Rust tests check too
/// (`core/crates/pacer/tests/screens`).
@Suite struct UsageRowsTests {
    private func usage(_ answer: String) async throws -> Usage {
        let daemon = FakeDaemon { $0.answer(body: answer) }
        defer { daemon.stop() }
        return try await PacerClient(socket: daemon.socket).usage(UsageQuestion())
    }

    private func recorded(_ name: String) async throws -> Usage {
        try await usage(Recorded.text(name))
    }

    @Test func aSessionHasItsModelItsProjectAndWhatItUsedInThatTime() async throws {
        let rows = try await recorded("usage-of-sessions.json").sessionRows
        let busy = try #require(rows.first { $0.id == "s-busy" })
        #expect(busy.cost == 0.404489)
        #expect(busy.tokens.all == 106 + 3860 + 668_000 + 6100 + 13000)
        #expect(abs(busy.costParts.total - busy.cost) < 1e-9)
        #expect(busy.extra.projectName != Usage.unknown)
        #expect(busy.extra.duration == 5 * 3600 + 53 * 60)
    }

    @Test func oneThatNobodyKnowsThePriceOfHasTheMarkAndAProjectWithoutANameSaysSo() async throws {
        let row = { (what: String, more: String) in
            """
            {\(what)"requests":2,"sessions":1,"input":10,"output":5,"cacheRead":0,"cacheCreation5m":0,
            "cacheCreation1h":0,"inputMixed":100,"unpriced":2\(more)}
            """
        }
        let answer = { (rows: [String]) in
            #"{"generatedAt":"2026-10-15T20:00:00Z","rows":[\#(rows.joined(separator: ","))]}"#
        }
        let model = try #require(try await usage(answer([row(#""model":"claude-opus-5","#, "")])).modelRows.first)
        #expect(model.pricePendingModels == ["claude-opus-5"])
        #expect(model.label == "Opus 5")
        #expect(model.tokens.all == 115)

        let projects = try await usage(answer([row("", "")])).projectRows
        #expect(projects.map(\.label) == ["(unknown)"])
        #expect(projects.map(\.extra.sessions) == [1])
    }

    /// Asked by project or by session, nobody is told whose price is missing, but the sum is as low.
    @Test func everySumThatMissesAPriceHasTheMark() async throws {
        func answer(_ what: String, unpriced: Int) -> String {
            #"""
            {"generatedAt":"2026-10-15T20:00:00Z","rows":[{\#(what),"firstAt":"2026-10-15T19:00:00Z",
            "lastAt":"2026-10-15T19:30:00Z","requests":2,"sessions":1,"input":10,"output":5,"cacheRead":0,
            "cacheCreation5m":0,"cacheCreation1h":0,"unpriced":\#(unpriced)}]}
            """#
        }
        for (unpriced, pending) in [(0, []), (1, [PacerPricePending.unnamed])] {
            #expect(try await usage(answer(#""project":"p""#, unpriced: unpriced)).projectRows.map(\.pricePendingModels) == [pending])
            #expect(try await usage(answer(#""subfolder":"app""#, unpriced: unpriced)).subfolderRows.map(\.pricePendingModels) == [pending])
            #expect(try await usage(answer(#""session":"s""#, unpriced: unpriced)).sessionRows.map(\.pricePendingModels) == [pending])
            let days = try await usage(answer(#""date":"2026-10-15""#, unpriced: unpriced))
            let now = Date(timeIntervalSince1970: 1_792_065_600)
            #expect(PacerSummaryModel.days(days.rows, from: nil, stats: [], now: now)?.pricePendingModels == pending)
            #expect(PacerSummaryModel.hours(days.rows, stats: [], now: now).pricePendingModels == pending)
        }
        let byModel = try await usage(answer(#""date":"2026-10-15","model":"claude-saga-5""#, unpriced: 1))
        #expect(byModel.dayBuckets.pricePendingModels == ["claude-saga-5"])
    }

    @Test func theMarkSaysWhichModelsAndDoesWithoutThem() {
        #expect(PacerPricePending.help([]) == nil)
        #expect(PacerPricePending.help(["claude-opus-5", PacerPricePending.unnamed])?.hasPrefix("No price yet for Opus 5;") == true)
        #expect(PacerPricePending.help([PacerPricePending.unnamed])?.hasPrefix("Part of this has no price yet") == true)
    }
}
