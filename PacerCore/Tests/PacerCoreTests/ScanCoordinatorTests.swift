import Foundation
import SwiftData
import Testing
@testable import PacerCore
import PacerTestSandbox

private func makeInMemoryContainer() throws -> ModelContainer {
    let config = ModelConfiguration(isStoredInMemoryOnly: true)
    return try ModelContainer(
        for: Heartbeat.self,
        TokenSample.self,
        DailyAggregate.self,
        HourlyAggregate.self,
        ProjectDailyAggregate.self,
        RateLimitSample.self,
        SessionInfo.self,
        ClaudeCodeMeta.self,
        ProjectPathAlias.self,
        ProjectPathProbe.self,
        ProjectBudget.self,
        ProjectMeta.self,
        ProjectCollection.self,
        SpendMeterFit.self,
        LiveMeterOutcome.self,
        configurations: config
    )
}

/// Builds a tmpdir mimicking `~/.claude/projects/` shape with a single
/// JSONL file. Returns the tmpdir root (which has a `projects/` subdir,
/// matching what ClaudePathResolver expects via CLAUDE_CONFIG_DIR override).
private func makeFixtureRoot(
    withLines lines: [String],
    sessionId: String = "fixture-session"
) throws -> URL {
    let root = URL(fileURLWithPath: TestSandbox.path)
        .appendingPathComponent("pacer-fixture-\(UUID().uuidString)")
    let projectsDir = root.appendingPathComponent("projects/-tmp-fixture")
    try FileManager.default.createDirectory(at: projectsDir, withIntermediateDirectories: true)
    let jsonlURL = projectsDir.appendingPathComponent("\(sessionId).jsonl")
    let body = lines.joined(separator: "\n") + "\n"
    try body.write(to: jsonlURL, atomically: true, encoding: .utf8)
    return root
}

private func makeAssistantLine(
    timestamp: String,
    model: String = "claude-opus-4-7",
    inputTokens: Int = 100,
    outputTokens: Int = 200,
    cacheRead: Int = 0,
    cache5m: Int = 0,
    cache1h: Int = 0,
    storedCost: Double? = nil,
    messageId: String? = nil,
    requestId: String? = nil,
    cwd: String? = nil,
    sessionId: String? = nil
) -> String {
    var fields: [String: Any] = [
        "type": "assistant",
        "timestamp": timestamp,
        "message": [
            "model": model,
            "id": messageId as Any?,
            "usage": [
                "input_tokens": inputTokens,
                "output_tokens": outputTokens,
                "cache_read_input_tokens": cacheRead,
                "cache_creation": [
                    "ephemeral_5m_input_tokens": cache5m,
                    "ephemeral_1h_input_tokens": cache1h,
                ],
            ],
        ] as [String: Any?]
    ]
    if let storedCost { fields["costUSD"] = storedCost }
    if let requestId { fields["requestId"] = requestId }
    if let cwd { fields["cwd"] = cwd }
    if let sessionId { fields["sessionId"] = sessionId }
    let cleaned = fields.compactMapValues { $0 is NSNull ? nil : $0 }
    return String(data: try! JSONSerialization.data(withJSONObject: cleaned), encoding: .utf8)!
}

@ScanActor
@Test func coordinatorRunOnceFullScanInsertsAndAggregates() async throws {
    let line1 = makeAssistantLine(
        timestamp: "2026-04-30T12:00:00.000Z",
        inputTokens: 100, outputTokens: 50,
        storedCost: 0.10,
        messageId: "msg1", requestId: "req1"
    )
    let line2 = makeAssistantLine(
        timestamp: "2026-04-30T12:05:00.000Z",
        inputTokens: 200, outputTokens: 80,
        storedCost: 0.20,
        messageId: "msg2", requestId: "req2"
    )
    let root = try makeFixtureRoot(withLines: [line1, line2])
    defer { try? FileManager.default.removeItem(at: root) }
    let resolver = ClaudePathResolver(environment: ["CLAUDE_CONFIG_DIR": root.path])

    let container = try makeInMemoryContainer()
    let coordinator = ScanCoordinator(
        container: container,
        configuration: .init(
            costMode: .display, // avoid network for pricing
            watcherMode: .manual,
            probeStatsCache: false
        ),
        resolver: resolver
    )
    let report = try await coordinator.runOnce()

    #expect(report.wasFullScan == true)
    #expect(report.scanProgress.entriesAccepted == 2)
    #expect(report.persisterStats.inserted == 2)
    #expect(report.recomputeStats.aggregatesUpserted == 1)

    let context = ModelContext(container)
    #expect(try context.fetchCount(FetchDescriptor<TokenSample>()) == 2)

    let aggs = try context.fetch(FetchDescriptor<DailyAggregate>())
    #expect(aggs.count == 1)
    #expect(aggs[0].inputTokens == 300)
    #expect(aggs[0].outputTokens == 130)
    #expect(abs(aggs[0].totalCostUSD - 0.30) < 0.0001)
}

@ScanActor
@Test func coordinatorSecondRunIsIncremental() async throws {
    let line = makeAssistantLine(
        timestamp: "2026-04-30T12:00:00.000Z",
        messageId: "msg-only", requestId: "req-only"
    )
    let root = try makeFixtureRoot(withLines: [line])
    defer { try? FileManager.default.removeItem(at: root) }
    let resolver = ClaudePathResolver(environment: ["CLAUDE_CONFIG_DIR": root.path])

    let container = try makeInMemoryContainer()
    let coordinator = ScanCoordinator(
        container: container,
        configuration: .init(costMode: .display, watcherMode: .manual, probeStatsCache: false),
        resolver: resolver
    )

    let first = try await coordinator.runOnce()
    #expect(first.wasFullScan == true)

    // Second invocation: scanVersion key in ClaudeCodeMeta now matches.
    let second = try await coordinator.runOnce()
    #expect(second.wasFullScan == false)
}

@ScanActor
@Test func coordinatorDedupesAcrossRuns() async throws {
    // The full scan inserts one row; a second full scan (which would
    // happen after a parser version bump) should NOT duplicate it
    // because SamplePersister pre-loads existing dedupKeys.
    let line = makeAssistantLine(
        timestamp: "2026-04-30T12:00:00.000Z",
        inputTokens: 1, outputTokens: 1,
        messageId: "m", requestId: "r"
    )
    let root = try makeFixtureRoot(withLines: [line])
    defer { try? FileManager.default.removeItem(at: root) }
    let resolver = ClaudePathResolver(environment: ["CLAUDE_CONFIG_DIR": root.path])

    let container = try makeInMemoryContainer()
    let coordinator1 = ScanCoordinator(
        container: container,
        configuration: .init(costMode: .display, watcherMode: .manual, probeStatsCache: false),
        resolver: resolver
    )
    _ = try await coordinator1.runOnce()
    #expect(try ModelContext(container).fetchCount(FetchDescriptor<TokenSample>()) == 1)

    // Force a "full scan" path: clear scanVersion meta and instantiate a
    // fresh coordinator (simulating a binary upgrade with parser bump).
    let context = ModelContext(container)
    if let meta = try context.fetch(
        FetchDescriptor<ClaudeCodeMeta>(predicate: #Predicate { $0.key == "scan_version" })
    ).first {
        context.delete(meta)
        try context.save()
    }

    let coordinator2 = ScanCoordinator(
        container: container,
        configuration: .init(costMode: .display, watcherMode: .manual, probeStatsCache: false),
        resolver: resolver
    )
    let report = try await coordinator2.runOnce()
    #expect(report.wasFullScan == true)
    #expect(report.persisterStats.skippedAsDuplicate == 1)
    // Critical assertion: still ONE row, not two.
    #expect(try ModelContext(container).fetchCount(FetchDescriptor<TokenSample>()) == 1)
}

@ScanActor
@Test func coordinatorWritesScanMetaFields() async throws {
    let line = makeAssistantLine(
        timestamp: "2026-04-30T12:00:00.000Z",
        messageId: "a", requestId: "b"
    )
    let root = try makeFixtureRoot(withLines: [line])
    defer { try? FileManager.default.removeItem(at: root) }
    let resolver = ClaudePathResolver(environment: ["CLAUDE_CONFIG_DIR": root.path])

    let container = try makeInMemoryContainer()
    let coordinator = ScanCoordinator(
        container: container,
        configuration: .init(costMode: .display, watcherMode: .manual, probeStatsCache: false),
        resolver: resolver
    )
    _ = try await coordinator.runOnce()

    let context = ModelContext(container)
    let metas = try context.fetch(FetchDescriptor<ClaudeCodeMeta>())
    let byKey = Dictionary(uniqueKeysWithValues: metas.map { ($0.key, $0.value) })
    #expect(byKey[ClaudeCodeMetaKey.scanVersion] == ScanCoordinator.currentScanVersion)
    #expect(byKey[ClaudeCodeMetaKey.lastFullScanAt] != nil)
    #expect(byKey[ClaudeCodeMetaKey.lastIncrementalScanAt] != nil)
}

@ScanActor
@Test func coordinatorSkipsSyntheticAndUnparseable() async throws {
    let assistant = makeAssistantLine(
        timestamp: "2026-04-30T12:00:00.000Z",
        messageId: "ok", requestId: "ok"
    )
    let synthetic = makeAssistantLine(
        timestamp: "2026-04-30T12:00:00.000Z",
        model: "<synthetic>", messageId: "syn", requestId: "syn"
    )
    let garbage = "this is not json at all"
    let root = try makeFixtureRoot(withLines: [assistant, synthetic, garbage])
    defer { try? FileManager.default.removeItem(at: root) }
    let resolver = ClaudePathResolver(environment: ["CLAUDE_CONFIG_DIR": root.path])

    let container = try makeInMemoryContainer()
    let coordinator = ScanCoordinator(
        container: container,
        configuration: .init(costMode: .display, watcherMode: .manual, probeStatsCache: false),
        resolver: resolver
    )
    let report = try await coordinator.runOnce()
    // Only the assistant line landed.
    #expect(report.persisterStats.inserted == 1)
}

@ScanActor
@Test func coordinatorRunForeverStartsAndStopsOAuthPoller() async throws {
    // Wire-in test: when an OAuthClient is provided, runForever() should
    // start the poller alongside the watcher and writes will accumulate
    // until stop(). Use .manual watcher so the for-await loop blocks
    // exactly until we call stop.
    let line = makeAssistantLine(
        timestamp: "2026-04-30T12:00:00.000Z",
        messageId: "x", requestId: "x"
    )
    let root = try makeFixtureRoot(withLines: [line])
    defer { try? FileManager.default.removeItem(at: root) }
    let resolver = ClaudePathResolver(environment: ["CLAUDE_CONFIG_DIR": root.path])

    // Stub keychain (good token) + transport that returns a known
    // 200 response. Each fetch produces 2 RateLimitSamples.
    let blob = try JSONSerialization.data(withJSONObject: [
        "claudeAiOauth": [
            "accessToken": "stub",
            "expiresAt": Int64(Date().addingTimeInterval(3600).timeIntervalSince1970) * 1000,
        ]
    ])
    let kc = KeychainOAuth(rawReader: { .success(blob) })
    let body = #"{"five_hour":{"utilization":11,"resets_at":"2026-05-06T17:00:00Z"},"seven_day":{"utilization":22,"resets_at":"2026-05-13T00:00:00Z"}}"#
    let transport: OAuthClient.Transport = { _ in
        let response = HTTPURLResponse(
            url: OAuthClient.endpoint,
            statusCode: 200,
            httpVersion: "HTTP/1.1",
            headerFields: [:]
        )!
        return (Data(body.utf8), response)
    }
    let client = OAuthClient(keychain: kc, transport: transport)

    let container = try makeInMemoryContainer()
    let coordinator = ScanCoordinator(
        container: container,
        configuration: .init(
            costMode: .display,
            watcherMode: .manual,
            probeStatsCache: false,
            // Tight timing so the poller fires at least once before
            // stop() — but no real sleep because the loop's first
            // cycle runs immediately.
            oauthPolling: .init()
        ),
        resolver: resolver,
        oauthClient: client
    )

    let runTask = Task { try await coordinator.runForever() }
    // Wait for the poller's first cycle to land, with a deadline, rather than
    // for a fixed 10 yields + 50 ms: under a loaded full-suite run the
    // main-actor persist hop sometimes hadn't flushed by then, and the test
    // failed with no bug.
    func rows() -> Int {
        (try? ModelContext(container).fetchCount(FetchDescriptor<RateLimitSample>())) ?? 0
    }
    let landed = await eventually { rows() >= 2 }

    // Reached whether or not the rows came: a stop that waited out the
    // poller's next nap used to hang here for its full ten minutes.
    let stopped = try await stopAndAwait(coordinator, running: runTask)
    #expect(stopped, "stop() or runForever didn't return")
    #expect(landed, "expected the poller to insert at least one snapshot's worth of rows, got \(rows())")
}

@ScanActor
@Test func coordinatorAliasMigrationMovesSamplesAndAggregates() async throws {
    // End-to-end: persist samples under /old/path, add an alias
    // /old/path → /new/path, run another cycle, verify samples and
    // the ProjectDailyAggregate row both live under the new key.
    let line = makeAssistantLine(
        timestamp: "2026-04-30T12:00:00.000Z",
        inputTokens: 100, outputTokens: 50,
        storedCost: 0.10,
        messageId: "msg-rename", requestId: "req-rename",
        cwd: "/Users/test/old-name",
        sessionId: "sess-rename"
    )
    let root = try makeFixtureRoot(withLines: [line])
    defer { try? FileManager.default.removeItem(at: root) }
    let resolver = ClaudePathResolver(environment: ["CLAUDE_CONFIG_DIR": root.path])

    let container = try makeInMemoryContainer()
    let coordinator = ScanCoordinator(
        container: container,
        configuration: .init(costMode: .display, watcherMode: .manual, probeStatsCache: false),
        resolver: resolver
    )

    // First scan: ingest with the original cwd.
    _ = try await coordinator.runOnce()
    let context = ModelContext(container)

    let samplesBefore = try context.fetch(FetchDescriptor<TokenSample>())
    #expect(samplesBefore.count == 1)
    #expect(samplesBefore[0].projectPath == "/Users/test/old-name")

    let projAggsBefore = try context.fetch(FetchDescriptor<ProjectDailyAggregate>())
    #expect(projAggsBefore.count == 1)
    #expect(projAggsBefore[0].projectPath == "/Users/test/old-name")

    // User adds an alias via the manager.
    let manager = ProjectPathAliasManager(context: context)
    try manager.upsert(
        sourcePath: "/Users/test/old-name",
        canonicalPath: "/Users/test/new-name"
    )

    // Next scan picks up the alias fingerprint change and migrates.
    _ = try await coordinator.runOnce()

    let samplesAfter = try ModelContext(container).fetch(FetchDescriptor<TokenSample>())
    #expect(samplesAfter.count == 1)
    #expect(samplesAfter[0].projectPath == "/Users/test/new-name")

    // ProjectDailyAggregate should now be keyed under the new path —
    // the old bucket emptied + recomputer deleted it.
    let projAggsAfter = try ModelContext(container).fetch(FetchDescriptor<ProjectDailyAggregate>())
    #expect(projAggsAfter.count == 1)
    #expect(projAggsAfter[0].projectPath == "/Users/test/new-name")

    // SessionInfo also follows the rename.
    let sessions = try ModelContext(container).fetch(FetchDescriptor<SessionInfo>())
    #expect(sessions.count == 1)
    #expect(sessions[0].projectPath == "/Users/test/new-name")

    // Idempotent: a third scan with no further alias changes is a no-op
    // for path migration — same samples, no double-move.
    let thirdReport = try await coordinator.runOnce()
    #expect(thirdReport.wasFullScan == false)
    let samplesFinal = try ModelContext(container).fetch(FetchDescriptor<TokenSample>())
    #expect(samplesFinal.count == 1)
    #expect(samplesFinal[0].projectPath == "/Users/test/new-name")
}

@Test func coordinatorAssignsColorSeedAndReattributesUserRowsOnMerge() async throws {
    // A project gets a stable color seed on first scan; and when it's
    // merged into another via an alias, its ProjectMeta + ProjectBudget
    // follow the merge instead of orphaning at the old path.
    let line = makeAssistantLine(
        timestamp: "2026-04-30T12:00:00.000Z",
        inputTokens: 100, outputTokens: 50,
        storedCost: 0.10,
        messageId: "msg-color", requestId: "req-color",
        cwd: "/Users/test/old-color",
        sessionId: "sess-color"
    )
    let root = try makeFixtureRoot(withLines: [line])
    defer { try? FileManager.default.removeItem(at: root) }
    let resolver = ClaudePathResolver(environment: ["CLAUDE_CONFIG_DIR": root.path])

    let container = try makeInMemoryContainer()
    let coordinator = ScanCoordinator(
        container: container,
        configuration: .init(costMode: .display, watcherMode: .manual, probeStatsCache: false),
        resolver: resolver
    )

    _ = try await coordinator.runOnce()
    let context = ModelContext(container)

    // A stable color seed was recorded for the project.
    let metasBefore = try context.fetch(FetchDescriptor<ProjectMeta>())
    #expect(metasBefore.count == 1)
    #expect(metasBefore[0].projectPath == "/Users/test/old-color")
    #expect(metasBefore[0].colorSeed != nil)

    // User sets a budget on the same (soon-to-be-merged) project.
    context.insert(ProjectBudget(projectPath: "/Users/test/old-color", dailyLimitUSD: 5))
    try context.save()

    // Merge old → new.
    let manager = ProjectPathAliasManager(context: context)
    try manager.upsert(
        sourcePath: "/Users/test/old-color",
        canonicalPath: "/Users/test/new-color"
    )
    _ = try await coordinator.runOnce()

    // Both path-keyed user rows followed the merge (not orphaned).
    let ctx2 = ModelContext(container)
    let metasAfter = try ctx2.fetch(FetchDescriptor<ProjectMeta>())
    #expect(metasAfter.contains { $0.projectPath == "/Users/test/new-color" })
    #expect(!metasAfter.contains { $0.projectPath == "/Users/test/old-color" })
    let budgetsAfter = try ctx2.fetch(FetchDescriptor<ProjectBudget>())
    #expect(budgetsAfter.count == 1)
    #expect(budgetsAfter[0].projectPath == "/Users/test/new-color")
    #expect(budgetsAfter[0].dailyLimitUSD == 5)
}

/// Two clones, one with turns in a subfolder too, and a third project: what
/// merging and separating them must move and what it must leave.
private struct TwoClones {
    let root: URL
    let container: ModelContainer
    let coordinator: ScanCoordinator

    init() throws {
        func line(_ id: String, _ cwd: String, day: String, cost: Double) -> String {
            makeAssistantLine(timestamp: "2026-04-\(day)T12:00:00.000Z", inputTokens: 100, outputTokens: 50,
                              storedCost: cost, messageId: id, requestId: id, cwd: cwd, sessionId: "sess-\(id)")
        }
        root = try makeFixtureRoot(withLines: [
            line("a1", "/Users/test/api", day: "29", cost: 0.10),
            line("a2", "/Users/test/api", day: "30", cost: 0.20),
            line("a3", "/Users/test/api/.worktrees/fix/web", day: "30", cost: 0.40),
            line("b1", "/Users/test/api-https", day: "30", cost: 0.80),
            line("c1", "/Users/test/other", day: "30", cost: 1.60),
        ])
        container = try makeInMemoryContainer()
        coordinator = Self.launch(container, root)
    }

    private static func launch(_ container: ModelContainer, _ root: URL) -> ScanCoordinator {
        ScanCoordinator(
            container: container,
            configuration: .init(costMode: .display, watcherMode: .manual, probeStatsCache: false),
            resolver: ClaudePathResolver(environment: ["CLAUDE_CONFIG_DIR": root.path]))
    }

    /// A scan that dies once its moved turns are saved, then the next launch:
    /// it has the store, and nothing the dead one held in memory.
    @ScanActor
    func dieBeforeTheRollupsAndRelaunch() async throws {
        struct Crash: Error {}
        coordinator.beforeRecomputeHook = { throw Crash() }
        await #expect(throws: Crash.self) { _ = try await coordinator.runOnce() }
        _ = try await Self.launch(container, root).runOnce()
    }

    func state() throws -> [[String]] {
        [try projects().map { "\($0) \($1)" }.sorted(), try rollups(), try sessions().map { "\($0) \($1)" }.sorted()]
    }

    func notes() throws -> [String] {
        try ModelContext(container).fetch(FetchDescriptor<ClaudeCodeMeta>()).map(\.key)
            .filter { $0.hasPrefix(ClaudeCodeMetaKey.separatedProjectPrefix) }
    }

    func projects() throws -> [String: [String]] {
        let rows = try ModelContext(container).fetch(FetchDescriptor<TokenSample>())
        return Dictionary(grouping: rows, by: { $0.projectPath ?? "" }).mapValues { $0.compactMap(\.sessionId).sorted() }
    }

    /// Every project's days, as `path date: cents, output tokens, sessions`.
    func rollups() throws -> [String] {
        try ModelContext(container).fetch(FetchDescriptor<ProjectDailyAggregate>())
            .map { "\($0.projectPath) \($0.date): \(($0.totalCostUSD * 100).rounded()) \($0.outputTokens) \($0.sessionCount)" }.sorted()
    }

    func sessions() throws -> [String: String] {
        let rows = try ModelContext(container).fetch(FetchDescriptor<SessionInfo>())
        return Dictionary(uniqueKeysWithValues: rows.map { ($0.sessionId, $0.projectPath) })
    }

    func budgets() throws -> [String: Double?] {
        let rows = try ModelContext(container).fetch(FetchDescriptor<ProjectBudget>())
        return Dictionary(uniqueKeysWithValues: rows.map { ($0.projectPath, $0.dailyLimitUSD) })
    }

    func manager() -> ProjectPathAliasManager { ProjectPathAliasManager(context: ModelContext(container)) }
}

/// Deleting an alias is how the Project aliases window separates two projects,
/// and it says they are separate within seconds (#681). Both ways there: the
/// pass its button asks for, and a scan that comes first.
@ScanActor
@Test(arguments: [true, false])
func deletingAnAliasGivesItsTurnsBack(byButton: Bool) async throws {
    let store = try TwoClones()
    defer { try? FileManager.default.removeItem(at: store.root) }
    func settle() async throws {
        if byButton { _ = try await store.coordinator.runAliasMigrationOnly() } else { _ = try await store.coordinator.runOnce() }
    }
    _ = try await store.coordinator.runOnce()
    let apart = (try store.projects(), try store.rollups(), try store.sessions())
    #expect(apart.0["/Users/test/api"] == ["sess-a1", "sess-a2", "sess-a3"])

    try store.manager().upsert(sourcePath: "/Users/test/api", canonicalPath: "/Users/test/api-https", autoGenerated: true)
    try await settle()
    #expect(try store.projects() == ["/Users/test/api-https": ["sess-a1", "sess-a2", "sess-a3", "sess-b1"],
                                     "/Users/test/other": ["sess-c1"]])

    try store.manager().remove(sourcePath: "/Users/test/api", rejectAutoMerge: true)
    try await settle()
    #expect(try store.projects() == apart.0)
    #expect(try store.rollups() == apart.1)
    #expect(try store.sessions() == apart.2)
    // Done once: the note is gone, and the next cycles leave everything there.
    let notes = try ModelContext(store.container).fetch(FetchDescriptor<ClaudeCodeMeta>())
        .filter { $0.key.hasPrefix(ClaudeCodeMetaKey.separatedProjectPrefix) }
    #expect(notes.isEmpty)
    _ = try await store.coordinator.runOnce()
    #expect(try store.rollups() == apart.1)
}

/// Pacer dies in the middle of an undo, between two pages of moved turns or
/// after the last one: the next launch has only the note to know that days and
/// sessions are still to be rebuilt.
@ScanActor
@Test(arguments: [true, false])
func anUndoCutShortIsFinishedAtTheNextLaunch(betweenPages: Bool) async throws {
    let store = try TwoClones()
    defer { try? FileManager.default.removeItem(at: store.root) }
    _ = try await store.coordinator.runOnce()
    let apart = try store.state()
    try store.manager().upsert(sourcePath: "/Users/test/api", canonicalPath: "/Users/test/api-https")
    _ = try await store.coordinator.runOnce()
    try store.manager().remove(sourcePath: "/Users/test/api", rejectAutoMerge: true)
    if betweenPages {
        let page = ModelContext(store.container)
        for turn in try page.fetch(FetchDescriptor<TokenSample>()) where turn.sessionId == "sess-a1" {
            turn.projectPath = "/Users/test/api"
        }
        try page.save()
    }
    try await store.dieBeforeTheRollupsAndRelaunch()
    #expect(try store.state() == apart)
    #expect(try store.notes().isEmpty)
}

/// The same for a merge.
@ScanActor
@Test func aMergeCutShortIsFinishedAtTheNextLaunch() async throws {
    let store = try TwoClones(), whole = try TwoClones()
    defer { for s in [store, whole] { try? FileManager.default.removeItem(at: s.root) } }
    for s in [store, whole] {
        _ = try await s.coordinator.runOnce()
        try s.manager().upsert(sourcePath: "/Users/test/api", canonicalPath: "/Users/test/api-https")
    }
    _ = try await whole.coordinator.runOnce()
    try await store.dieBeforeTheRollupsAndRelaunch()
    #expect(try store.state() == whole.state())
}

/// An alias pointed elsewhere takes its turns along, so that deleting it gives
/// them all back; also when both happen before a scan, and when the edit named
/// another project to merge (`remove` without a rejection, then an insert).
@ScanActor
@Test(arguments: [true, false])
func aChangedAliasGivesItsTurnsBack(scanBetween: Bool) async throws {
    let store = try TwoClones()
    defer { try? FileManager.default.removeItem(at: store.root) }
    _ = try await store.coordinator.runOnce()
    let apart = try store.state()
    try store.manager().upsert(sourcePath: "/Users/test/api", canonicalPath: "/Users/test/api-https")
    _ = try await store.coordinator.runOnce()
    for next in ["/Users/test/other", "/Users/test/else"] {
        try store.manager().upsert(sourcePath: "/Users/test/api", canonicalPath: next)
        guard scanBetween else { continue }
        _ = try await store.coordinator.runOnce()
        #expect(try store.projects()[next]?.starts(with: ["sess-a1", "sess-a2", "sess-a3"]) == true)
        #expect(try store.projects()["/Users/test/api-https"] == ["sess-b1"])
    }
    try store.manager().remove(sourcePath: "/Users/test/api")
    _ = try await store.coordinator.runOnce()
    #expect(try store.state() == apart)
    #expect(try store.notes().isEmpty)
}

/// A merge moves a budget, and never throws one away.
@ScanActor
@Test(arguments: [true, false])
func aBudgetSurvivesAMergeAndItsUndoing(byButton: Bool) async throws {
    let store = try TwoClones()
    defer { try? FileManager.default.removeItem(at: store.root) }
    func settle() async throws {
        if byButton { _ = try await store.coordinator.runAliasMigrationOnly() } else { _ = try await store.coordinator.runOnce() }
    }
    _ = try await store.coordinator.runOnce()
    let context = ModelContext(store.container)
    context.insert(ProjectBudget(projectPath: "/Users/test/api", dailyLimitUSD: 5))
    context.insert(ProjectBudget(projectPath: "/Users/test/api-https", dailyLimitUSD: 7))
    context.insert(ProjectBudget(projectPath: "/Users/test/other", dailyLimitUSD: 9))
    try context.save()

    // Both have one: the merged project keeps its own, and the other's waits.
    try store.manager().upsert(sourcePath: "/Users/test/api", canonicalPath: "/Users/test/api-https")
    try await settle()
    #expect(try store.budgets() == ["/Users/test/api": 5, "/Users/test/api-https": 7, "/Users/test/other": 9])
    try store.manager().remove(sourcePath: "/Users/test/api", rejectAutoMerge: true)
    try await settle()
    #expect(try store.budgets() == ["/Users/test/api": 5, "/Users/test/api-https": 7, "/Users/test/other": 9])

    // Only the one merged has a budget: it goes along.
    try store.manager().upsert(sourcePath: "/Users/test/other", canonicalPath: "/Users/test/else")
    try await settle()
    #expect(try store.budgets() == ["/Users/test/api": 5, "/Users/test/api-https": 7, "/Users/test/else": 9])
    // And comes back, through a second merge and its undoing too.
    try store.manager().upsert(sourcePath: "/Users/test/else", canonicalPath: "/Users/test/third")
    try await settle()
    try store.manager().remove(sourcePath: "/Users/test/else", rejectAutoMerge: true)
    try await settle()
    #expect(try store.budgets() == ["/Users/test/api": 5, "/Users/test/api-https": 7, "/Users/test/else": 9])
    try store.manager().remove(sourcePath: "/Users/test/other", rejectAutoMerge: true)
    try await settle()
    #expect(try store.budgets() == ["/Users/test/api": 5, "/Users/test/api-https": 7, "/Users/test/other": 9])
}

/// Which turns a deleted alias gives back, where the store says less or more
/// than one alias is involved.
@ScanActor
@Test func onlyTurnsTheDeletedAliasMovedGoBack() throws {
    let container = try makeInMemoryContainer()
    let context = ModelContext(container)
    func insert(_ id: String, in project: String, from folder: String?) {
        let at = Date(timeIntervalSince1970: 1_793_000_000)
        context.insert(TokenSample(sampledAt: at, date: "2026-10-26", model: "claude-opus-5-5",
                                   inputTokens: 1, outputTokens: 1, cacheReadTokens: 0, cacheCreation5mTokens: 0,
                                   cacheCreation1hTokens: 0, dedupKey: id,
                                   projectPath: project, originalProjectPath: folder))
    }
    // /w/a was merged into /w/b, and /w/b into /w/c.
    insert("from-a", in: "/w/c", from: "/w/a")
    insert("from-b", in: "/w/c", from: "/w/b")
    insert("from-c", in: "/w/c", from: "/w/c")
    insert("no-folder", in: "/w/c", from: nil)
    insert("desktop", in: "/w/c", from: "/sandbox/session")
    insert("elsewhere", in: "/w/d", from: "/w/a")
    try context.save()
    func projects() throws -> [String: String] {
        let rows = try ModelContext(container).fetch(FetchDescriptor<TokenSample>())
        return Dictionary(uniqueKeysWithValues: rows.map { ($0.dedupKey ?? "", $0.projectPath ?? "") })
    }

    let persister = try SamplePersister(context: context)
    persister.walkPageSize = 2
    #expect(try persister.separateSamples(removed: ["/w/a": "/w/b"], aliases: ["/w/b": "/w/c"]) == 1)
    #expect(try projects() == ["from-a": "/w/a", "from-b": "/w/c", "from-c": "/w/c",
                               "no-folder": "/w/c", "desktop": "/w/c", "elsewhere": "/w/d"])
    #expect(try persister.separateSamples(removed: ["/w/b": "/w/c"], aliases: [:]) == 1)
    #expect(try projects()["from-b"] == "/w/b")

    // Both at once, as when two are deleted before a scan.
    for row in try context.fetch(FetchDescriptor<TokenSample>()) where row.dedupKey?.hasPrefix("from-") == true {
        row.projectPath = "/w/c"
    }
    try context.save()
    #expect(try persister.separateSamples(removed: ["/w/a": "/w/b", "/w/b": "/w/c"], aliases: [:]) == 2)
    #expect(try projects()["from-a"] == "/w/a")
    #expect(try projects()["from-b"] == "/w/b")
    #expect(try projects()["from-c"] == "/w/c")
}

@ScanActor
@Test func coordinatorAliasFingerprintMigrationRecomputesOnlyAffectedSessions() async throws {
    // Regression: adding/auto-detecting an alias used to trigger a
    // full-table re-canonicalization (`canonicalizeProjectPaths`) plus
    // an all-sessions SessionInfo rebuild on the MainActor — measured at
    // ~19 s on the live store (mig=12.2s + sessR=5.9s for ~450 sessions),
    // which froze scrolling into a beachball. The alias-fingerprint path
    // now scopes the canonicalization to samples under the alias source
    // and recomputes only the sessions those samples belong to.
    let lineA = makeAssistantLine(
        timestamp: "2026-04-30T12:00:00.000Z",
        messageId: "msg-a", requestId: "req-a",
        cwd: "/Users/test/proj-a", sessionId: "sess-a"
    )
    let lineB = makeAssistantLine(
        timestamp: "2026-04-30T13:00:00.000Z",
        messageId: "msg-b", requestId: "req-b",
        cwd: "/Users/test/proj-b", sessionId: "sess-b"
    )
    let root = try makeFixtureRoot(withLines: [lineA, lineB])
    defer { try? FileManager.default.removeItem(at: root) }
    let resolver = ClaudePathResolver(environment: ["CLAUDE_CONFIG_DIR": root.path])

    let container = try makeInMemoryContainer()
    let coordinator = ScanCoordinator(
        container: container,
        configuration: .init(costMode: .display, watcherMode: .manual, probeStatsCache: false),
        resolver: resolver
    )

    // First scan ingests both sessions.
    _ = try await coordinator.runOnce()
    let context = ModelContext(container)
    #expect(try context.fetchCount(FetchDescriptor<SessionInfo>()) == 2)

    // Add an alias that only affects proj-a.
    let manager = ProjectPathAliasManager(context: context)
    try manager.upsert(
        sourcePath: "/Users/test/proj-a",
        canonicalPath: "/Users/test/proj-a-renamed"
    )

    // The alias-fingerprint cycle must recompute ONLY sess-a (the moved
    // session), not both. Pre-fix this was `== 2` (every session).
    let report = try await coordinator.runOnce()
    #expect(report.sessionRecomputeStats.sessionsUpserted == 1)

    // sess-a follows the rename; sess-b stays put.
    let sessions = try ModelContext(container).fetch(FetchDescriptor<SessionInfo>())
    #expect(sessions.count == 2)
    #expect(sessions.first { $0.sessionId == "sess-a" }?.projectPath == "/Users/test/proj-a-renamed")
    #expect(sessions.first { $0.sessionId == "sess-b" }?.projectPath == "/Users/test/proj-b")
}

@ScanActor
@Test func coordinatorWithoutOAuthClientDoesNotPoll() async throws {
    // Without an oauthClient the poller is never constructed — verify
    // by running a simple manual cycle and checking no
    // RateLimitSamples appear.
    let line = makeAssistantLine(
        timestamp: "2026-04-30T12:00:00.000Z",
        messageId: "y", requestId: "y"
    )
    let root = try makeFixtureRoot(withLines: [line])
    defer { try? FileManager.default.removeItem(at: root) }
    let resolver = ClaudePathResolver(environment: ["CLAUDE_CONFIG_DIR": root.path])

    let container = try makeInMemoryContainer()
    let coordinator = ScanCoordinator(
        container: container,
        configuration: .init(costMode: .display, watcherMode: .manual, probeStatsCache: false),
        resolver: resolver
        // no oauthClient → no polling
    )
    _ = try await coordinator.runOnce()

    let context = ModelContext(container)
    let count = try context.fetchCount(FetchDescriptor<RateLimitSample>())
    #expect(count == 0)
}
