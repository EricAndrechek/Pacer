import Foundation
import PacerTestSandbox
import Testing
@testable import PacerClient

@Suite("The program in the bundle")
struct ProgramTests {
    /// One that is a few lines of shell.
    private func program(_ lines: String) throws -> PacerProgram {
        let file = TestSandbox.root.appending(path: "program-\(UUID().uuidString)")
        try "#!/bin/sh\n\(lines)\n".write(to: file, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: file.path)
        return PacerProgram(file: file, environment: ["PATH": "/usr/bin:/bin"])
    }

    @Test("Looking never has the word that does it, and all that is wanted is always said")
    func words() async throws {
        let file = TestSandbox.root.appending(path: "words-\(UUID().uuidString)")
        let program = try program(#"""
            echo "$@" >> '\#(file.path)'
            echo '{"limits":{"on":true},"agents":{"on":false,"trouble":"No command."},"changes":[],"byHand":[],"more":1}'
            exit 3
            """#)
        // Its exit code is for scripts. What it says is the answer.
        let found = try await program.lookAtSetup(for: SetupWish(limits: true, agents: false, requests: true))
        #expect(found.limits.on && found.agents.trouble == "No command." && found.done == nil)
        _ = try await program.setUp(SetupWish(limits: false, agents: true, requests: false))
        #expect(try String(contentsOf: file, encoding: .utf8) == """
            setup --json --limits --no-agents --background-requests
            setup --json --no-limits --agents --no-background-requests --yes

            """)
    }

    /// Or it would take the app's word about its switches for that of somebody at a terminal
    /// (`core/docs/reports.md`, "In the Mac app").
    @Test("It knows that the app asks")
    func whoAsks() async throws {
        let ended = try await program(#"printf '%s' "$PACER_ASKED_BY $*""#).run(["telemetry", "usage", "off"])
        #expect(String(decoding: ended.output, as: UTF8.self) == "app telemetry usage off")
    }

    @Test("It is not given what a Claude Code session gave to the app that was opened from it")
    func environment() {
        let person = ["PATH": "/usr/bin", "HOME": "/Users/x", "OTEL_LOGS_EXPORTER": "otlp", "CLAUDE_CONFIG_DIR": "/Users/x/work"]
        // Somebody's own, as from a terminal that is no session.
        #expect(PacerProgram.environment(of: person) == person)
        let session = person.merging(["CLAUDECODE": "1", "CLAUDE_CODE_ENABLE_TELEMETRY": "1", "CLAUDE_CODE_SESSION_ID": "abc"]) { $1 }
        #expect(PacerProgram.environment(of: session)
                == ["PATH": "/usr/bin", "HOME": "/Users/x", "OTEL_LOGS_EXPORTER": "otlp"])
    }

    @Test("Why Claude Code does not tell of its requests", arguments: [
        (#""on":true"#, nil), (#""on":false"#, nil),
        (#""on":false,"why":"other","name":"OTEL_LOGS_EXPORTER","path":"~/.claude/settings.json""#,
         .other(name: "OTEL_LOGS_EXPORTER", path: "~/.claude/settings.json")),
        (#""on":false,"why":"other","name":"OTEL_LOGS_EXPORTER""#, .other(name: "OTEL_LOGS_EXPORTER", path: nil)),
        (#""on":false,"why":"no-service""#, .noService), (#""on":false,"why":"old""#, .old),
        (#""on":false,"why":"declined""#, .declined),
        (#""on":false,"why":"No port is free.""#, .trouble("No port is free.")),
        (#""on":false,"trouble":"No port is free.""#, .trouble("No port is free.")),
    ] as [(String, SetupAnswer.Requests.Why?)])
    func requests(_ said: String, _ why: SetupAnswer.Requests.Why?) async throws {
        let answer = #"{"requests":{\#(said)},"limits":{"on":true},"agents":{"on":true},"changes":[],"byHand":[]}"#
        let found = try await program("echo '\(answer)'").lookAtSetup(for: SetupWish(limits: true, agents: true, requests: true))
        #expect(found.requests?.why == why)
        #expect(found.requests?.on == said.contains("true"))
    }

    @Test("The statusline's step, which an older program does not say", arguments: [
        ("", nil), (#""statuslineStep":true,"#, true), (#""statuslineStep":false,"#, false),
    ] as [(String, Bool?)])
    func step(_ said: String, _ has: Bool?) async throws {
        let answer = #"{\#(said)"limits":{"on":true},"agents":{"on":true},"changes":[],"byHand":[]}"#
        let found = try await program("echo '\(answer)'").lookAtSetup(for: SetupWish(limits: true, agents: true, requests: true))
        #expect(found.statuslineStep == has)
    }

    @Test("One that says no JSON says why, and one that is not there is known")
    func troubles() async throws {
        let wish = SetupWish(limits: true, agents: true, requests: true)
        let broken = try program("echo 'The disk is full.' >&2\nexit 1")
        await #expect(throws: PacerProgramError.failed("The disk is full.")) { try await broken.lookAtSetup(for: wish) }
        let none = PacerProgram(file: TestSandbox.root.appending(path: "nobody"))
        await #expect(throws: PacerProgramError.missing) { try await none.lookAtSetup(for: wish) }
    }

    /// As an "off" sent while the engine does not answer: a program stuck on something must not
    /// keep the app waiting for ever.
    @Test("One that does not end in its time is stopped, also one that does not stop when told")
    func tooLong() async throws {
        let pids = TestSandbox.root.appending(path: "pids-\(UUID().uuidString)")
        for hangs in ["exec sleep 600", "trap '' TERM\nexec sleep 600"] {
            let program = try program("echo $$ >> '\(pids.path)'\n\(hangs)")
            let since = ContinuousClock.now
            await #expect(throws: PacerProgramError.tooLong) {
                try await program.run(["telemetry", "usage", "off"], within: .milliseconds(300), grace: .milliseconds(300))
            }
            #expect(ContinuousClock.now - since < .seconds(10))
        }
        let all = try String(contentsOf: pids, encoding: .utf8).split(separator: "\n").compactMap { pid_t($0) }
        #expect(all.count == 2)
        for pid in all { #expect(kill(pid, 0) == -1 && errno == ESRCH, "\(pid) still runs") }
        // One that ends in its time is as `run` has it.
        let ended = try await program("printf done\nexit 3").run([], within: .seconds(30))
        #expect(ended.code == 3 && String(decoding: ended.output, as: UTF8.self) == "done")
    }

    @Test("Much on both sides at once is no standstill")
    func much() async throws {
        let program = try program("head -c 300000 /dev/zero | tr '\\0' 'e' >&2\nhead -c 300000 /dev/zero | tr '\\0' 'o'")
        let ended = try await program.run([])
        #expect(ended.code == 0 && ended.output.count == 300_000 && ended.errors.count == 300_000)
    }
}
