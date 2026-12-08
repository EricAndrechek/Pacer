import Foundation
import SwiftData
import Testing
@testable import PacerCore

/// The limit-resets read (#594): what it asks, what it logs, when it is due,
/// and that it cannot reach the normal poll.
@Suite struct LimitResetsProbeTests {

    // MARK: - The request

    @Test("the read adds exactly Claude Code's two query items; the poll's URL has none")
    func urls() {
        #expect(LimitResetsProbe.url.absoluteString
                == "https://api.anthropic.com/api/oauth/usage?cedar_ember=1&skip_spend=1")
        #expect(OAuthClient.endpoint.query == nil)
        let credential = OAuthCredential(accessToken: "tok", expiresAt: nil, subscriptionType: nil)
        let poll = OAuthClient.usageRequest(url: OAuthClient.endpoint, credential: credential)
        let read = OAuthClient.usageRequest(url: LimitResetsProbe.url, credential: credential)
        #expect(poll.allHTTPHeaderFields == read.allHTTPHeaderFields)
        #expect(poll.value(forHTTPHeaderField: "User-Agent") == OAuthClient.userAgent)
    }

    @Test("the switch is off until it is set")
    func switchDefaultsOff() throws {
        let suite = "pacer.test.limitResetsProbe.\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        #expect(!LimitResetsProbe.isEnabled(in: defaults))
        defaults.set(true, forKey: LimitResetsProbe.defaultsKey)
        #expect(LimitResetsProbe.isEnabled(in: defaults))
        defaults.set(false, forKey: LimitResetsProbe.defaultsKey)
        #expect(!LimitResetsProbe.isEnabled(in: defaults))
    }

    // MARK: - The log line

    /// An answer in the shape Claude Code 2.1.337 parses. Inferred from its
    /// field list, not captured from the server; every value is made up.
    static let inferredBody = """
        {"five_hour":{"utilization":12,"resets_at":"2031-02-03T04:05:06Z"},
         "seven_day":{"utilization":80,"resets_at":"2031-02-07T04:05:06Z"},
         "limits":[],
         "cedar_ember":{
           "eligible":true,"ineligible_reason":null,"at_limit":false,
           "cooldown_until":"2031-02-03T09:00:00Z",
           "grants":[
             {"id":"grant_alpha","label":"Sample weekly label","resets_total":2,"resets_left":1,
              "ends_at":"2031-03-01T00:00:00Z","clears":["seven_day"],"type":"weekly",
              "gives_back_weekly":false,"usable_now":true,"paused":false},
             {"id":"grant_beta","label":"Sample other label","resets_total":1,"resets_left":1,
              "ends_at":"2031-03-08T00:00:00Z","clears":["seven_day_overage_included"],
              "gives_back_weekly":true,"usable_now":false,"paused":false,"starts_at":null}
           ]}}
        """

    private static func answer(_ body: String, status: Int? = 200) -> LimitResetsProbe.Answer {
        LimitResetsProbe.Answer(status: status, body: Data(body.utf8))
    }

    @Test("the line holds the status, field names, two enum words and a count")
    func lineForAnAnswer() {
        let line = LimitResetsProbe.logLine(for: Self.answer(Self.inferredBody))
        #expect(line == "probe: HTTP 200; top-level keys: [cedar_ember, five_hour, limits, seven_day]; "
                + "cedar_ember keys: [at_limit, cooldown_until, eligible, grants, ineligible_reason]; "
                + "grant keys: [clears, ends_at, gives_back_weekly, id, label, paused, resets_left, "
                + "resets_total, starts_at, type, usable_now]; eligible=true reason=none; grants=2")
    }

    @Test("no value reaches the line: no date, label, id or number from the body")
    func lineCarriesNoValues() {
        let line = LimitResetsProbe.logLine(for: Self.answer(Self.inferredBody))
        for value in ["2031", "Sample", "grant_alpha", "grant_beta", "weekly label", "T04:05", "80", "12"] {
            #expect(!line.contains(value), "\(value) is a value")
        }
    }

    @Test("an ineligible answer names its reason")
    func lineForIneligible() {
        let line = LimitResetsProbe.logLine(for: Self.answer(
            #"{"five_hour":null,"cedar_ember":{"eligible":false,"ineligible_reason":"surface"}}"#))
        #expect(line == "probe: HTTP 200; top-level keys: [cedar_ember, five_hour]; "
                + "cedar_ember keys: [eligible, ineligible_reason]; grant keys: []; "
                + "eligible=false reason=surface; grants=absent")
    }

    @Test("a reason that is not one enum word is written as other")
    func reasonMustBeAWord() {
        #expect(LimitResetsProbe.enumWord("cli_version") == "cli_version")
        #expect(LimitResetsProbe.enumWord(nil) == "none")
        #expect(LimitResetsProbe.enumWord(NSNull()) == "none")
        #expect(LimitResetsProbe.enumWord("Upgrade to 2.1.400 by 2031-02-03") == "other")
        #expect(LimitResetsProbe.enumWord("org-1234") == "other")
        #expect(LimitResetsProbe.enumWord("") == "other")
        #expect(LimitResetsProbe.enumWord(42) == "none")
    }

    @Test("the answer without the block, with a null one, and with none at all")
    func lineForOtherShapes() {
        #expect(LimitResetsProbe.logLine(for: Self.answer(#"{"five_hour":null,"seven_day":null}"#))
                == "probe: HTTP 200; top-level keys: [five_hour, seven_day]; cedar_ember keys: absent; "
                + "grant keys: []; eligible=absent reason=none; grants=absent")
        #expect(LimitResetsProbe.logLine(for: Self.answer(#"{"cedar_ember":null}"#))
                .contains("cedar_ember keys: null;"))
        #expect(LimitResetsProbe.logLine(for: Self.answer(#"{"cedar_ember":[1,2]}"#))
                .contains("cedar_ember keys: not an object;"))
        #expect(LimitResetsProbe.logLine(for: Self.answer("<html>nope</html>", status: 502))
                == "probe: HTTP 502; top-level keys: not a JSON object; cedar_ember keys: absent; "
                + "grant keys: []; eligible=absent reason=none; grants=absent")
        #expect(LimitResetsProbe.logLine(for: Self.answer(
            #"{"type":"error","error":{"type":"permission_error","message":"Sample refusal text"}}"#,
            status: 403))
                == "probe: HTTP 403; top-level keys: [error, type]; cedar_ember keys: absent; "
                + "grant keys: []; eligible=absent reason=none; grants=absent")
        #expect(LimitResetsProbe.logLine(for: Self.answer("", status: nil)) == "probe: no HTTP answer")
    }

    @Test("a key that is not a field name cannot carry a value out")
    func keysAreMadeSafe() {
        #expect(LimitResetsProbe.safeName("resets_left") == "resets_left")
        #expect(LimitResetsProbe.safeName("Someone@Example.com") == "someone_example_com")
        #expect(LimitResetsProbe.safeName(String(repeating: "k", count: 90)).count == 40)
        let many = (0..<200).map { "key_\($0)" }
        #expect(LimitResetsProbe.safeNames(many).count == LimitResetsProbe.maxNames)
        // Grants that are not objects are counted, and add no names.
        let line = LimitResetsProbe.logLine(for: Self.answer(
            #"{"cedar_ember":{"eligible":true,"grants":[7,"x",{"resets_left":1}]}}"#))
        #expect(line.hasSuffix("grant keys: [resets_left]; eligible=true reason=none; grants=3"))
    }

    // MARK: - When an account is due

    @Test("an account is due when never read, or six hours after its last read")
    func due() {
        let now = Date(timeIntervalSince1970: 1_000_000)
        #expect(LimitResetsProbe.isDue(lastAttempt: nil, now: now))
        #expect(!LimitResetsProbe.isDue(lastAttempt: now.addingTimeInterval(-6 * 3600 + 1), now: now))
        #expect(LimitResetsProbe.isDue(lastAttempt: now.addingTimeInterval(-6 * 3600), now: now))
        // A stamp from a clock that has moved back: held for at most one interval.
        #expect(!LimitResetsProbe.isDue(lastAttempt: now.addingTimeInterval(3600), now: now))
        #expect(LimitResetsProbe.isDue(lastAttempt: now.addingTimeInterval(7 * 3600), now: now))
    }

    @Test("a read with no HTTP answer is tried again after half an hour; any status waits six hours")
    func stamps() {
        let now = Date(timeIntervalSince1970: 1_000_000)
        let none = LimitResetsProbe.stamp(for: Self.answer("", status: nil), at: now)
        #expect(!LimitResetsProbe.isDue(lastAttempt: none, now: now.addingTimeInterval(30 * 60 - 1)))
        #expect(LimitResetsProbe.isDue(lastAttempt: none, now: now.addingTimeInterval(30 * 60)))
        for status in [200, 401, 403, 429, 500] {
            let stamp = LimitResetsProbe.stamp(for: Self.answer("{}", status: status), at: now)
            #expect(stamp == now)
            #expect(!LimitResetsProbe.isDue(lastAttempt: stamp, now: now.addingTimeInterval(6 * 3600 - 1)))
        }
    }

    @Test("the lane is one that is ready, classified and of an account that is due")
    func pick() {
        let now = Date(timeIntervalSince1970: 1_000_000)
        let ready = now.addingTimeInterval(-1)
        let later = now.addingTimeInterval(60)
        let read = LimitResetsProbe.Attempt(at: now.addingTimeInterval(-3600), laneId: "x")
        // Unclassified, not ready, and read an hour ago: none.
        #expect(LimitResetsProbe.pickLane(
            accountKeys: [nil, "a", "b"], readyAt: [ready, later, ready],
            lastPolledAt: [nil, nil, nil], attempts: ["b": read], now: now) == nil)
        // The account due, through its lane polled longest ago; a tie goes to the lower index.
        let old = now.addingTimeInterval(-900)
        let older = now.addingTimeInterval(-1200)
        #expect(LimitResetsProbe.pickLane(
            accountKeys: ["a", "a", "b"], readyAt: [ready, ready, ready],
            lastPolledAt: [old, older, older], attempts: ["b": read], now: now) == 1)
        #expect(LimitResetsProbe.pickLane(
            accountKeys: ["a", "a"], readyAt: [ready, ready],
            lastPolledAt: [old, old], attempts: [:], now: now) == 0)
    }

    @Test("stamps survive a relaunch, and old ones are dropped")
    func stampsRoundTrip() throws {
        let suite = "pacer.test.limitResetsProbe.\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let now = Date(timeIntervalSince1970: 1_800_000_000)
        #expect(LimitResetsProbe.loadAttempts(from: defaults).isEmpty)
        let kept = LimitResetsProbe.Attempt(at: now.addingTimeInterval(-3600), laneId: "lane-1")
        let stale = LimitResetsProbe.Attempt(at: now.addingTimeInterval(-40 * 86400), laneId: "lane-2")
        LimitResetsProbe.saveAttempts(["a": kept, "b": stale], to: defaults, now: now)
        #expect(LimitResetsProbe.loadAttempts(from: defaults) == ["a": kept])
    }

    // MARK: - The scheduler's floor

    @Test("an extra request holds its own token to the floor and no other lane")
    func extraRequestSpacesItsToken() {
        let scheduler = OAuthPollScheduler()
        let now = Date(timeIntervalSince1970: 1_000_000)
        let polled = now.addingTimeInterval(-400)
        var lane = OAuthPollScheduler.LaneState(lastPolledAt: polled, account: .primary)
        #expect(scheduler.readyAt(lane, interval: 300, now: now) <= now)
        lane.auxiliaryRequestAt = now.addingTimeInterval(-10)
        #expect(scheduler.readyAt(lane, interval: 300, now: now) == now.addingTimeInterval(290))
        // The account's other lane is picked as if nothing had happened: the
        // cadence gate is measured from polls only.
        let other = OAuthPollScheduler.LaneState(lastPolledAt: polled, account: .primary)
        #expect(scheduler.decide(lanes: [lane, other], lastActivityAt: now, now: now) == .poll(laneIndex: 1))
        // And a lane another client is on, owed a reading of its own, still
        // steps around Pacer's extra request.
        var shared = OAuthPollScheduler.LaneState(
            lastPolledAt: now.addingTimeInterval(-3600),
            externalLastPollAt: now.addingTimeInterval(-3000), account: .primary)
        #expect(scheduler.readyAt(shared, interval: 300, now: now) <= now)
        shared.auxiliaryRequestAt = now.addingTimeInterval(-10)
        #expect(scheduler.readyAt(shared, interval: 300, now: now) == now.addingTimeInterval(290))
    }
}

// MARK: - In the poller

/// The read as the poller makes it: through the lanes, apart from the poll.
@Suite struct LimitResetsProbePollerTests {

    /// What the endpoint was asked, and what the read is answered.
    private final class Wire: @unchecked Sendable {
        struct Request: Equatable {
            let token: String
            let isRead: Bool
        }
        private let lock = NSLock()
        private var _requests: [Request] = []
        private var _otherURLs: [String] = []
        private var _readAnswer: HTTPOutcome?
        private let orgs: [String: String]

        /// `orgs`: the account each token belongs to.
        init(orgs: [String: String]) { self.orgs = orgs }

        var requests: [Request] { lock.lock(); defer { lock.unlock() }; return _requests }
        /// Every URL asked that was neither the poll's nor the read's: none,
        /// while the poll's URL is unchanged.
        var otherURLs: [String] { lock.lock(); defer { lock.unlock() }; return _otherURLs }
        func reads(of token: String? = nil) -> Int {
            requests.filter { $0.isRead && (token == nil || $0.token == token) }.count
        }
        func polls(of token: String) -> Int { requests.filter { !$0.isRead && $0.token == token }.count }
        /// Nil: the read gets no HTTP answer.
        func answerReads(_ outcome: HTTPOutcome?) { lock.lock(); _readAnswer = outcome; lock.unlock() }

        func respond(to request: URLRequest) throws -> (Data, HTTPURLResponse) {
            let auth = request.value(forHTTPHeaderField: "Authorization") ?? ""
            let token = orgs.keys.first { auth.hasSuffix(" " + $0) } ?? ""
            let isRead = request.url == LimitResetsProbe.url
            lock.lock()
            _requests.append(Request(token: token, isRead: isRead))
            if !isRead, request.url != OAuthClient.endpoint {
                _otherURLs.append(request.url?.absoluteString ?? "nil")
            }
            let readAnswer = _readAnswer
            lock.unlock()
            let headers = ["anthropic-organization-id": orgs[token] ?? "org-unknown"]
            guard isRead else {
                return try HTTPOutcome.success(
                    jsonBody: #"{"five_hour":{"utilization":10},"seven_day":{"utilization":20}}"#,
                    headers: headers).materialize()
            }
            guard let readAnswer else { throw URLError(.notConnectedToInternet) }
            return try readAnswer.materialize()
        }
    }

    /// The probe's switch, stamps, log lines and statuses, in memory.
    private final class Probe: @unchecked Sendable {
        private let lock = NSLock()
        private var _enabled: Bool
        private var _attempts: [String: LimitResetsProbe.Attempt] = [:]
        private var _lines: [String] = []
        private var _statuses: [String: LimitResetStatus] = [:]
        private var _recorded: [String] = []
        init(enabled: Bool) { _enabled = enabled }
        /// Every account's status as last kept.
        var statuses: [String: LimitResetStatus] { lock.lock(); defer { lock.unlock() }; return _statuses }
        /// The account of each change handed on for views, in order.
        var recorded: [String] { lock.lock(); defer { lock.unlock() }; return _recorded }
        var enabled: Bool {
            get { lock.lock(); defer { lock.unlock() }; return _enabled }
            set { lock.lock(); _enabled = newValue; lock.unlock() }
        }
        var attempts: [String: LimitResetsProbe.Attempt] { lock.lock(); defer { lock.unlock() }; return _attempts }
        var lines: [String] { lock.lock(); defer { lock.unlock() }; return _lines }
        var environment: LimitResetsProbe.Environment {
            LimitResetsProbe.Environment(
                isEnabled: { self.enabled },
                loadAttempts: { self.attempts },
                saveAttempts: { saved in self.lock.lock(); self._attempts = saved; self.lock.unlock() },
                log: { line in self.lock.lock(); self._lines.append(line); self.lock.unlock() },
                loadStatuses: { self.statuses },
                record: { all, account, _ in
                    self.lock.lock()
                    self._statuses = all
                    self._recorded.append(account)
                    self.lock.unlock()
                })
        }
    }

    private struct Rig {
        let poller: OAuthPoller
        let clock: TestClock
        let wire: Wire
        let probe: Probe
        let client: OAuthClient
        let container: ModelContainer
        let pool: EphemeralTokenPoolStore

        /// A new poller over the same store, pool, clock and stamps.
        func relaunch() -> OAuthPoller {
            OAuthPoller(client: client, container: container, clock: clock, poolStore: pool,
                        switcherCache: { .empty }, limitResets: probe.environment)
        }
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

    /// Lanes: `tokA` (Claude Code's keychain item) and one parked login per
    /// further token, each of the account `orgs` gives it.
    private static func rig(orgs: [String: String] = ["tokA": "orgA"], enabled: Bool = true) throws -> Rig {
        let expiry = Date().addingTimeInterval(86_400 * 30)
        let blob = try JSONSerialization.data(withJSONObject: [
            "claudeAiOauth": ["accessToken": "tokA",
                              "expiresAt": Int64(expiry.timeIntervalSince1970) * 1000],
        ])
        let parked = orgs.keys.filter { $0 != "tokA" }.sorted().map {
            OAuthCredential(accessToken: $0, expiresAt: expiry, subscriptionType: nil)
        }
        let wire = Wire(orgs: orgs)
        wire.answerReads(.success(jsonBody: LimitResetsProbeTests.inferredBody))
        let client = OAuthClient(
            keychain: KeychainOAuth(rawReader: { .success(blob) }),
            parkedCredentials: { parked },
            transport: { try wire.respond(to: $0) },
            desktopEnabled: { false })
        let clock = TestClock(start: Date(timeIntervalSince1970: 1_800_000_000))
        let probe = Probe(enabled: enabled)
        let container = try makeContainer()
        let pool = EphemeralTokenPoolStore()
        let poller = OAuthPoller(client: client, container: container, clock: clock, poolStore: pool,
                                 switcherCache: { .empty }, limitResets: probe.environment)
        return Rig(poller: poller, clock: clock, wire: wire, probe: probe, client: client,
                   container: container, pool: pool)
    }

    /// Loop passes a minute apart for `duration`, as the app runs them.
    private static func run(_ rig: Rig, for duration: TimeInterval, poller: OAuthPoller? = nil) async {
        var elapsed: TimeInterval = 0
        while elapsed < duration {
            rig.clock.advance(by: 60)
            elapsed += 60
            _ = await (poller ?? rig.poller).runScheduledForTesting(activity: rig.clock.now())
        }
    }

    @Test("off, the poller never makes the read")
    func offMakesNoRead() async throws {
        let rig = try Self.rig(enabled: false)
        await Self.run(rig, for: 8 * 3600)
        #expect(rig.wire.reads() == 0)
        #expect(rig.probe.lines.isEmpty)
        #expect(rig.wire.polls(of: "tokA") > 50)
    }

    @Test("on, one read per account every six hours, one line each, through a classified lane")
    func oneReadPerAccountPerInterval() async throws {
        let rig = try Self.rig(orgs: ["tokA": "orgA", "tokB": "orgB"])
        // Nothing is read through a lane before a poll has said whose it is.
        #expect(await rig.poller.probeLimitResetsForTesting() == false)
        await Self.run(rig, for: 5 * 3600)
        #expect(rig.wire.reads(of: "tokA") == 1)
        #expect(rig.wire.reads(of: "tokB") == 1)
        #expect(rig.probe.lines.count == 2)
        #expect(Set(rig.probe.attempts.keys) == ["orgA", "orgB"])
        await Self.run(rig, for: 2 * 3600)
        #expect(rig.wire.reads(of: "tokA") == 2)
        #expect(rig.wire.reads(of: "tokB") == 2)
        await Self.run(rig, for: 5 * 3600)
        #expect(rig.wire.reads() == 4)
        #expect(rig.probe.lines.allSatisfy { $0.hasPrefix("probe: HTTP 200; ") })
        #expect(rig.wire.otherURLs.isEmpty, "the poll's URL is unchanged")
    }

    @Test("switched on while running, the next pass reads; switched off, no more")
    func theSwitchIsReadEveryPass() async throws {
        let rig = try Self.rig(enabled: false)
        await Self.run(rig, for: 3600)
        #expect(rig.wire.reads() == 0)
        rig.probe.enabled = true
        await Self.run(rig, for: 600)
        #expect(rig.wire.reads() == 1)
        rig.probe.enabled = false
        await Self.run(rig, for: 8 * 3600)
        #expect(rig.wire.reads() == 1)
    }

    @Test("no two requests on a token are closer than its floor, the read included")
    func theReadKeepsTheTokensFloor() async throws {
        let rig = try Self.rig()
        var times: [Date] = []
        var seen = 0
        for _ in 0..<(7 * 60) {
            rig.clock.advance(by: 60)
            _ = await rig.poller.runScheduledForTesting(activity: rig.clock.now())
            let count = rig.wire.requests.count
            if count > seen { times += Array(repeating: rig.clock.now(), count: count - seen) }
            seen = count
        }
        #expect(rig.wire.reads() == 2)
        let gaps = zip(times, times.dropFirst()).map { $1.timeIntervalSince($0) }
        #expect((gaps.min() ?? 0) >= 300, "closest pair: \(gaps.min() ?? 0) s")
        // The poll lost one slot to each read and nothing else: 7 h at one
        // request per 5 min is 84 slots.
        #expect(rig.wire.polls(of: "tokA") >= 80)
        #expect(rig.wire.otherURLs.isEmpty, "the poll's URL is unchanged")
    }

    @Test("whatever the read is answered, the lane's poll carries on as before",
          arguments: [401, 403, 429, 500, 0])
    func aFailedReadReachesNoLane(status: Int) async throws {
        let rig = try Self.rig()
        rig.wire.answerReads(status == 0 ? nil : .status(status, body: #"{"type":"error"}"#))
        _ = await rig.poller.runOnce()
        rig.clock.advance(by: 301)
        #expect(await rig.poller.probeLimitResetsForTesting())
        #expect(rig.wire.reads() == 1)
        #expect(rig.probe.lines == [status == 0
            ? "probe: no HTTP answer"
            : "probe: HTTP \(status); top-level keys: [type]; cedar_ember keys: absent; "
              + "grant keys: []; eligible=absent reason=none; grants=absent"])
        // The lane is still there, not cooling, not counted as failed or refused.
        let lane = try #require(await rig.poller.laneStatusesForTesting().first)
        #expect(await rig.poller.snapshot().laneCount == 1)
        #expect(await rig.poller.cooldownUntilForTesting(token: "tokA") == nil)
        #expect(lane.refusedReason == nil)
        #expect(!lane.coolingAfterRefusal)
        // And its next poll, one floor on, reads as ever.
        rig.clock.advance(by: 300)
        #expect(await rig.poller.runScheduledForTesting(activity: rig.clock.now())
                == .polled(.success(fiveHourPct: 10, sevenDayPct: 20)))
        // No answer at all: tried again in half an hour. Any status: in six.
        await Self.run(rig, for: 3600)
        #expect(rig.wire.reads() == (status == 0 ? 2 : 1))
    }

    @Test("an answer with a status keeps it for the lane's account; a failure keeps what was; no block clears it")
    func statusesAreKept() async throws {
        let rig = try Self.rig()
        _ = await rig.poller.runOnce()
        rig.clock.advance(by: 301)
        #expect(await rig.poller.probeLimitResetsForTesting())
        let first = try #require(rig.probe.statuses["orgA"])
        #expect(first.readAt == rig.clock.now())
        #expect(first.heldCount(at: rig.clock.now()) == 2)
        #expect(first.heldByKind(at: rig.clock.now()).map(\.kind) == [.weekly, .fable])

        // Six hours on the read fails: the status stands.
        rig.wire.answerReads(.status(500))
        rig.clock.advance(by: 6 * 3600)
        #expect(await rig.poller.probeLimitResetsForTesting())
        #expect(rig.probe.statuses["orgA"] == first)

        // An answer under another account's name says nothing about this one.
        rig.wire.answerReads(.success(jsonBody: LimitResetsProbeTests.inferredBody,
                                      headers: ["anthropic-organization-id": "orgZ"]))
        rig.clock.advance(by: 6 * 3600)
        #expect(await rig.poller.probeLimitResetsForTesting())
        #expect(rig.probe.statuses == ["orgA": first])

        // The server answers without the block: there is no status any more.
        rig.wire.answerReads(.success(jsonBody: #"{"five_hour":null}"#))
        rig.clock.advance(by: 6 * 3600)
        #expect(await rig.poller.probeLimitResetsForTesting())
        #expect(rig.probe.statuses.isEmpty)
        #expect(rig.probe.recorded == ["orgA", "orgA"], "kept once, cleared once")
        #expect(rig.wire.reads() == 4)
    }

    @Test("a lane with a failure or a refusal outstanding is not read through")
    func anUnhealthyLaneIsLeftToThePoll() {
        // The poller hands `pickLane` nil for such a lane's account.
        let now = Date(timeIntervalSince1970: 1_000_000)
        #expect(LimitResetsProbe.pickLane(
            accountKeys: [nil, "a"], readyAt: [now, now], lastPolledAt: [nil, now.addingTimeInterval(-600)],
            attempts: [:], now: now) == 1)
    }

    @Test("a relaunch straight after a read still keeps that token's floor, and does not read again")
    func aRelaunchKeepsTheFloor() async throws {
        let rig = try Self.rig()
        _ = await rig.poller.runOnce()
        rig.clock.advance(by: 301)
        #expect(await rig.poller.probeLimitResetsForTesting())
        let readAt = rig.clock.now()
        rig.clock.advance(by: 30)
        let next = rig.relaunch()
        let polls = rig.wire.polls(of: "tokA")
        guard case .wait(let wait) = await next.runScheduledForTesting(activity: rig.clock.now()) else {
            Issue.record("the relaunched poller polled the token 30 s after the read")
            return
        }
        #expect(abs(rig.clock.now().addingTimeInterval(wait).timeIntervalSince(readAt) - 300) < 2)
        #expect(rig.wire.polls(of: "tokA") == polls)
        await Self.run(rig, for: 3600, poller: next)
        #expect(rig.wire.reads() == 1)
        #expect(rig.wire.polls(of: "tokA") > polls)
    }
}
