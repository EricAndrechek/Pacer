import Foundation
import Testing

/// The plugin for agents as Claude Code gets it from this repository: `pacer@pacer`, as people have
/// had it since 0.8. What is in it is tested where it is (`core/plugins/tests`, and
/// `core/crates/pacer/tests/skill.rs`).
@Suite("The plugin that this repository lists")
struct AgentsPluginTests {
    private static let root = URL(filePath: #filePath)
        .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()

    private static func json(_ path: String) throws -> [String: Any] {
        let text = try Data(contentsOf: root.appending(path: path))
        return try #require(try JSONSerialization.jsonObject(with: text) as? [String: Any])
    }

    @Test func theNameThatPeopleHaveLeadsToThePlugin() throws {
        let market = try Self.json(".claude-plugin/marketplace.json")
        let entries = try #require(market["plugins"] as? [[String: Any]])
        #expect(market["name"] as? String == "pacer")
        #expect(entries.map { $0["name"] as? String } == ["pacer"])
        let folder = try #require(entries.first?["source"] as? String)
        let files = FileManager.default
        for file in [".claude-plugin/plugin.json", "hooks/hooks.json", "skills/pacer/SKILL.md"] {
            #expect(files.fileExists(atPath: Self.root.appending(path: "\(folder)/\(file)").path), "\(file)")
        }
        #expect(files.isExecutableFile(atPath: Self.root.appending(path: "\(folder)/skills/pacer/pacer").path))
    }

    /// Claude Code looks for a new copy only when the version is another one, so a release that
    /// forgets it leaves everybody with the plugin of before.
    @Test func itsVersionIsThatOfTheNewestNotes() throws {
        let plugin = try Self.json("core/plugins/claude-agents/.claude-plugin/plugin.json")
        let notes = try FileManager.default.contentsOfDirectory(
            atPath: Self.root.appending(path: "docs/release-notes").path)
        let versions = notes.filter { $0.hasSuffix(".md") }.map { $0.dropLast(3).split(separator: ".").map { Int($0) } }
        let newest = versions.filter { !$0.contains(nil) }.map { $0.compactMap(\.self) }
            .max { $0.lexicographicallyPrecedes($1) }
        let name = try #require(newest).map(String.init).joined(separator: ".")
        #expect(plugin["version"] as? String == name, "set it to \(name), with the notes")
    }
}
