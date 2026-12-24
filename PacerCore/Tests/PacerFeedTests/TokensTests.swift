import Foundation
@testable import PacerClient
@testable import PacerCore
import PacerTestSandbox
import PacerUI
import Synchronization
import Testing
@testable import PacerFeed

/// What a daemon answers to a token that it kept, and to one from `claude setup-token`.
private let kept = #"""
    {"isKept":true,"token":{"fingerprint":"0123456789ab","account":"aaaa","source":"added","isKept":true,
     "isRemovable":true,"lastAnswer":"answered","lastAskedAt":"2026-10-15T20:00:00Z"}}
    """#
private let requestsOnly = "That token is for requests only, as `claude setup-token` makes them: Anthropic does not tell it the limits, so it cannot give readings. It was not kept."

/// The Tokens card of Settings: what it lists, and what comes of a token pasted into it.
@MainActor
@Suite("The tokens Pacer asks with")
struct TokensTests {
    private static let look = try! Date("2026-10-15T20:00:00Z", strategy: .iso8601)

    /// The recorded answers, as the card reads them.
    private func recorded() async throws -> (TokenSettings, HeldTokens) {
        let (settings, accounts, tokens) = (try Recorded.text("settings.json"), try Recorded.text("accounts.json"),
                                            try Recorded.text("tokens.json"))
        let daemon = FakeDaemon { request in
            switch request.path {
            case "/v1/settings": request.answer(body: settings)
            case "/v1/accounts": request.answer(body: accounts)
            default: request.answer(body: tokens)
            }
        }
        defer { daemon.stop() }
        let client = PacerClient(socket: daemon.socket)
        return (try await TokenSettings(client), try await client.tokens())
    }

    @Test("Under the accounts as they are named, those that have not answered last")
    func grouped() async throws {
        let (said, held) = try await recorded()
        // Those the daemon has no account for are not one.
        #expect(said.accounts.map(\.name) == ["Account 00a1", "Account 00b2"])
        let list = TokenList(held, accounts: said.accounts)
        #expect(list.canAdd && list.count == 8)
        #expect(list.groups.map(\.title) == ["ACCOUNT 00A1  ·  SIGNED IN", "ACCOUNT 00B2", "CHECKING…"])
        // In each, in the order that they are asked with.
        #expect(list.groups.map { $0.rows.map(\.fingerprint) } == [
            ["5d0e7a2c9b31", "77aa00bb11cc", "3f2a9c1b04de", "0f9e8d7c6b5a"], ["1a2b3c4d5e6f", "c0ffee123456"],
            ["9e8d7c6b5a40", "d00dfeed0001"],
        ])
        #expect(list.name(of: "bbbbbbbb-2222-4222-8222-0000000000b2") == "Account 00b2")
        #expect(list.name(of: nil) == nil)
        // One that `/v1/accounts` does not know yet is named as the daemon would.
        let unnamed = TokenList(held, accounts: [])
        #expect(unnamed.groups.map(\.title) == ["ACCOUNT 00A1", "ACCOUNT 00B2", "CHECKING…"])
    }

    @Test("Each says where it is from, and the daemon's word for how it went")
    func eachRow() async throws {
        let (said, held) = try await recorded()
        let rows = Dictionary(uniqueKeysWithValues: TokenList(held, accounts: said.accounts).groups
            .flatMap(\.rows).map { ($0.fingerprint, $0) })
        func row(_ fingerprint: String) throws -> TokenList.Row { try #require(rows[fingerprint]) }
        let now = Self.look

        let file = try row("9e8d7c6b5a40")
        #expect(file.source == .claudeCode(inKeychain: false) && file.name == "Claude Code")
        #expect(file.detail == "file · 9e8d7c6b5a40" && !file.isRemovable)
        #expect(file.status(at: now) == .init(text: "pending", tone: .quiet))
        #expect(file.updated(at: now) == "never" && file.expires(at: now) == "—")
        #expect(file.nextAsk(at: now) == "Asked with next now")

        // Claude Code has it no more: what is left is Pacer's copy, which can be taken away.
        let saved = try row("5d0e7a2c9b31")
        #expect(saved.source == .kept(wasOf: "Claude Code") && saved.name == "Saved by Pacer")
        #expect(saved.detail == "was Claude Code's · 5d0e7a2c9b31" && saved.isRemovable)
        #expect(saved.status(at: now) == .init(text: "too often", tone: .waiting))

        let keychain = try row("3f2a9c1b04de")
        #expect(keychain.source == .claudeCode(inKeychain: true) && keychain.detail == "keychain · 3f2a9c1b04de")
        #expect(keychain.plan == "Max 20x" && !keychain.isRemovable)
        #expect(keychain.status(at: now) == .init(text: "answered", tone: .good))
        #expect(keychain.expires(at: now) == pacerRelative(keychain.endsAt!, now: now))
        #expect(keychain.updated(at: now) == PacerReadAge.string(keychain.lastAskedAt!, now: now))
        #expect(keychain.nextAsk(at: now).hasPrefix("Asked with next in"))

        let desktop = try row("77aa00bb11cc")
        #expect(desktop.source == .desktop && desktop.name == "Claude Desktop" && desktop.isRemovable)
        #expect(desktop.detail == "77aa00bb11cc")

        let added = try row("1a2b3c4d5e6f")
        #expect(added.source == .added && added.name == "Manual")
        // It ended: so says its pill, whatever the last answer was.
        #expect(added.status(at: now) == .init(text: "expired", tone: .trouble))
        #expect(added.expires(at: now) == "expired" && added.nextAsk(at: now) == "Not asked with again")

        let swapped = try row("c0ffee123456")
        #expect(swapped.source == .claudeSwap && swapped.name == "claude-swap" && swapped.plan == "Pro")
        // An hour on, the one that was due is still due, and the one that ended has not come back.
        let later = now.addingTimeInterval(3600)
        #expect(keychain.nextAsk(at: later) == "Asked with next now")
        #expect(keychain.status(at: later).text == "answered")
    }

    @Test("Pacer 0.9's copies and a newer Pacer's entries are named, removable, and kept but not asked with says so")
    func newSources() throws {
        func list(_ tokens: String) throws -> TokenList {
            TokenList(try Recorded.read(#"{"generatedAt":"2026-10-15T20:00:00Z","canAdd":true,"tokens":[\#(tokens)]}"#), accounts: [])
        }
        let now = Self.look
        let rows = try list(#"""
            {"fingerprint":"0f9e8d7c6b5a","source":"imported","isKept":true,"isRemovable":true,"lastAnswer":"answered","lastAskedAt":"2026-10-15T19:59:00Z","nextAskAt":"2026-10-15T20:05:00Z"},
            {"fingerprint":"d00dfeed0001","source":"unknown","isKept":true,"isRemovable":true},
            {"fingerprint":"77aa00bb11cc","source":"desktop","isKept":true,"isRemovable":true,"lastAnswer":"answered","lastAskedAt":"2026-10-15T19:58:00Z"}
            """#).groups.flatMap(\.rows)
        let imported = rows[0], unknown = rows[1], idle = rows[2]
        #expect(imported.source == .imported && imported.name == "From Pacer 0.9" && imported.icon == "clock.arrow.circlepath")
        #expect(imported.detail == "kept by Pacer 0.9 · 0f9e8d7c6b5a" && imported.isRemovable)
        #expect(imported.status(at: now) == .init(text: "answered", tone: .good))
        #expect(unknown.source == .unknown && unknown.name == "Other" && unknown.icon == "questionmark.circle")
        #expect(unknown.detail == "kept by a newer Pacer · d00dfeed0001" && unknown.isRemovable)
        // Kept with no next ask: not asked with now, said plainly and not as a trouble.
        #expect(unknown.status(at: now) == .init(text: "not asked", tone: .notAsked))
        #expect(idle.status(at: now) == .init(text: "not asked", tone: .notAsked))
        #expect(idle.updated(at: now) == PacerReadAge.string(idle.lastAskedAt!, now: now))
        #expect(TokenList.Row.notAskedHelp == "Kept. Not asked with while its switch or limits are off.")
    }

    @Test("Tokens with no account are checked, unless none is asked with: then the group says so")
    func uncheckedGroupTitle() throws {
        func title(_ tokens: String) throws -> String {
            TokenList(try Recorded.read(#"{"generatedAt":"2026-10-15T20:00:00Z","canAdd":true,"tokens":[\#(tokens)]}"#), accounts: [])
                .groups[0].title
        }
        let idle = #"{"fingerprint":"77aa00bb11cc","source":"desktop","isKept":true,"isRemovable":true,"lastAnswer":"answered","lastAskedAt":"2026-10-15T19:58:00Z"}"#
        let due = #"{"fingerprint":"0f9e8d7c6b5a","source":"added","isKept":true,"isRemovable":true,"nextAskAt":"2026-10-15T20:05:00Z"}"#
        #expect(try title(idle) == "NOT ASKED")
        #expect(try title(idle + "," + due) == "CHECKING…")
    }

    @Test("A token that claude-swap got an answer with counts as answering, and says it was claude-swap")
    func switcherAnswered() throws {
        let now = Self.look
        func row(_ fields: String) throws -> TokenList.Row {
            try #require(TokenList(try Recorded.read(#"{"generatedAt":"2026-10-15T20:00:00Z","canAdd":true,"tokens":[{"fingerprint":"0f9e8d7c6b5a","account":"aaaa","source":"claude-swap","isKept":true,"isRemovable":false,\#(fields)}]}"#), accounts: [])
                .groups.first?.rows.first)
        }
        // Pacer's own ask is old, claude-swap's is not.
        let swapped = try row(#""lastAnswer":"answered","lastAskedAt":"2026-10-15T19:20:00Z","switcherAnsweredAt":"2026-10-15T19:55:00Z","nextAskAt":"2026-10-15T20:05:00Z""#)
        #expect(swapped.isAnswering(at: now) && swapped.isUpdatedBySwitcher)
        #expect(swapped.updated(at: now) == PacerReadAge.string(swapped.switcherAnsweredAt!, now: now))
        // An older word of claude-swap's is not shown, and Pacer's own stands.
        let ours = try row(#""lastAnswer":"answered","lastAskedAt":"2026-10-15T19:58:00Z","switcherAnsweredAt":"2026-10-15T19:30:00Z","nextAskAt":"2026-10-15T20:05:00Z""#)
        #expect(ours.isAnswering(at: now) && !ours.isUpdatedBySwitcher)
        // Neither lately: grey.
        let stale = try row(#""lastAnswer":"answered","lastAskedAt":"2026-10-15T19:20:00Z","switcherAnsweredAt":"2026-10-15T19:30:00Z","nextAskAt":"2026-10-15T20:05:00Z""#)
        #expect(!stale.isAnswering(at: now))
        // Nobody asked: an engine that says nothing of claude-swap reads as before.
        #expect(try row(#""nextAskAt":"2026-10-15T20:05:00Z""#).updated(at: now) == "never")
    }

    @Test("A daemon that asks with none lists none, and nothing can be added")
    func none() throws {
        let held: HeldTokens = try Recorded.read(#"{"generatedAt":"2026-10-15T20:00:00Z","canAdd":false,"tokens":[]}"#)
        let list = TokenList(held, accounts: [])
        #expect(list.groups.isEmpty && list.count == 0 && !list.canAdd)
    }

    @Test("The dot says green only when a token answered lately, and not with none or limits off")
    func dot() throws {
        func list(canAdd: Bool, _ tokens: String) throws -> TokenList {
            let held: HeldTokens = try Recorded.read(
                #"{"generatedAt":"2026-10-15T20:00:00Z","canAdd":\#(canAdd),"tokens":[\#(tokens)]}"#)
            return TokenList(held, accounts: [])
        }
        func token(_ answer: String, asked: String, ends: String? = nil) -> String {
            #"{"fingerprint":"0123456789ab","source":"added","isKept":true,"isRemovable":true,"lastAnswer":"\#(answer)","lastAskedAt":"\#(asked)"\#(ends.map { #","endsAt":"\#($0)""# } ?? "")}"#
        }
        #expect(try !list(canAdd: true, "").isAnswering)
        #expect(try list(canAdd: true, token("answered", asked: "2026-10-15T19:58:00Z")).isAnswering)
        #expect(try !list(canAdd: false, token("answered", asked: "2026-10-15T19:58:00Z")).isAnswering)
        #expect(try !list(canAdd: true, token("refused", asked: "2026-10-15T19:58:00Z")).isAnswering)
        #expect(try !list(canAdd: true, token("answered", asked: "2026-10-15T18:00:00Z")).isAnswering)
        #expect(try !list(canAdd: true, token("answered", asked: "2026-10-15T19:58:00Z", ends: "2026-10-15T19:59:00Z")).isAnswering)
    }

    @Test("An engine sentence draws its code as code, and without backticks if the Markdown fails")
    func sentence() {
        let said = EngineSentence(requestsOnly)
        #expect(!said.plain.contains("`") && said.plain.contains("as claude setup-token makes them"))
        let codeRuns = said.styled.runs.filter { $0.inlinePresentationIntent?.contains(.code) == true }
        // The space is kerned, so the span is more than one run: together they are the one span.
        #expect(codeRuns.map { String(said.styled[$0.range].characters) }.joined() == "claude setup-token")
        #expect(said.raw == requestsOnly)
        // Plain words stay as they are.
        #expect(EngineSentence("It was not kept.").plain == "It was not kept.")
    }

    // MARK: - Adding one


    /// A daemon that answers each token as `answer` says: a status, and a body.
    private func daemon(_ answer: @escaping @Sendable (String) -> (String, String)) -> FakeDaemon {
        FakeDaemon { request in
            let (status, body) = answer(request.body)
            request.answer(status, body: body)
        }
    }

    @Test("The field is empty the moment it is sent, and the token is in the request only")
    func added() async throws {
        let secret = "sk-ant-oat01-\(UUID().uuidString)"
        let daemon = daemon { _ in ("200 OK", kept) }
        defer { daemon.stop() }
        let desk = TokenDesk(client: PacerClient(socket: daemon.socket), log: { _ in })
        var field = "  \(secret)\n"
        desk.add(from: &field)
        #expect(field.isEmpty)
        #expect(desk.isAsking)
        #expect(await until { desk.added != .asking })
        #expect(desk.added == .kept(fingerprint: "0123456789ab", account: "aaaa", isNow: true))
        // Pasted with the line it was on, sent without it.
        #expect(daemon.changes == [#"POST /v1/tokens {"token":"\#(secret)"}"#])
        #expect(desk.changes == 1)
        var held = ""
        dump(desk, to: &held)
        #expect(!held.contains(secret))
    }

    @Test("Kept at the daemon's next look; refused in its words; nothing sent for an empty field")
    func answered() async throws {
        let refused = "429 Too Many Requests"
        let daemon = daemon { body in
            if body.contains("soon") { return ("202 Accepted", kept.replacingOccurrences(of: #"{"isKept":true"#, with: #"{"isKept":false"#)) }
            if body.contains("often") { return (refused, "Anthropic says that it was asked too often with that token. It was not kept; try again in a few minutes.") }
            return ("422 Unprocessable Entity", requestsOnly)
        }
        defer { daemon.stop() }
        let desk = TokenDesk(client: PacerClient(socket: daemon.socket), log: { _ in })
        func add(_ token: String) async -> TokenDesk.Added? {
            var field = token
            desk.add(from: &field)
            _ = await until { desk.added != .asking }
            return desk.added
        }
        #expect(await add("soon") == .kept(fingerprint: "0123456789ab", account: "aaaa", isNow: false))
        #expect(await add("setup") == .refused(EngineSentence(requestsOnly)))
        #expect(await add("often") == .refused(EngineSentence("Anthropic says that it was asked too often with that token. It was not kept; try again in a few minutes.")))
        // Something new typed takes away what was said of the last.
        desk.typed()
        #expect(desk.added == nil)
        var blank = " \n"
        desk.add(from: &blank)
        #expect(blank.isEmpty && desk.added == nil)
        #expect(daemon.changes.count == 3 && desk.changes == 3)
    }

    @Test("One pasted while another is asked with is not sent, and still leaves the field")
    func oneAtATime() async throws {
        let isHeld = Mutex(true)
        let daemon = FakeDaemon { request in
            while isHeld.withLock({ $0 }) { Thread.sleep(forTimeInterval: 0.005) }
            request.answer(body: kept)
        }
        defer { daemon.stop() }
        let desk = TokenDesk(client: PacerClient(socket: daemon.socket), log: { _ in })
        var first = "first"
        desk.add(from: &first)
        #expect(await until { daemon.questions.count == 1 })
        var second = "second"
        desk.add(from: &second)
        #expect(second.isEmpty && desk.isAsking)
        isHeld.withLock { $0 = false }
        #expect(await until { !desk.isAsking })
        await aMoment()
        #expect(daemon.changes == [#"POST /v1/tokens {"token":"first"}"#])
    }

    @Test("An engine that is not running is said so")
    func away() async {
        let desk = TokenDesk(client: PacerClient(socket: TestSandbox.path + "no-such-\(UUID().uuidString).sock"),
                             log: { _ in })
        var field = "token"
        desk.add(from: &field)
        #expect(await until { desk.added != .asking })
        #expect(desk.added == .refused(EngineSentence("Pacer's engine is not running, so nothing was added.")))
    }

    /// The log is a file anybody may read, and goes into what is sent with feedback.
    @Test("No log line has the token, whatever comes of it")
    func neverLogged() async throws {
        let secret = "sk-ant-oat01-\(UUID().uuidString)"
        let daemon = daemon { body in
            body.contains("again") ? ("422 Unprocessable Entity", requestsOnly) : ("200 OK", kept)
        }
        defer { daemon.stop() }
        let lines = Mutex<[String]>([])
        try await TestTurn.take("Log.sink") {
            let old = Log.sink.withLock { $0 }
            Log.sink.withLock { $0 = Log.Sink(write: { data in lines.withLock { $0.append(String(decoding: data, as: UTF8.self)) } }) }
            defer { Log.flush(); Log.sink.withLock { $0 = old } }
            // As the card makes it: its lines go to the app's log.
            let desk = TokenDesk(client: PacerClient(socket: daemon.socket))
            for token in [secret, secret + "again"] {
                var field = token
                desk.add(from: &field)
                #expect(await until { desk.added != .asking })
            }
            desk.remove("0123456789ab")
            #expect(await until { desk.changes == 3 })
            #expect(Log.flush(timeout: 10))
            let mine = lines.withLock { $0 }.filter { $0.contains("Tokens] ") }
            // What it does write, so that a sink that heard nothing does not pass.
            #expect(mine.contains { $0.hasSuffix("add: kept\n") })
            #expect(mine.contains { $0.hasSuffix("add: not kept (refused)\n") })
            try #require(mine.count == 3)
        }
        #expect(lines.withLock { $0 }.allSatisfy { !$0.contains(secret) })
    }

    // MARK: - Taking one away

    @Test("Taken away by its fingerprint; one gone already is gone; one that cannot be says why")
    func removed() async throws {
        let notRemovable = "That one is Claude Code's own, and Pacer asks with it while it is there. It goes when you sign out of Claude Code; a copy that Pacer kept goes with it."
        let daemon = FakeDaemon { request in
            switch request.path {
            case "/v1/tokens/5d0e7a2c9b31": request.answer(body: #"{"fingerprint":"5d0e7a2c9b31","isDone":true}"#)
            case "/v1/tokens/3f2a9c1b04de": request.answer("409 Conflict", body: notRemovable)
            default: request.answer("404 Not Found", body: "No token that Pacer knows has a fingerprint that begins so.")
            }
        }
        defer { daemon.stop() }
        let desk = TokenDesk(client: PacerClient(socket: daemon.socket), log: { _ in })
        desk.remove("5d0e7a2c9b31")
        #expect(desk.removing == ["5d0e7a2c9b31"])
        #expect(await until { desk.changes == 1 })
        #expect(daemon.changes == ["DELETE /v1/tokens/5d0e7a2c9b31"])
        // It keeps its row, dimmed, until a list without it comes.
        #expect(desk.removing == ["5d0e7a2c9b31"] && desk.trouble == nil)

        // Gone already: as good as taken away.
        desk.remove("1a2b3c4d5e6f")
        #expect(await until { desk.changes == 2 })
        #expect(desk.trouble == nil && desk.removing.contains("1a2b3c4d5e6f"))

        desk.remove("3f2a9c1b04de")
        #expect(await until { desk.changes == 3 })
        #expect(desk.trouble == EngineSentence(notRemovable))
        #expect(!desk.removing.contains("3f2a9c1b04de"))

        // The list that comes next has them still, as after a 202, and then not.
        let (said, held) = try await recorded()
        let listed = TokenList(held, accounts: said.accounts).fingerprints
        desk.settled(by: listed)
        #expect(desk.removing == ["5d0e7a2c9b31", "1a2b3c4d5e6f"])
        desk.settled(by: listed.subtracting(["5d0e7a2c9b31"]))
        #expect(desk.removing == ["1a2b3c4d5e6f"])
        desk.settled(by: listed.subtracting(["5d0e7a2c9b31", "1a2b3c4d5e6f"]))
        #expect(desk.removing.isEmpty)
    }

    // MARK: - Where logins are read

    @Test("Claude Desktop's logins and Claude Code's keychain item are switched as the daemon keeps them")
    func switches() async throws {
        let said: Settings = try Recorded.read(try Recorded.text("settings.json"))
        let daemon = FakeDaemon { request in
            let value = request.body
            let name = request.path.replacingOccurrences(of: "/v1/settings/", with: "")
            request.answer(body: #"{"name":"\#(name)","here":true,"value":\#(value),"revision":99}"#)
        }
        defer { daemon.stop() }
        let turned = Mutex<[String]>([])
        let edits = SettingEdits(client: PacerClient(socket: daemon.socket)) { name, on in
            turned.withLock { $0.append("\(name.word) \(on)") }
        }
        #expect(!edits.isOn(.onlineDesktop, in: said) && edits.isOn(.onlineKeychain, in: said))
        edits.turn(.onlineDesktop, true, in: said)
        edits.turn(.onlineKeychain, false, in: said)
        #expect(edits.isOn(.onlineDesktop, in: said) && !edits.isOn(.onlineKeychain, in: said))
        #expect(await until { daemon.changes.count == 2 })
        #expect(Set(daemon.changes) == ["PUT /v1/settings/online.desktop true", "PUT /v1/settings/online.keychain false"])
        #expect(turned.withLock { $0 } == ["online.desktop true", "online.keychain false"])
    }
}
