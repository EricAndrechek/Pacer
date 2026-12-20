import Foundation
import PacerClient
import PacerCore
import PacerTestSandbox
import PacerUI
import Testing
@testable import PacerFeed

/// What the actions in Shortcuts give back. The words are those of Pacer 0.9, as people hear them.
@Suite struct ShortcutAnswersTests {
    /// When the recorded answer was written.
    private let then = Date(timeIntervalSince1970: 1_792_094_400)

    private func recorded() throws -> String {
        let file = URL(filePath: #filePath).appending(path: "../../../../core/testdata/api/snapshot.json")
        return try String(contentsOf: file.standardizedFileURL, encoding: .utf8)
    }

    private func answers(limits: String? = nil, now: Date? = nil) throws -> ShortcutAnswers {
        let text = limits.map { """
            {"generatedAt":"2026-10-15T20:00:00Z","dataSource":{},"limits":{\($0)},
            "cost":{"todayUSD":0,"weekUSD":0,"monthUSD":0,"allTimeUSD":0},
            "tokens":{"todayInput":0,"todayOutput":0,"todayCacheRead":0,"todayTotal":0}}
            """ }
        return ShortcutAnswers(try Recorded.read(try text ?? recorded()), now: now ?? then)
    }

    private func window(_ key: String, _ used: Int, resetsAt: String?) -> String {
        let reset = resetsAt.map { #","resetsAt":"\#($0)""# } ?? ""
        return """
        {"identity":"\(key)","label":"","group":"","usedPercent":\(used),"sampledAt":"2026-10-15T19:55:00Z"\(reset)}
        """
    }

    @Test func whatTheRecordedSnapshotGives() throws {
        let answers = try answers()
        #expect(try answers.fiveHourUsage() == .init(value: 37, sentence: "5-hour usage is 37%."))
        #expect(try answers.sevenDayUsage() == .init(value: 44, sentence: "7-day usage is 44%."))
        let reset = try answers.fiveHourReset()
        #expect(reset.value == then.addingTimeInterval(3600))
        #expect(reset.sentence.hasPrefix("Your 5-hour limit resets in 1"))
        #expect(answers.todayCost == .init(value: 0.438833, sentence: "Today's Claude Code cost is \(pacerCostExact(0.438833))."))
        #expect(answers.weekCost.value == 0.632861)
        #expect(answers.monthCost.value == 1.813931)
        #expect(answers.todayTokens == .init(value: 4988, sentence: "You've used \(4988.formatted()) tokens today."))
    }

    @Test func theJSONIsAllThatTheDaemonSaid() throws {
        let answer = try answers().json()
        let said = try JSONSerialization.jsonObject(with: Data(try recorded().utf8)) as? NSDictionary
        let given = try JSONSerialization.jsonObject(with: Data(answer.value.utf8)) as? NSDictionary
        #expect(given == said && said != nil)
        // A field that this app does not read, and the layout of Pacer 0.9.
        #expect(answer.value.contains("\n  \"schemaVersion\" : 1"))
        #expect(answer.value.contains(#""projectPath" : "/work/acme/site""#))
        #expect(answer.sentence == "5h 37%, 7d 44%, \(pacerCostExact(0.438833)) today.")
    }

    @Test func aWindowPastItsResetIsIdle() throws {
        let old = try answers(limits: """
            "fiveHour":\(window("five_hour", 90, resetsAt: "2026-10-15T19:00:00Z")),
            "sevenDay":\(window("seven_day", 20, resetsAt: "2026-10-19T15:00:00Z"))
            """)
        #expect(try old.fiveHourUsage().value == 0)
        #expect(throws: ShortcutAnswers.Missing.runningWindow) { try old.fiveHourReset() }
        #expect(try old.json().sentence.hasPrefix("5h 0%, 7d 20%"))
    }

    @Test func anAccountWithoutAFiveHourLimitHasAllOfItLeft() throws {
        let ultra = try answers(limits: #""sevenDay":\#(window("seven_day", 20, resetsAt: "2026-10-19T15:00:00Z"))"#)
        #expect(try ultra.fiveHourUsage() == .init(value: 0, sentence: "This account has no 5-hour limit."))
        #expect(throws: ShortcutAnswers.Missing.fiveHourLimit) { try ultra.fiveHourReset() }
        #expect(try ultra.json().sentence.hasPrefix("7d 20%, "))
    }

    @Test func whatWasNeverReadIsNoNumber() throws {
        let new = try answers(limits: "")
        #expect(throws: ShortcutAnswers.Missing.reading) { try new.fiveHourUsage() }
        #expect(throws: ShortcutAnswers.Missing.reading) { try new.sevenDayUsage() }
        #expect(throws: ShortcutAnswers.Missing.reading) { try new.fiveHourReset() }
        #expect(try new.json().sentence.hasPrefix("5h —, 7d —, "))
    }

    @Test func anEngineThatIsJustStartingIsWaitedFor() async throws {
        let socket = FakeDaemon.place()
        let snapshot = try recorded()
        let starting = Task {
            try await Task.sleep(for: .milliseconds(400))
            return FakeDaemon(at: socket) { $0.answer(body: snapshot) }
        }
        let answers = try await ShortcutAnswers(PacerClient(socket: socket), patience: .seconds(20))
        #expect(answers.todayTokens.value == 4988)
        try await starting.value.stop()
    }

    @Test func oneThatStaysAwayIsSaidInASentence() async throws {
        do {
            _ = try await ShortcutAnswers(PacerClient(socket: FakeDaemon.place()), patience: .milliseconds(300))
            Issue.record("somebody answered")
        } catch let error as PacerClientError {
            #expect(error.whyNoAnswer == "Pacer's engine is not running.")
        }
    }

    @Test func catchingUpAsksTheEngineToTakeInWhatItWasToldOf() async throws {
        let about = #"{"name":"Pacer","version":"0.1.0","schemaVersion":1,"endpoints":[],"upToDate":[]}"#
        let (_, asked) = try await Said.asking({ _ in about }) { try await ShortcutAnswers.catchUp($0) }
        #expect(asked == ["/?fresh"])
    }
}
