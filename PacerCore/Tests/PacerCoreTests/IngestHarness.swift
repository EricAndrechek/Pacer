import Darwin
import Foundation
import SQLite3
import SwiftData
import Testing
@testable import PacerCore
import PacerTestSandbox

/// AGENTS.md rule 8 for branch work (#323): run the real ingest against real
/// data, in this test process, with no app launch and no window.
///
/// `PACER_COLD_START_PROBE` answers the same question for the INSTALLED app,
/// but it launches the app binary, and a second process of the bundle on the
/// owner's Mac is how windows flashed on his screen (2026-10-21). This runs the
/// same coordinator, configuration shape and priority from `swift test`, so a
/// branch can be checked from any worktree.
///
/// Two inputs, either or both:
///
/// - `PACER_INGEST_CLAUDE_DIR`: a frozen `CLAUDE_CONFIG_DIR` (a directory
///   holding `projects/`, e.g. `cp -c -R ~/.claude/projects <dir>/`). Unset,
///   the scan reads an empty root: a store-only run.
/// - `PACER_INGEST_STORE`: a COPY of a real store (`bin/dev-ingest-harness.sh`
///   says how to take one while the app writes it). It is opened, and
///   migrated if this build's schema differs, then given the first scan cycle
///   a new build's first launch runs. The run WRITES the copy; clone a fresh
///   one per run (the script does). Unset, the store is a new empty file in a
///   temporary folder: a first install, which is what the cold-start probe
///   measures (in memory there, on disk here so its writes are real).
///
/// With both, the copy's file cursors are first moved from `~/.claude` (or
/// `PACER_INGEST_CURSOR_ROOT`) onto the frozen tree, so the cycle reads what a
/// relaunch would: only what was written after the copy was made. Without
/// that, every frozen file is new to the store and the "relaunch" re-reads all
/// of history. `PACER_INGEST_KEEP_CURSORS=1` skips it.
///
/// It prints, in this order, with each phase's wall time and the bytes this
/// process wrote during it (`ri_logical_writes`, what the kernel's
/// 2 GiB-a-day disk-write limit counts and MetricKit reports as an
/// `MXDiskWriteException`, #387; and `ri_diskio_byteswritten`), the WAL's peak
/// size and the store's size after:
///
///   open       `PacerStore.prepareStore`: the schema migration, if any
///   index      `StoreIndexRepair.run` (launch, store runs only)
///   prune      `StoreMaintenance.pruneHistory` (launch, store runs only)
///   cycle      `ScanCoordinator.runOnce()`, split by its own phase timings
///   archive    `ArchiveSync.syncNewTurns()` into a copy of the DuckDB
///              archive (`PACER_INGEST_ARCHIVE`), in the DuckDB build only
///
/// then the cold-start probe's TOTALS line, character for character (rows and
/// the five token fields with both cache-write tiers apart, and their sum), the
/// thinking-token sum, and the cost the daily rollup holds, in total and per
/// model. Run against the same frozen tree with `PACER_COLD_START_DESKTOP_DIRS=`
/// (empty) on the cold-start probe, the two TOTALS lines must be equal.
///
/// Options: `PACER_INGEST_CATALOG` (a LiteLLM catalog copy; default the
/// bundled snapshot, so two runs price alike), `PACER_INGEST_DESKTOP_DIRS`
/// (frozen Claude Desktop data folders, comma-separated; default none),
/// `PACER_INGEST_FORCE_RESCAN=1` / `PACER_INGEST_FORCE_REBUILD=1` (drop the
/// stored `scanVersion` / `costRecomputeVersion` first: a release that bumps
/// one), `PACER_INGEST_STEADY_CYCLES=<n>` (incremental cycles after the
/// first), `PACER_INGEST_VERIFY_SWEEPS=<n>` (then n cycles with the scan's
/// clock moved on each time, so the live verification rebuilds today's open
/// buckets from their samples: what each of its rebuilds writes, #647),
/// `PACER_INGEST_OUT=<dir>` (phases.tsv and a 50 ms writes timeline),
/// `PACER_INGEST_OPEN_ONLY=1` (stop after the open phase: the migration alone,
/// so the store left behind can be compared column by column with the copy it
/// came from, `bin/upgrade-matrix.sh`),
/// `PACER_INGEST_EXTRA_ENTITY=early|late` (open with one more `@Model`, named
/// to sort first or last: what a release adding a model costs),
/// `PACER_INGEST_SAVE_BATCH=<n>` (inserts per save, to compare against the
/// default), `PACER_INGEST_PRIORITY=userInitiated` (the cycle runs at the scan loop's
/// `.utility` otherwise, which a machine busy with builds starves for minutes;
/// bytes and totals do not depend on it, timings do),
/// `PACER_INGEST_THEN_CLAUDE_DIRS=<dir>[,<dir>…]` (later freezes of the same
/// tree, oldest first: after the first cycle, the tree the scan reads becomes
/// each in turn and one cycle runs on it, logging the scan line. That is a live
/// cycle with this process's rollup caches warm, which the first cycle never
/// has: what a burst of turns costs, #177. The scan then reads a clone of
/// `PACER_INGEST_CLAUDE_DIR` in the scratch folder, so no input is changed).
///
/// Run it through `make ingest-harness`, which builds it beside the app's DuckDB
/// importer so a full scan takes the path users are on. Plain
/// `swift test --filter IngestHarness` works too, through the line parser.
@Suite("Ingest harness", .enabled(if: ingestHarnessIsEnabled), .serialized)
struct IngestHarness {

    /// The process environment without its empty values: `make` passes every
    /// variable whether it was given or not.
    static var env: [String: String] { ProcessInfo.processInfo.environment.filter { !$0.value.isEmpty } }


    #if canImport(CDuckDB)
    static func bulkImporter() -> BulkTranscriptImporter? { ArchiveImporter(metadataStaging: metadataStaging) }
    /// `PACER_INGEST_RESTORE=1`: the launch's archive restore (#526) reads
    /// the archive copy (`PACER_INGEST_ARCHIVE`), read-only, as the app does.
    static func archiveRestore() -> ArchiveRestoreSource? {
        guard env["PACER_INGEST_RESTORE"] == "1", let archive = env["PACER_INGEST_ARCHIVE"] else { return nil }
        return ArchiveRestoreReader(url: URL(fileURLWithPath: archive))
    }
    #else
    static func bulkImporter() -> BulkTranscriptImporter? { nil }
    static func archiveRestore() -> ArchiveRestoreSource? { nil }
    #endif

    func log(_ s: String) { print("[ingest] \(s)") }

    @ScanActor
    @Test func run() async throws {
        setvbuf(stdout, nil, _IOLBF, 0)
        let env = Self.env
        let fm = FileManager.default
        let scratch = TestSandbox.root.appendingPathComponent("pacer-ingest-\(UUID().uuidString)")
        try fm.createDirectory(at: scratch, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: scratch) }

        // The store: a copy the caller made, or a new one. Never the live file,
        // however its path is spelled.
        let storeURL: URL
        if let path = env["PACER_INGEST_STORE"] {
            storeURL = URL(fileURLWithPath: path)
            let resolved = storeURL.resolvingSymlinksInPath().path
            try #require(!resolved.contains("/Group Containers/"), "point the harness at a copy")
            if let live = try? PacerStore.storeURL() {
                try #require(resolved != live.resolvingSymlinksInPath().path, "point the harness at a copy")
            }
            try #require(fm.fileExists(atPath: storeURL.path), "no store at \(storeURL.path)")
        } else {
            // In the out dir when there is one, so a new store (a restore's,
            // say) can be read after the run.
            storeURL = (env["PACER_INGEST_OUT"].map(URL.init(fileURLWithPath:)) ?? scratch)
                .appendingPathComponent("pacer.sqlite")
        }
        let existing = env["PACER_INGEST_STORE"] != nil
        let claudeDir: URL
        let laterFreezes = (env["PACER_INGEST_THEN_CLAUDE_DIRS"] ?? "")
            .split(separator: ",").map { URL(fileURLWithPath: String($0)) }
        if let dir = env["PACER_INGEST_CLAUDE_DIR"] {
            let given = URL(fileURLWithPath: dir)
            try #require(fm.fileExists(atPath: given.appendingPathComponent("projects").path),
                         "no projects/ under \(given.path)")
            if laterFreezes.isEmpty {
                claudeDir = given
            } else {
                // Later freezes replace the tree between cycles: a clone, so
                // the caller's freeze stays as it was.
                claudeDir = scratch.appendingPathComponent("claude")
                try Self.cloneProjects(from: given, into: claudeDir)
                for later in laterFreezes {
                    try #require(fm.fileExists(atPath: later.appendingPathComponent("projects").path),
                                 "no projects/ under \(later.path)")
                }
            }
        } else {
            claudeDir = scratch.appendingPathComponent("claude")
            try fm.createDirectory(at: claudeDir.appendingPathComponent("projects"),
                                   withIntermediateDirectories: true)
        }
        let outDir = env["PACER_INGEST_OUT"].map(URL.init(fileURLWithPath:))
        if let outDir { try fm.createDirectory(at: outDir, withIntermediateDirectories: true) }

        log("store: \(existing ? "copy \(storeURL.lastPathComponent), \(Self.mb(Self.size(storeURL))) MB" : "new, empty (first install)")")
        log("transcripts: \(env["PACER_INGEST_CLAUDE_DIR"] == nil ? "none" : claudeDir.path)")
        // `PACER_INGEST_LINE=1`: the line parser even where DuckDB is linked,
        // as a full scan whose import failed reads (#275 measures both).
        let importer = env["PACER_INGEST_LINE"] == "1" ? nil : Self.bulkImporter()
        log("ingest: \(importer == nil ? "line parser (PACER_INGEST_LINE=1, or no DuckDB in this build; make ingest-harness has it)" : "DuckDB bulk importer")")
        let restore = Self.archiveRestore()
        if let restore {
            log("archive restore: on, from the archive copy")
            // The launch check's archive half, on its own: open read-only,
            // GROUP BY date, close. The first is the cold one.
            for i in 1...3 {
                let t = Date()
                let days = try restore.dayCounts().count
                log(String(format: "archive check %d: %d day(s) in %.1f ms", i, days,
                           Date().timeIntervalSince(t) * 1000))
            }
        }

        // Pricing from a fixed catalog and the bundled curated file, so two
        // runs (two builds) price identically whatever the network did.
        let table = PricingTable()
        try await table.ensureLoaded(cacheURL: URL(fileURLWithPath: env["PACER_INGEST_CATALOG"]
            ?? scratch.appendingPathComponent("no-catalog.json").path))
        await SampleCostCache.reload(table, curatedCacheURL: scratch.appendingPathComponent("no-curated.json"))

        if existing, env["PACER_INGEST_CLAUDE_DIR"] != nil, env["PACER_INGEST_KEEP_CURSORS"] != "1" {
            let from = (env["PACER_INGEST_CURSOR_ROOT"]
                ?? fm.homeDirectoryForCurrentUser.appendingPathComponent(".claude").path)
            let moved = try Self.rebaseCursors(store: storeURL, from: from, to: claudeDir.path)
            log("cursors: \(moved) moved from the live tree onto the frozen one")
        }

        let meter = WriteMeter(storeURL: storeURL)
        meter.start()
        var phases: [PhaseRecord] = []

        // What the app does at launch, in its order, one phase at a time.
        let types = PacerStore.allModelTypes + Self.extraEntity(env["PACER_INGEST_EXTRA_ENTITY"])
        if types.count > PacerStore.allModelTypes.count { log("schema: + \(types.last!) (a release adding a @Model)") }
        let prepared = try await meter.phase("open", into: &phases) {
            try await Task.detached { try PacerStore.prepareStore(at: storeURL, types: types) }.value
        }
        let container = prepared.container
        log("open: schema \(prepared.before.rawValue) → \(prepared.after.rawValue)"
            + (prepared.migrated ? " (migrated)" : ""))
        #expect(prepared.after == .current)

        if env["PACER_INGEST_OPEN_ONLY"] == "1" {
            meter.stop()
            for r in phases { log(r.line) }
            log("open only: stopped after the migration")
            if let outDir {
                try (["phase\tseconds\tlogical_bytes\tdisk_bytes\twal_peak_bytes\tstore_bytes_after"]
                     + phases.map(\.tsv)).joined(separator: "\n").appending("\n")
                    .write(to: outDir.appendingPathComponent("phases.tsv"), atomically: true, encoding: .utf8)
            }
            return
        }

        if env["PACER_INGEST_FORCE_RESCAN"] == "1" || env["PACER_INGEST_FORCE_REBUILD"] == "1" {
            let ctx = ModelContext(container)
            var drop: [String] = []
            if env["PACER_INGEST_FORCE_RESCAN"] == "1" { drop.append(ClaudeCodeMetaKey.scanVersion) }
            if env["PACER_INGEST_FORCE_REBUILD"] == "1" { drop.append(ClaudeCodeMetaKey.costRecomputeVersion) }
            for key in drop {
                for row in try ctx.fetch(FetchDescriptor<ClaudeCodeMeta>(predicate: #Predicate { $0.key == key })) {
                    ctx.delete(row)
                }
            }
            try ctx.save()
            log("dropped \(drop.joined(separator: ", ")): the first cycle re-reads / rebuilds as a bump would")
        }

        if existing {
            _ = try await meter.phase("index", into: &phases) { StoreIndexRepair.run(storeURL: storeURL) }
            _ = try await meter.phase("prune", into: &phases) { StoreMaintenance.pruneHistory(container: container) }
        }

        // A home of its own, so nothing reads the developer's logins.
        let home = scratch.appendingPathComponent("home")
        try fm.createDirectory(at: home, withIntermediateDirectories: true)
        let desktopDirs = (env["PACER_INGEST_DESKTOP_DIRS"] ?? "")
            .split(separator: ",").map { URL(fileURLWithPath: String($0)) }
        let coordinator = ScanCoordinator(
            container: container,
            configuration: .init(costMode: .auto, watcherMode: .manual, probeStatsCache: false,
                                 saveBatchSize: Int(env["PACER_INGEST_SAVE_BATCH"] ?? "")
                                     ?? ScanCoordinator.Configuration().saveBatchSize,
                                 bulkImporter: importer,
                                 archiveRestore: restore,
                                 desktopSessions: DesktopSessionDirectory(dataDirectories: desktopDirs),
                                 observationLedger: Self.observationLedger,
                                 metadataQueue: Self.metadataQueue),
            resolver: ClaudePathResolver(environment: ["CLAUDE_CONFIG_DIR": claudeDir.path]),
            homeDirectory: home)

        let cycleStart = meter.elapsed()
        let report = try await meter.phase("cycle", into: &phases) {
            try await Self.runCycle(coordinator)
        }
        phases += meter.split(report.phaseTimings, from: cycleStart)
        let p = report.phaseTimings
        log(String(format: "cycle: %@ in %.1f s · parsed %d entries from %d files · inserted %d · upgraded %d",
                   report.wasFullScan ? "full" : "incremental", report.durationSeconds,
                   report.scanProgress.entriesParsed, report.scanProgress.filesScanned,
                   report.persisterStats.inserted, report.persisterStats.upgradedFromPartial))
        log(String(format: "  parse %.0f · restore %.0f · cursors %.0f · daily %.0f · hourly %.0f · project %.0f · session %.0f ms",
                   p.scanMs, p.archiveRestoreMs, p.saveCursorsMs, p.dailyRecomputeMs, p.hourlyRecomputeMs,
                   p.projectRecomputeMs, p.sessionRecomputeMs))

        #if canImport(CDuckDB)
        if let archive = env["PACER_INGEST_ARCHIVE"] {
            let url = URL(fileURLWithPath: archive)
            try #require(!url.resolvingSymlinksInPath().path.contains("/Group Containers/"), "an archive copy")
            _ = try await meter.phase("archive", into: &phases) {
                await Self.archivePass(container: container, archiveURL: url)
            }
            // The transcript metadata pass a full scan asks for (#275): the
            // app runs it at the end of that archive pass; here it is a phase
            // of its own, so its time and peak are its own.
            _ = try await meter.phase("metadata", into: &phases) {
                await Self.metadataPass(container: container, archiveURL: url)
            }
        }
        #endif

        for (i, later) in laterFreezes.enumerated() {
            try Self.cloneProjects(from: later, into: claudeDir)
            let next = try await meter.phase("then \(i + 1)", into: &phases) {
                try await Self.runCycle(coordinator)
            }
            log("then \(i + 1) (\(later.lastPathComponent)): \(coordinator.formatReport(next))")
        }

        let steady = Int(env["PACER_INGEST_STEADY_CYCLES"] ?? "") ?? 0
        if steady > 0 {
            _ = try await meter.phase("steady×\(steady)", into: &phases) {
                for _ in 0..<steady { _ = try await Self.runCycle(coordinator) }
            }
        }

        // The live verification's rebuilds (#151, #647), each in a phase of
        // its own: the scan's clock moves past `liveWriteDelay` before every
        // cycle, so the sweep finds today's open buckets due and rebuilds up
        // to its per-cycle limit from their samples, as the app does once a
        // relaunch is five minutes old. No new lines arrive, so what a phase
        // writes beyond an idle cycle (`steady`) is the rebuilds'.
        let sweeps = Int(env["PACER_INGEST_VERIFY_SWEEPS"] ?? "") ?? 0
        var sweepClock = Date()
        for i in 0..<sweeps {
            sweepClock = sweepClock.addingTimeInterval(ScanCoordinator.liveWriteDelay + 60)
            let at = sweepClock
            coordinator.liveClock = { at }
            let next = try await meter.phase("verify \(i + 1)", into: &phases) {
                try await Self.runCycle(coordinator)
            }
            log("verify \(i + 1): \(coordinator.formatReport(next))")
        }
        meter.stop()

        for r in phases { log(r.line) }
        let all = phases.filter { !$0.name.hasPrefix("  ") }
        let logical = all.reduce(UInt64(0)) { $0 + $1.logical }
        let disk = all.reduce(UInt64(0)) { $0 + $1.disk }
        log("WRITES \(Self.mb(logical)) MB logical, \(Self.mb(disk)) MB to disk, "
            + "store now \(Self.mb(Self.size(storeURL))) MB")

        let totals = try Self.totals(storeURL)
        log(totals.line)
        log("thinking=\(totals.thinking)")
        let cost = try Self.costByModel(storeURL)
        log(String(format: "COST $%.4f (daily rollup, auto mode)", cost.reduce(0) { $0 + $1.1 }))
        for (model, usd) in cost.prefix(12) { log(String(format: "  %-34@ $%.4f", model as NSString, usd)) }

        if let outDir {
            try (["phase\tseconds\tlogical_bytes\tdisk_bytes\twal_peak_bytes\tstore_bytes_after"]
                 + phases.map(\.tsv)).joined(separator: "\n").appending("\n")
                .write(to: outDir.appendingPathComponent("phases.tsv"), atomically: true, encoding: .utf8)
            try meter.timeline().write(to: outDir.appendingPathComponent("writes-timeline.tsv"),
                                       atomically: true, encoding: .utf8)
            try "\(totals.line)\nthinking=\(totals.thinking)\n".write(
                to: outDir.appendingPathComponent("totals.txt"), atomically: true, encoding: .utf8)
        }
    }

    /// A stand-in for a release that adds one `@Model`, named to sort first
    /// or last among the entities: Core Data numbers entities (`Z_ENT`) in
    /// name order, so where a new name sorts decides how much of the store
    /// its first launch rewrites (`EntityNumberingTests`, #387).
    static func extraEntity(_ which: String?) -> [any PersistentModel.Type] {
        switch which {
        case "early": return [AAIngestProbeEntity.self]
        case "late": return [Z999IngestProbeEntity.self]
        default: return []
        }
    }

    #if canImport(CDuckDB)
    /// One archive pass with a fresh sync, as a launch's first is, on the
    /// archive's own actor (#527).
    @ArchiveActor
    static func archivePass(container: ModelContainer, archiveURL: URL) {
        let sync = ArchiveSync(container: container, archiveURL: archiveURL,
                               observationLedger: observationLedger,
                               metadataQueue: metadataQueue, metadataStaging: metadataStaging)
        sync.metadataPassInSync = false
        sync.syncNewTurns()
        print("[ingest] observation ledger: "
              + (observationLedger.map { "\($0.count) entr(y/ies) left after the archive pass" } ?? "off"))
    }

    /// The bulk metadata pass (#275), with a sync of its own (the archive
    /// pass's has closed the file), at `PACER_INGEST_METADATA_THREADS`.
    @ArchiveActor
    static func metadataPass(container: ModelContainer, archiveURL: URL) {
        guard metadataQueue != nil else { return }
        let sync = ArchiveSync(container: container, archiveURL: archiveURL,
                               metadataQueue: metadataQueue, metadataStaging: metadataStaging)
        if let threads = env["PACER_INGEST_METADATA_THREADS"].flatMap(Int.init) { sync.metadataPassThreads = threads }
        sync.runMetadataPassIfRequested()
        if let counts = sync.metadataRowCounts() {
            print("[ingest] metadata: turn_start=\(counts.turnStarts) tool_use=\(counts.toolUses) "
                  + "tool_result=\(counts.toolResults) agent=\(counts.agents) (\(sync.metadataPassThreads) thread(s))")
        }
    }
    #endif

    /// The transcript metadata (#275), as the app reads it: the cycle reads
    /// it and the archive pass appends it. `PACER_INGEST_METADATA=0` runs
    /// without it, as a build before #275: the control for what it costs.
    static let metadataQueue: ArchiveMetadataQueue? =
        env["PACER_INGEST_METADATA"] == "0" ? nil : ArchiveMetadataQueue()
    /// Where a full scan's importer stages its metadata: beside the run's
    /// store (`PACER_INGEST_OUT`), or nowhere when the metadata is off.
    static let metadataStaging: URL? = metadataQueue == nil ? nil
        : URL(fileURLWithPath: env["PACER_INGEST_OUT"] ?? TestSandbox.path)
            .appendingPathComponent("raw-archive-staging", isDirectory: true)

    /// The run's ledger, as the app's `.shared` (#543): the cycle records each
    /// stored turn's line observations, the archive pass archives them.
    /// `PACER_INGEST_OBSERVATIONS=0` runs without one, as a build before #543
    /// archived: the control for what the columns cost.
    static let observationLedger: ArchiveObservationLedger? =
        env["PACER_INGEST_OBSERVATIONS"] == "0" ? nil : ArchiveObservationLedger()

    static var cyclePriority: TaskPriority {
        env["PACER_INGEST_PRIORITY"] == "userInitiated" ? .userInitiated : ScanCoordinator.loopPriority
    }

    /// One cycle at the scan loop's priority, never escalated by the await
    /// (`RealStoreUpgradeProbe.runCycle` explains why that matters).
    @ScanActor
    static func runCycle(_ coordinator: ScanCoordinator) async throws -> ScanCoordinator.ScanReport {
        let outcome: Result<ScanCoordinator.ScanReport, Error> = await withCheckedContinuation { done in
            Task.detached(priority: cyclePriority) {
                do { done.resume(returning: .success(try await coordinator.runOnce())) }
                catch { done.resume(returning: .failure(error)) }
            }
        }
        return try outcome.get()
    }

    // MARK: - Reading the result back

    struct Totals {
        var rows: Int64 = 0
        var input: Int64 = 0, output: Int64 = 0, cacheRead: Int64 = 0, cc5m: Int64 = 0, cc1h: Int64 = 0
        var thinking: Int64 = 0
        /// `ColdStartProbe.totals`'s line, character for character, so the two
        /// can be compared with `diff`.
        var line: String {
            "TOTALS rows=\(rows) input=\(input) output=\(output) "
                + "cacheRead=\(cacheRead) cc5m=\(cc5m) cc1h=\(cc1h) "
                + "all=\(input + output + cacheRead + cc5m + cc1h)"
        }
    }

    /// Straight from the table, on a read-only connection of its own: a sum
    /// over a million rows is milliseconds in SQL, where materialising them
    /// through SwiftData holds gigabytes (#337). The column is the attribute,
    /// so this reads what SwiftData stored, tier by tier.
    static func totals(_ store: URL) throws -> Totals {
        let rows = try query(store, """
            SELECT count(*), total(ZINPUTTOKENS), total(ZOUTPUTTOKENS), total(ZCACHEREADTOKENS),
                   total(ZCACHECREATION5MTOKENS), total(ZCACHECREATION1HTOKENS), total(ZTHINKINGTOKENS)
            FROM ZTOKENSAMPLE
            """)
        guard let r = rows.first, r.count == 7 else { return Totals() }
        func n(_ i: Int) -> Int64 { Int64(r[i]) ?? Int64(Double(r[i]) ?? 0) }
        return Totals(rows: n(0), input: n(1), output: n(2), cacheRead: n(3), cc5m: n(4), cc1h: n(5),
                      thinking: n(6))
    }

    static func costByModel(_ store: URL) throws -> [(String, Double)] {
        try query(store, "SELECT ZMODEL, total(ZTOTALCOSTUSD) FROM ZDAILYAGGREGATE GROUP BY ZMODEL ORDER BY 2 DESC")
            .map { ($0[0], Double($0[1]) ?? 0) }
    }

    /// Point the copy's `JSONLFileCursor` rows at the frozen tree: the store
    /// keys a file's read offset by its path, and the frozen tree has the same
    /// files, offsets and mtimes (`cp -c` keeps them) under another root. Raw
    /// SQL on the copy before SwiftData opens it, so it costs no launch phase.
    static func rebaseCursors(store: URL, from: String, to: String) throws -> Int {
        let from = from.hasSuffix("/") ? from : from + "/"
        let to = to.hasSuffix("/") ? to : to + "/"
        var db: OpaquePointer?
        guard sqlite3_open_v2(store.path, &db, SQLITE_OPEN_READWRITE, nil) == SQLITE_OK, let db else {
            sqlite3_close(db)
            throw CocoaError(.fileWriteUnknown)
        }
        defer { sqlite3_close(db) }
        var stmt: OpaquePointer?
        let sql = "UPDATE ZJSONLFILECURSOR SET ZPATH = ?2 || substr(ZPATH, length(?1) + 1) "
            + "WHERE substr(ZPATH, 1, length(?1)) = ?1"
        guard sqlite3_prepare_v2(db, sql, -1, &stmt, nil) == SQLITE_OK else { throw CocoaError(.fileWriteUnknown) }
        defer { sqlite3_finalize(stmt) }
        let transient = unsafeBitCast(-1, to: sqlite3_destructor_type.self)
        sqlite3_bind_text(stmt, 1, from, -1, transient)
        sqlite3_bind_text(stmt, 2, to, -1, transient)
        guard sqlite3_step(stmt) == SQLITE_DONE else { throw CocoaError(.fileWriteUnknown) }
        return Int(sqlite3_changes(db))
    }

    /// Make `dir/projects` a clone of `source/projects`, replacing what was
    /// there. `cp -c` clones (no data copied on APFS) and keeps each file's
    /// size and mtime, which is what the file cursors compare.
    static func cloneProjects(from source: URL, into dir: URL) throws {
        let fm = FileManager.default
        try fm.createDirectory(at: dir, withIntermediateDirectories: true)
        let projects = dir.appendingPathComponent("projects")
        if fm.fileExists(atPath: projects.path) { try fm.removeItem(at: projects) }
        let cp = Process()
        cp.executableURL = URL(fileURLWithPath: "/bin/cp")
        cp.arguments = ["-c", "-R", source.appendingPathComponent("projects").path, dir.path + "/"]
        try cp.run()
        cp.waitUntilExit()
        guard cp.terminationStatus == 0 else { throw CocoaError(.fileWriteUnknown) }
    }

    static func query(_ store: URL, _ sql: String) throws -> [[String]] {
        var db: OpaquePointer?
        guard sqlite3_open_v2(store.path, &db, SQLITE_OPEN_READONLY, nil) == SQLITE_OK, let db else {
            sqlite3_close(db)
            throw CocoaError(.fileReadUnknown)
        }
        defer { sqlite3_close(db) }
        var stmt: OpaquePointer?
        guard sqlite3_prepare_v2(db, sql, -1, &stmt, nil) == SQLITE_OK else { throw CocoaError(.fileReadUnknown) }
        defer { sqlite3_finalize(stmt) }
        var out: [[String]] = []
        while sqlite3_step(stmt) == SQLITE_ROW {
            var row: [String] = []
            for i in 0..<sqlite3_column_count(stmt) {
                // Integer sums print exactly; `total()` returns a double
                // only when a column holds one.
                if sqlite3_column_type(stmt, i) == SQLITE_FLOAT {
                    let v = sqlite3_column_double(stmt, i)
                    row.append(v.rounded() == v && abs(v) < 9e15 ? String(Int64(v)) : String(v))
                } else {
                    row.append(sqlite3_column_text(stmt, i).map { String(cString: $0) } ?? "")
                }
            }
            out.append(row)
        }
        return out
    }

    static func size(_ url: URL) -> UInt64 {
        ((try? FileManager.default.attributesOfItem(atPath: url.path))?[.size] as? NSNumber)?.uint64Value ?? 0
    }

    static func mb(_ bytes: UInt64) -> String { String(format: "%.1f", Double(bytes) / 1_048_576) }
}

/// The harness's stand-ins for a new model (`PACER_INGEST_EXTRA_ENTITY`): one
/// that sorts before every shipped entity, one after.
@Model final class AAIngestProbeEntity {
    var note: String = ""
    init() {}
}

@Model final class Z999IngestProbeEntity {
    var note: String = ""
    init() {}
}

/// Outside the suite: a `@Suite` trait can't read its own type's members.
private var ingestHarnessIsEnabled: Bool {
    IngestHarness.env["PACER_INGEST_CLAUDE_DIR"] != nil || IngestHarness.env["PACER_INGEST_STORE"] != nil
}

/// One phase's cost: wall time, bytes written, the WAL's high-water mark.
struct PhaseRecord {
    var name: String
    var seconds: Double
    var logical: UInt64
    var disk: UInt64
    var walPeak: UInt64
    var storeAfter: UInt64
    /// The process's highest footprint during the phase, sampled; 0 for the
    /// cycle's own phases, which are laid out after the fact.
    var footprintPeak: UInt64 = 0

    var line: String {
        String(format: "%-14@ %8.2f s  %9@ MB logical  %9@ MB disk  WAL peak %8@ MB  store %8@ MB",
               name as NSString, seconds, IngestHarness.mb(logical) as NSString,
               IngestHarness.mb(disk) as NSString, IngestHarness.mb(walPeak) as NSString,
               IngestHarness.mb(storeAfter) as NSString)
            + (footprintPeak > 0 ? "  peak \(IngestHarness.mb(footprintPeak)) MB" : "")
    }
    var tsv: String {
        "\(name.trimmingCharacters(in: .whitespaces))\t\(String(format: "%.3f", seconds))\t\(logical)\t\(disk)\t\(walPeak)\t\(storeAfter)"
    }
}

/// This process's write counters, read every 50 ms on a plain thread (not the
/// cooperative pool, which is busy with the work being measured), with the
/// store's WAL size beside them.
final class WriteMeter: @unchecked Sendable {
    struct Point { let t: Double; let logical: UInt64; let disk: UInt64; let wal: UInt64; var footprint: UInt64 = 0 }

    private let lock = NSLock()
    private var points: [Point] = []
    private var running = false
    private let origin = Date()
    private let walPath: String
    private let storeURL: URL

    init(storeURL: URL) {
        self.storeURL = storeURL
        self.walPath = storeURL.path + "-wal"
    }

    /// `ri_logical_writes` is every byte the process wrote, whether or not it
    /// has reached the disk yet: what the kernel's disk-write limit and
    /// MetricKit count. `ri_diskio_byteswritten` is what reached the device
    /// on this process's account so far, and lags it by the page cache.
    static func counters() -> (logical: UInt64, disk: UInt64) {
        var info = rusage_info_v4()
        let ok = withUnsafeMutablePointer(to: &info) { ptr in
            ptr.withMemoryRebound(to: rusage_info_t?.self, capacity: 1) {
                proc_pid_rusage(getpid(), RUSAGE_INFO_V4, $0)
            }
        } == 0
        return ok ? (info.ri_logical_writes, info.ri_diskio_byteswritten) : (0, 0)
    }

    /// This process's physical footprint now, what Activity Monitor's Memory
    /// column shows.
    static func footprint() -> UInt64 {
        var info = rusage_info_v4()
        let ok = withUnsafeMutablePointer(to: &info) { ptr in
            ptr.withMemoryRebound(to: rusage_info_t?.self, capacity: 1) {
                proc_pid_rusage(getpid(), RUSAGE_INFO_V4, $0)
            }
        } == 0
        return ok ? info.ri_phys_footprint : 0
    }

    func elapsed() -> Double { Date().timeIntervalSince(origin) }

    private func sample() -> Point {
        let c = Self.counters()
        var st = stat()
        let wal = stat(walPath, &st) == 0 ? UInt64(st.st_size) : 0
        return Point(t: elapsed(), logical: c.logical, disk: c.disk, wal: wal, footprint: Self.footprint())
    }

    func start() {
        lock.lock(); running = true; points = [sample()]; lock.unlock()
        let thread = Thread { [self] in
            while true {
                Thread.sleep(forTimeInterval: 0.05)
                let p = sample()
                lock.lock()
                guard running else { lock.unlock(); return }
                points.append(p)
                lock.unlock()
            }
        }
        thread.qualityOfService = .userInteractive
        thread.start()
    }

    func stop() { lock.lock(); running = false; lock.unlock() }

    private func record(_ p: Point) { lock.lock(); points.append(p); lock.unlock() }

    /// Runs `work` as one named phase and appends its record. On the caller's
    /// actor, so the work runs exactly where it would without the meter.
    /// `T: Sendable` because the Swift 6.0 compiler (Xcode 16, the macOS 15
    /// CI job) treats `work` as nonisolated and refuses to send a
    /// non-Sendable result back to the caller's actor; newer compilers accept
    /// it, so only CI catches a regression here.
    func phase<T: Sendable>(_ name: String, into records: inout [PhaseRecord],
                  isolation: isolated (any Actor)? = #isolation,
                  _ work: () async throws -> T) async rethrows -> T {
        let a = sample(); record(a)
        let value = try await work()
        let b = sample(); record(b)
        var r = PhaseRecord(name: name, seconds: b.t - a.t, logical: b.logical - a.logical,
                            disk: b.disk - a.disk, walPeak: walPeak(from: a.t, to: b.t),
                            storeAfter: IngestHarness.size(storeURL))
        r.footprintPeak = footprintPeak(from: a.t, to: b.t)
        records.append(r)
        // As it ends, so a long or interrupted run still says where it got.
        print("[ingest] done: \(r.line)")
        return value
    }

    /// The highest footprint sampled in `t0...t1` (50 ms samples).
    private func footprintPeak(from t0: Double, to t1: Double) -> UInt64 {
        lock.lock(); defer { lock.unlock() }
        return points.filter { $0.t >= t0 && $0.t <= t1 }.map(\.footprint).max() ?? 0
    }

    private func walPeak(from t0: Double, to t1: Double) -> UInt64 {
        lock.lock(); defer { lock.unlock() }
        return points.filter { $0.t >= t0 && $0.t <= t1 }.map(\.wal).max() ?? 0
    }

    /// The counters at `t`, interpolated between the samples either side.
    private func at(_ t: Double) -> (logical: Double, disk: Double) {
        lock.lock(); let pts = points; lock.unlock()
        guard let first = pts.first else { return (0, 0) }
        guard t > first.t else { return (Double(first.logical), Double(first.disk)) }
        for (i, p) in pts.enumerated().dropFirst() where p.t >= t {
            let q = pts[i - 1]
            let f = p.t > q.t ? (t - q.t) / (p.t - q.t) : 1
            return (Double(q.logical) + f * (Double(p.logical) - Double(q.logical)),
                    Double(q.disk) + f * (Double(p.disk) - Double(q.disk)))
        }
        let last = pts[pts.count - 1]
        return (Double(last.logical), Double(last.disk))
    }

    /// The cycle's own phases, in the order `runScanCycle` ticks them, laid
    /// end to end from when the cycle started and charged the bytes written
    /// in each span. Approximate at the edges (50 ms samples), exact enough to
    /// say which phase wrote the gigabyte.
    func split(_ p: ScanCoordinator.PhaseTimings, from start: Double) -> [PhaseRecord] {
        let order: [(String, Double)] = [
            ("autoAlias", p.autoAliasMs), ("metaPrep", p.metaPrepMs), ("migration", p.migrationMs),
            ("scan", p.scanMs), ("restore", p.archiveRestoreMs), ("flush", p.flushMs),
            ("cursors", p.saveCursorsMs),
            ("daily", p.dailyRecomputeMs), ("hourly", p.hourlyRecomputeMs),
            ("project", p.projectRecomputeMs), ("session", p.sessionRecomputeMs),
            ("probe", p.probeMs), ("save", p.saveMs), ("notify", p.notifMs),
        ]
        var t = start
        var out: [PhaseRecord] = []
        for (name, ms) in order {
            let a = at(t), b = at(t + ms / 1000)
            out.append(PhaseRecord(name: "  " + name, seconds: ms / 1000,
                                   logical: UInt64(max(0, b.logical - a.logical)),
                                   disk: UInt64(max(0, b.disk - a.disk)),
                                   walPeak: walPeak(from: t, to: t + ms / 1000), storeAfter: 0))
            t += ms / 1000
        }
        return out
    }

    /// Every sample: elapsed s, cumulative logical and disk bytes, WAL bytes.
    func timeline() -> String {
        lock.lock(); let pts = points; lock.unlock()
        return (["t_s\tlogical_bytes\tdisk_bytes\twal_bytes"]
                + pts.map { String(format: "%.3f", $0.t) + "\t\($0.logical)\t\($0.disk)\t\($0.wal)" })
            .joined(separator: "\n") + "\n"
    }
}
