import Foundation
import Testing
@testable import PacerCore

/// Installing the plugin with Claude Code's own installer (#132). It writes
/// the user's `~/.claude/settings.json`, so the rule this guards is that
/// nothing runs without the user's yes; and that whatever Claude Code says
/// comes back as a short message saying what to do. No test runs `claude`.
@Suite("Claude Code plugin: install")
struct ClaudePluginInstallTests {

    /// Every call a runner got, from any thread.
    final class Calls: @unchecked Sendable {
        private let lock = NSLock()
        private var calls: [(URL, [String], [String: String])] = []
        func record(_ executable: URL, _ arguments: [String], _ environment: [String: String]) {
            lock.withLock { calls.append((executable, arguments, environment)) }
        }
        var count: Int { lock.withLock { calls.count } }
        var last: (URL, [String], [String: String])? { lock.withLock { calls.last } }
    }

    private static func runner(_ calls: Calls, answering result: ClaudePluginInstall.CommandResult?)
        -> ClaudePluginInstall.Runner {
        { executable, arguments, environment in
            calls.record(executable, arguments, environment)
            return result
        }
    }

    private static let plan = ClaudePluginInstall.Plan(claude: URL(fileURLWithPath: "/Users/x/.local/bin/claude"))
    private static let ok = ClaudePluginInstall.CommandResult(
        status: 0,
        stdout: #"{"command":"install","outcome":"ok","plugin":"pacer@pacer","scope":"user","message":"Successfully installed plugin: pacer@pacer (scope: user)"}"# + "\n",
        stderr: "")

    // MARK: - The confirmation

    @Test func withoutTheUsersYesNothingRuns() {
        let calls = Calls()
        let outcome = ClaudePluginInstall.run(Self.plan, confirmed: false, environment: [:],
                                              runner: Self.runner(calls, answering: Self.ok))
        #expect(outcome == .declined)
        #expect(calls.count == 0)
    }

    @Test func aYesRunsClaudeCodesOwnInstaller() throws {
        let calls = Calls()
        let outcome = ClaudePluginInstall.run(Self.plan, confirmed: true, environment: ["PATH": "/usr/bin", "HOME": "/Users/x"],
                                              runner: Self.runner(calls, answering: Self.ok))
        #expect(outcome == .installed)
        #expect(calls.count == 1)
        let (executable, arguments, environment) = try #require(calls.last)
        #expect(executable.path == "/Users/x/.local/bin/claude")
        #expect(arguments == ["plugin", "install", "pacer", "--marketplace", "EricAndrechek/Pacer", "--json"])
        // `claude`'s own folder on the PATH (an npm install needs its `node`),
        // and the caller's environment kept.
        let path = try #require(environment["PATH"]).split(separator: ":").map(String.init)
        #expect(path.first == "/usr/bin")
        #expect(path.contains("/Users/x/.local/bin"))
        #expect(environment["HOME"] == "/Users/x")
    }

    /// What the dialog and the command line show the user before they answer.
    @Test func thePlanSaysWhatItRunsAndWhatChanges() {
        #expect(Self.plan.commandLine == "/Users/x/.local/bin/claude plugin install pacer --marketplace EricAndrechek/Pacer")
        #expect(ClaudePluginInstall.changes.contains { $0.contains("settings.json") })
        #expect(ClaudePluginInstall.changes.contains { $0.contains(ClaudePlugin.marketplaceRepo) })
    }

    // MARK: - What Claude Code said

    @Test func claudeCodesRefusalIsItsOwnMessage() {
        let result = ClaudePluginInstall.CommandResult(
            status: 1,
            stdout: #"{"command":"install","outcome":"failed","plugin":"pacer","scope":"user","message":"Path does not exist: /nowhere","failureCode":"invalid_source"}"# + "\n",
            stderr: "✘ Failed to add marketplace: Path does not exist: /nowhere\n")
        #expect(ClaudePluginInstall.failure(in: result) == .failed("Path does not exist: /nowhere"))
    }

    @Test func anOldClaudeCodeIsToldToUpdate() {
        for option in ["--marketplace", "--json"] {
            let result = ClaudePluginInstall.CommandResult(status: 1, stdout: "",
                                                           stderr: "error: unknown option '\(option)'\n")
            #expect(ClaudePluginInstall.failure(in: result) == .tooOld, "\(option)")
        }
        #expect(ClaudePluginInstall.Failure.tooOld.message.contains("claude update"))
    }

    @Test func withoutJSONTheExitStatusAndStderrDecide() {
        #expect(ClaudePluginInstall.failure(in: .init(status: 0, stdout: "done\n", stderr: "")) == nil)
        #expect(ClaudePluginInstall.failure(in: .init(status: 2, stdout: "", stderr: "first\n✘ git clone failed\n"))
                == .failed("git clone failed"))
        #expect(ClaudePluginInstall.failure(in: .init(status: 3, stdout: "", stderr: ""))
                == .failed("exit status 3"))
        // A JSON "failed" with a zero exit is still a failure.
        #expect(ClaudePluginInstall.failure(in: .init(
            status: 0, stdout: #"{"outcome":"failed","message":"nope"}"#, stderr: "")) == .failed("nope"))
    }

    @Test func notStartingAndTimingOutAreSaidPlainly() {
        let calls = Calls()
        #expect(ClaudePluginInstall.run(Self.plan, confirmed: true, environment: [:],
                                        runner: Self.runner(calls, answering: nil)) == .failed(.couldNotRun))
        let slow = ClaudePluginInstall.CommandResult(status: 15, stdout: "", stderr: "", timedOut: true)
        #expect(ClaudePluginInstall.run(Self.plan, confirmed: true, environment: [:],
                                        runner: Self.runner(calls, answering: slow)) == .failed(.timedOut))
        for failure: ClaudePluginInstall.Failure in [.claudeNotFound, .tooOld, .failed("x"), .couldNotRun, .timedOut] {
            #expect(!failure.message.isEmpty)
            #expect(failure.message.count < 140, "a caption, not a paragraph: \(failure.message)")
        }
    }

    @Test func aLongMessageIsCutToOneLine() {
        let long = String(repeating: "x", count: 500) + "\nsecond line"
        let line = ClaudePluginInstall.oneLine(long)
        #expect(!line.contains("\n"))
        #expect(line.count == 200)
    }

    // MARK: - Finding `claude`

    @Test func claudeIsFoundByOverrideThenPathThenWhereInstallersPutIt() {
        let home = URL(fileURLWithPath: "/Users/x")
        func locate(_ env: [String: String], _ present: Set<String>) -> String? {
            ClaudePluginInstall.locateClaude(environment: env, home: home,
                                             isExecutable: { present.contains($0) })?.path
        }
        let native = "/Users/x/.local/bin/claude"
        #expect(locate([:], [native]) == native, "an app's PATH has none of them")
        #expect(locate(["PATH": "/usr/bin:/opt/tools"], ["/opt/tools/claude", native]) == "/opt/tools/claude")
        #expect(locate(["PACER_CLAUDE": "/custom/claude", "PATH": "/opt/tools"],
                       ["/custom/claude", "/opt/tools/claude"]) == "/custom/claude")
        #expect(locate([:], ["/opt/homebrew/bin/claude"]) == "/opt/homebrew/bin/claude")
        #expect(locate(["PATH": "/usr/bin"], []) == nil)
        #expect(locate(["PATH": ".:bin::/opt/tools"], ["./claude", "bin/claude", "/claude"]) == nil,
                "a relative PATH entry is whatever folder Pacer is in")
        #expect(locate(["PATH": ".:/opt/tools"], ["./claude", "/opt/tools/claude"]) == "/opt/tools/claude")

        let none = ClaudePluginInstall.plan(environment: [:], home: home, isExecutable: { _ in false })
        #expect(none == .failure(.claudeNotFound))
    }

    // MARK: - The real runner, on a script that is not claude

    @Test func theProcessRunnerReturnsStatusAndBothStreams() throws {
        let dir = URL(fileURLWithPath: NSTemporaryDirectory()).appendingPathComponent("runner-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let script = dir.appendingPathComponent("fake-claude")
        try "#!/bin/sh\necho \"out $*\"\necho \"err $GREETING\" >&2\nexit 4\n"
            .write(to: script, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: script.path)

        let result = try #require(ClaudePluginInstall.processRunner(script, ["a", "b"], ["GREETING": "hi"]))
        #expect(result.status == 4)
        #expect(result.stdout == "out a b\n")
        #expect(result.stderr == "err hi\n")
        #expect(!result.timedOut)
        #expect(ClaudePluginInstall.processRunner(dir.appendingPathComponent("missing"), [], [:]) == nil)
    }

    @Test func aChildThatIgnoresTermAndHoldsThePipeIsKilledWithItsGroup() throws {
        let dir = URL(fileURLWithPath: NSTemporaryDirectory()).appendingPathComponent("runner-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let script = dir.appendingPathComponent("stubborn-claude")
        // Ignores SIGTERM, and a grandchild (like git) keeps stdout open.
        try "#!/bin/sh\ntrap '' TERM\n(trap '' TERM; sleep 60) &\necho started\nwhile :; do sleep 1; done\n"
            .write(to: script, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: script.path)

        let start = Date()
        let result = try #require(ClaudePluginInstall.runProcess(script, [], [:], timeout: 0.5, grace: 0.5))
        #expect(result.timedOut)
        #expect(result.stdout.contains("started"))
        #expect(Date().timeIntervalSince(start) < 15, "SIGKILL ends it; nothing waits for the pipe")
        #expect(ClaudePluginInstall.failure(in: result) == .timedOut)
    }
}
