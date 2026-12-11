import Foundation
import SwiftData
import Synchronization
import Testing
@testable import PacerCore

// MARK: - CUSUM: the research script's replay

/// The series and alarm days below come from `cusum_replay` in
/// `research/allowance/scripts/analyze.py` (#227 phase 1, PR #551), run on
/// two fixed series built from the script's own noise models:
///
/// ```python
/// import numpy as np, analyze
/// sig_ratio = lambda v: np.sqrt(0.0002 + 0.49 / np.asarray(v, float) ** 2)
/// sig_meter = lambda v: np.sqrt(0.0063 + 3.26 / np.asarray(v, float) ** 2)
/// def series(seed, level, steps, n, lo, hi, sig):
///     rng = np.random.default_rng(seed)
///     vol = rng.integers(lo, hi, n).astype(float)
///     mu = np.full(n, np.log(level))
///     for day, f in steps: mu[day:] += np.log(f)
///     return np.round(mu + np.clip(rng.standard_normal(n), -0.9, 0.9) * sig(vol), 6), vol
/// y, v = series(227, 0.25, [(25, 1.06), (50, 0.95)], 75, 15, 45, sig_ratio)
/// analyze.cusum_replay(y, sig_ratio(v), 8.0)   # [(30, '+', 0.251405), (57, '-', 0.264039)]
/// y, v = series(332, 1.0, [(25, 1.22), (55, 0.85)], 85, 15, 60, sig_meter)
/// analyze.cusum_replay(y, sig_meter(v), 16.0)  # [(35, '+', 0.990145), (66, '-', 1.256807)]
/// ```
///
/// The largest |z| the script scores on either is 2.95, so the port's clip
/// at ±3 does not touch them: these are the script's days exactly.
@Suite("Allowance detector: CUSUM port")
struct AllowanceCusumTests {

    static let ratioY: [Double] = [-1.361362, -1.38849, -1.380581, -1.37686, -1.38537, -1.408831, -1.36335, -1.413665, -1.391884, -1.389642, -1.408306, -1.414526, -1.381565, -1.357302, -1.420269, -1.371926, -1.387924, -1.398832, -1.397983, -1.353714, -1.365784, -1.379844, -1.404584, -1.394315, -1.405051, -1.312602, -1.338213, -1.324128, -1.342271, -1.311409, -1.340315, -1.295437, -1.349284, -1.330743, -1.331936, -1.3262, -1.347698, -1.308019, -1.347763, -1.348927, -1.341166, -1.304582, -1.320854, -1.329711, -1.352005, -1.334211, -1.356343, -1.336784, -1.309375, -1.284139, -1.395905, -1.34673, -1.351087, -1.40022, -1.359655, -1.409523, -1.361344, -1.423205, -1.4207, -1.399884, -1.361901, -1.386398, -1.407551, -1.405898, -1.372372, -1.408094, -1.402762, -1.418502, -1.400958, -1.369878, -1.337938, -1.337938, -1.35306, -1.394624, -1.347981]
    static let ratioVolume: [Double] = [27, 29, 22, 29, 40, 20, 33, 26, 27, 40, 16, 25, 15, 16, 20, 44, 43, 18, 42, 20, 23, 26, 22, 42, 35, 28, 44, 24, 36, 25, 28, 21, 37, 25, 42, 29, 42, 31, 20, 38, 17, 32, 39, 25, 31, 33, 16, 38, 26, 15, 21, 21, 25, 38, 40, 23, 42, 15, 16, 39, 34, 24, 25, 27, 43, 16, 32, 17, 36, 33, 16, 16, 17, 41, 22]
    static let meterY: [Double] = [-0.071808, 0.108187, -0.007896, -0.078758, -0.063797, -0.033227, 0.077971, 0.018415, -0.000697, 0.079968, -0.100472, -0.092039, 0.050175, -0.036115, 0.085197, 0.098424, -0.006337, -0.020406, 0.092039, 0.039943, 0.044642, 0.055274, 0.069642, 0.088166, -0.015377, 0.217165, 0.24135, 0.235102, 0.100426, 0.119489, 0.199985, 0.121114, 0.118434, 0.22208, 0.210269, 0.295432, 0.284601, 0.18492, 0.1198, 0.275148, 0.121937, 0.318182, 0.328616, 0.161306, 0.137573, 0.274551, 0.096095, 0.251082, 0.101722, 0.170782, 0.277332, 0.278213, 0.231314, 0.12229, 0.255374, -0.04817, 0.073108, 0.121529, 0.121676, 0.087054, 0.040411, 0.019159, 0.029788, 0.006957, -0.048865, 0.099418, 0.013328, 0.056337, 0.052578, -0.023496, 0.004291, 0.069702, 0.071246, -0.032777, 0.094475, 0.045899, -0.003841, -0.012245, -0.013365, 0.00728, 0.011901, 0.078383, 0.118936, 0.116025, -0.042719]
    static let meterVolume: [Double] = [34, 20, 35, 49, 20, 28, 52, 44, 46, 27, 23, 28, 33, 59, 35, 24, 32, 36, 28, 48, 33, 51, 25, 20, 42, 40, 51, 39, 24, 47, 33, 53, 44, 18, 32, 25, 31, 22, 48, 24, 57, 17, 15, 46, 51, 52, 22, 44, 17, 33, 50, 47, 36, 59, 50, 36, 38, 35, 26, 44, 46, 53, 24, 47, 35, 28, 55, 30, 40, 49, 56, 22, 33, 47, 29, 36, 50, 57, 52, 54, 18, 35, 35, 46, 48]

    struct Fired: Equatable {
        let day: Int
        let direction: AllowanceCusum.Direction
        let level: Double
    }

    private func replay(_ y: [Double], sigma: (Double) -> Double, volume: [Double], h: Double) -> [Fired] {
        var c = AllowanceCusum()
        var out: [Fired] = []
        for i in y.indices {
            if case .alarm(let a) = c.observe(y[i], sigma: sigma(volume[i]), threshold: h) {
                out.append(Fired(day: i, direction: a.direction, level: exp(a.baseline)))
            }
        }
        return out
    }

    private func check(_ fired: [Fired], _ expected: [(Int, AllowanceCusum.Direction, Double)]) {
        #expect(fired.map(\.day) == expected.map(\.0))
        #expect(fired.map(\.direction) == expected.map(\.1))
        for (f, e) in zip(fired, expected) {
            #expect(abs(f.level - e.2) < 5e-7, "baseline \(f.level) vs the script's \(e.2)")
        }
    }

    @Test("the two-meter ratio (h = 8) alarms on the script's days, at its baselines")
    func ratioParity() {
        let fired = replay(Self.ratioY, sigma: AllowanceDetector.ratioSigma(volume:),
                           volume: Self.ratioVolume, h: AllowanceCusum.ratioThreshold)
        check(fired, [(30, .up, 0.251405), (57, .down, 0.264039)])
    }

    @Test("a single meter (h = 16) alarms on the script's days, at its baselines")
    func meterParity() {
        let fired = replay(Self.meterY, sigma: AllowanceDetector.meterSigma(rise:),
                           volume: Self.meterVolume, h: AllowanceCusum.meterThreshold)
        check(fired, [(35, .up, 0.990145), (66, .down, 1.256807)])
    }

    @Test("the noise models are the research's")
    func noise() {
        // FINDINGS Q3: about 3% at 25 points a day for the ratio, 11% for one meter.
        #expect(abs(AllowanceDetector.ratioSigma(volume: 25) - (0.0002 + 0.49 / 625).squareRoot()) < 1e-12)
        #expect(abs(AllowanceDetector.ratioSigma(volume: 25) - 0.0314) < 5e-4)
        #expect(abs(AllowanceDetector.meterSigma(rise: 25) - (0.0063 + 3.26 / 625).squareRoot()) < 1e-12)
        #expect(abs(AllowanceDetector.meterSigma(rise: 25) - 0.107) < 1e-3)
    }

    /// Seven zeros make a baseline of 0; σ = 1 makes y the z.
    private func learned() -> AllowanceCusum {
        var c = AllowanceCusum()
        for i in 0..<7 {
            let step = c.observe(0, sigma: 1, threshold: 16)
            #expect(step == (i < 6 ? .learning(i + 1) : .baselineSet))
        }
        return c
    }

    @Test("each day's z is clipped to ±3, so one wild day cannot alarm alone")
    func clip() {
        var c = learned()
        // Unclipped, z = 20 puts the sum at 19.5, past 16.
        #expect(c.observe(20, sigma: 1, threshold: 16) == .scored(z: 3))
        #expect(c.up == 2.5)
        // Six days at the clip: 2.5 each, 17.5 on the seventh.
        for _ in 0..<5 { _ = c.observe(50, sigma: 1, threshold: 16) }
        #expect(c.up == 15)
        guard case .alarm(let a) = c.observe(3, sigma: 1, threshold: 16) else {
            Issue.record("expected an alarm at 17.5"); return
        }
        #expect(a.direction == .up)
        var d = learned()
        #expect(d.observe(-9, sigma: 1, threshold: 16) == .scored(z: -3))
        #expect(d.down == 2.5)
    }

    @Test("the alarm day opens the next baseline, unless the caller holds it")
    func relearn() {
        func alarmed(_ start: Bool) -> AllowanceCusum {
            var c = learned()
            for _ in 0..<20 {
                if case .alarm = c.observe(3, sigma: 1, threshold: 16, startNextBaselineWithAlarmDay: start) { break }
            }
            return c
        }
        let script = alarmed(true)
        #expect(script.baseline == nil)
        #expect(script.learning == [3])
        #expect(script.up == 0 && script.down == 0)
        let held = alarmed(false)
        #expect(held.baseline == nil)
        #expect(held.learning.isEmpty)
    }

    @Test("an alarm's size is the run's mean change from the baseline")
    func size() {
        var c = learned()
        // log(1.2) at σ = 0.1: z ≈ 1.82, so up gains ≈ 1.32 a day and passes
        // 16 on the 13th day.
        var alarm: AllowanceCusum.Alarm?
        var days = 0
        while alarm == nil, days < 40 {
            days += 1
            if case .alarm(let a) = c.observe(log(1.2), sigma: 0.1, threshold: 16) { alarm = a }
        }
        #expect(days == 13)
        #expect(alarm?.direction == .up)
        #expect(abs((alarm?.size ?? 0) - 0.2) < 1e-9)
        #expect(AllowanceSizeBand(fraction: alarm?.size ?? 0) == .tenTo20)
    }

    @Test("a day that is not a number is ignored")
    func notANumber() {
        var c = learned()
        #expect(c.observe(.nan, sigma: 1, threshold: 16) == .ignored)
        #expect(c.observe(1, sigma: 0, threshold: 16) == .ignored)
        #expect(c.up == 0 && c.down == 0)
    }
}

// MARK: - Bands

@Suite("Allowance detector: bands")
struct AllowanceBandTests {

    @Test("drift bands: inner bands closed at their outer edge, outer bands strict")
    func drift() {
        let cases: [(Double, AllowanceDriftBand)] = [
            (-80, .below35), (-35.01, .below35), (-35, .minus35to20), (-20.01, .minus35to20),
            (-20, .minus20to10), (-10.01, .minus20to10), (-10, .minus10to5), (-5.01, .minus10to5),
            (-5, .within5), (0, .within5), (5, .within5), (5.01, .plus5to10), (10, .plus5to10),
            (10.01, .plus10to20), (20, .plus10to20), (20.01, .plus20to35), (35, .plus20to35),
            (35.01, .above35), (400, .above35),
        ]
        for (p, band) in cases { #expect(AllowanceDriftBand(percent: p) == band, "\(p)%") }
        #expect(AllowanceDriftBand(percent: .nan) == nil)
        #expect(AllowanceDriftBand(percent: .infinity) == nil)
        #expect(AllowanceDriftBand(fraction: 0.12) == .plus10to20)
        #expect(AllowanceDriftBand.allCases.map(\.rawValue)
            == ["<-35", "-35..-20", "-20..-10", "-10..-5", "-5..5", "5..10", "10..20", "20..35", ">35"])
    }

    @Test("volume bands: 1-4, 5-19, 20-49, 50+ points")
    func volume() {
        let cases: [(Double, AllowanceVolumeBand)] = [
            (3, .oneToFour), (4.99, .oneToFour), (5, .fiveTo19), (19.99, .fiveTo19),
            (20, .twentyTo49), (49.99, .twentyTo49), (50, .fiftyPlus), (500, .fiftyPlus),
        ]
        for (v, band) in cases { #expect(AllowanceVolumeBand(points: v) == band, "\(v) pts") }
    }

    @Test("size bands by magnitude, either direction")
    func size() {
        let cases: [(Double, AllowanceSizeBand)] = [
            (0, .upTo5), (5, .upTo5), (-5.01, .fiveTo10), (10, .fiveTo10), (10.01, .tenTo20),
            (-20, .tenTo20), (20.01, .twentyTo35), (35, .twentyTo35), (-35.01, .above35),
        ]
        for (p, band) in cases { #expect(AllowanceSizeBand(percent: p) == band, "\(p)%") }
        #expect(AllowanceSizeBand(percent: .nan) == nil)
    }
}

// MARK: - One day

/// Shared fixtures, in one namespace so the change selector
/// (`bin/dev-changed.py`) does not follow common names like `at` and `utc`.
private enum AllowanceFixture {
    /// 2026-11-14 00:00 UTC.
    static let dayStart = Date(timeIntervalSince1970: 1_794_614_400)
    static let utc = TimeZone(identifier: "UTC")!
    static let opus = "claude-opus-5-5"
    static let fable = "claude-fable-5-1"
    static let sonnet = "claude-sonnet-5-5"

    static var utcCalendar: Calendar {
        var c = Calendar(identifier: .gregorian)
        c.timeZone = utc
        return c
    }

    static func at(_ hours: Double, _ base: Date = dayStart) -> Date { base.addingTimeInterval(hours * 3600) }

    static func reference(_ rates: [String: Double], pooled: Double = 0.05, intercept: Double = 0,
                          fittedDay: String = "2026-11-02", spanStartDay: String = "2026-10-19") -> AllowanceDetector.Reference {
        AllowanceDetector.Reference(fittedDay: fittedDay, spanStartDay: spanStartDay, modelRates: rates,
                                    pooledRate: pooled, interceptPerHour: intercept)
    }

    static func window(_ key: String, name: String? = nil, duration: TimeInterval = 7 * 86_400,
                       counts: (@Sendable (String) -> Bool)? = nil, readings: [MeterReading] = []) -> AllowanceDetector.Window {
        AllowanceDetector.Window(key: key, name: name ?? key, duration: duration, counts: counts, readings: readings)
    }

    /// Observed hours with the given rise, each fully watched.
    static func hours(_ rises: [Int: Double], date: String = "2026-11-14") -> [LocalHour: HourObservation] {
        Dictionary(uniqueKeysWithValues: rises.map {
            (LocalHour(date: date, hour: $0.key), HourObservation(rise: $0.value, watchedSeconds: 3600))
        })
    }

    static func spend(_ byHour: [Int: [String: Double]], date: String = "2026-11-14") -> [LocalHour: [String: Double]] {
        Dictionary(uniqueKeysWithValues: byHour.map { (LocalHour(date: date, hour: $0.key), $0.value) })
    }
}

private typealias F = AllowanceFixture

@Suite("Allowance detector: one day")
struct AllowanceDayTests {

    let ctx = AllowanceDetector.DayContext(dayStart: F.dayStart, calendar: F.utcCalendar)

    @Test("the day's reference is the fit made 14 days before the run, spanning the 14 days before that")
    func context() {
        #expect(ctx.day == "2026-11-14")
        #expect(ctx.interval == DateInterval(start: F.dayStart, duration: 86_400))
        // The run is on the 15th: the fit from 14 days earlier is the 1st's,
        // and it spans Oct 18 – Oct 31.
        #expect(ctx.newestFitDay == "2026-11-01")
        #expect(ctx.referenceUntil == "2026-11-01")
        #expect(ctx.referenceFrom == "2026-10-18")
        #expect(ctx.oldestFitDay == "2026-10-18")
        #expect(ctx.costBaselineFrom == "2026-10-31")

        let fits = ["2026-10-17", "2026-10-18", "2026-10-25", "2026-11-01", "2026-11-02", "2026-11-14"].map {
            F.reference([F.opus: 0.05], fittedDay: $0)
        }
        #expect(AllowanceDetector.reference(among: fits, for: ctx)?.fittedDay == "2026-11-01")
        // Missed days fall back to the newest older one, up to four weeks.
        #expect(AllowanceDetector.reference(among: Array(fits.prefix(3)), for: ctx)?.fittedDay == "2026-10-25")
        #expect(AllowanceDetector.reference(among: [fits[0]], for: ctx) == nil)
        // A fit that has already seen the last two weeks is never used.
        #expect(AllowanceDetector.reference(among: Array(fits.suffix(2)), for: ctx) == nil)
    }

    @Test("the prediction: each model at its rate, the pooled rate for one the fit lacks, plus the intercept")
    func prediction() throws {
        let m = AllowanceDetector.meterDay(
            window: F.window("seven_day"),
            hours: F.hours([9: 2.0, 10: 2.5, 11: 0.5]),
            spendByHour: F.spend([9: [F.opus: 20, F.sonnet: 2], 10: [F.opus: 30], 13: [F.opus: 100]]),
            reference: F.reference([F.opus: 0.08], pooled: 0.05, intercept: 0.1))
        // 0.08 × 50 + 0.05 × 2 + 0.1 × 3 watched hours; hour 13 was not watched.
        #expect(abs(m.predicted - 4.4) < 1e-12)
        #expect(m.rise == 5)
        #expect(abs(try #require(m.drift) - (5 / 4.4 - 1)) < 1e-12)
        #expect(m.topModel == F.opus)
        #expect(abs(m.uncoveredShare - 2.0 / 52) < 1e-12)
        #expect(m.mix == .baselined)
        #expect(m.skip == nil)
    }

    @Test("a model cap counts only its own models' spend")
    func capSpend() {
        let cap = F.window("weekly_scoped|Fable|", name: "weekly_fable",
                         counts: SpendMeterFitter.capCounts(modelId: nil, displayName: "Fable"))
        let m = AllowanceDetector.meterDay(window: cap, hours: F.hours([9: 4]),
                                           spendByHour: F.spend([9: [F.opus: 100, F.fable: 10]]),
                                           reference: F.reference([F.fable: 0.4], pooled: 0.4))
        #expect(m.predicted == 4)
        #expect(m.topModel == F.fable)
    }

    @Test("skip rules: under 3 points, over 20% uncovered, no reference, no local prediction")
    func skips() {
        let w = F.window("seven_day")
        func day(rise: Double, spend s: [String: Double], ref: AllowanceDetector.Reference? = F.reference([F.opus: 0.05]))
            -> AllowanceDetector.MeterDay {
            AllowanceDetector.meterDay(window: w, hours: F.hours([9: rise]), spendByHour: F.spend([9: s]), reference: ref)
        }
        #expect(day(rise: 2.99, spend: [F.opus: 60]).skip == .thinRise(2.99))
        #expect(day(rise: 3, spend: [F.opus: 60]).skip == nil)
        // 20% exactly is kept and is a new_model mix; above it is skipped.
        #expect(day(rise: 3, spend: [F.opus: 80, F.sonnet: 20]).skip == nil)
        #expect(day(rise: 3, spend: [F.opus: 80, F.sonnet: 20]).mix == .newModel)
        #expect(day(rise: 3, spend: [F.opus: 79, F.sonnet: 21]).skip == .uncovered(0.21))
        // Under 5% on uncovered models is still baselined.
        #expect(day(rise: 3, spend: [F.opus: 96, F.sonnet: 4]).mix == .baselined)
        #expect(day(rise: 3, spend: [F.opus: 95, F.sonnet: 5]).mix == .newModel)
        #expect(day(rise: 3, spend: [F.opus: 60], ref: nil).skip == .noReference)
        // 3 points with a dollar of spend: the rise came from elsewhere.
        #expect(day(rise: 3, spend: [F.opus: 1]).skip == .noPrediction(0.05))
    }

    @Test("a ratio uses only hours both meters were watched, and a model cap only its clean hours")
    func ratio() throws {
        let week = F.window("seven_day")
        let five = F.window("five_hour", duration: 5 * 3600)
        let cap = F.window("weekly_scoped|Fable|", name: "weekly_fable",
                         counts: SpendMeterFitter.capCounts(modelId: nil, displayName: "Fable"))
        var rise: [String: [LocalHour: HourObservation]] = [:]
        rise["seven_day"] = F.hours([9: 1, 10: 1, 11: 1, 12: 5])
            .merging(F.hours([9: 6, 10: 6], date: "2026-10-20")) { a, _ in a }
        rise["five_hour"] = F.hours([9: 4, 10: 4, 11: 4])
            .merging(F.hours([9: 30, 10: 30], date: "2026-10-20")) { a, _ in a }
        rise["weekly_scoped|Fable|"] = F.hours([9: 2, 10: 2, 11: 2, 12: 2])
        let s = F.spend([9: [F.fable: 95, F.opus: 5], 10: [F.fable: 50, F.opus: 50], 11: [F.fable: 10], 12: [F.fable: 9]])

        let main = AllowanceDetector.ratioDay(numerator: week, denominator: five, rise: rise,
                                              spendByHour: s, ctx: ctx, clean: nil)
        // Hour 12 has no 5-hour observation.
        #expect(main.numerator == 3)
        #expect(main.denominator == 12)
        #expect(main.referenceNumerator == 12)
        #expect(main.referenceDenominator == 60)
        #expect(main.name == "seven_day:five_hour")
        #expect(main.skip == nil)
        #expect(abs(try #require(main.drift) - (0.25 / 0.2 - 1)) < 1e-12)

        let capRatio = AllowanceDetector.ratioDay(numerator: cap, denominator: week, rise: rise,
                                                  spendByHour: s, ctx: ctx, clean: cap.counts)
        // Hours 9 (95% Fable), 11 and 12 (all Fable); not 10 (half Opus).
        #expect(capRatio.numerator == 6)
        #expect(capRatio.denominator == 7)
        #expect(capRatio.name == "weekly_fable:seven_day")
        // No clean reference hours: no drift, though the day is scored.
        #expect(capRatio.referenceRatio == nil)
        #expect(capRatio.drift == nil)
        #expect(capRatio.skip == nil)
    }

    @Test("early resets: a zeroing inside one cycle, and nothing else")
    func earlyResets() {
        let reset = F.at(60)
        func resets(_ readings: [MeterReading]) -> [AllowanceDetector.EarlyReset] {
            AllowanceDetector.earlyResets(window: F.window("seven_day", readings: readings), in: ctx.interval)
        }
        // 54% → 0% with the same reset (jittered): an early reset.
        let zeroed = resets([MeterReading(at: F.at(10), percent: 54, resetsAt: reset),
                             MeterReading(at: F.at(10.1), percent: 0, resetsAt: reset.addingTimeInterval(0.4))])
        #expect(zeroed.count == 1)
        #expect(zeroed.first?.from == 54)
        #expect(zeroed.first?.to == 0)
        // To 1% counts; to 7% is a correction, not a zeroing.
        #expect(resets([MeterReading(at: F.at(10), percent: 12, resetsAt: reset),
                        MeterReading(at: F.at(10.1), percent: 1, resetsAt: reset)]).count == 1)
        #expect(resets([MeterReading(at: F.at(10), percent: 11, resetsAt: reset),
                        MeterReading(at: F.at(10.1), percent: 7, resetsAt: reset)]).isEmpty)
        // A one-point dip is not one.
        #expect(resets([MeterReading(at: F.at(10), percent: 1, resetsAt: reset),
                        MeterReading(at: F.at(10.1), percent: 0, resetsAt: reset)]).isEmpty)
        // An ordinary reset: the next cycle's reset, or none yet.
        #expect(resets([MeterReading(at: F.at(10), percent: 80, resetsAt: reset),
                        MeterReading(at: F.at(10.1), percent: 0, resetsAt: reset.addingTimeInterval(7 * 86_400))]).isEmpty)
        #expect(resets([MeterReading(at: F.at(10), percent: 80, resetsAt: reset),
                        MeterReading(at: F.at(10.1), percent: 0, resetsAt: nil)]).isEmpty)
        // Readings over two hours apart are not a pair.
        #expect(resets([MeterReading(at: F.at(10), percent: 80, resetsAt: reset),
                        MeterReading(at: F.at(12.1), percent: 0, resetsAt: reset)]).isEmpty)
        // The later reading must fall in the day.
        #expect(resets([MeterReading(at: F.at(-0.2), percent: 80, resetsAt: reset),
                        MeterReading(at: F.at(-0.1), percent: 0, resetsAt: reset)]).isEmpty)
    }

    @Test("the cost rate: the day's $ per token against the 14 days before, synthetic rows left out")
    func costRate() throws {
        let rows = [
            AllowanceDetector.DailyUse(date: "2026-10-30", model: F.opus, costUSD: 1000, tokens: 1),
            AllowanceDetector.DailyUse(date: "2026-10-31", model: F.opus, costUSD: 100, tokens: 10_000_000),
            AllowanceDetector.DailyUse(date: "2026-11-13", model: F.sonnet, costUSD: 20, tokens: 10_000_000),
            AllowanceDetector.DailyUse(date: "2026-11-14", model: F.opus, costUSD: 30, tokens: 4_000_000),
            AllowanceDetector.DailyUse(date: "2026-11-14", model: F.sonnet, costUSD: 6, tokens: 2_000_000),
            AllowanceDetector.DailyUse(date: "2026-11-14", model: "<synthetic>", costUSD: 999, tokens: 1),
        ]
        let c = try #require(AllowanceDetector.costRateDay(rows, ctx))
        // $36 / 6M against $120 / 20M: $6 a million both, so no change. The
        // Oct 30 row is outside the 14 days and would have moved it.
        #expect(abs(try #require(c.drift)) < 1e-12)
        #expect(c.topModel == F.opus)
        let pricier = rows.map {
            $0.date == "2026-11-14" && $0.model == F.opus
                ? AllowanceDetector.DailyUse(date: $0.date, model: F.opus, costUSD: 42, tokens: 4_000_000) : $0
        }
        // $48 / 6M = 8 per million against 6: +33%.
        #expect(abs(try #require(AllowanceDetector.costRateDay(pricier, ctx)?.drift) - (8.0 / 6 - 1)) < 1e-12)
        #expect(AllowanceDetector.costRateDay(rows.filter { $0.date != "2026-11-14" }, ctx) == nil)
        #expect(AllowanceDetector.costRateDay(rows.filter { $0.date == "2026-11-14" }, ctx)?.drift == nil)
    }
}

// MARK: - Series across days

@Suite("Allowance detector: series across days")
struct AllowanceSeriesTests {

    /// A day with one weekly meter at `rise` against `predicted` points.
    private func day(_ n: Int, rise: Double, predicted: Double = 20, uncovered: Double = 0,
                     spanStartDay: String = "2026-01-01", reset: Bool = false) -> AllowanceDetector.AccountDay {
        let key = String(format: "2026-03-%02d", n)
        let meter = AllowanceDetector.MeterDay(
            window: "seven_day", name: "seven_day", rise: rise, predicted: predicted,
            uncoveredShare: uncovered, topModel: F.opus,
            reference: F.reference([F.opus: 0.05], spanStartDay: spanStartDay), skip: nil)
        let resets = reset ? [AllowanceDetector.EarlyReset(window: "seven_day", name: "seven_day",
                                                            at: F.dayStart, from: 60, to: 0)] : []
        return AllowanceDetector.AccountDay(day: key, accountId: "acct-a", meters: [meter], ratios: [],
                                            resets: resets, costRate: nil)
    }

    @Test("an early-reset day is logged and sent, but never scored")
    func earlyResetNotScored() {
        var state = AllowanceDetector.State()
        for n in 1...7 { _ = AllowanceDetector.advance(&state, day(n, rise: 20)) }
        let before = state
        let o = AllowanceDetector.advance(&state, day(8, rise: 60, reset: true))
        #expect(state == before)
        #expect(o.alarms.isEmpty)
        #expect(o.lines.contains { $0.contains("early reset today, not scored") })
        #expect(o.lines.contains { $0.contains("early reset 60% → 0%") })
        // Without the reset, the same day is scored.
        _ = AllowanceDetector.advance(&state, day(8, rise: 60))
        #expect(state != before)
    }

    @Test("after a single-meter alarm, relearning waits for a fit whose span starts after it")
    func meterHold() throws {
        var state = AllowanceDetector.State()
        for n in 1...7 { _ = AllowanceDetector.advance(&state, day(n, rise: 20)) }
        var alarmDay: String?
        var n = 8
        // 30% more rise than predicted every day: alarms within a fortnight.
        while alarmDay == nil, n < 28 {
            let o = AllowanceDetector.advance(&state, day(n, rise: 26))
            if let a = o.alarms.first {
                alarmDay = a.day
                #expect(a.perPoint == .less)
                #expect(a.cause == .step)
                #expect(a.window == "seven_day")
                #expect(AllowanceSizeBand(fraction: a.size) == .twentyTo35)
            }
            n += 1
        }
        let fired = try #require(alarmDay)
        let key = AllowanceDetector.meterKey("acct-a", "seven_day")
        #expect(state.series[key]?.holdUntil == fired)
        // Fits that span the old allowance: not learned from.
        let held = AllowanceDetector.advance(&state, day(n, rise: 26, spanStartDay: "2026-03-01"))
        #expect(held.lines.contains { $0.contains("relearning waits") })
        #expect(state.series[key]?.cusum.learning.isEmpty == true)
        // A fit made wholly after the alarm: learning starts again.
        _ = AllowanceDetector.advance(&state, day(n + 1, rise: 26, spanStartDay: fired))
        #expect(state.series[key]?.holdUntil == nil)
        #expect(state.series[key]?.cusum.learning.count == 1)
    }

    @Test("an alarm on a day with a model the fit does not cover is labelled new_model")
    func newModelCause() {
        var state = AllowanceDetector.State()
        for n in 1...7 { _ = AllowanceDetector.advance(&state, day(n, rise: 20)) }
        var cause: AllowanceDetector.Cause?
        for n in 8..<28 where cause == nil {
            cause = AllowanceDetector.advance(&state, day(n, rise: 14, uncovered: 0.12)).alarms.first?.cause
        }
        #expect(cause == .newModel)
    }
}

// MARK: - Telemetry

@Suite("Allowance detector: telemetry")
struct AllowanceTelemetryTests {

    private let label = AllowanceTelemetry.Label(index: 2, plan: "default_claude_max_20x")
    private let account = "0f8e1c2a-4b5d-4e6f-8a9b-1c2d3e4f5a6b"

    /// A day carrying every event, with exact numbers that must not leave.
    private func outcome() -> AllowanceDetector.DayOutcome {
        let ref = F.reference([F.opus: 0.0437], pooled: 0.0391, intercept: 0.0123)
        let meters = [
            AllowanceDetector.MeterDay(window: "seven_day", name: "seven_day", rise: 23.456, predicted: 19.871,
                                       uncoveredShare: 0.0613, topModel: "claude-opus-5-5[1m]",
                                       reference: ref, skip: nil),
            AllowanceDetector.MeterDay(window: "weekly_scoped|Fable|", name: "weekly_fable", rise: 7.77,
                                       predicted: 7.31, uncoveredShare: 0, topModel: "acme-internal-llm",
                                       reference: ref, skip: nil),
            // Skipped: sends nothing.
            AllowanceDetector.MeterDay(window: "five_hour", name: "five_hour", rise: 1.25, predicted: 0.9,
                                       uncoveredShare: 0, topModel: F.opus, reference: ref, skip: .thinRise(1.25)),
        ]
        let ratios = [
            AllowanceDetector.RatioDay(pair: "seven_day:five_hour", name: "seven_day:five_hour",
                                       numerator: 23.456, denominator: 91.234, referenceNumerator: 301.7,
                                       referenceDenominator: 1213.9, windows: ["seven_day", "five_hour"]),
        ]
        let d = AllowanceDetector.AccountDay(
            day: "2026-11-14", accountId: account, meters: meters, ratios: ratios,
            resets: [AllowanceDetector.EarlyReset(window: "seven_day", name: "seven_day",
                                                  at: F.dayStart, from: 67.3, to: 0)],
            costRate: AllowanceDetector.CostRateDay(drift: 0.1789, topModel: F.opus))
        let alarms = [
            AllowanceDetector.Alarm(accountId: account, day: "2026-11-14", window: "seven_day", pair: nil,
                                    direction: .up, size: 0.2345, cause: .newModel),
            AllowanceDetector.Alarm(accountId: account, day: "2026-11-14", window: nil, pair: "seven_day:five_hour",
                                    direction: .down, size: -0.0712, cause: .step),
        ]
        return AllowanceDetector.DayOutcome(account: d, alarms: alarms, lines: [])
    }

    private func props(_ e: AnalyticsEvent) -> [String: Any] {
        AnalyticsPayload.item(e, context: .init(distinctId: "X", appVersion: "1", appBuild: "1",
                                                buildConfig: "release", macOS: "15.0"))["properties"] as! [String: Any]
    }

    @Test("each day sends one event per scored window, pair, alarm, reset and cost rate")
    func events() {
        let events = AllowanceTelemetry.events(outcome(), label: label, at: F.at(12))
        #expect(events.map(\.name) == ["allowance_day", "allowance_day", "allowance_ratio_day",
                                       "allowance_alarm", "allowance_alarm", "allowance_early_reset",
                                       "cost_rate_day"])
        let p = events.map(\.properties)
        #expect(p[0]["window"] == .string("seven_day"))
        // 23.456 / 19.871 − 1 = +18%.
        #expect(p[0]["drift_band"] == .string("10..20"))
        #expect(p[0]["volume_band"] == .string("20-49"))
        #expect(p[0]["top_model"] == .string("claude-opus-5-5"))
        #expect(p[0]["mix"] == .string("new_model"))
        #expect(p[1]["window"] == .string("weekly_fable"))
        #expect(p[1]["top_model"] == .string("other"))
        #expect(p[1]["mix"] == .string("baselined"))
        #expect(p[2]["pair"] == .string("seven_day:five_hour"))
        #expect(p[2]["volume_band"] == .string("20-49"))
        #expect(p[3]["direction"] == .string("less"))
        #expect(p[3]["size_band"] == .string("20-35"))
        #expect(p[3]["cause"] == .string("new_model"))
        #expect(p[3]["series"] == .string("meter"))
        #expect(p[4]["direction"] == .string("more"))
        #expect(p[4]["size_band"] == .string("5-10"))
        #expect(p[4]["pair"] == .string("seven_day:five_hour"))
        #expect(p[4]["window"] == nil)
        #expect(p[5]["from_band"] == .int(60))
        #expect(p[6]["drift_band"] == .string("10..20"))
        for props in p {
            #expect(props["plan"] == .string("default_claude_max_20x"))
            #expect(props["account_index"] == .int(2))
            #expect(props["day"] == .string("2026-11-14"))
        }
        #expect(events.allSatisfy { $0.timestamp == F.at(12) })
    }

    @Test("a seven-day catch-up sends one allowance_day per account and window, and still a mid-catch-up alarm")
    func catchUpIsNotABurst() {
        let base = outcome()
        func day(_ n: Int, alarms: Bool) -> AllowanceDetector.DayOutcome {
            var d = base.account
            d = AllowanceDetector.AccountDay(
                day: String(format: "2026-11-%02d", 8 + n), accountId: d.accountId, meters: d.meters,
                ratios: d.ratios, resets: [], costRate: d.costRate)
            return AllowanceDetector.DayOutcome(account: d, alarms: alarms ? base.alarms : [], lines: [])
        }
        var selector = AllowanceTelemetry.CatchUpSelector()
        var sent: [AnalyticsEvent] = []
        for n in 0..<7 {
            for acct in 1...4 {
                let label = AllowanceTelemetry.Label(index: acct, plan: "default_claude_max_20x")
                // An alarm on day 3 for every account, and again on day 5.
                sent += selector.events(day(n, alarms: n == 2 || n == 4), accountId: "acct-\(acct)",
                                        label: label, at: F.at(12), newest: n == 6)
            }
        }
        let days = sent.filter { $0.name == "allowance_day" }
        #expect(days.count == 4 * 2)   // two scored windows, newest day only, four accounts
        #expect(days.allSatisfy { $0.properties["day"] == .string("2026-11-14") })
        let alarms = sent.filter { $0.name == "allowance_alarm" }
        // The fixture's two alarms (a meter and a ratio), once per account, not again on day 5.
        #expect(alarms.count == 4 * 2)
        #expect(alarms.allSatisfy { $0.properties["day"] == .string("2026-11-10") })
        #expect(sent.filter { $0.name == "cost_rate_day" }.count == 4)
        #expect(sent.count <= 4 * 8)
    }

    @Test("only band words leave: no rate, cost, token count, exact percentage or account id")
    func payloadIsBandsOnly() throws {
        let events = AllowanceTelemetry.events(outcome(), label: label, at: F.at(12))
        let allowedKeys: [String: Set<String>] = [
            "allowance_day": ["window", "drift_band", "drift_pct", "volume_band", "top_model", "mix"],
            "allowance_ratio_day": ["pair", "drift_band", "drift_pct", "volume_band"],
            "allowance_alarm": ["series", "window", "pair", "direction", "size_band", "cause"],
            "allowance_early_reset": ["window", "from_band"],
            "cost_rate_day": ["drift_band", "drift_pct", "top_model"],
        ]
        let common: Set<String> = ["plan", "account_index", "day"]
        let words = Set(AllowanceDriftBand.allCases.map(\.rawValue) + AllowanceVolumeBand.allCases.map(\.rawValue)
            + AllowanceSizeBand.allCases.map(\.rawValue) + AllowanceDetector.Mix.allCases.map(\.rawValue)
            + AllowanceDetector.Cause.allCases.map(\.rawValue) + AllowancePerPoint.allCases.map(\.rawValue)
            + ["seven_day", "five_hour", "weekly_fable", "seven_day:five_hour", "claude-opus-5-5", "other",
               "meter", "ratio", "default_claude_max_20x", "2026-11-14"])
        for e in events {
            let keys = Set(e.properties.keys)
            #expect(keys.isSubset(of: try #require(allowedKeys[e.name]).union(common)), "\(e.name): \(keys)")
            #expect(e.set.isEmpty && e.setOnce.isEmpty)
            for (key, value) in e.properties {
                switch value {
                case .string(let s): #expect(words.contains(s), "\(e.name).\(key) = \(s)")
                case .int(let i):
                    #expect(key == "account_index" || key == "from_band", "\(e.name).\(key) = \(i)")
                    if key == "from_band" { #expect(i % 10 == 0) }
                case .double: #expect(key == "drift_pct", "\(e.name).\(key) = \(value)")
                default: Issue.record("\(e.name).\(key) is not a word or a band: \(value)")
                }
            }
            // The cleaned payload says no more than the event.
            let json = String(decoding: try JSONSerialization.data(withJSONObject: props(e)), as: UTF8.self)
            for leak in ["23.456", "19.871", "0.0437", "0.0391", "91.234", "301.7", "67.3", "0.1789",
                         "0.2345", "7.77", "acme", account, String(account.prefix(8))] {
                #expect(!json.contains(leak), "\(e.name) carries \(leak)")
            }
        }
    }

    @Test("drift_pct is the raw change in percent and agrees with its band")
    func driftPct() throws {
        let events = AllowanceTelemetry.events(outcome(), label: label, at: F.at(12))
        var checked = 0
        for e in events {
            guard case .string(let band)? = e.properties["drift_band"] else { continue }
            guard case .double(let pct)? = e.properties["drift_pct"] else {
                Issue.record("\(e.name) has a band and no drift_pct"); continue
            }
            #expect(AllowanceDriftBand(percent: pct)?.rawValue == band, "\(e.name): \(pct) vs \(band)")
            checked += 1
        }
        #expect(checked == 4)   // two meters' days, one ratio, one cost rate
        #expect(events[0].properties["drift_pct"] == .double((23.456 / 19.871 - 1) * 100))
        let cost = try #require(events.first { $0.name == "cost_rate_day" })
        #expect(cost.properties["drift_pct"] == .double(0.1789 * 100))
    }

    @Test("model words: canonical versioned Claude ids, else other")
    func modelWords() {
        #expect(AllowanceTelemetry.modelWord("claude-opus-5-5[1m]") == "claude-opus-5-5")
        #expect(AllowanceTelemetry.modelWord("claude-haiku-4-5-20251001") == "claude-haiku-4-5")
        #expect(AllowanceTelemetry.modelWord("claude-sonnet-acme-prod") == "other")
        #expect(AllowanceTelemetry.modelWord("gpt-4o") == "other")
        #expect(AllowanceTelemetry.modelWord("/Users/someone/model") == "other")
        #expect(AllowanceTelemetry.modelWord(nil) == "none")
        #expect(AllowanceTelemetry.dayWord("2026-11-14") == "2026-11-14")
        #expect(AllowanceTelemetry.dayWord("2026-11-14T00") == "other")
    }

    @Test("accounts are labelled as the check-in labels them")
    func labels() {
        let l = AllowanceTelemetry.labels([("b", "default_claude_max_5x"), ("a", nil), ("c", "Max 20x!")])
        #expect(l["b"] == AllowanceTelemetry.Label(index: 1, plan: "default_claude_max_5x"))
        #expect(l["a"] == AllowanceTelemetry.Label(index: 2, plan: "unknown"))
        #expect(l["c"] == AllowanceTelemetry.Label(index: 3, plan: "max_20x_"))
    }

    @Test("nothing is sent with Usage data off")
    func usageOff() {
        let events = AllowanceTelemetry.events(outcome(), label: label, at: F.at(12))
        let sink = Recorder()
        #expect(AllowanceTelemetry.send(events, usageAllowed: { false }, emit: sink.record) == 0)
        #expect(sink.events.isEmpty)
        #expect(AllowanceTelemetry.send(events, usageAllowed: { true }, emit: sink.record) == events.count)
        #expect(sink.events.count == events.count)
    }
}

private final class Recorder: Sendable {
    private let box = Mutex<[AnalyticsEvent]>([])
    var events: [AnalyticsEvent] { box.withLock { $0 } }
    func record(_ e: AnalyticsEvent) { box.withLock { $0.append(e) } }
}

// MARK: - Worker

@Suite("Allowance detector: daily job")
struct AllowanceWorkerTests {

    /// The run is on 2026-11-15 at 09:00 UTC, so it measures the 14th.
    private let now = F.dayStart.addingTimeInterval(33 * 3600)

    /// An account with four and a half weeks of Opus work at $15 an hour,
    /// 9–12 and 14–17, read every 10 minutes from 8 to 18; the weekly meter
    /// at 0.05 points a dollar and the 5-hour at 0.2, with 5-hour cycles
    /// turning at 8, 13 and 18 so no spend falls across a reset. On the
    /// last day the weekly meter takes `lastDayWeeklyRate` instead. The
    /// stored fits from 14 days earlier have the old rates.
    private func seed(_ context: ModelContext, lastDayWeeklyRate: Double = 0.05) throws {
        let first = F.dayStart.addingTimeInterval(-31 * 86_400)
        let account = Account(id: "acct-a", organizationId: "acct-a", displayName: "A", isActive: true,
                              firstSeenAt: first, lastSeenAt: first)
        account.rateLimitTier = "default_claude_max_20x"
        context.insert(account)
        let weekAnchor = F.dayStart.addingTimeInterval(-2 * 86_400)   // resets every 7 days from Nov 12
        var weekly = 0.0
        var weekReset = Date.distantPast
        for d in 0...31 {
            let start = first.addingTimeInterval(Double(d) * 86_400)
            let date = TokenSample.formatDate(start, timeZone: F.utc)
            let isLast = date == "2026-11-14"
            for h in [9, 10, 11, 14, 15, 16] {
                context.insert(AccountHourlyAggregate(
                    accountId: "acct-a", date: date, hour: h, model: F.opus,
                    inputTokens: 0, outputTokens: 0, cacheReadTokens: 0,
                    cacheCreation5mTokens: 0, cacheCreation1hTokens: 0, totalCostUSD: 15))
            }
            context.insert(AccountDailyAggregate(
                accountId: "acct-a", date: date, model: F.opus, inputTokens: isLast ? 8_000_000 : 9_000_000,
                outputTokens: 0, cacheReadTokens: 0, cacheCreation5mTokens: 0, cacheCreation1hTokens: 0,
                totalCostUSD: 90))
            var five = 0.0
            for step in 0...60 {
                let t = start.addingTimeInterval(8 * 3600 + Double(step) * 600)
                let hour = 8 + step / 6
                let working = [9, 10, 11, 14, 15, 16].contains(step == 0 ? -1 : 8 + (step - 1) / 6)
                // The weekly cycle containing t.
                let cycles = (t.timeIntervalSince(weekAnchor) / (7 * 86_400)).rounded(.down)
                let reset = weekAnchor.addingTimeInterval((cycles + 1) * 7 * 86_400)
                if reset != weekReset { weekly = 0; weekReset = reset }
                let fiveReset = start.addingTimeInterval(Double(hour < 13 ? 13 : 18) * 3600)
                if step > 0, working {
                    weekly += 15 * (isLast ? lastDayWeeklyRate : 0.05) / 6
                    five += 15 * 0.2 / 6
                }
                if step == 30 { five = 0 }   // 13:00 opens a new 5-hour cycle
                context.insert(RateLimitSample(sampledAt: t, window: "seven_day", usedPercentage: weekly,
                                               resetsAt: reset, source: "oauth", accountId: "acct-a"))
                context.insert(RateLimitSample(sampledAt: t, window: "five_hour", usedPercentage: five,
                                               resetsAt: fiveReset, source: "oauth", accountId: "acct-a"))
            }
        }
        // The fits made on Nov 1 (the reference for the 14th) and on the 14th
        // itself (too new to be one).
        for (fitted, spanStart) in [("2026-11-01", "2026-10-18"), ("2026-11-14", "2026-10-31")] {
            for (key, rate) in [("seven_day", 0.05), ("five_hour", 0.2)] {
                let start = try #require(ISO8601DateFormatter().date(from: spanStart + "T00:00:00Z"))
                let result = SpendMeterFitResult(
                    accountId: "acct-a", window: key, spanStart: start,
                    spanEnd: start.addingTimeInterval(14 * 86_400),
                    modelRates: [F.opus: fitted == "2026-11-01" ? rate : rate * 3], interceptPerHour: 0,
                    pooledRate: rate, r2: 1, rmse: 0, pooledR2: 1, hours: 200, activeHours: 80,
                    totalSpendUSD: 1000, totalRise: 50, unfittedSpendUSD: 0, interceptShare: 0,
                    noSpendRiseShare: 0, method: SpendMeterFitter.method)
                context.insert(SpendMeterFit(result: result, fittedDay: fitted, fittedAt: start))
            }
        }
        try context.save()
    }

    private func store() -> (AllowanceStateStore, () -> Void) {
        let t = TestDefaults(prefix: "allowance")
        return (AllowanceStateStore(defaults: t.defaults), { t.cleanup() })
    }

    private func container() throws -> ModelContainer {
        try ModelContainer(for: Schema(PacerStore.allModelTypes),
                           configurations: ModelConfiguration(isStoredInMemoryOnly: true))
    }

    @Test("measures yesterday against the fit from 14 days earlier, sends bands, and runs once a day")
    func runsOnce() async throws {
        let c = try container()
        try seed(ModelContext(c), lastDayWeeklyRate: 0.0625)
        let (stateStore, cleanup) = store()
        defer { cleanup() }
        let sink = Recorder()
        let worker = AllowanceDetectorWorker(modelContainer: c)

        let report = try #require(try await worker.runIfDue(
            now: now, timeZone: F.utc, stateStore: stateStore, usageAllowed: { true }, emit: sink.record))
        #expect(report.days == ["2026-11-14"])
        let day = try #require(report.outcomes.first?.account)
        let week = try #require(day.meters.first { $0.window == "seven_day" })
        let five = try #require(day.meters.first { $0.window == "five_hour" })
        #expect(abs(week.rise - 5.625) < 1e-9)
        #expect(abs(week.predicted - 4.5) < 1e-9)
        #expect(week.reference?.fittedDay == "2026-11-01")
        #expect(abs(try #require(week.drift) - 0.25) < 1e-9)
        #expect(abs(try #require(five.drift)) < 1e-9)
        let ratio = try #require(day.ratios.first)
        #expect(ratio.name == "seven_day:five_hour")
        #expect(abs(ratio.ratio - 5.625 / 18) < 1e-9)
        #expect(abs(try #require(ratio.referenceRatio) - 0.25) < 1e-9)
        // $90 over 8M tokens against $90 over 9M: +12.5% per token.
        #expect(abs(try #require(day.costRate?.drift) - 0.125) < 1e-9)
        #expect(day.resets.isEmpty)

        let byName = Dictionary(grouping: sink.events, by: \.name)
        #expect(byName["allowance_day"]?.count == 2)
        #expect(byName["allowance_ratio_day"]?.first?.properties["drift_band"] == .string("20..35"))
        #expect(byName["cost_rate_day"]?.first?.properties["drift_band"] == .string("10..20"))
        let weekly = try #require(byName["allowance_day"]?.first { $0.properties["window"] == .string("seven_day") })
        #expect(weekly.properties["drift_band"] == .string("20..35"))
        #expect(weekly.properties["volume_band"] == .string("5-19"))
        #expect(weekly.properties["plan"] == .string("default_claude_max_20x"))
        #expect(weekly.properties["account_index"] == .int(1))
        #expect(report.sent == sink.events.count)

        // The state moved on: the same day again does nothing.
        #expect(stateStore.load().lastDay == "2026-11-14")
        #expect(try await worker.runIfDue(now: now.addingTimeInterval(3600), timeZone: F.utc,
                                          stateStore: stateStore, usageAllowed: { true }, emit: sink.record) == nil)
        #expect(sink.events.count == report.sent)
    }

    @Test("an early fit is never the reference: the newest daily fit before it is (#613)")
    func earlyFitIsNotAReference() async throws {
        let c = try container()
        let context = ModelContext(c)
        try seed(context)
        // Nov 1's rows become early fits, and a daily fit from Oct 31 sits
        // under them.
        for row in try context.fetch(FetchDescriptor<SpendMeterFit>(
            predicate: #Predicate { $0.fittedDay == "2026-11-01" })) {
            row.method = SpendMeterFitter.earlyMethod
            #expect(row.isEarly)
        }
        let start = try #require(ISO8601DateFormatter().date(from: "2026-10-17T00:00:00Z"))
        for (key, rate) in [("seven_day", 0.05), ("five_hour", 0.2)] {
            let result = SpendMeterFitResult(
                accountId: "acct-a", window: key, spanStart: start, spanEnd: start.addingTimeInterval(14 * 86_400),
                modelRates: [F.opus: rate], interceptPerHour: 0, pooledRate: rate, r2: 1, rmse: 0, pooledR2: 1,
                hours: 200, activeHours: 80, totalSpendUSD: 1000, totalRise: 50, unfittedSpendUSD: 0,
                interceptShare: 0, noSpendRiseShare: 0, method: SpendMeterFitter.method)
            let daily = SpendMeterFit(result: result, fittedDay: "2026-10-31", fittedAt: start)
            #expect(!daily.isEarly)
            context.insert(daily)
        }
        try context.save()
        let (stateStore, cleanup) = store()
        defer { cleanup() }
        let report = try #require(try await AllowanceDetectorWorker(modelContainer: c).runIfDue(
            now: now, timeZone: F.utc, stateStore: stateStore, usageAllowed: { false }, emit: Recorder().record))
        let day = try #require(report.outcomes.first?.account)
        #expect(!day.meters.isEmpty)
        for meter in day.meters { #expect(meter.reference?.fittedDay == "2026-10-31") }
    }

    @Test("a new login's first, part-day fit is never the reference either (#613)")
    func partDayFitIsNotAReference() async throws {
        let c = try container()
        let context = ModelContext(c)
        try seed(context)
        // Nov 1's fits were made on a new login's first day: 4 active hours
        // in 20 watched. A settled fit from Oct 31 sits under them.
        for row in try context.fetch(FetchDescriptor<SpendMeterFit>(
            predicate: #Predicate { $0.fittedDay == "2026-11-01" })) {
            row.hours = 20
            row.activeHours = 4
            #expect(!row.isReference && !row.isEarly)
        }
        let start = try #require(ISO8601DateFormatter().date(from: "2026-10-17T00:00:00Z"))
        for (key, rate) in [("seven_day", 0.05), ("five_hour", 0.2)] {
            let result = SpendMeterFitResult(
                accountId: "acct-a", window: key, spanStart: start, spanEnd: start.addingTimeInterval(14 * 86_400),
                modelRates: [F.opus: rate], interceptPerHour: 0, pooledRate: rate, r2: 1, rmse: 0, pooledR2: 1,
                hours: 200, activeHours: 24, totalSpendUSD: 1000, totalRise: 50, unfittedSpendUSD: 0,
                interceptShare: 0, noSpendRiseShare: 0, method: SpendMeterFitter.method)
            let mature = SpendMeterFit(result: result, fittedDay: "2026-10-31", fittedAt: start)
            #expect(mature.isMature && mature.isReference)
            context.insert(mature)
        }
        try context.save()
        let (stateStore, cleanup) = store()
        defer { cleanup() }
        let report = try #require(try await AllowanceDetectorWorker(modelContainer: c).runIfDue(
            now: now, timeZone: F.utc, stateStore: stateStore, usageAllowed: { false }, emit: Recorder().record))
        let day = try #require(report.outcomes.first?.account)
        #expect(!day.meters.isEmpty)
        for meter in day.meters { #expect(meter.reference?.fittedDay == "2026-10-31") }
    }

    @Test("an established quiet window's fit stays a reference: few active hours, two weeks watched (#613)")
    func quietEstablishedFitIsAReference() async throws {
        let c = try container()
        let context = ModelContext(c)
        try seed(context)
        // Nov 1's fits: 200 hours watched, 4 of them active, as a per-model
        // cap or a lightly used login has. Settled, so still the reference.
        for row in try context.fetch(FetchDescriptor<SpendMeterFit>(
            predicate: #Predicate { $0.fittedDay == "2026-11-01" })) {
            row.hours = 200
            row.activeHours = 4
            #expect(row.isReference && !row.isMature)
        }
        try context.save()
        let (stateStore, cleanup) = store()
        defer { cleanup() }
        let report = try #require(try await AllowanceDetectorWorker(modelContainer: c).runIfDue(
            now: now, timeZone: F.utc, stateStore: stateStore, usageAllowed: { false }, emit: Recorder().record))
        let day = try #require(report.outcomes.first?.account)
        #expect(!day.meters.isEmpty)
        for meter in day.meters { #expect(meter.reference?.fittedDay == "2026-11-01") }
    }

    @Test("with Usage data off it still measures and moves on, and sends nothing")
    func usageOffSendsNothing() async throws {
        let c = try container()
        try seed(ModelContext(c))
        let (stateStore, cleanup) = store()
        defer { cleanup() }
        let sink = Recorder()
        let report = try #require(try await AllowanceDetectorWorker(modelContainer: c).runIfDue(
            now: now, timeZone: F.utc, stateStore: stateStore, usageAllowed: { false }, emit: sink.record))
        #expect(!report.events.isEmpty)
        #expect(report.sent == 0)
        #expect(sink.events.isEmpty)
        #expect(stateStore.load().lastDay == "2026-11-14")
    }

    // MARK: plan_rate_day (#624)

    private func addFit(_ c: ModelContainer, day: String, account: String = "acct-a", window: String = "seven_day") throws {
        let context = ModelContext(c)
        let end = try #require(ISO8601DateFormatter().date(from: day + "T00:00:00Z"))
        let result = SpendMeterFitResult(
            accountId: account, window: window, spanStart: end.addingTimeInterval(-14 * 86_400), spanEnd: end,
            modelRates: [F.opus: 0.0512345678, "acme-internal-llm": 0.9, "claude-haiku-4-5": 0.01,
                         "claude-sonnet-5": 0.02, "claude-opus-5": 0.03, "claude-fable-1": 0.04],
            interceptPerHour: 0.1, pooledRate: 0.0498765, r2: 0.93, rmse: 0.2, pooledR2: 0.9, hours: 210,
            activeHours: 85, totalSpendUSD: 1260, totalRise: 62.5, unfittedSpendUSD: 63, interceptShare: 0.1,
            noSpendRiseShare: 0.05, method: SpendMeterFitter.method)
        context.insert(SpendMeterFit(result: result, fittedDay: day, fittedAt: end))
        try context.save()
    }

    @Test("sends one plan_rate_day per account and window with a fit made today, once a day")
    func planRateDay() async throws {
        let c = try container()
        try seed(ModelContext(c))
        try addFit(c, day: "2026-11-15")
        try addFit(c, day: "2026-11-15", window: "five_hour")
        let (stateStore, cleanup) = store()
        defer { cleanup() }
        let sink = Recorder()
        let worker = AllowanceDetectorWorker(modelContainer: c)
        _ = try #require(try await worker.runIfDue(
            now: now, timeZone: F.utc, stateStore: stateStore, usageAllowed: { true }, emit: sink.record))
        let rates = sink.events.filter { $0.name == "plan_rate_day" }
        #expect(rates.count == 2)
        let week = try #require(rates.first { $0.properties["window"] == .string("seven_day") })
        let p = week.properties
        #expect(p["plan"] == .string("default_claude_max_20x"))
        #expect(p["rate_limit_tier"] == .string("default_claude_max_20x"))
        #expect(p["account_index"] == .int(1))
        #expect(p["day"] == .string("2026-11-14"))
        #expect(p["pooled_rate"] == .double(0.0498765))
        #expect(p["r2"] == .double(0.93))
        #expect(p["hours"] == .int(210))
        #expect(p["active_hours"] == .int(85))
        #expect(p["total_spend_usd"] == .double(1260))
        #expect(p["total_rise"] == .double(62.5))
        #expect(p["unfitted_spend_share"] == .double(0.05))
        #expect(p["method"] == .string(SpendMeterFitter.method))
        // Only the opus model has spend; the rest rank by name after it.
        guard case .object(let models)? = p["model_rates"] else { Issue.record("no model_rates"); return }
        #expect(models.count == 5)
        #expect(models[F.opus] == .double(0.0512345678))
        #expect(!models.keys.contains { $0.contains("acme") })

        // Same day again: nothing more.
        let before = sink.events.count
        #expect(try await worker.runIfDue(now: now.addingTimeInterval(3600), timeZone: F.utc,
                                          stateStore: stateStore, usageAllowed: { true }, emit: sink.record) == nil)
        #expect(sink.events.count == before)
    }

    @Test("a fit not made today sends no plan_rate_day, and Usage data off sends nothing")
    func planRateGates() async throws {
        let c = try container()
        try seed(ModelContext(c))   // fits of the 1st and 14th only
        let (stateStore, cleanup) = store()
        defer { cleanup() }
        let sink = Recorder()
        _ = try await AllowanceDetectorWorker(modelContainer: c).runIfDue(
            now: now, timeZone: F.utc, stateStore: stateStore, usageAllowed: { true }, emit: sink.record)
        #expect(!sink.events.contains { $0.name == "plan_rate_day" })

        let c2 = try container()
        try seed(ModelContext(c2))
        try addFit(c2, day: "2026-11-15")
        let (store2, cleanup2) = store()
        defer { cleanup2() }
        let off = Recorder()
        let report = try #require(try await AllowanceDetectorWorker(modelContainer: c2).runIfDue(
            now: now, timeZone: F.utc, stateStore: store2, usageAllowed: { false }, emit: off.record))
        #expect(report.events.contains { $0.name == "plan_rate_day" })
        #expect(off.events.isEmpty)
    }

    @Test("rate_limit_tier: default_claude_<word>[_<n>x], else other")
    func tierAllowList() {
        #expect(PlanRateTelemetry.tierWord("default_claude_max_20x") == "default_claude_max_20x")
        #expect(PlanRateTelemetry.tierWord("default_claude_max_5x") == "default_claude_max_5x")
        #expect(PlanRateTelemetry.tierWord("Default_Claude_Pro") == "default_claude_pro")
        #expect(PlanRateTelemetry.tierWord("default_claude_ai") == "default_claude_ai")
        #expect(PlanRateTelemetry.tierWord("acme_team_secret") == "other")
        #expect(PlanRateTelemetry.tierWord("default_claude_max_20x/Users/someone") == "other")
        #expect(PlanRateTelemetry.tierWord("default_claude_max_20x_extra") == "other")
        #expect(PlanRateTelemetry.tierWord("default_claude_") == "other")
        #expect(PlanRateTelemetry.tierWord("someone@example.com") == "other")
        #expect(PlanRateTelemetry.tierWord(nil) == "other")
    }

    @Test("the plan rate payload carries no account id, email, org or path")
    func planRatePayload() throws {
        let fit = PlanRateTelemetry.Fit(
            window: "weekly_fable", pooledRate: 0.1, r2: 0.5, hours: 10, activeHours: 5, totalSpendUSD: 0,
            totalRise: 1, unfittedSpendUSD: 0, method: "nnls-hourly-v1",
            modelRates: ["/Users/someone/model": 1, "gpt-4o": 2], modelSpend: [:])
        let e = AnalyticsEvent.planRateDay(fit, label: .init(index: 1, plan: "max_20x"), tier: "x@y.com",
                                           day: "2026-11-14", at: F.at(12))
        #expect(e.properties["rate_limit_tier"] == .string("other"))
        #expect(e.properties["unfitted_spend_share"] == .double(0))
        guard case .object(let models)? = e.properties["model_rates"] else { Issue.record("no model_rates"); return }
        #expect(Set(models.keys) == ["other"])
        let payload = AnalyticsPayload.item(e, context: .init(
            distinctId: "X", appVersion: "1", appBuild: "1", buildConfig: "release", macOS: "15.0"))
        let json = String(decoding: try JSONSerialization.data(
            withJSONObject: payload["properties"] as! [String: Any]), as: UTF8.self)
        for leak in ["someone", "y.com", "gpt-4o", "acct-a"] { #expect(!json.contains(leak)) }
    }

    @Test("days away are caught up, a week at most")
    func catchUp() {
        let today = F.utcCalendar.startOfDay(for: now)
        func keys(_ last: String?) -> [String] {
            AllowanceDetectorWorker.dueDays(today: today, lastDay: last, calendar: F.utcCalendar)
                .map { TokenSample.formatDate($0, timeZone: F.utc) }
        }
        #expect(keys(nil) == ["2026-11-14"])
        #expect(keys("2026-11-14").isEmpty)
        #expect(keys("2026-11-12") == ["2026-11-13", "2026-11-14"])
        #expect(keys("2026-10-01") == (8...14).map { String(format: "2026-11-%02d", $0) })
        #expect(keys("2026-11-20").isEmpty)
    }

    @Test("the state survives a round trip, and another version's is dropped")
    func stateRoundTrip() {
        let (stateStore, cleanup) = store()
        defer { cleanup() }
        var state = AllowanceDetector.State()
        state.lastDay = "2026-11-14"
        var s = AllowanceDetector.SeriesState()
        _ = s.cusum.observe(0.1, sigma: 0.1, threshold: 16)
        s.holdUntil = "2026-11-01"
        state.series["acct-a|meter|seven_day"] = s
        stateStore.save(state)
        #expect(stateStore.load() == state)
        state.version = 99
        stateStore.save(state)
        #expect(stateStore.load() == AllowanceDetector.State())
    }
}
