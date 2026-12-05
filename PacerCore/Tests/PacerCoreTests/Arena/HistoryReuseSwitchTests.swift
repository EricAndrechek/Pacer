import Foundation
import Testing
import SwiftData
@testable import PacerCore

/// History reuse ships switched off (`ArenaHistoryReuse`, owner 2026-12-04):
/// its effect on forecast accuracy is measured against a fleet running
/// without it. Off, the history must be built exactly as before reuse (#536):
/// every six-hourly read a new generation, extensions thinned on from their
/// last row and stamped with the device's UTC offset. On, it is what
/// `HistoryGenerationTests` covers.
@Suite("Arena history: the reuse switch", .serialized)
struct HistoryReuseSwitchTests {
    typealias Fx = RuntimeEngineTests
    typealias G = HistoryGenerationTests
    static let account = Fx.account
    static let now = Fx.now
    static let sixHours: TimeInterval = ArenaHistoryCache.fullRebuildInterval
    static let pricing = PricingTable.Snapshot(pricingByModel: [:])

    /// The switch, which a test turns, counting how often the cache asks.
    final class Switch: @unchecked Sendable {
        let lock = NSLock()
        var on: Bool
        var reads = 0
        init(_ on: Bool) { self.on = on }
        func set(_ value: Bool) { lock.withLock { on = value } }
        func read() -> Bool { lock.withLock { reads += 1; return on } }
        var count: Int { lock.withLock { reads } }
    }

    // MARK: The switch

    /// Ships off until the band-coverage baseline is in. The release that
    /// turns reuse on changes `releaseDefault` and this line with it.
    @Test func itShipsOffAndTheDefaultsKeyTurnsItOn() {
        #expect(ArenaHistoryReuse.releaseDefault == false)
        // The key `defaults write com.ericandrechek.pacer arena.historyReuse
        // -bool YES` writes, as docs/perf-tuning.md gives it.
        #expect(ArenaHistoryReuse.defaultsKey == "arena.historyReuse")
        withTestDefaults { d in
            #expect(ArenaHistoryReuse.isEnabled(in: d) == ArenaHistoryReuse.releaseDefault)
            d.set(true, forKey: ArenaHistoryReuse.defaultsKey)
            #expect(ArenaHistoryReuse.isEnabled(in: d))
            // Set off, it stays off whatever the release default says.
            d.set(false, forKey: ArenaHistoryReuse.defaultsKey)
            #expect(!ArenaHistoryReuse.isEnabled(in: d))
            d.removeObject(forKey: ArenaHistoryReuse.defaultsKey)
            #expect(ArenaHistoryReuse.isEnabled(in: d) == ArenaHistoryReuse.releaseDefault)
        }
        // The app's own defaults, never the App Group store, whose observers
        // read on every write (AGENTS.md).
        #expect(PacerPreferences.privateStore !== PacerPreferences.store)
    }

    /// A cache made without saying runs the release default, read from the
    /// app's own defaults (none set in a test process): off.
    @Test func aCacheRunsTheReleaseDefault() async throws {
        let container = try Fx.seeded()
        let cache = ArenaHistoryCache(container: container, pricing: Self.pricing)
        let first = await cache.built(account: Self.account, now: Self.now)
        let later = await cache.built(account: Self.account, now: Self.now.addingTimeInterval(Self.sixHours + 60))
        if ArenaHistoryReuse.releaseDefault {
            #expect(cache.decisions.reused == 1)
        } else {
            #expect(cache.decisions.count(.disabled) == 1)
            #expect(later.generation != first.generation)
        }
    }

    // MARK: Generations

    /// Nothing late, nothing moved: on, the read keeps the generation and its
    /// training; off, it starts a new one, as every read did before reuse,
    /// holding what a fresh build at the read holds.
    @Test(arguments: [false, true])
    func aReadWithNothingChanged(reuse: Bool) async throws {
        let container = try Fx.seeded()
        try G.turn(container, at: Self.now.addingTimeInterval(-3600))
        let cache = G.cache(container, reuse: { reuse })
        let trainer = G.Trainer()
        let first = await cache.built(account: Self.account, now: Self.now)
        try trainer.state(first.store)
        try G.poll(container, from: Self.now.addingTimeInterval(600), to: Self.now.addingTimeInterval(Self.sixHours))
        try G.turn(container, at: Self.now.addingTimeInterval(3600))
        let readAt = Self.now.addingTimeInterval(Self.sixHours + 60)
        let later = await cache.built(account: Self.account, now: readAt)
        try trainer.state(later.store)
        if reuse {
            #expect(cache.decisions.reused == 1)
            #expect(later.generation == first.generation)
            #expect(trainer.trainings == 1)
            return
        }
        #expect(cache.decisions.count(.disabled) == 1)
        #expect(cache.decisions.reused == 0)
        #expect(later.generation != first.generation)
        #expect(later.store.generationMemo !== first.store.generationMemo)
        #expect(trainer.trainings == 2)
        let fresh = ArenaHistoryBuilder.build(container: container, account: Self.account, now: readAt,
                                              pricing: Self.pricing, tzOffsetMin: -240)
        #expect(later.store.dataStart == fresh.store.dataStart)
        #expect(later.store.meters == fresh.store.meters)
        #expect(later.spend == fresh.spend)
        // And the next read, six hours on, is another.
        let third = await cache.built(account: Self.account, now: readAt.addingTimeInterval(Self.sixHours + 60))
        #expect(cache.decisions.count(.disabled) == 2)
        #expect(third.generation != later.generation)
    }

    /// Off, a move of the UTC offset waits for the six-hourly read, as before
    /// reuse: the generation goes on, the extension stamps the device's new
    /// offset on the store, and the read counts `disabled`, not `timezone`.
    @Test func offAMovedOffsetWaitsForTheRead() async throws {
        let container = try Fx.seeded()
        let offset = G.Offset()
        let cache = G.cache(container, offset: offset, reuse: { false })
        let first = await cache.built(account: Self.account, now: Self.now)
        #expect(first.tzOffsetMin == -240 && first.store.tzOffsetMin == -240)
        offset.set(-300)
        try G.poll(container, from: Self.now.addingTimeInterval(60), to: Self.now.addingTimeInterval(60))
        let moved = await cache.built(account: Self.account, now: Self.now.addingTimeInterval(300))
        #expect(cache.decisions.count(.timezone) == 0)
        #expect(moved.generation == first.generation)
        #expect(moved.store.generationMemo === first.store.generationMemo)
        #expect(moved.tzOffsetMin == -300 && moved.store.tzOffsetMin == -300)
        let read = await cache.built(account: Self.account, now: Self.now.addingTimeInterval(Self.sixHours + 60))
        #expect(cache.decisions.count(.disabled) == 1)
        #expect(cache.decisions.count(.timezone) == 0)
        #expect(read.generation != first.generation)
        #expect(read.store.tzOffsetMin == -300)
    }

    /// The live lane's extensions through the cache, flat polls every ten
    /// minutes and a refit every five: on, the rows one build of them keeps;
    /// off, every poll, since each extension ended on one and kept it, as
    /// before reuse.
    @Test(arguments: [false, true])
    func extensionsThroughTheCache(reuse: Bool) async throws {
        let container = try Fx.seeded()
        let cache = G.cache(container, reuse: { reuse })
        var built = await cache.built(account: Self.account, now: Self.now)
        let first = built.generation
        var polls = 0
        var t = Self.now
        // Short of the six-hourly read.
        for step in 1...71 {
            t = Self.now.addingTimeInterval(Double(step) * 300)
            if step % 2 == 0 {
                try G.poll(container, from: t.addingTimeInterval(-60), to: t.addingTimeInterval(-60))
                polls += 1
            }
            built = await cache.built(account: Self.account, now: t)
        }
        #expect(built.generation == first)
        #expect(cache.decisions.reused + cache.decisions.count(.disabled) == 0)
        let five = try #require(built.store.meters[ArenaMeterID(account: Self.account, windowKind: "five_hour")])
        let after = five.filter { $0.tEvent > ArenaTime.millis(Self.now) }
        if reuse {
            let fresh = ArenaHistoryBuilder.build(container: container, account: Self.account, now: t,
                                                  pricing: Self.pricing, tzOffsetMin: -240)
            #expect(built.store.meters == fresh.store.meters)
            // The first poll (a change), five hourly keepalives, the last.
            #expect(after.count == 7)
        } else {
            #expect(after.count == polls)
        }
    }

    /// Asked at each full read and never per refit: a switch turned mid
    /// generation changes nothing until the next six-hourly read, which
    /// cannot keep a generation extended without reuse; the read after that
    /// can.
    @Test func theSwitchIsReadOncePerSixHourlyRead() async throws {
        let container = try Fx.seeded()
        let sw = Switch(false)
        let cache = G.cache(container, reuse: { sw.read() })
        _ = await cache.built(account: Self.account, now: Self.now)
        #expect(sw.count == 1)
        for i in 1...10 {
            try G.poll(container, from: Self.now.addingTimeInterval(Double(i) * 120 - 30),
                       to: Self.now.addingTimeInterval(Double(i) * 120 - 30))
            _ = await cache.built(account: Self.account, now: Self.now.addingTimeInterval(Double(i) * 120))
        }
        #expect(sw.count == 1)
        sw.set(true)
        _ = await cache.built(account: Self.account, now: Self.now.addingTimeInterval(1500))
        #expect(sw.count == 1)

        let on = await cache.built(account: Self.account, now: Self.now.addingTimeInterval(Self.sixHours + 60))
        #expect(sw.count == 2)
        #expect(cache.decisions.count(.disabled) == 1)
        let kept = await cache.built(account: Self.account,
                                     now: Self.now.addingTimeInterval(2 * Self.sixHours + 120))
        #expect(sw.count == 3)
        #expect(cache.decisions.reused == 1)
        #expect(kept.generation == on.generation)

        sw.set(false)
        let off = await cache.built(account: Self.account,
                                    now: Self.now.addingTimeInterval(3 * Self.sixHours + 180))
        #expect(sw.count == 4)
        #expect(cache.decisions.count(.disabled) == 2)
        #expect(off.generation != kept.generation)

        // The scorer's full read hands the cache a build: also a full read.
        let built = ArenaHistoryBuilder.build(container: container, account: Self.account,
                                              now: Self.now.addingTimeInterval(3 * Self.sixHours + 240),
                                              pricing: Self.pricing, tzOffsetMin: -240)
        await cache.install(built, account: Self.account)
        #expect(sw.count == 5)
    }

    // MARK: Thinning

    /// Rows, one a minute: flat stretches (hourly keepalives), an idle spell
    /// and a new cycle.
    static func rows() -> [EngineFeatures.RateRow] {
        (0..<400).map { m in
            let at = now.addingTimeInterval(Double(m) * 60)
            switch m {
            case 120..<130:
                return .init(window: "five_hour", at: at, usedPercentage: 12, resetsAt: nil)
            case 300...:
                return .init(window: "five_hour", at: at, usedPercentage: 30, resetsAt: now.addingTimeInterval(10 * 3600))
            default:
                return .init(window: "five_hour", at: at, usedPercentage: Double(m / 90),
                             resetsAt: now.addingTimeInterval(5 * 3600))
            }
        }
    }

    static let meter = ArenaMeterID(account: account, windowKind: "five_hour")

    static func readings(_ rows: ArraySlice<EngineFeatures.RateRow>) -> [ArenaReading] {
        ArenaHistoryBuilder.rawMeters(account: account, rows: .init(rate: Array(rows), scoped: []))[meter] ?? []
    }

    /// However the rows are split into extensions: on, the meter is one
    /// thinning of them all; off, it is what the extensions before reuse
    /// kept (`PreReuse`, that release's code). The two differ, and only the
    /// offset moves with the device off.
    @Test func extensionsThinAsTheirSwitchSays() {
        let rows = Self.rows()
        let whole = ArenaHistoryBuilder.thin(Self.readings(rows[...]))
        let since = Self.now.addingTimeInterval(-Double(ArenaHistoryBuilder.depthDays) * 86400)
        let splits: [[Int]] = [[], [1], [2], [5], [60, 61, 62], [100, 125, 190, 260, 399],
                               Array(stride(from: 3, to: 400, by: 7)), Array(1..<400)]
        for split in splits {
            let cuts = split + [rows.count]
            let head = rows[0..<cuts[0]]
            let first = ArenaHistoryBuilder.make(account: Self.account,
                                                 now: head.last?.at ?? Self.now.addingTimeInterval(-60),
                                                 since: since, limits: .init(rate: Array(head), scoped: []),
                                                 turns: [], tzOffsetMin: 345)
            var on = first, off = first
            var reference = PreReuse.thin(Self.readings(head))
            for (from, to) in zip(cuts, cuts.dropFirst()) {
                let chunk = rows[from..<to]
                let fresh = ArenaHistoryBuilder.LimitRows(rate: Array(chunk), scoped: [])
                on = ArenaHistoryBuilder.extended(on, account: Self.account, now: chunk.last!.at, fresh: fresh,
                                                  reread: [], reuse: true, tzOffsetMin: -300)
                off = ArenaHistoryBuilder.extended(off, account: Self.account, now: chunk.last!.at, fresh: fresh,
                                                   reread: [], reuse: false, tzOffsetMin: -300)
                reference = PreReuse.extend(reference, Self.readings(chunk))
            }
            #expect(on.store.meters[Self.meter] == whole, "split \(split.prefix(6))")
            #expect(off.store.meters[Self.meter] == reference, "split \(split.prefix(6))")
            // An extension never starts a generation, either way.
            #expect(on.generation == first.generation && off.generation == first.generation)
            #expect(off.store.generationMemo === first.store.generationMemo)
            if !split.isEmpty {
                #expect(on.tzOffsetMin == 345 && on.store.tzOffsetMin == 345)
                #expect(off.tzOffsetMin == -300 && off.store.tzOffsetMin == -300)
            }
        }
        // An extension per row: before reuse, every row stayed.
        var off = ArenaHistoryBuilder.make(account: Self.account, now: rows[0].at, since: since,
                                           limits: .init(rate: [rows[0]], scoped: []), turns: [])
        for r in rows.dropFirst() {
            off = ArenaHistoryBuilder.extended(off, account: Self.account, now: r.at,
                                               fresh: .init(rate: [r], scoped: []), reread: [], reuse: false)
        }
        #expect(off.store.meters[Self.meter]?.count == rows.count)
        #expect(whole.count < rows.count)
    }

    /// `thin` and an extension's thinning as they were before history reuse
    /// (#536), copied from that release: carried on from the last row kept,
    /// which is always the last row, with the keepalive counted from it.
    enum PreReuse {
        static func thinTail(_ rows: ArraySlice<ArenaReading>, previous: ArenaReading,
                             into out: inout [ArenaReading]) {
            var prev = previous
            var lastKept = previous.tEvent
            let lastIndex = rows.indices.last
            for i in rows.indices {
                let r = rows[i]
                let changed = (r.utilPct ?? -1) != (prev.utilPct ?? -1)
                    || r.active != prev.active
                    || abs((r.resetsAt ?? -1) - (prev.resetsAt ?? -1)) >= ArenaHistoryBuilder.cycleChangeMillis
                    || r.tEvent - lastKept >= ArenaHistoryBuilder.keepaliveMillis
                if changed || i == lastIndex {
                    out.append(r)
                    lastKept = r.tEvent
                }
                prev = r
            }
        }

        static func thin(_ rows: [ArenaReading]) -> [ArenaReading] {
            guard rows.count > 2 else { return rows }
            var out = [rows[0]]
            thinTail(rows.dropFirst(), previous: rows[0], into: &out)
            return out
        }

        static func extend(_ kept: [ArenaReading], _ newer: [ArenaReading]) -> [ArenaReading] {
            guard !newer.isEmpty else { return kept }
            var out = kept
            if let prev = out.last {
                thinTail(newer[...], previous: prev, into: &out)
            } else {
                out = thin(newer)
            }
            return out
        }
    }
}
