import Foundation
import PacerCore
import Testing
@testable import PacerPace

/// The committed gate vectors against the Swift rules (#691). The Rust core is
/// tested on the same files, so a rule changed here without them would leave
/// the two CLIs pausing differently, each with its tests green.
///
/// After a change to the rules, or to add a vector (write its inputs, leave
/// out `expect`):
///
///     PACER_GATE_VECTORS=write make test FILTER=GateVectorTests
///
/// then read the diff: every changed `expect` is a changed promise.
@Suite("Gate vectors for the Rust core")
struct GateVectorTests {

    private static let root = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
    private static let folder = root.appendingPathComponent("core/testdata/gate")
    private static let writing = ProcessInfo.processInfo.environment["PACER_GATE_VECTORS"] == "write"
    private static let burnFile = "burn.json"

    static let files: [String] = ((try? FileManager.default.contentsOfDirectory(atPath: folder.path)) ?? [])
        .filter { $0.hasSuffix(".json") && $0 != burnFile }.sorted()

    private static func load(_ file: String) throws -> GateVectorFile {
        try GateVectorText.decode(GateVectorFile.self, from: Data(contentsOf: folder.appendingPathComponent(file)))
    }

    @Test(arguments: files)
    func theSwiftRulesStillAnswerTheCommittedVectors(_ file: String) throws {
        var answered = try Self.load(file)
        for index in answered.vectors.indices {
            let committed = answered.vectors[index]
            let vector = try GateVectorRun.answered(committed)
            answered.vectors[index] = vector
            guard !Self.writing else { continue }
            for (step, (new, old)) in zip(vector.steps, committed.steps).enumerated() where new.expect != old.expect {
                Issue.record("""
                    \(vector.name) (\(vector.rule): \(vector.proves)) step \(step), `\(old.args.joined(separator: " "))`
                    committed \(try old.expect.map(GateVectorText.render) ?? "nothing")
                    Swift now \(try GateVectorText.render(new.expect))
                    """)
            }
        }
        try Self.settle(answered, file)
    }

    @Test func theSwiftBurnStillMatchesTheCommittedVectors() throws {
        let url = Self.folder.appendingPathComponent(Self.burnFile)
        var answered = try GateVectorText.decode(BurnVectorFile.self, from: Data(contentsOf: url))
        for index in answered.vectors.indices {
            let committed = answered.vectors[index]
            answered.vectors[index].expect = try Self.burn(committed)
            if !Self.writing { #expect(answered.vectors[index].expect == committed.expect, "\(committed.name)") }
        }
        try Self.settle(answered, Self.burnFile)
    }

    private static func burn(_ vector: BurnVector) throws -> BurnVector.Expect {
        let now = GateVectorRun.start
        let readings = try vector.readings.map { r in
            RecentBurn.Reading(at: now.addingTimeInterval(-(try #require(r[0]))), percent: try #require(r[1]),
                               resetsAt: r[2].map(now.addingTimeInterval))
        }
        let duration = PaceRules.cycleLength(identity: vector.window)
        // Six places: the last bits of a division are nobody's rule.
        func short(_ value: Double?) -> Double? { value.map { ($0 * 1_000_000).rounded() / 1_000_000 } }
        return BurnVector.Expect(
            halfHourBurn: short(RecentBurn.percentPerHour(readings: readings, now: now, duration: duration)),
            tenMinuteBurn: short(RecentBurn.shortTermPercentPerHour(readings: readings, now: now, duration: duration)),
            readFor: short(RecentBurn.coverageSeconds(readings: readings, now: now, duration: duration)))
    }

    /// Write the file, or check that its text is what writing would leave:
    /// that also catches a misspelled key, which decoding drops in silence.
    private static func settle<T: Encodable>(_ answered: T, _ file: String) throws {
        let url = folder.appendingPathComponent(file), text = try GateVectorText.render(answered)
        if writing {
            try text.write(to: url, atomically: true, encoding: .utf8)
        } else if try String(contentsOf: url, encoding: .utf8) != text {
            Issue.record("\(file) is not as the generator writes it: a stale `expect`, a key it does not know, or a hand edit")
        }
    }

    @Test func everyRuleInTheSpecificationHasAVector() throws {
        let vectors = try Self.files.flatMap { try Self.load($0).vectors }
        let burns = try GateVectorText.decode(
            BurnVectorFile.self, from: Data(contentsOf: Self.folder.appendingPathComponent(Self.burnFile))).vectors
        let names = vectors.map(\.name) + burns.map(\.name)
        #expect(Set(names).count == names.count, "two vectors share a name")

        let spec = try String(contentsOf: Self.root.appendingPathComponent("core/docs/gate.md"), encoding: .utf8)
        func ids(_ pattern: String) throws -> Set<String> {
            let regex = try NSRegularExpression(pattern: pattern, options: .anchorsMatchLines)
            return Set(regex.matches(in: spec, range: NSRange(spec.startIndex..., in: spec))
                .compactMap { Range($0.range(at: 1), in: spec).map { String(spec[$0]) } })
        }
        // `| L1 |` opens a rule's row and `- **Q1` a question. The H rules, of work that waits for
        // spare capacity, are the core's alone: this program never reads `spare`, so it has no
        // answer to write down, and the core tests each of them itself (`gate/tests/spare.rs`).
        let rules = try ids(#"^\| ([A-GI-Z]\d+) \|"#), questions = try ids(#"^- \*\*(Q\d+)"#)
        #expect(rules == Set(vectors.map(\.rule) + burns.map(\.rule)))
        #expect(Set(vectors.compactMap(\.doubt)).isSubset(of: questions))
    }
}
