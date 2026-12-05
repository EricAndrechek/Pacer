import Foundation
import Testing
@testable import PacerCore

/// The Claude Code plugin (#132). What it guards: Pacer reads what Claude Code
/// recorded and writes nothing; its copy of the skill is offered for removal
/// only when it is Pacer's own, unedited, the plugin is on, and nothing still
/// points at it; and the removal runs only on a confirmation that still
/// matches when it runs.
@Suite("Claude Code plugin")
struct ClaudePluginTests {

    // MARK: - Fixture: a home with a ~/.claude

    private struct Home {
        let root: URL
        var config: URL { root.appendingPathComponent(".claude") }
        var plugin: ClaudePlugin { ClaudePlugin(configDir: config) }
        let installer: ClaudeSkillInstaller

        init() throws {
            root = URL(fileURLWithPath: NSTemporaryDirectory())
                .appendingPathComponent("plugin-\(UUID().uuidString)")
            let source = root.appendingPathComponent("bundle/Skills/pacer")
            try FileManager.default.createDirectory(at: source, withIntermediateDirectories: true)
            for (name, body) in [("SKILL.md", "---\nname: pacer\n---\nbody\n"),
                                 ("pacing.md", "## pacing\n"),
                                 ("pace-guard.sh", "#!/bin/sh\n")] {
                try body.write(to: source.appendingPathComponent(name), atomically: true, encoding: .utf8)
            }
            let cli = root.appendingPathComponent("app/" + ClaudeSkillInstaller.cliPathInApp)
            try FileManager.default.createDirectory(at: cli.deletingLastPathComponent(),
                                                    withIntermediateDirectories: true)
            try "#!/bin/sh\n".write(to: cli, atomically: true, encoding: .utf8)
            installer = ClaudeSkillInstaller(
                source: source,
                destination: root.appendingPathComponent(".claude/skills/pacer"),
                version: "1.0 (100)", cli: cli)
        }

        func cleanup() { try? FileManager.default.removeItem(at: root) }

        func write(_ relative: String, _ text: String) throws {
            let url = config.appendingPathComponent(relative)
            try FileManager.default.createDirectory(at: url.deletingLastPathComponent(),
                                                    withIntermediateDirectories: true)
            try text.write(to: url, atomically: true, encoding: .utf8)
        }

        /// What `claude plugin install pacer --marketplace …` records (the
        /// shape a real install wrote, version 2 of the file).
        func installPlugin(scope: String = "user", version: String = "0.9.13") throws {
            try write("plugins/installed_plugins.json", """
            {"version": 2, "plugins": {"pacer@pacer": [{"scope": "\(scope)",
              "installPath": "/x/plugins/cache/pacer/pacer/\(version)", "version": "\(version)",
              "installedAt": "2026-12-04T20:13:29.127Z", "lastUpdated": "2026-12-04T20:13:29.127Z"}]}}
            """)
        }

        /// Every file under the home, with its bytes: what "wrote nothing" compares.
        func snapshot() -> [String: Data] {
            var out: [String: Data] = [:]
            let walker = FileManager.default.enumerator(at: root, includingPropertiesForKeys: nil)
            while let url = walker?.nextObject() as? URL {
                out[url.path] = (try? FileManager.default.destinationOfSymbolicLink(atPath: url.path))
                    .map { Data($0.utf8) } ?? (try? Data(contentsOf: url)) ?? Data()
            }
            return out
        }
    }

    // MARK: - Reading what Claude Code recorded

    @Test func noRecordsIsNotInstalled() throws {
        let h = try Home(); defer { h.cleanup() }
        #expect(h.plugin.state() == .notInstalled)
        try h.write("plugins/installed_plugins.json", "{ not json")
        #expect(h.plugin.state() == .notInstalled)
    }

    @Test func aUserInstallIsOnUnlessSettingsTurnItOff() throws {
        let h = try Home(); defer { h.cleanup() }
        try h.installPlugin()
        // No settings file, or no entry: the manifest's default, on.
        #expect(h.plugin.state() == .installed(version: "0.9.13", enabled: true))
        try h.write("settings.json", #"{"enabledPlugins": {"other@x": false}}"#)
        #expect(h.plugin.state() == .installed(version: "0.9.13", enabled: true))
        try h.write("settings.json", #"{"enabledPlugins": {"pacer@pacer": false}}"#)
        #expect(h.plugin.state() == .installed(version: "0.9.13", enabled: false))
        #expect(!h.plugin.state().isDelivering)
        // A settings file that cannot be read is "don't know", never "on".
        try h.write("settings.json", "{ half written")
        #expect(h.plugin.state() == .installed(version: "0.9.13", enabled: nil))
        #expect(!h.plugin.state().isDelivering)
    }

    /// A project-scope install is on in that project only; every other
    /// session still relies on the copy.
    @Test func aProjectInstallDoesNotCount() throws {
        let h = try Home(); defer { h.cleanup() }
        try h.installPlugin(scope: "project")
        #expect(h.plugin.state() == .notInstalled)
    }

    @Test func deliveryIsOneOfFourWords() throws {
        #expect(SkillDelivery.of(copied: false, plugin: false) == .none)
        #expect(SkillDelivery.of(copied: true, plugin: false) == .copied)
        #expect(SkillDelivery.of(copied: false, plugin: true) == .plugin)
        #expect(SkillDelivery.of(copied: true, plugin: true) == .both)
        #expect(SkillDelivery.allCases.map(\.rawValue) == ["none", "copied", "plugin", "both"])

        let h = try Home(); defer { h.cleanup() }
        #expect(SkillDelivery.current(home: h.root) == .none)
        try h.installer.install()
        #expect(SkillDelivery.current(home: h.root) == .copied)
        try h.installPlugin()
        #expect(SkillDelivery.current(home: h.root) == .both)
        try h.installer.uninstall()
        #expect(SkillDelivery.current(home: h.root) == .plugin)
        try h.write("settings.json", #"{"enabledPlugins": {"pacer@pacer": false}}"#)
        #expect(SkillDelivery.current(home: h.root) == .none, "a plugin that is off delivers nothing")
    }

    /// Settings refreshes this on every appearance and app activation: it
    /// must never be the thing that changes the user's files.
    @Test func lookingWritesNothing() throws {
        let h = try Home(); defer { h.cleanup() }
        try h.installer.install()
        try h.installPlugin()
        try h.write("CLAUDE.md", "@~/.claude/skills/pacer/pacing.md\n")
        let before = h.snapshot()

        _ = h.plugin.state()
        _ = SkillDelivery.current(home: h.root)
        _ = SkillPathReference.find(under: h.config)
        _ = SkillMigration.offer(installer: h.installer, plugin: h.plugin)
        _ = h.installer.status()

        #expect(h.snapshot() == before)
    }

    // MARK: - The offer

    @Test func theOfferNeedsThePluginOn() throws {
        let h = try Home(); defer { h.cleanup() }
        try h.installer.install()
        #expect(SkillMigration.offer(installer: h.installer, plugin: h.plugin) == .none)
        try h.installPlugin()
        try h.write("settings.json", #"{"enabledPlugins": {"pacer@pacer": false}}"#)
        #expect(SkillMigration.offer(installer: h.installer, plugin: h.plugin) == .pluginOff)
    }

    @Test func pacersUneditedCopyIsOfferedWithItsFiles() throws {
        let h = try Home(); defer { h.cleanup() }
        try h.installer.install()
        try h.installPlugin()
        #expect(SkillMigration.offer(installer: h.installer, plugin: h.plugin)
                == .removeCopy(files: ["SKILL.md", "pace-guard.sh", "pacing.md"]))

        // One version old is still Pacer's own, unedited copy.
        let newer = ClaudeSkillInstaller(source: h.installer.source, destination: h.installer.destination,
                                         version: "2.0 (200)", cli: h.installer.cli)
        #expect(newer.status().state == .outdated(installed: "1.0 (100)"))
        #expect(SkillMigration.offer(installer: newer, plugin: h.plugin)
                == .removeCopy(files: ["SKILL.md", "pace-guard.sh", "pacing.md"]))
    }

    /// `pacing.md` says local edits are preserved. An edited copy is the
    /// user's: never offered, whatever else is true.
    @Test func anEditedCopyIsNeverOffered() throws {
        let h = try Home(); defer { h.cleanup() }
        try h.installer.install()
        try h.installPlugin()
        try "my own pacing rules\n".write(to: h.installer.destination.appendingPathComponent("pacing.md"),
                                           atomically: true, encoding: .utf8)
        #expect(SkillMigration.offer(installer: h.installer, plugin: h.plugin) == .keepEdited)
    }

    @Test func aCopyPacerDidNotWriteIsNeverOffered() throws {
        let h = try Home(); defer { h.cleanup() }
        try h.installPlugin()
        // A skill installed from the website, or by hand: no manifest.
        try h.write("skills/pacer/SKILL.md", "---\nname: pacer\n---\nmine\n")
        #expect(h.installer.status().state == .foreign)
        #expect(SkillMigration.offer(installer: h.installer, plugin: h.plugin) == .none)
    }

    /// The import users were told to add, and any command run through the
    /// copy's path, block the removal and are named.
    @Test func linesThatPointAtTheCopyBlockTheOffer() throws {
        let h = try Home(); defer { h.cleanup() }
        try h.installer.install()
        try h.installPlugin()
        try h.write("CLAUDE.md", """
        # Mine

        @~/.claude/skills/pacer/pacing.md
        - Gate with `~/.claude/skills/pacer/pacer gate --model opus`.
        """)
        try h.write("rules/agents.md", """
        Run $HOME/.claude/skills/pacer/pacer status first.
        - **Pacing**: gate long runs with the skill. @~/.claude/skills/pacer/pacing.md
        """)
        try h.write("rules/other.md", "Nothing about it.\n")

        guard case .blocked(let refs) = SkillMigration.offer(installer: h.installer, plugin: h.plugin) else {
            Issue.record("expected the offer to be blocked")
            return
        }
        #expect(refs.map(\.line) == [3, 4, 1, 2])
        #expect(refs.map(\.file.lastPathComponent) == ["CLAUDE.md", "CLAUDE.md", "agents.md", "agents.md"])
        #expect(refs.map(\.isImport) == [true, false, false, true], "an import at the end of a bullet is one too")

        // Gone from every file: offered.
        try h.write("CLAUDE.md", "# Mine\n")
        try h.write("rules/agents.md", "Run pacer status first.\n")
        if case .removeCopy = SkillMigration.offer(installer: h.installer, plugin: h.plugin) {} else {
            Issue.record("expected the removal to be offered once nothing points at the copy")
        }
    }

    /// Each place the user's own setup can name the copy blocks the removal.
    @Test func everyPlaceThatCanNameTheCopyBlocksTheOffer() throws {
        let places: [(String, String)] = [
            ("settings.json", #"{"hooks":{"SessionStart":[{"hooks":[{"type":"command","command":"~/.claude/skills/pacer/pace-guard.sh"}]}]}}"#),
            ("settings.local.json", #"{"statusLine":{"type":"command","command":"$HOME/.claude/skills/pacer/pacer status"}}"#),
            ("skills/mine/SKILL.md", "Run ~/.claude/skills/pacer/pacer gate first.\n"),
            ("skills/mine/scripts/go.sh", "exec ~/.claude/skills/pacer/pacer gate\n"),
            ("agents/runner.md", "Use ~/.claude/skills/pacer/pacer status.\n"),
            ("commands/pace.md", "!`~/.claude/skills/pacer/pacer status`\n"),
        ]
        for (path, text) in places {
            let h = try Home(); defer { h.cleanup() }
            try h.installer.install()
            try h.installPlugin()
            if case .removeCopy = SkillMigration.offer(installer: h.installer, plugin: h.plugin) {} else {
                Issue.record("expected the removal to be offered before \(path) names the copy")
            }
            try h.write(path, text)
            guard case .blocked(let refs) = SkillMigration.offer(installer: h.installer, plugin: h.plugin) else {
                Issue.record("\(path) names the copy but did not block the removal")
                continue
            }
            #expect(refs.map(\.file.lastPathComponent) == [URL(fileURLWithPath: path).lastPathComponent])
        }
    }

    // MARK: - The removal

    @Test func theConfirmedRemovalTakesBackExactlyWhatPacerPutThere() throws {
        let h = try Home(); defer { h.cleanup() }
        try h.installer.install()
        try h.installPlugin()
        try "mine\n".write(to: h.installer.destination.appendingPathComponent("notes.txt"),
                           atomically: true, encoding: .utf8)
        guard case .removeCopy(let files) = SkillMigration.offer(installer: h.installer, plugin: h.plugin) else {
            Issue.record("expected an offer"); return
        }

        try SkillMigration.removeCopy(.init(confirming: files), installer: h.installer, plugin: h.plugin)

        let left = try FileManager.default.contentsOfDirectory(atPath: h.installer.destination.path)
        #expect(left == ["notes.txt"], "the user's own file stays, and with it the directory")
        #expect(h.installer.status().state == .foreign)
        #expect(SkillDelivery.current(home: h.root) == .plugin)
    }

    /// The dialog showed one thing; the click must not do another.
    @Test func aConfirmationThatNoLongerMatchesRemovesNothing() throws {
        let h = try Home(); defer { h.cleanup() }
        try h.installer.install()
        try h.installPlugin()
        guard case .removeCopy(let files) = SkillMigration.offer(installer: h.installer, plugin: h.plugin) else {
            Issue.record("expected an offer"); return
        }
        let confirmed = SkillMigration.Confirmation(confirming: files)
        let before = h.snapshot()

        // Not what was offered.
        #expect(throws: SkillMigration.Error.self) {
            try SkillMigration.removeCopy(.init(confirming: ["SKILL.md"]), installer: h.installer, plugin: h.plugin)
        }
        // Edited between the dialog and the click.
        let skill = h.installer.destination.appendingPathComponent("SKILL.md")
        let original = try Data(contentsOf: skill)
        try "edited\n".write(to: skill, atomically: true, encoding: .utf8)
        #expect(throws: SkillMigration.Error.changedSinceConfirmed(.keepEdited)) {
            try SkillMigration.removeCopy(confirmed, installer: h.installer, plugin: h.plugin)
        }
        try original.write(to: skill)
        // An import added between the dialog and the click.
        try h.write("CLAUDE.md", "@~/.claude/skills/pacer/pacing.md\n")
        #expect(throws: SkillMigration.Error.self) {
            try SkillMigration.removeCopy(confirmed, installer: h.installer, plugin: h.plugin)
        }
        try FileManager.default.removeItem(at: h.config.appendingPathComponent("CLAUDE.md"))
        // The plugin uninstalled between the dialog and the click.
        try FileManager.default.removeItem(at: h.config.appendingPathComponent("plugins/installed_plugins.json"))
        #expect(throws: SkillMigration.Error.changedSinceConfirmed(.none)) {
            try SkillMigration.removeCopy(confirmed, installer: h.installer, plugin: h.plugin)
        }
        try h.installPlugin()

        var after = h.snapshot()
        // The fixture's own CLAUDE.md came and went; everything else is as it was.
        after = after.filter { !$0.key.hasSuffix("/CLAUDE.md") }
        #expect(after == before)
    }

    // MARK: - The plugin as it ships

    static let repoRoot = SkillTextTests.skillDirectory
        .deletingLastPathComponent().deletingLastPathComponent()
    static let pluginRoot = repoRoot.appendingPathComponent("Skills")

    private static func json(_ url: URL) throws -> [String: Any] {
        try #require(try JSONSerialization.jsonObject(with: Data(contentsOf: url)) as? [String: Any])
    }

    /// The names Settings' command and the offer are built from are the ones
    /// the repo's marketplace and plugin declare.
    @Test func theMarketplaceListsThePluginUnderTheNamesPacerUses() throws {
        let market = try Self.json(Self.repoRoot.appendingPathComponent(".claude-plugin/marketplace.json"))
        #expect(market["name"] as? String == ClaudePlugin.marketplaceName)
        let entries = try #require(market["plugins"] as? [[String: Any]])
        #expect(entries.count == 1)
        #expect(entries.first?["name"] as? String == ClaudePlugin.pluginName)
        #expect(entries.first?["source"] as? String == "./Skills")
        // plugin.json carries the version; a second one here is a validate warning.
        #expect(entries.first?["version"] == nil)

        let manifest = try Self.json(Self.pluginRoot.appendingPathComponent(".claude-plugin/plugin.json"))
        #expect(manifest["name"] as? String == ClaudePlugin.pluginName)
        #expect((manifest["skills"] as? [String]) == ["./\(ClaudeSkillInstaller.skillName)"])
    }

    /// Users get a new copy only when `version` changes (plugins/host-marketplace.md,
    /// "Release a new version"), so it moves with the app: the release-notes PR
    /// that names a version bumps it too.
    @Test func thePluginVersionIsTheNewestRelease() throws {
        let manifest = try Self.json(Self.pluginRoot.appendingPathComponent(".claude-plugin/plugin.json"))
        let notes = try FileManager.default.contentsOfDirectory(
            atPath: Self.repoRoot.appendingPathComponent("docs/release-notes").path)
        let versions = notes.filter { $0.hasSuffix(".md") }.map { String($0.dropLast(3)) }
            .filter { $0.allSatisfy { $0.isNumber || $0 == "." } }
        let newest = try #require(versions.max { a, b in
            a.split(separator: ".").compactMap { Int($0) }.lexicographicallyPrecedes(
                b.split(separator: ".").compactMap { Int($0) })
        })
        #expect(manifest["version"] as? String == newest,
                "bump Skills/.claude-plugin/plugin.json to \(newest) with the release notes")
    }

    @Test func theHookAndTheCommandShipExecutable() throws {
        let hooks = try Self.json(Self.pluginRoot.appendingPathComponent("hooks/hooks.json"))
        let start = try #require((hooks["hooks"] as? [String: Any])?["SessionStart"] as? [[String: Any]])
        let command = try #require((start.first?["hooks"] as? [[String: Any]])?.first?["command"] as? String)
        #expect(command == #""${CLAUDE_PLUGIN_ROOT}"/hooks/session-start.sh"#)
        for relative in ["hooks/session-start.sh", "pacer/pacer", "pacer/pace-guard.sh"] {
            #expect(FileManager.default.isExecutableFile(
                atPath: Self.pluginRoot.appendingPathComponent(relative).path), "\(relative)")
        }
    }

    // MARK: - The scripts, run

    private struct Run { let status: Int32; let out: String; let err: String }

    private static func run(_ script: URL, _ args: [String] = [], env: [String: String]) throws -> Run {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/bin/sh")
        process.arguments = [script.path] + args
        process.environment = ["PATH": "/usr/bin:/bin"].merging(env) { $1 }
        let out = Pipe(), err = Pipe()
        process.standardOutput = out
        process.standardError = err
        try process.run()
        let o = out.fileHandleForReading.readDataToEndOfFile()
        let e = err.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        return Run(status: process.terminationStatus,
                   out: String(decoding: o, as: UTF8.self), err: String(decoding: e, as: UTF8.self))
    }

    /// The hook says what `pacing.md` says, without the comment about the
    /// import and with the command pointed at the plugin's own `pacer`.
    @Test func theHookPrintsThePacingNoteForThePlugin() throws {
        let h = try Home(); defer { h.cleanup() }
        let hook = Self.pluginRoot.appendingPathComponent("hooks/session-start.sh")
        let env = ["CLAUDE_PLUGIN_ROOT": Self.pluginRoot.path, "CLAUDE_CONFIG_DIR": h.config.path,
                   "HOME": h.root.path]
        let run = try Self.run(hook, env: env)
        #expect(run.status == 0)
        #expect(run.out.contains("## Claude Code usage pacing"))
        #expect(run.out.contains("never picks the model"))
        #expect(!run.out.contains("<!--"))
        #expect(!run.out.contains("~/.claude/skills/pacer"), "the copy's path, in the plugin's note")
        #expect(run.out.contains("\(Self.pluginRoot.path)/pacer/pacer gate"))
        #expect(run.out.count < 10_000, "hooks.md caps a hook's context at 10,000 characters")
    }

    /// While the copy is still imported from CLAUDE.md, the hook stays quiet:
    /// the note once, not twice. A broken import (the copy gone) does not
    /// silence it.
    @Test func theHookStaysQuietWhileTheCopysImportDeliversTheNote() throws {
        let h = try Home(); defer { h.cleanup() }
        let hook = Self.pluginRoot.appendingPathComponent("hooks/session-start.sh")
        let env = ["CLAUDE_PLUGIN_ROOT": Self.pluginRoot.path, "CLAUDE_CONFIG_DIR": h.config.path,
                   "HOME": h.root.path]
        try h.write("CLAUDE.md", "# Mine\n\n@~/.claude/skills/pacer/pacing.md\n")
        #expect(try Self.run(hook, env: env).out.contains("## Claude Code usage pacing"),
                "the import names a file that is not there")
        try h.installer.install()
        let quiet = try Self.run(hook, env: env)
        #expect(quiet.status == 0)
        #expect(quiet.out.isEmpty)
        // An import at the end of a bullet is still the import.
        try h.write("CLAUDE.md", "- **Pacing**: gate long runs with the skill. @~/.claude/skills/pacer/pacing.md\n")
        #expect(try Self.run(hook, env: env).out.isEmpty)
        // A mention that is not an import does not deliver the note.
        try h.write("CLAUDE.md", "The copy lives in ~/.claude/skills/pacer/pacing.md.\n")
        #expect(try Self.run(hook, env: env).out.contains("## Claude Code usage pacing"))
    }

    /// The plugin's `pacer` runs the app's command line, arguments and exit
    /// status passed through.
    @Test func theCommandRunsTheAppsCommandLine() throws {
        let h = try Home(); defer { h.cleanup() }
        let fake = h.root.appendingPathComponent("fake-pacer")
        try "#!/bin/sh\necho \"ran $*\"\nexit 10\n".write(to: fake, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: fake.path)
        let shim = Self.pluginRoot.appendingPathComponent("pacer/pacer")
        let run = try Self.run(shim, ["gate", "--model", "opus"], env: ["HOME": h.root.path, "PACER_CLI": fake.path])
        #expect(run.out == "ran gate --model opus\n")
        #expect(run.status == 10)
    }

    /// Without Pacer it is exit 2: "no Pacer, proceed ungated" in the skill's
    /// exit-code table. Only checkable where no Pacer.app is installed (CI).
    @Test(.enabled(if: !FileManager.default.fileExists(atPath: "/Applications/Pacer.app")))
    func theCommandWithoutPacerSaysSoAndExitsTwo() throws {
        let h = try Home(); defer { h.cleanup() }
        let shim = Self.pluginRoot.appendingPathComponent("pacer/pacer")
        let run = try Self.run(shim, ["gate"], env: ["HOME": h.root.path])
        #expect(run.status == 2)
        #expect(run.err.contains("Pacer.app is not installed"))
    }
}
