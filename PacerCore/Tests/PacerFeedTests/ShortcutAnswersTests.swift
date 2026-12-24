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

    private func window(_ key: String, _ used: Int, resetsAt: String?, length: Int? = nil) -> String {
        let reset = resetsAt.map { #","resetsAt":"\#($0)""# } ?? ""
        let long = length.map { #","lengthSeconds":\#($0)"# } ?? ""
        return """
        {"identity":"\(key)","label":"","group":"","usedPercent":\(used),"sampledAt":"2026-10-15T19:55:00Z"\(reset)\(long)}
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

    // MARK: - Ahead

    /// `resetsAt` in seconds after `then`.
    private func forecast(_ window: String, resetsAt: TimeInterval, mayHit: Bool, inSeconds: Double? = nil,
                          account: String? = nil) -> LimitsForecast.Forecast {
        LimitsForecast.Forecast(
            account: account, window: window, resetsAt: then.addingTimeInterval(resetsAt),
            atResetPercent: mayHit ? 100 : 62, mayHit: mayHit, mayHitInSeconds: inSeconds)
    }

    /// As the pace card says it: of the account logged in, of this cycle, and only where the
    /// engine backs the claim. The soonest is named.
    @Test func willALimitBeReached() throws {
        let answers = try answers(limits: """
            "fiveHour":\(window("five_hour", 60, resetsAt: "2026-10-15T21:00:00Z", length: 18_000)),
            "sevenDay":\(window("seven_day", 80, resetsAt: "2026-10-19T15:00:00Z", length: 604_800))
            """)
        // The reset jitters by milliseconds from one answer to the next.
        let soon = forecast("five_hour", resetsAt: 3600.004, mayHit: true, inSeconds: 1800)
        let week = forecast("seven_day", resetsAt: 91 * 3600, mayHit: true)
        let first = try answers.willHitLimit([week, soon])
        #expect(first == .init(value: true, sentence: "On pace to hit your 5-hour limit \(pacerRelative(then + 1800, now: then))."))
        // A week's limit is said without a time.
        #expect(try answers.willHitLimit([week]).sentence == "On pace to hit your 7-day limit before it resets.")
        let no = ShortcutAnswer(value: false, sentence: "You're not on pace to hit a limit before it resets.")
        #expect(try answers.willHitLimit([]) == no)
        #expect(try answers.willHitLimit([forecast("five_hour", resetsAt: 3600, mayHit: false)]) == no)
        // Of the cycle before, and of another account.
        #expect(try answers.willHitLimit([forecast("five_hour", resetsAt: -4 * 3600, mayHit: true)]) == no)
        #expect(try answers.willHitLimit([forecast("five_hour", resetsAt: 3600, mayHit: true,
                                                   account: "other")]) == no)
    }

    @Test func aLimitReachedAlreadyIsSaid() throws {
        let full = try answers(limits: """
            "fiveHour":\(window("five_hour", 100, resetsAt: "2026-10-15T21:00:00Z")),
            "sevenDay":\(window("seven_day", 20, resetsAt: "2026-10-19T15:00:00Z"))
            """)
        let said = try full.willHitLimit([])
        #expect(said == .init(value: true, sentence: "You've hit your 5-hour limit. It resets \(pacerRelative(then + 3600, now: then))."))
        // Past its reset it is of the window before.
        let old = try answers(limits: #""fiveHour":\#(window("five_hour", 100, resetsAt: "2026-10-15T19:00:00Z"))"#)
        #expect(try old.willHitLimit([]).value == false)
        #expect(throws: ShortcutAnswers.Missing.reading) { try self.answers(limits: "").willHitLimit([]) }
    }

    /// The engine's point where it says one, else what was spent and why there is no more.
    @Test func theProjectedCostOfToday() {
        let midnight = then.addingTimeInterval(4 * 3600)
        func answer(_ at: Double?, why: String? = nil) -> ShortcutAnswer<Double> {
            ShortcutAnswers.projectedToday(
                SpendForecast(date: "2026-10-15", endsAt: midnight, costUSD: 12.5, atMidnightUSD: at, why: why), now: then)
        }
        #expect(answer(702.4) == .init(value: 702.4, sentence: "Projected to spend \(pacerCostExact(702.4)) today."))
        let spent = pacerCostExact(12.5)
        #expect(answer(nil, why: "firstDays") == .init(
            value: 12.5, sentence: "Not enough history to project — you've spent \(spent) so far today."))
        #expect(answer(nil, why: "early").sentence == "Too early in the day to project — you've spent \(spent) so far today.")
        #expect(answer(nil, why: "unpriced").sentence.hasPrefix("Some of today's use has no price yet"))
        #expect(answer(nil, why: "building").sentence.hasPrefix("Pacer is still reading your history"))
        #expect(answer(nil, why: "noBetterThanPace").sentence == "Pacer can't project today yet — you've spent \(spent) so far today.")
        #expect(answer(nil, why: "somethingNew").value == 12.5)
    }

    /// 0.9's three words, from where today stands among one's days, and the fact behind them.
    @Test func theSpendingPace() throws {
        func pace(_ percentile: Double?, days: Int = 12, at: Date = Say.at("15 20:00")) throws -> ShortcutAnswer<String> {
            let place = percentile.map { #","percentile":\#($0)"# } ?? ""
            let json = #"{"date":"2026-10-15","costUsd":3,"usualByNowUsd":4,"ratio":0.75,"days":\#(days)\#(place)}"#
            return ShortcutAnswers.pace(try JSONDecoder().decode(UsageCompared.Today.self, from: Data(json.utf8)),
                                        now: at, calendar: Say.calendar)
        }
        #expect(try pace(0.1) == .init(value: "quieter than usual",
            sentence: "Today is quieter than usual for you. Quieter than 90% of your weekdays by this hour."))
        #expect(try pace(0) == .init(value: "quieter than usual",
            sentence: "Today is quieter than usual for you. The quietest of your last 12 weekdays by this hour."))
        #expect(try pace(0.25).value == "about normal")
        #expect(try pace(0.5).sentence == "Today is about normal for you. Busier than 50% of your weekdays by this hour.")
        #expect(try pace(0.7499).value == "about normal")
        #expect(try pace(0.75) == .init(value: "running hot",
            sentence: "Today is running hot for you. Busier than 75% of your weekdays by this hour."))
        #expect(try pace(0.9091, days: 44).sentence == "Today is running hot for you. Busier than 90% of your weekdays by this hour.")
        #expect(try pace(1, days: 44).sentence == "Today is running hot for you. The busiest of your last 44 weekdays by this hour.")
        // On a Saturday it is the weekend days.
        #expect(try pace(0.9, at: Say.at("17 12:00")).sentence.hasSuffix("Busier than 90% of your weekend days by this hour."))
        // Of fewer than ten days, the three words alone.
        #expect(try pace(0.9091, days: 9) == .init(value: "running hot", sentence: "Today is running hot for you."))
        #expect(try pace(0.1, days: 9).sentence == "Today is quieter than usual for you.")
        let unknown = ShortcutAnswer(value: "unknown", sentence: "Not enough history yet to judge your pace.")
        #expect(try pace(nil) == unknown)
        #expect(ShortcutAnswers.pace(nil) == unknown)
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
