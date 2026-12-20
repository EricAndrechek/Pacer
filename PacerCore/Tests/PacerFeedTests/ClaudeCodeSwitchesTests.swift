import Foundation
import PacerClient
import PacerCore
import Synchronization
import Testing
@testable import PacerFeed

private func row(_ part: ClaudeCodePart, _ lines: ClaudeCodeLines?) -> ClaudeCodeLines.Row {
    lines!.rows.first { $0.part == part }!
}

@Suite("What the card of Claude Code's settings says")
struct ClaudeCodeLinesTests {
    private let shell = ShellStartup.Telemetry(name: "OTEL_LOGS_EXPORTER", path: "~/.zshrc")

    @Test("Each switch is as the thing itself is")
    func asThingsAre() throws {
        let answer = try setupAnswer(limits: (true, nil), agents: (false, nil), requests: #""on":true"#)
        let lines = ClaudeCodeLines(.init(answer), inBackground: true)
        #expect(lines.rows.map(\.part) == [.limits, .requests, .agents])
        #expect(lines.rows.map(\.isOn) == [true, true, false])
        #expect(lines.rows.allSatisfy { $0.canChange && !$0.needsYou && !$0.isBusy })
    }

    @Test("Telemetry of somebody else's is named, with where it is, and the switch stays off")
    func otherTelemetry() throws {
        func requests(_ why: String, shell: ShellStartup.Telemetry? = nil) throws -> ClaudeCodeLines.Row {
            row(.requests, ClaudeCodeLines(.init(try setupAnswer(requests: why), shell: shell), inBackground: true))
        }
        let inSettings = try requests(#""on":false,"why":"other","name":"OTEL_LOGS_EXPORTER","path":"~/.claude/settings.json""#)
        #expect(inSettings.detail
                == "Telemetry is already set up by OTEL_LOGS_EXPORTER in ~/.claude/settings.json, so Pacer leaves it alone.")
        #expect(!inSettings.isOn && !inSettings.canChange)
        #expect(try requests(#""on":false,"why":"other","name":"OTEL_LOGS_EXPORTER""#).detail.contains("in this Mac's environment"))
        // The program cannot see a shell's, and so says nothing of it.
        let inShell = try requests(#""on":false"#, shell: shell)
        #expect(inShell.detail.contains("OTEL_LOGS_EXPORTER in ~/.zshrc") && !inShell.canChange)
        // Pacer's lines go before it: that is for them to know, and to undo.
        let both = try requests(#""on":true"#, shell: shell)
        #expect(both.isOn && both.canChange && both.needsYou)
    }

    @Test("Without the engine in the background nobody would listen")
    func background() throws {
        func requests(_ said: String, _ inBackground: Bool?) throws -> ClaudeCodeLines.Row {
            row(.requests, ClaudeCodeLines(.init(try setupAnswer(requests: said)), inBackground: inBackground))
        }
        let off = try requests(#""on":false"#, false)
        #expect(off.detail == "It needs “Keep counting in the background”, which is off." && !off.canChange)
        #expect(try requests(#""on":false,"why":"declined""#, true).canChange)
        // Nobody knows yet, so nothing is said of it.
        let unknown = try requests(#""on":false"#, nil)
        #expect(!unknown.canChange && !unknown.detail.contains("background"))
        // It was turned off after the lines were written. They can go, and nothing hides them.
        let on = try requests(#""on":true"#, false)
        #expect(on.isOn && on.canChange && on.needsYou)
    }

    @Test("Why one cannot work, and what does the same in another way")
    func others() throws {
        let old = try setupAnswer(limits: (false, "Claude Code 2.0.1, used here last, is too old for it."),
                                  agents: (true, "Plugins are turned off."), requests: #""on":false,"why":"old""#)
        let lines = ClaudeCodeLines(.init(old), inBackground: true)
        #expect(row(.limits, lines).detail.contains("too old"))
        #expect(row(.agents, lines).needsYou)
        #expect(!row(.requests, lines).canChange)
        let step = ClaudeCodeLines(.init(try setupAnswer(requests: #""on":false"#, more: #""statuslineStep":true,"#)), inBackground: true)
        #expect(row(.limits, step).detail == "Your statusline tells Pacer of them.")
        let off = try setupAnswer()
        #expect(row(.agents, ClaudeCodeLines(.init(off, hasOldCopy: true), inBackground: true)).detail == "Agents use the copy from Pacer 0.9.")
        #expect(row(.agents, ClaudeCodeLines(.init(off, hasPluginFromGitHub: true), inBackground: true)).detail.contains("GitHub"))
        // An engine that does not say it.
        #expect(!row(.requests, ClaudeCodeLines(.init(off), inBackground: true)).canChange)
    }
}

/// Claude Code's settings as a test has them, and a program that changes them as `pacer setup` does.
private final class ClaudeCode: Sendable {
    let now = Mutex(SetupWish(limits: true, agents: false, requests: false))
    let written = Mutex<[SetupWish]>([])
    /// What it says of the requests while they are off.
    let why = Mutex("")
    /// What each look at a change shows beside the wish, and what writing then says.
    let line = Mutex("")
    let failure = Mutex<String?>(nil)
    let byHand = Mutex("")

    private func answer(_ wish: SetupWish, done: String? = nil) throws -> SetupAnswer {
        let (now, why) = (now.withLock { $0 }, why.withLock { $0 })
        let byHand = byHand.withLock { $0 }
        let isBlocked = !why.isEmpty && wish.requests && !now.requests
        let differs = wish.limits != now.limits || wish.agents != now.agents || (wish.requests != now.requests && !isBlocked)
        let change = #"{"path":"~/.claude/settings.json","adds":["\#(wish) \#(line.withLock { $0 })"],"removes":[]}"#
        return try setupAnswer(limits: (now.limits, nil), agents: (now.agents, nil),
                               requests: #""on":\#(now.requests)\#(now.requests ? "" : why)"#,
                               changes: differs && byHand.isEmpty ? change : "", byHand: differs ? byHand : "", done: done)
    }

    @MainActor func switches(shell: ShellStartup.Telemetry? = nil) -> ClaudeCodeSwitches {
        ClaudeCodeSwitches(tools: ClaudeCodeTools(
            look: { try self.answer($0) },
            setUp: { wish in
                self.written.withLock { $0.append(wish) }
                if let failure = self.failure.withLock({ $0 }) {
                    return try self.answer(wish, done: #"{"isAll":false,"failed":[{"about":"settings","path":"~/.claude/settings.json","why":"\#(failure)"}]}"#)
                }
                self.now.withLock { $0 = wish }
                return try self.answer(wish, done: #"{"isAll":true,"failed":[]}"#)
            },
            shellTelemetry: { shell },
            before: { (false, false) }))
    }
}

@MainActor
@Suite("The switches for Claude Code's settings")
struct ClaudeCodeSwitchesTests {
    @Test("A press only shows the lines, and the button below them writes them")
    func asksFirst() async {
        let claude = ClaudeCode()
        let switches = claude.switches()
        await switches.look()
        #expect(switches.question == nil)

        await switches.turn(.agents, true)
        #expect(switches.question?.yes == "Turn On")
        #expect(switches.question?.changes.parts.first?.title == "Written to ~/.claude/settings.json")
        #expect(row(.agents, switches.lines(inBackground: true)).isOn)
        #expect(claude.written.withLock { $0 }.isEmpty)

        switches.cancel()
        #expect(switches.question == nil)
        #expect(!row(.agents, switches.lines(inBackground: true)).isOn)
        #expect(claude.written.withLock { $0 }.isEmpty)

        await switches.turn(.agents, true)
        await switches.write()
        // The others stay as they are.
        #expect(claude.written.withLock { $0 } == [SetupWish(limits: true, agents: true, requests: false)])
        let lines = switches.lines(inBackground: true)
        #expect(row(.agents, lines).isOn && row(.agents, lines).canChange && !row(.agents, lines).needsYou)

        await switches.turn(.agents, false)
        #expect(switches.question?.yes == "Turn Off")
    }

    /// The owner's: everything looked on, and nothing had been written.
    @Test("What was not done does not look done, and says why")
    func notDone() async {
        let claude = ClaudeCode()
        let switches = claude.switches()
        await switches.look()
        // It stood in the way only once it was pressed.
        claude.why.withLock { $0 = #","why":"other","name":"OTEL_LOGS_EXPORTER","path":"~/.claude/settings.json""# }
        await switches.turn(.requests, true)
        #expect(switches.question == nil)
        let requests = row(.requests, switches.lines(inBackground: true))
        #expect(!requests.isOn && requests.detail.hasPrefix("Telemetry is already set up by OTEL_LOGS_EXPORTER"))

        // Nor one in a file that the program does not read.
        let theirs = ClaudeCode().switches(shell: .init(name: "OTEL_LOGS_EXPORTER", path: "~/.zshrc"))
        await theirs.turn(.requests, true)
        #expect(theirs.question == nil)
        #expect(row(.requests, theirs.lines(inBackground: true)).detail.contains("OTEL_LOGS_EXPORTER in ~/.zshrc"))

        claude.failure.withLock { $0 = "it is read-only." }
        await switches.turn(.agents, true)
        await switches.write()
        let agents = row(.agents, switches.lines(inBackground: true))
        #expect(!agents.isOn && agents.needsYou && agents.canChange)
        #expect(agents.detail == "~/.claude/settings.json: it is read-only.")

        // They did it themselves, so what went wrong is over.
        claude.now.withLock { $0.agents = true }
        await switches.look()
        let after = row(.agents, switches.lines(inBackground: true))
        #expect(after.isOn && !after.needsYou)
    }

    @Test("A file that Pacer leaves alone has the lines to copy and no button that writes")
    func byHand() async {
        let claude = ClaudeCode()
        claude.byHand.withLock { $0 = #"{"path":"~/.claude/settings.json","why":"it is not JSON","adds":"\"a\": 1"}"# }
        let switches = claude.switches()
        await switches.look()
        await switches.turn(.agents, true)
        #expect(switches.question != nil && switches.question?.yes == nil)
        await switches.write()
        #expect(claude.written.withLock { $0 }.isEmpty)
        switches.cancel()
        #expect(!row(.agents, switches.lines(inBackground: true)).isOn)
    }

    @Test("Only what they have seen is written: a file that changed meanwhile is shown anew")
    func changedMeanwhile() async {
        let claude = ClaudeCode()
        let switches = claude.switches()
        await switches.look()
        await switches.turn(.agents, true)
        claude.line.withLock { $0 = "and more" }
        await switches.write()
        #expect(claude.written.withLock { $0 }.isEmpty)
        #expect(switches.question?.isNew == true)
        await switches.write()
        #expect(claude.written.withLock { $0 }.count == 1)
    }

    @Test("What somebody changed in the file since goes into the next wish, and one that is so already is not asked")
    func looksAnew() async {
        let claude = ClaudeCode()
        let switches = claude.switches()
        await switches.look()
        claude.now.withLock { $0 = SetupWish(limits: false, agents: true, requests: false) }
        await switches.turn(.agents, true)
        #expect(switches.question == nil)
        #expect(row(.agents, switches.lines(inBackground: true)).isOn)
        #expect(!row(.limits, switches.lines(inBackground: true)).isOn)
        await switches.turn(.agents, false)
        await switches.write()
        #expect(claude.written.withLock { $0 } == [SetupWish(limits: false, agents: false, requests: false)])
    }

    @Test("What is there and is not as this Pacer writes it can be put right, with every switch as it is")
    func putRight() async throws {
        let isRight = Mutex(false)
        let wishes = Mutex<[SetupWish]>([])
        @Sendable func answer(_ wish: SetupWish) throws -> SetupAnswer {
            try setupAnswer(limits: (true, nil), requests: #""on":true"#, changes: isRight.withLock { $0 } ? "" :
                #"{"path":"~/.claude/settings.json","adds":["\"OTEL_EXPORTER_OTLP_LOGS_ENDPOINT\": 1"],"removes":[]}"#)
        }
        let switches = ClaudeCodeSwitches(tools: ClaudeCodeTools(
            look: { try answer($0) },
            setUp: { wish in
                wishes.withLock { $0.append(wish) }
                isRight.withLock { $0 = true }
                return try answer(wish)
            },
            shellTelemetry: { nil }, before: { (false, false) }))
        await switches.look()
        #expect(switches.lines(inBackground: true)?.isOutOfDate == true)
        await switches.putRight()
        #expect(switches.question?.part == nil && switches.question?.yes == "Put It Right")
        await switches.write()
        #expect(wishes.withLock { $0 } == [SetupWish(limits: true, agents: false, requests: true)])
        #expect(switches.lines(inBackground: true)?.isOutOfDate == false)
    }

    @Test("A program that is not there is said once, and nothing looks on or off")
    func noProgram() async {
        let switches = ClaudeCodeSwitches(tools: ClaudeCodeTools(
            look: { _ in throw PacerProgramError.missing }, setUp: { _ in throw PacerProgramError.missing },
            shellTelemetry: { nil }, before: { (false, false) }))
        await switches.look()
        #expect(switches.lines(inBackground: true) == nil)
        #expect(switches.trouble == "Pacer's engine is missing from this copy of the app.")
    }
}
