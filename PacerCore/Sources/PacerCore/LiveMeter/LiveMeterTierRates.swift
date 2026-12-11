import Foundation

/// Rates for a login with no usable fit of its own yet, taken from the other
/// logins on the same plan tier (#613).
///
/// **Why.** A login added today, and every login on a new install, has no fit
/// of its own until its readings support one (`SpendMeterFitter
/// .minActiveHours`), yet how far a dollar moves a meter is set by the plan,
/// not the login. On the owner's store the four logins reporting one tier
/// fitted seven-day pooled rates of 0.0336–0.0366 points per API dollar, all
/// at R² 0.95 or better, within ±4% of each other, while the one login on a
/// smaller tier fitted 0.0621, 1.8× theirs. So the siblings' rate is known
/// the moment the new login's first reading lands.
///
/// **When.** Until the account's own fit has earned it (`ownFitEarned`:
/// strong, on `minOwnActiveHours` active hours or more), while its own data
/// leaves room (`ownFitDefers`): a strong own fit on fewer active hours; or,
/// for a young window (its first reading within the fit's 14-day span), no
/// fit at all or a weak one for want of rise. A weak own fit that saw enough
/// rise is its own data saying the meter does not follow its spend, and no
/// other login's rate overrides that (`ownFitRefuses`), an early fit's
/// included: the early pass fits a young window under a tier rate too, and
/// stores such a fit to say so (#633). Nor does it override a strong own fit
/// that disagrees with it by more than `maxSpread` (`ownFitDisagrees`), on
/// however few hours: the login does not convert like its siblings, whatever
/// its tier says. With no tier rate to take, a young own fit is still used:
/// it beats the bare reading.
///
/// **No fit is not a new login.** A fit the fitter refuses stores nothing, so
/// an established login whose meter climbs on usage elsewhere (claude.ai, a
/// phone) with too little spend on this Mac has no row at all, exactly like
/// a login added an hour ago. Taking the tier rate there would show a live
/// value its own data never supported, and move the `pacer` gate from padding
/// the reading's age (9–15 points at 60%/h) to a live value's 1–3. So the
/// window's age decides, by the calendar (its oldest reading), not by hours
/// watched, which a Mac asleep half the day never piles up.
///
/// **Which siblings.** Every other account reporting the same
/// `rateLimitTier`, whatever it is called (nothing here knows a plan's
/// name), whose newest fit of exactly the same window key is a mature daily
/// one (`isMatureSibling`: strong, on `minOwnActiveHours` active hours or
/// more, not an early fit) made within `maxFitAgeDays`. Only those were
/// measured as siblings in the replay; a sibling that is itself new would
/// hand its own few hours on. A five-hour window whose siblings have none
/// gets no tier rate, and falls back to its own early fit.
///
/// **How good.** As good as the account's own fit. Each of the four logins
/// on one tier scored with the other three's median against its own daily
/// fit, on the same moments (`LiveMeterEarlyFitProbe`, whole points against
/// the next reading): five-hour window p50 0 / p95 1 / mean 0.43 for the tier
/// rate, 0 / 1 / 0.44 for its own fit (5,809 busy moments; 3 against 3 at
/// p95 above 60%/h); seven-day 0 / 1 / 0.27 for both (12,385). So a tier
/// value is shown. The gate pads it a point more than an own mature fit's
/// (`PaceRules.basisPadding`), as nothing measured it on a login that really
/// was new, and from 60%/h holds it to the reading rule as well.
///
/// **What.** The median of their pooled rates, when at least `minSiblings`
/// of them agree within `maxSpread`; a model's own rate where at least
/// `minSiblings` of them rate it within `maxSpread` of each other, else that
/// model goes at the pooled median, as any model without a rate of its own
/// does. Siblings that disagree mean the tier does not settle the conversion
/// for this window: no tier rate.
public enum LiveMeterTierRates {

    /// `LiveMeterRates.fittedDay` of a tier rate starts with this.
    public static let dayPrefix = "tier:"
    /// Fewer siblings than this cannot show that the tier settles the rate.
    public static let minSiblings = 2
    /// The most the siblings' rates may differ, largest over smallest.
    ///
    /// From the leave-one-out replay (`LiveMeterEarlyFitProbe`): the four
    /// logins on one tier, each scored on its own readings with the others'
    /// median. Their spread was a median 1.13 on the five-hour window and
    /// 1.09 on the seven-day, p90 1.23 and 1.18, at most 1.58; 1.5 keeps 99%
    /// of days and refuses a smaller tier's 1.8×. Allowing any spread scored
    /// no worse than 1.5 did; 1.25 dropped 5–8% of days to the bare reading.
    public static let maxSpread = 1.5
    /// A sibling's fit older than this is left out: rates drift by about
    /// ±30% across model generations (#317), and every login this Mac polls
    /// is refitted daily.
    public static let maxFitAgeDays = 7

    /// The active hours an own fit needs to replace a tier rate there is.
    ///
    /// From the replay (`LiveMeterEarlyFitProbe`, five-hour window, whole
    /// points against the next reading): an own fit on 25 or more active
    /// hours scored p95 1 and a mean of 0.41, level with the tier rate's 1 and
    /// 0.43; on 13–24, p95 2 and 0.48; the first day's fit, the one a new
    /// login's first daily fit is, p95 2 and 0.66. Below this a tier rate is
    /// the better estimate, so it stays.
    public static let minOwnActiveHours = 24

    /// Whether the account's own fit is the one to use whatever the tier
    /// offers: strong, and on `minOwnActiveHours` or more.
    public static func ownFitEarned(_ own: LiveMeterRates?) -> Bool {
        guard let own else { return false }
        return own.isStrong && own.activeHours >= minOwnActiveHours
    }

    /// Whether the account's own newest fit leaves room for a tier rate: it
    /// is strong but not yet earned; or the window is young (`young`, asked
    /// only then: an indexed probe of its oldest reading) and there is no fit,
    /// or a weak one for want of rise rather than for failing to explain the
    /// rise it saw (`ownFitRefuses`).
    public static func ownFitDefers(_ own: LiveMeterRates?, young: () -> Bool) -> Bool {
        if let own, own.isStrong { return !ownFitEarned(own) }
        if ownFitRefuses(own) { return false }
        return young()
    }

    /// Whether the account's own fit is weak for want of agreement, not of
    /// rise: it saw `LiveMeter.minFitRise` points or more and still failed
    /// `LiveMeter.minFitR2`. That is its own data saying the meter does not
    /// follow its spend here, and no other login's rate overrides it: a
    /// daily fit like that refuses the tier rate (`ownFitDefers`), and since
    /// #633 so does an early one (`SpendMeterFitWorker.fitEarly` stores it
    /// for exactly that).
    public static func ownFitRefuses(_ own: LiveMeterRates?) -> Bool {
        guard let own, !own.isStrong else { return false }
        return own.totalRise >= LiveMeter.minFitRise
    }

    /// Whether a strong own fit's pooled rate is further than `maxSpread`
    /// from the tier rate's, either way: the siblings agree with each other
    /// within that, so a login outside it is not converting like them, and
    /// its own fit is kept even before it has earned its place.
    public static func ownFitDisagrees(_ own: LiveMeterRates?, with tier: LiveMeterRates) -> Bool {
        guard let own, own.isStrong, own.pooledRate > 0, tier.pooledRate > 0 else { return false }
        let ratio = own.pooledRate / tier.pooledRate
        return ratio > maxSpread || ratio < 1 / maxSpread
    }

    /// Whether a sibling's fit may stand in the tier rate: its own mature
    /// daily fit, strong, on `minOwnActiveHours` or more, not early.
    public static func isMatureSibling(_ fit: LiveMeterRates) -> Bool {
        ownFitEarned(fit) && !fit.isEarly && !fit.isTierRate && fit.pooledRate > 0
    }

    /// The tier rate from the siblings' own newest fits of one window, or nil
    /// when fewer than `minSiblings` are mature or they disagree.
    public static func combine(_ siblings: [LiveMeterRates], maxSpread: Double = maxSpread) -> LiveMeterRates? {
        let strong = siblings.filter(isMatureSibling)
        guard strong.count >= minSiblings,
              let pooled = agreed(strong.map(\.pooledRate), maxSpread: maxSpread) else { return nil }
        var rates: [String: Double] = [:]
        let models = Set(strong.flatMap(\.modelRates.keys))
        for model in models {
            let own = strong.compactMap { $0.modelRates[model] }
            guard own.count >= minSiblings, let rate = agreed(own, maxSpread: maxSpread) else { continue }
            rates[model] = rate
        }
        return LiveMeterRates(
            modelRates: rates, pooledRate: pooled,
            fittedDay: dayPrefix + (strong.map(\.fittedDay).max() ?? ""),
            r2: strong.map(\.r2).min() ?? 0,
            totalRise: strong.map(\.totalRise).min() ?? 0,
            siblings: strong.count,
            activeHours: strong.map(\.activeHours).min() ?? 0)
    }

    /// The median of `values` when the largest is within `maxSpread` of the
    /// smallest; nil otherwise. All zero agrees, at zero.
    static func agreed(_ values: [Double], maxSpread: Double) -> Double? {
        guard let lo = values.min(), let hi = values.max(), lo >= 0 else { return nil }
        guard hi == 0 || (lo > 0 && hi / lo <= maxSpread) else { return nil }
        let s = values.sorted()
        let mid = s.count / 2
        return s.count % 2 == 1 ? s[mid] : (s[mid - 1] + s[mid]) / 2
    }
}
