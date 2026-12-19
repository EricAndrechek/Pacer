import Foundation
import SwiftData
import Testing
@testable import PacerCore
import PacerTestSandbox

/// `core/testdata/desktop/home.json` against the Swift rules: which of Claude
/// Desktop's sessions are counted, whose they are, and under which project. The
/// Rust core is tested on the same file (`core/crates/source-claude/tests/desktop.rs`),
/// so a rule changed on one side alone fails the other.
///
/// Written by hand, unlike the price and API vectors: add a file and the rows it
/// gives, then run both.
@Suite("Desktop's sessions, as the Rust core counts them")
@ScanActor
struct DesktopVectorTests {

    private struct Home {
        let login: String
        let installs: [String]
        let files: [(path: String, text: String)]
        let rows: [Row]
    }

    private struct Row: Decodable, Comparable {
        let session: String
        let account: String?
        let project: String
        let output: Int

        static func < (a: Row, b: Row) -> Bool { (a.session, a.output) < (b.session, b.output) }
    }

    private static func home() throws -> Home {
        let file = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("core/testdata/desktop/home.json")
        let object = try #require(
            try JSONSerialization.jsonObject(with: Data(contentsOf: file)) as? [String: Any])
        let files = try #require(object["files"] as? [[String: Any]]).map { file in
            let lines = try #require(file["lines"] as? [[String: Any]]).map { line in
                let data = try JSONSerialization.data(withJSONObject: line, options: .sortedKeys)
                return String(decoding: data, as: UTF8.self) + "\n"
            }
            return (path: try #require(file["path"] as? String), text: lines.joined())
        }
        let rows = try JSONSerialization.data(withJSONObject: try #require(object["rows"]))
        return Home(
            login: try #require(object["login"] as? String),
            installs: try #require(object["installs"] as? [String]),
            files: files,
            rows: try JSONDecoder().decode([Row].self, from: rows).sorted())
    }

    @Test("the same invented home folder gives the same rows")
    func sameRows() async throws {
        let home = try Self.home()
        let folder = URL(fileURLWithPath: TestSandbox.path)
            .appendingPathComponent("pacer-desktop-vectors-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: folder) }
        for file in home.files {
            let url = folder.appendingPathComponent(file.path)
            try FileManager.default.createDirectory(
                at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            try file.text.write(to: url, atomically: true, encoding: .utf8)
        }
        let config = folder.appendingPathComponent(".claude")
        try #"{"oauthAccount":{"organizationUuid":"\#(home.login)"}}"#
            .write(to: config.appendingPathComponent(".claude.json"), atomically: true, encoding: .utf8)

        let container = try PacerStore.makeInMemoryContainer()
        let context = ModelContext(container)
        context.insert(AccountActivation(
            accountId: home.login, startedAt: .distantPast, source: AccountActivation.sourceObserved))
        try context.save()
        let installs = home.installs.map { folder.appendingPathComponent($0) }
        let coordinator = ScanCoordinator(
            container: container,
            configuration: .init(costMode: .display, watcherMode: .manual, probeStatsCache: false,
                                 desktopSessions: DesktopSessionDirectory(dataDirectories: installs)),
            resolver: ClaudePathResolver(environment: ["CLAUDE_CONFIG_DIR": config.path]),
            homeDirectory: folder)
        _ = try await coordinator.runOnce()

        let rows = try ModelContext(container).fetch(FetchDescriptor<TokenSample>()).map {
            Row(session: $0.sessionId ?? "", account: $0.accountId,
                project: $0.projectPath ?? "", output: Int($0.outputTokens))
        }.sorted()
        #expect(home.rows.count == 13)
        #expect(rows == home.rows)
    }
}
