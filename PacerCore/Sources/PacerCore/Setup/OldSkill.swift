import Foundation

/// What Pacer 0.9 put into Claude Code for agents: a copy of a skill in `~/.claude/skills/pacer`,
/// or a plugin from GitHub. The plugin `pacer-agents`, which the program adds, has its place.
///
/// The copy stays until somebody takes it away in Settings: other instructions of theirs can name
/// its files. Until then its `pacer` leads to this app's program, as it did with every update, and
/// its texts are this app's too (`SkillCopy`). It leads to `pacer-gate`, which answers a gate and a
/// status itself and starts the whole program for every other command, so a link of an earlier
/// build that leads to `pacerd` is moved over here: setup or the app does it, nothing else writes
/// to `~/.claude`.
public struct OldSkill: Sendable {
    let copy: URL
    let settings: URL

    private static let record = ".pacer-install.json"
    private static let plugin = "pacer@pacer"
    private static let oldProgram = "/Contents/Helpers/PacerCLI.app/Contents/MacOS/pacer"

    public init(claude: URL = URL.homeDirectory.appending(path: ".claude")) {
        copy = claude.appending(path: "skills/pacer")
        settings = claude.appending(path: "settings.json")
    }

    /// Whether agents had one of the two.
    public var isThere: Bool { hasCopy || hasPlugin }

    /// One that Pacer made, and not a skill of the same name that is somebody's own.
    public var hasCopy: Bool {
        FileManager.default.fileExists(atPath: copy.appending(path: Self.record).path)
    }

    public var hasPlugin: Bool {
        guard let text = try? Data(contentsOf: settings),
              let all = try? JSONSerialization.jsonObject(with: text) as? [String: Any],
              let plugins = all["enabledPlugins"] as? [String: Any] else { return false }
        return plugins[Self.plugin] as? Bool == true
    }

    /// At each launch. Only a link that leads to a Pacer is changed.
    /// `gate` is the app's `pacer-gate`. A link to 0.9's command or to the whole program (`pacerd`)
    /// is moved to it; one to the gate already is kept to this app.
    public func follow(_ gate: URL) throws {
        let link = copy.appending(path: "pacer")
        guard hasCopy, let target = try? FileManager.default.destinationOfSymbolicLink(atPath: link.path),
              target.hasSuffix(Self.oldProgram) || target.hasSuffix("/" + BackgroundAgent.programPath)
                || target.hasSuffix("/" + BackgroundAgent.gatePath) else { return }
        // The link itself, not a pair: the skill's folder has no `pacer-gate` of its own.
        try ProgramLink.keep(gate, at: link)
    }

    /// Takes away what Pacer put there, by its own record of it, and the folder if nothing else is
    /// in it.
    public func removeCopy() throws {
        struct Record: Decodable { let files: [String: String] }
        let files = FileManager.default
        let record = copy.appending(path: Self.record)
        let ours = try JSONDecoder().decode(Record.self, from: Data(contentsOf: record)).files.keys
        for name in ours where !name.split(separator: "/").contains("..") {
            try remove(copy.appending(path: name))
        }
        let link = copy.appending(path: "pacer")
        if (try? files.destinationOfSymbolicLink(atPath: link.path)) != nil { try files.removeItem(at: link) }
        try remove(record)
        if try files.contentsOfDirectory(atPath: copy.path).isEmpty { try files.removeItem(at: copy) }
    }

    private func remove(_ file: URL) throws {
        guard FileManager.default.fileExists(atPath: file.path) else { return }
        try FileManager.default.removeItem(at: file)
    }
}
