import CryptoKit
import Foundation

/// The skill for agents that Pacer 0.9 copied into `~/.claude/skills/pacer` when it was asked to.
/// It is in a plugin now, and nothing puts a copy there any more. One that is there goes on saying
/// what the program does, as with every update before: it stays until somebody takes it away, since
/// instructions of their own can name its files.
///
/// Files that Pacer wrote and nobody changed are Pacer's to renew, and no others.
public struct SkillCopy: Sendable {
    /// The skill in the app.
    let source: URL
    let copy: URL
    let version: String

    /// What 0.9 wrote down beside them: the hash of each file, as it wrote it.
    private static let record = ".pacer-install.json"
    /// In the app it is a script that looks for the program. In a copy it is a link to it.
    private static let program = "pacer"

    private struct Record: Codable {
        var version: String
        var files: [String: String]
    }

    public init(source: URL, copy: URL, version: String) {
        self.source = source
        self.copy = copy
        self.version = version
    }

    /// Nothing for an app without the skill in it, as from `swift build`.
    public static func ofTheApp(_ app: Bundle = .main) -> SkillCopy? {
        guard let source = app.resourceURL?.appending(path: "skills/pacer"),
              FileManager.default.fileExists(atPath: source.appending(path: "SKILL.md").path) else { return nil }
        let version = app.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String
        return SkillCopy(source: source, copy: URL.homeDirectory.appending(path: ".claude/skills/pacer"),
                         version: version ?? "")
    }

    /// Whether something was written.
    @discardableResult
    public func renew() throws -> Bool {
        let file = copy.appending(path: Self.record)
        guard let text = try? Data(contentsOf: file),
              var record = try? JSONDecoder().decode(Record.self, from: text) else { return false }
        let new = try texts()
        let hashes = new.mapValues(Self.hash)
        // One that has the new text already was written by a run that did not get to its end.
        let isOurs = record.files.allSatisfy { name, hash in
            let now = (try? Data(contentsOf: copy.appending(path: name))).map(Self.hash)
            return now == hash || (now != nil && now == hashes[name])
        }
        // What is not in the record is somebody's own file, with a name that we use now.
        let isFree = new.keys.allSatisfy { name in
            record.files[name] != nil || !FileManager.default.fileExists(atPath: copy.appending(path: name).path)
        }
        guard isOurs, isFree, !hashes.allSatisfy({ record.files[$0.key] == $0.value }) else { return false }
        for (name, text) in new { try text.write(to: copy.appending(path: name), options: .atomic) }
        // Files that are in the skill no more stay, with their place in the record: somebody can
        // have a script that starts `pace-guard.sh`, and it still works.
        record.files.merge(hashes) { $1 }
        record.version = version
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
        try encoder.encode(record).write(to: file, options: .atomic)
        return true
    }

    private func texts() throws -> [String: Data] {
        let names = try FileManager.default.contentsOfDirectory(atPath: source.path)
        let ours = names.filter { !$0.hasPrefix(".") && $0 != Self.program }
        return try Dictionary(uniqueKeysWithValues: ours.map { ($0, try Data(contentsOf: source.appending(path: $0))) })
    }

    private static func hash(_ text: Data) -> String {
        SHA256.hash(data: text).map { String(format: "%02x", $0) }.joined()
    }
}
