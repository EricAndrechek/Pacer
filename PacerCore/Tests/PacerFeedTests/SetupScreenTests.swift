import Foundation
import PacerClient
import PacerCore
import Testing
@testable import PacerFeed

/// What the program says, with what a test is about.
func setupAnswer(limits: (on: Bool, trouble: String?) = (false, nil), agents: (on: Bool, trouble: String?) = (false, nil),
                 requests: String? = nil, changes: String = "", byHand: String = "", done: String? = nil,
                 more: String = "") throws -> SetupAnswer {
    func plugin(_ it: (on: Bool, trouble: String?)) -> String {
        #"{"on":\#(it.on)\#(it.trouble.map { #","trouble":"\#($0)""# } ?? "")}"#
    }
    let telling = requests.map { #""requests":{\#($0)},"# } ?? ""
    let text = #"{\#(more)\#(telling)"limits":\#(plugin(limits)),"agents":\#(plugin(agents)),"changes":[\#(changes)],"byHand":[\#(byHand)]\#(done.map { #","done":\#($0)"# } ?? "")}"#
    return try JSONDecoder().decode(SetupAnswer.self, from: Data(text.utf8))
}

private func row(_ part: SetupPart, _ screen: SetupScreen) -> SetupScreen.Row { screen.rows.first { $0.part == part }! }

@Suite("The screen that sets Pacer up")
struct SetupScreenTests {
    private var found: SetupFound {
        var found = SetupFound()
        found.background = .off
        found.notices = .notAsked
        found.command = .off
        return found
    }

    @Test("Before anything is done it says what each switch would do, and agents are off")
    func choosing() throws {
        var found = found
        found.program = try setupAnswer(changes: #"{"path":"~/.claude/settings.json","adds":["\"a\": 1"],"removes":[]}"#)
        let screen = SetupScreen(stage: .choosing, choices: .usual, found: found)
        #expect(screen.title == "Set up Pacer")
        #expect(screen.rows.map(\.part) == SetupPart.allCases)
        #expect(screen.rows.map(\.mark) == [true, true, true, true, false].map { .switch(on: $0, canChange: true) })
        #expect(row(.limits, screen).hasChanges)
        #expect(!row(.agents, screen).hasChanges)
        #expect(row(.command, screen).detail.hasSuffix(SetupScreen.passwordWarning))
        #expect(screen.progress == nil)
    }

    @Test("With limits off the link to what changes is at the switch that still changes something")
    func changesOfAgents() throws {
        var found = found
        found.program = try setupAnswer(changes: #"{"path":"~/.claude/settings.json","adds":["\"a\": 1"],"removes":[]}"#)
        let screen = SetupScreen(stage: .choosing, choices: SetupChoices([.command, .agents]), found: found)
        #expect(!row(.limits, screen).hasChanges)
        #expect(row(.agents, screen).hasChanges)
    }

    /// One rule for the first position of the command's switch, whatever macOS the test runs on.
    @Test("The command is off at first where it asks for a password and macOS distrusts the script")
    func firstPositionOfTheCommand() {
        func on(_ state: CommandLink.State, _ password: Bool, _ distrusts: Bool) -> Bool {
            SetupChoices.first(command: state, needsPassword: password, distrusts: distrusts)[.command]
        }
        #expect(!on(.off, true, true))
        #expect(on(.off, false, true))
        #expect(on(.off, true, false))
        #expect(on(.off, false, false))
        // What is there stays.
        #expect(on(.on, true, true))
        #expect(on(.homebrew(path: "/opt/homebrew/bin/pacer"), true, true))
        // Nothing else changes.
        #expect(SetupChoices.first(command: .off, needsPassword: true, distrusts: true)[.background])
    }

    @Test("What was decided elsewhere is shown and cannot be changed here")
    func fixed() {
        var found = found
        found.command = .homebrew(path: "/opt/homebrew/bin/pacer")
        var command = row(.command, SetupScreen(stage: .choosing, choices: .init([]), found: found))
        #expect(command.mark == .switch(on: true, canChange: false))
        found.command = .taken(path: "/usr/local/bin/pacer")
        command = row(.command, SetupScreen(stage: .choosing, choices: .usual, found: found))
        #expect(command.mark == .switch(on: false, canChange: false))
        #expect(command.detail == "Another pacer is at /usr/local/bin/pacer. It stays.")
    }

    /// The plugin starts Pacer by a link of the app's own (`ProgramLink`), so nobody has to give
    /// a password for a command that they do not want.
    @Test("Agents wait also where no terminal has the command")
    func agentsDoNotNeedTheCommand() throws {
        var found = found
        for command in [CommandLink.State.off, .taken(path: "/usr/local/bin/pacer")] {
            found.command = command
            #expect(!row(.agents, SetupScreen(stage: .choosing, choices: .init([.agents]), found: found)).needsYou)
        }
        found.program = try setupAnswer(agents: (true, nil))
        #expect(!row(.agents, SetupScreen(stage: .done, choices: .init([.agents]), found: found)).needsYou)
    }

    @Test("While it works, what is done, what it is at and what comes next")
    func working() {
        var found = found
        found.background = .on
        let screen = SetupScreen(stage: .working(.notices), choices: .usual, found: found)
        #expect(screen.rows.map(\.mark) == [.done, .done, .working, .next, .switch(on: false, canChange: false)])
        #expect(row(.notices, screen).detail == "Waiting for your answer to macOS.")
    }

    @Test("At its end it asks for what is left, each with its own button")
    func done() throws {
        var found = found
        found.background = .needsApproval
        found.notices = .refused
        found.command = .on
        found.program = try setupAnswer(limits: (true, nil))
        let progress = HistoryProgress(text: "Reading your history", share: 0.4)
        let failed = [SetupPart.command: "It needs your password once."]
        let screen = SetupScreen(stage: .done, choices: .usual, found: found, failed: failed, progress: progress)
        #expect(screen.title == "Almost done")
        #expect(screen.subtitle == "Three things need you.")
        #expect(screen.rows.filter(\.needsYou).map(\.mark) ==
                [.button(.openLoginItems), .button(.openNoticeSettings), .button(.tryAgain(.command))])
        #expect(screen.progress == progress)

        found.background = .on
        found.notices = .allowed
        let all = SetupScreen(stage: .done, choices: .usual, found: found)
        #expect(all.title == "All set")
        #expect(!all.rows.contains { $0.needsYou })
        // With the bar there it looks as if one had to stay.
        let meanwhile = SetupScreen(stage: .done, choices: .usual, found: found, progress: progress)
        #expect(meanwhile.title == "All set")
        #expect(meanwhile.subtitle == "No need to wait: your history comes in by itself.")
    }

    @Test("Claude Code tells of its requests only where somebody listens")
    func requests() {
        #expect(SetupChoices([.background, .limits]).hasRequests)
        #expect(!SetupChoices([.background]).hasRequests)
        #expect(!SetupChoices([.limits]).hasRequests)
    }

    /// The owner pressed Set Up, nothing was written for this, and the window said "All set".
    @Test("Where it does not tell of its requests though it was to, the end says so and why")
    func requestsLeftOut() throws {
        var found = found
        (found.background, found.notices, found.command) = (.on, .allowed, .on)
        func end(_ requests: String?, _ choices: SetupChoices = .usual, shell: ShellStartup.Telemetry? = nil,
                 byHand: String = "") throws -> SetupScreen {
            found.program = try setupAnswer(limits: (true, nil), requests: requests, byHand: byHand)
            found.shellTelemetry = shell
            return SetupScreen(stage: .done, choices: choices, found: found)
        }
        let other = #""on":false,"why":"other","name":"OTEL_LOGS_EXPORTER","path":"~/.claude/settings.json""#
        let left = try end(other)
        #expect(left.title == "Set up, but for one thing")
        #expect(left.note == "Requests that are in no transcript stay uncounted. Telemetry is already set up by OTEL_LOGS_EXPORTER in ~/.claude/settings.json, so Pacer leaves it alone.")
        // The limits are there all the same.
        #expect(!left.rows.contains { $0.needsYou })
        #expect(try end(#""on":false,"why":"declined""#, shell: .init(name: "OTEL_LOGS_EXPORTER", path: "~/.zshrc")).note?.contains("in ~/.zshrc") == true)
        #expect(try end(#""on":false"#).note?.hasSuffix("Pacer's engine did not say why.") == true)

        for (requests, choices) in [(#""on":true"#, SetupChoices.usual), (other, SetupChoices([.background, .command, .notices]))] {
            let end = try end(requests, choices)
            #expect(end.note == nil && end.title == "All set")
        }
        // Its row has all that was to go into that file.
        let file = #"{"path":"~/.claude/settings.json","why":"it is read-only","adds":"\"a\": 1"}"#
        #expect(try end(#""on":false"#, byHand: file).note == nil)
        // Nothing is promised before it was tried.
        #expect(SetupScreen(stage: .choosing, choices: .usual, found: found).note == nil)
    }

    @Test("A settings file that Pacer left alone is the person's to change")
    func byHand() throws {
        var found = found
        found.background = .on
        found.notices = .allowed
        found.command = .on
        found.program = try setupAnswer(byHand: #"{"path":"~/.claude/settings.json","why":"it is not JSON","adds":"\"a\": 1"}"#)
        let screen = SetupScreen(stage: .done, choices: .usual, found: found)
        #expect(row(.limits, screen).mark == .button(.showChanges))
        #expect(screen.subtitle == "One thing needs you.")
    }

    @Test("Somebody who had 0.9 gets what they had switched on")
    func after09() {
        let choices = SetupChoices.after09(notices: false, command: false, agents: true)
        #expect(choices == SetupChoices([.background, .limits, .agents]))
        #expect(SetupChoices.after09(notices: true, command: false, agents: false)
                == SetupChoices([.background, .limits, .notices]))
    }

    @Test("What changes is said file by file")
    func changes() throws {
        let change = #"{"path":"~/.claude/settings.json","linkTo":"~/dotfiles/claude.json","adds":["\"a\": 1"],"removes":["\"b\": 2"],"inFront":"~/data/step"}"#
        let parts = SetupChanges(try setupAnswer(changes: change)).parts
        #expect(parts.map(\.title) == ["Adds to Claude Code's settings (~/dotfiles/claude.json):",
                                       "Takes out of Claude Code's settings (~/dotfiles/claude.json):"])
        #expect(parts[0].lines == ["\"a\": 1", "statusLine: ~/data/step…"])
        #expect(SetupChanges(try setupAnswer()).parts.map(\.title) == ["Nothing. All of it is there."])
        // Before the press, nothing reads as done.
        let left = #"{"path":"~/.claude/settings.json","why":"it is read-only","adds":"\"a\": 1"}"#
        #expect(SetupChanges(try setupAnswer(byHand: left)).parts.map(\.title)
                == ["Pacer leaves Claude Code's settings alone: it is read-only. To add yourself:"])
        let elsewhere = #"{"path":"~/work/.claude/settings.json","adds":["\"a\": 1"],"removes":[]}"#
        #expect(SetupChanges(try setupAnswer(changes: elsewhere)).parts.map(\.title) == ["Adds to ~/work/.claude/settings.json:"])
    }
}
