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

    @Test("Looking never has the word that does it, and both plugins are always said")
    func words() async throws {
        let file = TestSandbox.root.appending(path: "words-\(UUID().uuidString)")
        let program = try program(#"""
            echo "$@" >> '\#(file.path)'
            echo '{"limits":{"on":true},"agents":{"on":false,"trouble":"No command."},"changes":[],"byHand":[],"more":1}'
            exit 3
            """#)
        // Its exit code is for scripts. What it says is the answer.
        let found = try await program.lookAtSetup(for: SetupWish(limits: true, agents: false))
        #expect(found.limits.on && found.agents.trouble == "No command." && found.done == nil)
        _ = try await program.setUp(SetupWish(limits: false, agents: true))
        #expect(try String(contentsOf: file, encoding: .utf8) == """
            setup --json --limits --no-agents
            setup --json --no-limits --agents --yes

            """)
    }

    @Test("One that says no JSON says why, and one that is not there is known")
    func troubles() async throws {
        let wish = SetupWish(limits: true, agents: true)
        let broken = try program("echo 'The disk is full.' >&2\nexit 1")
        await #expect(throws: PacerProgramError.failed("The disk is full.")) { try await broken.lookAtSetup(for: wish) }
        let none = PacerProgram(file: TestSandbox.root.appending(path: "nobody"))
        await #expect(throws: PacerProgramError.missing) { try await none.lookAtSetup(for: wish) }
    }

    @Test("Much on both sides at once is no standstill")
    func much() async throws {
        let program = try program("head -c 300000 /dev/zero | tr '\\0' 'e' >&2\nhead -c 300000 /dev/zero | tr '\\0' 'o'")
        let ended = try await program.run([])
        #expect(ended.code == 0 && ended.output.count == 300_000 && ended.errors.count == 300_000)
    }
}
