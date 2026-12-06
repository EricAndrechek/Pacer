import Foundation

/// Pacer's Claude Code plugin (#132): the same skill `ClaudeSkillInstaller`
/// copies into `~/.claude/skills`, delivered the way Claude Code distributes
/// skills. The repo is the marketplace (`.claude-plugin/marketplace.json`),
/// `Skills/` is the plugin, and a `SessionStart` hook loads `pacing.md` into
/// every session in place of the line users paste into `CLAUDE.md`.
///
/// **Pacer never installs it.** Installing writes `enabledPlugins` and
/// `extraKnownMarketplaces` into `~/.claude/settings.json`, which is the
/// user's file (AGENTS.md: never write it without a confirmation per write),
/// and Claude Code has its own installer for it. Settings shows the one
/// command that runs that installer. This type only reads what Claude Code
/// recorded, so it can say whether the plugin is there and what to do about a
/// copy that is still installed beside it.
public struct ClaudePlugin: Sendable {

    /// The plugin's name, in `marketplace.json` and `plugin.json` alike. Its
    /// skill is `pacer:pacer`.
    public static let pluginName = "pacer"
    /// The marketplace's `name` in `.claude-plugin/marketplace.json`.
    public static let marketplaceName = "pacer"
    /// What `enabledPlugins` and `installed_plugins.json` key it by.
    public static var pluginId: String { "\(pluginName)@\(marketplaceName)" }
    /// Where the marketplace lives: this repository, on GitHub.
    public static let marketplaceRepo = "EricAndrechek/Pacer"

    /// The one command that installs it: adds the marketplace when it is not
    /// there yet, then installs from it (plugins/cli-reference.md, `plugin
    /// install --marketplace`). Run by the user, in their shell.
    public static var installCommand: String {
        "claude plugin install \(pluginName) --marketplace \(marketplaceRepo)"
    }

    /// Third-party marketplaces do not auto-update unless the user turns it on
    /// (plugins/install.md), so a plugin older than this app gets this.
    public static var updateCommand: String { "claude plugin update \(pluginId)" }

    /// Claude Code's configuration directory, `~/.claude`.
    ///
    /// A GUI app cannot see a `CLAUDE_CONFIG_DIR` or `CLAUDE_CODE_PLUGIN_CACHE_DIR`
    /// set in a shell profile, so this is the default location. A user who
    /// moved them sees "not installed" here; the plugin still works.
    public let configDir: URL

    public init(configDir: URL) {
        self.configDir = configDir
    }

    /// The plugin as seen from the user's own `~/.claude`.
    public static func forUser(home: URL? = nil) -> ClaudePlugin {
        let root = home ?? FileManager.default.homeDirectoryForCurrentUser
        return ClaudePlugin(configDir: root.appendingPathComponent(".claude", isDirectory: true))
    }

    /// The plugin as a `claude` run with this environment sees it:
    /// `CLAUDE_CONFIG_DIR` when set (a terminal can have it; the app cannot
    /// see it), else `~/.claude`.
    public static func forEnvironment(_ environment: [String: String], home: URL) -> ClaudePlugin {
        if let dir = environment["CLAUDE_CONFIG_DIR"], !dir.isEmpty {
            return ClaudePlugin(configDir: URL(fileURLWithPath: dir, isDirectory: true))
        }
        return forUser(home: home)
    }

    public enum State: Equatable, Sendable {
        case notInstalled
        /// Installed for the user (every project). `enabled` is nil when the
        /// settings file could not be read, which is never taken as "on".
        case installed(version: String?, enabled: Bool?)

        public var isInstalled: Bool {
            if case .installed = self { return true }
            return false
        }

        /// Installed and on: the skill and the pacing note reach every session.
        public var isDelivering: Bool {
            if case .installed(_, enabled: true) = self { return true }
            return false
        }

        public var version: String? {
            if case .installed(let version, _) = self { return version }
            return nil
        }
    }

    /// What Claude Code recorded: `plugins/installed_plugins.json` for the
    /// install (plugins/loading.md, "Check which stage a plugin reached") and
    /// `enabledPlugins` in `settings.json` for whether it is on. Reads two
    /// small files; writes nothing.
    ///
    /// Only a user-scope install counts. A project-scope one is on in that
    /// project alone, so the copy in `~/.claude/skills` is still what every
    /// other session relies on.
    public func state() -> State {
        guard let records = Self.json(at: pluginsDir.appendingPathComponent("installed_plugins.json")),
              let plugins = records["plugins"] as? [String: Any],
              let installs = plugins[Self.pluginId] as? [[String: Any]],
              let user = installs.first(where: { ($0["scope"] as? String) == "user" })
        else { return .notInstalled }
        return .installed(version: user["version"] as? String, enabled: enabledInUserSettings())
    }

    /// `enabledPlugins[pacer@pacer]` in the user's settings: absent means on,
    /// because the manifest leaves `defaultEnabled` at its default (true). A
    /// project's settings can override it there; that is per project, and the
    /// user-level answer is what matters for every other one.
    private func enabledInUserSettings() -> Bool? {
        let url = configDir.appendingPathComponent("settings.json")
        guard FileManager.default.fileExists(atPath: url.path) else { return true }
        guard let settings = Self.json(at: url) else { return nil }
        guard let enabled = settings["enabledPlugins"] as? [String: Any],
              let value = enabled[Self.pluginId] else { return true }
        return value as? Bool
    }

    private var pluginsDir: URL { configDir.appendingPathComponent("plugins", isDirectory: true) }

    /// Parse-or-nil: Claude Code owns these files and their shape, and a file
    /// mid-write or from another version must read as "don't know", never as
    /// a crash or a guess.
    private static func json(at url: URL) -> [String: Any]? {
        guard let data = try? Data(contentsOf: url) else { return nil }
        return (try? JSONSerialization.jsonObject(with: data)) as? [String: Any]
    }
}

// MARK: - How the skill reaches Claude Code

/// How this Mac gets Pacer's skill: the daily check-in's
/// `settings.skill_delivery` (docs/telemetry-plan.md). One of four words.
public enum SkillDelivery: String, Sendable, CaseIterable {
    case none
    /// Pacer's copy in `~/.claude/skills/pacer` (its install manifest is there).
    case copied
    /// The plugin, installed for the user and on.
    case plugin
    /// Both at once: the skill loads twice, as `pacer` and `pacer:pacer`,
    /// until the copy is removed.
    case both

    public static func of(copied: Bool, plugin: Bool) -> SkillDelivery {
        switch (copied, plugin) {
        case (true, true):   return .both
        case (true, false):  return .copied
        case (false, true):  return .plugin
        case (false, false): return .none
        }
    }

    /// Two file reads: the copy's manifest and the plugin's records. The copy
    /// is always in `~/.claude/skills`, where Pacer puts it; the plugin is
    /// wherever `plugin` looks (the user's `~/.claude` by default).
    public static func current(home: URL? = nil, plugin: ClaudePlugin? = nil) -> SkillDelivery {
        let root = home ?? FileManager.default.homeDirectoryForCurrentUser
        let manifest = copyDirectory(home: root).appendingPathComponent(ClaudeSkillInstaller.manifestName)
        return of(copied: FileManager.default.fileExists(atPath: manifest.path),
                  plugin: (plugin ?? ClaudePlugin.forUser(home: root)).state().isDelivering)
    }

    /// Where Pacer's copy goes: `~/.claude/skills/pacer`.
    public static func copyDirectory(home: URL) -> URL {
        home.appendingPathComponent(".claude/skills/\(ClaudeSkillInstaller.skillName)", isDirectory: true)
    }
}

// MARK: - Moving from the copy to the plugin

/// Whether, and how, Pacer offers to remove its copy of the skill once the
/// plugin carries it. The rules (#132, the owner's two conditions):
///
/// - **Only Pacer's own, unedited copy.** The install manifest's hashes all
///   match: `.upToDate` or `.outdated`. An edited copy is the user's, and a
///   copy Pacer did not write is someone else's; neither is ever offered.
/// - **Only once the plugin is installed and on**, so removing the copy loses
///   nothing.
/// - **Never while something still points at it.** Users were told to add
///   `@~/.claude/skills/pacer/pacing.md` to `CLAUDE.md`, and the skill's own
///   commands ran `~/.claude/skills/pacer/pacer`. Removing the copy under such
///   a line would leave a broken import behind (and the docs do not say what
///   Claude Code does with an import whose file is gone), so the offer waits
///   until those lines are gone and says which ones they are.
/// - **Never without the user's confirmation**, re-checked when it runs.
public enum SkillMigration {

    public enum Offer: Equatable, Sendable {
        /// No copy, or no plugin to move to.
        case none
        /// Safe to remove, after confirmation: these files, plus the `pacer`
        /// link beside them.
        case removeCopy(files: [String])
        /// The copy is Pacer's and unedited, but these lines point at it.
        case blocked(references: [SkillPathReference])
        /// The copy has the user's edits. Pacer leaves it.
        case keepEdited
        /// The plugin is installed but off, or its settings could not be read.
        case pluginOff
    }

    /// Pure: decides from what was read, writes nothing.
    public static func offer(copy: ClaudeSkillInstaller.State,
                             copyFiles: [String],
                             plugin: ClaudePlugin.State,
                             references: [SkillPathReference]) -> Offer {
        guard plugin.isInstalled else { return .none }
        switch copy {
        case .upToDate, .outdated:
            break
        case .modified:
            return .keepEdited
        case .notInstalled, .unavailable, .foreign:
            return .none
        }
        guard plugin.isDelivering else { return .pluginOff }
        guard references.isEmpty else { return .blocked(references: references) }
        return .removeCopy(files: copyFiles.sorted())
    }

    /// The offer for this Mac, read fresh.
    public static func offer(installer: ClaudeSkillInstaller, plugin: ClaudePlugin) -> Offer {
        offer(copy: installer.status().state,
              copyFiles: installer.readManifest().map { Array($0.files.keys) } ?? [],
              plugin: plugin.state(),
              references: SkillPathReference.find(under: plugin.configDir))
    }

    /// What the user agreed to: the files the confirmation listed. Made by
    /// the confirmation dialog's button, and nowhere else.
    public struct Confirmation: Equatable, Sendable {
        public let files: [String]
        public init(confirming files: [String]) { self.files = files.sorted() }
    }

    public enum Error: Swift.Error, Equatable, Sendable {
        /// Something changed between the dialog and the click (a file edited,
        /// the plugin removed, a line added): nothing was removed.
        case changedSinceConfirmed(Offer)
    }

    /// Remove Pacer's copy, which the user confirmed. Everything is checked
    /// again first, and anything that no longer matches what they saw refuses
    /// the whole removal. Then it is `ClaudeSkillInstaller.uninstall`: exactly
    /// the manifest's files and the link, and the directory only if nothing of
    /// the user's is left in it.
    public static func removeCopy(_ confirmation: Confirmation,
                                  installer: ClaudeSkillInstaller,
                                  plugin: ClaudePlugin) throws {
        let now = offer(installer: installer, plugin: plugin)
        guard now == .removeCopy(files: confirmation.files) else {
            throw Error.changedSinceConfirmed(now)
        }
        try installer.uninstall()
    }
}

/// A line in the user's Claude Code files that names a path inside the
/// copied skill: the `@…/pacing.md` import, or a command run through
/// `~/.claude/skills/pacer/pacer`.
public struct SkillPathReference: Equatable, Sendable {
    public let file: URL
    /// 1-based, as an editor shows it.
    public let line: Int
    public let text: String

    public init(file: URL, line: Int, text: String) {
        self.file = file
        self.line = line
        self.text = text
    }

    /// The `@` import of `pacing.md`, as opposed to some other mention. An
    /// import can sit anywhere in a line, after a space: a bullet that ends in
    /// one is how people write it.
    public var isImport: Bool {
        let file = "skills/\(ClaudeSkillInstaller.skillName)/\(ClaudeSkillInstaller.importFileName)"
            .replacingOccurrences(of: ".", with: "\\.")
        return text.range(of: #"(^|\s)@\S*"# + file, options: .regularExpression) != nil
    }

    /// The marker every such path carries, however it starts (`~/.claude`,
    /// `$HOME/.claude`, `$CLAUDE_CONFIG_DIR`, an absolute home).
    static let marker = "skills/\(ClaudeSkillInstaller.skillName)/"

    /// Where the user's own setup can name the copy, under the config root:
    /// `CLAUDE.md`, the rules (memory.md), `settings.json` and
    /// `settings.local.json` (a hook, the status line or any command string),
    /// every other skill's files, and the agents and commands. A project's own
    /// files may point at the copy too; Pacer cannot know every project, and
    /// the confirmation says so. The copy itself is not searched: it names its
    /// own path.
    public static func memoryFiles(under configDir: URL) -> [URL] {
        var files = [configDir.appendingPathComponent("CLAUDE.md")]
        files += textFiles(under: configDir.appendingPathComponent("rules", isDirectory: true), onlyExtension: "md")
        files += [configDir.appendingPathComponent("settings.json"),
                  configDir.appendingPathComponent("settings.local.json")]
        let skills = configDir.appendingPathComponent("skills", isDirectory: true)
        let others = (try? FileManager.default.contentsOfDirectory(
            at: skills, includingPropertiesForKeys: nil, options: [.skipsHiddenFiles])) ?? []
        for dir in others.sorted(by: { $0.path < $1.path })
        where dir.lastPathComponent != ClaudeSkillInstaller.skillName {
            files += textFiles(under: dir, onlyExtension: nil)
        }
        files += textFiles(under: configDir.appendingPathComponent("agents", isDirectory: true), onlyExtension: nil)
        files += textFiles(under: configDir.appendingPathComponent("commands", isDirectory: true), onlyExtension: nil)
        return files
    }

    /// Regular files below `dir`, sorted; small ones only, so a data file in a
    /// skill is not read whole.
    private static func textFiles(under dir: URL, onlyExtension ext: String?) -> [URL] {
        guard let walker = FileManager.default.enumerator(
            at: dir, includingPropertiesForKeys: [.isRegularFileKey, .fileSizeKey],
            options: [.skipsHiddenFiles]) else { return [] }
        var found: [URL] = []
        while let url = walker.nextObject() as? URL {
            if let ext, url.pathExtension != ext { continue }
            let values = try? url.resourceValues(forKeys: [.isRegularFileKey, .fileSizeKey])
            guard values?.isRegularFile == true, (values?.fileSize ?? 0) <= 1_000_000 else { continue }
            found.append(url)
        }
        return found.sorted { $0.path < $1.path }
    }

    /// Every line in those files that names the copy. Small files, read once
    /// per Settings refresh; unreadable ones are skipped.
    public static func find(under configDir: URL) -> [SkillPathReference] {
        find(in: memoryFiles(under: configDir))
    }

    public static func find(in files: [URL]) -> [SkillPathReference] {
        var out: [SkillPathReference] = []
        for file in files {
            guard let text = try? String(contentsOf: file, encoding: .utf8) else { continue }
            for (index, line) in text.split(separator: "\n", omittingEmptySubsequences: false).enumerated()
            where line.contains(marker) {
                out.append(SkillPathReference(file: file, line: index + 1,
                                              text: line.trimmingCharacters(in: .whitespaces)))
            }
        }
        return out
    }
}
