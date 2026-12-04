import Foundation

/// A silent detector for changes in what a point of each usage window buys
/// (#227, phase 2). Log lines and banded "Usage data" telemetry only: nothing
/// here is shown, alerts, or feeds a forecast, and nothing is written to the
/// store (owner's decision, 2026-12-04).
///
/// **Once a day, per account and window** (5-hour, weekly, each model cap),
/// after the spend → meter fit (`AllowanceDetectorWorker`):
/// - **Meter drift.** Yesterday's meter rise over the rise the stored fit
///   from 14 days earlier predicts for yesterday's spend. That fit's span
///   ends two weeks before the day, so a change in the allowance shows in
///   full for two weeks before the fits absorb it. A model the fit has no
///   rate for is priced at its pooled rate.
/// - **Two-meter ratio.** Weekly ÷ 5-hour rise over the hours both were
///   watched, and each weekly model cap ÷ weekly over the hours that model
///   did ≥90% of the spend. The ratio cancels prices and model mix, so a
///   step in it is one window's allowance moving against the other's; its
///   drift is against the same two weeks the reference fit covers.
/// - **CUSUM** (`AllowanceCusum`) on the log of each: h = 8 for a ratio,
///   16 for a single meter, z clipped to ±3, the baseline relearned after an
///   alarm. Alarms are labelled `step` or `new_model`.
/// - **Mid-cycle zeroings** (a meter falling to 0 with its reset unchanged)
///   are recorded as early resets and keep that window's day out of the
///   CUSUM: they are not rate changes.
/// - **Effective $ per million tokens** (#332): yesterday's against the
///   account's own 14 days before, as a relative change only.
///
/// **Skipped days:** under 3 points of rise; more than 20% of the spend on
/// models the reference fit has no rate for; a prediction under 1 point (the
/// rise came from somewhere other than this Mac). A skipped day is logged
/// and sends nothing.
///
/// The thresholds and noise models are the research's (`research/allowance`,
/// FINDINGS Q3/Q4). Pure: the worker reads the store and hands values in.
public enum AllowanceDetector {

    // MARK: - Rules

    /// A day with less rise than this on a window (or on the smaller meter
    /// of a ratio) says too little to score.
    public static let minRise = 3.0
    /// Above this share of the day's spend on models the reference fit has
    /// no rate for, the prediction leans on the pooled rate: skipped.
    public static let maxUncoveredShare = 0.20
    /// From this share up, a day's mix is `new_model`, and so is an alarm's
    /// cause.
    public static let newModelShare = 0.05
    /// Below this many predicted points the day's rise did not come from
    /// local spend (claude.ai, a phone), and a ratio of it is noise.
    public static let minPredicted = 1.0
    /// A ratio's two-week reference needs this much rise on its smaller meter
    /// before a drift is measured against it.
    public static let minReferenceVolume = 10.0
    /// The reference fit is the newest made between these many days before
    /// the run (the day after the day measured): 14 is the research's lag;
    /// up to 28 covers the days the app was not running to fit.
    public static let referenceLagDays = 14
    public static let referenceMaxAgeDays = 28
    /// A model-cap ratio counts an hour when the cap's own models did at
    /// least this share of its spend (the research's "clean hours").
    public static let cleanHourShare = 0.9
    /// An early reset: a fall of at least this many points, to at most
    /// `earlyResetLanding`, between readings under `earlyResetMaxGap` apart
    /// that name the same reset. The research's rule, with the landing that
    /// makes it a zeroing.
    public static let earlyResetMinDrop = 2.0
    public static let earlyResetLanding = 1.0
    public static let earlyResetMaxGap: TimeInterval = 7200
    /// Days a run catches up on after the app was not running.
    public static let maxCatchUpDays = 7

    // MARK: - Noise (FINDINGS, Q3)

    /// The two-meter ratio's daily σ of log ratio at `volume` points on its
    /// smaller meter: σ² ≈ 0.0002 + 0.49 / pts².
    public static func ratioSigma(volume: Double) -> Double {
        (0.0002 + 0.49 / (volume * volume)).squareRoot()
    }

    /// One meter's daily σ of log(rise ÷ predicted): σ² ≈ 0.0063 + 3.26 / pts².
    public static func meterSigma(rise: Double) -> Double {
        (0.0063 + 3.26 / (rise * rise)).squareRoot()
    }

    // MARK: - Inputs

    /// The stored fit a day is measured against (`SpendMeterFit`, as values).
    public struct Reference: Sendable, Equatable {
        public let fittedDay: String
        /// The local day the fit's span starts on.
        public let spanStartDay: String
        public let modelRates: [String: Double]
        public let pooledRate: Double
        public let interceptPerHour: Double

        public init(fittedDay: String, spanStartDay: String, modelRates: [String: Double],
                    pooledRate: Double, interceptPerHour: Double) {
            self.fittedDay = fittedDay
            self.spanStartDay = spanStartDay
            self.modelRates = modelRates
            self.pooledRate = pooledRate
            self.interceptPerHour = interceptPerHour
        }

        func covers(_ model: String) -> Bool { modelRates[model] != nil }
        func rate(_ model: String) -> Double { modelRates[model] ?? pooledRate }
    }

    /// One window of one account.
    public struct Window: Sendable {
        /// `five_hour`, `seven_day`, or a scoped identity.
        public let key: String
        /// What telemetry calls it: the fixed names, or a scoped cap's
        /// cadence and model family (`WindowSpec.telemetryKind`).
        public let name: String
        public let duration: TimeInterval
        /// The models whose spend moves it (`SpendMeterFitter.capCounts`);
        /// nil for every model.
        public let counts: (@Sendable (String) -> Bool)?
        public let readings: [MeterReading]

        public init(key: String, name: String, duration: TimeInterval,
                    counts: (@Sendable (String) -> Bool)?, readings: [MeterReading]) {
            self.key = key
            self.name = name
            self.duration = duration
            self.counts = counts
            self.readings = readings
        }

        /// A weekly cap that names its models: paired with `seven_day`.
        var isModelCap: Bool {
            key != RateLimitWindowKind.fiveHour.rawValue && key != RateLimitWindowKind.sevenDay.rawValue
                && counts != nil && WindowSpec.isWeeklyScale(duration: duration)
        }
    }

    /// One day of one model's use on one account (`AccountDailyAggregate`).
    public struct DailyUse: Sendable, Equatable {
        public let date: String
        public let model: String
        public let costUSD: Double
        public let tokens: Int64

        public init(date: String, model: String, costUSD: Double, tokens: Int64) {
            self.date = date
            self.model = model
            self.costUSD = costUSD
            self.tokens = tokens
        }
    }

    /// The local days a measured day is read against. Day keys are
    /// `TokenSample.formatDate` strings, which sort as time.
    public struct DayContext: Sendable, Equatable {
        public let day: String
        public let interval: DateInterval
        /// The reference fit's span, and the ratio's reference: [from, until).
        public let referenceFrom: String
        public let referenceUntil: String
        /// Reference fits are made on days in [oldestFitDay, newestFitDay].
        public let newestFitDay: String
        public let oldestFitDay: String
        /// The cost-rate baseline: [costBaselineFrom, day).
        public let costBaselineFrom: String

        /// For the local day starting at `dayStart`.
        public init(dayStart: Date, calendar: Calendar) {
            func key(_ offset: Int) -> String {
                let d = calendar.date(byAdding: .day, value: offset, to: dayStart)
                    ?? dayStart.addingTimeInterval(Double(offset) * 86_400)
                return TokenSample.formatDate(d, timeZone: calendar.timeZone)
            }
            let end = calendar.date(byAdding: .day, value: 1, to: dayStart) ?? dayStart.addingTimeInterval(86_400)
            day = key(0)
            interval = DateInterval(start: dayStart, end: end)
            // The run is the day after; its fit from 14 days earlier was made
            // on day + 1 − 14 and spans the 14 days before that.
            newestFitDay = key(1 - AllowanceDetector.referenceLagDays)
            oldestFitDay = key(1 - AllowanceDetector.referenceMaxAgeDays)
            referenceUntil = newestFitDay
            referenceFrom = key(1 - AllowanceDetector.referenceLagDays - SpendMeterFitter.spanDays)
            costBaselineFrom = key(-14)
        }
    }

    /// The newest fit made within the reference window, or nil.
    public static func reference(among fits: [Reference], for ctx: DayContext) -> Reference? {
        fits.filter { $0.fittedDay >= ctx.oldestFitDay && $0.fittedDay <= ctx.newestFitDay }
            .max { $0.fittedDay < $1.fittedDay }
    }

    // MARK: - Outputs

    public enum Mix: String, Sendable, CaseIterable {
        case baselined
        case newModel = "new_model"
    }

    public enum Skip: Sendable, Equatable {
        case noReference
        case thinRise(Double)
        case uncovered(Double)
        case noPrediction(Double)

        var text: String {
            switch self {
            case .noReference: "no fit from 14 days earlier"
            case .thinRise(let r): String(format: "%.1f pts of rise (need %.0f)", r, AllowanceDetector.minRise)
            case .uncovered(let s): String(format: "%.0f%% of spend on models the fit has no rate for (max %.0f%%)",
                                           100 * s, 100 * AllowanceDetector.maxUncoveredShare)
            case .noPrediction(let p): String(format: "%.2f pts predicted from local spend", p)
            }
        }
    }

    /// One window's day.
    public struct MeterDay: Sendable, Equatable {
        public let window: String
        public let name: String
        public let rise: Double
        /// The reference fit's rise for the day's spend; 0 without one.
        public let predicted: Double
        /// The day's spend on models the reference has no rate for, as a share.
        public let uncoveredShare: Double
        /// The model with the most of the day's counted spend.
        public let topModel: String?
        public let reference: Reference?
        public let skip: Skip?

        /// rise ÷ predicted − 1.
        public var drift: Double? { predicted > 0 && rise > 0 ? rise / predicted - 1 : nil }
        public var mix: Mix { uncoveredShare >= AllowanceDetector.newModelShare ? .newModel : .baselined }
        /// What the CUSUM sees, and its σ.
        var y: Double { log(rise / predicted) }
        var sigma: Double { AllowanceDetector.meterSigma(rise: rise) }
    }

    /// One pair's day.
    public struct RatioDay: Sendable, Equatable {
        /// `<numerator key>:<denominator key>`.
        public let pair: String
        /// `seven_day:five_hour`, `weekly_fable:seven_day`.
        public let name: String
        public let numerator: Double
        public let denominator: Double
        public let referenceNumerator: Double
        public let referenceDenominator: Double
        /// The numerator and denominator windows.
        public let windows: [String]

        public var volume: Double { min(numerator, denominator) }
        public var skip: Skip? { volume < AllowanceDetector.minRise ? .thinRise(volume) : nil }
        public var ratio: Double { numerator / denominator }
        public var referenceRatio: Double? {
            min(referenceNumerator, referenceDenominator) >= AllowanceDetector.minReferenceVolume
                ? referenceNumerator / referenceDenominator : nil
        }
        public var drift: Double? {
            guard skip == nil, let ref = referenceRatio, ref > 0 else { return nil }
            return ratio / ref - 1
        }
        var y: Double { log(ratio) }
        var sigma: Double { AllowanceDetector.ratioSigma(volume: volume) }
    }

    public struct EarlyReset: Sendable, Equatable {
        public let window: String
        public let name: String
        public let at: Date
        public let from: Double
        public let to: Double
    }

    public struct CostRateDay: Sendable, Equatable {
        /// Yesterday's $ per token over the baseline's, − 1. Nil when either
        /// side has no use.
        public let drift: Double?
        public let topModel: String?
    }

    /// Everything one account's day produced, before the CUSUM.
    public struct AccountDay: Sendable {
        public let day: String
        public let accountId: String
        public let meters: [MeterDay]
        public let ratios: [RatioDay]
        public let resets: [EarlyReset]
        public let costRate: CostRateDay?
    }

    // MARK: - One account's day

    /// What the worker reads once per run for one account, prepared once:
    /// each window's hourly rise over the whole range, and the hourly spend.
    public struct Prepared: Sendable {
        let accountId: String
        let windows: [Window]
        let rise: [String: [LocalHour: HourObservation]]
        let spendByHour: [LocalHour: [String: Double]]
        let fits: [String: [Reference]]
        let daily: [DailyUse]

        /// `range` covers every measured day and its references.
        public init(accountId: String, windows: [Window], spend: [HourlySpend],
                    fits: [String: [Reference]], daily: [DailyUse],
                    range: DateInterval, timeZone: TimeZone) {
            self.accountId = accountId
            self.windows = windows
            var rise: [String: [LocalHour: HourObservation]] = [:]
            for w in windows {
                rise[w.key] = SpendMeterFitter.hourlyRise(readings: w.readings, duration: w.duration,
                                                          span: range, timeZone: timeZone)
            }
            self.rise = rise
            var byHour: [LocalHour: [String: Double]] = [:]
            // Fixed order, so the same rows always sum to the same bits.
            let ordered = spend.sorted {
                ($0.date, $0.hour, $0.model, $0.costUSD) < ($1.date, $1.hour, $1.model, $1.costUSD)
            }
            for row in ordered where row.costUSD > 0 && row.model != "<synthetic>" {
                byHour[LocalHour(date: row.date, hour: row.hour), default: [:]][row.model, default: 0] += row.costUSD
            }
            spendByHour = byHour
            self.fits = fits
            self.daily = daily
        }
    }

    public static func accountDay(_ p: Prepared, _ ctx: DayContext) -> AccountDay {
        var meters: [MeterDay] = []
        var resets: [EarlyReset] = []
        for w in p.windows {
            let hours = (p.rise[w.key] ?? [:]).filter { $0.key.date == ctx.day }
            let ref = reference(among: p.fits[w.key] ?? [], for: ctx)
            meters.append(meterDay(window: w, hours: hours, spendByHour: p.spendByHour, reference: ref))
            resets += earlyResets(window: w, in: ctx.interval)
        }

        var ratios: [RatioDay] = []
        let byKey = Dictionary(p.windows.map { ($0.key, $0) }, uniquingKeysWith: { a, _ in a })
        let week = byKey[RateLimitWindowKind.sevenDay.rawValue]
        if let week, let five = byKey[RateLimitWindowKind.fiveHour.rawValue] {
            ratios.append(ratioDay(numerator: week, denominator: five, rise: p.rise,
                                   spendByHour: p.spendByHour, ctx: ctx, clean: nil))
        }
        if let week {
            for cap in p.windows where cap.isModelCap {
                ratios.append(ratioDay(numerator: cap, denominator: week, rise: p.rise,
                                       spendByHour: p.spendByHour, ctx: ctx, clean: cap.counts))
            }
        }
        return AccountDay(day: ctx.day, accountId: p.accountId, meters: meters, ratios: ratios,
                          resets: resets, costRate: costRateDay(p.daily, ctx))
    }

    /// The window's day against its reference fit. `hours` are the day's
    /// observed hours; only their spend is counted, as the fit counts it.
    static func meterDay(window w: Window, hours: [LocalHour: HourObservation],
                         spendByHour: [LocalHour: [String: Double]], reference ref: Reference?) -> MeterDay {
        var rise = 0.0
        var watched = 0.0
        var byModel: [String: Double] = [:]
        for h in hours.keys.sorted() {
            let o = hours[h]!
            rise += o.rise
            watched += o.watched
            guard let models = spendByHour[h] else { continue }
            for m in models.keys.sorted() where w.counts?(m) ?? true {
                byModel[m, default: 0] += models[m]!
            }
        }
        let names = byModel.keys.sorted()
        let total = names.reduce(0) { $0 + byModel[$1]! }
        let top = names.max { a, b in byModel[a]! != byModel[b]! ? byModel[a]! < byModel[b]! : a > b }

        guard let ref else {
            return MeterDay(window: w.key, name: w.name, rise: rise, predicted: 0, uncoveredShare: 0,
                            topModel: top, reference: nil, skip: .noReference)
        }
        // The fit's own prediction: each model at its rate (the pooled one
        // for a model it has none for), plus its intercept per watched hour.
        var predicted = ref.interceptPerHour * watched
        var uncovered = 0.0
        for m in names {
            predicted += ref.rate(m) * byModel[m]!
            if !ref.covers(m) { uncovered += byModel[m]! }
        }
        let share = total > 0 ? uncovered / total : 0
        let skip: Skip? = if rise < minRise { .thinRise(rise) }
            else if share > maxUncoveredShare { .uncovered(share) }
            else if predicted < minPredicted { .noPrediction(predicted) }
            else { nil }
        return MeterDay(window: w.key, name: w.name, rise: rise, predicted: predicted, uncoveredShare: share,
                        topModel: top, reference: ref, skip: skip)
    }

    /// Rise on both meters over the hours both were watched (and, for a
    /// model cap, the cap's model did ≥90% of the spend): the day's and the
    /// reference span's.
    static func ratioDay(numerator n: Window, denominator d: Window,
                         rise: [String: [LocalHour: HourObservation]],
                         spendByHour: [LocalHour: [String: Double]], ctx: DayContext,
                         clean counts: (@Sendable (String) -> Bool)?) -> RatioDay {
        let num = rise[n.key] ?? [:]
        let den = rise[d.key] ?? [:]
        var day = (n: 0.0, d: 0.0)
        var ref = (n: 0.0, d: 0.0)
        for h in num.keys.sorted() {
            guard let b = den[h] else { continue }
            let inDay = h.date == ctx.day
            let inRef = h.date >= ctx.referenceFrom && h.date < ctx.referenceUntil
            guard inDay || inRef else { continue }
            if let counts {
                let models = spendByHour[h] ?? [:]
                let names = models.keys.sorted()
                let total = names.reduce(0) { $0 + models[$1]! }
                let own = names.filter(counts).reduce(0) { $0 + models[$1]! }
                guard total > 0, own >= cleanHourShare * total else { continue }
            }
            let a = num[h]!
            if inDay { day.n += a.rise; day.d += b.rise } else { ref.n += a.rise; ref.d += b.rise }
        }
        return RatioDay(pair: "\(n.key):\(d.key)", name: "\(n.name):\(d.name)",
                        numerator: day.n, denominator: day.d,
                        referenceNumerator: ref.n, referenceDenominator: ref.d, windows: [n.key, d.key])
    }

    /// Zeroings inside a cycle whose later reading falls in `day`. Both
    /// readings must name a reset: a nil reset is the 0% reading after an
    /// ordinary reset, which pairs with anything (`SpendMeterFitter.sameCycle`).
    static func earlyResets(window w: Window, in day: DateInterval) -> [EarlyReset] {
        let sorted = w.readings.sorted {
            ($0.at, $0.percent, $0.resetsAt ?? .distantPast) < ($1.at, $1.percent, $1.resetsAt ?? .distantPast)
        }
        guard sorted.count >= 2 else { return [] }
        var out: [EarlyReset] = []
        for i in 1..<sorted.count {
            let a = sorted[i - 1], b = sorted[i]
            guard day.start <= b.at, b.at < day.end,
                  b.at.timeIntervalSince(a.at) < earlyResetMaxGap,
                  let ra = a.resetsAt,
                  b.resetsAt != nil,
                  RateLimitCycle.contains(sampleReset: b.resetsAt, resets: ra, duration: w.duration),
                  a.percent - b.percent >= earlyResetMinDrop,
                  b.percent <= earlyResetLanding
            else { continue }
            out.append(EarlyReset(window: w.key, name: w.name, at: b.at, from: a.percent, to: b.percent))
        }
        return out
    }

    /// Effective $ per token on the day against the 14 days before it.
    static func costRateDay(_ rows: [DailyUse], _ ctx: DayContext) -> CostRateDay? {
        var day = (cost: 0.0, tokens: Int64(0))
        var base = (cost: 0.0, tokens: Int64(0))
        var byModel: [String: Double] = [:]
        let ordered = rows.sorted { ($0.date, $0.model) < ($1.date, $1.model) }
        for r in ordered where r.model != "<synthetic>" {
            if r.date == ctx.day {
                day.cost += r.costUSD
                day.tokens += r.tokens
                byModel[r.model, default: 0] += r.costUSD
            } else if r.date >= ctx.costBaselineFrom && r.date < ctx.day {
                base.cost += r.costUSD
                base.tokens += r.tokens
            }
        }
        guard day.tokens > 0, day.cost > 0 else { return nil }
        let top = byModel.keys.sorted().max { a, b in
            byModel[a]! != byModel[b]! ? byModel[a]! < byModel[b]! : a > b
        }
        guard base.tokens > 0, base.cost > 0 else { return CostRateDay(drift: nil, topModel: top) }
        let rate = day.cost / Double(day.tokens)
        let baseRate = base.cost / Double(base.tokens)
        return CostRateDay(drift: rate / baseRate - 1, topModel: top)
    }
}
