import Foundation
import Testing
@testable import PacerCore

/// The rules are the cases in `core/testdata/git-remotes.json`, which the Rust
/// core reads too (#681).
@Suite("Git remote addresses")
struct GitRemoteAddressTests {
    struct Case: Decodable, Sendable, CustomTestStringConvertible {
        let why: String
        let address: String
        let normalized: String?
        var testDescription: String { why }
    }

    static let cases: [Case] = {
        // The repository root, from this file (PacerCore/Tests/PacerCoreTests/).
        let repo = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
        let file = repo.appendingPathComponent("core/testdata/git-remotes.json")
        return (try? JSONDecoder().decode([Case].self, from: Data(contentsOf: file))) ?? []
    }()

    @Test func theSharedCasesAreRead() {
        #expect(Self.cases.count > 50)
    }

    @Test("the shared cases", arguments: cases)
    func shared(_ one: Case) {
        #expect(GitRemoteAddress.normalized(one.address) == one.normalized)
    }

    /// Stored addresses are normalised again when they are read, and by the
    /// one-time rewrite if it ever runs twice.
    @Test func normalisingTwiceChangesNothing() {
        for address in Self.cases.compactMap(\.normalized) {
            #expect(GitRemoteAddress.normalized(address) == address)
        }
    }

    /// Which color seeds have to be rewritten. The others keep their exact
    /// text, or the project would change color.
    @Test func onlyAnAddressThatCanHoldACredentialCountsAsOne() {
        for harmless in ["git@git.example.com:acme/api.git", "alice@box.example:api.git",
                         "https://git.example.com/acme/api.git", "ssh://git@git.example.com:2222/acme/api.git",
                         "git.example.com/acme/api", "/Users/alice/code/api"] {
            #expect(!GitRemoteAddress.mayHoldCredentials(harmless), "\(harmless)")
        }
        for one in Self.cases where one.why.hasPrefix("secret") {
            #expect(GitRemoteAddress.mayHoldCredentials(one.address), "\(one.address)")
        }
    }
}
