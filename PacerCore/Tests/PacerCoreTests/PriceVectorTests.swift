import Foundation
import Testing
@testable import PacerCore

/// `core/testdata/prices/` against the Swift rules (#687). The Rust core is tested
/// on the same files, so a rule or a name changed here without them would leave
/// the two showing different costs, each with its tests green.
///
/// Everything but `list.json` is written by this code. After a change to the
/// rules, or to add a case:
///
///     PACER_PRICE_VECTORS=write make test FILTER=PriceVectorTests
///
/// then read the diff: every changed line is a request that now costs something
/// else. `list.json` is a copy of the site's price file, frozen so that a new
/// price there changes nothing here. To cover newer prices, copy it again first:
///
///     cp site/public/price-history.json core/testdata/prices/list.json
@Suite("Price vectors for the Rust core")
struct PriceVectorTests {

    private static let folder = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        .appendingPathComponent("core/testdata/prices")
    private static let writing = ProcessInfo.processInfo.environment["PACER_PRICE_VECTORS"] == "write"

    @Test func everyPriceInTheListOnBothSidesOfEveryChange() throws {
        let list = try CuratedPriceHistory.decode(Data(contentsOf: Self.folder.appendingPathComponent("list.json")))
        let ledger = PriceLedger(records: list.records + list.catalog)
        try Self.settle("requests.json", PriceVector.covering(ledger).map { try $0.answered(by: ledger) })
    }

    @Test func everyRuleAboutWhichPriceApplies() throws {
        try Self.settle("rules.json", PriceRuleVector.all.map { try $0.answered() })
    }

    @Test func everySpellingOfAModelsName() throws {
        try Self.settle("names.json", PriceNameVector.all)
    }

    /// Write the file, or check that it is what writing would leave.
    private static func settle(_ file: String, _ vectors: [some Encodable]) throws {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        // One line each, so that a diff shows which ones changed.
        let lines = try vectors.map { String(decoding: try encoder.encode($0), as: UTF8.self) }
        let text = "[\n" + lines.joined(separator: ",\n") + "\n]\n"
        let url = folder.appendingPathComponent(file)
        if writing {
            try text.write(to: url, atomically: true, encoding: .utf8)
            return
        }
        let committed = try String(contentsOf: url, encoding: .utf8)
        guard committed != text else { return }
        let before = Set(committed.split(separator: "\n"))
        let changed = text.split(separator: "\n").first { !before.contains($0) } ?? "(only lines removed)"
        Issue.record("\(file) is not what the Swift rules answer now, first at: \(changed)")
    }
}
