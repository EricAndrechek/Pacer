import Foundation
import PacerClient
import PacerCore
@testable import PacerFeed
import PacerTestSandbox
import PacerUI
import Testing

/// The dashboard's numbers about use: what happens, today, and the days before.
@Suite struct DashboardNumbersTests {
    private static let now = Say.at("15 20:00")
    private static let opus = #""model":"claude-opus-5-5""#
    private static let haiku = #""model":"claude-haiku-4-5""#

    // MARK: - Today, whole

    private func today(_ rows: [String]) async throws -> Asked<TodaysParts> {
        try await Asked({ $0.answer(body: Say.usage(rows)) }) {
            try await TodaysParts($0, account: "acme", now: Self.now, calendar: Say.calendar)
        }
    }

    private static func hour(_ hour: String, _ model: String, cost: Double?) -> String {
        Say.row(#""at":"\#(Say.iso("15 \(hour):00"))",\#(model)"#, cost: cost)
    }

    @Test func oneAnswerIsTheDayItsHoursAndItsModels() async throws {
        let asked = try await today([
            Self.hour("09", Self.opus, cost: 2), Self.hour("09", Self.haiku, cost: 0.5),
            Self.hour("14", Self.opus, cost: 4),
        ])
        #expect(asked.questions == ["/v1/usage?from=2026-10-15&grain=hour&by=model&account=acme"])
        let today = asked.value
        #expect(today.day == "2026-10-15")
        #expect(today.whole.total == 6.5)
        #expect(today.whole.tokens.all == 3000)
        #expect(today.hours.map(\.id) == PacerChartBucket.allHourKeys)
        #expect(today.hours.filter { $0.total > 0 }.map(\.id) == ["09", "14"])
        #expect(today.hours.reduce(0) { $0 + $1.total } == today.whole.total)
        #expect(today.peakHour == 14)
        let models = Dictionary(uniqueKeysWithValues: today.models.map { ($0.id, $0.cost) })
        #expect(models == ["claude-opus-5-5": 6, "claude-haiku-4-5": 0.5])
    }

    @Test func aModelWithoutAPriceHasTheMarkAlsoWhenOneOfItsHoursHasAPrice() async throws {
        let models = try await today([
            Self.hour("09", Self.opus, cost: 2), Self.hour("10", Self.opus, cost: nil),
        ]).value.models
        #expect(models.map(\.cost) == [2])
        #expect(models.map(\.pricePendingModels) == [["claude-opus-5-5"]])
        #expect(models.map(\.tokens.all) == [2000])
    }

    @Test func aDayWithoutUseIsEmptyAndHasNoPeak() async throws {
        let today = try await today([]).value
        #expect(today.isEmpty)
        #expect(today.peakHour == nil)
        #expect(today.models.isEmpty)
    }

    /// The chart writes the cost on the later one of two, and the chip names the same.
    @Test func ofTwoHoursThatCostTheSameTheLaterIsThePeak() async throws {
        let today = try await today([Self.hour("09", Self.opus, cost: 2), Self.hour("11", Self.opus, cost: 2)]).value
        #expect(today.peakHour == 11)
    }

    // MARK: - The days before

    @Test func aMonthOfDaysHasTheWeekAndTheOneBefore() async throws {
        func day(_ date: String, _ model: String, cost: Double) -> String {
            Say.row(#""date":"\#(date)",\#(model)"#, cost: cost)
        }
        let rows = [
            day("2026-09-16", Self.opus, cost: 32), day("2026-10-01", Self.opus, cost: 16),
            day("2026-10-02", Self.opus, cost: 1), day("2026-10-08", Self.opus, cost: 2),
            day("2026-10-09", Self.opus, cost: 4), day("2026-10-09", Self.haiku, cost: 4),
            day("2026-10-15", Self.opus, cost: 8),
        ]
        let asked = try await Asked({ $0.answer(body: Say.usage(rows)) }) {
            try await LastDays($0, account: nil, now: Self.now, calendar: Say.calendar)
        }
        #expect(asked.questions == ["/v1/usage?from=2026-09-16&grain=day&by=model"])
        let last = asked.value
        #expect(last.costUSD == 67)
        #expect(last.days.count == 6)
        #expect(last.thisWeek.costUSD == 16)
        #expect(last.thisWeek.activeDays == 2)
        #expect(last.thisWeek.tokens == 3000)
        #expect(last.thisWeek.costPerMillionTokens.map { abs($0 - 16 / 0.003) < 1e-6 } == true)
        #expect(last.weekBefore.costUSD == 3)
        #expect(last.weekBefore.activeDays == 2)
    }

    // MARK: - This month

    private func last(_ rows: [String], now: Date) async throws -> Asked<LastDays> {
        try await Asked({ $0.answer(body: Say.usage(rows)) }) {
            try await LastDays($0, account: nil, now: now, calendar: Say.calendar)
        }
    }

    private static func day(_ date: String, cost: Double) -> String {
        Say.row(#""date":"\#(date)",\#(opus)"#, cost: cost)
    }

    @Test func theMonthIsWhatItCostSoFarAndHowLongItStillIs() async throws {
        let month = try await last([
            Self.day("2026-09-30", cost: 50), Self.day("2026-10-01", cost: 16), Self.day("2026-10-15", cost: 8),
            Say.row(#""date":"2026-10-15",\#(Self.haiku)"#, cost: nil),
        ], now: Self.now).value.month
        #expect(month.cost == 24)
        #expect(month.tokens == 3000)
        #expect(month.activeDays == 2)
        #expect(month.averageActiveDayCost == 12)
        #expect(month.daysLeft == 16)
        #expect(month.pricePendingModels == ["claude-haiku-4-5"])
    }

    /// That is one day more than the chart above it has.
    @Test func onThe31stTheMonthBeginsBeforeTheThirtyDays() async throws {
        let asked = try await last([Self.day("2026-10-01", cost: 16), Self.day("2026-10-02", cost: 1)], now: Say.at("31 20:00"))
        #expect(asked.questions == ["/v1/usage?from=2026-10-01&grain=day&by=model"])
        #expect(asked.value.month.cost == 17)
        #expect(asked.value.month.daysLeft == 0)
        #expect(asked.value.costUSD == 1)
        #expect(asked.value.days.map(\.id) == ["2026-10-02"])
    }

    @Test func aMonthBeginsWithNothing() async throws {
        let month = try await last([Self.day("2026-09-30", cost: 50)], now: Say.at("01 00:10")).value.month
        #expect(month.cost == 0)
        #expect(month.activeDays == 0)
        #expect(month.averageActiveDayCost == 0)
        #expect(month.daysLeft == 30)
    }

    /// Every sum that it is in is too low.
    @Test func whatHasNoPriceYetIsMarkedWhereverItIsIn() async throws {
        let saga = #""model":"claude-saga-5""#
        let rows = [
            Say.row(#""date":"2026-10-08",\#(Self.opus)"#, cost: 2),
            Say.row(#""date":"2026-10-15",\#(Self.opus)"#, cost: 2), Say.row(#""date":"2026-10-15",\#(saga)"#, cost: nil),
        ]
        let last = try await Asked({ $0.answer(body: Say.usage(rows)) }) {
            try await LastDays($0, account: nil, now: Self.now, calendar: Say.calendar)
        }.value
        #expect(last.days.map(\.pricePendingModels) == [[], ["claude-saga-5"]])
        #expect(last.days.pricePendingModels == ["claude-saga-5"])
        #expect(last.thisWeek.pricePendingModels == ["claude-saga-5"])
        #expect(last.weekBefore.pricePendingModels == [])

        let now = try await happening { request in
            let when = #""firstAt":"\#(Say.iso("15 17:55"))","lastAt":"\#(Say.iso("15 19:55"))""#
            return request.number == 0
                ? Say.usage([Say.row(#"\#(saga),"session":"s2",\#(when)"#, cost: nil)])
                : Say.usage([Say.row(#""session":"s2",\#(when)"#, cost: nil)])
        }.value
        #expect(now.pricePendingModels == ["claude-saga-5"])
        #expect(now.running(at: Self.now)?.pricePendingModels == [PacerPricePending.unnamed])
    }

    @Test func aWeekWithoutUseHasNoPriceForAMillionTokens() async throws {
        let last = try await Asked({ $0.answer(body: Say.usage([])) }) {
            try await LastDays($0, account: nil, now: Self.now, calendar: Say.calendar)
        }.value
        #expect(last.thisWeek.costPerMillionTokens == nil)
        #expect(last.thisWeek.activeDays == 0)
    }

    // MARK: - Now

    private func happening(_ answer: @escaping @Sendable (FakeDaemon.Request) -> String) async throws -> Asked<HappeningNow> {
        try await Asked({ $0.answer(body: answer($0)) }) {
            try await HappeningNow($0, .init(account: nil, minute: Self.now))
        }
    }

    private static func used(_ model: String, _ session: String, last: String, cost: Double) -> String {
        Say.row(#"\#(model),"session":"\#(session)","lastAt":"\#(Say.iso("15 \(last)"))""#, requests: 3, cost: cost)
    }

    @Test func theSessionThatWasUsedLastIsTheOneThatRuns() async throws {
        let asked = try await happening { request in
            if request.number == 0 {
                return Say.usage([
                    Self.used(Self.haiku, "s1", last: "19:20", cost: 1), Self.used(Self.opus, "s2", last: "19:55", cost: 2),
                ])
            }
            let whole = #""session":"s2","project":"p","firstAt":"\#(Say.iso("15 17:55"))","lastAt":"\#(Say.iso("15 19:55"))""#
            return Say.usage([Say.row(whole, cost: 40)], more: """
            ,"projects":[{"id":"p","name":"site"}],"sessions":[{"id":"s2","model":"claude-opus-5-5","project":"p"}]
            """)
        }
        #expect(asked.questions == [
            "/v1/usage?from=2026-10-15T19:00:00Z&grain=all&by=model,session",
            "/v1/usage?grain=all&by=session&session=s2",
        ])
        let now = asked.value
        #expect(now.costUSD == 3)
        #expect(now.requests == 6)
        #expect(now.last == .init(at: Say.at("15 19:55"), model: "claude-opus-5-5"))
        let session = try #require(now.running(at: Self.now))
        #expect(session.project == "site")
        #expect(session.costUSD == 40)
        #expect(session.length == "2.0 hr")
        #expect(now.isLive(at: Self.now))
        // Ten minutes without anything, and it is over, without asking again.
        #expect(now.running(at: Say.at("15 20:05")) == nil)
        #expect(!now.isLive(at: Say.at("15 20:05")))
    }

    @Test func withoutUseInTheLastHourItSaysWhenTheLastWas() async throws {
        let asked = try await happening { request in
            request.number == 0 ? Say.usage([]) : Say.usage([
                Say.row(#"\#(Self.haiku),"lastAt":"\#(Say.iso("12 10:00"))""#),
                Say.row(#"\#(Self.opus),"lastAt":"\#(Say.iso("13 10:00"))""#),
            ])
        }
        #expect(asked.questions.count == 2)
        #expect(asked.value.last == .init(at: Say.at("13 10:00"), model: "claude-opus-5-5"))
        #expect(asked.value.session == nil)
        #expect(asked.value.tokens == 0)
    }

    @Test func afterAWeekWithoutUseItLooksThroughAllOfIt() async throws {
        let asked = try await happening { _ in Say.usage([]) }
        #expect(asked.questions == [
            "/v1/usage?from=2026-10-15T19:00:00Z&grain=all&by=model,session",
            "/v1/usage?from=2026-10-08T20:00:00Z&grain=all&by=model", "/v1/usage?grain=all&by=model",
        ])
        #expect(asked.value.last == nil)
    }

    @Test func aShortSessionIsInMinutes() {
        func length(_ last: String) -> String {
            HappeningNow.Session(id: "s", project: "p", costUSD: 1, pricePendingModels: [],
                                 firstAt: Say.at("15 19:00"), lastAt: Say.at(last)).length
        }
        #expect(length("15 19:00") == "1 min")
        #expect(length("15 19:25") == "25 min")
        #expect(length("15 20:24") == "1.4 hr")
    }

    @Test func aSessionOfDaysIsInDays() {
        func length(_ last: String) -> String {
            HappeningNow.Session(id: "s", project: "p", costUSD: 1, pricePendingModels: [],
                                 firstAt: Say.at("01 19:00"), lastAt: Say.at(last)).length
        }
        #expect(length("03 18:00") == "47.0 hr")
        #expect(length("03 19:00") == "2 day")
        #expect(length("30 07:00") == "29 day")
    }

    // MARK: - Today, as one number

    private func budget(_ value: String) async throws -> Double? {
        try await Asked({ request in
            let isSetting = request.path.hasPrefix("/v1/settings")
            request.answer(body: isSetting ? #"{"name":"alert.day_cost","here":false,"value":\#(value)}"#
                : Say.usage([Say.row(Self.opus, cost: 12)]))
        }) { try await TodaysSum($0, account: nil, now: Self.now) }.value.budgetUSD
    }

    @Test func theBudgetIsTheAlertsAsLongAsThatOneIsOn() async throws {
        #expect(try await budget(#"{"on":true,"usd":80}"#) == 80)
        #expect(try await budget(#"{"on":false,"usd":80}"#) == nil)
        #expect(try await budget(#"{"on":true,"usd":0}"#) == nil)
    }

    // MARK: - Over the plan

    private func over(_ more: [String: String], account: String?) async throws -> Asked<Overage> {
        try await Asked({ $0.answer(body: Say.accounts(["Acme", "Globex"], more: more)) }) {
            try await Overage($0, account: account)
        }
    }

    /// Of all accounts, the one signed in, as 0.9 had it: two accounts' extra use is not one quota.
    @Test func whatWasSpentOverThePlanIsOfTheAccountWhoseLimitsAreShown() async throws {
        let more = ["Acme": #","overageUsd":12.5,"overageAt":"2026-10-15T19:00:00Z""#, "Globex": #","overageUsd":3"#]
        let all = try await over(more, account: nil)
        #expect(all.value.usd == 12.5)
        #expect(all.questions == ["/v1/accounts"])
        #expect(try await over(more, account: "globex").value.usd == 3)
        // Nothing over it, or an engine that does not say, is no chip.
        #expect(try await over(["Acme": #","overageUsd":0"#], account: nil).value.usd == nil)
        #expect(try await over([:], account: nil).value.usd == nil)
        #expect(try await over(more, account: "initech").value.usd == nil)
    }

    // MARK: - The accounts in Settings

    @Test func settingsSaysWhichOtherProgramsUseEachOfSeveral() async throws {
        let desktop = #","clients":[{"app":"claude-desktop","lastAt":"2026-10-15T19:50:00Z"}]"#
        func asked(_ names: [String]) async throws -> Asked<AccountSettings> {
            try await Asked({ request in
                request.answer(body: Say.accounts(names, more: ["Globex": desktop, "Acme": desktop]))
            }) { try await AccountSettings($0) }
        }
        func accounts(_ names: [String]) async throws -> [AccountSettings.Account] {
            try await asked(names).value.accounts
        }
        // The accounts alone: what was said of them is asked for when somebody says something,
        // and not with every reading.
        #expect(try await asked(["Acme", "Globex"]).questions == ["/v1/accounts"])
        let two = try await accounts(["Acme", "Globex"])
        #expect(two.map { $0.clients.labels(at: Self.now) } == [["Desktop"], ["Desktop"]])
        // With one there is nothing to tell apart.
        #expect(try await accounts(["Acme"]).map { $0.clients.labels(at: Self.now) } == [[]])
    }
}
