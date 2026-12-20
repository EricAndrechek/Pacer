import Foundation
import PacerClient
import PacerCore
import PacerTestSandbox
import Synchronization
import Testing
@testable import PacerFeed

/// A Mac that is set up in a test: what was asked of it, in order.
private final class Mac: Sendable {
    let done = Mutex<[String]>([])
    let background = Mutex(BackgroundAgent.Registration.off)
    let notices = Mutex(NoticePermission.notAsked)
    let command = Mutex(CommandLink.State.off)
    let claude = Mutex(SetupWish(limits: false, agents: false, requests: false))
    /// What the person answers.
    let allows = Mutex(true)
    let hasPassword = Mutex(true)
    let allowsBackground = Mutex(true)
    let shell = Mutex<ShellStartup.Telemetry?>(nil)

    func note(_ what: String) { done.withLock { $0.append(what) } }

    var tools: SetupTools {
        SetupTools(
            background: { self.background.withLock { $0 } },
            countInBackground: { on in
                self.note("background \(on)")
                let allows = self.allowsBackground.withLock { $0 }
                return self.background.withLock { $0 = on && allows ? .on : .off; return $0 }
            },
            noticePermission: { self.notices.withLock { $0 } },
            askForNotices: {
                self.note("asked")
                let allows = self.allows.withLock { $0 }
                return self.notices.withLock { $0 = allows ? .allowed : .refused; return $0 }
            },
            command: { (self.command.withLock { $0 }, true) },
            addCommand: { on in
                guard self.hasPassword.withLock({ $0 }) else { throw SetupTrouble("It needs your password once.") }
                self.note("command \(on)")
                self.command.withLock { $0 = on ? .on : .off }
            },
            look: { _ in
                let now = self.claude.withLock { $0 }
                return try setupAnswer(limits: (now.limits, nil), agents: (now.agents, nil))
            },
            setUp: { wish in
                self.note("claude limits \(wish.limits) agents \(wish.agents) requests \(wish.requests)")
                self.claude.withLock { $0 = wish }
                return try setupAnswer(limits: (wish.limits, nil), agents: (wish.agents, nil), requests: #""on":\#(wish.requests)"#)
            },
            shellTelemetry: { self.shell.withLock { $0 } })
    }
}

/// A daemon that only knows whether it is to say alerts, and whether anybody ever said so.
private func daemon(isSaid: Bool = false) -> FakeDaemon {
    FakeDaemon { request in
        let on = request.method == "PUT" ? request.body : "false"
        let said = isSaid || request.method == "PUT" ? #""saidAt":"2026-01-01T10:00:00Z","# : ""
        request.answer(body: #"{"name":"alerts.on","here":true,\#(said)"value":\#(on),"revision":2}"#)
    }
}

@MainActor
@Suite("Setting Pacer up")
struct SetupRunTests {
    @Test("Looking changes nothing, and the button does what is switched on, in order")
    func inOrder() async {
        let (mac, daemon) = (Mac(), daemon())
        let run = SetupRun(tools: mac.tools, client: PacerClient(socket: daemon.socket))
        await run.look(first: .usual)
        #expect(run.isReady)
        #expect(mac.done.withLock { $0 }.isEmpty)
        #expect(daemon.changes.isEmpty)

        run.choose(.agents, true)
        await run.setUp()
        #expect(mac.done.withLock { $0 } == [
            "background true", "claude limits true agents false requests true", "asked", "command true",
            "claude limits true agents true requests true",
        ])
        #expect(daemon.changes == ["PUT /v1/settings/alerts.on true"])
        #expect(run.stage == .done)
        #expect(run.screen(nil).title == "All set")
    }

    @Test("What is off is not done, and what was there and is switched off goes")
    func off() async {
        let (mac, daemon) = (Mac(), daemon())
        mac.claude.withLock { $0 = SetupWish(limits: true, agents: true, requests: true) }
        mac.command.withLock { $0 = .on }
        let run = SetupRun(tools: mac.tools, client: PacerClient(socket: daemon.socket))
        await run.look(first: SetupChoices([]))
        for part in [SetupPart.limits, .agents, .command] { run.choose(part, false) }
        await run.setUp()
        #expect(mac.done.withLock { $0 } == [
            "background false", "claude limits false agents true requests false", "command false",
            "claude limits false agents false requests false",
        ])
        // Said, or the alerts of an older Pacer would come once its history is here.
        #expect(daemon.changes == ["PUT /v1/settings/alerts.on false"])
    }

    @Test("Claude Code tells of its requests only where somebody listens")
    func requests() async {
        for (wanted, macOSAllows, has) in [(true, true, true), (true, false, false), (false, true, false)] {
            let (mac, daemon) = (Mac(), daemon())
            mac.allowsBackground.withLock { $0 = macOSAllows }
            let run = SetupRun(tools: mac.tools, client: PacerClient(socket: daemon.socket))
            await run.look(first: SetupChoices(wanted ? [.background, .limits] : [.limits]))
            await run.setUp()
            #expect(mac.claude.withLock { $0 } == SetupWish(limits: true, agents: false, requests: has))
        }
    }

    /// The lines in Claude Code's settings would go before it, and its collector would hear nothing
    /// any more.
    @Test("Nor where the person's shell has telemetry of its own, and the end says so")
    func shellTelemetry() async {
        let (mac, daemon) = (Mac(), daemon())
        mac.shell.withLock { $0 = .init(name: "OTEL_LOGS_EXPORTER", path: "~/.zshrc") }
        let run = SetupRun(tools: mac.tools, client: PacerClient(socket: daemon.socket))
        await run.look(first: .usual)
        await run.setUp()
        #expect(mac.claude.withLock { $0 } == SetupWish(limits: true, agents: false, requests: false))
        #expect(run.screen(nil).note?.contains("OTEL_LOGS_EXPORTER in ~/.zshrc") == true)
    }

    @Test("What somebody has said before is not said again")
    func saidBefore() async {
        let (mac, daemon) = (Mac(), daemon(isSaid: true))
        let run = SetupRun(tools: mac.tools, client: PacerClient(socket: daemon.socket))
        await run.look(first: SetupChoices([]))
        await run.setUp()
        #expect(daemon.changes.isEmpty)
    }

    @Test("A no is no end: the rest is done, alerts wait in the daemon, and it can be tried again")
    func refused() async {
        let (mac, daemon) = (Mac(), daemon())
        mac.allows.withLock { $0 = false }
        mac.hasPassword.withLock { $0 = false }
        let run = SetupRun(tools: mac.tools, client: PacerClient(socket: daemon.socket))
        await run.look(first: .usual)
        await run.setUp()
        let screen = run.screen(nil)
        #expect(screen.subtitle == "Two things need you.")
        #expect(screen.rows.filter(\.needsYou).map(\.mark) == [.button(.openNoticeSettings), .button(.tryAgain(.command))])
        // So nothing more has to be done here once it is allowed in System Settings.
        #expect(daemon.changes == ["PUT /v1/settings/alerts.on true"])

        mac.hasPassword.withLock { $0 = true }
        await run.tryAgain(.command)
        mac.notices.withLock { $0 = .allowed }
        await run.lookAgain()
        #expect(run.screen(nil).title == "All set")
    }

    /// After "Not Now", and then the switch in Settings: "Set Up" would turn it off again.
    @Test("What was turned on in Settings meanwhile is on here too")
    func onAlready() async {
        let (mac, daemon) = (Mac(), daemon())
        mac.claude.withLock { $0 = SetupWish(limits: false, agents: true, requests: false) }
        let run = SetupRun(tools: mac.tools, client: PacerClient(socket: daemon.socket))
        await run.look(first: .init([.limits]))
        #expect(run.choices == SetupChoices([.limits, .agents]))
        #expect(mac.done.withLock { $0 }.isEmpty)
    }

    @Test("An engine that is still starting is waited for, and one that stays away is said")
    func away() async {
        let mac = Mac()
        let place = FakeDaemon.place()
        let run = SetupRun(tools: mac.tools, client: PacerClient(socket: place), patience: 2)
        await run.look(first: .init([.notices]))
        await run.setUp()
        #expect(run.screen(nil).rows.first { $0.part == .notices }?.detail
                == "Pacer's engine is not running, so nothing was saved.")
    }
}

private final class Count: Sendable {
    private let count = Mutex(0)
    var now: Int { count.withLock { $0 } }
    func one() { count.withLock { $0 += 1 } }
}

/// `/v1/store`, as a test moves it.
private final class Reading: Sendable {
    let text = Mutex(#"{"bytes":4096,"isRead":false}"#)
    let version = Mutex("1.0.0")
    let build = Mutex(5)
    /// What somebody said of `alerts.on`, which is off without it.
    let alerts = Mutex<String?>(nil)
    func say(_ text: String) { self.text.withLock { $0 = text } }

    func daemon() -> FakeDaemon {
        FakeDaemon { request in
            switch request.path {
            case "/":
                let (version, build) = (self.version.withLock { $0 }, self.build.withLock { $0 })
                request.answer(body: #"{"name":"pacer","version":"\#(version)","build":\#(build),"schemaVersion":1}"#)
            case "/v1/settings/alerts.on":
                if request.method == "PUT" { self.alerts.withLock { $0 = request.body } }
                let said = self.alerts.withLock { $0 }
                let saidAt = said == nil ? "" : #""saidAt":"2026-01-01T10:06:00Z","#
                request.answer(body: #"{"name":"alerts.on","here":true,\#(saidAt)"value":\#(said ?? "false"),"revision":2}"#)
            default: request.answer(body: self.text.withLock { $0 })
            }
        }
    }
}

@MainActor
@Suite("Reading in what there is")
struct HistoryIntakeTests {
    private let whole = #"{"bytes":4096,"isRead":true,"import":{"version":"1.0.0","beganAt":"2026-01-01T10:00:00Z","endedAt":"2026-01-01T10:05:00Z","isWhole":true}}"#

    @Test("First what Claude Code wrote, then what the old Pacer kept, once, and then nothing")
    func inOrder() async {
        let (reading, begun) = (Reading(), Count())
        let daemon = reading.daemon()
        let whole = whole
        let intake = HistoryIntake(client: PacerClient(socket: daemon.socket), pause: .milliseconds(5), hasOld: { true }) {
            begun.one()
            reading.say(whole)
        }
        intake.start()
        #expect(await until { intake.progress?.text == "Reading your history" })
        reading.say(#"{"bytes":4096,"isRead":false,"reading":{"files":3,"of":1200}}"#)
        #expect(await until { intake.progress?.text == "Reading your history: 3 of \(1200.formatted()) files" })
        #expect(intake.progress?.isLong == true)
        #expect(begun.now == 0)

        reading.say(#"{"bytes":4096,"isRead":true}"#)
        #expect(await until { begun.now == 1 && intake.progress == nil })
        #expect(intake.trouble == nil)

        // The next start of the app.
        intake.start()
        await aMoment()
        #expect(begun.now == 1)
    }

    @Test("One that could not take all of it says why, and is tried again by the person or a newer Pacer")
    func failed() async {
        let (reading, begun) = (Reading(), Count())
        let daemon = reading.daemon()
        reading.say(#"{"bytes":4096,"isRead":true,"import":{"version":"1.0.0","build":5,"beganAt":"2026-01-01T10:00:00Z","endedAt":"2026-01-01T10:05:00Z","isWhole":false,"trouble":"Two days are missing."}}"#)
        func intake() -> HistoryIntake {
            HistoryIntake(client: PacerClient(socket: daemon.socket), pause: .milliseconds(5), hasOld: { true }) {
                begun.one()
            }
        }
        let first = intake()
        first.start()
        #expect(await until { first.trouble == "Two days are missing." })
        #expect(begun.now == 0)
        first.tryAgain()
        #expect(await until { begun.now == 1 })

        // The same one says the same again.
        let same = intake()
        same.start()
        #expect(await until { same.trouble != nil })
        await aMoment()
        #expect(begun.now == 1)

        reading.build.withLock { $0 = 6 }
        let newer = intake()
        newer.start()
        #expect(await until { begun.now == 2 })

        reading.version.withLock { $0 = "1.0.1" }
        let later = intake()
        later.start()
        #expect(await until { begun.now == 3 })
    }

    /// Nobody says which limits and percentages were meant before the import is through.
    @Test("The alerts of an older Pacer go on once its settings are here, and not before")
    func alertsGoOn() async {
        let reading = Reading()
        let daemon = reading.daemon()
        let settled = #"{"bytes":4096,"isRead":true,"import":{"version":"1.0.0","beganAt":"2026-01-01T10:00:00Z","endedAt":"2026-01-01T10:05:00Z","isWhole":false,"hasSettings":true,"trouble":"A day is missing."}}"#
        reading.say(#"{"bytes":4096,"isRead":true,"import":{"version":"1.0.0","beganAt":"2026-01-01T10:00:00Z","isWhole":false,"hasSettings":false,"doing":"Requests"}}"#)
        let intake = HistoryIntake(client: PacerClient(socket: daemon.socket), pause: .milliseconds(5),
                                   hasOld: { true }, hadAlerts: { true }) {}
        intake.start()
        #expect(await until { intake.progress != nil })
        await aMoment()
        #expect(daemon.changes.isEmpty)
        // Also where a part of the history is missing.
        reading.say(settled)
        #expect(await until { daemon.changes == ["PUT /v1/settings/alerts.on true"] })
        intake.start()
        await aMoment()
        #expect(daemon.changes.count == 1)
    }

    @Test("They stay as somebody has said here, and off where they were off")
    func alertsAsSaid() async {
        for (said, had) in [("false", true), (nil, false)] {
            let reading = Reading()
            reading.alerts.withLock { $0 = said }
            reading.say(whole)
            let daemon = reading.daemon()
            let intake = HistoryIntake(client: PacerClient(socket: daemon.socket), pause: .milliseconds(5),
                                       hasOld: { true }, hadAlerts: { had }) {}
            intake.start()
            #expect(await until { intake.store != nil })
            await aMoment()
            #expect(daemon.changes.isEmpty, "said \(said ?? "nothing"), had \(had)")
        }
    }

    @Test("Without an old Pacer, or before somebody has said yes, nothing is taken in")
    func none() async {
        let (reading, begun) = (Reading(), Count())
        let daemon = reading.daemon()
        reading.say(#"{"bytes":4096,"isRead":true}"#)
        let intake = HistoryIntake(client: PacerClient(socket: daemon.socket), pause: .milliseconds(5), hasOld: { false }) {
            begun.one()
        }
        intake.start()
        #expect(await until { intake.store != nil })
        await aMoment()
        #expect(begun.now == 0 && intake.progress == nil)
    }
}

@Suite("How far it is with what it reads in")
struct HistoryProgressTests {
    private func progress(_ store: String, waitsForOld: Bool = true) throws -> HistoryProgress? {
        HistoryProgress(try Recorded.read(store), waitsForOld: waitsForOld)
    }

    private func old(_ fields: String) -> String {
        #"{"bytes":1,"isRead":true,"import":{"version":"1.0.0","beganAt":"2026-01-01T10:00:00Z","isWhole":false\#(fields)}}"#
    }

    @Test func saysWhatItDoesAndHowFarItIs() throws {
        let reading = try progress(#"{"bytes":1,"isRead":false,"reading":{"files":612,"of":1480}}"#)
        #expect(reading?.text.hasPrefix("Reading your history: 612 of 1") == true)
        // Before the program that copies it has said a word.
        #expect(try progress(#"{"bytes":1,"isRead":true}"#) == HistoryProgress(text: "Copying your old history…", share: 0))
        #expect(try progress(old(#","doing":"Copying your requests…","share":0.429"#))
                == HistoryProgress(text: "Copying your requests… 42%", share: 0.429))
        #expect(try progress(old(#","doing":"Looking…""#)) == HistoryProgress(text: "Looking…", share: nil))
        #expect(try progress(old(""), waitsForOld: false) == nil)
    }
}

@Suite("The banner of the dashboard")
struct WelcomeTests {
    @Test func saysWhatThereIsToSay() {
        let long = HistoryProgress(text: "Reading", share: 0.1)
        #expect(Welcome(setup: .later, progress: long, hasData: true)?.offersSetup == true)
        #expect(Welcome(setup: .due, progress: nil, hasData: true)?.text.contains("sends no alerts yet") == true)
        // With a "Not Now" those of an older Pacer go on.
        #expect(Welcome(setup: .later, progress: nil, hasData: true)?.text.contains("alerts") == false)
        #expect(Welcome(setup: .done, progress: long, hasData: true)?.progress == long)
        #expect(Welcome(setup: .done, progress: nil, hasData: false)?.title == "Welcome to Pacer")
        // Not for a start with data, and not before anybody knows.
        #expect(Welcome(setup: .done, progress: HistoryProgress(text: "", share: nil, isLong: false), hasData: true) == nil)
        #expect(Welcome(setup: .done, progress: nil, hasData: nil) == nil)
    }
}
