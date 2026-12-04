import Foundation
import Testing
import SwiftData
@testable import PacerCore

/// The six-hourly read of an account's history keeps its generation, and with
/// it every model trained and backtest made on it, only when nothing that
/// work was made from changed; anything else, and a day, starts a new one
/// (`ArenaHistoryCache`, `ArenaRebuildReason`). All of it is history reuse,
/// switched on here (`ArenaHistoryReuse`); `HistoryReuseSwitchTests` covers
/// the switch and what the cache does with it off.
@Suite("Arena history: generations", .serialized)
struct HistoryGenerationTests {
    typealias Fx = RuntimeEngineTests
    static let account = Fx.account
    static let now = Fx.now
    static let sixHours: TimeInterval = ArenaHistoryCache.fullRebuildInterval

    /// Inputs a test moves.
    final class Inputs: @unchecked Sendable {
        let lock = NSLock()
        var value = ArenaRebuildInputs(version: "v", params: "p", catalog: "c", plan: "max", models: "a,b")
        func set(_ change: (inout ArenaRebuildInputs) -> Void) { lock.withLock { change(&value) } }
        var current: ArenaRebuildInputs { lock.withLock { value } }
    }

    /// The device's UTC offset, which a test moves.
    final class Offset: @unchecked Sendable {
        let lock = NSLock()
        var minutes = -240
        func set(_ m: Int) { lock.withLock { minutes = m } }
        var current: Int { lock.withLock { minutes } }
    }

    static func cache(_ container: ModelContainer, inputs: Inputs = Inputs(), offset: Offset = Offset(),
                      reuse: @escaping @Sendable () -> Bool = { true }) -> ArenaHistoryCache {
        ArenaHistoryCache(container: container, pricing: PricingTable.Snapshot(pricingByModel: [:]),
                          inputs: { _ in inputs.current }, tzOffsetMin: { _ in offset.current },
                          historyReuse: reuse)
    }

    /// Five-hour polls of the live cycle, every ten minutes over `from...to`.
    static func poll(_ container: ModelContainer, from: Date, to: Date, pct: Double = 12) throws {
        let ctx = ModelContext(container)
        var t = from
        while t <= to {
            ctx.insert(RateLimitSample(sampledAt: t, window: "five_hour", usedPercentage: pct,
                                       resetsAt: now.addingTimeInterval(3 * 3600), source: "oauth",
                                       accountId: account))
            t = t.addingTimeInterval(600)
        }
        try ctx.save()
    }

    static func turn(_ container: ModelContainer, at: Date, cost: Double = 0.5) throws {
        let ctx = ModelContext(container)
        let s = TokenSample(sampledAt: at, date: TokenSample.formatDate(at), model: "claude-opus-5",
                            inputTokens: 100, outputTokens: 100, cacheReadTokens: 0, cacheCreation5mTokens: 0,
                            cacheCreation1hTokens: 0, sourceCostUSD: cost, dedupKey: UUID().uuidString)
        s.accountId = account
        ctx.insert(s)
        try ctx.save()
    }

    /// Trains (counts) a state in the generation's memo, as the learned
    /// meter models do, unless the generation already holds it.
    final class Trainer: @unchecked Sendable {
        let lock = NSLock()
        var trainings = 0
        func state(_ store: ArenaHistoryStore) throws {
            _ = try KitMLStateCache.of(store, capacity: 8).value("ml-gbm-quantile|five_hour", bucket: 0) {
                lock.withLock { trainings += 1 }
                return "state"
            }
        }
    }

    @Test func aReadWithNothingLateKeepsTheGenerationAndItsTraining() async throws {
        let container = try Fx.seeded()
        try Self.turn(container, at: Self.now.addingTimeInterval(-3600))
        let cache = Self.cache(container)
        let trainer = Trainer()
        let first = await cache.built(account: Self.account, now: Self.now)
        try trainer.state(first.store)
        // New polls and a new turn, all after the build: what an extension reads.
        try Self.poll(container, from: Self.now.addingTimeInterval(600), to: Self.now.addingTimeInterval(Self.sixHours))
        try Self.turn(container, at: Self.now.addingTimeInterval(3600))
        let later = await cache.built(account: Self.account, now: Self.now.addingTimeInterval(Self.sixHours + 60))
        #expect(cache.decisions.reused == 1)
        #expect(later.generation == first.generation)
        #expect(later.store.generationMemo === first.store.generationMemo)
        #expect(later.builtThrough > first.builtThrough)
        try trainer.state(later.store)
        #expect(trainer.trainings == 1)
        // What the generation carries on with is what an extension would hold.
        let extended = ArenaHistoryBuilder.extend(first, container: container, account: Self.account,
                                                  now: later.builtThrough, pricing: PricingTable.Snapshot(pricingByModel: [:]),
                                                  reuse: true)
        #expect(later.store.meters == extended.store.meters)
        #expect(later.spend == extended.spend)
    }

    @Test func aLateReadingStartsANewGenerationAndRetrains() async throws {
        let container = try Fx.seeded()
        let cache = Self.cache(container)
        let trainer = Trainer()
        let first = await cache.built(account: Self.account, now: Self.now)
        try trainer.state(first.store)
        // A poll stamped an hour before the build, written after it.
        let ctx = ModelContext(container)
        ctx.insert(RateLimitSample(sampledAt: Self.now.addingTimeInterval(-3600 + 7), window: "five_hour",
                                   usedPercentage: 9, resetsAt: Self.now.addingTimeInterval(3 * 3600),
                                   source: "oauth", accountId: Self.account))
        try ctx.save()
        let later = await cache.built(account: Self.account, now: Self.now.addingTimeInterval(Self.sixHours + 60))
        #expect(cache.decisions.count(.lateData) == 1)
        #expect(later.generation != first.generation)
        try trainer.state(later.store)
        #expect(trainer.trainings == 2)
    }

    @Test func aLateTurnStartsANewGeneration() async throws {
        let container = try Fx.seeded()
        try Self.turn(container, at: Self.now.addingTimeInterval(-7200))
        let cache = Self.cache(container)
        let first = await cache.built(account: Self.account, now: Self.now)
        try Self.turn(container, at: Self.now.addingTimeInterval(-5400))     // a closed bucket
        let later = await cache.built(account: Self.account, now: Self.now.addingTimeInterval(Self.sixHours + 60))
        #expect(cache.decisions.count(.lateData) == 1)
        #expect(later.generation != first.generation)
    }

    /// The same turns at another price: what the history's spend is made of
    /// changed though no turn did.
    @Test func repricedTurnsAreACatalogChange() throws {
        let container = try Fx.seeded()
        let at = Self.now.addingTimeInterval(-7200)
        try Self.turn(container, at: at, cost: 0.5)
        let pricing = PricingTable.Snapshot(pricingByModel: [:])
        let first = ArenaHistoryBuilder.build(container: container, account: Self.account, now: Self.now,
                                              mode: .auto, pricing: pricing)
        let same = ArenaHistoryBuilder.rebuild(first, container: container, account: Self.account,
                                               now: Self.now.addingTimeInterval(60), mode: .auto, pricing: pricing)
        #expect(same.reason == nil)
        let ctx = ModelContext(container)
        for s in try ctx.fetch(FetchDescriptor<TokenSample>()) { s.sourceCostUSD = 0.7 }
        try ctx.save()
        let repriced = ArenaHistoryBuilder.rebuild(first, container: container, account: Self.account,
                                                   now: Self.now.addingTimeInterval(60), mode: .auto, pricing: pricing)
        #expect(repriced.reason == .catalog)
    }

    /// A per-model cap that was not there, reported before the build's end.
    @Test func aNewWindowStartsANewGeneration() async throws {
        let container = try Fx.seeded()
        let cache = Self.cache(container)
        let first = await cache.built(account: Self.account, now: Self.now)
        let ctx = ModelContext(container)
        ctx.insert(UsageLimitSample(sampledAt: Self.now.addingTimeInterval(-3600), identity: "weekly_scoped|Fable|",
                                    kind: "weekly_scoped", group: "weekly", label: "Fable", percent: 5,
                                    resetsAt: Self.now.addingTimeInterval(86400), severity: "normal", isActive: true,
                                    modelDisplayName: "Fable", source: "oauth", accountId: Self.account))
        try ctx.save()
        let later = await cache.built(account: Self.account, now: Self.now.addingTimeInterval(Self.sixHours + 60))
        #expect(cache.decisions.count(.windows) == 1)
        #expect(later.generation != first.generation)
    }

    /// An extension keeps the offset its generation began with, whatever the
    /// device says by then, so the generation's work and its store agree; a
    /// read under another offset is a new generation.
    @Test func anotherTimeZoneIsANewGeneration() throws {
        let container = try Fx.seeded()
        let pricing = PricingTable.Snapshot(pricingByModel: [:])
        // UTC+5:45, which no machine running this is likely to be in, so the
        // extension below cannot take the device's by accident.
        let first = ArenaHistoryBuilder.build(container: container, account: Self.account, now: Self.now,
                                              pricing: pricing, tzOffsetMin: 345)
        try Self.poll(container, from: Self.now.addingTimeInterval(60), to: Self.now.addingTimeInterval(60))
        let next = ArenaHistoryBuilder.extend(first, container: container, account: Self.account,
                                              now: Self.now.addingTimeInterval(300), pricing: pricing, reuse: true)
        #expect(next.generation == first.generation)
        #expect(next.tzOffsetMin == 345 && next.store.tzOffsetMin == 345)
        let limits = ArenaHistoryBuilder.readLimits(container: container, account: Self.account,
                                                    since: ArenaTime.date(first.store.dataStart))
        #expect(ArenaHistoryBuilder.difference(next, limits: limits, turns: [], account: Self.account,
                                               tzOffsetMin: 345) == nil)
        #expect(ArenaHistoryBuilder.difference(next, limits: limits, turns: [], account: Self.account,
                                               tzOffsetMin: 285) == .timezone)
    }

    /// The device moves from UTC−4 to UTC−5 (the end of daylight saving) five
    /// minutes after a build. The live lane's next use is an extension, not
    /// the six-hourly read: it starts a new generation there and then, under
    /// the new offset, and the old generation's training is not used again.
    /// Before, every extension stamped the new offset on the store, so by the
    /// six-hourly read the store agreed with the clock and the generation
    /// made under −4 was kept for up to a day.
    @Test func aMovedOffsetStartsANewGenerationAtTheNextUse() async throws {
        let container = try Fx.seeded()
        let offset = Offset()
        let cache = Self.cache(container, offset: offset)
        let trainer = Trainer()
        let first = await cache.built(account: Self.account, now: Self.now)
        #expect(first.tzOffsetMin == -240 && first.store.tzOffsetMin == -240)
        try trainer.state(first.store)

        offset.set(-300)
        try Self.poll(container, from: Self.now.addingTimeInterval(60), to: Self.now.addingTimeInterval(60))
        let moved = await cache.built(account: Self.account, now: Self.now.addingTimeInterval(300))
        #expect(cache.decisions.count(.timezone) == 1)
        #expect(moved.generation != first.generation)
        #expect(moved.tzOffsetMin == -300 && moved.store.tzOffsetMin == -300)
        #expect(moved.store.generationMemo !== first.store.generationMemo)
        try trainer.state(moved.store)
        #expect(trainer.trainings == 2)

        // Six hours after the first build: the new generation, extended; the
        // move is not counted again and nothing was reused across it.
        let read = await cache.built(account: Self.account, now: Self.now.addingTimeInterval(Self.sixHours + 60))
        #expect(cache.decisions.count(.timezone) == 1)
        #expect(cache.decisions.reused == 0)
        #expect(read.generation == moved.generation && read.generation != first.generation)
        #expect(read.store.tzOffsetMin == -300)
        // And its own six-hourly read keeps it: the offset has not moved since.
        let own = await cache.built(account: Self.account,
                                    now: Self.now.addingTimeInterval(300 + Self.sixHours + 60))
        #expect(cache.decisions.reused == 1)
        #expect(cache.decisions.count(.timezone) == 1)
        #expect(own.generation == moved.generation)
        try trainer.state(own.store)
        #expect(trainer.trainings == 2)
    }

    /// The live lane extends every refit, for a day per generation. However
    /// the extensions fall, the meters are what one build of the same rows
    /// thins them to: no row kept only because an extension ended on it, and
    /// the hourly keepalive counted from the rows the rule kept.
    @Test func extensionsThinAsOneBuildOfTheSameRows() throws {
        let container = try Fx.seeded()
        let pricing = PricingTable.Snapshot(pricingByModel: [:])
        var built = ArenaHistoryBuilder.build(container: container, account: Self.account, now: Self.now,
                                              pricing: pricing, tzOffsetMin: -240)
        // Six hours of flat polls every ten minutes, extended every five.
        var t = Self.now
        for step in 1...72 {
            t = Self.now.addingTimeInterval(Double(step) * 300)
            if step % 2 == 0 { try Self.poll(container, from: t.addingTimeInterval(-60), to: t.addingTimeInterval(-60)) }
            built = ArenaHistoryBuilder.extend(built, container: container, account: Self.account, now: t,
                                               pricing: pricing, reuse: true)
        }
        let fresh = ArenaHistoryBuilder.build(container: container, account: Self.account, now: t,
                                              pricing: pricing, tzOffsetMin: -240)
        #expect(built.store.dataStart <= fresh.store.dataStart)
        #expect(built.store.meters == fresh.store.meters)
        #expect(built.thinEnds == fresh.thinEnds)
        // Flat for six hours: the first poll (a change), five keepalives and
        // the last, not one row per extension.
        let five = try #require(built.store.meters[ArenaMeterID(account: Self.account, windowKind: "five_hour")])
        #expect(five.filter { $0.tEvent > ArenaTime.millis(Self.now) }.count == 7)
    }

    /// Each input besides the rows starts a new generation when it moves.
    @Test(arguments: [ArenaRebuildReason.version, .params, .catalog, .plan, .models])
    func everyInputStartsANewGeneration(_ reason: ArenaRebuildReason) async throws {
        let container = try Fx.seeded()
        let inputs = Inputs()
        let cache = Self.cache(container, inputs: inputs)
        let first = await cache.built(account: Self.account, now: Self.now)
        inputs.set {
            switch reason {
            case .version: $0.version += "+1"
            case .params: $0.params += "+1"
            case .catalog: $0.catalog += "+1"
            case .plan: $0.plan = "pro"
            case .models: $0.models = "a"
            default: break
            }
        }
        let later = await cache.built(account: Self.account, now: Self.now.addingTimeInterval(Self.sixHours + 60))
        #expect(cache.decisions.count(reason) == 1)
        #expect(cache.decisions.reused == 0)
        #expect(later.generation != first.generation)
    }

    /// However unchanged, a generation lives a day.
    @Test func aDayOldGenerationIsRetrained() async throws {
        let container = try Fx.seeded()
        let cache = Self.cache(container)
        let first = await cache.built(account: Self.account, now: Self.now)
        var last = first
        for step in 1...3 {
            last = await cache.built(account: Self.account, now: Self.now.addingTimeInterval(Double(step) * Self.sixHours + 60))
            #expect(last.generation == first.generation)
        }
        #expect(cache.decisions.reused == 3)
        let day = await cache.built(account: Self.account,
                                    now: Self.now.addingTimeInterval(ArenaHistoryCache.generationCeiling + 120))
        #expect(cache.decisions.count(.ceiling) == 1)
        #expect(day.generation != first.generation)
    }
}
