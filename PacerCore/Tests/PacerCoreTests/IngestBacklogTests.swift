import Foundation
import SwiftData
import Synchronization
import Testing
@testable import PacerCore

/// `pacer_ingest_lag_seconds` (#608): how long the oldest transcript change
/// Pacer has heard about has waited to be ingested. Pending changes read as
/// their age, nothing pending as 0, and no watcher as no value at all.
@Suite struct IngestBacklogTests {

    private let t0 = Date(timeIntervalSince1970: 1_800_000_000)

    // MARK: - The backlog

    @Test func nothingIsMeasuredWithoutAWatcher() {
        let backlog = IngestBacklog()
        backlog.heard(at: t0)
        #expect(backlog.lagSeconds(at: t0.addingTimeInterval(30)) == nil)
    }

    @Test func nothingPendingIsZeroNotTheAgeOfTheLastChange() {
        let backlog = IngestBacklog()
        backlog.watcherStarted()
        #expect(backlog.lagSeconds(at: t0) == 0)
        backlog.heard(at: t0)
        backlog.taken()
        backlog.committed()
        // An hour idle after catching up is still caught up.
        #expect(backlog.lagSeconds(at: t0.addingTimeInterval(3600)) == 0)
    }

    @Test func aPendingChangeReadsAsItsAgeUntilItsCycleCommits() {
        let backlog = IngestBacklog()
        backlog.watcherStarted()
        backlog.heard(at: t0)
        backlog.heard(at: t0.addingTimeInterval(20))
        // The oldest change sets the age.
        #expect(backlog.lagSeconds(at: t0.addingTimeInterval(45)) == 45)
        // Taken by a cycle still running: still waiting.
        backlog.taken()
        #expect(backlog.lagSeconds(at: t0.addingTimeInterval(60)) == 60)
        backlog.committed()
        #expect(backlog.lagSeconds(at: t0.addingTimeInterval(61)) == 0)
    }

    /// A change heard while a cycle runs waits for the next one.
    @Test func aChangeHeardDuringACycleOutlivesItsCommit() {
        let backlog = IngestBacklog()
        backlog.watcherStarted()
        backlog.heard(at: t0)
        backlog.taken()
        backlog.heard(at: t0.addingTimeInterval(10))
        backlog.committed()
        #expect(backlog.lagSeconds(at: t0.addingTimeInterval(25)) == 15)
    }

    /// A cycle that starts with nothing heard (the backstop's walk) adds no lag.
    @Test func aCycleThatTookNothingAddsNothing() {
        let backlog = IngestBacklog()
        backlog.watcherStarted()
        backlog.taken()
        #expect(backlog.lagSeconds(at: t0.addingTimeInterval(120)) == 0)
    }

    /// A cycle that failed after taking its changes leaves them waiting.
    @Test func aFailedCycleLeavesItsChangesWaiting() {
        let backlog = IngestBacklog()
        backlog.watcherStarted()
        backlog.heard(at: t0)
        backlog.taken()
        // No commit. The next cycle takes what is new and nothing is lost.
        backlog.taken()
        #expect(backlog.lagSeconds(at: t0.addingTimeInterval(90)) == 90)
    }

    @Test func theLastWatcherToStopForgetsWhatWasWaiting() {
        let backlog = IngestBacklog()
        backlog.watcherStarted()
        backlog.watcherStarted()
        backlog.heard(at: t0)
        backlog.watcherStopped()
        #expect(backlog.lagSeconds(at: t0.addingTimeInterval(5)) == 5)
        backlog.watcherStopped()
        #expect(backlog.lagSeconds(at: t0.addingTimeInterval(5)) == nil)
        backlog.watcherStarted()
        #expect(backlog.lagSeconds(at: t0.addingTimeInterval(5)) == 0)
    }

    // MARK: - Through the watcher

    /// The watcher records what it buffers, a cycle's drain takes it, and the
    /// commit clears it.
    @Test func theWatcherFeedsTheBacklog() async {
        let backlog = IngestBacklog()
        let watcher = JSONLWatcher(mode: .manual, backlog: backlog)
        #expect(backlog.lagSeconds(at: t0) == nil)
        await watcher.start(roots: [])
        #expect(backlog.lagSeconds(at: t0) == 0)

        await watcher.noteChangedPathsForTesting(["/tmp/a.jsonl"], heardAt: t0)
        #expect(backlog.lagSeconds(at: t0.addingTimeInterval(7)) == 7)
        #expect(watcher.consumeChangedPaths() == ["/tmp/a.jsonl"])
        #expect(backlog.lagSeconds(at: t0.addingTimeInterval(9)) == 9)
        watcher.ingestCommitted()
        #expect(backlog.lagSeconds(at: t0.addingTimeInterval(9)) == 0)

        // A drain with nothing buffered, then a commit: still nothing.
        #expect(watcher.consumeChangedPaths().isEmpty)
        watcher.ingestCommitted()
        #expect(backlog.lagSeconds(at: t0.addingTimeInterval(300)) == 0)

        // Stopping twice uncounts once.
        await watcher.stop()
        await watcher.stop()
        #expect(backlog.lagSeconds(at: t0) == nil)
    }

    /// Between an FSEvent and the scan's reader: the callback queue and the
    /// record, coalesce and backstop tasks all run at the incremental cycles'
    /// priority, not utility (#608). Each was one more wait on a loaded Mac,
    /// and all of them came before the change was stamped as heard.
    @Test func theWatchersTriggerPathRunsAtDefault() {
        #expect(JSONLWatcher.triggerPriority == ScanCoordinator.incrementalPriority)
        #expect(JSONLWatcher.fsEventsQoS == .default)
        #expect(FSEventStreamWrapper(handler: { _ in }, qos: JSONLWatcher.fsEventsQoS).queueQoS == .default)
        // The wrapper's own default is unchanged for any other user.
        #expect(FSEventStreamWrapper(handler: { _ in }).queueQoS == .utility)
    }

    // MARK: - Through the coordinator

    /// A real cycle's commit clears what its drain took.
    @ScanActor
    @Test func aCoordinatorCommitClearsTheBacklog() async throws {
        let r = try ScanCyclePriorityTests.root(files: ["a.jsonl": [ScanCyclePriorityTests.line("1", at: Date())]])
        defer { try? FileManager.default.removeItem(at: r) }
        let backlog = IngestBacklog()
        let coordinator = ScanCyclePriorityTests.coordinator(
            root: r, container: try PacerStore.makeInMemoryContainer(), backlog: backlog)
        let watcher = coordinator.watcherForTesting
        await watcher.start(roots: [])
        await watcher.noteChangedPathsForTesting([Self.transcript(in: r, "a.jsonl").path],
                                                 heardAt: Date().addingTimeInterval(-20))
        #expect((backlog.lagSeconds(at: Date()) ?? 0) >= 20)

        let report = try await coordinator.runOnce()
        #expect(report.persisterStats.inserted == 1)
        #expect(backlog.lagSeconds(at: Date()) == 0)
        await watcher.stop()
    }

    /// The transcripts written while Pacer was down count as waiting from
    /// launch until the cold start commits them: the gauge must not read 0
    /// (caught up) through a catch-up that takes minutes on a loaded Mac.
    @Test(.timeLimit(.minutes(5)))
    func theLaunchsCatchUpIsWaitingUntilTheColdStartCommits() async throws {
        let r = try ScanCyclePriorityTests.root(files: ["a.jsonl": [ScanCyclePriorityTests.line("1", at: Date())]])
        defer { try? FileManager.default.removeItem(at: r) }
        let backlog = IngestBacklog()
        let ended = Flag()
        let coordinator = ScanCoordinator(
            container: try PacerStore.makeInMemoryContainer(),
            configuration: .init(costMode: .display, watcherMode: .manual, probeStatsCache: false,
                                 onFirstCycleEnded: { ended.set() }, ingestBacklog: backlog),
            resolver: ClaudePathResolver(environment: ["CLAUDE_CONFIG_DIR": r.path]))
        let during = LagLog()
        await Self.recordLag(of: backlog, in: coordinator, into: during)
        #expect(backlog.lagSeconds(at: Date()) == nil)

        let run = Task.detached(priority: ScanCoordinator.loopPriority) {
            try await coordinator.runForever()
        }
        try await ScanCyclePriorityTests.waitFor { ended.isSet }
        // Before the cold start, and inside it once its drain has taken the
        // launch's mark: waiting since launch (asked 10 s on, so at least 10).
        let seen = during.values
        #expect(seen.count == 2)
        #expect(seen.allSatisfy { ($0 ?? 0) >= 10 }, "\(seen)")
        // Its commit: caught up.
        #expect(backlog.lagSeconds(at: Date().addingTimeInterval(10)) == 0)

        await coordinator.stop()
        _ = try await run.value
        #expect(backlog.lagSeconds(at: Date()) == nil)
    }

    /// A cycle that fails after draining the watcher's hints used to lose
    /// them: the next cycle read only what was heard since, and its commit
    /// cleared the lag over a transcript nothing had read. Now the cycle
    /// after a failure walks every file, and the lag holds until it commits.
    @ScanActor
    @Test func aCycleThatFailsAfterTakingItsHintsWalksEveryFileNext() async throws {
        let r = try ScanCyclePriorityTests.root(files: ["a.jsonl": [ScanCyclePriorityTests.line("1", at: Date())]])
        defer { try? FileManager.default.removeItem(at: r) }
        let container = try PacerStore.makeInMemoryContainer()
        let backlog = IngestBacklog()
        let coordinator = ScanCyclePriorityTests.coordinator(root: r, container: container, backlog: backlog)
        let watcher = coordinator.watcherForTesting
        await watcher.start(roots: [])
        _ = try await coordinator.runOnce()
        #expect(!coordinator.walkEveryFileNextCycleForTesting)

        // `a` gains a turn, heard 30 s ago; its cycle fails after reading it.
        let a = Self.transcript(in: r, "a.jsonl")
        try ScanCyclePriorityTests.append(ScanCyclePriorityTests.line("2", at: Date()), to: a)
        await watcher.noteChangedPathsForTesting([a.path], heardAt: Date().addingTimeInterval(-30))
        coordinator.afterTranscriptReadHook = { throw Boom() }
        await #expect(throws: Boom.self) { try await coordinator.runOnce() }
        coordinator.afterTranscriptReadHook = nil
        #expect(coordinator.walkEveryFileNextCycleForTesting)
        #expect((backlog.lagSeconds(at: Date()) ?? 0) >= 30)

        // Only `b` is heard next. The walk reads `a` again too.
        let b = Self.transcript(in: r, "b.jsonl")
        try (ScanCyclePriorityTests.line("3", at: Date()) + "\n").write(to: b, atomically: true, encoding: .utf8)
        await watcher.noteChangedPathsForTesting([b.path])
        let next = try await coordinator.runOnce()
        #expect(next.scanProgress.filesScanned == 2)
        #expect(!coordinator.walkEveryFileNextCycleForTesting)
        #expect(try ModelContext(container).fetchCount(FetchDescriptor<TokenSample>()) == 3)
        #expect(backlog.lagSeconds(at: Date()) == 0)
        await watcher.stop()
    }

    struct Boom: Error {}

    private static func transcript(in root: URL, _ name: String) -> URL {
        root.appendingPathComponent("projects/-tmp-priority/\(name)")
    }

    @ScanActor
    private static func recordLag(of backlog: IngestBacklog, in coordinator: ScanCoordinator,
                                  into log: LagLog) {
        coordinator.beforeStartupPruneHook = {
            log.append(backlog.lagSeconds(at: Date().addingTimeInterval(10)))
        }
        coordinator.afterTranscriptReadHook = {
            log.append(backlog.lagSeconds(at: Date().addingTimeInterval(10)))
        }
    }

    final class Flag: Sendable {
        private let value = Mutex(false)
        func set() { value.withLock { $0 = true } }
        var isSet: Bool { value.withLock { $0 } }
    }

    final class LagLog: Sendable {
        private let entries = Mutex<[Int?]>([])
        func append(_ lag: Int?) { entries.withLock { $0.append(lag) } }
        var values: [Int?] { entries.withLock { $0 } }
    }

    // MARK: - On the API

    @Test func theGaugeReadsThePendingAge() {
        let text = PacerMetrics(snapshot: payload(lag: 42), version: "1.0", build: "1").prometheusText()
        #expect(text.contains("pacer_ingest_lag_seconds 42\n"))
        #expect(text.contains("# HELP pacer_ingest_lag_seconds Seconds the oldest unread transcript change has waited to be ingested; 0 when caught up.\n"))
        #expect(text.contains("# TYPE pacer_ingest_lag_seconds gauge\n"))
    }

    @Test func theGaugeReadsZeroWhenCaughtUp() {
        let text = PacerMetrics(snapshot: payload(lag: 0), version: "1.0", build: "1").prometheusText()
        #expect(text.contains("pacer_ingest_lag_seconds 0\n"))
        // One global series: no account label.
        #expect(!text.contains("pacer_ingest_lag_seconds{"))
    }

    @Test func theGaugeIsAbsentWhereNothingWatches() {
        let text = PacerMetrics(snapshot: payload(lag: nil), version: "1.0", build: "1").prometheusText()
        #expect(!text.contains("pacer_ingest_lag_seconds"))
    }

    /// Served answers read the backlog when served, not when built: a payload
    /// built while caught up must not hide a change waiting since.
    @Test func theAPIReadsTheLagWhenItAnswers() throws {
        let backlog = IngestBacklog()
        backlog.watcherStarted()
        let snapshot = PacerAPISnapshot(
            builtAt: t0, unscoped: payload(lag: 0), byAccount: ["acct": payload(lag: 0)],
            accounts: PacerAccountList(schemaVersion: 1, generatedAt: t0, activeAccountId: nil, accounts: []),
            todayModels: [], todayModelsByAccount: [:], limits: [:], configRoots: [:],
            ingestBacklog: backlog)
        backlog.heard(at: t0.addingTimeInterval(10))
        let now = t0.addingTimeInterval(70)

        #expect(snapshot.payload(account: nil, at: now)?.dataSource.ingestLagSeconds == 60)
        #expect(snapshot.payload(account: "acct", at: now)?.dataSource.ingestLagSeconds == 60)
        let text = snapshot.metrics(account: nil, now: now, version: "1.0", build: "1").prometheusText()
        #expect(text.contains("pacer_ingest_lag_seconds 60\n"))

        // In JSON, beside the other freshness fields.
        let json = try #require(try snapshot.payload(account: nil, at: now)?.encodedJSON())
        #expect(json.contains("\"ingestLagSeconds\" : 60"))
    }

    /// Additive: a payload without the field (an older Pacer's) still decodes,
    /// and one with nothing to report omits it.
    @Test func theFieldIsAdditive() throws {
        let json = try payload(lag: nil).encodedJSON()
        #expect(!json.contains("ingestLagSeconds"))
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        let decoded = try decoder.decode(PacerSnapshotPayload.self, from: Data(json.utf8))
        #expect(decoded.dataSource.ingestLagSeconds == nil)
        let withLag = try decoder.decode(PacerSnapshotPayload.self, from: Data(try payload(lag: 3).encodedJSON().utf8))
        #expect(withLag.dataSource.ingestLagSeconds == 3)
        // A rebase keeps it: it has no date to be recomputed from.
        #expect(withLag.rebased(to: t0.addingTimeInterval(99)).dataSource.ingestLagSeconds == 3)
    }

    private func payload(lag: Int?) -> PacerSnapshotPayload {
        PacerSnapshotPayload(
            schemaVersion: 1, generatedAt: t0,
            limits: .init(fiveHour: nil, sevenDay: nil),
            cost: .init(todayUSD: 0, weekUSD: 0, monthUSD: 0, allTimeUSD: 0,
                        projectedTodayUSD: nil, projectedTodayLowUSD: nil, projectedTodayHighUSD: nil,
                        projectedMonthUSD: nil, projectedMonthLowUSD: nil, projectedMonthHighUSD: nil),
            tokens: .init(todayInput: 0, todayOutput: 0, todayCacheRead: 0, todayTotal: 0),
            pace: .init(percentile: nil, status: nil),
            session: nil, overageUSD: 0,
            dataSource: .init(source: "oauth", lastSampleAt: nil, ageSeconds: nil, forecastFresh: false,
                              ingestLagSeconds: lag))
    }
}
