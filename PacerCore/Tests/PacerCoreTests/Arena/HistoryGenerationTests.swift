import Foundation
import Testing
import SwiftData
@testable import PacerCore

/// The six-hourly read of an account's history keeps its generation, and with
/// it every model trained and backtest made on it, only when nothing that
/// work was made from changed; anything else, and a day, starts a new one
/// (`ArenaHistoryCache`, `ArenaRebuildReason`).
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

    static func cache(_ container: ModelContainer, inputs: Inputs = Inputs()) -> ArenaHistoryCache {
        ArenaHistoryCache(container: container, pricing: PricingTable.Snapshot(pricingByModel: [:]),
                          inputs: { _ in inputs.current })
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
                                                  now: later.builtThrough, pricing: PricingTable.Snapshot(pricingByModel: [:]))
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

    @Test func anotherTimeZoneIsANewGeneration() throws {
        let container = try Fx.seeded()
        let first = ArenaHistoryBuilder.build(container: container, account: Self.account, now: Self.now,
                                              pricing: PricingTable.Snapshot(pricingByModel: [:]))
        let moved = ArenaHistoryBuilder.Built(
            store: ArenaHistoryStore(meters: first.store.meters, spend: first.store.spend,
                                     tzOffsetMin: (first.store.tzOffsetMin ?? 0) + 60, dataStart: first.store.dataStart),
            builtThrough: first.builtThrough, generation: first.generation, ledger: first.ledger)
        let limits = ArenaHistoryBuilder.readLimits(container: container, account: Self.account,
                                                    since: ArenaTime.date(first.store.dataStart))
        #expect(ArenaHistoryBuilder.difference(first, limits: limits, turns: [], account: Self.account,
                                               now: Self.now) == nil)
        #expect(ArenaHistoryBuilder.difference(moved, limits: limits, turns: [], account: Self.account,
                                               now: Self.now) == .timezone)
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
