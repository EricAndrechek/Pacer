import Foundation
import SwiftData
import Testing
@testable import PacerCore

@Suite struct OAuthPollerTests {

    // MARK: - Helpers

    private static func makeContainer() throws -> ModelContainer {
        let config = ModelConfiguration(isStoredInMemoryOnly: true)
        return try ModelContainer(
            for: Heartbeat.self,
            TokenSample.self,
            DailyAggregate.self,
            ProjectDailyAggregate.self,
            RateLimitSample.self,
            ExtraUsageSample.self,
            UsageLimitSample.self,
            SessionInfo.self,
            ClaudeCodeMeta.self,
            TokenLaneMeta.self,
            Account.self,
            AccountPlanEvent.self,
            AccountUsageArchive.self,
            configurations: config
        )
    }

    /// Builds an `OAuthClient` whose transport returns a fixed sequence of
    /// HTTP results (last entry repeated), keyed off a single keychain
    /// token. Desktop is disabled so tests never touch the real machine.
    private static func sequencedClient(
        _ outcomes: [HTTPOutcome],
        keychainBlob: Data? = nil
    ) -> OAuthClient {
        let blob = keychainBlob ?? Self.defaultKeychainBlob()
        let kc = KeychainOAuth(rawReader: { .success(blob) })
        let counter = AtomicCounter()
        let outcomes = outcomes
        let transport: OAuthClient.Transport = { _ in
            let i = counter.next()
            return try outcomes[min(i, outcomes.count - 1)].materialize()
        }
        return OAuthClient(keychain: kc, transport: transport, desktopEnabled: { false })
    }

    private static func defaultKeychainBlob() -> Data { keychainBlob(token: "tok") }

    private static func keychainBlob(token: String) -> Data {
        let body: [String: Any] = [
            "claudeAiOauth": [
                "accessToken": token,
                "expiresAt": Int64(Date().addingTimeInterval(3600).timeIntervalSince1970) * 1000,
            ]
        ]
        return try! JSONSerialization.data(withJSONObject: body)
    }

    /// Sendable summary so we don't ferry `@Model` instances across actors.
    private static func fetchSampleSummaries(
        in container: ModelContainer
    ) async throws -> [(window: String, usedPercentage: Double, hasResetsAt: Bool, source: String, accountId: String?)] {
        try await MainActor.run {
            let context = ModelContext(container)
            let rows = try context.fetch(FetchDescriptor<RateLimitSample>())
            return rows.map {
                (window: $0.window, usedPercentage: $0.usedPercentage,
                 hasResetsAt: $0.resetsAt != nil, source: $0.source, accountId: $0.accountId)
            }
        }
    }

    /// Sendable scoped-limit summary for cross-actor assertions.
    private static func fetchScopedSummaries(
        in container: ModelContainer
    ) async throws -> [(identity: String, percent: Double, accountId: String?)] {
        try await MainActor.run {
            let context = ModelContext(container)
            return try context.fetch(FetchDescriptor<UsageLimitSample>()).map {
                (identity: $0.identity, percent: $0.percent, accountId: $0.accountId)
            }
        }
    }

    /// Sendable account summary for cross-actor assertions.
    struct AccountRow: Sendable { let id: String; let isActive: Bool; let latestFiveHourPct: Double? }

    private static func fetchAccounts(in container: ModelContainer) async throws -> [AccountRow] {
        try await MainActor.run {
            let context = ModelContext(container)
            return try context.fetch(FetchDescriptor<Account>()).map {
                AccountRow(id: $0.id, isActive: $0.isActive, latestFiveHourPct: $0.latestFiveHourPct)
            }
        }
    }

    // MARK: - Persistence on success

    @Test func successPersistsBothWindows() async throws {
        let container = try Self.makeContainer()
        let client = Self.sequencedClient([.success(jsonBody: """
            {"five_hour":{"utilization":40.0,"resets_at":"2026-05-06T17:00:00Z"},
             "seven_day":{"utilization":12.5,"resets_at":"2026-05-13T00:00:00Z"}}
        """)])
        let poller = OAuthPoller(
            client: client,
            container: container,
            configuration: .init(),
            clock: TestClock()
        )

        let outcome = await poller.runOnce()
        if case .success(let fh, let sd) = outcome {
            #expect(fh == 40.0)
            #expect(sd == 12.5)
        } else {
            Issue.record("expected success outcome, got \(outcome)")
        }

        let rows = try await Self.fetchSampleSummaries(in: container)
        #expect(rows.count == 2)
        let byWindow = Dictionary(grouping: rows, by: { $0.window })
        #expect(byWindow["five_hour"]?.first?.usedPercentage == 40.0)
        #expect(byWindow["seven_day"]?.first?.usedPercentage == 12.5)
        #expect(rows.allSatisfy { $0.source == "oauth" })
    }

    // MARK: - An account with no 5-hour window (Ultra, 2026-10-30)

    /// Verified Ultra accounts stopped receiving `five_hour`; the poll still
    /// carries `seven_day`. The account's cached 5-hour reading must clear
    /// rather than stay frozen beside a fresh poll time, and the stored rows
    /// must read as "no 5-hour window", not as the last pre-change value.
    @Test func aPollWithoutFiveHourClearsTheCachedReading() async throws {
        let container = try Self.makeContainer()
        let clock = TestClock()
        let outcomes: [HTTPOutcome] = [
            .success(jsonBody: """
                {"five_hour":{"utilization":87.0,"resets_at":"2026-05-06T17:00:00Z"},
                 "seven_day":{"utilization":40.0,"resets_at":"2026-05-13T00:00:00Z"}}
            """),
            .success(jsonBody: """
                {"seven_day":{"utilization":41.0,"resets_at":"2026-05-13T00:00:00Z"}}
            """),
        ]
        // Samples are stamped by the client's clock; the two polls must be a
        // minute apart, as they are live, for the batches to be told apart.
        let counter = AtomicCounter()
        let client = OAuthClient(
            keychain: KeychainOAuth(rawReader: { .success(Self.defaultKeychainBlob()) }),
            transport: { _ in try outcomes[min(counter.next(), outcomes.count - 1)].materialize() },
            now: { clock.now() },
            desktopEnabled: { false })
        let poller = OAuthPoller(client: client, container: container,
                                 configuration: .init(), clock: clock)

        _ = await poller.runOnce()
        #expect(try await Self.fetchAccounts(in: container).first?.latestFiveHourPct == 87.0)

        clock.advance(by: 60)
        _ = await poller.runOnce()
        #expect(try await Self.fetchAccounts(in: container).first?.latestFiveHourPct == nil)

        let (batch, noFive) = try await MainActor.run {
            let points = try ModelContext(container).fetch(FetchDescriptor<RateLimitSample>(
                sortBy: [SortDescriptor(\.sampledAt, order: .reverse)])).map(\.limitPoint)
            return (points.latestBatch().map(\.window), points.hasNoFiveHourWindow)
        }
        #expect(batch == ["seven_day"])
        #expect(noFive)
    }

    // MARK: - The post-install `ok keychain` line (#325)

    @Test("reading Claude Code's keychain token marks the launch's ok-keychain line")
    func keychainReadIsRecorded() async throws {
        let container = try Self.makeContainer()
        let client = Self.sequencedClient([.success(jsonBody: #"{"five_hour":{"utilization":3}}"#)])
        let poller = OAuthPoller(client: client, container: container,
                                 configuration: .init(), clock: TestClock())
        #expect(await poller.snapshot().keychainTokenRead == false)

        _ = await poller.runOnce()

        #expect(await poller.snapshot().keychainTokenRead)
    }

    @Test("no token in the keychain never claims the keychain read works")
    func missingKeychainItemIsNotRecorded() async throws {
        let container = try Self.makeContainer()
        let client = OAuthClient(keychain: KeychainOAuth(rawReader: { .failure(.notFound) }),
                                 transport: { _ in throw URLError(.notConnectedToInternet) },
                                 desktopEnabled: { false })
        let poller = OAuthPoller(client: client, container: container,
                                 configuration: .init(), clock: TestClock())

        _ = await poller.runOnce()

        #expect(await poller.snapshot().keychainTokenRead == false)
    }

    @Test("a token the server refuses was still read: the line reports the read, not the poll")
    func refusedTokenWasStillRead() async throws {
        let container = try Self.makeContainer()
        let client = Self.sequencedClient([.status(401)])
        let poller = OAuthPoller(client: client, container: container,
                                 configuration: .init(), clock: TestClock())

        #expect(await poller.runOnce() == .unauthorized)

        #expect(await poller.snapshot().keychainTokenRead)
    }

    @Test func successPersistsSingleWindow() async throws {
        let container = try Self.makeContainer()
        let client = Self.sequencedClient([.success(jsonBody: """
            {"five_hour":{"utilization":3,"resets_at":null}}
        """)])
        let poller = OAuthPoller(
            client: client,
            container: container,
            configuration: .init(),
            clock: TestClock()
        )

        _ = await poller.runOnce()

        let rows = try await Self.fetchSampleSummaries(in: container)
        #expect(rows.count == 1)
        #expect(rows[0].window == "five_hour")
        #expect(rows[0].hasResetsAt == false)  // null preserved as nil
    }

    // MARK: - Per-lane cooldown + account guard

    /// A 429 cools the lane it hit; with only one lane, the next
    /// (cadence-ignoring) poll has nothing eligible left to spend.
    @Test func rateLimited429CoolsTheLane() async throws {
        let container = try Self.makeContainer()
        let client = Self.sequencedClient([.status(429), .status(429)])
        let poller = OAuthPoller(client: client, container: container, configuration: .init(), clock: TestClock())

        let first = await poller.runOnce()
        if case .rateLimited = first {} else { Issue.record("expected rateLimited, got \(first)") }
        // Lane is cooling; no other lane to fall back to.
        #expect(await poller.runOnce() == .credentialsNotFound)
    }

    /// A 401 drops the lane and rejects the token, so rediscovery filters
    /// it out — a single-token user then has no lane at all.
    @Test func unauthorized401DropsTheLaneAndDoesNotRecur() async throws {
        let container = try Self.makeContainer()
        let client = Self.sequencedClient([.status(401), .success(jsonBody: #"{"five_hour":{"utilization":1}}"#)])
        let poller = OAuthPoller(client: client, container: container, configuration: .init(), clock: TestClock())

        #expect(await poller.runOnce() == .unauthorized)
        #expect(await poller.runOnce() == .credentialsNotFound)
    }

    // MARK: - HTTP 403 parks a lane in place (#434)

    private static let okBody = #"{"five_hour":{"utilization":1}}"#

    /// Two lanes (keychain `tokA`, held `tokB`) of one account, behaving per
    /// token from a script. Cooldowns are zero so every `runOnce` sees every
    /// lane that is not parked.
    private struct TwoLanes {
        let poller: OAuthPoller
        let clock: TestClock
        let pool: EphemeralTokenPoolStore
        let script: ForbiddenScript
        let keychain: ForbiddenKeychainBox
        let client: OAuthClient
        let container: ModelContainer
        let configuration: OAuthPoller.Configuration
        /// What the account switcher's cache says; empty until a test sets it.
        let switcher: SwitcherBox
        /// The counters this poller added (and a relaunched one, which shares it).
        let counts: CounterLog
        /// Which clients are on which account (#245); none until a test sets it.
        let clients: ClientsBox
        /// Whether the parked read got a usable token from cswap's saved logins.
        let switcherLoginsRead: Bool

        /// A new poller over the same store, pool, sources and clock: what the
        /// next launch starts from.
        func relaunch() -> OAuthPoller {
            OAuthPoller(client: client, container: container, configuration: configuration,
                        clock: clock, poolStore: pool, switcherCache: { [switcher] in switcher.contents },
                        counters: { [counts] in counts.add($0, $1) },
                        activeClients: { [clients] in clients.value },
                        switcherLoginsRead: { [switcherLoginsRead] in switcherLoginsRead })
        }
    }

    /// `parked` adds further tokens as parked logins (a third lane and on).
    /// `configuration` defaults to zero cooldowns; pass the real one to test
    /// what depends on its cap. `switcherLoginsRead` false is a launch that
    /// could not read cswap's saved logins, `keychainReadable` false one that
    /// could not read Claude Code's keychain item (#494).
    private static func twoLanes(
        _ script: ForbiddenScript, second: Bool = true, parked: [String] = [],
        configuration: OAuthPoller.Configuration = .init(laneCooldownBase: 0, laneCooldownMax: 0),
        switcherLoginsRead: Bool = true, keychainReadable: Bool = true,
        desktop: DesktopBox? = nil
    ) throws -> TwoLanes {
        let box = ForbiddenKeychainBox(token: "tokA")
        let kc = KeychainOAuth(rawReader: {
            keychainReadable ? .success(Self.keychainBlob(token: box.read())) : .failure(.accessDenied)
        })
        let held = second ? EphemeralCredentialStore(OAuthCredential(
            accessToken: "tokB", expiresAt: Date().addingTimeInterval(86_400 * 30),
            subscriptionType: nil)) : EphemeralCredentialStore()
        let transport: OAuthClient.Transport = { request in
            try script.respond(to: request.value(forHTTPHeaderField: "Authorization") ?? "")
        }
        let parkedCredentials = parked.map {
            OAuthCredential(accessToken: $0, expiresAt: Date().addingTimeInterval(86_400 * 30), subscriptionType: nil)
        }
        // Claude Desktop's token cache when the test gives one, decrypted with
        // the key Pacer has cached, so no keychain read is ever made.
        let client = OAuthClient(
            keychain: kc, parkedCredentials: { parkedCredentials }, transport: transport,
            desktop: DesktopOAuth(keyReader: { .success(DesktopCacheFixture.key) },
                                  cacheReader: { desktop?.blobs() }),
            desktopEnabled: { desktop != nil }, heldStore: held,
            desktopKeyStore: EphemeralDesktopKeyStore(DesktopCacheFixture.key))
        let clock = TestClock()
        let pool = EphemeralTokenPoolStore()
        let container = try makeContainer()
        let switcher = SwitcherBox()
        let counts = CounterLog()
        let clients = ClientsBox()
        let poller = OAuthPoller(
            client: client, container: container,
            configuration: configuration,
            clock: clock, poolStore: pool, switcherCache: { switcher.contents },
            counters: { counts.add($0, $1) }, activeClients: { clients.value },
            switcherLoginsRead: { switcherLoginsRead })
        return TwoLanes(poller: poller, clock: clock, pool: pool, script: script, keychain: box,
                        client: client, container: container, configuration: configuration,
                        switcher: switcher, counts: counts, clients: clients,
                        switcherLoginsRead: switcherLoginsRead)
    }

    /// The 403 body the field reported (#482): Anthropic's own refusal of a
    /// token without usage access.
    private static let scopeRefusal = #"{"type":"error","error":{"type":"permission_error","message":"OAuth token does not meet scope requirement user:profile"}}"#

    private static func poolTokens(_ pool: EphemeralTokenPoolStore) -> Set<String> {
        Set(pool.loadAll().map(\.credential.accessToken))
    }

    @Test("3 consecutive 403s park the lane in place: it stays, and so does the saved pool (#434)")
    func forbiddenThreeTimesParksInPlace() async throws {
        let t = try Self.twoLanes(ForbiddenScript(["tokA": [.ok, .status(403)], "tokB": [.ok]]))
        var outcomes: [OAuthPoller.PollOutcome] = []
        for _ in 0..<7 { outcomes.append(await t.poller.runOnce()) }
        #expect(outcomes.contains(.forbiddenParked))
        #expect(await t.poller.snapshot().laneCount == 2, "parked, not removed")
        #expect(Self.poolTokens(t.pool) == ["tokA", "tokB"], "the persisted pool still holds the parked token")
        // Parked: only tokB is polled now.
        let seen = t.script.count(for: "tokA")
        for _ in 0..<4 { _ = await t.poller.runOnce() }
        #expect(t.script.count(for: "tokA") == seen)
        #expect(Self.poolTokens(t.pool) == ["tokA", "tokB"])
    }

    @Test("a parked lane is tried again after 6 h (#434)")
    func parkedLaneReturnsAfterBackoff() async throws {
        let t = try Self.twoLanes(ForbiddenScript(["tokA": [.ok, .status(403)], "tokB": [.ok]]))
        for _ in 0..<7 { _ = await t.poller.runOnce() }
        let seen = t.script.count(for: "tokA")
        t.clock.advance(by: 5 * 3600)
        for _ in 0..<3 { _ = await t.poller.runOnce() }
        #expect(t.script.count(for: "tokA") == seen)
        t.clock.advance(by: 2 * 3600)
        for _ in 0..<3 { _ = await t.poller.runOnce() }
        #expect(t.script.count(for: "tokA") > seen)
    }

    @Test("a changed token is polled at once while the old one stays parked (#434)")
    func changedTokenIsNotHeldBack() async throws {
        let t = try Self.twoLanes(ForbiddenScript(["tokA": [.ok, .status(403)], "tokB": [.ok], "tokC": [.ok]]))
        for _ in 0..<7 { _ = await t.poller.runOnce() }
        let seenA = t.script.count(for: "tokA")
        t.keychain.token = "tokC"
        await t.poller.setActiveAccount(id: "x")
        for _ in 0..<3 { _ = await t.poller.runOnce() }
        #expect(t.script.count(for: "tokC") > 0)
        #expect(t.script.count(for: "tokA") == seenA)
    }

    @Test("403, 429, 403, transport, 403 never parks: any other outcome ends the streak (#434)")
    func nonConsecutive403NeverParks() async throws {
        let t = try Self.twoLanes(ForbiddenScript(
            ["tokA": [.ok, .status(403), .status(429), .status(403), .transport, .status(403), .status(429)],
             "tokB": [.ok]]))
        for _ in 0..<14 { #expect(await t.poller.runOnce() != .forbiddenParked) }
    }

    @Test("Settings tests (manual polls) never count toward a park (#434)")
    func manualTestsNeverPark() async throws {
        let t = try Self.twoLanes(ForbiddenScript(["tokA": [.ok, .status(403)], "tokB": [.ok]]))
        _ = await t.poller.runOnce(); _ = await t.poller.runOnce()
        let id = OAuthPoller.laneId("tokA")
        for _ in 0..<3 { #expect(await t.poller.testLane(id: id) == .failure(reason: "Server returned HTTP 403.")) }
        // The first automatic 403 after them is the first of a streak, not the fourth.
        for _ in 0..<2 { #expect(await t.poller.runOnce() != .forbiddenParked) }
    }

    @Test("every lane getting 403 together is the network, not the tokens: nothing is parked (#434)")
    func everyLaneForbiddenParksNone() async throws {
        let t = try Self.twoLanes(ForbiddenScript(["tokA": [.ok, .status(403)], "tokB": [.ok, .status(403)]]))
        _ = await t.poller.runOnce(); _ = await t.poller.runOnce()
        let idB = OAuthPoller.laneId("tokB")
        // `runOnce` leaves a lane another account's sweep owns to that sweep;
        // a manual test stands in for it here and is not counted as a streak.
        for _ in 0..<8 {
            _ = await t.poller.testLane(id: idB)
            #expect(await t.poller.runOnce() != .forbiddenParked)
        }
        #expect(await t.poller.snapshot().laneCount == 2)
    }

    @Test("another account's healthy lane does not license parking this account's only lane when the body is not permission_error (#434, #482)")
    func otherAccountsLaneDoesNotVouch() async throws {
        let t = try Self.twoLanes(ForbiddenScript(
            ["tokA": [.okOrg("orgA"), .status(403)], "tokB": [.okOrg("orgB")]]))
        for _ in 0..<10 { #expect(await t.poller.runOnce() != .forbiddenParked) }
        #expect(await t.poller.snapshot().laneCount == 2)
        // tokA is orgA's only lane (#482).
        let declined = t.counts["oauth.lane_park_declined.no_sibling"]
        #expect(declined > 0)
        #expect(t.counts["oauth.lane_park_no_sibling.none"] == declined)
    }

    @Test("a manual Test that fails keeps a parked lane parked; one that succeeds un-parks it (#434)")
    func manualTestOfParkedLane() async throws {
        let t = try Self.twoLanes(ForbiddenScript(["tokA": [.ok, .status(403), .status(403), .status(403), .status(403), .ok], "tokB": [.ok]]))
        for _ in 0..<7 { _ = await t.poller.runOnce() }
        let idA = OAuthPoller.laneId("tokA")
        #expect(await t.poller.snapshot().laneCount == 2)
        let seen = t.script.count(for: "tokA")
        // Fails again (403): still parked, so automatic polls still skip it.
        #expect(await t.poller.testLane(id: idA) == .failure(reason: "Server returned HTTP 403."))
        for _ in 0..<4 { _ = await t.poller.runOnce() }
        #expect(t.script.count(for: "tokA") == seen + 1, "only the manual poll reached tokA")
        // Succeeds: un-parked, so automatic polls reach it again.
        t.script.set("tokA", [.ok])
        if case .success = await t.poller.testLane(id: idA) {} else { Issue.record("manual success expected") }
        for _ in 0..<3 { _ = await t.poller.runOnce() }
        #expect(t.script.count(for: "tokA") > 1, "un-parked: automatic polls reach tokA again")
    }

    @Test("a lone lane is never parked: with nothing healthy beside it a 403 is not about the token (#434)")
    func singleLaneNeverParks() async throws {
        let t = try Self.twoLanes(ForbiddenScript(["tokA": [.ok, .status(403)]]), second: false)
        for _ in 0..<8 { #expect(await t.poller.runOnce() != .forbiddenParked) }
    }

    @Test("an edge page (HTML) as the 403 body is not a permission refusal: nothing is parked (#434)")
    func edgeBodyNeverParks() async throws {
        let t = try Self.twoLanes(ForbiddenScript(
            ["tokA": [.ok, .status(403, body: "<html>blocked</html>")], "tokB": [.ok]]))
        for _ in 0..<10 { #expect(await t.poller.runOnce() != .forbiddenParked) }
    }

    @Test("403 bodies are classified locally")
    func forbiddenKinds() {
        #expect(OAuthPoller.forbiddenKind(body: #"{"type":"error","error":{"type":"permission_error"}}"#) == .permission)
        #expect(OAuthPoller.forbiddenKind(body: "<html>Access denied</html>") == .edge)
        #expect(OAuthPoller.forbiddenKind(body: "Forbidden") == .edge)
        #expect(OAuthPoller.forbiddenKind(body: "{}") == .unknown)
        #expect(OAuthPoller.forbiddenKind(body: "") == .unknown)
        #expect(OAuthPoller.refusedReason(until: Date(timeIntervalSince1970: 0)).contains("HTTP 403"))
    }

    @Test("5xx never parks a lane (#434)")
    func serverErrorsStillOnlyCool() async throws {
        let t = try Self.twoLanes(ForbiddenScript(["tokA": [.ok, .status(503)], "tokB": [.ok]]))
        for _ in 0..<10 { #expect(await t.poller.runOnce() != .forbiddenParked) }
    }

    // MARK: - Tokens refused from their first poll (#482)

    @Test("a token refused from its first poll is parked beside a healthy lane, though it never got an account (#482)")
    func refusedFromFirstPollParks() async throws {
        let t = try Self.twoLanes(ForbiddenScript(
            ["tokA": [.status(403, body: Self.scopeRefusal)], "tokB": [.ok]]))
        var outcomes: [OAuthPoller.PollOutcome] = []
        for _ in 0..<7 { outcomes.append(await t.poller.runOnce()) }
        #expect(outcomes.contains(.forbiddenParked))
        #expect(await t.poller.snapshot().laneCount == 2, "parked, not removed")
        let seen = t.script.count(for: "tokA")
        #expect(seen == OAuthPoller.forbidden403ParkAfter)
        for _ in 0..<4 { _ = await t.poller.runOnce() }
        #expect(t.script.count(for: "tokA") == seen, "parked: automatic polls no longer reach it")
    }

    /// The 403 bodies Anthropic answers a token with (#482): the scope refusal,
    /// another `permission_error` (an account's refusal), and JSON that is
    /// neither, which is treated like a permission refusal.
    static let anthropicRefusals = [
        #"{"type":"error","error":{"type":"permission_error","message":"OAuth token does not meet scope requirement user:profile"}}"#,
        #"{"type":"error","error":{"type":"permission_error","message":"account disabled"}}"#,
        "{}",
    ]

    @Test("a token refused from its first poll parks beside a lane of the account in use, whatever Anthropic's body (#482)",
          arguments: anthropicRefusals)
    func refusedFromFirstPollParksWhateverTheBody(body: String) async throws {
        // tokA never reads usage, so it never has an account; tokB's is named,
        // and as the first account read it is the login's.
        let t = try Self.twoLanes(ForbiddenScript(
            ["tokA": [.status(403, body: body)], "tokB": [.okOrg("orgB")]]))
        var outcomes: [OAuthPoller.PollOutcome] = []
        for _ in 0..<10 { outcomes.append(await t.poller.runOnce()) }
        #expect(await t.poller.snapshot().activeAccountKey == "orgB")
        #expect(outcomes.contains(.forbiddenParked))
        #expect(await t.poller.snapshot().laneCount == 2, "parked, not removed")
        #expect(t.script.count(for: "tokA") == OAuthPoller.forbidden403ParkAfter, "parked on its 3rd 403")
        #expect(t.counts["oauth.lane_parked_403"] == 1)
        #expect(t.counts.under("oauth.lane_park_declined.").isEmpty)
        let lane = await t.poller.laneStatusesForTesting().first { $0.id == OAuthPoller.laneId("tokA") }
        #expect(lane?.refusedReason != nil, "the Tokens row says refused, not a bare HTTP 403")
        #expect(lane?.coolingAfterRefusal == true)
        #expect(lane?.accountKey == nil, "still no account")
    }

    @Test("a token refused from its first poll by a refusal that can lift is not parked while an account a client uses has no lane vouching (#482)",
          arguments: Array(anthropicRefusals.dropFirst()))
    func refusedFromFirstPollWaitsForEveryAccountInUse(body: String) async throws {
        // orgB (tokB) reads fine and is the login's account, but a Claude
        // Desktop is working on orgC, which Pacer holds no lane of: tokA may
        // be orgC's token, refused on every lane, so it keeps hourly retries.
        let t = try Self.twoLanes(ForbiddenScript(
            ["tokA": [.status(403, body: body)], "tokB": [.okOrg("orgB")]]))
        t.clients.desktop(on: "orgC", lastSeenAt: t.clock.now())
        for _ in 0..<10 { #expect(await t.poller.runOnce() != .forbiddenParked) }
        #expect(t.script.count(for: "tokA") > OAuthPoller.forbidden403ParkAfter, "tokA kept being polled")
        let declined = t.counts["oauth.lane_park_declined.no_account"]
        #expect(declined > 0)
        #expect(t.counts.under("oauth.lane_park_declined.") == ["oauth.lane_park_declined.no_account": declined])
        #expect(t.counts.under("oauth.lane_backoff.").isEmpty, "a lane with no account never backs off")
        // Desktop stops: every account in use (orgB) is vouched for, and
        // tokA's next 403 parks it, its streak long since past three.
        t.clients.desktop(on: "orgC", lastSeenAt: t.clock.now().addingTimeInterval(-2 * AccountClients.activeWindow))
        var outcomes: [OAuthPoller.PollOutcome] = []
        for _ in 0..<4 { outcomes.append(await t.poller.runOnce()) }
        #expect(outcomes.contains(.forbiddenParked))
        #expect(t.counts["oauth.lane_parked_403"] == 1)
    }

    @Test("the scope refusal parks a token with no account though an account in use has no lane vouching: it never lifts (#482)")
    func scopeRefusalParksWhateverIsInUse() async throws {
        let t = try Self.twoLanes(ForbiddenScript(
            ["tokA": [.status(403, body: Self.scopeRefusal)], "tokB": [.okOrg("orgB")]]))
        t.clients.desktop(on: "orgC", lastSeenAt: t.clock.now())
        var outcomes: [OAuthPoller.PollOutcome] = []
        for _ in 0..<10 { outcomes.append(await t.poller.runOnce()) }
        #expect(outcomes.contains(.forbiddenParked))
        #expect(t.script.count(for: "tokA") == OAuthPoller.forbidden403ParkAfter)
    }

    @Test("the login's account with no lane vouching holds off parking a token with no account; once it reads, the token parks (#482)")
    func refusedFromFirstPollWaitsForTheLoginsAccount() async throws {
        // tokB is orgB's, read fine; the login then moves to orgA, which
        // Pacer has no reading of yet. tokA may be orgA's token.
        let t = try Self.twoLanes(ForbiddenScript(
            ["tokA": [.status(403, body: Self.accountRefusal)], "tokB": [.okOrg("orgB")]]))
        for _ in 0..<2 { _ = await t.poller.runOnce() }
        await t.poller.setActiveAccount(id: "orgA")
        let idB = OAuthPoller.laneId("tokB")
        for _ in 0..<6 {
            _ = await t.poller.testLane(id: idB)   // orgB keeps reading fine
            #expect(await t.poller.runOnce() != .forbiddenParked)
        }
        #expect(t.counts["oauth.lane_park_declined.no_account"] > 0)
        // The login moves back to orgB, which tokB vouches for.
        await t.poller.setActiveAccount(id: "orgB")
        var outcomes: [OAuthPoller.PollOutcome] = []
        for _ in 0..<4 { outcomes.append(await t.poller.runOnce()) }
        #expect(outcomes.contains(.forbiddenParked))
    }

    @Test("a lane that once read usage keeps #434's rule: another account's healthy lane never parks it, whatever the body (#482)",
          arguments: anthropicRefusals)
    func aLaneThatReadUsageNeedsItsOwnAccount(body: String) async throws {
        // tokA read orgA's usage once (so it has an account), then is refused
        // every time; tokB is orgB's and healthy. orgB's health says nothing
        // about orgA.
        let t = try Self.twoLanes(ForbiddenScript(
            ["tokA": [.okOrg("orgA"), .status(403, body: body)], "tokB": [.okOrg("orgB")]]))
        // tokA reads first, so orgA is the login's account and tokA stays in
        // `runOnce`'s reach; a manual test of tokB keeps orgB healthy.
        _ = await t.poller.runOnce()
        #expect(await t.poller.snapshot().activeAccountKey == "orgA")
        let idB = OAuthPoller.laneId("tokB")
        for _ in 0..<10 {
            _ = await t.poller.testLane(id: idB)
            #expect(await t.poller.runOnce() != .forbiddenParked)
        }
        #expect(t.script.count(for: "tokA") > OAuthPoller.forbidden403ParkAfter, "tokA kept being polled")
        #expect(t.counts["oauth.lane_parked_403"] == 0)
        #expect(t.counts["oauth.lane_park_declined.no_sibling"] > 0)
        #expect(t.counts["oauth.lane_park_declined.no_account"] == 0)
    }

    @Test("a token parked from its first poll is skipped for 6 h, then parked again by its first 403 after (#482)")
    func firstPollParkExpiresAndReparks() async throws {
        let t = try Self.twoLanes(ForbiddenScript(
            ["tokA": [.status(403, body: Self.accountRefusal)], "tokB": [.okOrg("orgB")]]))
        for _ in 0..<7 { _ = await t.poller.runOnce() }
        let seen = t.script.count(for: "tokA")
        #expect(seen == OAuthPoller.forbidden403ParkAfter)
        // Skipped while parked.
        t.clock.advance(by: OAuthPoller.forbidden403Backoff - 3_600)
        _ = await t.poller.testLane(id: OAuthPoller.laneId("tokB"))
        for _ in 0..<4 { _ = await t.poller.runOnce() }
        #expect(t.script.count(for: "tokA") == seen, "parked: automatic polls skip it")
        // Due again after the 6 h; its first 403 parks it again at once.
        t.clock.advance(by: 3_660)
        _ = await t.poller.testLane(id: OAuthPoller.laneId("tokB"))
        var outcomes: [OAuthPoller.PollOutcome] = []
        for _ in 0..<4 { outcomes.append(await t.poller.runOnce()) }
        #expect(outcomes.contains(.forbiddenParked))
        #expect(t.script.count(for: "tokA") == seen + 1, "one poll, then parked again")
        #expect(t.counts["oauth.lane_parked_403"] == 2)
    }

    @Test("a token parked from its first poll does not hold back the next one: a new token is a new lane, polled at once (#482)")
    func newTokenIsPolledWhileTheRefusedOneStaysParked() async throws {
        let t = try Self.twoLanes(ForbiddenScript(
            ["tokA": [.status(403, body: Self.accountRefusal)], "tokB": [.okOrg("orgB")], "tokC": [.okOrg("orgB")]]))
        for _ in 0..<7 { _ = await t.poller.runOnce() }
        let seenA = t.script.count(for: "tokA")
        #expect(seenA == OAuthPoller.forbidden403ParkAfter)
        // Claude Code writes a new token.
        t.keychain.token = "tokC"
        await t.poller.refreshSignedInCredential()
        for _ in 0..<3 { _ = await t.poller.runOnce() }
        #expect(t.script.count(for: "tokC") > 0, "the new token is polled at once")
        #expect(t.script.count(for: "tokA") == seenA, "the refused one stays parked")
    }

    /// tokC and tokD are cswap's saved logins, refused from their first poll
    /// while tokA and tokB (the keychain's and a held token) read orgB's
    /// usage, so both park with no account. Polls a second apart, so every
    /// lane takes its turn.
    private static func twoParkedLogins(_ body: String) async throws -> (TwoLanes, c: Int, d: Int) {
        let t = try Self.twoLanes(ForbiddenScript(
            ["tokA": [.okOrg("orgB")], "tokB": [.okOrg("orgB")],
             "tokC": [.status(403, body: body)], "tokD": [.status(403, body: body)]]),
            parked: ["tokC", "tokD"])
        for _ in 0..<16 {
            t.clock.advance(by: 1)
            _ = await t.poller.runOnce()
        }
        #expect(await t.poller.snapshot().activeAccountKey == "orgB")
        #expect(t.counts["oauth.lane_parked_403"] == 2, "tokC and tokD parked")
        return (t, t.script.count(for: "tokC"), t.script.count(for: "tokD"))
    }

    @Test("a parked token that becomes the login's is polled once at the change; refused again, it parks again at once (#482)")
    func aParkedTokenThatBecomesTheLoginsIsRetriedOnce() async throws {
        let (t, seenC, seenD) = try await Self.twoParkedLogins(Self.scopeRefusal)
        #expect(seenC == OAuthPoller.forbidden403ParkAfter && seenD == OAuthPoller.forbidden403ParkAfter)
        // cswap swaps tokC in: it is the login's token now.
        t.keychain.token = "tokC"
        await t.poller.setActiveAccount(id: "orgC")
        let lane = await t.poller.laneStatusesForTesting().first { $0.id == OAuthPoller.laneId("tokC") }
        #expect(lane?.refusedReason == nil, "un-parked by the change")
        // orgB's lanes are swept apart now; the next poll is tokC's retry.
        #expect(await t.poller.runOnce() == .forbiddenParked)
        #expect(t.script.count(for: "tokC") == seenC + 1, "polled once at the change")
        #expect(t.counts["oauth.lane_parked_403"] == 3, "refused again: parked again on that one 403")
        for _ in 0..<4 {
            t.clock.advance(by: 1)
            _ = await t.poller.runOnce()
        }
        #expect(t.script.count(for: "tokC") == seenC + 1, "parked again: automatic polls skip it")
        #expect(t.script.count(for: "tokD") == seenD, "another park is not touched")
        // The next login change to the same token is not a change: no retry.
        await t.poller.setActiveAccount(id: "orgC")
        _ = await t.poller.runOnce()
        #expect(t.script.count(for: "tokC") == seenC + 1)
    }

    @Test("a parked token that becomes the login's and now reads is the login's account at once (#482)")
    func aParkedTokenThatBecomesTheLoginsReads() async throws {
        let (t, seenC, seenD) = try await Self.twoParkedLogins(Self.accountRefusal)
        // The refusal has lifted by the time cswap swaps tokC in.
        t.script.set("tokC", [.okOrg("orgC")])
        t.keychain.token = "tokC"
        await t.poller.setActiveAccount(id: "orgC")
        #expect(await t.poller.runOnce() == .success(fiveHourPct: 1, sevenDayPct: nil))
        #expect(t.script.count(for: "tokC") == 1)
        let lane = await t.poller.laneStatusesForTesting().first { $0.id == OAuthPoller.laneId("tokC") }
        #expect(lane?.accountKey == "orgC")
        #expect(lane?.refusedReason == nil && lane?.coolingAfterRefusal == false)
        #expect(t.script.count(for: "tokD") == seenD, "another park is not touched")
        #expect(seenC == OAuthPoller.forbidden403ParkAfter)
    }

    @Test("an account whose only lane is parked is still shown, refused, with its lane (#482)")
    func anAccountWhoseOnlyLaneIsParkedStillShows() async throws {
        // orgA's two lanes read; tokA is then refused while tokB vouches, so
        // tokA parks; then tokB is dropped (401). tokA is orgA's only lane.
        let t = try Self.twoLanes(ForbiddenScript(
            ["tokA": [.okOrg("orgA"), .status(403, body: Self.accountRefusal)], "tokB": [.okOrg("orgA")]]))
        for _ in 0..<7 { _ = await t.poller.runOnce() }
        #expect(t.counts["oauth.lane_parked_403"] == 1)
        t.script.set("tokB", [.status(401)])
        #expect(await t.poller.runOnce() == .unauthorized)
        let lanes = await t.poller.laneStatusesForTesting().filter { $0.accountKey == "orgA" }
        #expect(lanes.map(\.id) == [OAuthPoller.laneId("tokA")], "the parked lane is still orgA's")
        #expect(lanes.first?.refusedReason != nil)
        let now = t.clock.now()
        #expect(LaneStallCause.decide(lanes: lanes, now: now)
                == .refused(retryAt: now.addingTimeInterval(OAuthPoller.forbidden403Backoff)))
        #expect(try await Self.fetchAccounts(in: t.container).map(\.id) == ["orgA"], "the account is kept")
        #expect(await t.poller.snapshot().activeAccountKey == "orgA")
    }

    @Test("a lane with an account whose own lanes are all refused is not parked, though another account is healthy (#482)")
    func accountWideRefusalIsNotParkedOnAnotherAccountsWord() async throws {
        // tokA and tokC are orgA's and both read usage, then both are refused;
        // tokB is orgB's and healthy. A refusal of a token that has read usage
        // is not the scope refusal, and orgB's health says nothing about orgA.
        let t = try Self.twoLanes(ForbiddenScript(
            ["tokA": [.okOrg("orgA"), .status(403, body: Self.scopeRefusal)],
             "tokB": [.okOrg("orgB")],
             "tokC": [.okOrg("orgA"), .status(403, body: Self.scopeRefusal)]]),
            parked: ["tokC"])
        // Each lane's first reading: orgA becomes active, orgB is tracked.
        for _ in 0..<3 { _ = await t.poller.runOnce() }
        // Then, a second apart so tokA and tokC take turns, orgA's lanes are
        // refused while orgB keeps reading fine (a manual test stands in for
        // the sweep, which `runOnce` leaves alone).
        let idB = OAuthPoller.laneId("tokB")
        for _ in 0..<14 {
            t.clock.advance(by: 1)
            _ = await t.poller.testLane(id: idB)
            #expect(await t.poller.runOnce() != .forbiddenParked)
        }
        #expect(t.script.count(for: "tokA") > OAuthPoller.forbidden403ParkAfter, "tokA kept being polled")
        #expect(t.script.count(for: "tokC") > OAuthPoller.forbidden403ParkAfter, "tokC kept being polled")
        let declined = t.counts["oauth.lane_park_declined.no_sibling"]
        #expect(declined > 0)
        #expect(t.counts["oauth.lane_park_no_sibling.refused"] == declined)
    }

    @Test("with only a parked lane left, the once-a-minute look for a new token still runs (#482)")
    func parkedLaneDoesNotHoldOffEmptyPoolDiscovery() async throws {
        let t = try Self.twoLanes(ForbiddenScript(["tokA": [.ok, .status(403)], "tokB": [.ok]]))
        for _ in 0..<7 { _ = await t.poller.runOnce() }
        #expect(t.script.count(for: "tokA") == 1 + OAuthPoller.forbidden403ParkAfter, "tokA is parked")
        // The healthy lane goes (401): the parked one is all that is left.
        t.script.set("tokB", [.status(401)])
        #expect(await t.poller.runOnce() == .unauthorized)
        #expect(await t.poller.snapshot().laneCount == 1)

        let before = t.keychain.reads
        // 150 s of loop passes, 10 s apart: looks at +60 and +120.
        for _ in 0..<15 {
            t.clock.advance(by: 10)
            _ = await t.poller.runOnce()
        }
        let discoveries = t.keychain.reads - before
        #expect((2...3).contains(discoveries), "got \(discoveries) discoveries over 150 s")
    }

    @Test("a 403 right after the 6 h is the same refusal: the lane is parked again at once (#482)")
    func reparksAtOnceAfterBackoff() async throws {
        let t = try Self.twoLanes(ForbiddenScript(["tokA": [.ok, .status(403)], "tokB": [.ok]]))
        for _ in 0..<7 { _ = await t.poller.runOnce() }
        let seen = t.script.count(for: "tokA")
        t.clock.advance(by: OAuthPoller.forbidden403Backoff + 60)
        var outcomes: [OAuthPoller.PollOutcome] = []
        for _ in 0..<6 { outcomes.append(await t.poller.runOnce()) }
        #expect(outcomes.contains(.forbiddenParked))
        #expect(t.script.count(for: "tokA") == seen + 1, "one poll, then parked again")
    }

    @Test("a lane parked before a restart is parked again by its first 403 after it (#482)")
    func parkSurvivesRestart() async throws {
        let t = try Self.twoLanes(ForbiddenScript(["tokA": [.ok, .status(403)], "tokB": [.ok]]))
        for _ in 0..<7 { _ = await t.poller.runOnce() }
        let relaunched = t.relaunch()
        t.clock.advance(by: OAuthPoller.forbidden403Backoff + 60)
        // The other lane has a reading this launch, as the loop gives it in the app.
        if case .success = await relaunched.testLane(id: OAuthPoller.laneId("tokB")) {} else {
            Issue.record("tokB should poll fine")
        }
        let seen = t.script.count(for: "tokA")
        #expect(await relaunched.runOnce() == .forbiddenParked)
        for _ in 0..<3 { _ = await relaunched.runOnce() }
        #expect(t.script.count(for: "tokA") == seen + 1)
    }

    @Test("a park that ran out while Pacer was closed still re-parks on its first 403 (#482)")
    func expiredParkKeepsItsStreakAcrossRestart() async throws {
        let t = try Self.twoLanes(ForbiddenScript(["tokA": [.ok, .status(403)], "tokB": [.ok]]))
        for _ in 0..<7 { _ = await t.poller.runOnce() }
        t.clock.advance(by: OAuthPoller.forbidden403Backoff + 60)
        let relaunched = t.relaunch()
        if case .success = await relaunched.testLane(id: OAuthPoller.laneId("tokB")) {} else {
            Issue.record("tokB should poll fine")
        }
        #expect(await relaunched.runOnce() == .forbiddenParked)
    }

    @Test("with the real cooldown cap, a 429 cooled to the cap is not restored as a park (#482)")
    func cappedCoolingIsNotRestoredAsAPark() async throws {
        // Retry-After 2 h is cut to `laneCooldownMax` (1 h): the longest
        // ordinary cooling there is, which must not read as a park.
        let t = try Self.twoLanes(
            ForbiddenScript(["tokA": [.ok, .retryAfter(7200), .status(403)], "tokB": [.ok]]),
            configuration: .init())
        for _ in 0..<3 { _ = await t.poller.runOnce() }
        #expect(t.script.count(for: "tokA") == 2, "tokA polled fine, then got the 429")
        let relaunched = t.relaunch()
        t.clock.advance(by: 3_700)
        if case .success = await relaunched.testLane(id: OAuthPoller.laneId("tokB")) {} else {
            Issue.record("tokB should poll fine")
        }
        // Past every cooling the 403s bring (10, then 20 min), tokA needs the
        // full streak again.
        var refusedPolls = 0
        var parked = false
        for _ in 0..<20 where !parked {
            t.clock.advance(by: 1_300)
            let before = t.script.count(for: "tokA")
            let outcome = await relaunched.runOnce()
            guard t.script.count(for: "tokA") > before else { continue }
            refusedPolls += 1
            parked = outcome == .forbiddenParked
        }
        #expect(parked)
        #expect(refusedPolls == OAuthPoller.forbidden403ParkAfter)
    }

    @Test("why a park is declined: edge page, no account to vouch within, or nothing healthy (#482)")
    func parkDeclineReasons() {
        typealias P = OAuthPoller
        func d(_ kind: P.ForbiddenKind, scope: Bool = true, account: Bool, same: Bool, any: Bool,
               inUse: Bool = false) -> P.ParkDecline? {
            P.parkDecline(kind: kind, scopeRefusal: scope, hasAccount: account, sameAccountHealthy: same,
                          anyHealthy: any, inUseVouched: inUse)
        }
        // An edge page is never parked, whatever stands beside it.
        #expect(d(.edge, account: true, same: true, any: true) == .edge)
        #expect(d(.edge, account: false, same: false, any: true, inUse: true) == .edge)
        // A healthy lane of the same account always vouches (#434).
        #expect(d(.permission, account: true, same: true, any: true) == nil)
        #expect(d(.unknown, scope: false, account: true, same: true, any: true) == nil)
        // A lane with an account: another account's lane never vouches, in use or not.
        #expect(d(.permission, account: true, same: false, any: true) == .noSibling)
        #expect(d(.permission, scope: false, account: true, same: false, any: true, inUse: true) == .noSibling)
        #expect(d(.unknown, scope: false, account: true, same: false, any: true) == .noSibling)
        // No account yet: any account's lane vouches for the scope refusal...
        #expect(d(.permission, account: false, same: false, any: true) == nil)
        #expect(d(.permission, account: false, same: false, any: false) == .noSibling)
        // ...and for any other Anthropic body once every account in use is vouched for.
        #expect(d(.permission, scope: false, account: false, same: false, any: true) == .noAccount)
        #expect(d(.unknown, scope: false, account: false, same: false, any: true) == .noAccount)
        #expect(d(.permission, scope: false, account: false, same: false, any: true, inUse: true) == nil)
        #expect(d(.unknown, scope: false, account: false, same: false, any: true, inUse: true) == nil)
        // Nothing healthy at all looks like the network, whatever the body.
        #expect(d(.permission, scope: false, account: false, same: false, any: false) == .noSibling)
        #expect(d(.unknown, scope: false, account: false, same: false, any: false) == .noSibling)
        #expect(P.ParkDecline.allCases.map(\.rawValue).sorted() == ["edge", "no_account", "no_sibling"])
        // Which accounts in use are vouched for: the login's and every one a
        // client is active on; a doubt (none known) is not.
        func v(_ key: String?, clients: Set<String> = [], vouched: Set<String>) -> Bool {
            P.accountsInUseVouched(activeKey: key, clientAccounts: clients, vouchedAccounts: vouched)
        }
        #expect(v("orgA", vouched: ["orgA"]))
        #expect(v("orgA", vouched: ["orgA", "orgB"]))
        #expect(!v("orgA", vouched: ["orgB"]), "the login's account has no lane vouching")
        #expect(!v("orgA", clients: ["orgC"], vouched: ["orgA"]), "an account a client uses has none")
        #expect(v("orgA", clients: ["orgC"], vouched: ["orgA", "orgC"]))
        #expect(v(nil, clients: ["orgC"], vouched: ["orgC"]))
        #expect(!v(nil, vouched: ["orgA"]), "no account in use known: a doubt")
        #expect(v(Account.defaultKey, vouched: [Account.defaultKey]), "one unnamed account: every lane is its")
        #expect(!v(Account.defaultKey, vouched: []))
        #expect(P.isScopeRefusal(body: Self.scopeRefusal))
        #expect(!P.isScopeRefusal(body: #"{"type":"error","error":{"type":"permission_error"}}"#))
    }

    // MARK: - The account switcher's reading vouches (#482)

    /// A refusal of a token that has read usage before: Anthropic's JSON,
    /// not the scope refusal.
    private static let accountRefusal = #"{"type":"error","error":{"type":"permission_error","message":"This organization has been disabled."}}"#

    /// Cooling with a real cap, so a lane given a long Retry-After stays out of
    /// `runOnce`'s reach: Pacer's own polls stop reaching it, as when it stands
    /// aside for the switcher. Zero base, so a 403 still cools for nothing.
    private static let standAside = OAuthPoller.Configuration(laneCooldownBase: 0, laneCooldownMax: 7_200)

    /// orgA's two lanes read usage; then `standing` (the token the switcher
    /// keeps fresh) takes a 429 and cools for 2 h, and one second later
    /// `refused`'s first 403 starts its streak. Returns that streak's start.
    private static func standAsideThenRefuse(_ t: TwoLanes, refused: String) async -> Date {
        for _ in 0..<2 { _ = await t.poller.runOnce() }
        t.clock.advance(by: 1)
        #expect(await t.poller.runOnce() == .rateLimited(retryAfter: 7_200), "the standing lane cools")
        t.clock.advance(by: 1)
        let start = t.clock.now()
        let before = t.script.count(for: refused)
        #expect(await t.poller.runOnce() == .http(status: 403))
        #expect(t.script.count(for: refused) == before + 1, "the streak's first 403 is \(refused)'s")
        return start
    }

    @Test("a refused lane parks when the switcher has read its account since the streak began, on a token Pacer stands aside from (#482)")
    func switcherReadingOfTheAccountVouches() async throws {
        // tokA (Claude Code's keychain token) is the one cswap keeps fresh;
        // tokB (held) is refused. Pacer's own last reading of tokA predates
        // the streak, so only cswap's reading can vouch.
        let t = try Self.twoLanes(ForbiddenScript(
            ["tokA": [.okOrg("orgA"), .retryAfter(7_200)],
             "tokB": [.okOrg("orgA"), .status(403, body: Self.accountRefusal)]]),
            configuration: Self.standAside)
        _ = await Self.standAsideThenRefuse(t, refused: "tokB")
        t.clock.advance(by: 1)
        t.switcher.set(org: "orgA", fetchedAt: t.clock.now())
        await t.poller.ingestSwitcherCacheNow()
        #expect(await t.poller.runOnce() == .http(status: 403))
        #expect(await t.poller.runOnce() == .forbiddenParked)
        let seen = t.script.count(for: "tokB")
        for _ in 0..<3 { _ = await t.poller.runOnce() }
        #expect(t.script.count(for: "tokB") == seen, "parked: automatic polls no longer reach it")
        #expect(t.counts["oauth.lane_parked_403"] == 1)
        #expect(t.counts.under("oauth.lane_park_declined").isEmpty)
        #expect(t.counts["oauth.poll_403.permission.held"] == OAuthPoller.forbidden403ParkAfter)
    }

    @Test("the switcher's reading cannot vouch for a token it may have read with: the refused lane is a keychain token (#482)")
    func switcherReadingMayBeTheRefusedTokensOwn() async throws {
        // tokA (keychain) is refused; tokC (a parked login, also a token cswap
        // polls with) stands aside. cswap's reading names orgA and no token,
        // so it may be tokA's own.
        let t = try Self.twoLanes(ForbiddenScript(
            ["tokA": [.okOrg("orgA"), .okOrg("orgA"), .status(403, body: Self.accountRefusal)],
             "tokC": [.okOrg("orgA"), .retryAfter(7_200)]]),
            second: false, parked: ["tokC"], configuration: Self.standAside)
        for _ in 0..<2 { _ = await t.poller.runOnce() }   // tokA, then tokC, read orgA
        t.clock.advance(by: 1)
        _ = await t.poller.runOnce()                       // tokA reads again
        #expect(await t.poller.runOnce() == .rateLimited(retryAfter: 7_200), "tokC cools")
        t.clock.advance(by: 1)
        #expect(await t.poller.runOnce() == .http(status: 403), "tokA's streak begins")
        t.clock.advance(by: 1)
        t.switcher.set(org: "orgA", fetchedAt: t.clock.now())
        await t.poller.ingestSwitcherCacheNow()
        for _ in 0..<6 { #expect(await t.poller.runOnce() != .forbiddenParked) }
        #expect(t.script.count(for: "tokA") == 9, "tokA kept being polled")
        let declined = t.counts["oauth.lane_park_declined.no_sibling"]
        #expect(declined == 5)
        #expect(t.counts["oauth.lane_park_no_sibling.switcher_ok"] == declined)
        #expect(t.counts["oauth.poll_403.permission.keychain"] == 7)
    }

    @Test("a switcher reading from before the streak began does not vouch (#482)")
    func staleSwitcherReadingDoesNotVouch() async throws {
        let t = try Self.twoLanes(ForbiddenScript(
            ["tokA": [.okOrg("orgA"), .retryAfter(7_200)],
             "tokB": [.okOrg("orgA"), .status(403, body: Self.accountRefusal)]]),
            configuration: Self.standAside)
        // cswap's reading lands between tokA's 429 and tokB's first 403, and
        // nothing newer comes.
        for _ in 0..<2 { _ = await t.poller.runOnce() }
        t.clock.advance(by: 1)
        #expect(await t.poller.runOnce() == .rateLimited(retryAfter: 7_200))
        t.switcher.set(org: "orgA", fetchedAt: t.clock.now().addingTimeInterval(0.5))
        await t.poller.ingestSwitcherCacheNow()
        t.clock.advance(by: 1)
        for _ in 0..<8 { #expect(await t.poller.runOnce() != .forbiddenParked) }
        #expect(t.script.count(for: "tokB") == 9, "tokB kept being polled")
        let declined = t.counts["oauth.lane_park_declined.no_sibling"]
        #expect(declined == 6)
        #expect(t.counts["oauth.lane_park_no_sibling.no_fresh_reading"] == declined)
    }

    @Test("every lane of the account refused: a fresh switcher reading parks none of them (#482)")
    func accountWideRefusalIsNotParkedOnTheSwitchersWord() async throws {
        // Both of orgA's lanes are refused, and take turns (a second apart).
        // cswap reads orgA before every poll; its reading is stamped on tokA,
        // the token it may poll with, which is refused too, so it vouches for
        // neither: not for tokA (it may be tokA's own reading), not for tokB
        // (the lane it is stamped on is in a 403 streak).
        let t = try Self.twoLanes(ForbiddenScript(
            ["tokA": [.okOrg("orgA"), .status(403, body: Self.accountRefusal)],
             "tokB": [.okOrg("orgA"), .status(403, body: Self.accountRefusal)]]))
        for _ in 0..<2 { _ = await t.poller.runOnce() }
        for _ in 0..<12 {
            t.clock.advance(by: 1)
            t.switcher.set(org: "orgA", fetchedAt: t.clock.now())
            await t.poller.ingestSwitcherCacheNow()
            #expect(await t.poller.runOnce() != .forbiddenParked)
        }
        #expect(t.script.count(for: "tokA") == 7 && t.script.count(for: "tokB") == 7, "both kept being polled")
        let declined = t.counts["oauth.lane_park_declined.no_sibling"]
        #expect(declined == 8)
        #expect(t.counts["oauth.lane_park_no_sibling.refused"] == declined)
    }

    @Test("who vouches: a standing good reading since the streak began, by Pacer or by the switcher of another token (#482)")
    func vouchRule() {
        typealias E = OAuthPoller.VouchEvidence
        let since = Date(timeIntervalSince1970: 1_000)
        let before = since.addingTimeInterval(-1), after = since.addingTimeInterval(1)
        func v(_ e: E, held: Bool = false) -> Bool {
            OAuthPoller.vouches(e, since: since, switcherMayHoldRefusedToken: held)
        }
        // Pacer's own reading, as under #434.
        #expect(v(E(ownSuccessAt: after)))
        #expect(v(E(ownSuccessAt: since)), "at the streak's start counts")
        #expect(!v(E(ownSuccessAt: before)))
        #expect(!v(E(ownFailing: true, ownPolledAt: after, ownSuccessAt: after)), "its last own poll failed")
        // The switcher's reading of the account.
        #expect(v(E(switcherSuccessAt: after)))
        #expect(!v(E(switcherSuccessAt: before)), "older than the streak")
        #expect(!v(E(switcherSuccessAt: after), held: true), "may be the refused token's own reading")
        #expect(v(E(ownFailing: true, ownPolledAt: since, switcherSuccessAt: after)), "newer than its own failure")
        #expect(!v(E(ownFailing: true, ownPolledAt: after.addingTimeInterval(1), switcherSuccessAt: after)),
                "older than its own failure")
        // A refused lane never vouches, nor the refused token, whoever read it.
        #expect(!v(E(in403Streak: true, ownSuccessAt: after, switcherSuccessAt: after)))
        #expect(!v(E(parked: true, in403Streak: true, ownSuccessAt: after, switcherSuccessAt: after)))
        #expect(!v(E(sameToken: true, ownSuccessAt: after, switcherSuccessAt: after)))
    }

    @Test("a no_sibling decline names its case: none, unstamped, refused, switcher_ok or no_fresh_reading (#482)")
    func noSiblingReasons() {
        typealias E = OAuthPoller.VouchEvidence
        let since = Date(timeIntervalSince1970: 1_000)
        func r(_ c: [E], read: Date? = nil, mayHold: Bool = false) -> OAuthPoller.NoSiblingReason {
            OAuthPoller.noSiblingReason(candidates: c, since: since,
                                        accountSwitcherReadingAt: read, switcherMayHoldRefusedToken: mayHold)
        }
        #expect(r([]) == .none)
        #expect(r([E(sameToken: true, switcherSuccessAt: since)]) == .none)
        // No other lane, but the switcher read the account since the streak
        // began with a token Pacer has no lane for.
        #expect(r([], read: since) == .unstamped)
        #expect(r([], read: since.addingTimeInterval(-1)) == .none, "read before the streak")
        #expect(r([], read: since, mayHold: true) == .none, "may be the refused token's own reading")
        #expect(r([E(in403Streak: true), E(parked: true, in403Streak: true)]) == .refused)
        #expect(r([E(in403Streak: true, switcherSuccessAt: since)]) == .refused)
        #expect(r([E(in403Streak: true), E(switcherSuccessAt: since)]) == .switcherOK)
        #expect(r([E(switcherSuccessAt: since.addingTimeInterval(-1))]) == .noFreshReading)
        #expect(r([E(in403Streak: true), E(ownSuccessAt: since.addingTimeInterval(-60))]) == .noFreshReading)
        #expect(OAuthPoller.NoSiblingReason.allCases.map(\.rawValue).sorted()
                == ["no_fresh_reading", "none", "refused", "switcher_ok", "unstamped"])
    }

    @Test("a switcher reading older than the sibling's own failed poll does not vouch; a newer one does (#482)")
    func switcherReadingBeforeTheSiblingsFailureDoesNotVouch() async throws {
        // tokA reads fine during tokB's streak, then cswap reads orgA, then
        // Pacer's own poll of tokA takes a 429: the newest word on tokA is
        // the failure, so cswap's earlier reading cannot vouch for tokB.
        let t = try Self.twoLanes(ForbiddenScript(
            ["tokA": [.okOrg("orgA"), .okOrg("orgA"), .retryAfter(7_200)],
             "tokB": [.okOrg("orgA"), .status(403, body: Self.accountRefusal)]]),
            configuration: Self.standAside)
        for _ in 0..<2 { _ = await t.poller.runOnce() }
        t.clock.advance(by: 1)
        _ = await t.poller.runOnce()                                   // tokA reads again
        #expect(await t.poller.runOnce() == .http(status: 403))         // tokB's streak begins
        t.clock.advance(by: 1)
        t.switcher.set(org: "orgA", fetchedAt: t.clock.now())
        await t.poller.ingestSwitcherCacheNow()
        t.clock.advance(by: 1)
        #expect(await t.poller.runOnce() == .rateLimited(retryAfter: 7_200), "tokA fails after the reading")
        for _ in 0..<4 { #expect(await t.poller.runOnce() == .http(status: 403)) }
        #expect(t.counts["oauth.lane_park_no_sibling.switcher_ok"] == 3)
        // cswap reads orgA again, after tokA's failure: that one vouches.
        t.clock.advance(by: 1)
        t.switcher.set(org: "orgA", fetchedAt: t.clock.now())
        await t.poller.ingestSwitcherCacheNow()
        #expect(await t.poller.runOnce() == .forbiddenParked)
    }

    /// orgA's lanes read usage at t0; then, every 301 s, cswap reads orgA a
    /// second before Pacer's loop runs one pass, as the app does: the lanes
    /// cswap polls with stand aside by the scheduler's own rules, not a 429.
    private static func loopPassesWithSwitcherReading(_ t: TwoLanes, passes: Int,
                                                      lanes: Int = 2) async -> [OAuthPoller.ScheduledPoll] {
        for _ in 0..<lanes { _ = await t.poller.runOnce() }
        var steps: [OAuthPoller.ScheduledPoll] = []
        for _ in 0..<passes {
            t.clock.advance(by: 301)
            t.switcher.set(org: "orgA", fetchedAt: t.clock.now().addingTimeInterval(-1))
            steps.append(await t.poller.runScheduledForTesting(activity: t.clock.now()))
        }
        return steps
    }

    @Test("the production shape: Pacer stands aside for cswap on the keychain token, and cswap's reading parks a refused held token (#482)")
    func standingAsideForTheSwitcherVouches() async throws {
        // tokA's own reading is from before tokB's streak and Pacer never
        // polls it again (cswap's schedule holds it); tokA has not failed.
        let t = try Self.twoLanes(ForbiddenScript(
            ["tokA": [.okOrg("orgA")],
             "tokB": [.okOrg("orgA"), .status(403, body: Self.accountRefusal)]]))
        let steps = await Self.loopPassesWithSwitcherReading(t, passes: 4)
        #expect(Array(steps.prefix(3)) == [.polled(.http(status: 403)), .polled(.http(status: 403)),
                                           .polled(.forbiddenParked)], "\(steps)")
        if case .wait = steps[3] {} else { Issue.record("nothing due once tokB is parked: \(steps[3])") }
        #expect(t.script.count(for: "tokA") == 1, "Pacer stood aside: tokA was polled only at the start")
        #expect(t.counts["oauth.lane_parked_403"] == 1)
        #expect(t.counts["oauth.lane_park_declined.no_sibling"] == 0)
    }

    /// A token Pacer saved in its pool under `label` at an earlier launch: a
    /// lane seeded from it keeps that label whatever source offers the token now.
    private static func savedInPool(_ t: TwoLanes, _ tokens: [String], as label: CredentialCandidate.Source) {
        t.pool.saveAll(tokens.map {
            StoredToken(credential: OAuthCredential(
                accessToken: $0, expiresAt: Date().addingTimeInterval(86_400 * 30), subscriptionType: nil),
                        source: label)
        })
    }

    @Test("the refused token is the switcher's live keychain token though its lane says held: cswap's reading does not vouch (#482, #494)")
    func switcherReadingCannotVouchForTheLiveKeychainTokenUnderAnotherLabel() async throws {
        // The pool from an earlier launch has tokA as `.held`; the keychain
        // now offers the same token, so the lane keeps that label. tokC is a
        // parked login cswap reads with, cooling. cswap's reading of orgA may
        // be tokA's own. (In the loop tokA now stands aside for cswap, so
        // `runOnce` polls it.)
        let t = try Self.twoLanes(ForbiddenScript(
            ["tokA": [.okOrg("orgA"), .okOrg("orgA"), .status(403, body: Self.accountRefusal)],
             "tokC": [.okOrg("orgA"), .retryAfter(7_200)]]),
            second: false, parked: ["tokC"], configuration: Self.standAside)
        Self.savedInPool(t, ["tokA"], as: .held)
        for _ in 0..<2 { _ = await t.poller.runOnce() }   // tokA, then tokC, read orgA
        t.clock.advance(by: 1)
        _ = await t.poller.runOnce()                       // tokA reads again
        #expect(await t.poller.runOnce() == .rateLimited(retryAfter: 7_200), "tokC cools")
        t.clock.advance(by: 1)
        #expect(await t.poller.runOnce() == .http(status: 403), "tokA's streak begins")
        t.clock.advance(by: 1)
        t.switcher.set(org: "orgA", fetchedAt: t.clock.now())
        await t.poller.ingestSwitcherCacheNow()
        for _ in 0..<6 { #expect(await t.poller.runOnce() != .forbiddenParked) }
        #expect(t.counts["oauth.poll_403.permission.held"] == 7, "tokA's lane is labelled held")
        let declined = t.counts["oauth.lane_park_declined.no_sibling"]
        #expect(declined == 5)
        #expect(t.counts["oauth.lane_park_no_sibling.switcher_ok"] == declined)
    }

    @Test("the refused token is one of cswap's parked logins though its lane says held: cswap's reading does not vouch (#482, #494)")
    func switcherReadingCannotVouchForAParkedTokenUnderAnotherLabel() async throws {
        // tokD was saved as `.held`; discovery now finds it among the parked
        // logins too. tokA (keychain) and tokC (parked) read once, then cool.
        let t = try Self.twoLanes(ForbiddenScript(
            ["tokA": [.okOrg("orgA"), .retryAfter(7_200)], "tokC": [.okOrg("orgA"), .retryAfter(7_200)],
             "tokD": [.okOrg("orgA"), .status(403, body: Self.accountRefusal)]]),
            second: false, parked: ["tokC", "tokD"], configuration: Self.standAside)
        Self.savedInPool(t, ["tokD"], as: .held)
        for _ in 0..<3 { _ = await t.poller.runOnce() }   // each reads orgA
        t.clock.advance(by: 1)
        #expect(await t.poller.runOnce() == .rateLimited(retryAfter: 7_200), "tokA cools")
        #expect(await t.poller.runOnce() == .http(status: 403), "tokD's streak begins")
        #expect(await t.poller.runOnce() == .rateLimited(retryAfter: 7_200), "tokC cools")
        t.clock.advance(by: 1)
        t.switcher.set(org: "orgA", fetchedAt: t.clock.now())
        await t.poller.ingestSwitcherCacheNow()
        for _ in 0..<6 { #expect(await t.poller.runOnce() != .forbiddenParked) }
        #expect(t.script.count(for: "tokD") == 8, "tokD kept being polled")
        #expect(t.counts["oauth.poll_403.permission.held"] == 7, "tokD's lane is labelled held")
        let declined = t.counts["oauth.lane_park_declined.no_sibling"]
        #expect(declined == 5)
        #expect(t.counts["oauth.lane_park_no_sibling.switcher_ok"] == declined)
    }

    // MARK: - Standing aside for the switcher goes by the token (#494)

    @Test("the switcher's token stands aside though its lane is labelled held or override (#494)",
          arguments: [CredentialCandidate.Source.held, .override])
    func switchersTokenStandsAsideUnderAnyLabel(label: CredentialCandidate.Source) async throws {
        // tokA, Claude Code's keychain token and so cswap's, was saved under
        // `label`; tokB is a held token cswap never uses.
        let t = try Self.twoLanes(ForbiddenScript(["tokA": [.okOrg("orgA")], "tokB": [.okOrg("orgA")]]))
        Self.savedInPool(t, ["tokA"], as: label)
        let steps = await Self.loopPassesWithSwitcherReading(t, passes: 6)
        #expect(t.script.count(for: "tokA") == 1, "tokA stood aside: polled only at the start (\(label))")
        #expect(t.script.count(for: "tokB") >= 4, "tokB is not cswap's: \(steps)")
    }

    @Test("with Claude Code's keychain unreadable, a keychain-labelled lane stands aside though cswap's logins were read (#494)")
    func aKeychainLabelStandsAsideWhenTheKeychainCannotBeRead() async throws {
        // tokA is the live token cswap polls with, saved in the pool as
        // `.keychain` at an earlier launch; this launch cannot read the
        // keychain, so no discovery finds it. tokB is a held token cswap
        // never uses.
        let t = try Self.twoLanes(ForbiddenScript(["tokA": [.okOrg("orgA")], "tokB": [.okOrg("orgA")]]),
                                  keychainReadable: false)
        Self.savedInPool(t, ["tokA"], as: .keychain)
        let steps = await Self.loopPassesWithSwitcherReading(t, passes: 6)
        #expect(t.script.count(for: "tokA") == 1, "tokA stood aside on its label: \(steps)")
        #expect(t.script.count(for: "tokB") >= 4, "tokB is not cswap's: \(steps)")
    }

    @Test("a keychain-labelled lane no source offers stands aside only when cswap's saved logins could not be read (#494)",
          arguments: [true, false])
    func aKeychainLabelStandsAsideOnlyWhenTheLoginsWereNotRead(loginsRead: Bool) async throws {
        // tokX was the keychain token at an earlier launch; neither the
        // keychain (now tokA) nor the parked logins offer it. With cswap's
        // saved logins read, cswap does not have it: Claude Code replaced it.
        // Without them it may be the token cswap switched away from, still
        // valid and still polled by cswap, and its label is the evidence left.
        let t = try Self.twoLanes(ForbiddenScript(
            ["tokA": [.okOrg("orgA")], "tokB": [.okOrg("orgA")], "tokX": [.okOrg("orgA")]]),
            switcherLoginsRead: loginsRead)
        Self.savedInPool(t, ["tokX"], as: .keychain)
        let steps = await Self.loopPassesWithSwitcherReading(t, passes: 6, lanes: 3)
        #expect(t.script.count(for: "tokA") == 1, "tokA, cswap's live token, stood aside")
        if loginsRead {
            #expect(t.script.count(for: "tokX") >= 3, "tokX is polled though labelled keychain: \(steps)")
        } else {
            #expect(t.script.count(for: "tokX") == 1, "tokX stood aside on its label: \(steps)")
            #expect(t.script.count(for: "tokB") >= 4, "tokB, held, is not cswap's: \(steps)")
        }
    }

    @Test("no other lane, but cswap reads the account with a token Pacer has no lane for: unstamped (#482)")
    func switcherReadingWithNoLaneToCarryIt() async throws {
        // The keychain token is rejected (401) and dropped, so orgA's only
        // lane is tokB (held). cswap reads orgA with a token of its own, which
        // no lane carries.
        let t = try Self.twoLanes(ForbiddenScript(
            ["tokA": [.status(401)],
             "tokB": [.okOrg("orgA"), .status(403, body: Self.accountRefusal)]]))
        let steps = await Self.loopPassesWithSwitcherReading(t, passes: 6)
        #expect(await t.poller.snapshot().laneCount == 1)
        #expect(steps.allSatisfy { $0 == .polled(.http(status: 403)) }, "\(steps)")
        let declined = t.counts["oauth.lane_park_declined.no_sibling"]
        #expect(declined == 4)
        #expect(t.counts["oauth.lane_park_no_sibling.unstamped"] == declined)
    }

    @Test("a 403 is counted by body class and token source")
    func forbiddenBodyClasses() async throws {
        #expect(OAuthPoller.forbiddenBodyClass(body: Self.scopeRefusal) == "scope")
        #expect(OAuthPoller.forbiddenBodyClass(body: Self.accountRefusal) == "permission")
        #expect(OAuthPoller.forbiddenBodyClass(body: "<html>blocked</html>") == "edge")
        #expect(OAuthPoller.forbiddenBodyClass(body: "{}") == "unknown")
        // On a poll: the keychain token gets a scope refusal, the held one `{}`,
        // taking turns a second apart.
        let t = try Self.twoLanes(ForbiddenScript(
            ["tokA": [.status(403, body: Self.scopeRefusal)], "tokB": [.status(403)]]))
        for _ in 0..<4 {
            _ = await t.poller.runOnce()
            t.clock.advance(by: 1)
        }
        #expect(t.counts.under("oauth.poll_403.") == ["oauth.poll_403.scope.keychain": 2,
                                                       "oauth.poll_403.unknown.held": 2])
        #expect(t.counts["oauth.poll.403"] == 4, "the split adds up to the total")
    }

    // MARK: - An account refused on every lane backs off by its streak's age (#482)

    private static let hour: TimeInterval = 3_600

    /// orgA's keychain token (tokA) reads fine; orgB's two lanes (tokB held,
    /// tokC a parked login) read once and are then refused, both of them, so
    /// no lane of orgB can vouch for the other (`no_sibling.refused`). The
    /// real cooling (5 min doubling to the 1 h cap). orgA is the active
    /// account, unless `orgBActive` switches to orgB after the first readings.
    /// `onlyLane` leaves tokC out: tokB is then orgB's only lane, refused
    /// with no other lane to be refused too (`no_sibling.none`).
    private static func orgBRefusedEverywhere(
        orgBActive: Bool = false, tokC: [ForbiddenScript.Step]? = nil, onlyLane: Bool = false
    ) async throws -> TwoLanes {
        let refused: [ForbiddenScript.Step] = [.okOrg("orgB"), .status(403, body: Self.accountRefusal)]
        let t = try Self.twoLanes(ForbiddenScript(
            ["tokA": [.okOrg("orgA")], "tokB": refused, "tokC": tokC ?? refused]),
            parked: onlyLane ? [] : ["tokC"], configuration: .init())
        // tokA (so orgA is active), tokB, then tokC.
        for _ in 0..<(onlyLane ? 2 : 3) { _ = await t.poller.runOnce() }
        if orgBActive { await t.poller.setActiveAccount(id: "orgB") }
        return t
    }

    /// What some loop passes did: when each watched token was polled, and
    /// every pass's result.
    private struct Passes {
        var at: [String: [Date]] = [:]
        var steps: [OAuthPoller.ScheduledPoll] = []
        func times(_ token: String) -> [Date] { at[token] ?? [] }
    }

    /// Loop passes `step` apart, idle, for `duration` (or until `stop` says
    /// so after a pass), as the app runs them: the scheduler picks every poll.
    /// `beforeEach` runs after the clock moves, before each pass.
    private static func passes(
        _ tokens: [String], _ t: TwoLanes, poller: OAuthPoller? = nil, for duration: TimeInterval,
        step: TimeInterval = 120, stop: (Passes) -> Bool = { _ in false }, beforeEach: () -> Void = {}
    ) async -> Passes {
        let poller = poller ?? t.poller
        var out = Passes()
        var elapsed: TimeInterval = 0
        while elapsed < duration {
            t.clock.advance(by: step)
            elapsed += step
            beforeEach()
            let before = tokens.map { t.script.count(for: $0) }
            out.steps.append(await poller.runScheduledForTesting(activity: nil))
            for (i, token) in tokens.enumerated() where t.script.count(for: token) > before[i] {
                out.at[token, default: []].append(t.clock.now())
            }
            if stop(out) { break }
        }
        return out
    }

    private static func gaps(_ times: [Date]) -> [TimeInterval] {
        zip(times, times.dropFirst()).map { $1.timeIntervalSince($0) }
    }

    // MARK: - What a lane's cooldown follows (#500)

    /// Why `account`'s feed waits, as the dashboard decides it from the lanes.
    private static func stallCause(_ poller: OAuthPoller, account: String, at now: Date) async -> LaneStallCause? {
        LaneStallCause.decide(lanes: await poller.laneStatusesForTesting().filter { $0.accountKey == account },
                              now: now)
    }

    @Test("an active account's lane cooling after a 403 reads as refused; after a 429 as cooling (#500)")
    func activeAccountsRefusalReadsAsRefused() async throws {
        // orgA is the only account, so the active one. tokA is refused once,
        // then rate-limited; tokB reads fine throughout.
        let t = try Self.twoLanes(ForbiddenScript(
            ["tokA": [.okOrg("orgA"), .status(403, body: Self.accountRefusal), .retryAfter(60)],
             "tokB": [.okOrg("orgA")]]),
            configuration: .init())
        for _ in 0..<2 { _ = await t.poller.runOnce() }
        #expect(await t.poller.snapshot().activeAccountKey == "orgA")
        t.clock.advance(by: 1)
        #expect(await t.poller.runOnce() == .http(status: 403))
        let refusedLane = await t.poller.laneStatusesForTesting().first { $0.id == OAuthPoller.laneId("tokA") }
        #expect(refusedLane?.coolingAfterRefusal == true)
        #expect(refusedLane?.refusedReason == nil, "one 403: no park")
        #expect(await Self.stallCause(t.poller, account: "orgA", at: t.clock.now())
                == .refused(retryAt: t.clock.now().addingTimeInterval(300)))
        // Past the cooling: tokB reads, then tokA is answered 429.
        t.clock.advance(by: 301)
        _ = await t.poller.runOnce()
        #expect(await t.poller.runOnce() == .rateLimited(retryAfter: 60))
        #expect(await Self.stallCause(t.poller, account: "orgA", at: t.clock.now())
                == .coolingDown(retryAt: t.clock.now().addingTimeInterval(600)))
    }

    @Test("an account refused on every lane, or on its only one, reads as refused at every wait, backed off or not, active or not (#500, #482)",
          arguments: [false, true], [false, true])
    func refusedEverywhereReadsAsRefusedThroughout(orgBActive: Bool, onlyLane: Bool) async throws {
        let t = try await Self.orgBRefusedEverywhere(orgBActive: orgBActive, onlyLane: onlyLane)
        var waits = 0
        for _ in 0..<(10 * 30) {   // 10 h of passes, 2 min apart
            t.clock.advance(by: 120)
            _ = await t.poller.runScheduledForTesting(activity: nil)
            guard let cause = await Self.stallCause(t.poller, account: "orgB", at: t.clock.now()) else { continue }
            waits += 1
            if case .refused = cause {} else {
                Issue.record("orgB read as \(cause) at \(t.clock.now())"); break
            }
        }
        #expect(waits > 200, "orgB was waiting on a refusal for most of the 10 h: \(waits) passes")
    }

    @Test("a park restored after a relaunch still reads as refused (#500)")
    func aRestoredParkReadsAsRefused() async throws {
        let t = try Self.twoLanes(ForbiddenScript(["tokA": [.ok, .status(403)], "tokB": [.ok]]))
        for _ in 0..<7 { _ = await t.poller.runOnce() }
        let relaunched = t.relaunch()
        let restored = await relaunched.laneStatusesForTesting().first { $0.id == OAuthPoller.laneId("tokA") }
        #expect(restored?.refusedReason != nil)
        #expect(restored?.coolingAfterRefusal == true)
    }

    @Test("a refused-everywhere backoff is a quarter of the streak's age, between 1 h and 6 h (#482)")
    func refusalBackoffTable() {
        let h = Self.hour
        let table: [(age: TimeInterval, wait: TimeInterval)] =
            [(0, h), (3 * h, h), (8 * h, 2 * h), (20 * h, 5 * h), (48 * h, 6 * h)]
        for row in table {
            #expect(OAuthPoller.refusalBackoff(streakAge: row.age) == row.wait, "a streak of \(row.age / h) h")
        }
        #expect([h, 1.9 * h, 2 * h, 3.9 * h, 4 * h, 5.9 * h, 6 * h].map(OAuthPoller.refusalBackoffBand)
                == ["1h", "1h", "2h", "2h", "4h", "4h", "6h"])
        #expect(OAuthPoller.refusalBackoffMax == OAuthPoller.forbidden403Backoff, "never longer than a park")
    }

    @Test("a non-active account refused on every lane waits a quarter of the refusal's age between retries: fewer polls over a day (#482)")
    func refusedEverywhereBacksOff() async throws {
        let backedOff = try await Self.orgBRefusedEverywhere()
        let day = await Self.passes(["tokB", "tokC"], backedOff, for: 24 * Self.hour)
        let exempt = try await Self.orgBRefusedEverywhere(orgBActive: true)
        let exemptDay = await Self.passes(["tokB", "tokC"], exempt, for: 24 * Self.hour)
        for token in ["tokB", "tokC"] {
            #expect(day.times(token).count < exemptDay.times(token).count - 8, "\(token): \(day.times(token).count) polls")
            #expect(day.times(token).count >= 4, "\(token) still takes its turn at the account's slots")
        }
        // The account backs off, not each token: its retries, whichever token
        // is due, one a slot. The 1st and 2nd 403 on each token cool as always
        // (5, then 10 min), and the 3rd on tokB backs the account off. From
        // then on each wait is the rule's for the account's age, counted from
        // the first refusal, give or take a loop pass and the sweep's spacing.
        let account = (day.times("tokB") + day.times("tokC")).sorted()
        guard let start = account.first, account.count > 6 else {
            Issue.record("orgB polled \(account.count) times"); return
        }
        for (i, gap) in Self.gaps(account).enumerated() where i >= 4 {
            let want = OAuthPoller.refusalBackoff(streakAge: account[i].timeIntervalSince(start))
            #expect(gap >= want && gap <= want + 600, "account wait \(i): \(Int(gap / 60)) min, rule \(Int(want / 60))")
        }
        #expect(Self.gaps(account).max() ?? 0 >= 4 * Self.hour, "reached the longer waits")
        #expect(backedOff.counts["oauth.lane_backoff.active_exempt"] == 0)
    }

    @Test("an account whose only lane is refused backs off as one refused on every lane does, unless it is in use (#482)")
    func anAccountsOnlyRefusedLaneBacksOff() async throws {
        let backedOff = try await Self.orgBRefusedEverywhere(onlyLane: true)
        let day = await Self.passes(["tokB"], backedOff, for: 24 * Self.hour)
        let exempt = try await Self.orgBRefusedEverywhere(orgBActive: true, onlyLane: true)
        let exemptDay = await Self.passes(["tokB"], exempt, for: 24 * Self.hour)
        let times = day.times("tokB")
        // In use: hourly retries all day, as before.
        let exemptGaps = Self.gaps(exemptDay.times("tokB"))
        #expect(exemptDay.times("tokB").count >= 24, "in use: \(exemptDay.times("tokB").count) polls")
        #expect(exemptGaps.allSatisfy { $0 <= Self.hour + 600 }, "in use: \(exemptGaps.map { Int($0 / 60) }) min")
        // Not in use: a quarter of the streak's age between retries.
        #expect(times.count < exemptDay.times("tokB").count - 8, "not in use: \(times.count) polls")
        guard let start = times.first, times.count > 4 else {
            Issue.record("tokB polled \(times.count) times"); return
        }
        for (i, gap) in Self.gaps(times).enumerated() where i >= 2 {
            let want = OAuthPoller.refusalBackoff(streakAge: times[i].timeIntervalSince(start))
            #expect(gap >= want && gap <= want + 600, "wait \(i): \(Int(gap / 60)) min, rule \(Int(want / 60))")
        }
        #expect(Self.gaps(times).max() ?? 0 >= 4 * Self.hour, "reached the longer waits")
        // Counted as the backoff of a `no_sibling.none` decline, one per reschedule.
        let declined = backedOff.counts["oauth.lane_park_no_sibling.none"]
        #expect(declined > 0)
        #expect(backedOff.counts["oauth.lane_park_no_sibling.refused"] == 0)
        #expect(backedOff.counts.under("oauth.lane_backoff.").values.reduce(0, +) == declined)
        #expect(backedOff.counts["oauth.lane_backoff.active_exempt"] == 0)
        #expect(exempt.counts["oauth.lane_backoff.active_exempt"] == exempt.counts["oauth.lane_park_no_sibling.none"])
        #expect(backedOff.counts["oauth.lane_parked_403"] == 0, "an account's only lane is never parked")
    }

    @Test("which no_sibling cases are an account refused on every lane (#482)")
    func whichCasesAreRefusedOnEveryLane() {
        let onEvery = OAuthPoller.NoSiblingReason.allCases.filter(OAuthPoller.refusedOnEveryLane)
        #expect(onEvery.map(\.rawValue).sorted() == ["none", "refused"])
    }

    @Test("the active account refused on every lane keeps hourly retries (#482)")
    func activeAccountRefusedEverywhereStaysHourly() async throws {
        let t = try await Self.orgBRefusedEverywhere(orgBActive: true)
        let day = await Self.passes(["tokB", "tokC"], t, for: 24 * Self.hour)
        for token in ["tokB", "tokC"] {
            let gaps = Self.gaps(day.times(token))
            #expect(day.times(token).count >= 24, "\(token): \(day.times(token).count) polls")
            #expect(gaps.allSatisfy { $0 <= Self.hour + 600 }, "\(token): \(gaps.map { Int($0 / 60) }) min")
        }
        #expect(t.counts.under("oauth.lane_backoff.").keys.sorted() == ["oauth.lane_backoff.active_exempt"])
    }

    @Test("switching to an account that is backed off brings its retries back to the hour (#482)")
    func switchingToABackedOffAccountLiftsItsBackoff() async throws {
        let t = try await Self.orgBRefusedEverywhere()
        let before = await Self.passes(["tokB", "tokC"], t, for: 30 * Self.hour)
        await t.poller.setActiveAccount(id: "orgB")
        let switchedAt = t.clock.now()
        // Lifted by the switch itself, before any pass: back to ordinary cooling.
        for token in ["tokB", "tokC"] {
            guard let last = before.times(token).last else { continue }
            let until = await t.poller.cooldownUntilForTesting(token: token)
            #expect(until.map { $0 <= last.addingTimeInterval(Self.hour) } ?? false,
                    "\(token) waits until \(String(describing: until)), its last poll was \(last)")
        }
        let after = await Self.passes(["tokB", "tokC"], t, for: 2 * Self.hour)
        for token in ["tokB", "tokC"] {
            guard let last = before.times(token).last, let next = after.times(token).first else {
                Issue.record("\(token) not polled after the switch"); continue
            }
            // Due again an hour after its last poll (or at once), give or take
            // the active account's idle cadence, which now spaces the two.
            #expect(next.timeIntervalSince(max(switchedAt, last.addingTimeInterval(Self.hour))) <= 900,
                    "\(token): retried \(Int(next.timeIntervalSince(last) / 60)) min after its last poll")
        }
        #expect(t.counts["oauth.lane_backoff.active_exempt"] > 0)
    }

    @Test("a good reading ends the account's backoff: a new refusal starts a young one, not the old 6 h (#482)")
    func recoveryResetsTheBackoff() async throws {
        let t = try await Self.orgBRefusedEverywhere()
        _ = await Self.passes(["tokB", "tokC"], t, for: 30 * Self.hour)   // waits are 6 h now
        #expect(await t.poller.accountRefusalForTesting("orgB") != nil)
        // Each token reads once more, then is refused again.
        let again: [ForbiddenScript.Step] = [.okOrg("orgB"), .status(403, body: Self.accountRefusal)]
        t.script.set("tokB", again)
        t.script.set("tokC", again)
        let after = await Self.passes(["tokB", "tokC"], t, for: 8 * Self.hour)
        let account = (after.times("tokB") + after.times("tokC")).sorted()
        guard account.count >= 6, let read = account.first else {
            Issue.record("orgB polled \(account.count) times"); return
        }
        // The read, the other token lifted and read too, then a new refusal:
        // three 403s on the first token within the ordinary cooling, and from
        // then on the young refusal's waits (an hour), not 6 h.
        let young = Self.gaps(account.filter { $0.timeIntervalSince(read) <= 4 * Self.hour })
        #expect(account[4].timeIntervalSince(read) <= 45 * 60, "\(young.map { Int($0 / 60) }) min")
        #expect(young.count >= 6 && young.allSatisfy { $0 <= Self.hour + 600 }, "\(young.map { Int($0 / 60) }) min")
        let bands = t.counts.under("oauth.lane_backoff.")
        #expect(bands["oauth.lane_backoff.6h"] ?? 0 > 0, "backed off to 6 h before the read")
        // Backing off again, from the new refusal.
        let refusal = await t.poller.accountRefusalForTesting("orgB")
        #expect(refusal.map { $0.since > read } ?? false, "a new refusal: \(String(describing: refusal))")
    }

    @Test("a good reading on one lane lifts the other lanes' backoff, which then park beside it (#482)")
    func aSiblingsReadingLiftsTheBackoff() async throws {
        let t = try await Self.orgBRefusedEverywhere()
        _ = await Self.passes(["tokB", "tokC"], t, for: 30 * Self.hour)   // the account waits 6 h now
        // Run until a slot has just been taken: both tokens then wait hours.
        let toSlot = await Self.passes(["tokB", "tokC"], t, for: 7 * Self.hour) {
            !$0.times("tokB").isEmpty || !$0.times("tokC").isEmpty
        }
        guard let slot = (toSlot.times("tokB") + toSlot.times("tokC")).first else {
            Issue.record("no slot within 7 h"); return
        }
        t.clock.advance(by: Self.hour)
        // tokB reads fine when tested by hand, well inside the account's wait.
        t.script.set("tokB", [.okOrg("orgB")])
        #expect(await t.poller.testLane(id: OAuthPoller.laneId("tokB")) == .otherAccount(org: "orgB"))
        let read = t.clock.now()
        #expect(read.timeIntervalSince(slot) < OAuthPoller.refusalBackoffMax - Self.hour)
        #expect(await t.poller.accountRefusalForTesting("orgB") == nil, "the account no longer backs off")
        let after = await Self.passes(["tokC"], t, for: 2 * Self.hour)
        guard let nextC = after.times("tokC").first else {
            Issue.record("tokC not retried after tokB's reading"); return
        }
        #expect(nextC.timeIntervalSince(read) <= 900,
                "tokC retried \(Int(nextC.timeIntervalSince(read) / 60)) min after tokB's reading")
        #expect(after.steps.contains(.polled(.forbiddenParked)), "tokB vouches: tokC alone is refused")
        #expect(t.counts["oauth.lane_parked_403"] == 1)
    }

    @Test("an account counts as active when it is the login's, a client is active on it, or there is any doubt (#482)")
    func whatCountsAsActive() {
        func active(_ org: String?, _ key: String?, clients: Set<String> = []) -> Bool {
            OAuthPoller.countsAsActive(org: org, activeKey: key, clientAccounts: clients)
        }
        #expect(active("orgA", "orgA"), "the signed-in login's account")
        #expect(active("orgB", "orgA", clients: ["orgB"]), "a client is active on it")
        #expect(!active("orgB", "orgA"))
        #expect(!active("orgB", "orgA", clients: ["orgC"]))
        // A doubt keeps the hourly retry.
        #expect(active("orgB", nil), "no active account known yet")
        #expect(active("orgB", Account.defaultKey), "an active account the server never named")
        #expect(active(nil, "orgA"), "a lane with no org")
    }

    @Test("an account the server never names, refused on every lane, keeps hourly retries: a doubt counts as active (#482)")
    func headerlessAccountRefusedEverywhereStaysHourly() async throws {
        // No organization header on any reading: the active account is
        // `Account.defaultKey` and no lane has an org.
        let refused: [ForbiddenScript.Step] = [.ok, .status(403, body: Self.accountRefusal)]
        let t = try Self.twoLanes(ForbiddenScript(["tokA": refused, "tokB": refused, "tokC": refused]),
                                  parked: ["tokC"], configuration: .init())
        for _ in 0..<3 { _ = await t.poller.runOnce() }
        #expect(await t.poller.snapshot().activeAccountKey == Account.defaultKey)
        let day = await Self.passes(["tokA", "tokB", "tokC"], t, for: 24 * Self.hour)
        for token in ["tokA", "tokB", "tokC"] {
            let gaps = Self.gaps(day.times(token))
            #expect(day.times(token).count >= 24, "\(token): \(day.times(token).count) polls")
            #expect(gaps.allSatisfy { $0 <= Self.hour + 900 }, "\(token): \(gaps.map { Int($0 / 60) }) min")
        }
        #expect(t.counts["oauth.lane_park_no_sibling.refused"] > 0)
        #expect(t.counts.under("oauth.lane_backoff.").keys.sorted() == ["oauth.lane_backoff.active_exempt"])
    }

    @Test("an account a Claude Desktop is active on is exempt while it is, and backs off once it is not (#482)")
    func anAccountWithAnActiveClientStaysHourly() async throws {
        let t = try await Self.orgBRefusedEverywhere()
        let start = t.clock.now()
        let inUse = start.addingTimeInterval(12 * Self.hour)
        // Desktop works on orgB for 12 h (its activity keeps the 30 minutes
        // fresh), then stops; orgA stays the login throughout.
        let day = await Self.passes(["tokB", "tokC"], t, for: 24 * Self.hour, beforeEach: {
            if t.clock.now() < inUse { t.clients.desktop(on: "orgB", lastSeenAt: t.clock.now()) }
        })
        for token in ["tokB", "tokC"] {
            let times = day.times(token)
            let whileInUse = zip(times, times.dropFirst()).filter { $0.0 < inUse }.map { $1.timeIntervalSince($0) }
            #expect(whileInUse.allSatisfy { $0 <= Self.hour + 600 },
                    "\(token) while Desktop is active: \(whileInUse.map { Int($0 / 60) }) min")
            let later = zip(times, times.dropFirst())
                .filter { $0.0 >= inUse.addingTimeInterval(AccountClients.activeWindow) }
                .map { $1.timeIntervalSince($0) }
            #expect(later.contains { $0 > 2 * Self.hour }, "\(token) afterwards: \(later.map { Int($0 / 60) }) min")
        }
        #expect(t.counts["oauth.lane_backoff.active_exempt"] > 0)
        #expect(t.counts["oauth.lane_backoff.4h"] > 0, "backed off by the streak's age once Desktop stopped")
    }

    @Test("a client that becomes active on a backed-off account lifts its backoff at once (#482)")
    func aClientBecomingActiveLiftsTheBackoff() async throws {
        // Told by the scan (`activeAccountsChanged`), and on the loop's next
        // pass without it.
        for told in [true, false] {
            let t = try await Self.orgBRefusedEverywhere()
            let before = await Self.passes(["tokB", "tokC"], t, for: 30 * Self.hour)   // waits are 6 h
            let appeared = t.clock.now()
            t.clients.desktop(on: "orgB", lastSeenAt: appeared)
            if told { #expect(await t.poller.activeAccountsChanged() == 2, "both of orgB's lanes") }
            let after = await Self.passes(["tokB", "tokC"], t, for: 2 * Self.hour)
            for token in ["tokB", "tokC"] {
                guard let last = before.times(token).last, let next = after.times(token).first else {
                    Issue.record("\(token) not polled after Desktop appeared (told: \(told))"); continue
                }
                #expect(next.timeIntervalSince(max(appeared, last.addingTimeInterval(Self.hour))) <= 600,
                        "\(token) retried \(Int(next.timeIntervalSince(last) / 60)) min after its last poll")
            }
        }
    }

    @Test("a manual Test that is refused keeps a backed-off lane's wait, as it keeps a park (#482)")
    func aRefusedManualTestKeepsTheBackoff() async throws {
        let t = try await Self.orgBRefusedEverywhere()
        _ = await Self.passes(["tokB", "tokC"], t, for: 30 * Self.hour)
        // Run until tokB is polled: it now waits 6 h.
        let toB = await Self.passes(["tokB"], t, for: 7 * Self.hour) { !$0.times("tokB").isEmpty }
        #expect(toB.times("tokB").count == 1)
        #expect(await t.poller.testLane(id: OAuthPoller.laneId("tokB")) == .failure(reason: "Server returned HTTP 403."))
        let after = await Self.passes(["tokB"], t, for: 3 * Self.hour)
        #expect(after.times("tokB").isEmpty, "tokB still waits out its backoff")
    }

    @Test("a refused lane of a non-active account that a sibling vouches for still parks, with no backoff (#482)")
    func aLaneThatCanParkStillParks() async throws {
        let t = try await Self.orgBRefusedEverywhere(tokC: [.okOrg("orgB")])
        let run = await Self.passes(["tokB"], t, for: 6 * Self.hour)
        #expect(run.steps.contains(.polled(.forbiddenParked)))
        #expect(run.times("tokB").count == OAuthPoller.forbidden403ParkAfter, "parked for 6 h after its 3rd 403")
        #expect(t.counts["oauth.lane_parked_403"] == 1)
        #expect(t.counts.under("oauth.lane_backoff.").isEmpty)
    }

    @Test("each backoff is counted by the band of its wait, one per refused-everywhere reschedule (#482)")
    func backoffCounters() async throws {
        let t = try await Self.orgBRefusedEverywhere()
        _ = await Self.passes(["tokB", "tokC"], t, for: 30 * Self.hour)
        let counted = t.counts.under("oauth.lane_backoff.")
        #expect(counted.keys.sorted() == ["oauth.lane_backoff.1h", "oauth.lane_backoff.2h",
                                          "oauth.lane_backoff.4h", "oauth.lane_backoff.6h"], "\(counted)")
        #expect(counted.values.reduce(0, +) == t.counts["oauth.lane_park_no_sibling.refused"],
                "one per refused-everywhere decline")
        // The active account's are counted as exempt instead, one each.
        let exempt = try await Self.orgBRefusedEverywhere(orgBActive: true)
        _ = await Self.passes(["tokB", "tokC"], exempt, for: 6 * Self.hour)
        #expect(exempt.counts["oauth.lane_backoff.active_exempt"] > 0)
        #expect(exempt.counts["oauth.lane_backoff.active_exempt"]
                == exempt.counts["oauth.lane_park_no_sibling.refused"])
    }

    @Test("a backed-off account survives a relaunch: no lane is taken for a park, none is polled before the slot, and the age carries on (#482)")
    func backoffSurvivesARelaunch() async throws {
        let t = try await Self.orgBRefusedEverywhere()
        let before = await Self.passes(["tokB", "tokC"], t, for: 30 * Self.hour)
        guard let saved = await t.poller.accountRefusalForTesting("orgB") else {
            Issue.record("orgB does not back off after 30 h"); return
        }
        let meta = OAuthPoller.readLaneMeta(container: t.container)
        #expect(meta.refusals["orgB"] == saved, "saved beside the lanes")
        #expect(meta.meta.values.allSatisfy { $0.sourceRaw != OAuthPoller.AccountRefusal.metaSource },
                "never read back as a lane")
        for token in ["tokB", "tokC"] {
            let m = meta.meta[OAuthPoller.laneId(token)]
            #expect(m?.cooldownUntil != nil)
            #expect(!OAuthPoller.persistedMetaIsPark(lastPolledAt: m?.lastPolledAt, cooldownUntil: m?.cooldownUntil,
                                                     cooldownMax: t.configuration.laneCooldownMax),
                    "\(token) is saved as ordinary cooling")
        }
        let relaunched = t.relaunch()
        #expect(await relaunched.accountRefusalForTesting("orgB") == saved)
        let relaunchedAt = t.clock.now()
        let after = await Self.passes(["tokB", "tokC"], t, poller: relaunched, for: 14 * Self.hour)
        #expect(!after.steps.contains(.polled(.forbiddenParked)))
        let account = (after.times("tokB") + after.times("tokC")).sorted()
        guard let first = account.first, account.count >= 2 else {
            Issue.record("orgB polled \(account.count) times in 14 h after the relaunch"); return
        }
        // Nothing before the slot the last launch set, then the slot's one poll.
        #expect(first >= saved.retryAt && first.timeIntervalSince(saved.retryAt) <= 600,
                "first retry \(Int(first.timeIntervalSince(relaunchedAt) / 60)) min after the relaunch")
        // That refusal is the account's, 30 h old: 6 h to the next, not the
        // hour a new streak would start at.
        #expect(account[1].timeIntervalSince(first) >= OAuthPoller.refusalBackoffMax,
                "\(Self.gaps(account).map { Int($0 / 60) }) min")
        #expect(account.count <= 3, "\(account.count) refused polls in 14 h")
        guard let lastBefore = (before.times("tokB") + before.times("tokC")).max() else { return }
        #expect(first.timeIntervalSince(lastBefore) >= OAuthPoller.refusalBackoffMax - 600)
    }

    // MARK: - The account backs off, whichever token (#482)

    /// orgA's keychain token (tokA) reads fine; orgB is one Claude Desktop
    /// login (`loginB`), whose token deskA read once and is then refused.
    /// Its fresh tokens (deskB, deskC, …) are refused from their first poll,
    /// or as `fresh` scripts them. Real cooling. Returns once orgB backs off.
    private static let loginB = "client-1:acct-b:https://api.anthropic.com:user:inference user:profile"
    private static let freshDesktopTokens = ["deskB", "deskC", "deskD", "deskE", "deskF", "deskG", "deskH",
                                             "deskI", "deskJ", "deskK", "deskL", "deskM", "deskN"]

    private static func orgBDesktopBacksOff(
        fresh: [ForbiddenScript.Step] = [.status(403, body: OAuthPollerTests.accountRefusal)]
    ) async throws -> (t: TwoLanes, desktop: DesktopBox) {
        let desktop = DesktopBox()
        desktop.set(loginB, "deskA")
        var steps: [String: [ForbiddenScript.Step]] = [
            "tokA": [.okOrg("orgA")], "deskA": [.okOrg("orgB"), .status(403, body: Self.accountRefusal)]]
        for token in freshDesktopTokens { steps[token] = fresh }
        let t = try Self.twoLanes(ForbiddenScript(steps), second: false, configuration: .init(), desktop: desktop)
        for _ in 0..<2 { _ = await t.poller.runOnce() }   // tokA, so orgA is active; then deskA
        #expect(await t.poller.snapshot().activeAccountKey == "orgA")
        _ = await Self.passes(["deskA"], t, for: 40 * 60)   // its 403s: 5, 10 min, then the backoff
        #expect(await t.poller.accountRefusalForTesting("orgB") != nil, "orgB backs off")
        return (t, desktop)
    }

    @Test("a fresh Desktop token of an account that backs off waits for the account's slot, not polled at once (#482)")
    func aFreshTokenInheritsTheBackoff() async throws {
        let (t, desktop) = try await Self.orgBDesktopBacksOff()
        guard let slot = await t.poller.accountRefusalForTesting("orgB")?.retryAt else { return }
        #expect(slot > t.clock.now().addingTimeInterval(15 * 60))
        // Desktop is issued a fresh token for the same login.
        desktop.set(Self.loginB, "deskB")
        await t.poller.rediscoverTokens()
        #expect(await t.poller.cooldownUntilForTesting(token: "deskB") == slot, "held to the account's slot")
        #expect(t.counts["oauth.lane_backoff_inherited"] == 1)
        let beforeSlot = await Self.passes(["deskA", "deskB"], t, for: 2 * Self.hour) {
            _ in t.clock.now().addingTimeInterval(120) >= slot   // the last pass before the slot
        }
        #expect(beforeSlot.times("deskB").isEmpty, "the fresh token is not polled before the slot")
        #expect(beforeSlot.times("deskA").isEmpty)
        // At the slot the account is tried once, by one of its tokens, and the
        // refusal's wait is the account's: never the 5 min a new streak starts at.
        let atSlot = await Self.passes(["deskA", "deskB"], t, for: 1.5 * Self.hour)
        let account = (atSlot.times("deskA") + atSlot.times("deskB")).sorted()
        guard let first = account.first else { Issue.record("orgB not retried at its slot"); return }
        #expect(first >= slot && first.timeIntervalSince(slot) <= 15 * 60)
        #expect(account.count == 2 && account[1].timeIntervalSince(first) >= OAuthPoller.refusalBackoffMin,
                "\(account.count) polls, \(Self.gaps(account).map { Int($0 / 60) }) min apart")
        #expect(t.counts["oauth.lane_parked_403"] == 0, "the account's refusal, not the token's: no park")
        #expect(t.counts["oauth.lane_backoff.active_exempt"] == 0)
    }

    @Test("an account's backoff grows to the 6 h cap across Desktop's fresh tokens: about 4 refused polls a day (#482)")
    func theBackoffGrowsAcrossTokenRotations() async throws {
        let (t, desktop) = try await Self.orgBDesktopBacksOff()
        guard let since = await t.poller.accountRefusalForTesting("orgB")?.since else { return }
        let tokens = ["deskA"] + Self.freshDesktopTokens
        // Two days with a fresh token every 4 h, each refused from its first poll.
        var issued: [String: Date] = [:]
        var next = 0
        let run = await Self.passes(tokens, t, for: 48 * Self.hour, beforeEach: {
            let due = Int(t.clock.now().timeIntervalSince(since) / (4 * Self.hour))
            if due > next, next < Self.freshDesktopTokens.count {
                let token = Self.freshDesktopTokens[next]
                desktop.set(Self.loginB, token)
                issued[token] = t.clock.now()
                next = due
            }
        })
        #expect(issued.count >= 10, "Desktop issued \(issued.count) tokens")
        let account = tokens.flatMap { run.times($0) }.sorted()
        // Each wait is the rule's for the account's age, whichever token is
        // tried: a fresh token never restarts it.
        for (i, gap) in Self.gaps(account).enumerated() {
            let want = OAuthPoller.refusalBackoff(streakAge: account[i].timeIntervalSince(since))
            #expect(gap >= want - 60 && gap <= want + 900,
                    "account wait \(i): \(Int(gap / 60)) min, rule \(Int(want / 60))")
        }
        #expect(Self.gaps(account).suffix(3).allSatisfy { $0 >= OAuthPoller.refusalBackoffMax - 60 }, "at the cap")
        // At the cap: a refused poll every 6 h.
        let lastDay = account.filter { t.clock.now().timeIntervalSince($0) <= 24 * Self.hour }
        #expect(lastDay.count <= 5, "\(lastDay.count) refused polls in the last 24 h")
        // No fresh token was polled before the account's slot: each was tried
        // at a slot at the earliest, an hour or more after the poll before it.
        for (token, at) in issued {
            guard let polled = run.times(token).first else { continue }
            let previous = account.last { $0 < polled } ?? since
            #expect(polled.timeIntervalSince(previous) >= OAuthPoller.refusalBackoffMin - 60,
                    "\(token), issued \(Int(polled.timeIntervalSince(at) / 60)) min before its first poll")
        }
        #expect(t.counts["oauth.lane_backoff_inherited"] >= 8)
        #expect(t.counts["oauth.lane_parked_403"] == 0)
    }

    @Test("a fresh token of an account that backs off that reads ends the backoff; the old token is retried at once and parks (#482)")
    func aFreshTokensReadingEndsTheBackoff() async throws {
        let (t, desktop) = try await Self.orgBDesktopBacksOff(fresh: [.okOrg("orgB")])
        guard let slot = await t.poller.accountRefusalForTesting("orgB")?.retryAt else { return }
        desktop.set(Self.loginB, "deskB")
        let run = await Self.passes(["deskA", "deskB"], t, for: 3 * Self.hour)
        guard let read = run.times("deskB").first else { Issue.record("deskB never polled"); return }
        // Held to the slot like any token of the account, then read.
        #expect(read >= slot)
        #expect(await t.poller.accountRefusalForTesting("orgB") == nil, "a good reading ends the backoff")
        // deskA is lifted to its ordinary retry, refused again, and parked:
        // deskB vouches that the account reads and only deskA is refused.
        guard let retry = run.times("deskA").first(where: { $0 >= read }) else {
            Issue.record("deskA not retried after deskB's reading"); return
        }
        #expect(retry.timeIntervalSince(read) <= 15 * 60)
        #expect(run.steps.contains(.polled(.forbiddenParked)))
        #expect(t.counts["oauth.lane_parked_403"] == 1)
    }

    @Test("an account in use keeps hourly retries: its fresh token is polled at once, and none waits for a slot (#482)")
    func anAccountInUseIsNotHeld() async throws {
        let (t, desktop) = try await Self.orgBDesktopBacksOff()
        #expect(await t.poller.accountRefusalForTesting("orgB") != nil)
        // Claude Desktop is in use on orgB from now on.
        let inUse = { t.clients.desktop(on: "orgB", lastSeenAt: t.clock.now()) }
        inUse()
        #expect(await t.poller.activeAccountsChanged() == 1, "deskA's backoff lifted")
        desktop.set(Self.loginB, "deskB")
        await t.poller.rediscoverTokens()
        let issued = t.clock.now()
        let run = await Self.passes(["deskA", "deskB"], t, for: 12 * Self.hour, beforeEach: inUse)
        guard let first = run.times("deskB").first else { Issue.record("deskB never polled"); return }
        #expect(first.timeIntervalSince(issued) <= 15 * 60, "polled at once, as any new token of an account in use")
        for token in ["deskA", "deskB"] {
            let gaps = Self.gaps(run.times(token))
            #expect(run.times(token).count >= 10, "\(token): \(run.times(token).count) polls")
            #expect(gaps.allSatisfy { $0 <= Self.hour + 600 }, "\(token): \(gaps.map { Int($0 / 60) }) min")
        }
        #expect(t.counts["oauth.lane_backoff_inherited"] == 0)
        #expect(t.counts["oauth.lane_backoff.active_exempt"] > 0)
    }

    @Test("a refusal that names an account that backs off joins its backoff from the first 403, before any good reading (#482)")
    func aRefusalNamingTheAccountJoinsItsBackoff() async throws {
        let t = try await Self.orgBRefusedEverywhere()
        _ = await Self.passes(["tokB", "tokC"], t, for: 30 * Self.hour)
        guard let before = await t.poller.accountRefusalForTesting("orgB") else { return }
        // Claude Code's keychain now holds a token Pacer has never seen; its
        // refusal names orgB (the active account is still orgA's).
        t.script.set("tokD", [.refusedBy("orgB")])
        t.keychain.token = "tokD"
        await t.poller.rediscoverTokens()
        let run = await Self.passes(["tokD"], t, for: 5 * Self.hour)
        guard let polled = run.times("tokD").first else { Issue.record("tokD never polled"); return }
        #expect(run.times("tokD").count == 1, "polled once at once, then the account's wait: \(run.times("tokD"))")
        let after = await t.poller.accountRefusalForTesting("orgB")
        #expect(after?.since == before.since, "the account's refusal, carried on")
        #expect(after.map { $0.retryAt.timeIntervalSince(polled) } == OAuthPoller.refusalBackoffMax)
        #expect(t.counts["oauth.poll_403_org.present"] == 1)
        #expect(t.counts["oauth.poll_403_org.absent"] > 0, "the other refusals named no org")
        #expect(t.counts["oauth.lane_parked_403"] == 0)
    }

    @Test("a refusal that names an account that does not back off changes nothing: the token keeps the no-account rules (#482)")
    func aRefusalWithoutAnAccountKeepsTheNoAccountRules() async throws {
        // tokA is refused from its first poll, with an org header; tokB reads
        // orgB. No account backs off, so tokA is judged as a token with no
        // account, as before: tokB vouches and it parks after three.
        let t = try Self.twoLanes(ForbiddenScript(["tokA": [.refusedBy("orgB")], "tokB": [.okOrg("orgB")]]))
        for _ in 0..<6 { _ = await t.poller.runOnce() }
        #expect(await t.poller.accountRefusalForTesting("orgB") == nil)
        #expect(t.counts["oauth.lane_parked_403"] == 1)
    }

    /// Two distinct orgs are BOTH tracked — neither dropped — and both write
    /// history, each row stamped with its account.
    ///
    /// This used to assert the opposite: only the active account wrote rows,
    /// and isolation came from the live table holding exactly one account.
    /// That bought isolation with the other account's chart, so isolation is
    /// now a stamp and a predicate. The property under test is the same one —
    /// interleaving two logins must never mix them into one history — but it
    /// is checked where it now lives.
    @Test func bothAccountsWriteHistoryAndEachRowCarriesItsAccount() async throws {
        let container = try Self.makeContainer()
        let kc = KeychainOAuth(rawReader: { .success(Self.keychainBlob(token: "tokA")) })
        let held = EphemeralCredentialStore(OAuthCredential(
            accessToken: "tokB",
            expiresAt: Date().addingTimeInterval(3600),
            subscriptionType: nil
        ))
        let counter = AtomicCounter()
        let outcomes: [HTTPOutcome] = [
            .success(jsonBody: #"{"five_hour":{"utilization":10}}"#, headers: ["anthropic-organization-id": "orgA"]),
            .success(jsonBody: #"{"five_hour":{"utilization":99}}"#, headers: ["anthropic-organization-id": "orgB"]),
        ]
        let transport: OAuthClient.Transport = { _ in
            try outcomes[min(counter.next(), outcomes.count - 1)].materialize()
        }
        let client = OAuthClient(keychain: kc, transport: transport, desktopEnabled: { false }, heldStore: held)
        let poller = OAuthPoller(client: client, container: container, configuration: .init(), clock: TestClock())

        // Lane 0 (keychain, tokA) establishes the active account A and persists.
        let first = await poller.runOnce()
        if case .success = first {} else { Issue.record("expected success, got \(first)") }
        // Lane 1 (held, tokB) resolves to org B → secondary, tracked, and kept.
        if case .secondaryAccount = await poller.runOnce() {} else {
            Issue.record("expected secondaryAccount")
        }

        let rows = try await Self.fetchSampleSummaries(in: container)
        #expect(rows.count == 2)
        #expect(rows.filter { $0.accountId == "orgA" }.map(\.usedPercentage) == [10.0])
        #expect(rows.filter { $0.accountId == "orgB" }.map(\.usedPercentage) == [99.0])
        // Nothing unstamped: an unstamped row would read as whichever account
        // a predicate happened to ask for.
        #expect(rows.allSatisfy { $0.accountId != nil })

        // Both accounts exist and org B's reading is cached on its row.
        let accounts = try await Self.fetchAccounts(in: container)
        #expect(accounts.count == 2)
        #expect(accounts.first { $0.id == "orgA" }?.isActive == true)
        let b = accounts.first { $0.id == "orgB" }
        #expect(b?.isActive == false)
        #expect(b?.latestFiveHourPct == 99.0)

        let snap = await poller.snapshot()
        #expect(snap.primaryLaneCount == 1)          // only org A is primary
        #expect(snap.primaryOrg == "orgA")
    }

    /// Switching the active account moves no rows.
    ///
    /// It used to move all of them: the outgoing account's live samples went
    /// to `AccountUsageArchive` and the incoming account's came back, measured
    /// at 107,705 rows and 14.3 seconds on a real store, several times a day
    /// for anyone auto-switching. Now both timelines are simply present, and
    /// switching flips a flag.
    ///
    /// The assertion that matters is that a switch is *lossless in both
    /// directions at once* — after switching to B, A's history is still
    /// readable, which under the swap it was not.
    @Test func switchingActiveAccountMovesNoRows() async throws {
        let container = try Self.makeContainer()
        let kc = KeychainOAuth(rawReader: { .success(Self.keychainBlob(token: "tokA")) })
        let held = EphemeralCredentialStore(OAuthCredential(
            accessToken: "tokB", expiresAt: Date().addingTimeInterval(3600), subscriptionType: nil
        ))
        let counter = AtomicCounter()
        // A poll (orgA 10%), B poll (orgB 99%), then B is active and polled (orgB 77%).
        let outcomes: [HTTPOutcome] = [
            .success(jsonBody: #"{"five_hour":{"utilization":10}}"#, headers: ["anthropic-organization-id": "orgA"]),
            .success(jsonBody: #"{"five_hour":{"utilization":99}}"#, headers: ["anthropic-organization-id": "orgB"]),
            .success(jsonBody: #"{"five_hour":{"utilization":77}}"#, headers: ["anthropic-organization-id": "orgB"]),
        ]
        let transport: OAuthClient.Transport = { _ in
            try outcomes[min(counter.next(), outcomes.count - 1)].materialize()
        }
        let client = OAuthClient(keychain: kc, transport: transport, desktopEnabled: { false }, heldStore: held)
        let poller = OAuthPoller(client: client, container: container, configuration: .init(), clock: TestClock())

        _ = await poller.runOnce()   // orgA active, writes A:10
        _ = await poller.runOnce()   // orgB secondary, writes B:99
        let laneBId = OAuthPoller.laneId("tokB")

        await poller.setActiveAccount(id: "orgB")
        var rows = try await Self.fetchSampleSummaries(in: container)
        #expect(rows.count == 2)                                        // nothing moved
        #expect(rows.contains { $0.usedPercentage == 10.0 && $0.accountId == "orgA" })
        #expect(rows.contains { $0.usedPercentage == 99.0 && $0.accountId == "orgB" })
        #expect(await poller.snapshot().activeAccountKey == "orgB")

        // Poll B now that it's active → appends, stamped B.
        if case .success = await poller.testLane(id: laneBId) {} else {
            Issue.record("expected success polling active org B")
        }
        rows = try await Self.fetchSampleSummaries(in: container)
        #expect(rows.contains { $0.usedPercentage == 77.0 && $0.accountId == "orgB" })

        // Switch back to A. Every row from every phase is still there, and a
        // read scoped to A sees exactly A's.
        await poller.setActiveAccount(id: "orgA")
        rows = try await Self.fetchSampleSummaries(in: container)
        #expect(rows.count == 3)
        #expect(rows.filter { $0.accountId == "orgA" }.map(\.usedPercentage) == [10.0])
        #expect(Set(rows.filter { $0.accountId == "orgB" }.map(\.usedPercentage)) == [99.0, 77.0])
        #expect(await poller.snapshot().activeAccountKey == "orgA")
    }

    /// A transport that names the org from the token's last letter, so a test
    /// can move tokens around and every poll still says whose each one is.
    private static let orgByTokenTransport: OAuthClient.Transport = { request in
        let token = request.value(forHTTPHeaderField: "Authorization") ?? ""
        return try HTTPOutcome.success(
            jsonBody: #"{"five_hour":{"utilization":10}}"#,
            headers: ["anthropic-organization-id": "org" + String(token.suffix(1))]).materialize()
    }

    /// Who is signed in is decided by the attribution trail, and the
    /// coordinator moves the active account only when the trail's login
    /// changes. The poller used to decide it as well, from any `.keychain`
    /// lane, and so undid a pick made in the Tokens settings on its next poll
    /// of the Claude Code credential. What the credential says still reaches
    /// the trail, which is where a stale config file gets refuted.
    @Test("a poll of the signed-in credential does not move the active account")
    func pollDoesNotMoveTheActiveAccount() async throws {
        let container = try Self.makeContainer()
        let kc = KeychainOAuth(rawReader: { .success(Self.keychainBlob(token: "tokA")) })
        let held = EphemeralCredentialStore(OAuthCredential(
            accessToken: "tokB", expiresAt: Date().addingTimeInterval(3600), subscriptionType: nil
        ))
        let client = OAuthClient(keychain: kc, parkedCredentials: { [] },
                                 transport: Self.orgByTokenTransport,
                                 desktopEnabled: { false }, heldStore: held)
        let monitor = SignedInCredentialMonitor()
        let poller = OAuthPoller(client: client, container: container,
                                 configuration: .init(), clock: TestClock(),
                                 signedInCredential: monitor)

        _ = await poller.runOnce()                       // keychain token is orgA
        #expect(await poller.snapshot().activeAccountKey == "orgA")

        await poller.setActiveAccount(id: "orgB")        // picked in the Tokens settings
        _ = await poller.testLane(id: OAuthPoller.laneId("tokA"))

        let after = await poller.snapshot()
        #expect(after.activeAccountKey == "orgB")
        #expect(after.misclassifiedLaneCount == 0)
        #expect(monitor.current?.accountKey == "orgA")
    }

    /// The field failure (#149), as cswap produces it. A switch put orgB's
    /// token in the keychain. orgA's token stayed in the pool, still valid
    /// and still labelled `.keychain`, because cswap keeps its copy in its own
    /// keychain items, which no discovery reads. Each sweep of it used to
    /// switch the active account back to the account the user had just left;
    /// with three accounts it went round all of them every few minutes.
    @Test("a keychain token from before a switch cannot pull the active account back")
    func formerKeychainTokenCannotPullTheAccountBack() async throws {
        let container = try Self.makeContainer()
        let keychainToken = Box<String>("tokA")
        let kc = KeychainOAuth(rawReader: {
            .success(Self.keychainBlob(token: keychainToken.value ?? ""))
        })
        let client = OAuthClient(keychain: kc, parkedCredentials: { [] },
                                 transport: Self.orgByTokenTransport, desktopEnabled: { false })
        let monitor = SignedInCredentialMonitor()
        let poller = OAuthPoller(client: client, container: container,
                                 configuration: .init(), clock: TestClock(),
                                 signedInCredential: monitor)

        _ = await poller.runOnce()
        #expect(await poller.snapshot().activeAccountKey == "orgA")

        // The switch, then the coordinator following the trail to orgB.
        keychainToken.value = "tokB"
        await poller.setActiveAccount(id: "orgB")
        #expect(await poller.snapshot().laneCount == 2)  // tokA is still a lane
        _ = await poller.testLane(id: OAuthPoller.laneId("tokB"))
        _ = await poller.testLane(id: OAuthPoller.laneId("tokA"))  // the sweep that used to flip it

        let after = await poller.snapshot()
        #expect(after.activeAccountKey == "orgB")
        #expect(after.misclassifiedLaneCount == 0)
        #expect(monitor.current?.accountKey == "orgB")
    }

    /// The poller fixing its own active account was not enough: the
    /// attribution trail kept the stale config's account, so every turn went
    /// to an account serving no requests. The keychain's account has to reach
    /// the trail too — and only the token the keychain holds *now* speaks for
    /// it, not any other lane.
    @Test("the keychain token's account is published for the attribution trail")
    func keychainAccountIsPublished() async throws {
        let container = try Self.makeContainer()
        let kc = KeychainOAuth(rawReader: { .success(Self.keychainBlob(token: "tokA")) })
        let held = EphemeralCredentialStore(OAuthCredential(
            accessToken: "tokB", expiresAt: Date().addingTimeInterval(3600), subscriptionType: nil
        ))
        let transport: OAuthClient.Transport = { request in
            let token = request.value(forHTTPHeaderField: "Authorization") ?? ""
            let org = token.hasSuffix("tokA") ? "orgA" : "orgB"
            return try HTTPOutcome.success(
                jsonBody: #"{"five_hour":{"utilization":10}}"#,
                headers: ["anthropic-organization-id": org]).materialize()
        }
        let client = OAuthClient(keychain: kc, transport: transport,
                                 desktopEnabled: { false }, heldStore: held)
        let monitor = SignedInCredentialMonitor()
        let poller = OAuthPoller(client: client, container: container,
                                 configuration: .init(), clock: TestClock(),
                                 signedInCredential: monitor)

        _ = await poller.runOnce()
        _ = await poller.testLane(id: OAuthPoller.laneId("tokB"))   // the other account
        _ = await poller.testLane(id: OAuthPoller.laneId("tokA"))
        #expect(monitor.current?.accountKey == "orgA")

        // A forced re-read keeps the run going rather than restarting it.
        let since = monitor.current?.since
        await poller.refreshSignedInCredential()
        #expect(monitor.current?.accountKey == "orgA")
        #expect(monitor.current?.since == since)
    }

    /// #214: a new login's token must reach the scheduler as a first-poll
    /// candidate the moment the keychain offers it, not after the idle gate.
    @Test("a new keychain token is marked probeFirst by refreshSignedInCredential")
    func newKeychainTokenIsProbeFirst() async throws {
        let container = try Self.makeContainer()
        let blob = LockedBox(Self.keychainBlob(token: "tokA"))
        let kc = KeychainOAuth(rawReader: { .success(blob.value) })
        let transport: OAuthClient.Transport = { _ in
            try HTTPOutcome.success(
                jsonBody: #"{"five_hour":{"utilization":10}}"#,
                headers: ["anthropic-organization-id": "orgA"]).materialize()
        }
        let client = OAuthClient(keychain: kc, transport: transport, desktopEnabled: { false })
        let poller = OAuthPoller(client: client, container: container,
                                 configuration: .init(), clock: TestClock())
        _ = await poller.runOnce()   // tokA polled, primary
        #expect(await poller.snapshot().probeFirstLaneCount == 0)

        blob.value = Self.keychainBlob(token: "tokB")
        await poller.refreshSignedInCredential()
        let snap = await poller.snapshot()
        #expect(snap.laneCount == 2)
        #expect(snap.probeFirstLaneCount == 1)

        _ = await poller.runOnce()   // polls the never-polled lane
        #expect(await poller.snapshot().probeFirstLaneCount == 0)
    }

    /// The restart case, which is where this went wrong in the field.
    ///
    /// Lane classification is restored from persisted meta, and so is
    /// `activeAccountKey`. The two can disagree — restart while signed into a
    /// different account than the one last saved and the signed-in account's
    /// lane comes back marked `.secondary`. `setActiveAccount` used to return
    /// early whenever the id already matched, so nothing ever repaired it: the
    /// account the user was actually on stayed on the slow secondary sweep,
    /// and only a *change* of account could fix it.
    ///
    /// Measured 2026-09-09 before the fix: 18 minutes with no reading at all
    /// while the signed-in account climbed 82% → 97%, and 19 of the 21 polls
    /// in that window spent on the account the user was not using.
    @Test("re-asserting the same active account repairs stale lane classification")
    func reassertingActiveAccountRepairsLanes() async throws {
        let container = try Self.makeContainer()
        let kc = KeychainOAuth(rawReader: { .success(Self.keychainBlob(token: "tokA")) })
        let held = EphemeralCredentialStore(OAuthCredential(
            accessToken: "tokB", expiresAt: Date().addingTimeInterval(3600), subscriptionType: nil
        ))
        let counter = AtomicCounter()
        let outcomes: [HTTPOutcome] = [
            .success(jsonBody: #"{"five_hour":{"utilization":10}}"#,
                     headers: ["anthropic-organization-id": "orgA"]),
            .success(jsonBody: #"{"five_hour":{"utilization":99}}"#,
                     headers: ["anthropic-organization-id": "orgB"]),
        ]
        let transport: OAuthClient.Transport = { _ in
            try outcomes[min(counter.next(), outcomes.count - 1)].materialize()
        }
        let client = OAuthClient(keychain: kc, transport: transport,
                                 desktopEnabled: { false }, heldStore: held)
        let poller = OAuthPoller(client: client, container: container,
                                 configuration: .init(), clock: TestClock())

        _ = await poller.runOnce()   // orgA becomes active, its lane primary
        _ = await poller.runOnce()   // orgB polled, classified secondary
        #expect(await poller.snapshot().activeAccountKey == "orgA")

        // The login moves to orgB while this poller is not the one watching —
        // exactly what a restart looks like. `Account.isActive` is the store's
        // record and is what a fresh poller restores `activeAccountKey` from;
        // `TokenLaneMeta` still says orgA's lane is the primary one.
        try await MainActor.run {
            let ctx = ModelContext(container)
            for account in try ctx.fetch(FetchDescriptor<Account>()) {
                account.isActive = (account.id == "orgB")
            }
            try ctx.save()
        }

        // A second poller over the same store: active key from `Account`
        // (orgB), lane classification from `TokenLaneMeta` (orgA primary).
        // The two disagree, and nothing has changed to make them agree.
        let restarted = OAuthPoller(client: client, container: container,
                                    configuration: .init(), clock: TestClock())
        await restarted.setActiveAccount(id: "orgB")

        let after = await restarted.snapshot()
        #expect(after.activeAccountKey == "orgB")
        // orgB is signed in, so orgB's lane must be the primary one. Counting
        // primaries is not enough — before the fix there was still exactly one,
        // it was just the wrong lane: `setActiveAccount` returned early on a
        // matching id, leaving orgA primary and orgB on the slow sweep.
        #expect(after.misclassifiedLaneCount == 0)
        #expect(after.primaryLaneCount == 1)
    }

    /// Scoped `limits[]` history is per-account too, and this is the sharpest
    /// version of the mixing hazard: both accounts have a "Fable" weekly with
    /// the *same* identity string. Nothing but `accountId` tells the two rows
    /// apart, so a read that forgets the stamp silently reports one account's
    /// weekly cap as the other's.
    @Test func scopedLimitsStayIsolatedByAccountStamp() async throws {
        let container = try Self.makeContainer()
        let kc = KeychainOAuth(rawReader: { .success(Self.keychainBlob(token: "tokA")) })
        let held = EphemeralCredentialStore(OAuthCredential(
            accessToken: "tokB", expiresAt: Date().addingTimeInterval(3600), subscriptionType: nil
        ))
        let counter = AtomicCounter()
        func body(five: Int, fable: Int, org: String) -> HTTPOutcome {
            .success(
                jsonBody: """
                {"five_hour":{"utilization":\(five)},"limits":[{"kind":"weekly_scoped","group":"weekly","percent":\(fable),"severity":"normal","resets_at":"2026-07-13T09:59:59+00:00","scope":{"model":{"id":null,"display_name":"Fable"},"surface":null},"is_active":true}]}
                """,
                headers: ["anthropic-organization-id": org])
        }
        let outcomes = [body(five: 10, fable: 40, org: "orgA"),   // A active
                        body(five: 99, fable: 88, org: "orgB"),   // B secondary
                        body(five: 77, fable: 66, org: "orgB")]   // B active
        let transport: OAuthClient.Transport = { _ in
            try outcomes[min(counter.next(), outcomes.count - 1)].materialize()
        }
        let client = OAuthClient(keychain: kc, transport: transport, desktopEnabled: { false }, heldStore: held)
        let poller = OAuthPoller(client: client, container: container, configuration: .init(), clock: TestClock())

        _ = await poller.runOnce()   // orgA active → Fable@40 stamped orgA
        _ = await poller.runOnce()   // orgB secondary → Fable@88 stamped orgB

        var scoped = try await Self.fetchScopedSummaries(in: container)
        #expect(scoped.count == 2)
        // One identity, two accounts, two different numbers.
        #expect(Set(scoped.map(\.identity)).count == 1)
        #expect(scoped.filter { $0.accountId == "orgA" }.map(\.percent) == [40])
        #expect(scoped.filter { $0.accountId == "orgB" }.map(\.percent) == [88])

        await poller.setActiveAccount(id: "orgB")
        if case .success = await poller.testLane(id: OAuthPoller.laneId("tokB")) {} else {
            Issue.record("expected success polling active org B")
        }
        scoped = try await Self.fetchScopedSummaries(in: container)
        #expect(scoped.filter { $0.accountId == "orgA" }.map(\.percent) == [40])
        #expect(Set(scoped.filter { $0.accountId == "orgB" }.map(\.percent)) == [88, 66])

        // Switching back changes nothing about either account's rows.
        await poller.setActiveAccount(id: "orgA")
        scoped = try await Self.fetchScopedSummaries(in: container)
        #expect(scoped.count == 3)
        #expect(scoped.allSatisfy { $0.accountId != nil })
    }

    /// A single-account user with pre-existing (accountId == nil) history
    /// keeps working after the additive migration: the first poll adopts
    /// those rows as the active account and appends to the same timeline.
    @Test func existingSingleAccountDataStillResolvesAfterMigration() async throws {
        let container = try Self.makeContainer()
        // Seed a legacy row with no accountId, as an existing user would have.
        try await MainActor.run {
            let ctx = ModelContext(container)
            ctx.insert(RateLimitSample(
                sampledAt: Date(timeIntervalSince1970: 1_000),
                window: "five_hour", usedPercentage: 33, resetsAt: nil, source: "oauth"
            ))
            try ctx.save()
        }
        let client = Self.sequencedClient([.success(
            jsonBody: #"{"five_hour":{"utilization":44}}"#,
            headers: ["anthropic-organization-id": "orgA"]
        )])
        let poller = OAuthPoller(client: client, container: container, configuration: .init(), clock: TestClock())

        if case .success = await poller.runOnce() {} else { Issue.record("expected success") }
        let rows = try await Self.fetchSampleSummaries(in: container)
        // Legacy 33% row still present alongside the new 44% row — one
        // continuous timeline, nothing reset or dropped.
        #expect(rows.contains { $0.usedPercentage == 33.0 })
        #expect(rows.contains { $0.usedPercentage == 44.0 })
    }

    // MARK: - Other failure paths

    @Test func transportErrorSurfacesAndCoolsLane() async throws {
        struct StubError: Error {}
        let container = try Self.makeContainer()
        let kc = KeychainOAuth(rawReader: { .success(Self.defaultKeychainBlob()) })
        let client = OAuthClient(keychain: kc, transport: { _ in throw StubError() }, desktopEnabled: { false })
        let poller = OAuthPoller(client: client, container: container, configuration: .init(), clock: TestClock())

        let outcome = await poller.runOnce()
        if case .transport = outcome {} else { Issue.record("expected transport, got \(outcome)") }
        // Lane cooled; single-lane user has nothing else to poll.
        #expect(await poller.runOnce() == .credentialsNotFound)
    }

    @Test func credsNotFoundWhenNoToken() async throws {
        let container = try Self.makeContainer()
        let kc = KeychainOAuth(rawReader: { .failure(.notFound) })
        let client = OAuthClient(keychain: kc, transport: { _ in (Data(), HTTPURLResponse()) }, desktopEnabled: { false })
        let poller = OAuthPoller(client: client, container: container, configuration: .init(), clock: TestClock())

        #expect(await poller.runOnce() == .credentialsNotFound)
    }

    // MARK: - start() / stop() lifecycle

    @Test func startStopIsIdempotent() async throws {
        let container = try Self.makeContainer()
        let client = Self.sequencedClient([.success(jsonBody: #"{"five_hour":{"utilization":1,"resets_at":""}}"#)])
        let poller = OAuthPoller(client: client, container: container, configuration: .init(), clock: TestClock())

        await poller.start()
        await poller.start()  // double-start is no-op
        await poller.stop()
        await poller.stop()   // double-stop is no-op
    }

    /// A `stop()` landing while the loop is between naps — here, in the
    /// activity probe — found no sleeper to cancel, and the loop then began a
    /// fresh idle nap, an unstructured task that didn't inherit the loop's
    /// cancellation. `stop()` waited out all ten minutes of it: it held up the
    /// app's quit, and hung CI.
    @Test func aStopBetweenNapsDoesNotWaitOutTheNext() async throws {
        let container = try Self.makeContainer()
        // No credential anywhere, so the pass ends in the idle nap.
        let client = OAuthClient(
            keychain: KeychainOAuth(rawReader: { .failure(.notFound) }),
            transport: { _ in (Data(), HTTPURLResponse()) },
            tokenOverride: { nil }, desktopEnabled: { false })
        let (probed, probing) = AsyncStream.makeStream(of: Void.self)
        let poller = OAuthPoller(
            client: client, container: container, configuration: .init(),
            // The real clock, so that nap is the real ten minutes.
            clock: SystemPollerClock(),
            // Holds the pass here until `stop()` cancels the loop, so the
            // stop lands between naps.
            activityProbe: {
                probing.yield()
                try? await Task.sleep(for: .seconds(3_600))
                return nil
            })
        await poller.start()
        for await _ in probed { break }

        let stopped = StopFlag()
        let stopping = Task {
            await poller.stop()
            await stopped.set()
        }
        let returned = await eventually(timeout: .seconds(120)) { await stopped.isSet }
        #expect(returned, "stop() is waiting out the idle nap the loop began after it")
        // Left behind on a failure, so the test fails rather than hangs.
        if returned { await stopping.value }
    }

    @Test func loopExitsCleanlyOnStop() async throws {
        let container = try Self.makeContainer()
        let client = Self.sequencedClient([.success(jsonBody: #"{"five_hour":{"utilization":1,"resets_at":""}}"#)])
        let poller = OAuthPoller(client: client, container: container, configuration: .init(), clock: TestClock())
        await poller.start()
        try await Task.sleep(nanoseconds: 50_000_000)  // 50ms of loop iterations
        await poller.stop()
        // Reaching here without hanging means the task fully unwound.
    }
}

// MARK: - Test scaffolding

/// Yieldable HTTP outcome — a 200 with a JSON body (and optional
/// response headers), or a non-2xx with optional headers and body.
enum HTTPOutcome: Sendable {
    case success(jsonBody: String, headers: [String: String] = [:])
    case status(_ code: Int, body: String = "{}", headers: [String: String] = [:])

    func materialize() throws -> (Data, HTTPURLResponse) {
        switch self {
        case .success(let body, let headers):
            let response = HTTPURLResponse(
                url: OAuthClient.endpoint,
                statusCode: 200,
                httpVersion: "HTTP/1.1",
                headerFields: headers
            )!
            return (Data(body.utf8), response)
        case .status(let code, let body, let headers):
            let response = HTTPURLResponse(
                url: OAuthClient.endpoint,
                statusCode: code,
                httpVersion: "HTTP/1.1",
                headerFields: headers
            )!
            return (Data(body.utf8), response)
        }
    }
}

/// Atomic monotonic counter used to walk the outcomes array. Plain
/// `var` capture is rejected by Swift 6 strict concurrency.
final class AtomicCounter: @unchecked Sendable {
    private let lock = NSLock()
    private var value = -1
    func next() -> Int {
        lock.lock(); defer { lock.unlock() }
        value += 1
        return value
    }
}

/// Test clock: `now()` advances only via `advance(by:)`; `sleep` is a
/// `Task.yield` so the loop spins quickly. Cancellation is cooperative —
/// a sleep run after `Task.cancel()` throws, matching production.
final class TestClock: PollerClock, @unchecked Sendable {
    private let lock = NSLock()
    private var current: Date

    init(start: Date = Date(timeIntervalSince1970: 0)) {
        self.current = start
    }

    func now() -> Date {
        lock.lock(); defer { lock.unlock() }
        return current
    }

    func advance(by seconds: TimeInterval) {
        lock.lock(); defer { lock.unlock() }
        current = current.addingTimeInterval(seconds)
    }

    func sleep(seconds: TimeInterval) async throws {
        try Task.checkCancellation()
        await Task.yield()
        try Task.checkCancellation()
    }
}

/// Switching accounts is the one moment the lane set is *known* to be wrong.
///
/// Claude Code writes a different token to the keychain on a switch, and the
/// poller only re-read Claude's stores on a 30-minute rediscover interval — so
/// for up to half an hour it kept polling the account the user had just left
/// while the one they moved to had no lane at all. Its readings came only from
/// the switcher's cache, and anything Pacer learns from a credential (the plan
/// tier, most visibly) could not arrive.
@Suite struct AccountSwitchRediscoveryTests {

    private final class Box: @unchecked Sendable {
        private let lock = NSLock()
        private var _token = "tok-before"
        private var _seen: [String] = []
        var token: String {
            get { lock.lock(); defer { lock.unlock() }; return _token }
            set { lock.lock(); _token = newValue; lock.unlock() }
        }
        var seen: [String] {
            lock.lock(); defer { lock.unlock() }; return _seen
        }
        func note(_ value: String) { lock.lock(); _seen.append(value); lock.unlock() }
    }

    private static func makeContainer() throws -> ModelContainer {
        try ModelContainer(
            for: Heartbeat.self, TokenSample.self, DailyAggregate.self,
            ProjectDailyAggregate.self, RateLimitSample.self, ExtraUsageSample.self,
            UsageLimitSample.self, SessionInfo.self, ClaudeCodeMeta.self,
            TokenLaneMeta.self, Account.self, AccountPlanEvent.self, AccountUsageArchive.self,
            configurations: ModelConfiguration(isStoredInMemoryOnly: true))
    }

    private static func blob(token: String) -> Data {
        try! JSONSerialization.data(withJSONObject: [
            "claudeAiOauth": [
                "accessToken": token,
                "expiresAt": Int64(Date().addingTimeInterval(3600).timeIntervalSince1970) * 1000,
                "rateLimitTier": "default_claude_max_20x",
            ]
        ])
    }

    @Test func aSwitchRediscoversImmediatelyInsteadOfWaitingOutTheInterval() async throws {
        let container = try Self.makeContainer()
        let box = Box()
        let keychain = KeychainOAuth(rawReader: { .success(Self.blob(token: box.token)) })
        let transport: OAuthClient.Transport = { request in
            box.note(request.value(forHTTPHeaderField: "Authorization") ?? "none")
            let body = Data(#"{"five_hour":{"utilization":5,"resets_at":null}}"#.utf8)
            let response = HTTPURLResponse(url: request.url!, statusCode: 200,
                                           httpVersion: nil, headerFields: nil)!
            return (body, response)
        }
        let client = OAuthClient(keychain: keychain, transport: transport,
                                 desktopEnabled: { false })
        // A rediscover interval long enough that only an explicit invalidation
        // can cause a second read — the point being tested.
        let poller = OAuthPoller(client: client, container: container,
                                 configuration: .init(laneRediscoverInterval: 86_400),
                                 clock: TestClock())

        _ = await poller.runOnce()
        #expect(box.seen.contains { $0.contains("tok-before") })

        // The switch: Claude Code has written a different token.
        box.token = "tok-after"
        await poller.setActiveAccount(id: "some-other-account")
        _ = await poller.runOnce()

        #expect(box.seen.contains { $0.contains("tok-after") },
                "a switch must re-read Claude's stores rather than wait out the interval")
    }
}

/// The active account's only lane expiring while another account's
/// (secondary) lanes remain (#212). `lanes.isEmpty` stayed false, so the
/// poller waited out the 30-minute rediscover interval before re-reading the
/// keychain Claude Code had refreshed seconds after the expiry.
@Suite struct ExpiredActiveLaneRediscoveryTests {

    private final class Keychain: @unchecked Sendable {
        private let lock = NSLock()
        private var _token: String
        private var _expiresAt: Date
        private var _reads = 0
        init(token: String, expiresAt: Date) { _token = token; _expiresAt = expiresAt }
        func offer(token: String, expiresAt: Date) {
            lock.lock(); _token = token; _expiresAt = expiresAt; lock.unlock()
        }
        var reads: Int { lock.lock(); defer { lock.unlock() }; return _reads }
        func read() -> Data {
            lock.lock(); defer { lock.unlock() }
            _reads += 1
            return try! JSONSerialization.data(withJSONObject: [
                "claudeAiOauth": [
                    "accessToken": _token,
                    "expiresAt": Int64(_expiresAt.timeIntervalSince1970) * 1000,
                ]
            ])
        }
    }

    /// Org named by the token's last letter, as in `OAuthPollerTests`.
    private static let orgByTokenTransport: OAuthClient.Transport = { request in
        let token = request.value(forHTTPHeaderField: "Authorization") ?? ""
        return try HTTPOutcome.success(
            jsonBody: #"{"five_hour":{"utilization":10}}"#,
            headers: ["anthropic-organization-id": "org" + String(token.suffix(1))]).materialize()
    }

    private static func makeContainer() throws -> ModelContainer {
        try ModelContainer(
            for: Heartbeat.self, TokenSample.self, DailyAggregate.self,
            ProjectDailyAggregate.self, RateLimitSample.self, ExtraUsageSample.self,
            UsageLimitSample.self, SessionInfo.self, ClaudeCodeMeta.self,
            TokenLaneMeta.self, Account.self, AccountPlanEvent.self, AccountUsageArchive.self,
            configurations: ModelConfiguration(isStoredInMemoryOnly: true))
    }

    /// Active account orgA on the keychain token `tokA` (expires 5 min in),
    /// plus orgB's long-lived token as a secondary lane.
    private static func settledPoller(
        keychain: Keychain, clock: TestClock, start: Date
    ) async throws -> OAuthPoller {
        let held = EphemeralCredentialStore(OAuthCredential(
            accessToken: "tokB", expiresAt: start.addingTimeInterval(7200), subscriptionType: nil))
        let client = OAuthClient(keychain: KeychainOAuth(rawReader: { .success(keychain.read()) }),
                                 parkedCredentials: { [] },
                                 transport: orgByTokenTransport,
                                 desktopEnabled: { false }, heldStore: held)
        // Interval far beyond the test, so only the empty-pool trigger can
        // cause a second read.
        let poller = OAuthPoller(client: client, container: try makeContainer(),
                                 configuration: .init(laneRediscoverInterval: 86_400,
                                                      emptyPoolRediscoverInterval: 60),
                                 clock: clock)
        _ = await poller.runOnce()
        _ = await poller.runOnce()                 // classifies the second lane too
        await poller.setActiveAccount(id: "orgA")  // tokB becomes secondary
        return poller
    }

    @Test func aRefreshedActiveTokenIsPickedUpWithinTheThrottleNotTheInterval() async throws {
        let start = Date(timeIntervalSince1970: 1_800_000_000)
        let clock = TestClock(start: start)
        let keychain = Keychain(token: "tokA", expiresAt: start.addingTimeInterval(300))
        let poller = try await Self.settledPoller(keychain: keychain, clock: clock, start: start)
        #expect(await poller.snapshot().primaryLaneCount == 1)

        // Claude Code refreshes the token; the old one then expires locally.
        keychain.offer(token: "tokrA", expiresAt: start.addingTimeInterval(7200))
        clock.advance(by: 301)
        _ = await poller.runOnce()

        let after = await poller.snapshot()
        #expect(after.primaryLaneCount == 1, "the active account must have a fast-pool lane again")
        #expect(after.laneCount == 2)
    }

    @Test func aKeychainStillOfferingTheExpiredTokenIsReadOncePerThrottle() async throws {
        let start = Date(timeIntervalSince1970: 1_800_000_000)
        let clock = TestClock(start: start)
        let keychain = Keychain(token: "tokA", expiresAt: start.addingTimeInterval(300))
        let poller = try await Self.settledPoller(keychain: keychain, clock: clock, start: start)

        clock.advance(by: 301)
        let before = keychain.reads
        _ = await poller.runOnce()
        let perDiscovery = keychain.reads - before
        #expect(perDiscovery > 0, "the pass that drops the lane rediscovers")

        // 150 s of loop passes, 10 s apart: discoveries at +0 (above), +60, +120.
        for _ in 0..<15 {
            clock.advance(by: 10)
            _ = await poller.runOnce()
        }
        let discoveries = (keychain.reads - before) / perDiscovery
        #expect(discoveries == 3, "got \(discoveries) discoveries over 150 s")
    }
}

private actor StopFlag {
    private(set) var isSet = false
    func set() { isSet = true }
}

private final class LockedBox: @unchecked Sendable {
    private let lock = NSLock()
    private var stored: Data
    init(_ v: Data) { stored = v }
    var value: Data {
        get { lock.lock(); defer { lock.unlock() }; return stored }
        set { lock.lock(); defer { lock.unlock() }; stored = newValue }
    }
}

private final class ForbiddenKeychainBox: @unchecked Sendable {
    private let lock = NSLock()
    private var _token: String
    private var _reads = 0
    init(token: String) { _token = token }
    var token: String {
        get { lock.lock(); defer { lock.unlock() }; return _token }
        set { lock.lock(); _token = newValue; lock.unlock() }
    }
    /// The token, counted as one read of the keychain item.
    func read() -> String { lock.lock(); defer { lock.unlock() }; _reads += 1; return _token }
    var reads: Int { lock.lock(); defer { lock.unlock() }; return _reads }
}

/// Per-token scripted responses for the 403 tests; the last step repeats.
/// `refusedBy` is a 403 with an account's refusal for a body whose response
/// names the org (`anthropic-organization-id`).
private final class ForbiddenScript: @unchecked Sendable {
    enum Step { case ok, okOrg(String), status(Int, body: String = "{}"), transport, retryAfter(Int),
                     refusedBy(String)
        static func status(_ c: Int) -> Step { .status(c, body: "{}") } }
    private let lock = NSLock()
    private var steps: [String: [Step]]
    private var counts: [String: Int] = [:]
    init(_ steps: [String: [Step]]) { self.steps = steps }
    func set(_ token: String, _ new: [Step]) { lock.lock(); steps[token] = new; counts[token] = 0; lock.unlock() }
    func count(for token: String) -> Int { lock.lock(); defer { lock.unlock() }; return counts[token] ?? 0 }
    func respond(to auth: String) throws -> (Data, HTTPURLResponse) {
        lock.lock()
        let token = steps.keys.first { auth.contains($0) } ?? ""
        let n = counts[token, default: 0]
        counts[token] = n + 1
        let list = steps[token] ?? [.ok]
        let step = list[min(n, list.count - 1)]
        lock.unlock()
        switch step {
        case .ok: return try HTTPOutcome.success(jsonBody: #"{"five_hour":{"utilization":1}}"#).materialize()
        case .okOrg(let org):
            return try HTTPOutcome.success(jsonBody: #"{"five_hour":{"utilization":1}}"#,
                                           headers: ["anthropic-organization-id": org]).materialize()
        case .status(let c, let body): return try HTTPOutcome.status(c, body: body).materialize()
        case .transport: throw URLError(.notConnectedToInternet)
        case .retryAfter(let seconds):
            return try HTTPOutcome.status(429, headers: ["Retry-After": "\(seconds)"]).materialize()
        case .refusedBy(let org):
            return try HTTPOutcome.status(
                403, body: #"{"type":"error","error":{"type":"permission_error","message":"This organization has been disabled."}}"#,
                headers: ["anthropic-organization-id": org]).materialize()
        }
    }
}

/// Claude Desktop's token cache as a test sets it: cache key → token, one
/// install. Desktop issuing a login a fresh token is setting its key to a new
/// one. Every token expires a month from now.
private final class DesktopBox: @unchecked Sendable {
    private let lock = NSLock()
    private var tokens: [String: String] = [:]
    func set(_ cacheKey: String, _ token: String) { lock.lock(); tokens[cacheKey] = token; lock.unlock() }
    func blobs() -> [String] {
        lock.lock(); let now = tokens; lock.unlock()
        return [DesktopCacheFixture.blob(now, expiresAt: Date().addingTimeInterval(86_400 * 30))]
    }
}

/// The account switcher's cache as a test sets it: one good reading of an
/// account, fetched at a given time, or nothing.
private final class SwitcherBox: @unchecked Sendable {
    private let lock = NSLock()
    private var _contents = SwitcherUsageCache.Contents.empty
    var contents: SwitcherUsageCache.Contents { lock.lock(); defer { lock.unlock() }; return _contents }
    func set(org: String, fetchedAt: Date) {
        let reading = SwitcherUsageCache.Reading(
            organizationId: org, fetchedAt: fetchedAt, lastAttemptAt: fetchedAt,
            nextPollAt: fetchedAt.addingTimeInterval(600), pollInterval: 600,
            fiveHour: .init(percent: 10, resetsAt: nil), sevenDay: nil, scoped: [])
        lock.lock(); _contents = .init(accounts: [], readings: [reading]); lock.unlock()
    }
}

/// Which clients are on which account, as a test sets it (#245): one Claude
/// Desktop install active on an account until a given time, or nothing.
private final class ClientsBox: @unchecked Sendable {
    private let lock = NSLock()
    private var _value = AccountClients.empty
    var value: AccountClients { lock.lock(); defer { lock.unlock() }; return _value }
    func desktop(on account: String, lastSeenAt: Date) {
        let entry = AccountClients.Entry(
            accountId: account, kind: .desktop, clientId: "desktop-install", label: "Desktop",
            lastSeenAt: lastSeenAt, activeUntil: lastSeenAt.addingTimeInterval(AccountClients.activeWindow))
        lock.lock(); _value = AccountClients(entries: [entry]); lock.unlock()
    }
}

/// The counters one poller added. `TelemetryCounters` is one tally for the
/// whole test process, which suites running in parallel add to and drain.
private final class CounterLog: @unchecked Sendable {
    private let lock = NSLock()
    private var counts: [String: Int] = [:]
    func add(_ key: String, _ n: Int) { lock.lock(); counts[key, default: 0] += n; lock.unlock() }
    subscript(_ key: String) -> Int { lock.lock(); defer { lock.unlock() }; return counts[key] ?? 0 }
    /// Every key under `prefix`, with its count.
    func under(_ prefix: String) -> [String: Int] {
        lock.lock(); defer { lock.unlock() }
        return counts.filter { $0.key.hasPrefix(prefix) }
    }
}
