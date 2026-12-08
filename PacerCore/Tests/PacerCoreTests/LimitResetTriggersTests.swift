#if DEBUG
import Foundation
import SwiftData
import Testing
@testable import PacerCore

/// The two Debug-only limit-reset triggers (#594): what they parse, what
/// they log, and every guard between a trigger and the one request that
/// spends a limit reset.
@Suite struct LimitResetTriggersTests {

    typealias T = LimitResetTriggers

    /// An account id ending in what the log calls it. Made up.
    static let account = "org-0000-aaaa-1a2b"
    static let now = Date(timeIntervalSince1970: 1_900_000_000)

    /// A probe answer in the shape Claude Code 2.1.337 parses: inferred from
    /// its field list, not captured from the server. Grant 0 can be used;
    /// grant 1 cannot.
    static let listedBody = """
        {"five_hour":{"utilization":10},"seven_day":{"utilization":100},
         "cedar_ember":{"eligible":true,"ineligible_reason":null,"cooldown_until":null,"grants":[
           {"id":"grant_weekly_1","label":"Sample weekly","resets_total":2,"resets_left":1,
            "ends_at":"2031-03-01T00:00:00Z","clears":["seven_day"],"type":"weekly",
            "gives_back_weekly":false,"usable_now":true,"paused":false},
           {"id":"grant_other_1","label":"Sample other","resets_total":1,"resets_left":0,
            "ends_at":"2031-03-08T00:00:00Z","type":"weekly",
            "gives_back_weekly":true,"usable_now":false,"paused":false}]}}
        """

    static func listing(_ body: String = listedBody, status: Int? = 200, org: String? = nil,
                        at: Date = now) -> T.Listing {
        T.listing(from: .init(status: status, body: Data(body.utf8), organizationId: org),
                  account: account, laneId: "lane-1", at: at)
    }

    // MARK: - Parsing

    @Test("probe now: an account's id fragment, or all")
    func parsesProbeNow() {
        #expect(T.parseProbeNow("all") == .all)
        #expect(T.parseProbeNow("  ALL\n") == .all)
        #expect(T.parseProbeNow("1a2b") == .account("1a2b"))
        #expect(T.parseProbeNow(" 1A2B ") == .account("1a2b"))
        #expect(T.parseProbeNow("org-0000-aaaa-1a2b") == .account("org-0000-aaaa-1a2b"))
        for bad in ["", "   ", "1a2", "1a2b x", "1a2b:0", "1a2b/..", String(repeating: "a", count: 41)] {
            #expect(T.parseProbeNow(bad) == nil, "\(bad)")
        }
    }

    @Test("redeem: <account>:<grant index>, and nothing looser")
    func parsesRedeem() {
        #expect(T.parseRedeem("1a2b:0") == T.RedeemRequest(account: "1a2b", index: 0))
        #expect(T.parseRedeem(" 1A2B:12\n") == T.RedeemRequest(account: "1a2b", index: 12))
        for bad in ["", "1a2b", "1a2b:", ":0", "1a2b:-1", "1a2b:+1", "1a2b:1:2", "1a2b:one", "1a2b:100",
                    "1a2b: 0", "1a2b :0", "all:0", "1a2:0", "1a2b:0.0", "1a2b:٣"] {
            #expect(T.parseRedeem(bad) == nil, "\(bad)")
        }
    }

    @Test("an id fragment names an account only when exactly one begins or ends with it")
    func matchesOneAccount() {
        let accounts = ["aaaa-1111-bbbb", "cccc-2222-dddd"]
        #expect(T.match("aaaa", among: accounts) == .one("aaaa-1111-bbbb"))
        #expect(T.match("DDDD", among: accounts) == .one("cccc-2222-dddd"))
        #expect(T.match("2222", among: accounts) == .none)
        #expect(T.match("zzzz", among: []) == .none)
        #expect(T.match("abcd", among: ["abcd-1", "2-abcd"]) == .several)
        // One account both begins and ends with it: still one.
        #expect(T.match("abcd", among: ["abcd-x-abcd", "other"]) == .one("abcd-x-abcd"))
        #expect(T.shortId(Self.account) == "1a2b")
    }

    // MARK: - The listing and its log lines

    @Test("a probe-now lists each grant by index, with the account's own facts and no id")
    func listsGrants() {
        let listing = Self.listing()
        #expect(listing.grants.map(\.id) == ["grant_weekly_1", "grant_other_1"])
        let lines = T.logLines(for: listing)
        #expect(lines == [
            "probe now: account 1a2b → HTTP 200; eligible=true reason=none cooldown_until=none; grants=2",
            "probe now: account 1a2b grant 0: type=weekly label=\"Sample weekly\" resets_left=1/2 "
                + "ends_at=2031-03-01T00:00:00Z usable_now=true paused=false gives_back_weekly=false",
            "probe now: account 1a2b grant 1: type=weekly label=\"Sample other\" resets_left=0/1 "
                + "ends_at=2031-03-08T00:00:00Z usable_now=false paused=false gives_back_weekly=true",
        ])
        // Never a grant's id, nor more of the account's id than its last four.
        for line in lines {
            #expect(!line.contains("grant_weekly_1"))
            #expect(!line.contains("grant_other_1"))
            #expect(!line.contains("org-0000"))
        }
    }

    @Test("free text from the server cannot break out of its log line")
    func labelsAreMadeSafe() {
        let body = #"{"cedar_ember":{"eligible":true,"grants":[{"id":"g1","label":"a\"b\n[LimitResets] redeem: fake\u0007 é","resets_left":1}]}}"#
        let lines = T.logLines(for: Self.listing(body))
        #expect(lines.count == 2)
        #expect(lines[1].contains(#"label="ab[LimitResets] redeem: fake ""#))
        #expect(!lines[1].contains("\n"))
        #expect(T.logText(String(repeating: "x", count: 500)).count == 80)
        #expect(T.logText(42) == "")
    }

    @Test("an answer with nothing to list says which")
    func listsNothing() {
        #expect(T.logLines(for: Self.listing(#"{"five_hour":null,"seven_day":null}"#))
                == ["probe now: account 1a2b → HTTP 200; no cedar_ember object (top-level keys: [five_hour, seven_day])"])
        #expect(T.logLines(for: Self.listing("", status: nil)) == ["probe now: account 1a2b → no HTTP answer"])
        #expect(T.logLines(for: Self.listing(org: "some-other-org"))
                == ["probe now: account 1a2b → HTTP 200; the answer named another account: ignored"])
        let ineligible = Self.listing(#"{"cedar_ember":{"eligible":false,"ineligible_reason":"surface"}}"#)
        #expect(T.logLines(for: ineligible)
                == ["probe now: account 1a2b → HTTP 200; eligible=false reason=surface cooldown_until=none; grants=0"])
    }

    // MARK: - The guards

    @Test("a redemption is sent only for a grant a fresh probe-now listed as usable with a reset left")
    func decides() {
        let listing = Self.listing()
        #expect(T.decide(index: 0, listing: listing, now: Self.now.addingTimeInterval(60))
                == .send(grantId: "grant_weekly_1", type: "weekly", laneId: "lane-1"))
        #expect(T.decide(index: 0, listing: listing, now: Self.now.addingTimeInterval(300))
                == .send(grantId: "grant_weekly_1", type: "weekly", laneId: "lane-1"))

        func refused(_ index: Int, _ listing: T.Listing?, after: TimeInterval = 60) -> String? {
            if case .refuse(let why) = T.decide(index: index, listing: listing, now: Self.now.addingTimeInterval(after)) {
                return why
            }
            return nil
        }
        // No probe; a stale one; one from the future.
        #expect(refused(0, nil)?.contains("no probe-now of this account") == true)
        #expect(refused(0, listing, after: 301) == "its last probe-now was 301 s ago, over 300 (probe again)")
        #expect(refused(0, listing, after: -5) != nil)
        // A grant that is not there, not usable now, or with nothing left.
        #expect(refused(2, listing) == "the probe listed 2 grant(s); there is no grant 2")
        #expect(refused(-1, listing) != nil)
        #expect(refused(1, listing) == "grant 1 is not usable now")
        let spent = Self.listing(#"{"cedar_ember":{"eligible":true,"grants":[{"id":"g1","resets_left":0,"usable_now":true}]}}"#)
        #expect(refused(0, spent) == "grant 0 has no resets left")
        let uncounted = Self.listing(#"{"cedar_ember":{"eligible":true,"grants":[{"id":"g1","usable_now":true}]}}"#)
        #expect(refused(0, uncounted) == "grant 0 has no resets left")
        let paused = Self.listing(#"{"cedar_ember":{"eligible":true,"grants":[{"id":"g1","resets_left":1,"usable_now":true,"paused":true}]}}"#)
        #expect(refused(0, paused) == "grant 0 is paused")
        // An id the request could not carry, or none.
        for id in [#""Grant One""#, #""a/b""#, "7", "null"] {
            let odd = Self.listing(#"{"cedar_ember":{"eligible":true,"grants":[{"id":\#(id),"resets_left":1,"usable_now":true}]}}"#)
            #expect(refused(0, odd) == "grant 0 has no usable id", "\(id)")
        }
        // An account that is not eligible, an answer that was not a listing,
        // and one under another account's name.
        let ineligible = Self.listing(#"{"cedar_ember":{"eligible":false,"ineligible_reason":"surface","grants":[{"id":"g1","resets_left":1,"usable_now":true}]}}"#)
        #expect(refused(0, ineligible) == "the account is not eligible (reason=surface)")
        #expect(refused(0, Self.listing(status: 403)) == "its last probe-now did not list its limit resets")
        #expect(refused(0, Self.listing("{}")) == "its last probe-now did not list its limit resets")
        #expect(refused(0, Self.listing(org: "some-other-org")) == "its last probe-now did not list its limit resets")
    }

    // MARK: - The request

    @Test("the request is Claude Code's, under Pacer's own name")
    func buildsTheRequest() throws {
        let credential = OAuthCredential(accessToken: "tok", expiresAt: nil, subscriptionType: nil)
        let request = try #require(T.redeemRequest(
            organizationId: "0a1b2c3d-0000-4000-8000-00000000abcd", grantId: "grant_weekly_1",
            requestId: "11111111-2222-4333-8444-555555555555", credential: credential))
        #expect(request.httpMethod == "POST")
        #expect(request.url?.absoluteString
                == "https://api.anthropic.com/api/organizations/0a1b2c3d-0000-4000-8000-00000000abcd/reset_rate_limits")
        #expect(request.value(forHTTPHeaderField: "Authorization") == "Bearer tok")
        #expect(request.value(forHTTPHeaderField: "anthropic-beta") == "oauth-2025-04-20")
        #expect(request.value(forHTTPHeaderField: "Content-Type") == "application/json")
        #expect(request.value(forHTTPHeaderField: "User-Agent") == OAuthClient.userAgent)
        #expect(request.timeoutInterval == 25)
        let body = try #require(request.httpBody)
        #expect(String(decoding: body, as: UTF8.self)
                == #"{"grant_id":"grant_weekly_1","program":"cedar_ember","request_id":"11111111-2222-4333-8444-555555555555"}"#)
        #expect(T.isRedeem(request))
        #expect(!T.isRedeem(OAuthClient.usageRequest(url: OAuthClient.endpoint, credential: credential)))
        #expect(!T.isRedeem(OAuthClient.usageRequest(url: LimitResetsProbe.url, credential: credential)))

        // Nothing that could change the path or the body is sent.
        #expect(T.redeemRequest(organizationId: "a/../b", grantId: "g1", requestId: "r1", credential: credential) == nil)
        #expect(T.redeemRequest(organizationId: "", grantId: "g1", requestId: "r1", credential: credential) == nil)
        #expect(T.redeemRequest(organizationId: "org", grantId: "Grant 1", requestId: "r1", credential: credential) == nil)
        #expect(T.redeemRequest(organizationId: "org", grantId: "g1", requestId: "r 1", credential: credential) == nil)
    }

    @Test("the line a redemption writes: status, field names, the result's words, an error's type and message")
    func redeemLines() {
        func line(_ status: Int?, _ body: String) -> String {
            T.redeemLine(account: Self.account, type: "weekly",
                         answer: .init(status: status, body: Data(body.utf8)))
        }
        #expect(line(200, #"{"result":"reset","reason":null,"resets_left":0,"cleared":["seven_day"],"weekly_resets_at":"2031-03-01T00:00:00Z"}"#)
                == "redeem: account 1a2b grant weekly → HTTP 200; keys [cleared, reason, resets_left, result, weekly_resets_at]; "
                + "result=reset reason=none resets_left=0")
        #expect(line(200, #"{"result":"ineligible","reason":"surface"}"#)
                == "redeem: account 1a2b grant weekly → HTTP 200; keys [reason, result]; "
                + "result=ineligible reason=surface resets_left=?")
        #expect(line(403, #"{"type":"error","error":{"type":"permission_error","message":"Sample \"refusal\"\ntext"}}"#)
                == "redeem: account 1a2b grant weekly → HTTP 403; keys [error, type]; "
                + "error type=permission_error message=\"Sample refusaltext\"")
        #expect(line(502, "<html>") == "redeem: account 1a2b grant weekly → HTTP 502; keys: not a JSON object")
        #expect(line(nil, "").hasPrefix("redeem: account 1a2b grant weekly → no HTTP answer; not retried"))
    }

    // MARK: - One per launch, and the store

    @Test("the launch guard gives its one go once")
    func launchGuard() {
        let guardOnce = T.LaunchGuard()
        #expect(guardOnce.take())
        #expect(!guardOnce.take())
        #expect(!guardOnce.take())
    }

    @Test("a trigger key is read trimmed, and cleared so a read back finds nothing")
    func storeReadAndClear() throws {
        let suite = "pacer.test.limitResetTriggers.\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        #expect(T.read(T.redeemKey, from: defaults) == nil)
        defaults.set("  1a2b:0 \n", forKey: T.redeemKey)
        #expect(T.read(T.redeemKey, from: defaults) == "1a2b:0")
        #expect(T.clear(T.redeemKey, in: defaults))
        #expect(T.read(T.redeemKey, from: defaults) == nil)
        defaults.set("   ", forKey: T.probeNowKey)
        #expect(T.read(T.probeNowKey, from: defaults) == nil)
    }

    /// The redemption has one way in. A second caller of the send, or the
    /// endpoint's path anywhere else, would be a way round the guards.
    @Test("in the sources, one place sends a redemption and one file names its endpoint")
    func oneWayIn() throws {
        let sources = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Sources")
        var sends: [String] = []
        var endpoint: Set<String> = []
        let files = FileManager.default.enumerator(at: sources, includingPropertiesForKeys: nil)
        while let file = files?.nextObject() as? URL {
            guard file.pathExtension == "swift", let text = try? String(contentsOf: file, encoding: .utf8) else { continue }
            for line in text.split(separator: "\n") where line.contains("sendLimitResetRedemption(") {
                let code = line.trimmingCharacters(in: .whitespaces)
                if !code.hasPrefix("//") { sends.append("\(file.lastPathComponent): \(code)") }
            }
            if text.contains("reset_rate_limits") { endpoint.insert(file.lastPathComponent) }
        }
        #expect(sends.count == 2, "the definition and its one call: \(sends)")
        #expect(sends.contains { $0.hasPrefix("OAuthClient.swift: func sendLimitResetRedemption(") })
        #expect(sends.contains { $0.hasPrefix("OAuthPoller.swift: let answer = await client.sendLimitResetRedemption(") })
        #expect(endpoint == ["LimitResetTriggers.swift"])
    }
}

// MARK: - In the poller

/// The triggers as the poller runs them, against a transport that records
/// every request.
@Suite struct LimitResetTriggersPollerTests {

    typealias T = LimitResetTriggers

    /// What happened, in order: every request, and every trigger key cleared.
    private final class Journal: @unchecked Sendable {
        private let lock = NSLock()
        private var _events: [String] = []
        var events: [String] { lock.lock(); defer { lock.unlock() }; return _events }
        func note(_ event: String) { lock.lock(); _events.append(event); lock.unlock() }
        func count(_ prefix: String) -> Int { events.filter { $0.hasPrefix(prefix) }.count }
    }

    /// The endpoint: polls answer with a reading, reads with `readBody`,
    /// redemptions with `redeemAnswer` (nil: the request times out).
    private final class Wire: @unchecked Sendable {
        let journal: Journal
        let org: String
        private let lock = NSLock()
        private var _redeemAnswer: HTTPOutcome? = .success(
            jsonBody: #"{"result":"reset","reason":null,"resets_left":0,"cleared":["seven_day"]}"#)
        private var _readBody = LimitResetTriggersTests.listedBody
        private var _redeems: [URLRequest] = []

        init(journal: Journal, org: String) {
            self.journal = journal
            self.org = org
        }

        var redeems: [URLRequest] { lock.lock(); defer { lock.unlock() }; return _redeems }
        func answerRedeems(_ outcome: HTTPOutcome?) { lock.lock(); _redeemAnswer = outcome; lock.unlock() }
        func answerReads(_ body: String) { lock.lock(); _readBody = body; lock.unlock() }

        func respond(to request: URLRequest) throws -> (Data, HTTPURLResponse) {
            let headers = ["anthropic-organization-id": org]
            if T.isRedeem(request) {
                lock.lock()
                _redeems.append(request)
                let answer = _redeemAnswer
                lock.unlock()
                journal.note("redeem \(request.httpMethod ?? "?")")
                guard let answer else { throw URLError(.timedOut) }
                return try answer.materialize()
            }
            if request.httpMethod != "GET" { journal.note("other \(request.httpMethod ?? "?")") }
            if request.url == LimitResetsProbe.url {
                lock.lock()
                let body = _readBody
                lock.unlock()
                journal.note("read")
                return try HTTPOutcome.success(jsonBody: body, headers: headers).materialize()
            }
            journal.note("poll")
            return try HTTPOutcome.success(
                jsonBody: #"{"five_hour":{"utilization":10},"seven_day":{"utilization":20}}"#,
                headers: headers).materialize()
        }
    }

    /// The trigger keys, the log and the launch's guard, in memory.
    private final class Triggers: @unchecked Sendable {
        let journal: Journal
        let launchGuard = T.LaunchGuard()
        private let lock = NSLock()
        private var values: [String: String] = [:]
        private var _lines: [String] = []
        private var _clearFails = false
        private var requestIds = 0

        init(journal: Journal) { self.journal = journal }

        var lines: [String] { lock.lock(); defer { lock.unlock() }; return _lines }
        func set(_ key: String, _ value: String) { lock.lock(); values[key] = value; lock.unlock() }
        func value(_ key: String) -> String? { lock.lock(); defer { lock.unlock() }; return values[key] }
        /// The store keeps handing the value back after a removal.
        func failClears() { lock.lock(); _clearFails = true; lock.unlock() }

        var environment: T.Environment {
            T.Environment(
                read: { self.value($0) },
                clear: { key in
                    self.lock.lock()
                    let fails = self._clearFails
                    if !fails { self.values[key] = nil }
                    self.lock.unlock()
                    self.journal.note("clear \(key)")
                    return !fails
                },
                log: { line in self.lock.lock(); self._lines.append(line); self.lock.unlock() },
                launchGuard: launchGuard,
                newRequestId: {
                    self.lock.lock()
                    self.requestIds += 1
                    let id = "request-\(self.requestIds)"
                    self.lock.unlock()
                    return id
                })
        }
    }

    private struct Rig {
        let poller: OAuthPoller
        let clock: TestClock
        let wire: Wire
        let triggers: Triggers
        let journal: Journal
        let account: String

        /// One pass of the triggers; nothing else polls.
        func pass() async { await poller.runLimitResetTriggersForTesting() }
        var lastLine: String { triggers.lines.last ?? "" }
    }

    private static func makeContainer() throws -> ModelContainer {
        let config = ModelConfiguration(isStoredInMemoryOnly: true)
        return try ModelContainer(
            for: Heartbeat.self, TokenSample.self, DailyAggregate.self, ProjectDailyAggregate.self,
            RateLimitSample.self, ExtraUsageSample.self, UsageLimitSample.self, SessionInfo.self,
            ClaudeCodeMeta.self, TokenLaneMeta.self, Account.self, AccountPlanEvent.self,
            AccountUsageArchive.self,
            configurations: config)
    }

    /// One account with one token, polled once so its lane is classified.
    /// `scheduledProbe` is the six-hourly read's own switch.
    private static func rig(scheduledProbe: Bool = false) async throws -> Rig {
        let account = LimitResetTriggersTests.account
        let expiry = Date().addingTimeInterval(86_400 * 30)
        let blob = try JSONSerialization.data(withJSONObject: [
            "claudeAiOauth": ["accessToken": "tokA",
                              "expiresAt": Int64(expiry.timeIntervalSince1970) * 1000],
        ])
        let journal = Journal()
        let wire = Wire(journal: journal, org: account)
        let triggers = Triggers(journal: journal)
        let client = OAuthClient(
            keychain: KeychainOAuth(rawReader: { .success(blob) }),
            parkedCredentials: { [] },
            transport: { try wire.respond(to: $0) },
            desktopEnabled: { false })
        let clock = TestClock(start: Date(timeIntervalSince1970: 1_800_000_000))
        let probe = LimitResetsProbe.Environment(
            isEnabled: { scheduledProbe }, loadAttempts: { [:] }, saveAttempts: { _ in }, log: { _ in })
        let container = try makeContainer()
        let poller = OAuthPoller(client: client, container: container, clock: clock,
                                 switcherCache: { .empty }, limitResets: probe)
        await poller.setLimitResetTriggersForTesting(triggers.environment)
        _ = await poller.runOnce()
        return Rig(poller: poller, clock: clock, wire: wire, triggers: triggers,
                   journal: journal, account: account)
    }

    /// A rig whose account has just been listed by a probe-now.
    private static func listedRig() async throws -> Rig {
        let rig = try await Self.rig()
        rig.clock.advance(by: 301)
        rig.triggers.set(T.probeNowKey, "1a2b")
        await rig.pass()
        #expect(rig.journal.count("read") == 1)
        return rig
    }

    // MARK: - Probe now

    @Test("probe now reads the account at its next free lane, the scheduled read's switch off, and removes the key")
    func probeNow() async throws {
        let rig = try await Self.rig()
        rig.clock.advance(by: 30)
        rig.triggers.set(T.probeNowKey, "1a2b")
        await rig.pass()
        // The key is gone at once; the token was polled 30 s ago, so the
        // read waits for its floor.
        #expect(rig.triggers.value(T.probeNowKey) == nil)
        #expect(rig.triggers.lines == ["probe now: account 1a2b queued for its next free lane"])
        #expect(rig.journal.count("read") == 0)
        rig.clock.advance(by: 269)
        await rig.pass()
        #expect(rig.journal.count("read") == 0)
        rig.clock.advance(by: 1)
        await rig.pass()
        #expect(rig.journal.count("read") == 1)
        #expect(rig.triggers.lines.count == 4)
        #expect(rig.triggers.lines[1].hasPrefix("probe now: account 1a2b → HTTP 200; eligible=true "))
        #expect(rig.triggers.lines[2].hasPrefix("probe now: account 1a2b grant 0: type=weekly "))
        #expect(await rig.poller.limitResetListingForTesting(rig.account)?.grants.count == 2)
        // Once: later passes read nothing more.
        rig.clock.advance(by: 600)
        await rig.pass()
        #expect(rig.journal.count("read") == 1)
        #expect(rig.journal.count("redeem") == 0)
    }

    @Test("probe now: all queues every account; an id that names none says so and reads nothing")
    func probeNowAllAndUnknown() async throws {
        let rig = try await Self.rig()
        rig.clock.advance(by: 301)
        rig.triggers.set(T.probeNowKey, "ffff")
        await rig.pass()
        #expect(rig.lastLine == "probe now: no account ffff; the accounts are [1a2b]")
        rig.triggers.set(T.probeNowKey, "not an id")
        await rig.pass()
        #expect(rig.lastLine == "probe now: not understood; expected an account's four-character id, or all")
        #expect(rig.journal.count("read") == 0)
        rig.triggers.set(T.probeNowKey, "all")
        await rig.pass()
        #expect(rig.journal.count("read") == 1)
        #expect(rig.triggers.lines.contains("probe now: 1 account(s) queued [1a2b], each for its next free lane"))
    }

    // MARK: - Redeem

    @Test("redeem: the key is removed before the one request, which names the listed grant")
    func redeem() async throws {
        let rig = try await Self.listedRig()
        rig.clock.advance(by: 60)
        rig.triggers.set(T.redeemKey, "1a2b:0")
        await rig.pass()

        #expect(rig.triggers.value(T.redeemKey) == nil)
        let events = rig.journal.events
        let cleared = try #require(events.firstIndex(of: "clear \(T.redeemKey)"))
        let sent = try #require(events.firstIndex(of: "redeem POST"))
        #expect(cleared < sent, "the key is removed before anything is sent: \(events)")
        #expect(rig.journal.count("redeem") == 1)
        #expect(rig.journal.count("other") == 0)

        let request = try #require(rig.wire.redeems.first)
        #expect(request.url?.absoluteString
                == "https://api.anthropic.com/api/organizations/\(rig.account)/reset_rate_limits")
        #expect(request.value(forHTTPHeaderField: "Authorization") == "Bearer tokA")
        let body = try #require(request.httpBody)
        #expect(String(decoding: body, as: UTF8.self)
                == #"{"grant_id":"grant_weekly_1","program":"cedar_ember","request_id":"request-1"}"#)
        #expect(rig.lastLine == "redeem: account 1a2b grant weekly → HTTP 200; "
                + "keys [cleared, reason, resets_left, result]; result=reset reason=none resets_left=0")

        // Then the account's usage is polled and its limit resets read
        // again, each at the token's next free moment: the poll first.
        let polls = rig.journal.count("poll")
        rig.clock.advance(by: 241)
        await rig.pass()
        #expect(rig.journal.count("poll") == polls + 1)
        #expect(rig.journal.count("read") == 1)
        rig.clock.advance(by: 300)
        await rig.pass()
        #expect(rig.journal.count("read") == 2)
        #expect(rig.journal.count("redeem") == 1)
    }

    @Test("redeem: a timeout is one attempt, never retried, and the launch's only one")
    func redeemTimesOutOnce() async throws {
        let rig = try await Self.listedRig()
        rig.wire.answerRedeems(nil)
        rig.clock.advance(by: 60)
        rig.triggers.set(T.redeemKey, "1a2b:0")
        await rig.pass()
        #expect(rig.journal.count("redeem") == 1)
        #expect(rig.lastLine.hasPrefix("redeem: account 1a2b grant weekly → no HTTP answer; not retried"))

        // Passes go by, the follow-up poll and read with them: no second send.
        for _ in 0..<4 {
            rig.clock.advance(by: 301)
            await rig.pass()
        }
        #expect(rig.journal.count("redeem") == 1)
        #expect(rig.journal.count("read") >= 2)

        // A new probe and a new trigger, in the same launch: refused.
        rig.wire.answerRedeems(.success(jsonBody: #"{"result":"reset"}"#))
        rig.triggers.set(T.probeNowKey, "1a2b")
        rig.clock.advance(by: 301)
        await rig.pass()
        rig.clock.advance(by: 10)
        rig.triggers.set(T.redeemKey, "1a2b:0")
        await rig.pass()
        #expect(rig.lastLine == "redeem: account 1a2b grant 0: this launch has already sent its one redemption; nothing sent")
        #expect(rig.journal.count("redeem") == 1)
    }

    @Test("redeem: a stale probe, no probe, a grant that is not usable, or a key that will not clear sends nothing")
    func redeemGuards() async throws {
        // No probe-now of the account at all.
        let unprobed = try await Self.rig()
        unprobed.clock.advance(by: 301)
        unprobed.triggers.set(T.redeemKey, "1a2b:0")
        await unprobed.pass()
        #expect(unprobed.lastLine.hasPrefix("redeem: account 1a2b grant 0: no probe-now of this account in this launch"))
        #expect(unprobed.lastLine.hasSuffix("; nothing sent"))
        #expect(unprobed.triggers.value(T.redeemKey) == nil, "removed all the same")
        #expect(unprobed.journal.count("redeem") == 0)

        // A probe more than five minutes old.
        let stale = try await Self.listedRig()
        stale.clock.advance(by: 301)
        stale.triggers.set(T.redeemKey, "1a2b:0")
        await stale.pass()
        #expect(stale.lastLine == "redeem: account 1a2b grant 0: its last probe-now was 301 s ago, "
                + "over 300 (probe again); nothing sent")
        #expect(stale.journal.count("redeem") == 0)

        // A grant the probe listed as not usable, one it did not list, an
        // account that is not there, and a value that is not a trigger.
        let listed = try await Self.listedRig()
        for (value, expected) in [
            ("1a2b:1", "redeem: account 1a2b grant 1: grant 1 is not usable now; nothing sent"),
            ("1a2b:7", "redeem: account 1a2b grant 7: the probe listed 2 grant(s); there is no grant 7; nothing sent"),
            ("ffff:0", "redeem: ffff is not exactly one account; nothing sent"),
            ("1a2b", "redeem: not understood; expected <account id>:<grant index>; nothing sent"),
        ] {
            listed.clock.advance(by: 1)
            listed.triggers.set(T.redeemKey, value)
            await listed.pass()
            #expect(listed.lastLine == expected)
            #expect(listed.triggers.value(T.redeemKey) == nil)
        }
        #expect(listed.journal.count("redeem") == 0)
        // None of those used the launch's one go: the usable grant still can.
        listed.clock.advance(by: 1)
        listed.triggers.set(T.redeemKey, "1a2b:0")
        await listed.pass()
        #expect(listed.journal.count("redeem") == 1)

        // The key cannot be removed: nothing is sent, however good the rest.
        let stuck = try await Self.listedRig()
        stuck.triggers.failClears()
        stuck.clock.advance(by: 60)
        stuck.triggers.set(T.redeemKey, "1a2b:0")
        await stuck.pass()
        #expect(stuck.lastLine == "redeem: the trigger could not be removed; nothing sent")
        // And the value still sitting there is not taken for a second ask.
        stuck.clock.advance(by: 5)
        await stuck.pass()
        #expect(stuck.triggers.lines.filter { $0.hasPrefix("redeem:") }.count == 1)
        #expect(stuck.journal.count("redeem") == 0)
    }

    @Test("redeem: the listing is spent with the request; the same trigger again needs a new probe")
    func redeemSpendsTheListing() async throws {
        let rig = try await Self.listedRig()
        rig.clock.advance(by: 60)
        rig.triggers.set(T.redeemKey, "1a2b:0")
        await rig.pass()
        #expect(await rig.poller.limitResetListingForTesting(rig.account) == nil)
        #expect(rig.journal.count("redeem") == 1)
    }

    // MARK: - The normal path

    @Test("no poll and no scheduled read can reach a redemption, usable grants or not")
    func nothingElseRedeems() async throws {
        // The six-hourly read on, every answer listing a usable grant, and
        // eight hours of the loop's passes: polls and reads, nothing else.
        let rig = try await Self.rig(scheduledProbe: true)
        for _ in 0..<(8 * 60) {
            rig.clock.advance(by: 60)
            _ = await rig.poller.runScheduledForTesting(activity: rig.clock.now())
        }
        #expect(rig.journal.count("poll") > 50)
        #expect(rig.journal.count("read") == 2)
        #expect(rig.journal.count("redeem") == 0)
        #expect(rig.journal.count("other") == 0)
        #expect(rig.journal.count("clear") == 0, "no trigger was set, so none was touched")
        #expect(rig.triggers.lines.isEmpty)
        // A scheduled read is not a probe-now: a redemption cannot lean on it.
        rig.triggers.set(T.redeemKey, "1a2b:0")
        await rig.pass()
        #expect(rig.lastLine.hasPrefix("redeem: account 1a2b grant 0: no probe-now of this account in this launch"))
        #expect(rig.journal.count("redeem") == 0)
    }
}
#endif
