import Foundation
import SwiftData
import Testing
@testable import PacerCore
import PacerTestSandbox

/// On a frozen COPY of a real store (#653, AGENTS.md rule 8): how far the
/// rollups the incremental path maintains have drifted from their samples,
/// cost included, and what a project-day rebuild costs through the raw read
/// and through the SwiftData fetch. Nothing is saved: every rebuild stays
/// pending in a context that is dropped.
///
///     python3 -c "import sqlite3; s=sqlite3.connect('file:<live>?mode=ro', uri=True); \
///                 s.backup(sqlite3.connect('<dir>/pacer.sqlite'), pages=-1)"
///     PACER_VERIFY_PROBE_STORE=<dir>/pacer.sqlite PACER_VERIFY_PROBE_DAYS=3 \
///     PACER_VERIFY_PROBE_TIMING_DAY=2026-12-08 \
///     make test FILTER=RealStoreLiveVerifyProbe
///
/// Drift is counted the way the live verifier counts it (`driftFound`): every
/// bucket of the newest `PACER_VERIFY_PROBE_DAYS` days rebuilt from its
/// samples and compared with its row, at prices as the copy's own ledger has
/// them.
@Suite("Real-store live verification probe",
       .enabled(if: ProcessInfo.processInfo.environment["PACER_VERIFY_PROBE_STORE"] != nil))
struct RealStoreLiveVerifyProbe {

    func log(_ s: String) {
        print("\(Date().formatted(.iso8601.time(includingFractionalSeconds: true))) [verify-probe] \(s)")
    }

    @ScanActor
    @Test func driftAndRebuildCost() async throws {
        let env = ProcessInfo.processInfo.environment
        let storeURL = URL(fileURLWithPath: try #require(env["PACER_VERIFY_PROBE_STORE"]))
        if let live = try? PacerStore.storeURL() {
            let same = storeURL.resolvingSymlinksInPath().path == live.resolvingSymlinksInPath().path
            #expect(!same)
            guard !same else { return }
        }
        let days = Int(env["PACER_VERIFY_PROBE_DAYS"] ?? "") ?? 3
        let container = try PacerStore.makeModelContainer(at: storeURL)
        // The bundled catalog, and the copy's own ledger: the prices the app
        // priced its rows with.
        let table = PricingTable()
        try await table.ensureLoaded(cacheURL: URL(fileURLWithPath: "/nonexistent/litellm-pricing.json"))
        await SampleCostCache.reload(table, curatedCacheURL: URL(fileURLWithPath: "/nonexistent/price-history.json"))
        let read = ModelContext(container)
        await SampleCostCache.installLedger(try PriceLedgerStore.load(context: read))

        var newest = FetchDescriptor<TokenSample>(sortBy: [SortDescriptor(\.date, order: .reverse)])
        newest.fetchLimit = 1
        let lastDay = try #require(try read.fetch(newest).first).date
        let dates = try read.fetch(FetchDescriptor<DailyAggregate>(sortBy: [SortDescriptor(\.date, order: .reverse)]))
            .map(\.date)
        let firstDay = Array(NSOrderedSet(array: dates).array as! [String]).prefix(days).last ?? lastDay
        let projects = try read.fetch(FetchDescriptor<ProjectDailyAggregate>(
            predicate: #Predicate { $0.date >= firstDay }))
            .map { ProjectDatePair(projectPath: $0.projectPath, date: $0.date) }
        let daily = try read.fetch(FetchDescriptor<DailyAggregate>(
            predicate: #Predicate { $0.date >= firstDay }))
            .map { DateModelPair(date: $0.date, model: $0.model) }
        let hourly = try read.fetch(FetchDescriptor<HourlyAggregate>(
            predicate: #Predicate { $0.date >= firstDay }))
            .map { DateHourModelTriple(date: $0.date, hour: $0.hour, model: $0.model) }
        log("days \(firstDay)…\(lastDay): \(daily.count) daily, \(projects.count) project, \(hourly.count) hourly buckets")

        // Under the bulk threshold, so every bucket takes the per-bucket
        // rebuild the verifier's picks take.
        func chunks<T>(_ all: [T]) -> [[T]] {
            stride(from: 0, to: all.count, by: 63).map { Array(all[$0..<min($0 + 63, all.count)]) }
        }
        let context = ModelContext(container)
        var found = (daily: 0, project: 0, hourly: 0), checked = (daily: 0, project: 0, hourly: 0)
        for chunk in chunks(daily) {
            let set = Set(chunk)
            let s = try await AggregateRecomputer(container: container, context: context)
                .recompute(pairs: set, polluted: set, verifying: set)
            found.daily += s.driftFound; checked.daily += s.driftChecked
        }
        for chunk in chunks(hourly) {
            let set = Set(chunk)
            let s = try await HourlyAggregateRecomputer(container: container, context: context)
                .recompute(buckets: set, polluted: set, verifying: set)
            found.hourly += s.driftFound; checked.hourly += s.driftChecked
        }
        for chunk in chunks(projects) {
            let set = Set(chunk)
            let s = try await ProjectAggregateRecomputer(container: container, context: context)
                .recompute(pairs: set, polluted: set, verifying: set)
            found.project += s.driftFound; checked.project += s.driftChecked
        }
        log("drift: daily \(found.daily)/\(checked.daily) project \(found.project)/\(checked.project) "
            + "hourly \(found.hourly)/\(checked.hourly)")

        // A project-day rebuild, each read, each bucket of the newest day (or
        // `PACER_VERIFY_PROBE_TIMING_DAY`): three passes, best kept, in fresh
        // contexts.
        let timingDay = env["PACER_VERIFY_PROBE_TIMING_DAY"] ?? lastDay
        let today = try read.fetch(FetchDescriptor<ProjectDailyAggregate>(
            predicate: #Predicate { $0.date == timingDay }))
            .map { ProjectDatePair(projectPath: $0.projectPath, date: $0.date) }
        var rows: [(pair: ProjectDatePair, raw: Double, fetch: Double)] = []
        for pair in today {
            var best = (raw: Double.infinity, fetch: Double.infinity)
            for _ in 0..<3 {
                for raw in [true, false] {
                    let recomputer = ProjectAggregateRecomputer(
                        container: container, context: ModelContext(container))
                    recomputer.readsRaw = raw
                    let start = ContinuousClock.now
                    _ = try await recomputer.recompute(pairs: [pair], polluted: [pair])
                    let ms = Double((ContinuousClock.now - start) / .microseconds(1)) / 1_000
                    if raw { best.raw = min(best.raw, ms) } else { best.fetch = min(best.fetch, ms) }
                }
            }
            rows.append((pair, best.raw, best.fetch))
        }
        let raw = rows.map(\.raw).sorted(), fetch = rows.map(\.fetch).sorted()
        func pct(_ xs: [Double], _ p: Double) -> Double { xs.isEmpty ? 0 : xs[min(xs.count - 1, Int(Double(xs.count) * p))] }
        log(String(format: "project-day rebuild on %@ (%d buckets), ms raw / fetch: median %.1f / %.1f, p90 %.1f / %.1f, max %.1f / %.1f, total %.0f / %.0f",
                   timingDay, rows.count, pct(raw, 0.5), pct(fetch, 0.5), pct(raw, 0.9), pct(fetch, 0.9),
                   raw.last ?? 0, fetch.last ?? 0, raw.reduce(0, +), fetch.reduce(0, +)))
    }
}
