import Foundation
import PacerClient

/// The answers that the Rust tests write down and check (`core/crates/pacer/tests/screens`).
enum Recorded {
    static func text(_ name: String) throws -> String {
        let screens = URL(filePath: #filePath).appending(path: "../../../../core/crates/pacer/tests/screens")
        return try String(contentsOf: screens.standardizedFileURL.appending(path: name), encoding: .utf8)
    }

    /// One made up, read as the client reads it.
    static func read<Answer: Decodable>(_ text: String) throws -> Answer {
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        return try decoder.decode(Answer.self, from: Data(text.utf8))
    }

    static func list(_ words: [String]) -> String {
        "[" + words.map { "\"\($0)\"" }.joined(separator: ",") + "]"
    }
}
