import CryptoKit
import Foundation
import Testing
import PacerCore
@testable import PacerPace

/// `pacer plugin status` and `pacer plugin install` (#132). The install
/// changes Claude Code's settings, so it never runs without a yes: y at a
/// terminal, or `--yes`. A fake runner stands in for `claude` throughout.
@Suite("pacer plugin")
struct PacePluginCommandTests {

    /// A home with a ~/.claude, a fake `claude`, and a record of every run.
    final class Home: @unchecked Sendable {
        let root: URL
        private let lock = NSLock()
        private var runs: [[String]] = []
        var runCount: Int { lock.withLock { runs.count } }
        var lastArguments: [String]? { lock.withLock { runs.last } }

        init() throws {
            root = URL(fileURLWithPath: NSTemporaryDirectory()).appendingPathComponent("plugin-cli-\(UUID().uuidString)")
            try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
            let claude = root.appendingPathComponent(".local/bin/claude")
            try FileManager.default.createDirectory(at: claude.deletingLastPathComponent(), withIntermediateDirectories: true)
            try "#!/bin/sh\nexit 99\n".write(to: claude, atomically: true, encoding: .utf8)
            try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: claude.path)
        }
        deinit { try? FileManager.default.removeItem(at: root) }

        var config: URL { root.appendingPathComponent(".claude") }

        func write(_ relative: String, _ text: String, under base: URL? = nil) throws {
            let url = (base ?? config).appendingPathComponent(relative)
            try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            try text.write(to: url, atomically: true, encoding: .utf8)
        }

        /// What a real install leaves for the plugin.
        func recordInstall(under base: URL? = nil) throws {
            try write("plugins/installed_plugins.json", """
            {"version": 2, "plugins": {"pacer@pacer": [{"scope": "user", "version": "0.9.13",
              "installPath": "/x/cache/pacer/pacer/0.9.13"}]}}
            """, under: base)
        }

        /// Pacer's copy, as its installer leaves it: a file and its manifest.
        func installCopy(edited: Bool = false) throws {
            let skill = "---\nname: pacer\n---\n"
            let hash = SHA256.hash(data: Data(skill.utf8)).map { String(format: "%02x", $0) }.joined()
            try write("skills/pacer/SKILL.md", edited ? "mine\n" : skill)
            try write("skills/pacer/.pacer-install.json", #"{"version": "0.9.13 (1)", "files": {"SKILL.md": "\#(hash)"}}"#)
        }

        /// Runs `pacer plugin …` in-process. `answer` is what the user types
        /// at a terminal; nil means no terminal. `install` is what the fake
        /// `claude` does: record an install (true) or fail.
        func run(_ args: [String], answer: String? = nil, install: Bool = true,
                 env extra: [String: String] = [:]) -> (status: Int32, out: String) {
            let capture = PaceCapture()
            let plugin = PacePluginIO(
                isInteractive: { answer != nil },
                readLine: { answer },
                run: { [self] _, arguments, environment in
                    lock.withLock { runs.append(arguments) }
                    if install {
                        let base = environment["CLAUDE_CONFIG_DIR"].map { URL(fileURLWithPath: $0) }
                        try? recordInstall(under: base)
                        return .init(status: 0, stdout: #"{"outcome":"ok","message":"Successfully installed"}"#, stderr: "")
                    }
                    return .init(status: 1, stdout: #"{"outcome":"failed","message":"Plugin not found"}"#, stderr: "")
                })
            let io = PaceIO(out: capture.append, err: capture.append, now: Date.init, sleep: { _ in },
                            get: { _ in nil }, gitBranch: { _ in nil }, plugin: plugin)
            var env = ["HOME": root.path, "PATH": "/usr/bin:/bin"]
            for (key, value) in extra { env[key] = value }
            return (Pace.run(["plugin"] + args, environment: env, io: io), capture.text)
        }
    }

    // MARK: - status

    @Test func statusSaysHowClaudeCodeGetsTheSkill() throws {
        let h = try Home()
        var r = h.run(["status"])
        #expect(r.status == 0)
        #expect(r.out.contains("skill: none\n"))
        #expect(r.out.contains("plugin: not installed (pacer plugin install)"))
        #expect(r.out.contains("copy: none"))

        try h.installCopy()
        r = h.run(["status"])
        #expect(r.out.contains("skill: copied\n"))
        #expect(r.out.contains("copy: ~/.claude/skills/pacer, Pacer's (0.9.13 (1))\n"))

        try h.recordInstall()
        r = h.run(["status"])
        #expect(r.out.contains("skill: both\n"))
        #expect(r.out.contains("plugin: pacer@pacer 0.9.13, on\n"))
        #expect(r.out.contains("loads the skill twice"))

        try FileManager.default.removeItem(at: h.config.appendingPathComponent("skills"))
        try h.write("settings.json", #"{"enabledPlugins": {"pacer@pacer": false}}"#)
        r = h.run(["status"])
        #expect(r.out.contains("skill: none\n"), "a plugin that is off delivers nothing")
        #expect(r.out.contains("off (claude plugin enable pacer@pacer)"))
    }

    @Test func statusMarksAnEditedCopyAndOneThatIsNotPacers() throws {
        let h = try Home()
        try h.installCopy(edited: true)
        #expect(h.run(["status"]).out.contains("Pacer's (0.9.13 (1)), edited"))
        try FileManager.default.removeItem(at: h.config.appendingPathComponent("skills/pacer/.pacer-install.json"))
        let r = h.run(["status"])
        #expect(r.out.contains("copy: ~/.claude/skills/pacer, not Pacer's"))
        #expect(r.out.contains("skill: none\n"))
    }

    /// A terminal's CLAUDE_CONFIG_DIR is where its `claude` keeps plugins.
    @Test func statusLooksWhereClaudeCodeKeepsItsPlugins() throws {
        let h = try Home()
        let elsewhere = h.root.appendingPathComponent("other-config")
        try h.recordInstall(under: elsewhere)
        #expect(h.run(["status"]).out.contains("skill: none\n"))
        #expect(h.run(["status"], env: ["CLAUDE_CONFIG_DIR": elsewhere.path]).out.contains("skill: plugin\n"))
    }

    // MARK: - install

    @Test func withNoTerminalAndNoYesNothingRuns() throws {
        let h = try Home()
        let r = h.run(["install"])
        #expect(r.status == 1)
        #expect(r.out.contains("asks first"))
        #expect(r.out.contains("--yes"))
        #expect(h.runCount == 0)
    }

    @Test func itSaysWhatItWillDoAndANoChangesNothing() throws {
        let h = try Home()
        for answer in ["", "n", "no", "maybe"] {
            let r = h.run(["install"], answer: answer)
            #expect(r.status == 1, "\(answer)")
            #expect(r.out.contains("plugin install pacer --marketplace EricAndrechek/Pacer\n"))
            #expect(r.out.contains("settings.json"))
            #expect(r.out.contains("Install? [y/N]"))
            #expect(r.out.contains("Nothing changed."))
        }
        #expect(h.runCount == 0)
    }

    @Test func aYesAtTheTerminalInstallsAndSaysWhatItGot() throws {
        let h = try Home()
        try h.installCopy()
        let r = h.run(["install"], answer: "y")
        #expect(r.status == 0)
        #expect(h.runCount == 1)
        #expect(h.lastArguments == ClaudePluginInstall.arguments)
        #expect(r.out.contains("Installed: pacer@pacer 0.9.13, on."))
        #expect(r.out.contains("loads the skill twice"), "the copy is still there")
    }

    @Test func yesInstallsWithoutATerminal() throws {
        let h = try Home()
        let r = h.run(["install", "--yes"])
        #expect(r.status == 0)
        #expect(h.runCount == 1)
        #expect(!r.out.contains("Install? [y/N]"))
    }

    @Test func claudeCodesRefusalIsReported() throws {
        let h = try Home()
        let r = h.run(["install", "--yes"], install: false)
        #expect(r.status == 1)
        #expect(r.out.contains("pace: Claude Code did not install it: Plugin not found"))
    }

    @Test func anInstalledPluginIsNotInstalledAgain() throws {
        let h = try Home()
        try h.recordInstall()
        let r = h.run(["install", "--yes"])
        #expect(r.status == 0)
        #expect(r.out.contains("already installed"))
        #expect(r.out.contains("claude plugin update pacer@pacer"))
        #expect(h.runCount == 0)
    }

    @Test func theFakeClaudeIsTheOneFound() throws {
        // Found where the native installer puts it, under this test's HOME.
        let h = try Home()
        let r = h.run(["install", "--yes"])
        #expect(r.out.contains("\(h.root.path)/.local/bin/claude plugin install"))
    }

    @Test func usageAndHelp() throws {
        let h = try Home()
        #expect(h.run([]).out.contains("usage: pacer plugin status"))
        #expect(h.run(["--help"]).status == 0)
        #expect(h.run(["frobnicate"]).status == 1)
        #expect(h.run(["install", "--force"]).status == 1)
        #expect(Pace.help.contains("plugin install [--yes]"))
        #expect(Pace.subcommands.contains("plugin"))
    }
}
