import Foundation
import PacerCore
import Testing
import PacerTestSandbox
@testable import PacerPace

/// The plugin's opt-in PreToolUse hook (`Skills/hooks/pre-tool-pause.sh`):
/// past the safe limit it refuses tool calls, all but saving work, with a
/// reason that says to checkpoint and wait. The gate is pull-only and a
/// session gates once per wave; this is what reaches a turn already under way.
///
/// The script runs for real, under `/bin/sh`, against a fake `pacer` that
/// answers what an in-process `pacer gate` printed, exited and wrote for a
/// metrics fixture, so the hook reads the real state file format. Fictional
/// accounts.
@Suite("pace: the plugin's opt-in tool gate")
struct PacePreToolHookTests {

    static let repo = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent()   // PacerPaceTests
        .deletingLastPathComponent()   // Tests
        .deletingLastPathComponent()   // PacerCore
        .deletingLastPathComponent()   // repo root
    static let plugin = repo.appendingPathComponent("Skills")
    static let hook = plugin.appendingPathComponent("hooks/pre-tool-pause.sh")
    static let session = "0f3c9a12-aaaa-bbbb-cccc-1234567890ab"

    static func five(_ ratio: String) -> String {
        """
        pacer_rate_limit_used_ratio{account="acct-0001",window="five_hour"} \(ratio)
        pacer_rate_limit_reset_seconds{account="acct-0001",window="five_hour"} 6000
        pacer_account_info{account="acct-0001",name="a",active="true"} 1

        """
    }

    /// A home for the hook and a fake `pacer` (through the plugin's shim,
    /// `PACER_CLI`) that logs each call and answers from `answer/`.
    final class Rig {
        let dir: URL
        var home: URL { dir.appendingPathComponent("home") }
        var paceDir: URL { home.appendingPathComponent(".claude/pace") }
        var cache: URL { paceDir.appendingPathComponent("tool-gate-session-0f3c9a12.cache") }
        var fake: URL { dir.appendingPathComponent("fake-pacer") }

        init() throws {
            dir = URL(fileURLWithPath: TestSandbox.path).appendingPathComponent("hook-\(UUID().uuidString)")
            try FileManager.default.createDirectory(at: home, withIntermediateDirectories: true)
            try FileManager.default.createDirectory(at: dir.appendingPathComponent("answer"),
                                                    withIntermediateDirectories: true)
            try """
            #!/bin/sh
            printf '%s %s\\n' "${CLAUDE_CODE_SESSION_ID:-}" "$*" >>"$RIG/calls"
            [ -f "$RIG/answer/delay" ] && sleep "$(cat "$RIG/answer/delay")"
            state=
            while [ $# -gt 0 ]; do [ "$1" = --state ] && state=$2; shift; done
            [ -n "$state" ] && [ -f "$RIG/answer/state" ] && cp "$RIG/answer/state" "$state"
            [ -f "$RIG/answer/line" ] && cat "$RIG/answer/line"
            exit "$(cat "$RIG/answer/code" 2>/dev/null || echo 2)"

            """.write(to: fake, atomically: true, encoding: .utf8)
            try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: fake.path)
        }
        deinit { try? FileManager.default.removeItem(at: dir) }

        func set(_ name: String, _ text: String?) throws {
            let url = dir.appendingPathComponent("answer/\(name)")
            if let text { try text.write(to: url, atomically: true, encoding: .utf8) }
            else { try? FileManager.default.removeItem(at: url) }
        }

        /// What a real `pacer gate` says for `metrics`, as the fake's answer.
        func answerLikeTheGate(_ metrics: String, pacing: String = "informed") throws {
            let box = try PaceSandbox(metrics: metrics)
            let capture = PaceCapture()
            let io = PaceIO(out: capture.append, err: { _ in }, now: Date.init, sleep: { _ in },
                            get: { PaceHTTP.get($0) }, gitBranch: { _ in nil })
            let state = box.dir.appendingPathComponent("gate.json")
            let code = Pace.run(["gate", "--state", state.path, "--retries", "1"],
                                environment: ["HOME": box.dir.path, "PATH": "/usr/bin:/bin",
                                              "PACER_API": "file://\(box.dir.path)",
                                              "CLAUDE_CODE_SESSION_ID": PacePreToolHookTests.session,
                                              "PACER_PACING": pacing],
                                io: io)
            try set("code", "\(code)\n")
            try set("line", capture.text)
            try set("state", try String(contentsOf: state, encoding: .utf8))
        }

        func answer(code: Int32, line: String = "", state: String? = nil) throws {
            try set("code", "\(code)\n")
            try set("line", line)
            try set("state", state)
        }

        var calls: [String] {
            ((try? String(contentsOf: dir.appendingPathComponent("calls"), encoding: .utf8)) ?? "")
                .split(separator: "\n").map(String.init)
        }

        /// Make the cached verdict `seconds` old.
        func ageCache(by seconds: Int) throws {
            var lines = try String(contentsOf: cache, encoding: .utf8).components(separatedBy: "\n")
            lines[0] = String(Int(Date().timeIntervalSince1970) - seconds)
            try lines.joined(separator: "\n").write(to: cache, atomically: true, encoding: .utf8)
        }

        struct Run {
            let status: Int32
            let out: String
            let err: String
            let seconds: TimeInterval
            /// The reason when the call was refused; nil when it was not.
            var denied: String? {
                guard let data = out.data(using: .utf8),
                      let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                      let specific = object["hookSpecificOutput"] as? [String: Any],
                      specific["hookEventName"] as? String == "PreToolUse",
                      specific["permissionDecision"] as? String == "deny" else { return nil }
                return specific["permissionDecisionReason"] as? String
            }
        }

        func environment(_ extra: [String: String]) -> [String: String] {
            ["PATH": "/usr/bin:/bin", "HOME": home.path, "RIG": dir.path, "PACER_CLI": fake.path,
             "CLAUDE_PLUGIN_ROOT": PacePreToolHookTests.plugin.path, "PACER_TOOL_GATE": "1"]
                .merging(extra) { $1 }
        }

        func process(_ input: String, _ extra: [String: String]) throws -> (Process, Pipe, Pipe) {
            let process = Process()
            process.executableURL = URL(fileURLWithPath: "/bin/sh")
            process.arguments = [PacePreToolHookTests.hook.path]
            process.environment = environment(extra).filter { !$0.value.isEmpty }
            let stdin = Pipe(), out = Pipe(), err = Pipe()
            process.standardInput = stdin
            process.standardOutput = out
            process.standardError = err
            try process.run()
            stdin.fileHandleForWriting.write(Data(input.utf8))
            try stdin.fileHandleForWriting.close()
            return (process, out, err)
        }

        func run(_ input: String, _ extra: [String: String] = [:]) throws -> Run {
            let began = Date()
            let (process, out, err) = try self.process(input, extra)
            let o = out.fileHandleForReading.readDataToEndOfFile()
            let e = err.fileHandleForReading.readDataToEndOfFile()
            process.waitUntilExit()
            return Run(status: process.terminationStatus, out: String(decoding: o, as: UTF8.self),
                       err: String(decoding: e, as: UTF8.self), seconds: Date().timeIntervalSince(began))
        }

        func call(_ tool: String, _ toolInput: String = "{}", _ extra: [String: String] = [:]) throws -> Run {
            try run(PacePreToolHookTests.input(tool, toolInput), extra)
        }
    }

    /// The hook's stdin as Claude Code writes it: compact, `tool_name`
    /// before `tool_input`.
    static func input(_ tool: String, _ toolInput: String, session: String = session) -> String {
        #"{"session_id":"\#(session)","transcript_path":"/tmp/t.jsonl","cwd":"/tmp","permission_mode":"default","hook_event_name":"PreToolUse","tool_name":"\#(tool)","tool_input":\#(toolInput),"tool_use_id":"toolu_01"}"#
    }

    static func bash(_ command: String) -> String {
        let data = try! JSONSerialization.data(withJSONObject: ["command": command, "description": "d"])
        return String(decoding: data, as: UTF8.self)
    }

    // MARK: - Off unless asked for

    @Test func itDoesNothingUnlessTurnedOn() throws {
        let rig = try Rig()
        try rig.answerLikeTheGate(Self.five("0.99"))
        for value in ["", "0", "yes"] {
            let run = try rig.call("Agent", "{}", ["PACER_TOOL_GATE": value])
            #expect(run.status == 0 && run.out.isEmpty && run.err.isEmpty, "PACER_TOOL_GATE=\(value): \(run)")
        }
        #expect(rig.calls.isEmpty, "\(rig.calls)")
        #expect(!FileManager.default.fileExists(atPath: rig.paceDir.path))
    }

    // MARK: - The verdict and its cache

    @Test func roomAllowsEverythingAndOneGateServesTenSeconds() throws {
        let rig = try Rig()
        try rig.answerLikeTheGate(Self.five("0.40"))
        for tool in ["Agent", "Bash", "Grep", "Agent"] {
            let run = try rig.call(tool, tool == "Bash" ? Self.bash("make test") : "{}")
            #expect(run.status == 0 && run.out.isEmpty, "\(tool): \(run)")
        }
        #expect(rig.calls.count == 1, "\(rig.calls)")
        // The session's own login, on the hook's own state file: never the
        // session's verdict, which `status` readers obey.
        #expect(rig.calls.first == "\(Self.session) gate --state \(rig.paceDir.path)/tool-gate-session-0f3c9a12.json --retries 1",
                "\(rig.calls)")
        try rig.ageCache(by: 11)
        _ = try rig.call("Agent")
        #expect(rig.calls.count == 2, "a verdict 11 seconds old is asked again: \(rig.calls)")
    }

    @Test func pastTheSafeLimitItRefusesWithTheGatesNumbers() throws {
        let rig = try Rig()
        try rig.answerLikeTheGate(Self.five("0.99"))
        let run = try rig.call("Agent", #"{"prompt":"build it","subagent_type":"general-purpose"}"#)
        #expect(run.status == 0, "\(run)")
        let reason = try #require(run.denied, "\(run.out)")
        #expect(reason.hasPrefix("Pacer: 5h at 99% (safe limit 98%) on this session's login. Checkpoint your work now, then run `"),
                "\(reason)")
        #expect(reason.contains("\(Self.plugin.path)/pacer/pacer wait --through-next-pause` in the background and stop until it exits."),
                "\(reason)")
        #expect(reason.contains("only saving work runs: Read, Write, Edit, and Bash commands that start with git or pacer"),
                "\(reason)")
        // A cache hit says the same, without asking again.
        #expect(try rig.call("Task").denied == reason)
        #expect(rig.calls.count == 1)
    }

    /// Gate-only pacing (a session's default) prints no percentage, and the
    /// refusal does not either.
    @Test func aGateOnlySessionIsRefusedWithoutNumbers() throws {
        let rig = try Rig()
        try rig.answerLikeTheGate(Self.five("0.99"), pacing: "gate")
        let reason = try #require(try rig.call("Agent").denied)
        #expect(reason.hasPrefix("Pacer: 5h is at its limit on this session's login. Checkpoint your work now"), "\(reason)")
        #expect(reason.range(of: #"\d+(\.\d+)?%"#, options: .regularExpression) == nil, "\(reason)")
    }

    /// While refusing, what saving work needs still runs: reading, finding
    /// and writing files, and Bash that runs git or pacer. Everything else,
    /// subagents first, is refused.
    @Test func savingWorkStillRuns() throws {
        let rig = try Rig()
        try rig.answerLikeTheGate(Self.five("0.99"))
        let allowed: [(String, String)] = [
            ("Read", #"{"file_path":"/tmp/x"}"#), ("Write", #"{"file_path":"/tmp/x","content":"y"}"#),
            ("Edit", "{}"), ("MultiEdit", "{}"), ("NotebookEdit", "{}"), ("TodoWrite", "{}"),
            ("Grep", #"{"pattern":"TODO"}"#), ("Glob", #"{"pattern":"**/*.swift"}"#), ("LS", #"{"path":"/tmp"}"#),
            ("Bash", Self.bash("git add -A && git commit -m \"$(cat <<'EOF'\npace-checkpoint; a | b\nEOF\n)\"")),
            ("Bash", Self.bash("cd /tmp/repo && git push -u origin HEAD")),
            ("Bash", Self.bash("cd \"/tmp/a b\"; GIT_EDITOR=true git rebase --continue")),
            ("Bash", Self.bash("\(Self.plugin.path)/pacer/pacer wait --through-next-pause")),
            ("Bash", Self.bash("\"/Users/x/My Plugins/pacer/pacer\" status")),
            ("Bash", Self.bash("PACE_RUN=a ~/.claude/skills/pacer/pacer gate --model opus")),
            ("Bash", Self.bash("\n  pacer report")),
        ]
        for (tool, toolInput) in allowed {
            let run = try rig.call(tool, toolInput)
            #expect(run.status == 0 && run.out.isEmpty, "\(tool) \(toolInput) was refused: \(run.out)")
        }
        let refused: [(String, String)] = [
            ("Agent", "{}"), ("Task", "{}"), ("WebFetch", #"{"url":"https://example.invalid"}"#),
            ("WebSearch", "{}"), ("Skill", "{}"), ("mcp__github__create_issue", #"{"tool_name":"x"}"#),
            ("Bash", Self.bash("make test")), ("Bash", Self.bash("make test && git commit -am x")),
            ("Bash", Self.bash("cd /tmp/repo")), ("Bash", Self.bash("pacerish --help")),
            ("Bash", Self.bash("echo git")),
        ]
        for (tool, toolInput) in refused {
            #expect(try rig.call(tool, toolInput).denied != nil, "\(tool) \(toolInput) was allowed")
        }
        #expect(rig.calls.count == 1)
    }

    // MARK: - Never refused on no signal or its own error

    @Test func noSignalFromPacerNeverRefuses() throws {
        for (code, line) in [(Int32(2), "pacer: Pacer.app is not installed on this Mac. No signal: proceed ungated.\n"),
                             (2, "pace: no Pacer to read. Proceeding ungated.\n"),
                             (4, "pace: Pacer answered HTTP 500. NOT gating.\n"),
                             (1, "pace: unknown flag\n"), (3, "")] {
            let rig = try Rig()
            try rig.answer(code: code, line: line)
            let run = try rig.call("Agent")
            #expect(run.status == 0 && run.out.isEmpty, "exit \(code): \(run)")
            // Cached too: no signal is not asked again on every call.
            _ = try rig.call("Agent")
            #expect(rig.calls.count == 1, "exit \(code): \(rig.calls)")
        }
    }

    @Test func itsOwnErrorsNeverRefuse() throws {
        let rig = try Rig()
        try rig.answerLikeTheGate(Self.five("0.99"))
        // Input it cannot read, or with no usable session id.
        for input in ["", "not json", #"{"tool_name":"Agent"}"#,
                      Self.input("Agent", "{}", session: "../../etc"), Self.input("Agent", "{}", session: "")] {
            let run = try rig.run(input)
            #expect(run.status == 0 && run.out.isEmpty, "\(input): \(run)")
        }
        #expect(rig.calls.isEmpty, "\(rig.calls)")
        // Nowhere to keep a cache: HOME is a file.
        let file = rig.dir.appendingPathComponent("a-file")
        try "x".write(to: file, atomically: true, encoding: .utf8)
        let homeless = try rig.call("Agent", "{}", ["HOME": file.path])
        #expect(homeless.status == 0 && homeless.out.isEmpty, "\(homeless)")
        // A cache someone cut short or edited is asked again, not obeyed.
        try FileManager.default.createDirectory(at: rig.paceDir, withIntermediateDirectories: true)
        try "garbage\ndeny\n".write(to: rig.cache, atomically: true, encoding: .utf8)
        try rig.answerLikeTheGate(Self.five("0.40"))
        let mended = try rig.call("Agent")
        #expect(mended.out.isEmpty, "\(mended)")
        // A tool it cannot name is allowed.
        try rig.answerLikeTheGate(Self.five("0.99"))
        try rig.ageCache(by: 30)
        let unnamed = try rig.run(#"{"session_id":"\#(Self.session)","tool_input":{}}"#)
        #expect(unnamed.out.isEmpty, "\(unnamed)")
    }

    // MARK: - Cost

    /// Parallel tool calls in one turn miss the cache together: one gate.
    @Test func aBurstOfParallelCallsCostsOneGate() throws {
        let rig = try Rig()
        try rig.answerLikeTheGate(Self.five("0.99"))
        try rig.set("delay", "0.4\n")
        let started = try (0..<6).map { _ in try rig.process(Self.input("Agent", "{}"), [:]) }
        var refused = 0
        for (process, out, _) in started {
            let data = out.fileHandleForReading.readDataToEndOfFile()
            process.waitUntilExit()
            if String(decoding: data, as: UTF8.self).contains("\"permissionDecision\":\"deny\"") { refused += 1 }
        }
        #expect(rig.calls.count == 1, "\(rig.calls)")
        #expect(refused == 6)
    }

    /// A hit is a file and the clock: no `pacer`. Generous here (a test
    /// machine is busy); measured at a few milliseconds.
    @Test func aCacheHitRunsNoPacer() throws {
        let rig = try Rig()
        try rig.answerLikeTheGate(Self.five("0.40"))
        _ = try rig.call("Agent")
        var times: [TimeInterval] = []
        for _ in 0..<10 { times.append(try rig.call("Agent").seconds) }
        #expect(rig.calls.count == 1)
        #expect(times.sorted()[5] < 0.25, "\(times)")
    }

    // MARK: - Shipped and wired

    @Test func thePluginRunsItBeforeEveryTool() throws {
        let data = try Data(contentsOf: Self.plugin.appendingPathComponent("hooks/hooks.json"))
        let hooks = try #require((try JSONSerialization.jsonObject(with: data) as? [String: Any])?["hooks"] as? [String: Any])
        let pre = try #require(hooks["PreToolUse"] as? [[String: Any]])
        #expect(pre.count == 1)
        #expect(pre.first?["matcher"] as? String == "*")
        let command = try #require((pre.first?["hooks"] as? [[String: Any]])?.first)
        #expect(command["command"] as? String == #""${CLAUDE_PLUGIN_ROOT}"/hooks/pre-tool-pause.sh"#)
        // A hook that hangs must not hold a tool call for Claude Code's default 600 s.
        #expect((command["timeout"] as? Int).map { $0 <= 30 } == true)
        #expect(hooks["SessionStart"] != nil)
        #expect(FileManager.default.isExecutableFile(atPath: Self.hook.path))
    }

    /// Its files go when the session's do: a week untouched.
    @Test func itsFilesArePrunedWithTheSessions() throws {
        let rig = try Rig()
        try FileManager.default.createDirectory(at: rig.paceDir, withIntermediateDirectories: true)
        let old = Date().addingTimeInterval(-8 * 86_400)
        var kept: [URL] = [], gone: [URL] = []
        for name in ["tool-gate-session-deadbeef.json", "tool-gate-session-deadbeef.cache"] {
            let url = rig.paceDir.appendingPathComponent(name)
            try "x".write(to: url, atomically: true, encoding: .utf8)
            try FileManager.default.setAttributes([.modificationDate: old], ofItemAtPath: url.path)
            gone.append(url)
        }
        for name in ["tool-gate-session-cafe0001.cache", "tool-gate-notes.txt"] {
            let url = rig.paceDir.appendingPathComponent(name)
            try "x".write(to: url, atomically: true, encoding: .utf8)
            if name.hasSuffix(".txt") {
                try FileManager.default.setAttributes([.modificationDate: old], ofItemAtPath: url.path)
            }
            kept.append(url)
        }
        PaceStateFile.pruneSessionFiles(beside: rig.paceDir.appendingPathComponent("state-session-0f3c9a12.json").path,
                                        now: Date())
        for url in gone { #expect(!FileManager.default.fileExists(atPath: url.path), "\(url.lastPathComponent)") }
        for url in kept { #expect(FileManager.default.fileExists(atPath: url.path), "\(url.lastPathComponent)") }
    }
}
