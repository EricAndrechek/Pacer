import Foundation
import PacerClient
import PacerCore
@testable import PacerFeed
import PacerTestSandbox
import PacerUI
import Testing

/// The pace card and the chip beside the dashboard's title: the limits, as they were read.
@Suite struct PaceCardTests {
    private static let now = Say.at("15 20:00")

    // MARK: - What the daemon says

    private struct Window {
        var identity: String
        var label: String
        var group = "weekly"
        var used = 40.0
        var readAt = "15 19:55"
        var resetsAt: String? = "19 15:00"
        var length: Int? = 7 * 86_400
        var more = ""

        static let fiveHour = Window(
            identity: "five_hour", label: "5-hour", group: "session", used: 37, resetsAt: "15 21:00", length: 5 * 3600)
        static let week = Window(identity: "seven_day", label: "7-day")
        static let fable = Window(identity: "weekly_scoped|Fable|", label: "Fable")

        func with(_ change: (inout Window) -> Void) -> Window {
            var copy = self
            change(&copy)
            return copy
        }

        var json: String {
            let resets = resetsAt.map { #","resetsAt":"\#(Say.iso($0))""# } ?? ""
            let length = length.map { #","lengthSeconds":\#($0)"# } ?? ""
            return """
            {"identity":"\(identity)","label":"\(label)","group":"\(group)","usedPercent":\(used),
            "sampledAt":"\(Say.iso(readAt))"\(resets)\(length)\(more)}
            """
        }
    }

    private static func limits(_ windows: [Window]) -> String {
        func one(_ name: String, _ identity: String) -> [String] {
            windows.filter { $0.identity == identity }.map { #""\#(name)":\#($0.json)"# }
        }
        let scoped = windows.filter { $0.identity.contains("|") }.map(\.json).joined(separator: ",")
        let limits = one("fiveHour", "five_hour") + one("sevenDay", "seven_day") + [#""scoped":[\#(scoped)]"#]
        return "{\(limits.joined(separator: ","))}"
    }

    private static func snapshot(source: String) -> String {
        """
        {"generatedAt":"2026-10-15T20:00:00Z","cost":{"todayUSD":0,"weekUSD":0,"monthUSD":0,"allTimeUSD":0},
        "tokens":{"todayInput":0,"todayOutput":0,"todayCacheRead":0,"todayTotal":0},
        "dataSource":{\(source)},"limits":{"scoped":[]}}
        """
    }

    private static func reading(_ window: String, _ at: String, _ used: Double, resets: String, more: String = "") -> String {
        """
        {"window":"\(window)","at":"\(Say.iso(at))","usedPercent":\(used),"resetsAt":"\(Say.iso(resets))"\(more)}
        """
    }

    private static func readings(_ readings: [String]) -> String {
        #"{"generatedAt":"2026-10-15T20:00:00Z","readings":[\#(readings.joined(separator: ","))],"windows":[]}"#
    }

    /// The card of accounts that have `windows` by name, the first being logged in.
    private func card(
        _ accounts: [(String, [Window])], scope: String? = nil, readings: [String] = [],
        trouble: String? = nil, lastUsed: String = "15 19:00", more: [String: String] = [:],
        forecasts: [String] = []
    ) async throws -> Asked<PaceCard> {
        let list = Say.accounts(accounts.map(\.0), lastUsed: lastUsed, more: more)
        let trouble = trouble.map { #","trouble":{"why":"\#($0)"}"# } ?? ""
        let limits = accounts.map { name, windows in
            #"{"account":"\#(name.lowercased())","limits":\#(Self.limits(windows))\#(trouble)}"#
        }.joined(separator: ",")
        let all = #"{"generatedAt":"2026-10-15T20:00:00Z","accounts":[\#(limits)]}"#
        let ahead = #"{"generatedAt":"2026-10-15T20:00:00Z","forecasts":[\#(forecasts.joined(separator: ","))]}"#
        return try await Asked({ request in
            if request.path == "/v1/accounts" { return request.answer(body: list) }
            if request.path == "/v1/limits/forecast" { return request.answer(body: ahead) }
            request.answer(body: request.path == "/v1/limits" ? all : Self.readings(readings))
        }) { try await PaceCard($0, scope: scope, now: Self.now) }
    }

    private static func forecast(_ account: String, _ window: String, resets: String, _ more: String) -> String {
        #"{"account":"\#(account)","window":"\#(window)","resetsAt":"\#(Say.iso(resets))",\#(more)}"#
    }

    // MARK: - Which columns there are

    @Test func allAccountsAreEachAndOneIsThatOne() async throws {
        let two: [(String, [Window])] = [("Acme", [.fiveHour, .week]), ("Globex", [.week])]
        let all = try await card(two).value
        #expect(all.accounts.map(\.name) == ["Acme", "Globex"])
        #expect(all.accounts.map(\.isSignedIn) == [true, false])
        #expect(all.accounts.map(\.plan) == ["Max 5x", "Max 5x"])
        #expect(all.accounts.flatMap(\.limits).map(\.id)
            == ["acme|five_hour", "acme|seven_day", "globex|seven_day"])
        let one = try await card(two, scope: "globex").value
        #expect(one.accounts.map(\.name) == ["Globex"])
    }

    /// Nobody knows whose that work was, so it has no limits.
    @Test func workOfNobodyHasNoColumns() async throws {
        let card = try await card([("Acme", [.week]), ("Unattributed", [])]).value
        #expect(card.accounts.map(\.name) == ["Acme"])
    }

    /// The Ultra plan. Beside it, one that was never read has both, and says so.
    @Test func aPlanWithoutASessionHasNoColumnForIt() async throws {
        let card = try await card([("Acme", [.week, .fable]), ("Globex", [])]).value
        #expect(card.accounts[0].limits.map(\.name) == ["7-day", "Fable"])
        #expect(card.accounts[1].limits.map(\.name) == ["5-hour", "7-day"])
        #expect(card.accounts[1].limits.allSatisfy { $0.used == nil && $0.line(at: Self.now) == nil })
        #expect(card.hasScoped && card.hasReading)
    }

    @Test func withoutAnAccountTheLimitsAreStillThere() async throws {
        let card = try await Asked({ request in
            let nobodys = #"{"generatedAt":"2026-10-15T20:00:00Z","accounts":[{"limits":{"scoped":[]}}]}"#
            request.answer(body: request.path == "/v1/accounts" ? Say.accounts([]) : nobodys)
        }) { try await PaceCard($0, scope: nil, now: Self.now) }.value
        #expect(card.accounts.map(\.limits.count) == [2])
        #expect(!card.hasReading)
    }

    // MARK: - The line

    /// Each length is asked from the beginning of its own cycle.
    @Test func theLineIsOfTheCycleAndReachesNow() async throws {
        let resets = "19 15:00"
        let asked = try await card([("Acme", [.fiveHour, .week])], readings: [
            // The cycle before, which ended with more.
            Self.reading("seven_day", "12 14:00", 90, resets: "12 15:00"),
            Self.reading("seven_day", "12 16:00", 1, resets: resets),
            // The server says it some seconds differently each time.
            #"{"window":"seven_day","at":"2026-10-12T16:20:00Z","usedPercent":5,"resetsAt":"2026-10-19T14:59:58Z"}"#,
            Self.reading("seven_day", "15 19:55", 40, resets: resets),
        ])
        #expect(asked.questions.filter { $0.hasPrefix("/v1/limits/readings") } == [
            "/v1/limits/readings?from=2026-10-15T16:00:00Z&account=acme&stretch=45&window=five_hour",
            "/v1/limits/readings?from=2026-10-12T15:00:00Z&account=acme&stretch=1440&window=seven_day",
        ])
        let week = try #require(asked.value.accounts[0].limits.last)
        let line = try #require(week.line(at: Self.now))
        #expect(line.points.map(\.value) == [1, 5, 40, 40])
        #expect(line.points.last?.time == Self.now)
        // Three days without a reading are a gap, five minutes are none.
        #expect(line.points.map(\.gapBefore) == [false, false, true, false])
        // An hour later, without another reading, the end is drawn apart. A week's line ends at
        // the last whole step of 24 minutes, which is less than a point of the chart.
        let later = try #require(week.line(at: Say.at("15 21:00")))
        #expect(later.points.last?.gapBefore == true)
        #expect(later.points.last?.time == Say.at("15 20:48"))
        // And apart as soon as the reading is a gap old, whatever step the end is at.
        #expect(week.line(at: Say.at("15 20:24"))?.points.last?.gapBefore == false)
        #expect(week.line(at: Say.at("15 20:26"))?.points.last?.gapBefore == true)
        #expect(week.line(at: Say.at("15 20:26"))?.points.last?.time == Say.at("15 20:24"))
    }

    /// While agents work a limit is read every few seconds, mostly with the number it had. Such a
    /// reading draws nothing that was not there: the age under the number is said in minutes, and
    /// a second is not a point of any chart. So the card it makes is the card before, and nothing
    /// of it is worked out or laid out again (it was, 10 times a minute, with 30 to 45 charts).
    @Test func aLimitReadAgainWithTheSameNumberIsTheSameCard() async throws {
        func live(until: String, asOf: String) -> String {
            """
            ,"livePercentage":40.6,"liveIsEstimate":true,"liveUntil":"\(Say.iso(until))",
            "liveAsOf":"\(Say.iso(asOf))","liveLowPercent":40,"liveHighPercent":43
            """
        }
        func card(readAt: String, burn: Double, live: String, lastUsed: String, percent: Double = 67.2,
                  used: Double = 40) async throws -> PaceCard {
            let more = #","recentBurnPercentPerHour":\#(burn)"# + live
            let windows = [Window.fiveHour, .week].map { window in
                window.with { $0.readAt = readAt; $0.more = more; if $0.identity == "seven_day" { $0.used = used } }
            }
            return try await self.card([("Acme", windows)], readings: [
                Self.reading("seven_day", "15 10:00", 20, resets: "19 15:00"),
                Self.reading("seven_day", "15 19:55", 40, resets: "19 15:00"),
                Self.reading("five_hour", "15 19:55", 37, resets: "15 21:00"),
            ], lastUsed: lastUsed, forecasts: [
                Self.forecast("acme", "seven_day", resets: "19 15:00", #""atResetPercent":\#(percent),"rule":"average-pace""#),
                Self.forecast("acme", "five_hour", resets: "15 21:00", #""atResetPercent":100,"mayHit":true,"mayHitInSeconds":2700"#),
            ]).value
        }
        let one = try await card(readAt: "15 19:55:02", burn: 32.61, live: live(until: "15 20:55:02", asOf: "15 19:55:06"),
                                 lastUsed: "15 19:55:04")
        // Five seconds on: read again, an estimate that ends as much later and reaches as much
        // further, a rate a hair lower, a forecast a hair off, and something used since.
        let again = try await card(readAt: "15 19:55:07", burn: 32.52, live: live(until: "15 20:55:07", asOf: "15 19:55:03"),
                                   lastUsed: "15 19:55:09", percent: 67.24)
        #expect(one == again)
        let week = try #require(one.accounts[0].limits.last)
        #expect(week.readAt == Say.at("15 19:55") && week.burn(at: Self.now) == "+33%/hr")
        #expect(try #require(week.chart(at: Self.now)) == #require(again.accounts[0].limits.last?.chart(at: Self.now)))

        // What is drawn of it is another card: a point more, a rate that is said otherwise, a
        // forecast that rounds otherwise, and the next minute, at which its age is another.
        #expect(try await card(readAt: "15 19:55:07", burn: 32.61, live: live(until: "15 20:55:07", asOf: "15 19:55:03"),
                               lastUsed: "15 19:55:09", used: 41) != one)
        #expect(try await card(readAt: "15 19:55:07", burn: 33.6, live: live(until: "15 20:55:07", asOf: "15 19:55:03"),
                               lastUsed: "15 19:55:09") != one)
        #expect(try await card(readAt: "15 19:55:07", burn: 32.61, live: live(until: "15 20:55:07", asOf: "15 19:55:03"),
                               lastUsed: "15 19:55:09", percent: 67.6) != one)
        #expect(try await card(readAt: "15 19:55:40", burn: 32.61, live: live(until: "15 20:55:40", asOf: "15 19:55:41"),
                               lastUsed: "15 19:55:42") != one)
    }

    /// A line is up to a week of readings, and mostly only one account is at work.
    @Test func onlyWhatWasReadSinceIsAskedForAgain() async throws {
        let lines = PaceLines()
        func questions(_ readAt: String, at now: Date) async throws -> [String] {
            let globex = Window.week.with { $0.readAt = readAt }
            let accounts = [("Acme", [Window.week]), ("Globex", [globex])].map { name, windows in
                #"{"account":"\#(name.lowercased())","limits":\#(Self.limits(windows))}"#
            }.joined(separator: ",")
            let all = #"{"generatedAt":"2026-10-15T20:00:00Z","accounts":[\#(accounts)]}"#
            let asked = try await Asked({ request in
                if request.path == "/v1/accounts" { return request.answer(body: Say.accounts(["Acme", "Globex"])) }
                request.answer(body: request.path == "/v1/limits" ? all
                    : Self.readings([Self.reading("seven_day", "15 19:55", 40, resets: "19 15:00")]))
            }) { try await PaceCard($0, scope: nil, lines: lines, now: now) }
            let drawn = asked.value.accounts.map { $0.limits[0].line(at: now)?.points.isEmpty == false }
            #expect(drawn == [true, true])
            return asked.questions.filter { $0.hasPrefix("/v1/limits/readings") }
                .map { $0.contains("account=acme") ? "acme" : "globex" }
        }
        #expect(try await questions("15 19:55", at: Self.now) == ["acme", "globex"])
        #expect(try await questions("15 19:55", at: Self.now + 5) == [])
        // Read again: of a week one reading in 24 minutes is drawn, and the line ends in the new one.
        #expect(try await questions("15 20:00", at: Self.now + 10) == [])
        // Whose a reading was can be learned later.
        #expect(try await questions("15 20:00", at: Self.now + 605) == ["acme", "globex"])
    }

    /// While agents work a limit is read every few seconds, and a week of its readings is 160 kB
    /// and more: each reading had all of them asked for again, ten times a minute (2026-12-24).
    @Test func aLimitReadAgainWithinAStretchGoesOnWithTheReadingsThatAreKept() async throws {
        let lines = PaceLines()
        func read(_ used: Double, at readAt: String, resets: String = "15 21:00", now: Date)
        async throws -> (asked: Int, line: PaceChartView.Data?) {
            let window = Window.fiveHour.with { $0.used = used; $0.readAt = readAt; $0.resetsAt = resets }
            let all = #"{"generatedAt":"2026-10-15T20:00:00Z","accounts":[{"account":"acme","limits":\#(Self.limits([window]))}]}"#
            let asked = try await Asked({ request in
                if request.path == "/v1/accounts" { return request.answer(body: Say.accounts(["Acme"])) }
                request.answer(body: request.path == "/v1/limits" ? all : Self.readings([
                    Self.reading("five_hour", "15 19:00", 20, resets: "15 21:00"),
                    Self.reading("five_hour", "15 19:50", 35, resets: "15 21:00"),
                ]))
            }) { try await PaceCard($0, scope: nil, lines: lines, now: now) }
            return (asked.questions.filter { $0.hasPrefix("/v1/limits/readings") }.count,
                    asked.value.accounts[0].limits[0].line(at: now))
        }
        let first = try await read(37, at: "15 19:55", now: Self.now)
        #expect(first.asked == 1)
        #expect(first.line?.points.map(\.value) == [20, 35, 37, 37])

        // Half a minute later it says more: no question, and the line ends in that. It goes on
        // from there at the next whole minute, which is what a point of five hours is wide.
        let again = try await read(38, at: "15 20:00", now: Self.now + 30)
        #expect(again.asked == 0)
        #expect(again.line?.points.map(\.value) == [20, 35, 38])
        #expect(again.line?.points.map(\.time) == [Say.at("15 19:00"), Say.at("15 19:50"), Say.at("15 20:00")])
        // The same once more is the same.
        #expect(try await read(38, at: "15 20:00", now: Self.now + 35).asked == 0)

        // Of five hours one reading in 45 seconds is drawn: after that there can be one more.
        #expect(try await read(39, at: "15 20:01", now: Self.now + 60).asked == 1)
        // It says less: it was reset, and where it fell from is a reading.
        #expect(try await read(2, at: "15 20:01", now: Self.now + 70).asked == 1)
        // The next window.
        #expect(try await read(2, at: "15 20:01", resets: "16 02:00", now: Self.now + 80).asked == 1)
        #expect(try await read(2, at: "15 20:01", resets: "16 02:00", now: Self.now + 90).asked == 0)
    }

    @Test func aLineGoesOnOnlyInItsWindowAndUpwards() {
        func week(_ used: Double?, read: String? = "15 19:55", resets: Date? = Say.at("19 15:00"), key: String = "seven_day")
        -> MenuBarWindowItem {
            MenuBarWindowItem(key: key, displayName: "7-day", usedPercentage: used, sampledAt: read.map(Say.at),
                              resetsAt: resets, duration: 7 * 86_400, group: "", isScoped: false)
        }
        func goOn(_ before: MenuBarWindowItem, _ now: MenuBarWindowItem) -> Bool {
            PaceLines.goOn([before], [now], duration: 7 * 86_400)
        }
        #expect(goOn(week(40), week(40, read: "15 20:00")))
        #expect(goOn(week(40), week(41, read: "15 20:00")))
        // The server writes the reset anew with each answer, some seconds apart.
        #expect(goOn(week(40), week(41, read: "15 20:00", resets: Say.at("19 15:00") - 2)))
        #expect(!goOn(week(40), week(39, read: "15 20:00")))
        #expect(!goOn(week(40), week(1, read: "15 20:00", resets: Say.at("26 15:00"))))
        // A reading that is older than the one before is of something else.
        #expect(!goOn(week(40, read: "15 20:00"), week(41)))
        #expect(!goOn(week(40), week(41, read: "15 20:00", key: "weekly_scoped|Fable|")))
        // One that was never read has no line: once it is, that is asked for.
        #expect(goOn(week(nil, read: nil), week(nil, read: nil)))
        #expect(!goOn(week(nil, read: nil), week(3, read: "15 20:00")))
        #expect(!PaceLines.goOn([week(40)], [week(40), week(1, key: "weekly_scoped|Fable|")], duration: 7 * 86_400))
        // A week is drawn a reading in 24 minutes, five hours one in 45 seconds.
        #expect(PaceLines.stretch(of: 7 * 86_400) == 1440)
        #expect(PaceLines.stretch(of: 5 * 3600) == 45)
    }

    /// A session that is drawn again says what it knew, and not when that was.
    @Test func anUndatedReadingCountsOnlyWhenItSaysMore() async throws {
        let undated = #","undated":true"#
        let card = try await card([("Acme", [.week])], readings: [
            Self.reading("seven_day", "15 19:30", 30, resets: "19 15:00"),
            Self.reading("seven_day", "15 19:40", 12, resets: "19 15:00", more: undated),
            Self.reading("seven_day", "15 19:50", 40, resets: "19 15:00", more: undated),
        ]).value
        #expect(card.accounts[0].limits[0].line(at: Self.now)?.points.map(\.value).prefix(2) == [30, 40])
    }

    @Test func aLimitThatPassedItsResetIsAskedForNoLineAndWaits() async throws {
        let over = Window.fiveHour.with { $0.resetsAt = "15 19:50"; $0.readAt = "15 19:00" }
        let asked = try await card([("Acme", [over])])
        #expect(!asked.questions.contains { $0.hasPrefix("/v1/limits/readings") })
        let limit = asked.value.accounts[0].limits[0]
        #expect(limit.cycle(at: Self.now)?.isAwaiting == true)
        #expect(limit.line(at: Self.now) == nil)
    }

    /// While the card is open, too, nothing tells that a limit passed its reset.
    @Test func aLineEndsWithItsCycle() async throws {
        let card = try await card([("Acme", [.fiveHour])], readings: [
            Self.reading("five_hour", "15 19:30", 30, resets: "15 21:00"),
            Self.reading("five_hour", "15 19:55", 37, resets: "15 21:00"),
        ]).value
        let limit = card.accounts[0].limits[0]
        #expect(limit.line(at: Say.at("15 20:59")) != nil)
        #expect(limit.line(at: Say.at("15 21:01")) == nil)
    }

    @Test func aLimitOfWhichNothingIsUsedHasNoCycle() async throws {
        let idle = Window.fiveHour.with { $0.used = 0; $0.resetsAt = nil }
        let limit = try await card([("Acme", [idle])]).value.accounts[0].limits[0]
        #expect(limit.used == 0)
        #expect(limit.cycle(at: Self.now) == nil)
        #expect(limit.line(at: Self.now) == nil)
    }

    // MARK: - Beside the number

    @Test func itSaysHowFastItFillsWhileItDoes() async throws {
        func burn(_ perHour: Double, at now: Date = Self.now) async throws -> String? {
            let window = Window.fiveHour.with { $0.more = #","recentBurnPercentPerHour":\#(perHour)"# }
            return try await card([("Acme", [window])]).value.accounts[0].limits[0].burn(at: now)
        }
        #expect(try await burn(16.2) == "+16%/hr")
        #expect(try await burn(1.26) == "+1.3%/hr")
        #expect(try await burn(0.04) == nil)
        #expect(try await burn(16, at: Say.at("15 20:26")) == nil)
        #expect(try await burn(16, at: Say.at("15 21:01")) == nil)
    }

    @Test func itSaysThatNothingIsLeftWhileThatIsSo() async throws {
        func isFull(_ used: Double, at now: Date = Self.now) async throws -> Bool {
            let window = Window.fiveHour.with { $0.used = used }
            return try await card([("Acme", [window])]).value.accounts[0].limits[0].isFull(at: now)
        }
        #expect(try await isFull(100))
        #expect(try await !isFull(99.9))
        // It starts anew, and nobody read it since.
        #expect(try await !isFull(100, at: Say.at("15 21:01")))
        // One that is not read any more can have been used up or reset since.
        let old = Window.week.with { $0.readAt = "15 19:30"; $0.used = 100 }
        let both = try await card([("Acme", [.week]), ("Globex", [old])]).value
        #expect(both.accounts.map { $0.limits[0].isFull(at: Self.now) } == [false, false])
    }

    @Test func aLimitOfSomeModelsSaysThatItBindsAndWhatTheServerCallsIt() async throws {
        func fable(_ severity: String, used: Double) async throws -> PaceCard.Limit {
            let window = Window.fable.with {
                $0.used = used
                $0.more = #","isActive":true,"severity":"\#(severity)""#
            }
            return try #require(try await card([("Acme", [.week, window])]).value.accounts[0].limits.last)
        }
        let calm = try await fable("normal", used: 40)
        #expect(calm.isActive)
        #expect(calm.severity == nil)
        let warned = try await fable("warning", used: 40)
        #expect(warned.severity?.word == "warning")
        #expect(warned.severity?.band == .orange)
        #expect(try await fable("Warning", used: 95).severity?.band == .red)
        #expect(try await fable("critical", used: 40).severity?.band == .red)
        // The two of every plan have no such mark.
        let week = Window.week.with { $0.more = #","isActive":true,"severity":"critical""# }
        let limit = try await card([("Acme", [week])]).value.accounts[0].limits[0]
        #expect(!limit.isActive && limit.severity == nil)
    }

    // MARK: - Reset early

    private static func fell(_ at: String) -> String { #","resetEarlyAt":"\#(Say.iso(at))""# }

    /// A weekly reset takes the week and a model's week down together: each chart has its ring at
    /// the top of its fall, and one says it in words, the one that fell furthest.
    @Test func aResetEarlyIsRingedOnEachChartAndSaidOnce() async throws {
        let week = Window.week.with { $0.more = Self.fell("15 12:30") }
        let fable = Window.fable.with { $0.more = Self.fell("15 12:40") }
        let card = try await card([("Acme", [.fiveHour, week, fable])], readings: [
            Self.reading("seven_day", "15 10:00", 70, resets: "19 15:00"),
            Self.reading("seven_day", "15 12:00", 85, resets: "19 15:00"),
            Self.reading("seven_day", "15 12:30", 1, resets: "19 15:00"),
            Self.reading("seven_day", "15 19:55", 40, resets: "19 15:00"),
            Self.reading("weekly_scoped|Fable|", "15 12:00", 60, resets: "19 15:00"),
            Self.reading("weekly_scoped|Fable|", "15 12:40", 0, resets: "19 15:00"),
            Self.reading("weekly_scoped|Fable|", "15 19:55", 40, resets: "19 15:00"),
        ]).value
        let limits = card.accounts[0].limits
        #expect(limits.map { $0.resetEarly(at: Self.now) } == [nil, Say.at("15 12:30"), nil])
        let rings = limits.map { $0.chart(at: Self.now)?.earlyResets.map { [$0.time.timeIntervalSince1970, $0.value] } }
        #expect(rings == [[], [[Say.at("15 12:00").timeIntervalSince1970, 85]], [[Say.at("15 12:00").timeIntervalSince1970, 60]]])
        // The picture to share is drawn without them, as 0.9's was.
        #expect(limits.allSatisfy { $0.line(at: Self.now)?.earlyResets.isEmpty != false })
        // Until the reset it named.
        #expect(limits[1].resetEarly(at: Say.at("19 14:59")) == Say.at("15 12:30"))
        #expect(limits[1].resetEarly(at: Say.at("19 15:01")) == nil)
    }

    /// Two resets of one week, a day apart, are two.
    @Test func resetsMoreThanAnHourApartAreEachSaid() async throws {
        let week = Window.week.with { $0.more = Self.fell("14 09:00") }
        let fable = Window.fable.with { $0.more = Self.fell("15 12:00") }
        let limits = try await card([("Acme", [week, fable])]).value.accounts[0].limits
        #expect(limits.map { $0.resetEarly(at: Self.now) } == [Say.at("14 09:00"), Say.at("15 12:00")])
        // Without readings before it, there is nothing to ring, and the words stay.
        #expect(limits.allSatisfy { $0.chart(at: Self.now)?.earlyResets.isEmpty != false })
    }

    /// Of two that fell as far, the one further left says it.
    @Test func ofTwoThatFellAsFarTheEarlierColumnSaysIt() {
        let limits = PaceCard.sayingEachResetOnce([
            Self.limit(fell: "15 12:30", from: 60), Self.limit(fell: "15 12:10", from: 60),
        ])
        #expect(limits.map(\.resetEarlyAt) == [Say.at("15 12:30"), nil])
    }

    private static func limit(fell: String, from height: Double) -> PaceCard.Limit {
        let at = Say.at(fell)
        return PaceCard.Limit(
            id: fell, account: nil, window: "seven_day", name: fell, duration: 7 * 86_400, isScoped: false, used: 10, readAt: now,
            resetsAt: Say.at("19 15:00"), isActive: false, severity: nil, whyStale: nil, resetEarlyAt: at,
            burnPerHour: nil, line: nil, earlyReset: .init(time: at - 600, value: height))
    }

    @Test func anOlderEngineSaysNoResetEarly() async throws {
        let limits = try await card([("Acme", [.fiveHour, .week])], readings: [
            Self.reading("seven_day", "15 12:00", 85, resets: "19 15:00"),
            Self.reading("seven_day", "15 12:30", 1, resets: "19 15:00"),
        ]).value.accounts[0].limits
        #expect(limits.allSatisfy { $0.resetEarly(at: Self.now) == nil })
        #expect(limits.allSatisfy { $0.chart(at: Self.now)?.earlyResets.isEmpty != false })
    }

    // MARK: - Which other programs use an account

    @Test func anAccountSaysWhichOtherProgramsUsedIt() async throws {
        let desktop = #"{"app":"claude-desktop","lastAt":"2026-10-15T19:50:00Z"}"#
        let code = #"{"app":"claude-code","lastAt":"2026-10-15T19:59:00Z"}"#
        let card = try await card([("Acme", [.week]), ("Globex", [.week]), ("Initech", [.week])], more: [
            "Acme": #","clients":[\#(code),\#(desktop)]"#,
            "Globex": #","clients":[\#(desktop),{"app":"some-new-app"}]"#,
        ]).value
        let chips = card.accounts.map { $0.clients.chips(at: Self.now).map(\.label) }
        // Claude Code is the login that is signed in, or a session, which say it their own way.
        #expect(chips == [["Desktop"], ["Desktop", "Some New App"], []])
        #expect(card.accounts[0].clients.chips(at: Self.now).first?.help
            == "Desktop ran a session on this account in the last 30 minutes.")
        // Half an hour after it was used, also where nothing was asked since. A program the engine
        // did not say the time of stays as long as it says it.
        #expect(card.accounts.map { $0.clients.labels(at: Say.at("15 20:20")) } == [[], ["Some New App"], []])
    }

    // MARK: - One that is not read any more

    @Test func anAccountThatIsReadNoMoreWhileOthersAreIsStale() async throws {
        let old = Window.week.with { $0.readAt = "15 19:30" }
        let card = try await card([("Acme", [.week]), ("Globex", [old])], trouble: "refused").value
        #expect(card.accounts.map { $0.limits[0].isStale } == [false, true])
        #expect(card.accounts[1].limits[0].whyStale == "Anthropic is refusing to share this account's usage.")
        // A quiet account is read every ten minutes, and that is nothing to point out.
        let quiet = Window.week.with { $0.readAt = "15 19:44" }
        #expect(try await self.card([("Acme", [.week]), ("Globex", [quiet])]).value.accounts[1].limits[0].isStale == false)
        // One alone can only be as old as it is.
        #expect(try await self.card([("Globex", [old])]).value.accounts[0].limits[0].isStale == false)
    }

    @Test func aLoginThatEndedWhileNobodyUsedItIsAPause() async throws {
        func isPaused(lastUsed: String, why: String = "login-ended", now: String = "15 20:10") async throws -> Bool {
            let card = try await card([("Acme", [.week])], trouble: why, lastUsed: lastUsed).value
            return card.accounts[0].isPaused(at: Say.at(now))
        }
        #expect(try await isPaused(lastUsed: "15 19:00"))
        // Its next request renews the login.
        #expect(try await !isPaused(lastUsed: "15 19:58"))
        #expect(try await !isPaused(lastUsed: "15 19:00", why: "refused"))
        #expect(try await !isPaused(lastUsed: "15 19:00", now: "15 20:00"))
    }

    // MARK: - How earlier windows ended

    @Test func aLimitSaysHowOftenItWasNearlyOrFullyUsed() async throws {
        func cycles(_ account: String, _ window: String, _ finished: Int, _ over90: Int, _ full: Int) -> String {
            """
            {"account":"\(account)","window":"\(window)","finished":\(finished),"over90":\(over90),"full":\(full)}
            """
        }
        let said = [
            cycles("acme", "five_hour", 73, 3, 1), cycles("acme", "seven_day", 12, 0, 0),
            cycles("globex", "weekly_scoped|Fable|", 32, 22, 0), cycles("globex", "seven_day", 4, 4, 4),
        ].joined(separator: ",")
        let asked = try await Asked({
            $0.answer(body: #"{"schemaVersion":1,"generatedAt":"2026-10-15T20:00:00Z","cycles":[\#(said)]}"#)
        }) { try await PastCycles($0, account: "acme") }
        #expect(asked.questions == ["/v1/limits/cycles?account=acme"])
        // As the ids of the columns, and nothing of four, which are too few to say it of.
        #expect(asked.value.byLimit == [
            "acme|five_hour": "topped 90% in 3 of 73 cycles · hit the limit 1×",
            "acme|seven_day": "never topped 90% in 12 cycles · never hit the limit",
            "globex|weekly_scoped|Fable|": "topped 90% in 22 of 32 cycles · never hit the limit",
        ])
    }

    /// The card asks for it apart, so this is the line alone that stays empty.
    @Test func anOlderEngineDoesNotKnowIt() async throws {
        await #expect(throws: PacerClientError.notFound) {
            try await Asked({ $0.answer("404 Not Found", body: "No such route") }) { try await PastCycles($0, account: nil) }
        }
    }

    // MARK: - What each account was used for

    @Test func anAccountHasItsTurnsAndItsDays() async throws {
        func row(_ account: String, _ first: String, _ last: String) -> String {
            let days = #""firstAt":"\#(Say.iso(first))","lastAt":"\#(Say.iso(last))""#
            return Say.row(#""account":"\#(account)",\#(days)"#, requests: 12_431)
        }
        let both = Say.usage([row("acme", "03 10:00", "15 10:00"), row("globex", "15 10:00", "15 11:00")])
        let asked = try await Asked({ $0.answer(body: both) }) { try await AccountsUsed($0, calendar: Say.calendar) }
        #expect(asked.questions == ["/v1/usage?grain=all&by=account"])
        let turns = 12_431.formatted()
        #expect(asked.value.byId["acme"]?.hasPrefix("\(turns) turns · ") == true)
        #expect(asked.value.byId["acme"]?.contains(" – ") == true)
        #expect(asked.value.byId["globex"]?.contains(" – ") == false)
    }

    // MARK: - The chip beside the title

    private func source(_ names: [String], _ said: String, account: String? = nil) async throws -> LimitSource? {
        try await Asked({ request in
            request.answer(body: request.path == "/v1/accounts" ? Say.accounts(names) : Self.snapshot(source: said))
        }) { try await LimitSource.read($0, account: account) }.value
    }

    private static let oauth = #""source":"oauth","lastSampleAt":"2026-10-15T19:55:00Z""#

    @Test func theChipSaysWhoseTheLimitsAreWhereThatIsAQuestion() async throws {
        #expect(try await source(["Acme"], Self.oauth)?.text == "via oauth")
        #expect(try await source(["Acme", "Globex"], Self.oauth)?.text == "Acme · via oauth")
        #expect(try await source(["Acme", "Globex"], Self.oauth, account: "globex")?.text == "Globex · via oauth")
        #expect(try await source(["Acme"], "") == nil)
    }

    @Test func itWarnsOnceTheReadingIsOldAndSomethingIsInTheWay() async throws {
        let refused = try #require(await source(["Acme"], Self.oauth + #","trouble":{"why":"refused"}"#))
        #expect(refused.warning(at: Self.now) == nil)
        let warning = try #require(refused.warning(at: Say.at("15 20:15")))
        #expect(warning.hasPrefix("No fresh data since "))
        #expect(warning.hasSuffix("Anthropic is refusing to share this account's usage."))
        // A quiet computer is no trouble, and neither is what somebody wanted.
        let off = try #require(await source(["Acme"], Self.oauth + #","trouble":{"why":"off"}"#))
        #expect(off.warning(at: Say.at("15 22:00")) == nil)
        #expect(try await source(["Acme"], Self.oauth)?.warning(at: Say.at("15 22:00")) == nil)
        // A newer daemon's word.
        let new = try #require(await source(["Acme"], Self.oauth + #","trouble":{"why":"solar-flare"}"#))
        #expect(new.warning(at: Say.at("15 22:00"))?.hasSuffix("Recent polls failed.") == true)
    }

    // MARK: - What a column is compared by

    /// A column equal to the one before is not drawn again (`PaceColumn`, `.equatable()`), so one
    /// whose estimate moved, or ends at another time, has to be another: nothing else tells the
    /// card to draw it, and it would go on showing the number of the reading before.
    @Test func aColumnIsAnotherWithAnotherEstimate() async throws {
        func live(_ percent: Double, until: String = "15 20:10", high: Double = 43, asOf: String = "15 20:00") -> String {
            """
            ,"livePercentage":\(percent),"liveIsEstimate":true,"liveUntil":"\(Say.iso(until))",
            "liveAsOf":"\(Say.iso(asOf))","liveLowPercent":40,"liveHighPercent":\(high)
            """
        }
        func limit(_ live: String) async throws -> PaceCard.Limit {
            let card = try await card([("Acme", [Window.week.with { $0.more = live }])]).value
            return try #require(card.accounts.first?.limits.first)
        }
        func column(_ limit: PaceCard.Limit, past: String? = nil, opens: Bool = false) -> PaceCard.Column {
            PaceCard.Column(limit: limit, owner: nil, past: past, opensForecast: opens)
        }
        let read = try await limit(live(40.6))
        let one = column(read)
        #expect(read.readout(at: Self.now)?.isEstimate == true)
        #expect(read.estimateEnds(at: Self.now) == Say.at("15 20:10"))
        #expect(one == column(try await limit(live(40.6))))

        // Only the estimate, the reading being the one it was.
        let moved = try await limit(live(40.7))
        #expect(moved.used == read.used && moved.readAt == read.readAt)
        #expect(one != column(moved))
        // Only when it ends: the column goes back to the reading then, of itself.
        #expect(one != column(try await limit(live(40.6, until: "15 20:11"))))
        // Only what the hover of the number says.
        #expect(one != column(try await limit(live(40.6, high: 44))))
        // How far what was spent is in it moves back and forth by seconds, and one thing is asked
        // of it: whether it is past the window's reset, where an estimate is the next window's.
        #expect(one == column(try await limit(live(40.6, asOf: "15 19:59"))))
        #expect(one != column(try await limit(live(40.6, asOf: "19 15:01"))))
        // No estimate any more.
        #expect(one != column(try await limit("")))

        // And the rest of what it draws.
        #expect(one != column(read, past: "hit the limit 1×"))
        #expect(one != column(read, opens: true))
        let two = try await card([("Acme", [.week]), ("Globex", [.week])]).value
        let acme = two.accounts[0]
        let named = PaceCard.Column(limit: acme.limits[0], owner: acme, past: nil, opensForecast: false)
        #expect(named != column(acme.limits[0]))
        #expect(named.owner == "Acme" && named.ownerIsSignedIn)
        // The other limits of its account are not drawn in it.
        var more = acme
        more.limits.append(read)
        #expect(named == PaceCard.Column(limit: acme.limits[0], owner: more, past: nil, opensForecast: false))
    }

    /// The chart under the number is compared by itself (`PaceChartView`, `.equatable()`), by its
    /// line and where that goes on to. The estimate between two readings is in neither, so a
    /// number that moves builds the column again and leaves the chart as it was. A new reading, a
    /// minute more and another forecast are another chart.
    @Test @MainActor func theChartIsAnotherOnlyWhenWhatItDrawsIs() async throws {
        func live(_ percent: Double) -> String {
            """
            ,"livePercentage":\(percent),"liveIsEstimate":true,"liveUntil":"\(Say.iso("15 20:10"))",
            "liveAsOf":"\(Say.iso("15 20:00"))","liveLowPercent":40,"liveHighPercent":43
            """
        }
        let readings = [
            Self.reading("seven_day", "15 10:00", 20, resets: "19 15:00"),
            Self.reading("seven_day", "15 19:55", 40, resets: "19 15:00"),
        ]
        func limit(_ window: Window, forecasts: [String] = []) async throws -> PaceCard.Limit {
            let card = try await card([("Acme", [window])], readings: readings, forecasts: forecasts).value
            return try #require(card.accounts.first?.limits.first)
        }
        func chart(_ limit: PaceCard.Limit, at now: Date = Self.now) throws -> PaceChartView {
            PaceChartView(data: try #require(limit.chart(at: now)), style: .detailed)
        }
        func column(_ limit: PaceCard.Limit) -> PaceCard.Column {
            PaceCard.Column(limit: limit, owner: nil, past: nil, opensForecast: false)
        }
        let read = try await limit(Window.week.with { $0.more = live(40.6) })
        let one = try chart(read)
        #expect(one.data.points.count > 1)

        // Only the estimate: another column, the same chart.
        let moved = try await limit(Window.week.with { $0.more = live(40.7) })
        #expect(column(read) != column(moved))
        #expect(try one == chart(moved))
        // None any more, or none yet.
        let plain = try await limit(.week)
        #expect(column(read) != column(plain))
        #expect(try one == chart(plain))

        // A new reading with more in it: the line ends in it.
        #expect(try one != chart(try await limit(Window.week.with { $0.used = 41; $0.readAt = "15 19:58" })))
        // One with the same number, and a minute more: the same chart. A week's line ends at
        // whole steps of 24 minutes, less than a point of it, and at the next one it is another.
        #expect(try one == chart(try await limit(Window.week.with { $0.readAt = "15 19:58" })))
        #expect(try one == chart(read, at: Self.now.addingTimeInterval(60)))
        #expect(try one != chart(read, at: Self.now.addingTimeInterval(24 * 60)))
        // Five hours are 300 minutes, and their line reaches up to each.
        let session = try await limit(.fiveHour)
        #expect(try chart(session) == chart(session, at: Self.now.addingTimeInterval(59)))
        #expect(try chart(session) != chart(session, at: Self.now.addingTimeInterval(60)))
        // Where it will likely be at the reset is drawn on, so another forecast is another chart.
        let ahead = Self.forecast("acme", "seven_day", resets: "19 15:00", #""atResetPercent":67.2,"rule":"average-pace""#)
        let further = Self.forecast("acme", "seven_day", resets: "19 15:00", #""atResetPercent":71,"rule":"average-pace""#)
        let withForecast = try chart(try await limit(.week, forecasts: [ahead]))
        #expect(one != withForecast)
        #expect(try withForecast != chart(try await limit(.week, forecasts: [further])))
        // And how it is drawn.
        #expect(one != PaceChartView(data: one.data, style: .compact))
    }

    // MARK: - Where it will be at the reset

    /// Of its own cycle, though the reset is said some seconds differently; of another cycle, and
    /// of another account, not.
    @Test func eachLimitHasTheForecastOfItsOwnCycle() async throws {
        let card = try await card([("Acme", [.fiveHour, .week]), ("Globex", [.week])], forecasts: [
            Self.forecast("acme", "seven_day", resets: "19 14:59", #""atResetPercent":67.2,"lowPercent":58,"highPercent":81.5,"rule":"past-recent-pace""#),
            // The cycle before.
            Self.forecast("acme", "five_hour", resets: "15 16:00", #""atResetPercent":90,"rule":"average-pace""#),
            Self.forecast("globex", "seven_day", resets: "19 15:00", #""why":"building""#),
        ]).value
        let acme = card.accounts[0].limits
        let week = try #require(acme[1].atReset(at: Self.now))
        #expect(acme[0].atReset(at: Self.now) == nil)
        #expect(week.chip(at: Self.now, used: 40) == PaceCard.AtReset.Chip(text: "≈67% at reset", band: .yellow))
        #expect(week.chip(at: Self.now, used: 67.4) == PaceCard.AtReset.Chip(text: "holds until reset", band: nil))
        #expect(week.help.hasPrefix("Likely 58%–82% at reset"))
        #expect(week.how == "By how your earlier windows went on from moments like this one." && !week.mayHit)
        #expect(PaceCard.AtReset.how("stays").hasPrefix("Little more"))
        // 40% now, and not a number more by the reset: nothing new to write, though the line goes on.
        #expect(week.isNews(beside: 40) && !week.isNews(beside: 67.4))
        #expect(card.accounts[1].limits[0].atReset(at: Self.now) == nil)
        // The chart goes on to it.
        #expect(acme[1].chart(at: Self.now)?.projection?.value == 67.2)
        #expect(acme[1].chart(at: Self.now)?.projection?.time == Say.at("19 15:00"))
    }

    /// A full limit at the reset is a warning, and one is given only where the daemon backs it.
    @Test func aLimitIsFullAtItsResetOnlyWhereThatIsBacked() async throws {
        func said(_ more: String) async throws -> PaceCard.AtReset? {
            let card = try await card([("Acme", [.fiveHour])],
                                      forecasts: [Self.forecast("acme", "five_hour", resets: "15 21:00", more)])
            return card.value.accounts[0].limits[0].atReset(at: Self.now)
        }
        #expect(try await said(#""atResetPercent":100"#) == nil)
        let backed = try #require(try await said(#""atResetPercent":100,"mayHit":true,"mayHitInSeconds":2700"#))
        #expect(backed.chip(at: Self.now, used: 70) == PaceCard.AtReset.Chip(text: "may hit limit in 45 min", band: .red))
        let weekly = try #require(try await said(#""atResetPercent":100,"mayHit":true"#))
        #expect(weekly.chip(at: Self.now, used: 70) == PaceCard.AtReset.Chip(text: "may hit limit", band: .red))
    }

    /// Of a limit that is not read any more, nothing is said ahead, as of one that is full now.
    @Test func noForecastOfALimitNotReadOrFull() async throws {
        let old = Window.week.with { $0.readAt = "15 12:00" }
        let full = Window.fiveHour.with { $0.used = 100 }
        let card = try await card([("Acme", [full, .week]), ("Globex", [old])], forecasts: [
            Self.forecast("acme", "five_hour", resets: "15 21:00", #""atResetPercent":100,"mayHit":true"#),
            Self.forecast("acme", "seven_day", resets: "19 15:00", #""atResetPercent":50"#),
            Self.forecast("globex", "seven_day", resets: "19 15:00", #""atResetPercent":50"#),
        ]).value
        #expect(card.accounts.flatMap(\.limits).map { $0.atReset(at: Self.now) != nil } == [false, true, false])
    }

    /// A daemon from before the route: the card is as it was.
    @Test func withoutTheRouteTheCardHasNoForecast() async throws {
        let card = try await Asked({ request in
            if request.path == "/v1/accounts" { return request.answer(body: Say.accounts(["Acme"])) }
            if request.path == "/v1/limits/forecast" { return request.answer("404 Not Found", body: "{}") }
            let all = #"{"generatedAt":"2026-10-15T20:00:00Z","accounts":[{"account":"acme","limits":\#(Self.limits([.week]))}]}"#
            return request.answer(body: request.path == "/v1/limits" ? all : Self.readings([]))
        }) { try await PaceCard($0, scope: nil, now: Self.now) }.value
        #expect(card.accounts[0].limits[0].atReset(at: Self.now) == nil)
        #expect(card.accounts[0].limits[0].used == 40)
    }
}
