#if canImport(CDuckDB)
import PacerTestSandbox
import CDuckDB
import Foundation
import SwiftData
import Synchronization
import Testing
@testable import PacerCore

/// The archive kept equal to the store (#433).
///
/// The store rewrites a row in place: a streamed message when its finished
/// copy arrives (more output), and since 0.8.0 a finished one when a full
/// re-read brings pricing detail the row predates (EQUAL output; input and
/// cache change). The reconcile compared output only, so the second kind was
/// never re-archived, and one Mac's hourly check failed on every check from
/// 0.8.2 on. It now compares every field the store rewrites, and the
/// duplicate collapse keeps the copy the reconcile appended.
///
/// Every number below is written out by hand. `RawArchive` and `ArchiveSync`
/// live in the app target, beside DuckDB, so this runs where DuckDB is linked:
/// `bin/dev-ingest-parity.sh --fixtures` (CI's app job).
///
/// Serialized: the integrity check counts into the process-wide
/// `TelemetryCounters`, which one test reads.
@Suite("Raw archive reconcile", .serialized)
struct RawArchiveReconcileTests {

    static let opus = "claude-opus-5-5"

    /// Noon yesterday: a whole day before today, which the integrity check
    /// compares, and inside the reconcile's 30-day window.
    static let yesterdayNoon: Date = {
        let cal = Calendar.current
        let today = cal.startOfDay(for: Date())
        return cal.date(byAdding: .hour, value: -12, to: today)!
    }()
    static let yesterday = TokenSample.formatDate(yesterdayNoon)

    static func tempURL() throws -> URL {
        let dir = TestSandbox.root
            .appendingPathComponent("pacer-reconcile-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir.appendingPathComponent("raw-archive.duckdb")
    }

    static func breakdown(_ input: Int64, _ output: Int64, _ cacheRead: Int64,
                          _ cc5m: Int64, _ cc1h: Int64) -> TokenBreakdown {
        TokenBreakdown(inputTokens: input, outputTokens: output, cacheReadTokens: cacheRead,
                       cacheCreation5mTokens: cc5m, cacheCreation1hTokens: cc1h)
    }

    static func row(_ key: String, _ b: TokenBreakdown, at: Date = yesterdayNoon,
                    account: String? = nil, speed: String? = nil, geo: String? = nil) -> ArchiveRow {
        ArchiveRow(
            sampledAt: at, date: TokenSample.formatDate(at),
            localHour: Calendar.current.component(.hour, from: at), model: opus,
            breakdown: b, sourceCostUSD: nil, dedupKey: key, sessionId: "s",
            originalProjectPath: "/tmp/p", ccVersion: "2.1.1", accountId: account,
            speed: speed, inferenceGeo: geo)
    }

    static func sample(_ key: String, _ b: TokenBreakdown, at: Date = yesterdayNoon,
                       cost: Double? = nil) -> TokenSample {
        TokenSample(
            sampledAt: at, date: TokenSample.formatDate(at), model: opus,
            inputTokens: b.inputTokens, outputTokens: b.outputTokens,
            cacheReadTokens: b.cacheReadTokens, cacheCreation5mTokens: b.cacheCreation5mTokens,
            cacheCreation1hTokens: b.cacheCreation1hTokens, sourceCostUSD: cost, dedupKey: key,
            sessionId: "s", projectPath: "/tmp/p", ccVersion: "2.1.1")
    }

    /// The one archived copy of `key`, read back.
    static func archived(_ key: String, at url: URL) throws -> [ArchiveRow] {
        let archive = try RawArchive(url: url)
        return try archive.turns(onDate: yesterday).filter { $0.dedupKey == key }
    }

    /// One `syncNewTurns` with a fresh sync, as a launch does: its throttles
    /// start clear, so the reconcile and the integrity check both run. The
    /// sync, and the archive it holds open, are gone when this returns, so
    /// the test can open the file itself (DuckDB must not have it open twice
    /// in one process).
    @ArchiveActor
    static func pass(_ container: ModelContainer, _ url: URL) -> ArchiveSync.ReconcileCounts? {
        let sync = ArchiveSync(container: container, archiveURL: url)
        sync.syncNewTurns()
        return sync.lastReconcile
    }

    /// `pass` with the store-duplicate repair's hand-off: whether it left a
    /// full reconcile due.
    @ArchiveActor
    static func passNeedingFull(_ container: ModelContainer, _ url: URL,
                                repair: @escaping @Sendable () -> Void) -> Bool {
        let sync = ArchiveSync(container: container, archiveURL: url, requestDuplicateRepair: repair)
        sync.syncNewTurns()
        return sync.needsFullReconcile
    }

    static func verdict(_ container: ModelContainer) throws -> String? {
        let key = ClaudeCodeMetaKey.archiveIntegrity
        return try ModelContext(container).fetch(FetchDescriptor<ClaudeCodeMeta>(
            predicate: #Predicate<ClaudeCodeMeta> { $0.key == key })).first?.value
    }

    // MARK: - The collapse

    @Test("at equal output the collapse keeps the copy appended last")
    func equalOutputLatestAppendWins() throws {
        let url = try Self.tempURL()
        defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
        let archive = try RawArchive(url: url)
        // The turn as first archived, then as the store holds it after a
        // re-read patched it: same output, input and cache rewritten.
        try archive.append([Self.row("m1:r1", Self.breakdown(100, 300, 5_000, 200, 0))])
        try archive.append([Self.row("m2:r2", Self.breakdown(7, 70, 700, 0, 0))])
        try archive.append([Self.row("m1:r1", Self.breakdown(120, 300, 4_000, 0, 200))])

        #expect(try archive.collapseDuplicates() == 1)
        let kept = try archive.turns(onDate: Self.yesterday).filter { $0.dedupKey == "m1:r1" }
        #expect(kept.count == 1)
        #expect(kept.first?.breakdown == Self.breakdown(120, 300, 4_000, 0, 200))
        // 120 + 7, 300 + 70, 4,000 + 700, 0 + 0, 200 + 0.
        let t = try archive.totals()
        #expect(t == RawArchive.Totals(rows: 2, input: 127, output: 370,
                                       cacheRead: 4_700, cc5m: 0, cc1h: 200))
    }

    @Test("a streamed partial never beats its finished copy, appended before or after it")
    func finishedCopyWinsWhicheverCameLast() throws {
        let url = try Self.tempURL()
        defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
        let archive = try RawArchive(url: url)
        // Partial first (the usual order), and finished first (a partial
        // appended after its finished copy: latest-append must not win).
        try archive.append([Self.row("m1:r1", Self.breakdown(10, 1, 900, 0, 0))])
        try archive.append([Self.row("m1:r1", Self.breakdown(10, 289, 900, 0, 0))])
        try archive.append([Self.row("m2:r2", Self.breakdown(20, 412, 800, 0, 0))])
        try archive.append([Self.row("m2:r2", Self.breakdown(20, 3, 800, 0, 0))])

        #expect(try archive.collapseDuplicates() == 2)
        let rows = try archive.turns(onDate: Self.yesterday)
        #expect(rows.count == 2)
        #expect(rows.first { $0.dedupKey == "m1:r1" }?.breakdown.outputTokens == 289)
        #expect(rows.first { $0.dedupKey == "m2:r2" }?.breakdown.outputTokens == 412)
    }

    @Test("the reconcile compares against the copy the collapse keeps")
    func reconcileViewAgreesWithCollapse() throws {
        let url = try Self.tempURL()
        defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
        let archive = try RawArchive(url: url)
        let stale = Self.breakdown(100, 289, 5_000, 0, 0)
        let fresh = Self.breakdown(120, 289, 4_000, 0, 0)
        try archive.append([Self.row("m1:r1", stale)])
        try archive.append([Self.row("m1:r1", fresh)])
        try archive.append([Self.row("m1:r1", Self.breakdown(120, 1, 4_000, 0, 0))])  // late partial

        func fingerprint(_ b: TokenBreakdown) -> Int {
            ArchivedTurn.fingerprint(
                input: b.inputTokens, cacheRead: b.cacheReadTokens, cc5m: b.cacheCreation5mTokens,
                cc1h: b.cacheCreation1hTokens, sourceCostUSD: nil,
                sampledAtMicros: ArchiveRow.micros(Self.yesterdayNoon), speed: nil, inferenceGeo: nil)
        }
        let before = try #require(try archive.reconcileView(since: nil)["m1:r1"])
        #expect(before.outputTokens == 289)
        #expect(before.fingerprint == fingerprint(fresh))
        #expect(before.fingerprint != fingerprint(stale))

        #expect(try archive.collapseDuplicates() == 2)
        let after = try #require(try archive.reconcileView(since: nil)["m1:r1"])
        #expect(after.outputTokens == 289 && after.fingerprint == before.fingerprint)
    }

    @Test("the reconcile view keeps the later append across its read pages")
    func reconcileViewAcrossPages() throws {
        let url = try Self.tempURL()
        defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
        let archive = try RawArchive(url: url)
        let stale = Self.breakdown(100, 289, 5_000, 0, 0)
        let fresh = Self.breakdown(120, 289, 4_000, 0, 0)
        // Each turn's first copy on the first page, its second on the next.
        var rows = [Self.row("m1:r1", stale), Self.row("m2:r2", Self.breakdown(10, 412, 800, 0, 0))]
        for i in 0..<Int(RawArchive.reconcilePageRows) {
            rows.append(Self.row("f\(i)", Self.breakdown(1, 1, 1, 0, 0)))
        }
        rows.append(Self.row("m1:r1", fresh))
        rows.append(Self.row("m2:r2", Self.breakdown(10, 3, 800, 0, 0)))   // late partial
        try archive.append(rows)

        let view = try archive.reconcileView(since: nil)
        #expect(view.count == Int(RawArchive.reconcilePageRows) + 2)
        let fingerprint = ArchivedTurn.fingerprint(
            input: 120, cacheRead: 4_000, cc5m: 0, cc1h: 0, sourceCostUSD: nil,
            sampledAtMicros: ArchiveRow.micros(Self.yesterdayNoon), speed: nil, inferenceGeo: nil)
        #expect(view["m1:r1"]?.fingerprint == fingerprint)
        #expect(view["m2:r2"]?.outputTokens == 412)
    }

    /// The collapse's tie-break is `rowid DESC`, so it needs rowid to follow
    /// append order on the vendored engine, including after a checkpoint has
    /// compacted the row groups a collapse thinned out, which renumbers rows.
    @Test("rowid keeps append order across a compacting checkpoint")
    func rowidKeepsAppendOrderAcrossCompaction() throws {
        let url = try Self.tempURL()
        defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
        // Three row groups (122,880 rows each) of filler, with the turn's
        // stale copy near the end.
        do {
            let archive = try RawArchive(url: url)
            var rows: [ArchiveRow] = []
            for i in 0..<300_000 {
                rows.append(Self.row("f\(i)", Self.breakdown(1, 1, 1, 0, 0)))
                if i == 299_000 { rows.append(Self.row("m1:r1", Self.breakdown(100, 300, 5_000, 0, 0))) }
            }
            try archive.append(rows)
        }
        // Delete 90% of the filler, checkpoint, and look at the stale copy's
        // rowid on each side of it.
        var db: duckdb_database?
        var con: duckdb_connection?
        #expect(url.path.withCString { duckdb_open($0, &db) } == DuckDBSuccess)
        #expect(duckdb_connect(db, &con) == DuckDBSuccess)
        func scalar(_ sql: String) -> Int64 {
            var result = duckdb_result()
            #expect(sql.withCString { duckdb_query(con, $0, &result) } == DuckDBSuccess)
            defer { duckdb_destroy_result(&result) }
            return duckdb_value_int64(&result, 0, 0)
        }
        let rowidBefore = scalar("SELECT rowid FROM turn WHERE dedup_key = 'm1:r1'")
        _ = scalar("""
            DELETE FROM turn WHERE dedup_key LIKE 'f%'
              AND CAST(substr(dedup_key, 2) AS INTEGER) % 10 <> 0
            """)
        _ = scalar("CHECKPOINT")
        let rowidAfter = scalar("SELECT rowid FROM turn WHERE dedup_key = 'm1:r1'")
        let outOfOrder = scalar("""
            SELECT COUNT(*) FROM (
                SELECT CAST(substr(dedup_key, 2) AS INTEGER) AS i,
                       lag(CAST(substr(dedup_key, 2) AS INTEGER)) OVER (ORDER BY rowid) AS prev
                FROM turn WHERE dedup_key LIKE 'f%')
            WHERE prev > i
            """)
        duckdb_disconnect(&con)
        duckdb_close(&db)
        // The checkpoint did renumber (otherwise this tests nothing: if a
        // DuckDB upgrade stops compacting, thin the filler differently), and
        // kept the order.
        #expect(rowidAfter < rowidBefore)
        #expect(outOfOrder == 0)

        let archive = try RawArchive(url: url)
        try archive.append([Self.row("m1:r1", Self.breakdown(120, 300, 4_000, 0, 200))])
        #expect(try archive.collapseDuplicates() == 1)
        let kept = try archive.turns(onDate: Self.yesterday).filter { $0.dedupKey == "m1:r1" }
        #expect(kept.map(\.breakdown) == [Self.breakdown(120, 300, 4_000, 0, 200)])
    }

    // MARK: - The reconcile, end to end

    @ArchiveActor
    @Test("a row rewritten at equal output is re-archived, and the check that failed passes")
    func rewriteAtEqualOutputConverges() throws {
        let url = try Self.tempURL()
        defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
        let container = try PacerStore.makeInMemoryContainer()
        let context = ModelContext(container)
        let patched = Self.sample("m1:r1", Self.breakdown(100, 300, 5_000, 200, 0))
        context.insert(patched)
        context.insert(Self.sample("m2:r2", Self.breakdown(7, 70, 700, 0, 0)))
        // The store's rollup, as the recomputer leaves it: 100 + 7, 300 + 70,
        // 5,000 + 700, 200 + 0, 0 + 0, two turns.
        let hourly = HourlyAggregate(
            date: Self.yesterday, hour: 12, model: Self.opus, inputTokens: 107,
            outputTokens: 370, cacheReadTokens: 5_700, cacheCreation5mTokens: 200,
            cacheCreation1hTokens: 0, sampleCount: 2)
        context.insert(hourly)
        try context.save()

        // First launch: both turns archived by the forward path.
        #expect(Self.pass(container, url) == ArchiveSync.ReconcileCounts())
        #expect(try Self.verdict(container)?.hasPrefix("ok|") == true)

        // A full re-read patches m1:r1 (`SamplePersister.apply`): same output,
        // input and cache rewritten. The rollup follows: 120 + 7, 4,000 + 700,
        // 0 + 0, 200 + 0.
        patched.inputTokens = 120
        patched.cacheReadTokens = 4_000
        patched.cacheCreation5mTokens = 0
        patched.cacheCreation1hTokens = 200
        hourly.inputTokens = 127
        hourly.cacheReadTokens = 4_700
        hourly.cacheCreation5mTokens = 0
        hourly.cacheCreation1hTokens = 200
        try context.save()

        var counts = ArchiveSync.ReconcileCounts()
        counts.patched = 1
        #expect(Self.pass(container, url) == counts)
        // Re-appended and collapsed to the store's copy, before the check ran.
        #expect(try Self.archived("m1:r1", at: url).map(\.breakdown)
                == [Self.breakdown(120, 300, 4_000, 0, 200)])
        let verdict = try #require(try Self.verdict(container))
        #expect(verdict.hasPrefix("ok|"))
        #expect(verdict.contains("|checks=2|mismatches=0"))

        // Converged: nothing differs, so nothing is appended.
        #expect(Self.pass(container, url) == ArchiveSync.ReconcileCounts())
        #expect(try RawArchive(url: url).totals() == RawArchive.Totals(
            rows: 2, input: 127, output: 370, cacheRead: 4_700, cc5m: 0, cc1h: 200))
    }

    @ArchiveActor
    @Test("a source cost rewritten at equal tokens is re-archived")
    func sourceCostIsCompared() throws {
        let url = try Self.tempURL()
        defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
        let container = try PacerStore.makeInMemoryContainer()
        let context = ModelContext(container)
        // Claude Code's own `costUSD`, stored as `sourceCostUSD`; a re-read
        // that patches the row rewrites it with the tokens unchanged.
        let turn = Self.sample("m1:r1", Self.breakdown(10, 20, 30, 0, 0), cost: 0.5)
        context.insert(turn)
        context.insert(Self.sample("m2:r2", Self.breakdown(40, 50, 60, 0, 0), cost: 0.25))
        try context.save()
        #expect(Self.pass(container, url) == ArchiveSync.ReconcileCounts())
        #expect(try Self.archived("m1:r1", at: url).map(\.sourceCostUSD) == [0.5])

        turn.sourceCostUSD = 0.75
        try context.save()

        var counts = ArchiveSync.ReconcileCounts()
        counts.patched = 1
        #expect(Self.pass(container, url) == counts)
        #expect(try Self.archived("m1:r1", at: url).map(\.sourceCostUSD) == [0.75])
        #expect(try Self.archived("m2:r2", at: url).map(\.sourceCostUSD) == [0.25])
        #expect(Self.pass(container, url) == ArchiveSync.ReconcileCounts())
    }

    @ArchiveActor
    @Test("a pass that re-archives more than a batch re-archives all of it")
    func reappendsAreBatched() throws {
        let url = try Self.tempURL()
        defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
        // Two full batches and part of a third, as the first pass after an
        // upgrade finds them: every turn rewritten at equal output.
        let n = 2 * ArchiveSync.appendBatchRows + 2_000
        let container = try PacerStore.makeInMemoryContainer()
        let context = ModelContext(container)
        var samples: [TokenSample] = []
        for i in 0..<n {
            let s = Self.sample("m\(i):r\(i)", Self.breakdown(100, 50, 1_000, 0, 0),
                                at: Self.yesterdayNoon.addingTimeInterval(Double(i) / 1_000))
            context.insert(s)
            samples.append(s)
        }
        try context.save()
        #expect(Self.pass(container, url) == ArchiveSync.ReconcileCounts())

        for s in samples { s.inputTokens = 101 }
        try context.save()

        var counts = ArchiveSync.ReconcileCounts()
        counts.patched = n
        #expect(Self.pass(container, url) == counts)
        // Every turn once, at the store's input: 12,000 x 101, and output
        // untouched at 12,000 x 50.
        let totals = try RawArchive(url: url).totals()
        #expect(totals.rows == Int64(n))
        #expect(totals.input == Int64(n) * 101)
        #expect(totals.output == Int64(n) * 50)
        #expect(Self.pass(container, url) == ArchiveSync.ReconcileCounts())
    }

    @ArchiveActor
    @Test("a streamed partial is still superseded by its finished copy")
    func streamedPartialIsUpgraded() throws {
        let url = try Self.tempURL()
        defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
        let container = try PacerStore.makeInMemoryContainer()
        let context = ModelContext(container)
        let streamed = Self.sample("m1:r1", Self.breakdown(10, 1, 900, 0, 0))
        context.insert(streamed)
        try context.save()
        #expect(Self.pass(container, url) == ArchiveSync.ReconcileCounts())

        // The finished copy arrived; the store upgraded the row in place.
        streamed.outputTokens = 289
        try context.save()

        var counts = ArchiveSync.ReconcileCounts()
        counts.upgraded = 1
        #expect(Self.pass(container, url) == counts)
        #expect(try Self.archived("m1:r1", at: url).map(\.breakdown)
                == [Self.breakdown(10, 289, 900, 0, 0)])
        #expect(Self.pass(container, url) == ArchiveSync.ReconcileCounts())
    }

    @ArchiveActor
    @Test("an identical row is not re-appended, and a speed the archive never recorded is not a difference")
    func identicalRowsStay() throws {
        let url = try Self.tempURL()
        defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
        // Archived before the store had them: one turn from before #352
        // (speed and region NULL, "not recorded"), one recorded as standard.
        do {
            let archive = try RawArchive(url: url)
            try archive.append([
                Self.row("old:r1", Self.breakdown(10, 20, 30, 0, 0)),
                Self.row("new:r2", Self.breakdown(40, 50, 60, 0, 0), speed: "standard", geo: "global"),
                Self.row("same:r3", Self.breakdown(70, 80, 90, 0, 0), speed: "standard", geo: "global"),
            ])
        }
        let container = try PacerStore.makeInMemoryContainer()
        let context = ModelContext(container)
        let old = Self.sample("old:r1", Self.breakdown(10, 20, 30, 0, 0))
        old.speed = "fast"
        old.inferenceGeo = "us"
        let new = Self.sample("new:r2", Self.breakdown(40, 50, 60, 0, 0))
        new.speed = "fast"   // patched since: standard -> fast
        new.inferenceGeo = "global"
        let same = Self.sample("same:r3", Self.breakdown(70, 80, 90, 0, 0))
        same.speed = "standard"
        same.inferenceGeo = "global"
        for s in [old, new, same] { context.insert(s) }
        try context.save()

        // Only the recorded speed that changed is re-archived.
        var counts = ArchiveSync.ReconcileCounts()
        counts.patched = 1
        #expect(Self.pass(container, url) == counts)
        #expect(try Self.archived("new:r2", at: url).map(\.speed) == ["fast"])
        #expect(try Self.archived("old:r1", at: url).map(\.speed) == [nil])
        #expect(try RawArchive(url: url).totals().rows == 3)
        #expect(Self.pass(container, url) == ArchiveSync.ReconcileCounts())
        #expect(try RawArchive(url: url).totals().rows == 3)
    }

    @ArchiveActor
    @Test("beside an account, a NULL speed or region is a recorded nil")
    func attributedNullIsRecorded() throws {
        let url = try Self.tempURL()
        defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
        // Archived since #352 with an account and no speed or region, then
        // patched in the store to fast / us. And the same turn shape without
        // an account, which can't be told from a row archived before #352.
        do {
            let archive = try RawArchive(url: url)
            try archive.append([
                Self.row("acct:r1", Self.breakdown(10, 20, 30, 0, 0), account: "acct-a"),
                Self.row("acct:r2", Self.breakdown(10, 20, 30, 0, 0), account: "acct-a"),
                Self.row("none:r3", Self.breakdown(10, 20, 30, 0, 0)),
            ])
        }
        let container = try PacerStore.makeInMemoryContainer()
        let context = ModelContext(container)
        let fast = Self.sample("acct:r1", Self.breakdown(10, 20, 30, 0, 0))
        fast.speed = "fast"
        let us = Self.sample("acct:r2", Self.breakdown(10, 20, 30, 0, 0))
        us.inferenceGeo = "us"
        let unattributed = Self.sample("none:r3", Self.breakdown(10, 20, 30, 0, 0))
        unattributed.speed = "fast"
        for s in [fast, us, unattributed] { context.insert(s) }
        try context.save()

        var counts = ArchiveSync.ReconcileCounts()
        counts.patched = 2
        #expect(Self.pass(container, url) == counts)
        #expect(try Self.archived("acct:r1", at: url).map(\.speed) == ["fast"])
        #expect(try Self.archived("acct:r2", at: url).map(\.inferenceGeo) == ["us"])
        #expect(try Self.archived("none:r3", at: url).map(\.speed) == [nil])
        #expect(Self.pass(container, url) == ArchiveSync.ReconcileCounts())
    }

    @ArchiveActor
    @Test("a copy that differs only in when it was sampled follows the store")
    func sampledAtIsCompared() throws {
        let url = try Self.tempURL()
        defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
        // Residue of a store duplicate: the archive kept the copy sampled a
        // second later than the one `repairDuplicateSamples` kept. The
        // collapse no longer breaks ties on `sampled_at`, so the reconcile
        // has to see this one.
        let stored = Self.yesterdayNoon
        do {
            let archive = try RawArchive(url: url)
            try archive.append([Self.row("m1:r1", Self.breakdown(10, 20, 30, 0, 0),
                                         at: stored.addingTimeInterval(1))])
        }
        let container = try PacerStore.makeInMemoryContainer()
        let context = ModelContext(container)
        context.insert(Self.sample("m1:r1", Self.breakdown(10, 20, 30, 0, 0), at: stored))
        try context.save()

        var counts = ArchiveSync.ReconcileCounts()
        counts.patched = 1
        #expect(Self.pass(container, url) == counts)
        #expect(try Self.archived("m1:r1", at: url).map(\.sampledAt) == [stored])
        #expect(Self.pass(container, url) == ArchiveSync.ReconcileCounts())
    }

    /// A turn an hour after the others, in both stores: the archive's
    /// newest, so the forward path's watermark is past the duplicates below,
    /// as it is on a real store (duplicates are old residue). Without it a
    /// fresh sync's watermark, read back from the archive, can sit between
    /// two copies and archive the later one again as new.
    static let later = (key: "m9:r9", breakdown: breakdown(5, 6, 7, 0, 0),
                        at: yesterdayNoon.addingTimeInterval(3_600))

    @ArchiveActor
    @Test("a store duplicate at equal output settles on the copy the store's repair keeps")
    func storeDuplicateSettles() throws {
        let url = try Self.tempURL()
        defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
        // One key stored twice (residue `repairDuplicateSamples` removes):
        // equal output, a second apart, input differing. The repair keeps
        // the earlier one.
        let container = try PacerStore.makeInMemoryContainer()
        let context = ModelContext(container)
        let first = Self.yesterdayNoon
        context.insert(Self.sample("m1:r1", Self.breakdown(10, 20, 30, 0, 0), at: first))
        context.insert(Self.sample("m1:r1", Self.breakdown(11, 20, 30, 0, 0),
                                   at: first.addingTimeInterval(1)))
        context.insert(Self.sample(Self.later.key, Self.later.breakdown, at: Self.later.at))
        try context.save()

        // The forward path archives all three; the next launch's collapse
        // keeps the later append of m1:r1, the copy the repair would drop.
        // Comparing both store rows re-appended whichever differed from the
        // archive's copy, every pass (0, 1, 1, 1 ...). Now the earlier row is
        // re-archived once, and the later one is never compared again.
        var re: [Int] = []
        var superseded: [Int] = []
        for _ in 0..<5 {
            let counts = try #require(Self.pass(container, url))
            re.append(counts.reappended)
            superseded.append(counts.superseded)
        }
        #expect(re == [0, 1, 0, 0, 0])
        #expect(superseded == [0, 1, 1, 1, 1])
        // The marks live in the byte that was already there: an entry of the
        // full reconcile's map is still 24 bytes.
        #expect(MemoryLayout<ArchivedTurn>.stride == 24)
        #expect(MemoryLayout<ArchivedTurn.Recorded>.size == 1)
        #expect(try Self.archived("m1:r1", at: url).map(\.breakdown.inputTokens) == [10])
    }

    @ArchiveActor
    @Test("a later store duplicate with more output is still an upgrade")
    func laterDuplicateWithMoreOutputUpgrades() throws {
        let url = try Self.tempURL()
        defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
        // Archived partial; the store then holds the partial and, a second
        // later, the finished copy under the same key. The repair keeps the
        // finished one (largest output first), so the archive must too,
        // although the partial row reaches the archived output first.
        do {
            let archive = try RawArchive(url: url)
            try archive.append([
                Self.row("m1:r1", Self.breakdown(10, 1, 30, 0, 0)),
                Self.row(Self.later.key, Self.later.breakdown, at: Self.later.at),
            ])
        }
        let container = try PacerStore.makeInMemoryContainer()
        let context = ModelContext(container)
        context.insert(Self.sample("m1:r1", Self.breakdown(10, 1, 30, 0, 0)))
        context.insert(Self.sample("m1:r1", Self.breakdown(10, 289, 30, 0, 0),
                                   at: Self.yesterdayNoon.addingTimeInterval(1)))
        context.insert(Self.sample(Self.later.key, Self.later.breakdown, at: Self.later.at))
        try context.save()

        var counts = ArchiveSync.ReconcileCounts()
        counts.upgraded = 1
        #expect(Self.pass(container, url) == counts)
        #expect(try Self.archived("m1:r1", at: url).map(\.breakdown.outputTokens) == [289])
        // Settled: the partial row is behind the archive and the finished one
        // matches it, so the turn is not `ahead` either.
        #expect(Self.pass(container, url) == ArchiveSync.ReconcileCounts())
    }

    @ArchiveActor
    @Test("an archive holding more output than the store is counted, not re-appended, and the check names each field")
    func archiveAheadIsCountedAndNamed() throws {
        let url = try Self.tempURL()
        defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
        do {
            let archive = try RawArchive(url: url)
            try archive.append([Self.row("m1:r1", Self.breakdown(100, 500, 1_000, 40, 3))])
        }
        let container = try PacerStore.makeInMemoryContainer()
        let context = ModelContext(container)
        context.insert(Self.sample("m1:r1", Self.breakdown(90, 300, 1_000, 40, 8)))
        context.insert(HourlyAggregate(
            date: Self.yesterday, hour: 12, model: Self.opus, inputTokens: 90,
            outputTokens: 300, cacheReadTokens: 1_000, cacheCreation5mTokens: 40,
            cacheCreation1hTokens: 8, sampleCount: 1))
        try context.save()

        let watched = [
            "data.archive_integrity.rows.equal",
            "data.archive_integrity.output.over.e2",      // 500 - 300 = 200
            "data.archive_integrity.input.over.e1",       // 100 - 90 = 10
            "data.archive_integrity.cache_read.equal",
            "data.archive_integrity.cc5m.equal",
            "data.archive_integrity.cc1h.under.e0",       // 8 - 3 = 5
            "data.archive_integrity.mismatch",
        ]
        let before = TelemetryCounters.peek()

        var counts = ArchiveSync.ReconcileCounts()
        counts.ahead = 1
        #expect(Self.pass(container, url) == counts)
        #expect(try Self.archived("m1:r1", at: url).map(\.breakdown)
                == [Self.breakdown(100, 500, 1_000, 40, 3)])

        let after = TelemetryCounters.peek()
        for key in watched {
            #expect((after[key] ?? 0) - (before[key] ?? 0) == 1, "\(key)")
        }
        let verdict = try #require(try Self.verdict(container))
        #expect(verdict.hasPrefix("mismatch|"))
        #expect(verdict.contains("rows 1/1 out 500/300 in 100/90 cc1h 3/8"))
    }

    // MARK: - Store duplicates (#487)

    /// How often a check asked for the store's duplicate repair. The check
    /// asks from the archive's actor, and hands the ask to the scan as the
    /// app does: on the scan's actor, not awaited.
    final class RepairAsks: Sendable {
        private let state = Mutex<(count: Int, relays: [Task<Void, Never>])>((0, []))
        var count: Int { state.withLock { $0.count } }
        func ask(relayingTo scan: ScanCoordinator? = nil) {
            state.withLock { s in
                s.count += 1
                if let scan { s.relays.append(Task { @ScanActor in scan.requestDuplicateRepair() }) }
            }
        }
        /// Once every ask has reached the scan.
        func delivered() async {
            for relay in state.withLock({ $0.relays }) { await relay.value }
        }
    }

    /// The store holding `m1:r1` twice (equal output, a second apart, input
    /// differing; the repair keeps the earlier) and `later` once, with the
    /// one-time repair already stamped as run. The archive holds each turn
    /// once, as the store's kept copy.
    @ScanActor
    static func seedDuplicate(_ container: ModelContainer, archiveURL url: URL) throws {
        let context = ModelContext(container)
        context.insert(ClaudeCodeMeta(key: ClaudeCodeMetaKey.duplicateRepairVersion,
                                      value: ScanCoordinator.currentDuplicateRepairVersion))
        context.insert(sample("m1:r1", breakdown(10, 20, 30, 0, 0)))
        context.insert(sample("m1:r1", breakdown(11, 20, 30, 0, 0), at: yesterdayNoon.addingTimeInterval(1)))
        context.insert(sample(later.key, later.breakdown, at: later.at))
        try context.save()
        let archive = try RawArchive(url: url)
        try archive.append([row("m1:r1", breakdown(10, 20, 30, 0, 0)),
                            row(later.key, later.breakdown, at: later.at)])
    }

    @ScanActor
    @Test("a store duplicate is counted once, not as an archive gap, and its repair settles the check")
    func storeDuplicateCountedOnceThenRepaired() async throws {
        let url = try Self.tempURL()
        let root = url.deletingLastPathComponent()
        defer { try? FileManager.default.removeItem(at: root) }
        try FileManager.default.createDirectory(
            at: root.appendingPathComponent("projects"), withIntermediateDirectories: true)
        let container = try PacerStore.makeInMemoryContainer()
        try Self.seedDuplicate(container, archiveURL: url)
        // The scan builds the rollups from the samples, counting both copies,
        // as on a store whose duplicate outlived the repair.
        let scan = ScanCoordinator(
            container: container,
            configuration: .init(costMode: .display, watcherMode: .manual,
                                 probeStatsCache: false, desktopSessions: nil),
            resolver: ClaudePathResolver(environment: ["CLAUDE_CONFIG_DIR": root.path]),
            homeDirectory: root.appendingPathComponent("home", isDirectory: true))
        var now = Date()
        scan.repairClock = { now }
        _ = try await scan.runOnce()
        let context = ModelContext(container)
        #expect(try context.fetch(FetchDescriptor<HourlyAggregate>()).reduce(0) { $0 + $1.sampleCount } == 3)

        let asks = RepairAsks()
        let before = TelemetryCounters.peek()
        // Archive 2 turns, rollup 3 rows: the extra copy (input 11) taken off
        // the store's side, every field agrees.
        #expect(await Self.passNeedingFull(container, url, repair: { asks.ask(relayingTo: scan) }) == false)
        #expect(asks.count == 1)
        await asks.delivered()
        let found = try #require(try Self.verdict(container))
        #expect(found.hasPrefix("ok|"))
        #expect(found.contains("|2|store-duplicates=1|"))
        #expect(found.contains("|mismatches=0"))
        let after = TelemetryCounters.peek()
        for (key, delta) in [("data.archive_integrity.store_duplicates", 1),
                             ("data.archive_integrity.ok", 1),
                             ("data.archive_integrity.mismatch", 0)] {
            #expect((after[key] ?? 0) - (before[key] ?? 0) == delta, "\(key)")
        }

        // The scan's next cycle past its warm-up runs the repair: the later
        // copy goes, the rollups follow, and the next check has nothing left
        // to count.
        now = now.addingTimeInterval(ScanCoordinator.duplicateRepairWarmUp)
        _ = try await scan.runOnce()
        #expect(scan.duplicateRepairRuns == 1)
        let rows = try ModelContext(container).fetch(FetchDescriptor<TokenSample>())
        #expect(rows.filter { $0.dedupKey == "m1:r1" }.map(\.inputTokens) == [10])
        let hourly = try ModelContext(container).fetch(FetchDescriptor<HourlyAggregate>())
        #expect(hourly.reduce(0) { $0 + $1.sampleCount } == rows.count)
        #expect(hourly.reduce(0) { $0 + $1.inputTokens } == rows.reduce(0) { $0 + $1.inputTokens })
        #expect(hourly.reduce(0) { $0 + $1.outputTokens } == rows.reduce(0) { $0 + $1.outputTokens })
        #expect(await Self.passNeedingFull(container, url, repair: { asks.ask() }) == false)
        #expect(asks.count == 1)
        let settled = try #require(try Self.verdict(container))
        #expect(settled.hasPrefix("ok|"))
        #expect(!settled.contains("|store-duplicates="))
        #expect(settled.contains("|mismatches=0"))
        // The archive was never touched: its one copy is the one kept.
        #expect(try Self.archived("m1:r1", at: url).map(\.breakdown.inputTokens) == [10])
    }

    @ScanActor
    @Test("a store duplicate beside a real gap still widens the next reconcile")
    func storeDuplicateBesideAGap() async throws {
        let url = try Self.tempURL()
        defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
        let container = try PacerStore.makeInMemoryContainer()
        try Self.seedDuplicate(container, archiveURL: url)
        // A turn forty days old the archive never got: outside the reconcile's
        // window, and older than its watermark.
        let old = Self.yesterdayNoon.addingTimeInterval(-40 * 86_400)
        let context = ModelContext(container)
        context.insert(Self.sample("m0:r0", Self.breakdown(3, 4, 5, 0, 0), at: old))
        // The rollup, by hand: every store row.
        context.insert(HourlyAggregate(
            date: Self.yesterday, hour: 12, model: Self.opus, inputTokens: 10 + 11 + 5,
            outputTokens: 20 + 20 + 6, cacheReadTokens: 30 + 30 + 7, cacheCreation5mTokens: 0,
            cacheCreation1hTokens: 0, sampleCount: 3))
        context.insert(HourlyAggregate(
            date: TokenSample.formatDate(old), hour: 12, model: Self.opus, inputTokens: 3,
            outputTokens: 4, cacheReadTokens: 5, cacheCreation5mTokens: 0,
            cacheCreation1hTokens: 0, sampleCount: 1))
        try context.save()

        let asks = RepairAsks()
        #expect(await Self.passNeedingFull(container, url, repair: { asks.ask() }))
        #expect(asks.count == 1)
        let verdict = try #require(try Self.verdict(container))
        #expect(verdict.hasPrefix("mismatch|"))
        // Short by the old turn only, once the duplicate counts once.
        #expect(verdict.contains("rows 2/3 out 26/30 in 15/18 cacheRead 37/42"))
        #expect(verdict.contains("store-duplicates 1"))
    }

    // MARK: - Between daily walks, only the hours that changed (#527)

    /// The store's hourly rollup of one turn at `at`, as the recomputer
    /// leaves it.
    static func hourly(_ at: Date, _ b: TokenBreakdown) -> HourlyAggregate {
        HourlyAggregate(
            date: TokenSample.formatDate(at), hour: Calendar.current.component(.hour, from: at),
            model: opus, inputTokens: b.inputTokens, outputTokens: b.outputTokens,
            cacheReadTokens: b.cacheReadTokens, cacheCreation5mTokens: b.cacheCreation5mTokens,
            cacheCreation1hTokens: b.cacheCreation1hTokens, sampleCount: 1)
    }

    @ArchiveActor
    @Test("between daily walks a pass walks only the hours whose sums moved, and finds what moved them")
    func changedHoursAreWalkedAlone() throws {
        let url = try Self.tempURL()
        defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
        let container = try PacerStore.makeInMemoryContainer()
        let context = ModelContext(container)
        let rewritten = Self.sample("m1:r1", Self.breakdown(10, 20, 30, 0, 0))
        let noon = Self.hourly(Self.yesterdayNoon, Self.breakdown(10, 20, 30, 0, 0))
        context.insert(rewritten)
        context.insert(noon)
        context.insert(Self.sample(Self.later.key, Self.later.breakdown, at: Self.later.at))
        context.insert(Self.hourly(Self.later.at, Self.later.breakdown))
        try context.save()

        var now = Date()
        let sync = ArchiveSync(container: container, archiveURL: url)
        sync.clock = { now }
        // A launch's first pass walks the window whole.
        sync.syncNewTurns()
        #expect(sync.lastReconcile == ArchiveSync.ReconcileCounts())
        #expect(sync.lastWalkedRows == 2)

        // Half an hour on: a turn from five days back arrives late, and
        // m1:r1 is rewritten at equal output with other input. Each moves
        // its own hour's sums; `later`'s hour stays as it was.
        let late = Calendar.current.startOfDay(for: now).addingTimeInterval(-5 * 86_400 + 10 * 3_600)
        context.insert(Self.sample("m0:r0", Self.breakdown(1, 2, 3, 0, 0), at: late))
        context.insert(Self.hourly(late, Self.breakdown(1, 2, 3, 0, 0)))
        rewritten.inputTokens = 12
        noon.inputTokens = 12
        try context.save()
        now = now.addingTimeInterval(31 * 60)
        sync.syncNewTurns()
        var counts = ArchiveSync.ReconcileCounts()
        counts.missing = 1
        counts.patched = 1
        #expect(sync.lastReconcile == counts)
        #expect(sync.lastWalkedRows == 2)

        // Settled: no hour differs, so nothing is walked.
        now = now.addingTimeInterval(31 * 60)
        sync.syncNewTurns()
        #expect(sync.lastReconcile == ArchiveSync.ReconcileCounts())
        #expect(sync.lastWalkedRows == 0)
    }

    @ArchiveActor
    @Test("a rewrite the hourly sums cannot see waits for the daily walk, which finds it")
    func equalTokenRewriteWaitsForTheDailyWalk() throws {
        let url = try Self.tempURL()
        defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
        let container = try PacerStore.makeInMemoryContainer()
        let context = ModelContext(container)
        let turn = Self.sample("m1:r1", Self.breakdown(10, 20, 30, 0, 0), cost: 0.5)
        context.insert(turn)
        context.insert(Self.hourly(Self.yesterdayNoon, Self.breakdown(10, 20, 30, 0, 0)))
        context.insert(Self.sample(Self.later.key, Self.later.breakdown, at: Self.later.at))
        context.insert(Self.hourly(Self.later.at, Self.later.breakdown))
        try context.save()

        do {
            var now = Date()
            let sync = ArchiveSync(container: container, archiveURL: url)
            sync.clock = { now }
            sync.syncNewTurns()

            // Claude Code's own cost rewritten, tokens unchanged: no sum moves.
            turn.sourceCostUSD = 0.75
            try context.save()
            now = now.addingTimeInterval(31 * 60)
            sync.syncNewTurns()
            #expect(sync.lastReconcile == ArchiveSync.ReconcileCounts())
            #expect(sync.lastWalkedRows == 0)

            now = now.addingTimeInterval(ArchiveSync.windowWalkInterval)
            sync.syncNewTurns()
            var counts = ArchiveSync.ReconcileCounts()
            counts.patched = 1
            #expect(sync.lastReconcile == counts)
            #expect(sync.lastWalkedRows == 2)
        }
        #expect(try Self.archived("m1:r1", at: url).map(\.sourceCostUSD) == [0.75])
    }

    @ArchiveActor
    @Test("a store duplicate split across two hours is left to the daily walk, which sees both")
    func duplicateAcrossHoursWaitsForTheDailyWalk() throws {
        let url = try Self.tempURL()
        defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
        // m1:r1 stored twice, two seconds apart across the hour, equal output,
        // input differing (#487). The archive holds the earlier copy, the one
        // the store's repair keeps.
        let before = Self.yesterdayNoon.addingTimeInterval(-1)
        let after = Self.yesterdayNoon.addingTimeInterval(1)
        let kept = Self.breakdown(10, 20, 30, 0, 0)
        let dropped = Self.breakdown(11, 20, 30, 0, 0)
        do {
            let archive = try RawArchive(url: url)
            let row = ArchiveRow(
                sampledAt: before, date: Self.yesterday, localHour: 11, model: Self.opus,
                breakdown: kept, sourceCostUSD: nil, dedupKey: "m1:r1", sessionId: "s",
                originalProjectPath: "/tmp/p", ccVersion: "2.1.1", accountId: nil,
                speed: nil, inferenceGeo: nil)
            try archive.append([row, Self.row(Self.later.key, Self.later.breakdown, at: Self.later.at)])
        }
        let container = try PacerStore.makeInMemoryContainer()
        let context = ModelContext(container)
        context.insert(Self.sample("m1:r1", kept, at: before))
        context.insert(Self.sample("m1:r1", dropped, at: after))
        context.insert(Self.sample(Self.later.key, Self.later.breakdown, at: Self.later.at))
        for (at, b) in [(before, kept), (after, dropped), (Self.later.at, Self.later.breakdown)] {
            context.insert(Self.hourly(at, b))
        }
        try context.save()

        do {
            var now = Date()
            let sync = ArchiveSync(container: container, archiveURL: url)
            sync.clock = { now }
            // The whole walk compares the earlier row and passes over the later.
            sync.syncNewTurns()
            var counts = ArchiveSync.ReconcileCounts()
            counts.superseded = 1
            #expect(sync.lastReconcile == counts)

            // Noon's hour differs (the store's second copy is there, the
            // archive's one is not), so it is walked alone. Its row, compared
            // first, looks rewritten; re-archiving it would swap the archive
            // to the copy the repair drops.
            now = now.addingTimeInterval(31 * 60)
            sync.syncNewTurns()
            #expect(sync.lastReconcile == ArchiveSync.ReconcileCounts())
            #expect(sync.lastWalkedRows == 1)
        }
        #expect(try Self.archived("m1:r1", at: url).map(\.breakdown) == [kept])
    }

    // MARK: - Beside the scan (#527)

    /// Holds the first pass that reaches `beforeReconcileWalk`, blocking the
    /// archive actor's thread as a long walk does, until the test lets it go.
    final class WalkGate: @unchecked Sendable {
        private let lock = NSLock()
        private var entered = false
        private let release = DispatchSemaphore(value: 0)
        var isHolding: Bool { lock.withLock { entered } }
        func hold() {
            let first = lock.withLock {
                defer { entered = true }
                return !entered
            }
            if first { release.wait() }
        }
        func open() { release.signal() }
    }

    final class Flag: Sendable {
        private let state = Mutex(false)
        var isSet: Bool { state.withLock { $0 } }
        func set() { state.withLock { $0 = true } }
    }

    /// A sync whose first reconcile `gate` holds at the walk. Kept across
    /// passes, as the app keeps its one: its watermark is its own, not read
    /// back from the archive each time.
    @ArchiveActor
    static func heldSync(_ container: ModelContainer, _ url: URL, gate: WalkGate) -> ArchiveSync {
        let sync = ArchiveSync(container: container, archiveURL: url)
        sync.beforeReconcileWalk = { gate.hold() }
        return sync
    }

    /// One pass of `sync`, and what its last reconcile found.
    @ArchiveActor
    static func pass(_ sync: ArchiveSync) -> ArchiveSync.ReconcileCounts? {
        sync.syncNewTurns()
        return sync.lastReconcile
    }

    @ScanActor
    static func coordinator(_ container: ModelContainer, root: URL) -> ScanCoordinator {
        ScanCoordinator(
            container: container,
            configuration: .init(costMode: .display, watcherMode: .manual,
                                 probeStatsCache: false, desktopSessions: nil),
            resolver: ClaudePathResolver(environment: ["CLAUDE_CONFIG_DIR": root.path]),
            homeDirectory: root.appendingPathComponent("home", isDirectory: true))
    }

    /// One assistant turn as Claude Code writes it.
    static func transcriptLine(_ id: String, at: Date, input: Int, output: Int) -> String {
        let stamp = ISO8601DateFormatter.string(
            from: at, timeZone: TimeZone(identifier: "UTC")!,
            formatOptions: [.withInternetDateTime, .withFractionalSeconds])
        let fields: [String: Any] = [
            "type": "assistant", "timestamp": stamp, "requestId": "r\(id)",
            "cwd": "/tmp/p", "sessionId": "s",
            "message": [
                "model": opus, "id": "m\(id)", "stop_reason": "end_turn",
                "usage": ["input_tokens": input, "output_tokens": output,
                          "cache_read_input_tokens": 0,
                          "cache_creation": ["ephemeral_5m_input_tokens": 0,
                                             "ephemeral_1h_input_tokens": 0]],
            ] as [String: Any],
        ]
        return String(data: try! JSONSerialization.data(withJSONObject: fields), encoding: .utf8)!
    }

    /// Waits up to `seconds` for `condition`, off every actor the test holds.
    static func waitFor(_ seconds: Double, _ condition: @Sendable () -> Bool) async -> Bool {
        let deadline = Date().addingTimeInterval(seconds)
        while !condition() {
            if Date() > deadline { return false }
            try? await Task.sleep(for: .milliseconds(10))
        }
        return true
    }

    @Test("a cycle runs while a reconcile walks, the walk leaves its new turn to the forward path, and the check waits")
    func cycleRunsBesideAReconcile() async throws {
        let url = try Self.tempURL()
        let root = url.deletingLastPathComponent()
        defer { try? FileManager.default.removeItem(at: root) }
        let container = try PacerStore.makeInMemoryContainer()

        // Archived: m1:r1 and `later`, the watermark. In the store as well,
        // and m0:r0 an hour before them, never archived: an out-of-order
        // arrival, which only a reconcile rescues.
        do {
            let archive = try RawArchive(url: url)
            try archive.append([Self.row("m1:r1", Self.breakdown(10, 20, 30, 0, 0)),
                                Self.row(Self.later.key, Self.later.breakdown, at: Self.later.at)])
        }
        let context = ModelContext(container)
        context.insert(Self.sample("m1:r1", Self.breakdown(10, 20, 30, 0, 0)))
        context.insert(Self.sample("m0:r0", Self.breakdown(1, 2, 3, 0, 0),
                                   at: Self.yesterdayNoon.addingTimeInterval(-3_600)))
        context.insert(Self.sample(Self.later.key, Self.later.breakdown, at: Self.later.at))
        try context.save()

        // A turn from late yesterday, after the watermark, for the cycle to
        // find: the scan saves it, and its hourly rollup, while the walk is
        // held. The check compares yesterday, so the rollup is then ahead of
        // the archive until the next forward pass.
        let lateYesterday = Calendar.current.startOfDay(for: Date()).addingTimeInterval(-1_800)
        let project = root.appendingPathComponent("projects/-tmp-p", isDirectory: true)
        try FileManager.default.createDirectory(at: project, withIntermediateDirectories: true)
        try (Self.transcriptLine("late", at: lateYesterday, input: 400, output: 500) + "\n")
            .write(to: project.appendingPathComponent("s.jsonl"), atomically: true, encoding: .utf8)
        try FileManager.default.createDirectory(
            at: root.appendingPathComponent("home", isDirectory: true), withIntermediateDirectories: true)
        let scan = await Self.coordinator(container, root: root)

        // One sync for every pass, as the app keeps one: its watermark is its
        // own, not read back from the archive. Scoped, so its DuckDB handle is
        // closed before the test opens the file.
        let gate = WalkGate()
        do {
            let sync = await Self.heldSync(container, url, gate: gate)
            let reconciling = Task { await Self.pass(sync) }
            #expect(await Self.waitFor(120) { gate.isHolding })

            // The cycle, requested while the walk is held. On the scan actor
            // the reconcile held, it could not even start until the walk let go.
            let cycleDone = Flag()
            let cycle = Task.detached(priority: ScanCoordinator.loopPriority) {
                let report = try await scan.runOnce()
                cycleDone.set()
                return report
            }
            // Generous for a starved runner: only a cycle that waits for the
            // walk, which is the failure this looks for, ever reaches it.
            let ranBeside = await Self.waitFor(120) { cycleDone.isSet }
            #expect(ranBeside, "the cycle waited for the reconcile")
            #expect(gate.isHolding)
            gate.open()
            let report = try await cycle.value
            #expect(report.persisterStats.inserted == 1)

            // The walk rescued m0:r0 and nothing else: the cycle's turn is
            // newer than the watermark this pass left, so it is the forward
            // path's.
            var counts = ArchiveSync.ReconcileCounts()
            counts.missing = 1
            #expect(await reconciling.value == counts)
            // A cycle saved after this pass read the store: no verdict yet.
            #expect(try Self.verdict(container) == nil)

            // The next pass appends the late turn, once, and the check runs.
            // Its reconcile is not due for half an hour, so `lastReconcile`
            // is still the first pass's.
            #expect(await Self.pass(sync) == counts)
        }
        let totals = try RawArchive(url: url).totals()
        #expect(totals.rows == 4)
        #expect(totals.output == 20 + 2 + 6 + 500)
        #expect(try RawArchive(url: url).turns(onDate: Self.yesterday)
                    .filter { $0.dedupKey == "mlate:rlate" }.count == 1)
        let verdict = try #require(try Self.verdict(container))
        #expect(verdict.hasPrefix("ok|"))
        #expect(verdict.contains("|4|checks=1|mismatches=0"))
    }
}
#endif
