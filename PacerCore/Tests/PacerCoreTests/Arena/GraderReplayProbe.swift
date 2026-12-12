import Darwin
import Foundation
import SQLite3
import SwiftData
import Testing
@testable import PacerCore

/// #644: the grader's incremental path (0.9.15, #536) against a full re-grade
/// of the same frozen store, on the weekly windows.
///
/// Two clones of a COPY of a real store (never the live file), each with the
/// chosen models' weekly grades from `SINCE` on taken out of the record:
///
/// - **full**: one pass at the copy's newest reading, from scratch (every
///   cycle in depth read and graded, as a first launch grades it);
/// - **incr**: the app's loop replayed. Limit rows after `FROM` are set
///   aside and put back step by step (`STEP_MIN`, the app's 15 minutes),
///   each step noted to the write counter as the poller notes its saves, the
///   history cache moved on as the live lane moves it, then one pass at the
///   step's time: a full pass at `FROM`, then quiet checks, incremental reads,
///   a cycle's reset coming due and the day's full pass, as they fall.
///
/// Then every grade the two made, per window and account: the same keys, the
/// same forecasts, truths and readings; and the ranking (`EngineSelfEval
/// .rankRL`, as the engine calls it) and pick each record gives, beside the
/// production record's. Also, for each cycle the replay graded, how long
/// after it became gradable (its reset passed and the next cycle's first
/// reading landed).
///
///     PACER_GRADER_REPLAY_STORE=<copy>/pacer.sqlite \
///     PACER_GRADER_REPLAY_DIR=<scratch folder> \
///       make test FILTER=GraderReplayProbe
///
/// Optional: `_FROM` (ISO 8601, default 2026-12-05T12:00:00Z), `_SINCE`
/// (period key, default 2026-11-20), `_STEP_MIN` (15), `_MODELS` (comma
/// list), `_LIVE` (0: no live-lane cache moves). Prints 4-character account
/// prefixes only.
@Suite("Grader replay probe (#644)", .serialized,
       .enabled(if: ProcessInfo.processInfo.environment["PACER_GRADER_REPLAY_STORE"] != nil))
struct GraderReplayProbe {
    static let env = ProcessInfo.processInfo.environment
    static let defaultModels = [
        "naive-flat", "g2-07-opus-limit", "g1-01-sonnet-calibrate123", "fm-timestral-5m-meter",
        "g2-06-opus-fmgate2", "g1-10-fable-analog", "spend-decay-6h", "g2-05-sonnet-final",
    ]

    struct ProbeError: Error, CustomStringConvertible {
        let description: String
        init(_ d: String) { description = d }
    }

    // MARK: SQLite

    final class DB {
        let db: OpaquePointer
        init(_ path: String, readOnly: Bool = false) throws {
            var p: OpaquePointer?
            guard sqlite3_open_v2(path, &p, readOnly ? SQLITE_OPEN_READONLY : SQLITE_OPEN_READWRITE, nil) == SQLITE_OK,
                  let p else { throw ProbeError("open \(path)") }
            db = p
            sqlite3_busy_timeout(db, 60_000)
        }
        deinit { sqlite3_close(db) }
        func exec(_ sql: String) throws {
            var err: UnsafeMutablePointer<CChar>?
            guard sqlite3_exec(db, sql, nil, nil, &err) == SQLITE_OK else {
                let m = err.map { String(cString: $0) } ?? "?"
                sqlite3_free(err)
                throw ProbeError(m)
            }
        }
        func each(_ sql: String, _ body: (OpaquePointer) -> Void) throws {
            var st: OpaquePointer?
            guard sqlite3_prepare_v2(db, sql, -1, &st, nil) == SQLITE_OK, let st else {
                throw ProbeError(String(cString: sqlite3_errmsg(db)))
            }
            defer { sqlite3_finalize(st) }
            while sqlite3_step(st) == SQLITE_ROW { body(st) }
        }
        var changes: Int { Int(sqlite3_changes(db)) }
    }

    static func text(_ st: OpaquePointer, _ i: Int32) -> String? {
        sqlite3_column_text(st, i).map { String(cString: $0) }
    }
    static func double(_ st: OpaquePointer, _ i: Int32) -> Double? {
        sqlite3_column_type(st, i) == SQLITE_NULL ? nil : sqlite3_column_double(st, i)
    }

    // MARK: Record rows

    struct Row: Equatable {
        let surface, method, period, bucket: String
        let predicted, truth: Double
        let reading: Double?
        let inputs: String?
        var record: EngineSelfEval.Record {
            .init(method: method, bucket: bucket, periodKey: period, predicted: predicted, truth: truth,
                  inputs: inputs, reading: reading)
        }
    }

    static let weeklySurfaces = "(ZSURFACE LIKE 'rl-seven_day#%' OR ZSURFACE LIKE 'rl-weekly_scoped|%#%')"

    /// Every current-grading row on the weekly surfaces, by key.
    static func rows(_ path: String) throws -> [String: Row] {
        var out: [String: Row] = [:]
        try DB(path, readOnly: true).each("""
            SELECT ZKEY, ZSURFACE, ZMETHOD, ZPERIODKEY, ZBUCKET, ZPREDICTED, ZTRUTH, ZREADING, ZINPUTS
            FROM ZENGINEEVALOUTCOME WHERE \(weeklySurfaces) AND ZBUCKET LIKE '%|\(EngineSelfEval.rlGrading.version)'
            """) { st in
            guard let key = text(st, 0) else { return }
            out[key] = Row(surface: text(st, 1) ?? "", method: text(st, 2) ?? "", period: text(st, 3) ?? "",
                           bucket: text(st, 4) ?? "", predicted: double(st, 5) ?? .nan, truth: double(st, 6) ?? .nan,
                           reading: double(st, 7), inputs: text(st, 8))
        }
        return out
    }

    static func window(_ surface: String) -> String {
        let base = surface.split(separator: "#").first.map(String.init) ?? surface
        return base.hasPrefix("rl-seven_day") ? "seven_day" : "weekly_scoped"
    }
    static func acct(_ surface: String) -> String { String(surface.split(separator: "#").last?.prefix(4) ?? "") }
    static func f(_ x: Double, _ d: Int = 3) -> String { x.isFinite ? String(format: "%.\(d)f", x) : "-" }

    // MARK: Runtime

    /// The chosen models only, competing on the weekly windows only: their
    /// five-hour grades are not part of the question, and nothing else of the
    /// app's roster runs.
    static func runtime(_ container: ModelContainer, models: Set<String>, writes: RateLimitWriteCounter?,
                        landed: @escaping @Sendable (String, [EngineSelfEval.NewOutcome]) async -> Void)
        -> ArenaRuntime {
        let registry = ArenaRegistry.all.map { spec -> ArenaModelSpec in
            var s = spec
            if models.contains(s.name) { s.targets.remove(.meterFiveHour) }
            return s
        }
        var config = ArenaRecordScorer.Config()
        config.dutyCycle = 1
        config.adaptiveBudget = false
        config.limitWrites = writes
        return ArenaRuntime(container: container, roster: ArenaRoster(registry: registry, only: models),
                            ensureWeights: { _ in }, config: config, progress: ArenaScoringProgressBoard(),
                            pressure: MemoryPressure(), onRecordLanded: landed, onLiveLanded: { _ in })
    }

    /// When the replay graded each (surface, period), in replay time.
    final class Landing: @unchecked Sendable {
        private let lock = NSLock()
        private var now = Date.distantPast
        private var at: [String: Date] = [:]
        func set(_ t: Date) { lock.withLock { now = t } }
        func landed(_ news: [EngineSelfEval.NewOutcome], account: String) {
            lock.withLock {
                for n in news {
                    let key = EngineScope.account(account).qualify(n.surface) + "|" + n.periodKey
                    if at[key] == nil { at[key] = now }
                }
            }
        }
        var graded: [String: Date] { lock.withLock { at } }
    }

    static func clone(_ source: URL, to dest: URL) throws {
        for s in ["", "-wal", "-shm"] { try? FileManager.default.removeItem(atPath: dest.path + s) }
        guard copyfile(source.path, dest.path, nil, copyfile_flags_t(COPYFILE_CLONE)) == 0 else {
            throw ProbeError("clone \(source.lastPathComponent)")
        }
    }

    // MARK: The probe

    @Test func incrementalAgainstFull() async throws {
        setvbuf(stdout, nil, _IOLBF, 0)
        let source = URL(fileURLWithPath: try #require(Self.env["PACER_GRADER_REPLAY_STORE"]))
        let dir = URL(fileURLWithPath: try #require(Self.env["PACER_GRADER_REPLAY_DIR"]), isDirectory: true)
        if let live = try? PacerStore.storeURL() {
            let same = source.resolvingSymlinksInPath().path == live.resolvingSymlinksInPath().path
            #expect(!same)
            guard !same else { return }
        }
        let models = (Self.env["PACER_GRADER_REPLAY_MODELS"].map { $0.split(separator: ",").map(String.init) }
            ?? Self.defaultModels)
        let modelSet = Set(models)
        let since = Self.env["PACER_GRADER_REPLAY_SINCE"] ?? "2026-11-20"
        let step = (Double(Self.env["PACER_GRADER_REPLAY_STEP_MIN"] ?? "") ?? 15) * 60
        let liveLane = Self.env["PACER_GRADER_REPLAY_LIVE"] != "0"
        let from = try #require(ISO8601DateFormatter().date(from: Self.env["PACER_GRADER_REPLAY_FROM"]
            ?? "2026-12-05T12:00:00Z"))
        // History reuse (E): off in releases; `_REUSE=1` runs it as a Mac
        // with the override does.
        if let reuse = Self.env["PACER_GRADER_REPLAY_REUSE"] {
            PacerPreferences.privateStore.set(reuse == "1", forKey: ArenaHistoryReuse.defaultsKey)
        }
        print("PROBE history reuse \(ArenaHistoryReuse.isEnabled())")
        let selectable = Set(ArenaRoster(registry: ArenaRegistry.all, only: modelSet).selectable.map(\.name))
        #expect(selectable == modelSet, "not selectable: \(modelSet.subtracting(selectable).sorted())")

        var nowRef = 0.0
        try DB(source.path, readOnly: true).each("SELECT MAX(ZSAMPLEDAT) FROM ZRATELIMITSAMPLE") {
            nowRef = sqlite3_column_double($0, 0)
        }
        let now = Date(timeIntervalSinceReferenceDate: nowRef)
        print("PROBE now \(now), from \(from), since \(since), step \(Int(step / 60)) min, live lane \(liveLane)")
        print("PROBE models \(models.joined(separator: ","))")

        let full = dir.appendingPathComponent("full.sqlite"), incr = dir.appendingPathComponent("incr.sqlite")
        let inList = models.map { "'\($0)'" }.joined(separator: ",")
        for u in [full, incr] {
            try Self.clone(source, to: u)
            let db = try DB(u.path)
            try db.exec("""
                DELETE FROM ZENGINEEVALOUTCOME WHERE \(Self.weeklySurfaces) AND ZMETHOD IN (\(inList))
                AND ZPERIODKEY >= '\(since)' AND ZBUCKET LIKE '%|\(EngineSelfEval.rlGrading.version)'
                """)
            print("PROBE \(u.lastPathComponent): \(db.changes) grade(s) taken out")
        }
        do {
            // The replay's limit rows after `from`, set aside to be put back
            // as the poller wrote them.
            let db = try DB(incr.path)
            let r = from.timeIntervalSinceReferenceDate
            try db.exec("""
                CREATE TABLE FUT_R AS SELECT * FROM ZRATELIMITSAMPLE WHERE ZSAMPLEDAT > \(r);
                DELETE FROM ZRATELIMITSAMPLE WHERE ZSAMPLEDAT > \(r);
                CREATE INDEX FUT_R_AT ON FUT_R(ZSAMPLEDAT);
                CREATE TABLE FUT_U AS SELECT * FROM ZUSAGELIMITSAMPLE WHERE ZSAMPLEDAT > \(r);
                DELETE FROM ZUSAGELIMITSAMPLE WHERE ZSAMPLEDAT > \(r);
                CREATE INDEX FUT_U_AT ON FUT_U(ZSAMPLEDAT);
                """)
        }

        // (a) Full, from scratch, at the copy's newest reading.
        let cFull = try PacerStore.makeModelContainer(at: full)
        let accounts = try ModelContext(cFull).fetch(FetchDescriptor<Account>()).map(\.id).sorted()
        print("PROBE accounts \(accounts.map { String($0.prefix(4)) })")
        let w0 = Date()
        let rFull = await Self.runtime(cFull, models: modelSet, writes: nil, landed: { _, _ in })
            .scorer.pass(accounts: accounts, now: now)
        print("PROBE full pass: \(rFull.cycles) cycles, \(rFull.outcomes) outcomes, \(rFull.declined) declined, "
              + "\(Self.f(Date().timeIntervalSince(w0), 0)) s")

        // (b) The app's loop, replayed.
        let cIncr = try PacerStore.makeModelContainer(at: incr)
        let writes = RateLimitWriteCounter()
        let landing = Landing()
        let rt = Self.runtime(cIncr, models: modelSet, writes: writes, landed: { account, news in
            landing.landed(news, account: account)
        })
        let db = try DB(incr.path)
        var t = from
        var passes = 0, quiet = 0, probed = 0, read = 0, outcomes = 0
        let w1 = Date()
        while true {
            let tr = t.timeIntervalSinceReferenceDate
            var touched = Set<String>()
            var unattributed = false
            try db.each("""
                SELECT DISTINCT ZACCOUNTID FROM FUT_R WHERE ZSAMPLEDAT <= \(tr)
                UNION SELECT DISTINCT ZACCOUNTID FROM FUT_U WHERE ZSAMPLEDAT <= \(tr)
                """) { st in
                if let a = Self.text(st, 0) { touched.insert(a) } else { unattributed = true }
            }
            if !touched.isEmpty || unattributed {
                try db.exec("""
                    BEGIN;
                    INSERT INTO ZRATELIMITSAMPLE SELECT * FROM FUT_R WHERE ZSAMPLEDAT <= \(tr);
                    DELETE FROM FUT_R WHERE ZSAMPLEDAT <= \(tr);
                    INSERT INTO ZUSAGELIMITSAMPLE SELECT * FROM FUT_U WHERE ZSAMPLEDAT <= \(tr);
                    DELETE FROM FUT_U WHERE ZSAMPLEDAT <= \(tr);
                    COMMIT;
                    """)
                for a in touched { writes.note(account: a) }
                if unattributed { writes.note(account: nil) }
            }
            if liveLane {
                for a in accounts { _ = await rt.history.store(account: a, now: t) }
            }
            landing.set(t)
            let r = await rt.scorer.pass(accounts: accounts, now: t)
            passes += 1; quiet += r.accountsQuiet; probed += r.accountsProbed; read += r.accountsRead
            outcomes += r.outcomes
            if r.outcomes > 0 {
                print("PROBE replay \(t): read \(r.accountsRead), graded \(r.cycles) cycles, \(r.outcomes) outcomes")
            }
            if t >= now { break }
            t = min(now, t.addingTimeInterval(step))
        }
        let reasons = [ArenaRecordScorer.ReadReason.first, .inputs, .ceiling, .rewrite, .due, .newCycle]
            .map { "\($0.rawValue)=\(rt.scorer.reads.count($0))" }.joined(separator: " ")
        print("PROBE replay: \(passes) passes, account-passes quiet \(quiet), probed \(probed), read \(read) "
              + "(\(reasons)); \(outcomes) outcomes; \(Self.f(Date().timeIntervalSince(w1), 0)) s")

        // MARK: Compare
        let a = try Self.rows(full.path), b = try Self.rows(incr.path), p = try Self.rows(source.path)
        func mine(_ rows: [String: Row]) -> [String: Row] {
            rows.filter { modelSet.contains($0.value.method) && $0.value.period >= since }
        }
        let ma = mine(a), mb = mine(b), mp = mine(p)
        let surfaces = Set(ma.values.map(\.surface)).union(mb.values.map(\.surface)).sorted()
        print("PROBE --- grades, full (A) vs replay (B) vs production (P); keys from \(since)")
        print("PROBE window          acct  nA    nB    onlyA onlyB dPred maxdPred dTruth dRead | nP   dPredAP maxdAP")
        var anyDiff = false
        for s in surfaces {
            let ka = Set(ma.filter { $0.value.surface == s }.keys), kb = Set(mb.filter { $0.value.surface == s }.keys)
            let kp = Set(mp.filter { $0.value.surface == s }.keys)
            var dPred = 0, dTruth = 0, dRead = 0, maxd = 0.0
            for k in ka.intersection(kb) {
                let x = ma[k]!, y = mb[k]!
                let d = abs(x.predicted - y.predicted)
                if d > 1e-9 { dPred += 1; maxd = max(maxd, d) }
                if abs(x.truth - y.truth) > 1e-9 { dTruth += 1 }
                if x.reading != y.reading { dRead += 1 }
            }
            var dAP = 0, maxAP = 0.0
            for k in ka.intersection(kp) {
                let d = abs(ma[k]!.predicted - mp[k]!.predicted)
                if d > 1e-9 { dAP += 1; maxAP = max(maxAP, d) }
            }
            let onlyA = ka.subtracting(kb).count, onlyB = kb.subtracting(ka).count
            if onlyA + onlyB + dPred + dTruth + dRead > 0 { anyDiff = true }
            print("PROBE \(Self.window(s).padding(toLength: 15, withPad: " ", startingAt: 0)) \(Self.acct(s))  "
                  + "\(ka.count)\t\(kb.count)\t\(onlyA)\t\(onlyB)\t\(dPred)\t\(Self.f(maxd))\t\(dTruth)\t\(dRead) | "
                  + "\(kp.count)\t\(dAP)\t\(Self.f(maxAP))")
            // Which cycles differ, if any.
            let periods = Set(ka.symmetricDifference(kb).compactMap { ma[$0]?.period ?? mb[$0]?.period })
                .union(ka.intersection(kb).filter { abs(ma[$0]!.predicted - mb[$0]!.predicted) > 1e-9 }
                    .map { ma[$0]!.period })
            for per in periods.sorted() {
                let inA = ka.filter { ma[$0]!.period == per }.count, inB = kb.filter { mb[$0]!.period == per }.count
                print("PROBE     differs in cycle \(per): A \(inA) grades, B \(inB)")
            }
        }

        // Per model, over the keys both graded: mean miss.
        print("PROBE --- mean |miss| per model over keys graded by both, A / B / P")
        for kind in ["seven_day", "weekly_scoped"] {
            for m in models {
                let keys = Set(ma.filter { $0.value.method == m && Self.window($0.value.surface) == kind }.keys)
                    .intersection(mb.keys)
                guard !keys.isEmpty else { continue }
                func mean(_ rows: [String: Row]) -> Double {
                    let e = keys.compactMap { rows[$0] }.map { abs($0.predicted - $0.truth) }
                    return e.isEmpty ? .nan : e.reduce(0, +) / Double(e.count)
                }
                print("PROBE \(kind) \(m): n \(keys.count)  \(Self.f(mean(ma))) / \(Self.f(mean(mb))) / \(Self.f(mean(mp)))")
            }
        }

        // The ranking and pick each record gives (every method of the
        // surface: the engine's own rows and the other arena models' are the
        // same in all three).
        print("PROBE --- pick at x = 0.25 / 0.5 / 0.75, and its typical miss at 0.5: A | B | P")
        let complexity = UsageIntelligenceEngine.rlComplexities(arena: .standard)
        let params = EngineParams.current
        var pickDiff = false
        for s in surfaces {
            let target: ArenaTarget = Self.window(s) == "seven_day" ? .meterSevenDay : .meterScoped
            let candidates = Set(RateLimitRoster.engineIds).union(ArenaRoster.standard.specs(for: target).map(\.name))
            func rank(_ rows: [String: Row], _ x: Double) -> EngineSelfEval.RLRanking {
                EngineSelfEval.rankRL(rows.values.filter { $0.surface == s }.map(\.record), candidates: candidates,
                                      complexity: complexity, weekly: true, at: x,
                                      depth: EngineSelfEval.rlDepth(weekly: true),
                                      tieRelative: params.rlTieRelative > 0 ? params.rlTieRelative : nil,
                                      disagreement: params.rlDisagreementPoints > 0 ? params.rlDisagreementPoints : nil)
            }
            func line(_ rows: [String: Row]) -> String {
                let picks = [0.25, 0.5, 0.75].map { rank(rows, $0).pick ?? "none" }
                let mid = rank(rows, 0.5)
                let miss = mid.standings.first { $0.method == mid.pick }?.typicalAbsError ?? .nan
                return picks.joined(separator: " / ") + " (" + Self.f(miss, 2) + ")"
            }
            let la = line(a), lb = line(b), lp = line(p)
            if la != lb { pickDiff = true }
            print("PROBE \(Self.window(s)) \(Self.acct(s)): \(la) | \(lb)\(la == lb ? " (same)" : " (DIFFERS)") | \(lp)")
        }

        // The production record day by day: what `forecast.error_pp` sends
        // (the pick's typical miss), from the cycles graded by each day.
        print("PROBE --- production record by day: pick (typical miss) at x = 0.5, cycles reset by that day")
        let iso = ISO8601DateFormatter()
        let pSurfaces = Set(p.values.map(\.surface)).sorted()
        for s in pSurfaces {
            let target: ArenaTarget = Self.window(s) == "seven_day" ? .meterSevenDay : .meterScoped
            let candidates = Set(RateLimitRoster.engineIds).union(ArenaRoster.standard.specs(for: target).map(\.name))
            let records = p.values.filter { $0.surface == s }.map(\.record)
            var last = ""
            var parts: [String] = []
            var day = try #require(iso.date(from: "2026-11-15T00:00:00Z"))
            while day <= now.addingTimeInterval(86400) {
                let cutoff = iso.string(from: day)
                let r = EngineSelfEval.rankRL(records.filter { $0.periodKey <= cutoff }, candidates: candidates,
                                              complexity: complexity, weekly: true, at: 0.5,
                                              depth: EngineSelfEval.rlDepth(weekly: true),
                                              tieRelative: params.rlTieRelative > 0 ? params.rlTieRelative : nil,
                                              disagreement: params.rlDisagreementPoints > 0
                                                  ? params.rlDisagreementPoints : nil)
                let miss = r.standings.first { $0.method == r.pick }?.typicalAbsError ?? .nan
                let text = "\(r.pick ?? "none")(\(Self.f(miss, 2)))"
                if text != last { parts.append(String(cutoff.prefix(10).dropFirst(5)) + " " + text); last = text }
                day = day.addingTimeInterval(86400)
            }
            print("PROBE \(Self.window(s)) \(Self.acct(s)): " + parts.joined(separator: "; "))
        }

        // How long after it became gradable the replay graded each cycle.
        print("PROBE --- replay latency: cycle graded at (replay time) - gradable at (reset passed and next cycle seen)")
        let src = try DB(source.path, readOnly: true)
        for (key, gradedAt) in landing.graded.sorted(by: { $0.key < $1.key }) {
            let parts = key.split(separator: "|", omittingEmptySubsequences: false).map(String.init)
            guard let period = parts.last, let reset = EngineSelfEval.periodDateRL(period) else { continue }
            let surface = parts.dropLast().joined(separator: "|")
            guard let account = surface.split(separator: "#").last.map(String.init) else { continue }
            let r = reset.timeIntervalSinceReferenceDate
            var next: Double?
            if Self.window(surface) == "seven_day" {
                try src.each("""
                    SELECT MIN(ZSAMPLEDAT) FROM ZRATELIMITSAMPLE WHERE ZACCOUNTID = '\(account)'
                    AND ZWINDOW = 'seven_day' AND ZRESETSAT > \(r + 1800)
                    """) { next = Self.double($0, 0) }
            } else {
                try src.each("""
                    SELECT MIN(ZSAMPLEDAT) FROM ZUSAGELIMITSAMPLE WHERE ZACCOUNTID = '\(account)'
                    AND ZIDENTITY LIKE 'weekly_scoped%' AND ZRESETSAT > \(r + 1800)
                    """) { next = Self.double($0, 0) }
            }
            let gradable = max(r, next ?? r)
            let lag = gradedAt.timeIntervalSinceReferenceDate - gradable
            print("PROBE \(Self.window(surface)) \(Self.acct(surface)) \(period): graded \(gradedAt), "
                  + "\(Self.f(lag / 60, 0)) min after gradable"
                  + (gradedAt <= from ? " (first pass)" : ""))
        }
        print("PROBE verdict: grades \(anyDiff ? "DIFFER" : "identical"), picks \(pickDiff ? "DIFFER" : "identical")")
    }

    /// Where the full re-grade and the replay differ, which input moves the
    /// forecast: a history read later starts later (`depthDays` before its
    /// `now`), so an account with more than that much data shows its models
    /// a different past. One meter-only model, one cycle, every cut, on three
    /// histories: read when the replay graded it, read at the copy's end, and
    /// read at the copy's end but from the first one's start. Set
    /// `PACER_GRADER_REPLAY_WINDOW_CHECK=1` (after the replay, on its `full`
    /// clone); `_CYCLE` names the cycle's reset (default 2026-12-07T10:00:00Z).
    @Test func aLaterReadStartsLater() throws {
        guard Self.env["PACER_GRADER_REPLAY_WINDOW_CHECK"] == "1" else { return }
        setvbuf(stdout, nil, _IOLBF, 0)
        let dir = URL(fileURLWithPath: try #require(Self.env["PACER_GRADER_REPLAY_DIR"]), isDirectory: true)
        let url = dir.appendingPathComponent("full.sqlite")
        let iso = ISO8601DateFormatter()
        let resetKey = Self.env["PACER_GRADER_REPLAY_CYCLE"] ?? "2026-12-07T10:00:00Z"
        let reset = try #require(iso.date(from: resetKey))
        // The account with the oldest reading: the one with more history
        // than a read keeps.
        var account = "", nowRef = 0.0
        try DB(url.path, readOnly: true).each("""
            SELECT ZACCOUNTID FROM ZRATELIMITSAMPLE WHERE ZACCOUNTID IS NOT NULL ORDER BY ZSAMPLEDAT LIMIT 1
            """) { account = Self.text($0, 0) ?? "" }
        try DB(url.path, readOnly: true).each("SELECT MAX(ZSAMPLEDAT) FROM ZRATELIMITSAMPLE") {
            nowRef = sqlite3_column_double($0, 0)
        }
        let now = Date(timeIntervalSinceReferenceDate: nowRef)
        let container = try PacerStore.makeModelContainer(at: url)
        let limits = ArenaHistoryBuilder.readLimits(container: container, account: account,
                                                    since: now.addingTimeInterval(-200 * 86400))
        let f = EngineFeatures.build(now: now, calendar: .current, daily: [], hourly: [], rate: limits.rate,
                                     lastArrivalAt: nil, scoped: limits.scoped)
        let window = try #require(f.windows.first { $0.key == "seven_day" })
        let binding = try #require(ArenaWindowBinding.make(account: account, window: window))
        let (_, cycles) = BurnTrajectory.segment(samples: try #require(f.rateLimit[window.key]),
                                                 duration: window.duration, now: now)
        let cycle = try #require(cycles.first { EngineSelfEval.periodKeyRL($0.resetsAt) == EngineSelfEval.periodKeyRL(reset) })
        // When the replay's history for this cycle was read (its six-hourly
        // build before the cycle was graded), and the copy's end.
        let early = reset.addingTimeInterval(-4 * 3600)
        let extra = Int((now.timeIntervalSince(early) / 86400).rounded(.up))
        let stores: [(String, ArenaHistoryStore)] = [
            ("read then", ArenaHistoryBuilder.build(container: container, account: account, now: early).store),
            ("read at end", ArenaHistoryBuilder.build(container: container, account: account, now: now).store),
            ("read at end, start of then", ArenaHistoryBuilder.build(container: container, account: account, now: now,
                                                                     depthDays: ArenaHistoryBuilder.depthDays + extra).store),
        ]
        let model = Self.env["PACER_GRADER_REPLAY_MODELS"] ?? "g2-07-opus-limit"
        let grading = EngineSelfEval.rlGrading
        let duration = cycle.resetsAt.timeIntervalSince(cycle.cycleStart)
        print("PROBE window check: account \(account.prefix(4)), cycle \(resetKey), model \(model)")
        for (label, store) in stores {
            let runner = ArenaRunner(registry: ArenaRegistry.all, services: ArenaServices(weights: ArenaRuntime.defaultWeights))
            var out: [String] = []
            for cut in grading.cuts {
                let cutNow = cycle.cycleStart.addingTimeInterval(duration * cut)
                guard let seen = cycle.gradedReadings(at: cutNow) else { out.append("-"); continue }
                let partial = BurnTrajectory.PartialCycle(samples: seen, now: cutNow, cycleStart: cycle.cycleStart,
                                                          resetsAt: cycle.resetsAt)
                let history = ArenaHistory(store: store, now: ArenaCut.millis(cutNow), accounts: [account])
                let shown = (try? runner.projection(model: model, binding: binding, history: history,
                                                    resetAt: ArenaTime.millis(cycle.resetsAt)))
                    .map { BurnTrajectory.displayedAtReset($0.closure, partial: partial) }
                out.append(shown.map { Self.f($0, 2) } ?? "x")
            }
            print("PROBE   \(label.padding(toLength: 27, withPad: " ", startingAt: 0)) starts "
                  + "\(iso.string(from: ArenaTime.date(store.dataStart)).prefix(10)): " + out.joined(separator: " "))
        }
    }
}
