import Foundation
import SwiftData
import Testing
@testable import PacerCore

/// A login with no fit of its own takes the rate of the logins on its plan
/// tier (#613): `LiveMeterTierRates` and where `LiveMeterSource` reads it.
@Suite("Live meter: tier rates")
struct LiveMeterTierRatesTests {

    typealias T = LiveMeterTests
    static let t0 = T.t0
    static let today = TokenSample.formatDate(t0)
    static let five = RateLimitWindowName.fiveHour
    static let week = RateLimitWindowName.sevenDay
    static let opus = "claude-opus-5-5"
    static let sonnet = "claude-sonnet-5-5"
    static let tier = "tier_a"

    static func rates(_ pooled: Double, models: [String: Double] = [:], day: String = today,
                      r2: Double = 0.9, rise: Double = 100) -> LiveMeterRates {
        LiveMeterRates(modelRates: models, pooledRate: pooled, fittedDay: day, r2: r2, totalRise: rise)
    }

    // MARK: - Combining

    @Test func theMedianOfAgreeingSiblingsWithPerModelRatesOnlyWhereTheyAgree() throws {
        let t = try #require(LiveMeterTierRates.combine([
            Self.rates(0.034, models: [Self.opus: 0.031, Self.sonnet: 0.10], day: "2026-10-20"),
            Self.rates(0.036, models: [Self.opus: 0.034, Self.sonnet: 0.02], day: "2026-10-22"),
            Self.rates(0.035, models: [Self.opus: 0.033], day: "2026-10-21"),
        ]))
        #expect(t.pooledRate == 0.035)
        #expect(t.modelRates[Self.opus] == 0.033)
        // Sonnet's two rates are 5× apart: it goes at the pooled rate.
        #expect(t.modelRates[Self.sonnet] == nil)
        #expect(t.rate(for: Self.sonnet).rate == 0.035)
        #expect(t.siblings == 3)
        #expect(t.isTierRate)
        #expect(t.fittedDay == "tier:2026-10-22")
        #expect(t.isStrong)
    }

    @Test func fewerThanTwoStrongSiblingsOrDisagreeingOnesGiveNoTierRate() {
        // One sibling cannot show the tier settles the rate.
        #expect(LiveMeterTierRates.combine([Self.rates(0.035)]) == nil)
        // A weak sibling does not count.
        #expect(LiveMeterTierRates.combine([Self.rates(0.035), Self.rates(0.034, rise: 10)]) == nil)
        #expect(LiveMeterTierRates.combine([Self.rates(0.035), Self.rates(0.034, r2: 0.3)]) == nil)
        // Nor a sibling that is new itself: its early fit, or a daily one on
        // fewer than 24 active hours.
        let early = LiveMeterRates(modelRates: [:], pooledRate: 0.034, r2: 0.9, totalRise: 100,
                                   activeHours: 40, isEarly: true)
        let young = LiveMeterRates(modelRates: [:], pooledRate: 0.034, r2: 0.9, totalRise: 100, activeHours: 23)
        #expect(LiveMeterTierRates.combine([Self.rates(0.035), early]) == nil)
        #expect(LiveMeterTierRates.combine([Self.rates(0.035), young]) == nil)
        let mature = LiveMeterRates(modelRates: [:], pooledRate: 0.034, r2: 0.9, totalRise: 100, activeHours: 24)
        #expect(LiveMeterTierRates.combine([Self.rates(0.035), mature])?.siblings == 2)
        // 1.8× apart: not one conversion.
        #expect(LiveMeterTierRates.combine([Self.rates(0.034), Self.rates(0.062)]) == nil)
        // Within the spread: two are enough.
        #expect(LiveMeterTierRates.combine([Self.rates(0.034), Self.rates(0.036)])?.pooledRate == 0.035)
    }

    @Test func onlyAYoungWindowWithNoFitOrOneShortOfRiseLeavesRoomForATierRate() {
        let short = Self.rates(0.05, rise: 12)
        // A young window: no fit, or one weak for want of rise.
        #expect(LiveMeterTierRates.ownFitDefers(nil, young: { true }))
        #expect(LiveMeterTierRates.ownFitDefers(short, young: { true }))
        // The same on a window older than the span: established, not new.
        #expect(!LiveMeterTierRates.ownFitDefers(nil, young: { false }))
        #expect(!LiveMeterTierRates.ownFitDefers(short, young: { false }))
        // Strong and earned: its own, and the window's age is not asked.
        #expect(!LiveMeterTierRates.ownFitDefers(Self.rates(0.05), young: {
            Issue.record("asked for a strong fit"); return true
        }))
        // Weak with plenty of rise: its own data says the meter does not
        // follow its spend, and nobody else's rate overrides that.
        #expect(!LiveMeterTierRates.ownFitDefers(Self.rates(0.05, r2: 0.2, rise: 80), young: { true }))
    }

    @Test func aValueSaysWhatItsRatesRestOn() throws {
        let rates = { (active: Int, early: Bool) in
            LiveMeterRates(modelRates: [:], pooledRate: 0.2, r2: 0.9, totalRise: 60,
                           activeHours: active, isEarly: early)
        }
        #expect(rates(24, false).basis == .own)
        #expect(rates(23, false).basis == .young)
        #expect(rates(300, true).basis == .early)
        let tier = try #require(LiveMeterTierRates.combine([Self.rates(0.034), Self.rates(0.036)]))
        #expect(tier.basis == .tier)
        let reading = MeterReading(at: Self.t0, percent: 40, resetsAt: Self.t0.addingTimeInterval(3600))
        let spend = [LiveSpend(at: Self.t0.addingTimeInterval(60), model: Self.opus, costUSD: 10)]
        for (r, basis) in [(rates(30, false), LiveMeterBasis.own), (rates(5, false), .young),
                           (rates(5, true), .early), (tier, .tier)] {
            let v = try #require(LiveMeter.value(reading: reading, duration: 5 * 3600, rates: r, spend: spend,
                                                 now: Self.t0.addingTimeInterval(120)))
            #expect(v.basis == basis)
        }
    }

    // MARK: - The source

    static func account(_ context: ModelContext, _ id: String, tier: String?) {
        context.insert(Account(id: id, organizationId: id, displayName: id, isActive: false,
                               firstSeenAt: t0.addingTimeInterval(-86_400), lastSeenAt: t0,
                               rateLimitTier: tier))
    }

    static func fit(_ context: ModelContext, _ account: String, window: String = week, pooled: Double,
                    opus: Double? = nil, day: String = today, r2: Double = 0.95, rise: Double = 200,
                    activeHours: Int = 80) {
        let base = T.fitResult(account: account, window: window, rates: opus.map { [Self.opus: $0] } ?? [:],
                               pooled: pooled)
        context.insert(SpendMeterFit(result: SpendMeterFitResult(
            accountId: account, window: window, spanStart: base.spanStart, spanEnd: base.spanEnd,
            modelRates: base.modelRates, interceptPerHour: 0, pooledRate: pooled,
            r2: r2, rmse: 1, pooledR2: r2, hours: 300, activeHours: activeHours,
            totalSpendUSD: 5000, totalRise: rise, unfittedSpendUSD: 0,
            interceptShare: 0, noSpendRiseShare: 0, method: SpendMeterFitter.method),
            fittedDay: day, fittedAt: t0))
    }

    static func reading(_ context: ModelContext, _ account: String, window: String = week,
                        _ pct: Double, at: Date) {
        context.insert(RateLimitSample(sampledAt: at, window: window, usedPercentage: pct,
                                       resetsAt: t0.addingTimeInterval(window == week ? 5 * 86_400 : 5 * 3600),
                                       source: RateLimitSource.oauth,
                                       accountId: account))
    }

    /// A new login on `tier_a` (read for the first time an hour ago) beside
    /// three siblings with seven-day fits, one login on another tier, and no
    /// five-hour fit anywhere on the tier.
    static func store() throws -> ModelContainer {
        let container = try T.makeContainer()
        let context = ModelContext(container)
        account(context, "new", tier: tier)
        for window in [week, five] { reading(context, "new", window: window, 5, at: t0.addingTimeInterval(-3600)) }
        for (id, pooled, opus) in [("s1", 0.0336, 0.031), ("s2", 0.0350, 0.034), ("s3", 0.0366, 0.033)] {
            account(context, id, tier: tier)
            fit(context, id, pooled: pooled, opus: opus)
        }
        account(context, "other", tier: "tier_b")
        fit(context, "other", pooled: 0.0621)
        fit(context, "other", window: five, pooled: 0.32)
        try context.save()
        return container
    }

    @Test func aNewLoginTakesItsTiersRateForAWindowItsSiblingsHaveFitted() throws {
        let container = try Self.store()
        let source = LiveMeterSource(context: ModelContext(container), mode: .auto, pricing: T.storedCosts)
        let t = try #require(source.rates(account: "new", window: Self.week, now: Self.t0))
        #expect(t.isTierRate)
        #expect(t.siblings == 3)
        #expect(t.pooledRate == 0.0350)
        #expect(t.modelRates[Self.opus] == 0.033)
        // The other tier's five-hour fit is not this tier's: no five-hour rate.
        #expect(source.rates(account: "new", window: Self.five, now: Self.t0) == nil)
        // A login on a tier with one account has no siblings.
        #expect(source.rates(account: "other", window: Self.week, now: Self.t0)?.isTierRate == false)

        // A value built on it says so.
        let context = ModelContext(container)
        context.insert(RateLimitSample(sampledAt: Self.t0, window: Self.week, usedPercentage: 12,
                                       resetsAt: Self.t0.addingTimeInterval(5 * 86_400),
                                       source: RateLimitSource.oauth, accountId: "new"))
        T.turn(context, account: "new", at: 60, usd: 100)
        try context.save()
        let v = try #require(LiveMeterSource(context: ModelContext(container), mode: .auto, pricing: T.storedCosts)
            .value(account: "new", window: Self.week, now: Self.t0.addingTimeInterval(120)))
        #expect(v.isTierRate)
        #expect(v.fittedDay == "tier:\(Self.today)")
        #expect(abs(v.exactAdded - 3.3) < 1e-9)   // $100 × the tier's Opus rate
    }

    /// No fit is not a new login: an established login whose meter climbs
    /// on usage elsewhere, with too little spend here to fit, stores no row,
    /// and must stay on its readings rather than borrow its tier's rate.
    @Test func anEstablishedWindowWithNoFitTakesNoTierRate() throws {
        let container = try Self.store()
        let context = ModelContext(container)
        Self.account(context, "old", tier: Self.tier)
        Self.reading(context, "old", 10, at: Self.t0.addingTimeInterval(-20 * 86_400))
        Self.reading(context, "old", 30, at: Self.t0.addingTimeInterval(-120))
        try context.save()
        let source = LiveMeterSource(context: ModelContext(container), mode: .auto, pricing: T.storedCosts)
        #expect(source.rates(account: "old", window: Self.week, now: Self.t0) == nil)
        #expect(source.value(account: "old", window: Self.week, now: Self.t0) == nil)
        // The young login beside it does take the tier's rate.
        #expect(source.rates(account: "new", window: Self.week, now: Self.t0)?.isTierRate == true)
        // A window never read is not young either.
        #expect(!source.isYoung(account: "new", window: "weekly_scoped|Fable|", now: Self.t0))
    }

    @Test func siblingsThatAreNewThemselvesAreNotCounted() throws {
        let container = try Self.store()
        let context = ModelContext(container)
        // s1's newest fit is an early one, s2's a young daily one: only s3
        // is mature, and one sibling is not a tier.
        let early = SpendMeterFit(result: T.fitResult(account: "s1", window: Self.week, pooled: 0.035),
                                  fittedDay: "2026-12-31", fittedAt: Self.t0)
        early.method = SpendMeterFitter.earlyMethod
        context.insert(early)
        Self.fit(context, "s2", pooled: 0.035, opus: 0.034, day: "2026-12-31", activeHours: 10)
        try context.save()
        let source = LiveMeterSource(context: ModelContext(container), mode: .auto, pricing: T.storedCosts)
        #expect(source.rates(account: "new", window: Self.week, now: Self.t0) == nil)
    }

    /// The tier map and the siblings' fits are read once per source (one
    /// board build), however many accounts and windows ask.
    @Test func aSourceReadsTheTierMapOnce() throws {
        let container = try Self.store()
        let context = ModelContext(container)
        Self.account(context, "new2", tier: Self.tier)
        Self.reading(context, "new2", 3, at: Self.t0.addingTimeInterval(-600))
        try context.save()
        let source = LiveMeterSource(context: ModelContext(container), mode: .auto, pricing: T.storedCosts)
        #expect(source.rates(account: "new", window: Self.week, now: Self.t0)?.isTierRate == true)
        #expect(source.rates(account: "new2", window: Self.week, now: Self.t0)?.isTierRate == true)
        #expect(source.rates(account: "new", window: Self.week, now: Self.t0)?.isTierRate == true)
        #expect(source.tierReads.accountReads == 1)
        // new's siblings new2, s1, s2, s3; then new2's adds only new.
        #expect(source.tierReads.fitReads == 5)
    }

    @Test func itsOwnStrongFitReplacesTheTierRate() throws {
        let container = try Self.store()
        let context = ModelContext(container)
        Self.fit(context, "new", pooled: 0.04, opus: 0.04)
        try context.save()
        let own = try #require(LiveMeterSource(context: ModelContext(container), mode: .auto, pricing: T.storedCosts)
            .rates(account: "new", window: Self.week, now: Self.t0))
        #expect(!own.isTierRate)
        #expect(own.pooledRate == 0.04)
    }

    @Test func aStrongOwnFitEarnsItsPlaceAt24ActiveHours() throws {
        let rates = { (active: Int) in
            LiveMeterRates(modelRates: [:], pooledRate: 0.04, r2: 0.9, totalRise: 60, activeHours: active)
        }
        #expect(!LiveMeterTierRates.ownFitEarned(rates(23)))
        #expect(LiveMeterTierRates.ownFitDefers(rates(23), young: { false }))
        #expect(LiveMeterTierRates.ownFitEarned(rates(24)))
        #expect(!LiveMeterTierRates.ownFitDefers(rates(24), young: { true }))
        // Strong is still required.
        #expect(!LiveMeterTierRates.ownFitEarned(LiveMeterRates(
            modelRates: [:], pooledRate: 0.04, r2: 0.3, totalRise: 60, activeHours: 200)))
    }

    @Test func aStrongOwnFitOnFewerThan24ActiveHoursGivesWayToTheTierRate() throws {
        let container = try Self.store()
        let context = ModelContext(container)
        // The new login's first daily fit: strong, on 23 active hours.
        Self.fit(context, "new", pooled: 0.04, opus: 0.04, activeHours: 23)
        try context.save()
        let source = LiveMeterSource(context: ModelContext(container), mode: .auto, pricing: T.storedCosts)
        let t = try #require(source.rates(account: "new", window: Self.week, now: Self.t0))
        #expect(t.isTierRate)
        #expect(t.pooledRate == 0.0350)
    }

    @Test func aStrongYoungOwnFitThatDisagreesWithTheTierIsKept() throws {
        let tier = Self.rates(0.035)
        let young = { (pooled: Double) in
            LiveMeterRates(modelRates: [:], pooledRate: pooled, r2: 0.9, totalRise: 40, activeHours: 6)
        }
        // Within 1.5× either way: the tier rate wins.
        #expect(!LiveMeterTierRates.ownFitDisagrees(young(0.05), with: tier))
        #expect(!LiveMeterTierRates.ownFitDisagrees(young(0.024), with: tier))
        // Outside it, either way: its own.
        #expect(LiveMeterTierRates.ownFitDisagrees(young(0.06), with: tier))
        #expect(LiveMeterTierRates.ownFitDisagrees(young(0.02), with: tier))
        // A weak or missing own fit never disagrees.
        #expect(!LiveMeterTierRates.ownFitDisagrees(nil, with: tier))
        #expect(!LiveMeterTierRates.ownFitDisagrees(LiveMeterRates(
            modelRates: [:], pooledRate: 0.2, r2: 0.9, totalRise: 10, activeHours: 6), with: tier))

        // Through the source: 1.7× the siblings' 0.035, on 10 active hours.
        let container = try Self.store()
        let context = ModelContext(container)
        Self.fit(context, "new", pooled: 0.06, opus: 0.06, activeHours: 10)
        try context.save()
        let own = try #require(LiveMeterSource(context: ModelContext(container), mode: .auto, pricing: T.storedCosts)
            .rates(account: "new", window: Self.week, now: Self.t0))
        #expect(!own.isTierRate)
        #expect(own.pooledRate == 0.06)
    }

    @Test func atTwentyFourActiveHoursTheOwnFitReplacesTheTierRate() throws {
        let container = try Self.store()
        let context = ModelContext(container)
        Self.fit(context, "new", pooled: 0.04, opus: 0.04, activeHours: 24)
        try context.save()
        let own = try #require(LiveMeterSource(context: ModelContext(container), mode: .auto, pricing: T.storedCosts)
            .rates(account: "new", window: Self.week, now: Self.t0))
        #expect(!own.isTierRate)
        #expect(own.pooledRate == 0.04)
    }

    @Test func withNoTierRateAYoungOwnFitStillBeatsNothing() throws {
        let container = try Self.store()
        let context = ModelContext(container)
        // No sibling has a five-hour fit: the new login's own, on 6 active
        // hours, is what there is.
        Self.fit(context, "new", window: Self.five, pooled: 0.3, opus: 0.3, activeHours: 6)
        try context.save()
        let own = try #require(LiveMeterSource(context: ModelContext(container), mode: .auto, pricing: T.storedCosts)
            .rates(account: "new", window: Self.five, now: Self.t0))
        #expect(!own.isTierRate)
        #expect(own.isStrong)
        #expect(own.pooledRate == 0.3)
    }

    @Test func aWeakOwnFitThatSawEnoughRiseIsNotOverridden() throws {
        let container = try Self.store()
        let context = ModelContext(container)
        Self.fit(context, "new", pooled: 0.04, r2: 0.2, rise: 60)
        try context.save()
        let own = try #require(LiveMeterSource(context: ModelContext(container), mode: .auto, pricing: T.storedCosts)
            .rates(account: "new", window: Self.week, now: Self.t0))
        #expect(!own.isTierRate)
        #expect(!own.isStrong)
    }

    @Test func siblingsFitsOlderThanAWeekAreLeftOut() throws {
        let container = try Self.store()
        let source = LiveMeterSource(context: ModelContext(container), mode: .auto, pricing: T.storedCosts)
        #expect(source.rates(account: "new", window: Self.week, now: Self.t0.addingTimeInterval(6 * 86_400)) != nil)
        #expect(source.rates(account: "new", window: Self.week, now: Self.t0.addingTimeInterval(9 * 86_400)) == nil)
    }
}
