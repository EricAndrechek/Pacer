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
    let claude = Mutex(SetupWish(limits: false, agents: false))
    /// What the person answers.
    let allows = Mutex(true)
    let hasPassword = Mutex(true)

    func note(_ what: String) { done.withLock { $0.append(what) } }

    var tools: SetupTools {
        SetupTools(
            background: { self.background.withLock { $0 } },
            countInBackground: { on in
                self.note("background \(on)")
                return self.background.withLock { $0 = on ? .on : .off; return $0 }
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
                self.note("claude limits \(wish.limits) agents \(wish.agents)")
                self.claude.withLock { $0 = wish }
                return try setupAnswer(limits: (wish.limits, nil), agents: (wish.agents, nil))
            })
    }
}

/// A daemon that only knows whether it is to say alerts.
private func daemon() -> FakeDaemon {
    FakeDaemon { request in
        let on = request.method == "PUT" ? request.body : "false"
        request.answer(body: #"{"name":"alerts.on","here":true,"value":\#(on),"revision":2}"#)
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
            "background true", "claude limits true agents false", "asked", "command true",
            "claude limits true agents true",
        ])
        #expect(daemon.changes == ["PUT /v1/settings/alerts.on true"])
        #expect(run.stage == .done)
        #expect(run.screen(nil).title == "All set")
    }

    @Test("What is off is not done, and what was there and is switched off goes")
    func off() async {
        let (mac, daemon) = (Mac(), daemon())
        mac.claude.withLock { $0 = SetupWish(limits: true, agents: true) }
        mac.command.withLock { $0 = .on }
        let run = SetupRun(tools: mac.tools, client: PacerClient(socket: daemon.socket))
        await run.look(first: SetupChoices([]))
        await run.setUp()
        #expect(mac.done.withLock { $0 } == [
            "background false", "claude limits false agents true", "command false", "claude limits false agents false",
        ])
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

    @Test("Opened again, the switches stand as things are")
    func again() async {
        let (mac, daemon) = (Mac(), daemon())
        mac.claude.withLock { $0 = SetupWish(limits: true, agents: false) }
        mac.background.withLock { $0 = .on }
        let run = SetupRun(tools: mac.tools, client: PacerClient(socket: daemon.socket))
        await run.look(first: nil)
        #expect(run.choices == SetupChoices([.background, .limits]))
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
    func say(_ text: String) { self.text.withLock { $0 = text } }

    func daemon() -> FakeDaemon {
        FakeDaemon { request in
            switch request.path {
            case "/healthz": request.answer(body: "ok \(self.version.withLock { $0 })\n")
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
        reading.say(#"{"bytes":4096,"isRead":true,"import":{"version":"1.0.0","beganAt":"2026-01-01T10:00:00Z","endedAt":"2026-01-01T10:05:00Z","isWhole":false,"trouble":"Two days are missing."}}"#)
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

        reading.version.withLock { $0 = "1.0.1" }
        let later = intake()
        later.start()
        #expect(await until { begun.now == 2 })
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

@Suite("The banner of the dashboard")
struct WelcomeTests {
    @Test func saysWhatThereIsToSay() {
        let long = HistoryProgress(text: "Reading", share: 0.1)
        #expect(Welcome(setup: .later, progress: long, hasData: true)?.offersSetup == true)
        #expect(Welcome(setup: .done, progress: long, hasData: true)?.progress == long)
        #expect(Welcome(setup: .done, progress: nil, hasData: false)?.title == "Welcome to Pacer")
        // Not for a start with data, and not before anybody knows.
        #expect(Welcome(setup: .done, progress: HistoryProgress(text: "", share: nil, isLong: false), hasData: true) == nil)
        #expect(Welcome(setup: .done, progress: nil, hasData: nil) == nil)
    }
}
