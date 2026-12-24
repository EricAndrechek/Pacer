import Foundation
import PacerClient
import PacerCore
@testable import PacerFeed
import PacerTestSandbox
import PacerUI
import Testing

/// What the menu bar makes of the daemon's answers: of the recorded ones that the Rust tests check
/// too, and of small ones for what those do not have.
@Suite struct MenuBarNumbersTests {
    private static let api = URL(filePath: #filePath)
        .appending(path: "../../../../core/testdata/api").standardizedFileURL
    private static let first = "aaaaaaaa-1111-4111-8111-0000000000a1"

    private static func recorded(_ name: String) -> String {
        try! String(contentsOf: api.appending(path: name), encoding: .utf8)
    }

    private func asking<Value>(_ answer: @escaping @Sendable (FakeDaemon.Request) -> Void,
                               _ ask: (PacerClient) async throws -> Value) async throws -> (Value, [String]) {
        let daemon = FakeDaemon(answer)
        defer { daemon.stop() }
        return (try await ask(PacerClient(socket: daemon.socket)), daemon.questions)
    }

    private static func snapshot(_ windows: String) -> String {
        """
        {"generatedAt":"2026-10-15T20:00:00Z","cost":{"todayUSD":0,"weekUSD":0,"monthUSD":0,"allTimeUSD":0},
        "tokens":{"todayInput":0,"todayOutput":0,"todayCacheRead":0,"todayTotal":0},"dataSource":{},
        "limits":{\(windows)}}
        """
    }

    private static func window(_ identity: String, _ label: String, _ group: String, _ used: Double,
                               isActive: Bool? = nil) -> String {
        """
        {"identity":"\(identity)","label":"\(label)","group":"\(group)","usedPercent":\(used),
        "sampledAt":"2026-10-15T19:58:00Z"\(isActive.map { #","isActive":\#($0)"# } ?? "")}
        """
    }

    // MARK: - Limits

    @Test func theLimitsOfTheAccountThatIsLoggedIn() async throws {
        let (limits, questions) = try await asking({ $0.answer(body: Self.recorded("snapshot.json")) }) {
            try await ShownLimits($0, .init(account: nil, pinned: []))
        }
        #expect(questions == ["/v1/snapshot"])
        #expect(limits.windows.prefix(2).map(\.displayName) == ["5-hour", "7-day"])
        #expect(limits.windows.first?.usedPercentage == 37)
        #expect(limits.windows.first?.duration == MenuBarWindows.fiveHourDuration)
        #expect(limits.pinned.isEmpty)
    }

    @Test func anAccountWithAChipHasItsNameAndItsLimits() async throws {
        let (limits, questions) = try await asking({ request in
            let isList = request.path == "/v1/accounts"
            request.answer(body: Self.recorded(isList ? "accounts.json" : "snapshot.json"))
        }) { try await ShownLimits($0, .init(account: nil, pinned: [Self.first])) }
        #expect(questions == ["/v1/snapshot", "/v1/accounts", "/v1/snapshot?account=\(Self.first)"])
        #expect(limits.pinned[Self.first]?.name == "Account 00a1")
        #expect(limits.pinned[Self.first]?.windows.count == limits.windows.count)
    }

    /// Settings lists the limits to pick from with their whole percent. A reading that moves none
    /// of them is the same list, so the card is left alone: it was drawn with each one before.
    @Test func whatSettingsOffersIsTheSameUntilAWholePercentMoves() async throws {
        func choices(_ used: Double, readAt minute: Int) async throws -> MenuBarChoices {
            let week = #"""
                {"identity":"seven_day","label":"Week","group":"weekly","usedPercent":\#(used),
                "sampledAt":"2026-10-15T19:\#(minute):00Z","resetsAt":"2026-10-1\#(minute % 10)T00:00:00Z",
                "livePercentage":\#(used + 0.3),"liveIsEstimate":true,"liveUntil":"2026-10-15T20:\#(minute):00Z"}
                """#
            return try await asking({ request in
                request.answer(body: request.path == "/v1/accounts" ? Say.accounts(["Acme", "Globex"])
                    : Self.snapshot(#""sevenDay":\#(week)"#))
            }) { try await MenuBarChoices($0) }.0
        }
        let first = try await choices(41.2, readAt: 51)
        #expect(first.windows.map(\.key) == ["seven_day"])
        #expect(first.windows.first?.usedPercentage == 41)
        #expect(first.accounts.map(\.name) == ["Acme", "Globex"])
        #expect(try await choices(41.4, readAt: 58) == first)
        #expect(try await choices(41.6, readAt: 58) != first)
    }

    private func items(_ windows: String) async throws -> [MenuBarWindowItem] {
        try await asking({ $0.answer(body: Self.snapshot(windows)) }) { try await $0.snapshot().limits.items }.0
    }

    @Test func oneThatWasNeverReadHasBothWithoutANumber() async throws {
        let items = try await items("")
        #expect(items.map(\.key) == ["five_hour", "seven_day"])
        #expect(items.allSatisfy { $0.usedPercentage == nil })
    }

    /// The Ultra plan has no limit for a session, so there is none to say "—" of.
    @Test func aWeekWithoutASessionIsAPlanWithoutOne() async throws {
        let week = Self.window("seven_day", "7-day", "weekly", 12)
        #expect(try await items(#""sevenDay":\#(week)"#).map(\.key) == ["seven_day"])
    }

    @Test func thoseOfOneModelComeAfterTheWeek() async throws {
        let fable = Self.window("weekly_scoped|Fable|", "Fable", "weekly", 49)
        let week = Self.window("seven_day", "7-day", "weekly", 12)
        let five = Self.window("five_hour", "5-hour", "session", 3)
        let items = try await items(#""scoped":[\#(fable)],"sevenDay":\#(week),"fiveHour":\#(five)"#)
        #expect(items.map(\.displayName) == ["5-hour", "7-day", "Fable"])
        #expect(items.map(\.isScoped) == [false, false, true])
        // Told by a session, which knows only which model it asked.
        let told = Self.window("seven_day_overage_included|claude-fable-5|", "claude-fable-5", "weekly", 49)
        let byId = try await self.items(#""scoped":[\#(told)],"sevenDay":\#(week)"#)
        #expect(byId.last?.displayName == "Fable 5")
    }

    /// The dot beside the one of one model that binds now, as in 0.9: never beside the account's two,
    /// whatever the server says of those, and not where only a session told of it.
    @Test func ofThoseOfOneModelTheOneThatBindsIsMarked() async throws {
        let fable = Self.window("weekly_scoped|Fable|", "Fable", "weekly", 49, isActive: true)
        let opus = Self.window("weekly_scoped|Opus|", "Opus", "weekly", 20, isActive: false)
        let told = Self.window("seven_day_overage_included|claude-sonnet-5|", "claude-sonnet-5", "weekly", 9)
        let week = Self.window("seven_day", "7-day", "weekly", 12, isActive: true)
        let items = try await items(#""scoped":[\#(fable),\#(opus),\#(told)],"sevenDay":\#(week)"#)
        #expect(Dictionary(uniqueKeysWithValues: items.map { ($0.displayName, $0.isActive) })
            == ["7-day": false, "Fable": true, "Opus": false, "Sonnet 5": false])
    }

    // MARK: - The estimate between two readings

    private static func at(_ text: String) -> Date { (try? Date(text, strategy: .iso8601)) ?? .distantPast }

    /// As `core/docs/live-estimate.md` has the fields: each optional, `usedPercent` the reading.
    @Test func aWindowCarriesTheDaemonsEstimate() async throws {
        let five = #"""
        {"identity":"five_hour","label":"5-hour","group":"session","usedPercent":42,
        "sampledAt":"2026-10-15T19:57:00Z","resetsAt":"2026-10-15T22:00:00Z",
        "livePercentage":42.6,"liveIsEstimate":true,"liveWholePercentage":42,"liveAsOf":"2026-10-15T20:00:00Z",
        "liveAddedPoints":0.6,"liveBasis":"own","liveUntil":"2026-10-15T20:57:00Z","liveRule":"per-model",
        "liveLowPercent":42,"liveHighPercent":44}
        """#
        let week = Self.window("seven_day", "7-day", "weekly", 61)
        let snapshot = try await asking({ $0.answer(body: Self.snapshot(#""fiveHour":\#(five),"sevenDay":\#(week)"#)) }) {
            try await $0.snapshot()
        }.0
        let window = try #require(snapshot.limits.fiveHour)
        #expect(window.usedPercent == 42)
        #expect(window.livePercentage == 42.6)
        #expect(window.liveIsEstimate == true)
        #expect(window.liveWholePercentage == 42)
        #expect(window.liveAsOf == Self.at("2026-10-15T20:00:00Z"))
        #expect(window.liveAddedPoints == 0.6)
        #expect(window.liveBasis == "own")
        #expect(window.liveUntil == Self.at("2026-10-15T20:57:00Z"))
        #expect(window.liveRule == "per-model")
        #expect(window.liveLowPercent == 42 && window.liveHighPercent == 44)
        // And none of it where nothing was said.
        let other = try #require(snapshot.limits.sevenDay)
        #expect(other.livePercentage == nil && other.liveIsEstimate == nil && other.liveUntil == nil)

        let items = snapshot.limits.items
        #expect(items[0].usedPercentage == 42)
        // How far what was spent is in it says only whether that is past the reset, which it is not.
        #expect(items[0].live == LiveEstimate(
            percent: 42.6, isEstimate: true, until: Self.at("2026-10-15T20:57:00Z"), low: 42, high: 44))
        #expect(items[1].live == nil)
        let row = items[0].fuelRow(now: Self.at("2026-10-15T20:00:00Z"))
        #expect(row.filled == 42 && row.estimate == 42.6)
        #expect(row.readout?.likelyText == "likely 42–44%")
    }

    /// What the label, the title and the menu are made of. A limit that is read again with the
    /// same number is the same item: its moments are kept as far as they are drawn, and they were
    /// drawn again with every reading, 16 times a minute.
    @Test func aLimitReadAgainWithTheSameNumberIsTheSameItem() async throws {
        func items(readAt: String, until: String, asOf: String, live: Double = 42.6) async throws -> [MenuBarWindowItem] {
            try await self.items(#"""
            "fiveHour":{"identity":"five_hour","label":"5-hour","group":"session","usedPercent":42,
            "sampledAt":"2026-10-15T\#(readAt)Z","resetsAt":"2026-10-15T22:00:00Z",
            "livePercentage":\#(live),"liveIsEstimate":true,"liveAsOf":"2026-10-15T\#(asOf)Z",
            "liveUntil":"2026-10-15T\#(until)Z","liveLowPercent":42,"liveHighPercent":44}
            """#)
        }
        let one = try await items(readAt: "19:57:02", until: "20:57:02", asOf: "19:57:06")
        #expect(try await items(readAt: "19:57:07", until: "20:57:07", asOf: "19:57:03") == one)
        #expect(one[0].sampledAt == Self.at("2026-10-15T19:57:00Z"))
        #expect(one[0].live?.until == Self.at("2026-10-15T20:57:00Z"))
        // Another number, and another minute, are another.
        #expect(try await items(readAt: "19:57:07", until: "20:57:07", asOf: "19:57:03", live: 42.7) != one)
        #expect(try await items(readAt: "19:57:40", until: "20:57:40", asOf: "19:57:41") != one)

        // And every age in minutes that is drawn of it, at the whole minutes they are drawn at,
        // is the one of the moment itself: "3m ago" is 2.5 to 3.5 minutes of either. (In hours,
        // "1h ago" becomes "2h ago" half a minute sooner at most.)
        let tick = Self.at("2026-10-15T20:00:00Z")
        for seconds in stride(from: 1.0, to: 59 * 60, by: 7) {
            let moment = tick.addingTimeInterval(-seconds)
            guard seconds.truncatingRemainder(dividingBy: 60) != 30 else { continue }
            #expect(PacerReadAge.string(moment.toTheMinute, now: tick) == PacerReadAge.string(moment, now: tick),
                    "\(seconds) s before")
        }
        // Past the reset an estimate is the new window's only when it was made after it.
        func readout(asOf: String) async throws -> LiveReadout {
            let item = try await items(readAt: "21:59:50", until: "22:59:50", asOf: asOf, live: 43.1)[0]
            return LiveReadout(reading: 42, resetsAt: item.resetsAt, live: item.live, now: Self.at("2026-10-15T22:01:00Z"))
        }
        #expect(try await readout(asOf: "22:00:04").restarted)
        #expect(try await !readout(asOf: "21:59:58").isEstimate)
    }

    // MARK: - Today

    private static func usage(_ rows: [String]) -> String {
        #"{"generatedAt":"2026-10-15T20:00:00Z","rows":[\#(rows.joined(separator: ","))]}"#
    }

    private static func row(_ model: String, last: String, cost: String, unpriced: Int = 0) -> String {
        """
        {"model":"\(model)","requests":1,"sessions":1,"lastAt":"2026-10-15T\(last):00Z","input":1,"output":20,
        "cacheRead":300,"cacheCreation5m":4000,"cacheCreation1h":50000,"costUSD":\(cost),"unpriced":\(unpriced)}
        """
    }

    private static let noon = Date(timeIntervalSince1970: 1_792_065_600)

    @Test func todayIsTheSumOfItsModels() async throws {
        let body = Self.usage([
            Self.row("claude-opus-5-5", last: "09:00", cost: "1.25"),
            Self.row("claude-new-1", last: "11:00", cost: "null", unpriced: 1),
        ])
        let (today, questions) = try await asking({ $0.answer(body: body) }) {
            try await TodaysUse($0, .init(account: "b"), now: Self.noon)
        }
        // Today's cards ask the same, to the letter, so the two are one question to the engine.
        #expect(questions == ["/v1/usage?from=\(DayKey.of(Self.noon))&grain=hour&by=model&account=b"])
        #expect(today.costUSD == 1.25)
        #expect(today.tokens == 2 * 54_321)
        #expect(today.latestModel == "claude-new-1")
        #expect(today.unpricedModels == ["claude-new-1"])
    }

    @Test func inTheMorningTheModelIsYesterdays() async throws {
        let (today, questions) = try await asking({ request in
            let rows = request.number == 0 ? [] : [Self.row("claude-opus-5-5", last: "09:00", cost: "1.25")]
            request.answer(body: Self.usage(rows))
        }) { try await TodaysUse($0, .init(account: nil), now: Self.noon) }
        #expect(questions.count == 2)
        #expect(today.costUSD == 0)
        #expect(today.latestModel == "claude-opus-5-5")
    }

    // MARK: - The accounts in the menu

    private func blocks(
        _ accounts: String, scope: String? = nil, now: Date = Say.at("15 20:00")
    ) async throws -> ([MenuBlock], [String]) {
        let week = Self.window("seven_day", "7-day", "weekly", 12)
        let limits = #"{"generatedAt":"2026-10-15T20:00:00Z","accounts":[{"account":"c","limits":{"sevenDay":\#(week)}}]}"#
        return try await asking({ request in
            switch request.path {
            case "/v1/accounts": request.answer(body: accounts)
            case "/v1/limits": request.answer(body: limits)
            default: request.answer(body: Self.recorded("snapshot.json"))
            }
        }) { try await MenuBlock.read($0, .init(scope: scope, opening: 1), now: now) }
    }

    private static func accounts(
        _ parallelism: String, _ accounts: [(id: String, active: Bool, sessions: Int)], clients: [String: String] = [:]
    ) -> String {
        let listed = accounts.map {
            """
            {"id":"\($0.id)","label":"Login \($0.id)","displayName":"\($0.id)","isActive":\($0.active),
            "unattributed":false,"activeSessions":\($0.sessions)\(clients[$0.id].map { #","clients":[\#($0)]"# } ?? "")}
            """
        }
        return """
        {"generatedAt":"2026-10-15T20:00:00Z","activeAccountId":"a","parallelism":"\(parallelism)",
        "accounts":[\(listed.joined(separator: ","))]}
        """
    }

    @Test func somebodyWithOneAccountSeesNoName() async throws {
        let (blocks, _) = try await blocks(Self.accounts("single", [("a", true, 1)]))
        #expect(blocks.map(\.name) == [nil])
        #expect(blocks.map(\.signedIn) == [nil])
    }

    @Test func ofSeveralOnlyTheOneLoggedInIsShown() async throws {
        let (blocks, questions) = try await blocks(Self.accounts("sequential", [("a", true, 1), ("b", false, 0)]))
        #expect(blocks.map(\.name) == ["Login a"])
        #expect(blocks.map(\.signedIn) == [true])
        #expect(questions == ["/v1/accounts", "/v1/limits/forecast", "/v1/snapshot"])
    }

    @Test func orTheOneThatIsLookedAt() async throws {
        let (blocks, questions) = try await blocks(
            Self.accounts("sequential", [("a", true, 1), ("b", false, 0)]), scope: "b")
        #expect(blocks.map(\.name) == ["Login b"])
        #expect(blocks.map(\.signedIn) == [false])
        #expect(questions.last == "/v1/snapshot?account=b")
    }

    /// The daemon's order, and one question for the limits of all of them.
    @Test func whereSessionsHaveLoginsOfTheirOwnEveryAccountHasABlock() async throws {
        let (blocks, questions) = try await blocks(
            Self.accounts("concurrent", [("b", false, 0), ("a", true, 1), ("c", false, 2)]), scope: "b")
        #expect(blocks.map(\.id) == ["b", "a", "c"])
        #expect(blocks.map(\.name) == ["Login b", "Login a", "Login c"])
        #expect(blocks.map(\.signedIn) == [nil, true, nil])
        // One that was never read has its bars without a number, and Ultra has no session.
        #expect(blocks.map { $0.windows.map(\.usedPercentage) } == [[nil, nil], [nil, nil], [12]])
        #expect(questions == ["/v1/accounts", "/v1/limits/forecast", "/v1/limits"])
    }

    @Test func elseThoseThatAreWorkedOnAtOnce() async throws {
        let (blocks, _) = try await blocks(
            Self.accounts("sequential", [("a", true, 1), ("b", false, 0), ("c", false, 2)]))
        #expect(blocks.map(\.id) == ["a", "c"])
        #expect(blocks.map(\.signedIn) == [true, nil])
    }

    /// 0.9's green dot, for an account that only Claude Desktop uses too: its limits can stop
    /// somebody as well.
    @Test func anAccountThatClaudeDesktopUsesIsWorkedOn() async throws {
        let desktop = #"{"app":"claude-desktop","lastAt":"2026-10-15T19:50:00Z"}"#
        let code = #"{"app":"claude-code","lastAt":"2026-10-15T19:59:00Z"}"#
        let accounts = Self.accounts("sequential", [("a", true, 1), ("b", false, 0), ("c", false, 0)],
                                     clients: ["a": code, "b": desktop])
        let (blocks, _) = try await blocks(accounts)
        #expect(blocks.map(\.id) == ["a", "b"])
        #expect(blocks.map(\.clients) == [[], ["Desktop"]])
        #expect(blocks.map(\.inUse) == [["signed in"], ["Desktop"]])
        // Half an hour later it is one again.
        let (later, _) = try await self.blocks(accounts, now: Say.at("15 20:21"))
        #expect(later.map(\.id) == ["a"])
    }

    @Test func oneAccountNeedsNoNameWithLoginsOfTheirOwnEither() async throws {
        let (blocks, questions) = try await blocks(Self.accounts("concurrent", [("a", true, 1)]))
        #expect(blocks.map(\.name) == [nil])
        #expect(questions == ["/v1/accounts", "/v1/limits/forecast", "/v1/snapshot"])
    }

    // MARK: - What the caption says ahead

    private static let at = Date(timeIntervalSince1970: 1_792_065_600)

    private static func item(_ key: String, _ used: Double, resetsIn hours: Double, length: Double) -> MenuBarWindowItem {
        MenuBarWindowItem(
            key: key, displayName: key == "five_hour" ? "5-hour" : "7-day", usedPercentage: used, sampledAt: at,
            resetsAt: at.addingTimeInterval(hours * 3600), duration: length * 3600,
            group: key == "five_hour" ? "session" : "weekly", isScoped: false)
    }

    private static func said(_ item: MenuBarWindowItem, _ percent: Double, mayHit: Bool? = nil, in seconds: Double? = nil)
        -> PaceCard.AtReset? {
        PaceCard.AtReset(.init(account: "a", window: item.key, resetsAt: item.resetsAt, atResetPercent: percent,
                               mayHit: mayHit, mayHitInSeconds: seconds), now: at)
    }

    /// Of the limit whose reset the line says, and only of that one.
    @Test func theLineSaysWhereTheMostUsedOneWillBe() throws {
        let session = Self.item("five_hour", 70, resetsIn: 2, length: 5)
        let week = Self.item("seven_day", 40, resetsIn: 72, length: 168)
        let block = MenuBlock(id: "a", name: nil, signedIn: nil, clients: [], windows: [session, week],
                              forecasts: ["five_hour": try #require(Self.said(session, 85.4)),
                                          "seven_day": try #require(Self.said(week, 90))])
        #expect(MenuBarWindows.caption(block.windows, now: Self.at) == "5-hour resets in 2 hr")
        #expect(block.ahead(now: Self.at) == MenuBlock.Ahead(words: "≈85% by then", isWarning: false))
        let none = MenuBlock(id: "a", name: nil, signedIn: nil, clients: [], windows: [session, week],
                             forecasts: ["seven_day": try #require(Self.said(week, 90))])
        #expect(none.ahead(now: Self.at) == nil)
        // One that will be where it is now says nothing more: the bar has that number already.
        let still = MenuBlock(id: "a", name: nil, signedIn: nil, clients: [], windows: [session, week],
                              forecasts: ["five_hour": try #require(Self.said(session, 70.2))])
        #expect(still.ahead(now: Self.at) == nil)
    }

    /// A warning, where it is backed, comes before that, and of whichever limit may be reached first.
    @Test func aBackedWarningIsSaidOfTheLimitItIsOf() throws {
        let session = Self.item("five_hour", 70, resetsIn: 2, length: 5)
        let week = Self.item("seven_day", 80, resetsIn: 72, length: 168)
        let block = MenuBlock(id: "a", name: nil, signedIn: nil, clients: [], windows: [session, week], forecasts: [
            "five_hour": try #require(Self.said(session, 100, mayHit: true, in: 2700)),
            "seven_day": try #require(Self.said(week, 100, mayHit: true)),
        ])
        #expect(block.ahead(now: Self.at) == MenuBlock.Ahead(words: "5-hour may hit limit in 45 min", isWarning: true))
        let weekly = MenuBlock(id: "a", name: nil, signedIn: nil, clients: [], windows: [session, week],
                               forecasts: ["seven_day": try #require(Self.said(week, 100, mayHit: true))])
        #expect(weekly.ahead(now: Self.at) == MenuBlock.Ahead(words: "weekly may hit limit", isWarning: true))
        // Unbacked, a full one is no forecast at all.
        #expect(Self.said(week, 100) == nil)
    }
}
