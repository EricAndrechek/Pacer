import Foundation
@testable import PacerClient
import PacerTestSandbox
import Synchronization
import Testing
@testable import PacerFeed

private let hour = SettingName.alertDaySummary

private func said(_ value: String, revision: Int) throws -> Settings {
    try Recorded.read(#"{"revision":\#(revision),"settings":[{"name":"alert.day_summary","here":false,"value":\#(value)}]}"#)
}

@MainActor
@Suite("A change on its way to the daemon")
struct SettingEditsTests {
    /// Answers at once, with a revision that goes up, or holds the answer until it is let go.
    private final class Slow: Sendable {
        let isOpen = Mutex(true)
        let revision = Mutex(10)
        func daemon() -> FakeDaemon {
            FakeDaemon { request in
                while !self.isOpen.withLock({ $0 }) { Thread.sleep(forTimeInterval: 0.005) }
                let now = self.revision.withLock { $0 += 1; return $0 }
                request.answer(body: #"{"name":"alert.day_summary","here":false,"value":null,"revision":\#(now)}"#)
            }
        }
    }

    @Test("The control shows it at once, and the daemon's own once an answer has it")
    func atOnce() async throws {
        let (slow, before) = (Slow(), try said(#"{"hour":21,"on":false,"new":1}"#, revision: 3))
        let daemon = slow.daemon()
        let turned = Mutex<[String]>([])
        let edits = SettingEdits(client: PacerClient(socket: daemon.socket)) { name, on in
            turned.withLock { $0.append("\(name.word) \(on)") }
        }
        #expect(!edits.isOn(hour, in: before))
        edits.turn(hour, true, in: before)
        #expect(edits.isOn(hour, in: before))
        #expect(turned.withLock { $0 } == ["alert.day_summary true"])
        #expect(await until { daemon.changes.count == 1 })
        // A field that this app does not know stays.
        #expect(daemon.changes == [#"PUT /v1/settings/alert.day_summary {"hour":21,"new":1,"on":true}"#])
        await aMoment()
        // An answer from before it says nothing of it, one from after it does.
        #expect(edits.isOn(hour, in: before))
        #expect(!edits.isOn(hour, in: try said(#"{"hour":21,"on":false}"#, revision: 11)))
    }

    @Test("Of what is pulled quickly only the last is written")
    func last() async throws {
        let (slow, before) = (Slow(), try said(#"{"hour":21,"on":true}"#, revision: 3))
        let daemon = slow.daemon()
        let edits = SettingEdits(client: PacerClient(socket: daemon.socket))
        slow.isOpen.withLock { $0 = false }
        for hour in 1...9 { edits.change(.alertDaySummary, in: before) { $0["hour"] = .number(Double(hour)) } }
        #expect(await until { daemon.changes.count == 1 })
        for hour in 10...12 { edits.change(.alertDaySummary, in: before) { $0["hour"] = .number(Double(hour)) } }
        slow.isOpen.withLock { $0 = true }
        #expect(await until { daemon.changes.count == 2 })
        await aMoment()
        #expect(daemon.changes.count == 2)
        #expect(daemon.changes.last?.hasSuffix(#"{"hour":12,"on":true}"#) == true)
        #expect(edits.value(hour, in: before)?["hour"] == 12)
    }

    @Test("One that is refused says why, and the control goes back")
    func refused() async throws {
        let daemon = FakeDaemon { $0.answer("400 Bad Request", body: #"{"error":"The hour is 0 to 23."}"#) }
        let before = try said(#"{"hour":21,"on":true}"#, revision: 3)
        let edits = SettingEdits(client: PacerClient(socket: daemon.socket))
        edits.change(hour, in: before) { $0["hour"] = 99 }
        #expect(await until { edits.trouble(of: "alert.day_summary") != nil })
        #expect(edits.trouble(of: "alert.day_summary")?.hasPrefix("Not saved: ") == true)
        #expect(edits.trouble(of: "alert.reset") == nil)
        #expect(edits.value(hour, in: before)?["hour"] == 21)
    }

    /// `alert.estimates` is `{"on":true}`, also where nothing was said, and off until it is.
    @Test("Alerts from live estimates are switched with an object, and are off where nothing was said")
    func estimates() async throws {
        let daemon = FakeDaemon { request in
            request.answer(body: #"{"name":"alert.estimates","here":false,"value":{"on":true},"revision":4}"#)
        }
        let nothing = try Recorded.read(#"{"revision":3,"settings":[]}"#) as Settings
        let turned = Mutex<[String]>([])
        let edits = SettingEdits(client: PacerClient(socket: daemon.socket)) { name, on in
            turned.withLock { $0.append("\(name.word) \(on)") }
        }
        #expect(!edits.isOn(.alertEstimates, in: nothing))
        edits.turnField(.alertEstimates, true, in: nothing)
        #expect(edits.isOn(.alertEstimates, in: nothing))
        #expect(turned.withLock { $0 } == ["alert.estimates true"])
        #expect(await until { daemon.changes.count == 1 })
        #expect(daemon.changes == [#"PUT /v1/settings/alert.estimates {"on":true}"#])
        // Off keeps what else a later Pacer put in it, and is an object too.
        let more = try Recorded.read(
            #"{"revision":5,"settings":[{"name":"alert.estimates","here":false,"value":{"on":true,"new":1}}]}"#) as Settings
        // Until the answer to the first is there, the control goes by what was chosen.
        #expect(await until { edits.value(.alertEstimates, in: more)?["new"] != nil })
        edits.turnField(.alertEstimates, false, in: more)
        #expect(await until { daemon.changes.count == 2 })
        #expect(daemon.changes.last == #"PUT /v1/settings/alert.estimates {"new":1,"on":false}"#)
    }

    @Test("What was chosen after one that is refused is written all the same")
    func afterRefused() async throws {
        let isOpen = Mutex(false)
        let daemon = FakeDaemon { request in
            while !isOpen.withLock({ $0 }) { Thread.sleep(forTimeInterval: 0.005) }
            if request.body.contains("99") {
                request.answer("400 Bad Request", body: #"{"error":"The hour is 0 to 23."}"#)
            } else {
                request.answer(body: #"{"name":"alert.day_summary","here":false,"value":null,"revision":11}"#)
            }
        }
        let before = try said(#"{"hour":21,"on":true}"#, revision: 3)
        let edits = SettingEdits(client: PacerClient(socket: daemon.socket))
        edits.change(hour, in: before) { $0["hour"] = 99 }
        #expect(await until { daemon.changes.count == 1 })
        edits.change(hour, in: before) { $0["hour"] = 20 }
        isOpen.withLock { $0 = true }
        #expect(await until { daemon.changes.count == 2 })
        #expect(edits.trouble(of: "alert.day_summary") == nil)
        #expect(edits.value(hour, in: before)?["hour"] == 20)
    }

    @Test("The switch of the login notices is the engine's alert.login, on where nobody said otherwise")
    func logins() async throws {
        let daemon = FakeDaemon { $0.answer(body: #"{"name":"alert.login","here":false,"value":{"on":false},"revision":5}"#) }
        // As the engine lists it where nothing was said.
        let before: Settings = try Recorded.read(#"{"revision":4,"settings":[{"name":"alert.login","here":false,"value":{"on":true}}]}"#)
        let edits = SettingEdits(client: PacerClient(socket: daemon.socket))
        #expect(edits.isOn(.alertLogin, in: before))
        edits.turn(.alertLogin, false, in: before)
        #expect(!edits.isOn(.alertLogin, in: before))
        #expect(await until { daemon.changes.count == 1 })
        #expect(daemon.changes == [#"PUT /v1/settings/alert.login {"on":false}"#])
    }
}

@Suite("What Settings shows")
struct SettingsValuesTests {
    @Test("The levels of a limit are in order, each once, and keep what else is in the setting")
    func levels() {
        let levels = LimitLevels(["at": [90, 75], "on": true, "new": "x"])
        #expect(levels.at == [75, 90])
        #expect(levels.withOneMore().at == [75, 90, 94])
        #expect(LimitLevels(nil).withOneMore().at == [75])
        #expect(levels.without(0).json == ["at": [90], "on": true, "new": "x"])
        #expect(levels.with(90, at: 0).at == [90])
        #expect(levels.with(0, at: 0).at == [1, 90])
        // A number that fits in no integer, which the engine refuses since 1.0.
        #expect(LimitLevels(["at": [75, 1e19], "on": true]).at == [75])
    }

    /// The app shows no switch for one limit, but `pacer config` can have written it.
    @Test("One that was switched off as a whole keeps its levels, and comes back with them")
    func levelsThatAreOff() {
        let off = LimitLevels(["at": [75, 90], "on": false])
        #expect(off.isOff && off.at == [75, 90])
        #expect(off.json == ["at": [75, 90], "on": false])
        #expect(off.turnedOn().json == ["at": [75, 90], "on": true])
        // With none kept, the first one switches it on.
        #expect(LimitLevels(["at": [], "on": false]).withOneMore().json == ["at": [75], "on": true])
    }

    @Test("A rule is read and written as the setting has it")
    func rule() throws {
        let value: JSON = ["above": 300, "account": "a1", "metric": "week_cost", "name": "Busy week", "on": false, "new": 1]
        let rule = try #require(AlertRule(.alertRule("r1"), value))
        #expect(rule.name == "Busy week" && rule.measure == .weekCost && !rule.on && rule.account == "a1")
        #expect(rule.json == value)
        // Of a newer Pacer's.
        #expect(AlertRule(.alertRule("r2"), ["above": 3, "metric": "moons"]) == nil)
        let made = AlertRule(name: "Mine", measure: .dayTokens, above: 5, account: nil)
        #expect(made.json == ["above": 5, "metric": "day_tokens", "name": "Mine", "on": true])
    }

    /// Two accounts with their limits, `used` percent of each, and what was said of alerts.
    private static func withAlerts(used: Int = 10) -> FakeDaemon {
        FakeDaemon { request in
            switch request.path {
            case "/": request.answer(body: #"{"name":"pacer","version":"1","schemaVersion":1,"notices":"shown"}"#)
            case "/v1/accounts": request.answer(body: #"{"generatedAt":"2026-01-01T10:00:00Z","accounts":[]}"#)
            case "/v1/settings": request.answer(body: #"""
                {"revision":4,"settings":[
                 {"name":"alert.limit","about":["claude-code","seven_day"],"here":false,"value":{"at":[50],"on":true}},
                 {"name":"alert.limit","about":["claude-code","seven_day|Old|"],"here":false,"value":{"at":[60],"on":true}},
                 {"name":"alert.limit","about":["claude-code","seven_day|Older|"],"here":false,"value":{"at":[],"on":true}}]}
                """#)
            case "/v1/limits":
                // The account that is signed in has no session limit, as Ultra, and the other one has
                // a limit of its own.
                func window(_ identity: String, _ label: String, _ group: String) -> String {
                    #"{"identity":"\#(identity)","label":"\#(label)","group":"\#(group)","usedPercent":\#(used),"sampledAt":"2026-10-15T19:5\#(used % 10):00Z"}"#
                }
                let week = window("seven_day", "Week", "weekly")
                request.answer(body: #"""
                    {"generatedAt":"2026-10-15T20:00:00Z","accounts":[
                     {"account":"acme","limits":{"sevenDay":\#(week),"scoped":[\#(window("weekly_scoped|Saga|", "Saga", "weekly"))]}},
                     {"account":"globex","limits":{
                      "fiveHour":\#(window("five_hour", "Session", "session")),"sevenDay":\#(week),
                      "scoped":[\#(window("weekly_scoped|Fable|", "Fable", "weekly"))]}}]}
                    """#)
            default: request.answer(body: #"{"name":"alert.limit","about":["claude-code","x"],"here":false,"value":{"at":[75],"on":true}}"#)
            }
        }
    }

    @Test("Every limit there is can be told of, also one that is gone and has an alert")
    func limits() async throws {
        let daemon = Self.withAlerts()
        defer { daemon.stop() }
        let alerts = try await AlertSettings(PacerClient(socket: daemon.socket))
        #expect(alerts.notices == "shown")
        #expect(alerts.limits.map(\.title) == ["5-hour window", "7-day window", "Fable", "Saga", "Old"])
        #expect(alerts.limits.prefix(2).map { LimitLevels($0.said).at } == [[75], [50]])
        let gone = try #require(alerts.limits.last)
        #expect(gone.title == "Old" && !gone.isPresent && gone.isOfOneModel)
        #expect(!alerts.limits.contains { $0.title == "Older" })
    }

    /// The settings are 160 kB on a Mac in use and change when somebody changes one; the limits
    /// are read many times a minute. So each is asked for by itself, and what the alerts are about
    /// is the same answer after a new reading.
    @Test("What the alerts are about is asked for apart from the settings, and is the same after a reading")
    func alertSubjects() async throws {
        let daemon = Self.withAlerts()
        defer { daemon.stop() }
        let client = PacerClient(socket: daemon.socket, memo: nil)
        let subjects = try await AlertSubjects(client)
        #expect(subjects.windows.map(\.title) == ["5-hour window", "7-day window", "Fable", "Saga"])
        #expect(subjects.windows.map(\.key) == ["five_hour", "seven_day", "weekly_scoped|Fable|", "weekly_scoped|Saga|"])
        #expect(Set(daemon.questions) == ["/v1/accounts", "/v1/limits"])

        let asked = daemon.questions.count
        let alerts = try await AlertSettings(client, about: subjects)
        let after = daemon.questions.dropFirst(asked)
        #expect(!after.contains("/v1/limits") && !after.contains("/v1/accounts"))
        #expect(after.contains("/v1/settings"))
        // The same as when all of it is asked in one go.
        #expect(try await AlertSettings(client) == alerts)

        // A new reading of each limit.
        let later = Self.withAlerts(used: 37)
        defer { later.stop() }
        #expect(try await AlertSubjects(PacerClient(socket: later.socket, memo: nil)) == subjects)
    }

    @Test("The address is a draft until it is one")
    func port() {
        let said: JSON = ["on": true, "port": 7223, "address": "127.0.0.1", "new": 1]
        var draft = PortDraft(said)
        #expect(draft.isOn && draft.isHereAlone && draft.isLike(said))
        draft.port = "72 23"
        #expect(draft.number == nil && draft.json(on: true) == nil)
        draft.port = "8080"
        draft.address = "0.0.0.0"
        #expect(!draft.isHereAlone && !draft.isLike(said))
        #expect(draft.json(on: false) == ["on": false, "port": 8080, "address": "0.0.0.0", "new": 1])
        draft.address = " "
        #expect(draft.json(on: true)?["address"] == "127.0.0.1")
        #expect(PortDraft(nil).port == "7223")
    }

    @Test("The old history can go only when all of it is here")
    func oldHistory() throws {
        func store(_ text: String) throws -> Store { try Recorded.read(#"{"bytes":1,"isRead":true\#(text)}"#) }
        func imported(_ text: String) -> String { #","import":{"version":"1","beganAt":"2026-01-01T10:00:00Z",\#(text)}"# }
        #expect(OldHistoryLine(try store(""), bytes: 5, trouble: nil).offer == .tryAgain)
        #expect(OldHistoryLine(try store(imported(#""isWhole":false,"doing":"Requests""#)), bytes: 5, trouble: nil).offer == nil)
        let half = OldHistoryLine(try store(imported(#""isWhole":false,"trouble":"A day is missing.""#)), bytes: 5, trouble: nil)
        #expect(half.offer == .tryAgain && half.text == "A day is missing." && half.needsYou)
        #expect(OldHistoryLine(try store(imported(#""isWhole":true"#)), bytes: 5, trouble: "x").offer == .free)
    }

    @Test("What did not come along is said before somebody deletes it, each kind once")
    func leftOut() throws {
        func line(_ text: String) throws -> OldHistoryLine {
            let store: Store = try Recorded.read(#"""
                {"bytes":1,"isRead":true,"import":{"version":"1","beganAt":"2026-01-01T10:00:00Z",\#(text)}}
                """#)
            return OldHistoryLine(store, bytes: 5, trouble: nil)
        }
        let whole = try line(#"""
            "isWhole":true,"left":[{"kind":"account_alert","name":"Saga 70%"},{"kind":"pace_alerts"},
             {"kind":"account_alert","name":"Saga 85%"},{"kind":"moon","name":"Full"},{"kind":"tide"},{"kind":"wind"}]
            """#)
        #expect(whole.offer == .free && whole.text.contains("Not taken over"))
        #expect(whole.left.count == 4)
        #expect(whole.left.first?.hasPrefix("Alerts for one account: Saga 70%, Saga 85%.") == true)
        // Of a newer engine's.
        #expect(whole.left.suffix(2) == ["Other settings: Full.", "Other settings."])
        #expect(try line(#""isWhole":true"#).text == "All of it is in the new database.")

        let names = (1...5).map { #"{"kind":"unreadable","name":"n\#($0)"}"# }.joined(separator: ",")
        let part = try line(#""isWhole":false,"trouble":"A day is missing.","left":[\#(names)]"#)
        #expect(part.text.hasPrefix("A day is missing.") && part.needsYou)
        #expect(part.left == ["Settings that could not be read: n1, n2, n3 and 2 more."])
    }

    @Test("What the doctor says of the sources, each under its name once")
    func sources() throws {
        let answer: DoctorAnswer = try Recorded.read(#"""
            {"checks":[{"about":"store","state":"ok","text":"Fine."},
              {"about":"limits","state":"ok","text":"Read a minute ago."},
              {"about":"limits","state":"note","text":"Answers are kept."},
              {"about":"claude","state":"todo","text":"Not set up.","run":["pacer setup"]}],"accounts":[]}
            """#)
        let lines = SourceLines(answer).lines
        #expect(lines.map(\.title) == ["Claude Code", "Limits", ""])
        // The app has a window for it. Any other command is for a terminal.
        #expect(lines[0].isForSetup && lines[0].commands.isEmpty)
        #expect(!lines[1].isForSetup)
    }

    @Test("An account in the doctor's words has the name it has everywhere else")
    func accountNames() throws {
        let answer: DoctorAnswer = try Recorded.read(#"""
            {"checks":[{"about":"limits","state":"ok","text":"Account 0000ac3e: 5h 74%. Told by plugin 2 h ago."},
              {"about":"limits","state":"ok","text":"Account 0000610b: 5h 4%. Told by plugin 9 h ago."},
              {"about":"limits","state":"ok","text":"Account 99990000: 5h 1%."}],
             "accounts":[{"name":"0000ac3e"},{"name":"0000610b"},{"name":"99990000"}]}
            """#)
        let accounts: Accounts = try Recorded.read(#"""
            {"schemaVersion":1,"generatedAt":"2026-10-15T20:00:00Z","accounts":[
             {"id":"0000ac3e-aaaa","label":"Acme","displayName":"Acme","isActive":true,"unattributed":false},
             {"id":"0000610b-bbbb","label":"Account 610b","displayName":"Account 610b","isActive":false,"unattributed":false}]}
            """#)
        let lines = SourceLines(answer, accounts: accounts.accounts).lines.map(\.text)
        #expect(lines == ["Acme: 5h 74%. Told by plugin 2 h ago.", "Account 610b: 5h 4%. Told by plugin 9 h ago.",
                          "Account 99990000: 5h 1%."])
        #expect(SourceLines(answer).lines.first?.text.hasPrefix("Account 0000ac3e: ") == true)
    }
}
