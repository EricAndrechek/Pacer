import Foundation
import PacerClient
import PacerCore
@testable import PacerFeed
import PacerTestSandbox
import PacerUI
import Testing

/// What the screens say of a login that ends (`/v1/accounts`' `loginEndsAt`, `renewWith`,
/// `signedOut`): a few days ahead on the pace card, a day ahead in the menu, and always in Settings.
@Suite struct AccountLoginTests {
    private static let now = Say.at("15 20:00")

    private static func accounts(_ listed: [String]) -> Accounts {
        decoded(#"""
            {"generatedAt":"2026-10-15T20:00:00Z","activeAccountId":"a","parallelism":"sequential",
             "accounts":[\#(listed.joined(separator: ","))]}
            """#)
    }

    private static func decoded<Answer: Decodable>(_ text: String) -> Answer {
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        return try! decoder.decode(Answer.self, from: Data(text.utf8))
    }

    /// Of an account `id`, signed in where it is `a`, whose login ends `hours` from now.
    private static func account(_ id: String, endsIn hours: Double?, renew: String? = nil, signedOut: Bool? = nil)
        -> String {
        var fields = [#""id":"\#(id)","label":"Login \#(id)","displayName":"\#(id)","isActive":\#(id == "a")"#,
                      #""unattributed":false,"activeSessions":1"#]
        if let hours {
            let ends = now.addingTimeInterval(hours * 3600).formatted(.iso8601)
            fields.append(#""loginEndsAt":"\#(ends)""#)
        }
        if let renew { fields.append(#""renewWith":\#(renew)"#) }
        if let signedOut { fields.append(#""signedOut":\#(signedOut)"#) }
        return "{\(fields.joined(separator: ","))}"
    }

    private static let swap = #"{"kind":"claude-swap","slot":1}"#
    private static let code = #"{"kind":"claude-code"}"#

    private static func login(endsIn hours: Double, renew: String = swap, signedOut: Bool? = false) -> AccountLogin? {
        AccountLogin(accounts([account("a", endsIn: hours, renew: renew, signedOut: signedOut)]).accounts[0])
    }

    @Test func claudeSwapsNumberAndClaudeCodeSayHowToSignInAgain() throws {
        let swap = try #require(Self.login(endsIn: 48))
        #expect(swap.renew == .claudeSwap(slot: 1))
        #expect(swap.help == "Renew with `cswap login 1`")
        let code = try #require(Self.login(endsIn: 48, renew: Self.code))
        #expect(code.renew == .claudeCode)
        #expect(code.help == "Sign in again with /login in Claude Code")
        // A word of a newer engine, and claude-swap without a number, still say that it ends.
        let newer = try #require(Self.login(endsIn: 48, renew: #"{"kind":"another-switcher"}"#))
        #expect(newer.renew == .other)
        #expect(Self.login(endsIn: 48, renew: #"{"kind":"claude-swap"}"#)?.renew == .other)
    }

    @Test func anEngineThatSaysNothingOfItsLoginHasNone() {
        let account = Self.accounts([Self.account("a", endsIn: nil)]).accounts[0]
        #expect(AccountLogin(account) == nil)
    }

    @Test func theCardSaysItThreeDaysAheadAndTheMenuOne() throws {
        let inTwoDays = try #require(Self.login(endsIn: 48))
        let card = try #require(inTwoDays.chip(at: Self.now, within: AccountLogin.cardAhead))
        #expect(card.kind == .ending)
        let ends = Self.now.addingTimeInterval(48 * 3600)
        #expect(card.text == "login ends \(pacerWeekdayShort(ends)) \(pacerClockTime(ends))")
        #expect(card.text.hasPrefix("login ends "))
        #expect(card.help == "Renew with `cswap login 1`")
        #expect(inTwoDays.chip(at: Self.now, within: AccountLogin.menuAhead) == nil)

        let inFiveHours = try #require(Self.login(endsIn: 5, renew: Self.code))
        let menu = try #require(inFiveHours.chip(at: Self.now, within: AccountLogin.menuAhead))
        #expect(menu.kind == .ending)
        #expect(menu.help == "Sign in again with /login in Claude Code")

        // Nothing further away.
        let inFourDays = try #require(Self.login(endsIn: 4 * 24))
        #expect(inFourDays.chip(at: Self.now, within: AccountLogin.cardAhead) == nil)
        // Until the minute comes when it is three days away.
        let later = Self.now.addingTimeInterval(24 * 3600)
        #expect(inFourDays.chip(at: later, within: AccountLogin.cardAhead)?.kind == .ending)
    }

    @Test func settingsSaysTheDayOfAnEndThatIsFurtherAwayToo() throws {
        let hours = 14.0 * 24 + 5
        let far = try #require(Self.login(endsIn: hours))
        let ends = Self.now.addingTimeInterval(hours * 3600)
        let chip = far.listed(at: Self.now)
        #expect(chip.kind == .later)
        #expect(chip.text == "login ends \(pacerMonthDay(ends))")
        #expect(chip.help == "\(pacerMinuteExact(ends)). Renew with `cswap login 1`.")
        #expect(chip.color == .secondary)
        // The other screens keep it to themselves until it is near.
        #expect(far.chip(at: Self.now, within: AccountLogin.cardAhead) == nil)

        // Within three days, past its end and signed out it is what every screen says.
        for (hours, out) in [(72.0, false), (5, false), (-1, false), (-1, true), (14 * 24, true)] {
            let near = try #require(Self.login(endsIn: hours, signedOut: out))
            #expect(near.listed(at: Self.now) == near.chip(at: Self.now, within: AccountLogin.cardAhead))
        }
    }

    @Test func pastItsEndItEndedAndOnceItsSessionsStopItIsSignedOut() throws {
        let ended = try #require(Self.login(endsIn: -1))
        let chip = try #require(ended.chip(at: Self.now, within: AccountLogin.menuAhead))
        #expect(chip.kind == .ended)
        #expect(chip.text == "login ended")
        #expect(chip.color == UsageBand.orange.color)

        let out = try #require(Self.login(endsIn: -1, signedOut: true))
        let signedOut = try #require(out.chip(at: Self.now, within: AccountLogin.menuAhead))
        #expect(signedOut.kind == .signedOut)
        #expect(signedOut.text == "signed out")
        #expect(signedOut.help == "Renew with `cswap login 1`")
        #expect(signedOut.color == UsageBand.red.color)
        // Every login refused: signed out before its end too, whatever is ahead.
        let refused = try #require(Self.login(endsIn: 10 * 24, signedOut: true))
        #expect(refused.chip(at: Self.now, within: AccountLogin.menuAhead)?.kind == .signedOut)
    }

    @Test func aSignedOutAccountIsNotSignedInInSettings() {
        let listed = Self.accounts([
            Self.account("a", endsIn: -1, renew: Self.swap, signedOut: true),
            Self.account("b", endsIn: 48, renew: Self.code, signedOut: false),
        ])
        let settings = AccountSettings(accounts: listed)
        #expect(settings.accounts.map(\.isSignedIn) == [false, false])
        #expect(settings.accounts.map { $0.login?.isSignedOut } == [true, false])
        #expect(settings.accounts[1].login?.chip(at: Self.now, within: AccountLogin.cardAhead)?.kind == .ending)
    }

    @Test func thePaceCardsAccountLineHasItsLogin() {
        let listed = Self.accounts([Self.account("a", endsIn: -1, renew: Self.swap, signedOut: true),
                                    Self.account("b", endsIn: 5, renew: Self.code)])
        let lines = listed.accounts.map(PaceCard.Account.init(header:))
        #expect(lines.map(\.isSignedIn) == [false, false])
        #expect(lines.map { $0.login?.chip(at: Self.now, within: AccountLogin.cardAhead)?.kind } == [.signedOut, .ending])
    }

    @Test func theMenuSaysItWithinTheDayAndNotSignedInGivesWayToSignedOut() async throws {
        let listed = #"""
            {"generatedAt":"2026-10-15T20:00:00Z","activeAccountId":"a","parallelism":"concurrent","accounts":[
            \#(Self.account("a", endsIn: -1, renew: Self.swap, signedOut: true)),
            \#(Self.account("b", endsIn: 5, renew: Self.code)),
            \#(Self.account("c", endsIn: 48, renew: Self.swap))]}
            """#
        let limits = #"{"generatedAt":"2026-10-15T20:00:00Z","accounts":[]}"#
        let asked = try await Asked({ request in
            switch request.path {
            case "/v1/accounts": request.answer(body: listed)
            case "/v1/limits": request.answer(body: limits)
            default: request.answer("404 Not Found", body: "No such route.")
            }
        }) { try await MenuBlock.read($0, .init(scope: nil, opening: 1), now: Self.now) }
        let blocks = asked.value
        #expect(blocks.map(\.id) == ["a", "b", "c"])
        // Claude Code last signed in with `a`, whose sessions stopped: nobody is signed in.
        #expect(blocks.map(\.signedIn) == [nil, nil, nil])
        #expect(blocks.map { $0.loginChip(at: Self.now)?.kind } == [.signedOut, .ending, nil])

        // Somebody with one account has no name in the menu, and is told all the same.
        let one = #"""
            {"generatedAt":"2026-10-15T20:00:00Z","activeAccountId":"a","parallelism":"single","accounts":[
            \#(Self.account("a", endsIn: 5, renew: Self.code))]}
            """#
        let alone = try await Asked({ request in
            request.answer(body: request.path == "/v1/accounts" ? one : Self.snapshot)
        }) { try await MenuBlock.read($0, .init(scope: nil, opening: 1), now: Self.now) }
        #expect(alone.value.map(\.name) == [nil])
        #expect(alone.value.map { $0.loginChip(at: Self.now)?.kind } == [.ending])
    }

    private static let snapshot = #"""
        {"generatedAt":"2026-10-15T20:00:00Z","cost":{"todayUSD":0,"weekUSD":0,"monthUSD":0,"allTimeUSD":0},
        "tokens":{"todayInput":0,"todayOutput":0,"todayCacheRead":0,"todayTotal":0},"dataSource":{},"limits":{}}
        """#
}
