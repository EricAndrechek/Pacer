import Foundation
import Testing
import SwiftData
@testable import PacerCore

/// What the grader's reads, the account totals and the history's six-hourly
/// read cost on a COPY of a real store, before and after they were bounded.
/// Off unless `PACER_READS_PROBE_STORE` names the copy (never the live file):
///
///     sqlite3 <live pacer.sqlite> ".backup /tmp/copy/pacer.sqlite"
///     PACER_READS_PROBE_STORE=/tmp/copy/pacer.sqlite \
///       swift test --filter ArenaReadsProbe
///
/// Prints wall and CPU seconds per step. Bytes read are measured outside,
/// from SQLite's page-cache misses for the same queries.
@Suite("Arena reads probe", .serialized,
       .enabled(if: ProcessInfo.processInfo.environment["PACER_READS_PROBE_STORE"] != nil))
struct ArenaReadsProbe {

    static func cpu() -> Double {
        var ru = rusage()
        getrusage(RUSAGE_SELF, &ru)
        return Double(ru.ru_utime.tv_sec + ru.ru_stime.tv_sec)
            + Double(ru.ru_utime.tv_usec + ru.ru_stime.tv_usec) / 1e6
    }

    static func timed<T>(_ label: String, _ body: () throws -> T) rethrows -> T {
        let w0 = Date(), c0 = cpu()
        let out = try body()
        print(String(format: "PROBE %-44@ wall %7.2f s  cpu %7.2f s", label as NSString,
                     Date().timeIntervalSince(w0), cpu() - c0))
        return out
    }

    @Test @ScanActor func measure() throws {
        let env = ProcessInfo.processInfo.environment
        let url = URL(fileURLWithPath: try #require(env["PACER_READS_PROBE_STORE"]))
        if let live = try? PacerStore.storeURL() {
            let same = url.resolvingSymlinksInPath().path == live.resolvingSymlinksInPath().path
            #expect(!same)
            guard !same else { return }
        }
        setvbuf(stdout, nil, _IOLBF, 0)
        let container = try PacerStore.makeModelContainer(at: url)
        let accounts = try ModelContext(container).fetch(FetchDescriptor<Account>()).map(\.id)
        let now = Date()
        let since = now.addingTimeInterval(-32 * 86400)

        // The grader's limit read, per pass: before (live and archive) and after (live only).
        var before = 0, after = 0
        for a in accounts {
            let all = Self.timed("grader read, with archive …\(a.suffix(4))") {
                ArenaHistoryBuilder.readLimits(container: container, account: a, since: since)
            }
            let live = Self.timed("grader read, live only …\(a.suffix(4))") {
                ArenaHistoryBuilder.readLimits(container: container, account: a, since: since, archive: false)
            }
            #expect(all.rate.count == live.rate.count && all.scoped.count == live.scoped.count)
            before += all.count; after += live.count
            _ = Self.timed("grader probe, 15 min of rows …\(a.suffix(4))") {
                ArenaHistoryBuilder.readLiveLimits(container: container, account: a,
                                                   since: now.addingTimeInterval(-900))
            }
        }
        print("PROBE grader rows read: \(before) before, \(after) after (identical)")

        // Account totals: a full count, then a refresh with the rows of ten minutes.
        let totals = AccountTotalsStore()
        Self.timed("totals: full count") { _ = totals.refreshIfNeeded(container: container, force: true) }
        Self.timed("totals: rows since") { _ = totals.refreshIfNeeded(container: container, force: true) }
        #expect(totals.snapshot() == AccountTotalsStore.compute(container: container))

        // The six-hourly read of the busiest account: a fresh build, and the
        // read that decides whether its generation carries on.
        let busiest = try accounts.max { a, b in
            let ctx = ModelContext(container)
            return try ctx.fetchCount(FetchDescriptor<TokenSample>(predicate: #Predicate { $0.accountId == a }))
                < ctx.fetchCount(FetchDescriptor<TokenSample>(predicate: #Predicate { $0.accountId == b }))
        }
        guard let busiest else { return }
        let built = Self.timed("history: full build …\(busiest.suffix(4))") {
            ArenaHistoryBuilder.build(container: container, account: busiest, now: now)
        }
        let (reason, carried) = Self.timed("history: six-hourly read …\(busiest.suffix(4))") {
            ArenaHistoryBuilder.rebuild(built, container: container, account: busiest, now: now.addingTimeInterval(60))
        }
        print("PROBE six-hourly read verdict: \(reason?.rawValue ?? "reused"), generation kept: \(carried.generation == built.generation)")
        #expect(reason == nil)
    }
}
