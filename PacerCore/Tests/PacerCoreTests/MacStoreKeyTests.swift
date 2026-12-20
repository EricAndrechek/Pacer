import Foundation
import Testing
@testable import PacerCore

/// `TokenSample.dedupKey` is what the Rust core takes the app's old store in by
/// (`core/docs/import-mac.md`): the number after `#` has to count the model calls of
/// an answer as the core's own reader does, or one call would be two requests there.
/// The cases are in `core/testdata/mac-store/keys.json`, which the core's tests read too.
@Suite("Keys that the core takes in")
struct MacStoreKeyTests {
    struct Kept: Equatable {
        let key: String?
        let model: String?
        let output: Int?
    }

    @Test func theSharedCases() throws {
        // The repository root, from this file (PacerCore/Tests/PacerCoreTests/).
        let repo = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
        let data = try Data(contentsOf: repo.appendingPathComponent("core/testdata/mac-store/keys.json"))
        let cases = try #require(JSONSerialization.jsonObject(with: data) as? [[String: Any]])
        #expect(cases.count >= 9)
        for one in cases {
            let why = one["why"] as? String ?? ""
            let line = try JSONSerialization.data(withJSONObject: #require(one["line"]))
            let kept = try #require(one["kept"] as? [[String: Any]]).map {
                Kept(key: $0["key"] as? String, model: $0["model"] as? String, output: $0["output"] as? Int)
            }
            let entries = JSONLLineParser.parseAll(line: line).map {
                Kept(key: $0.dedupKey, model: $0.model, output: Int($0.breakdown.outputTokens))
            }
            #expect(entries == kept, "\(why)")
        }
    }
}
