import Foundation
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
