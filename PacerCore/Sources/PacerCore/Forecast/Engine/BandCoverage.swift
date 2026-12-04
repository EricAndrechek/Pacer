import Foundation

/// How often a window's outcome landed inside the band the engine showed, at
/// one nominal level: the daily check-in's `forecast.band_coverage`. An 80%
/// band that holds the outcome 60% of the time is too narrow; one that holds
/// it 98% of the time is wider than it needs to be.
public struct BandCoverage: Sendable, Equatable {
    /// The band's nominal level (0.8, 0.5).
    public let level: Double
    /// Graded outcomes inside the band, of those a band was shown for.
    public let inside: Int
    public let total: Int

    public var share: Double { total > 0 ? Double(inside) / Double(total) : 0 }
    /// The level as the attribute names it: `80`, `50`.
    public var levelName: String { String(Int((level * 100).rounded())) }
}

extension UsageIntelligenceEngine {
    /// The levels the rate-limit outlook shows (`rateLimitOutlook`:
    /// `interval80`, `interval50`).
    static let rlBandLevels: [Double] = [0.8, 0.5]

    /// Of `method`'s graded outcomes in cycles from `spanStart` on, at the cuts
    /// the bands are made at (`isBandCut`), the share inside the band the
    /// engine would have shown then: calibrated, as `stratifiedRLCalibrators`
    /// does, on the same model's residuals from the cycles before only (walk
    /// forward), so no outcome is inside its own band's calibration. An outcome
    /// with no band then (fewer than `EngineParams.conformalMinResiduals`
    /// residuals) is not counted. The band's clamp to [meter, 100]
    /// (`clampPct`) changes no outcome's membership (it is never below the
    /// meter or above 100), so it is left out.
    static func bandCoverage(records: [EngineSelfEval.Record], method: String, duration: TimeInterval,
                             calendar: Calendar, grading: EngineSelfEval.RLGrading, spanStart: String?,
                             levels: [Double] = rlBandLevels) -> [BandCoverage] {
        struct Case { let cut: Double; let cycleStart: Date; let predicted: Double; let truth: Double }
        var byPeriod: [String: [Double: Case]] = [:]
        for r in records where r.method == method && r.truth > 0 && grading.contains(bucket: r.bucket) {
            guard let cf = EngineSelfEval.rlCutFraction(r.bucket), isBandCut(cf),
                  let reset = EngineSelfEval.periodDateRL(r.periodKey) else { continue }
            byPeriod[r.periodKey, default: [:]][cf] = Case(cut: cf, cycleStart: reset.addingTimeInterval(-duration),
                                                          predicted: r.predicted, truth: r.truth)
        }
        let minResiduals = EngineParams.current.conformalMinResiduals
        var inside = [Int](repeating: 0, count: levels.count), total = inside
        var earlier: [String: [Double: (cycleStart: Date, residual: Double)]] = [:]
        for period in byPeriod.keys.sorted() {
            let cases = byPeriod[period]!.values.sorted { $0.cut < $1.cut }
            if spanStart.map({ period >= $0 }) ?? true, !earlier.isEmpty {
                let calibrators = rlCalibrators(cases: earlier, calendar: calendar)
                for c in cases {
                    let key = rlStratum(cutFraction: c.cut, cycleStart: c.cycleStart, calendar: calendar)
                    guard let calibrator = calibrators[key] ?? calibrators["pooled"] else { continue }
                    for (i, level) in levels.enumerated() {
                        guard let band = calibrator.interval(around: c.predicted, level: level,
                                                             minResiduals: minResiduals) else { continue }
                        total[i] += 1
                        if band.contains(c.truth) { inside[i] += 1 }
                    }
                }
            }
            for c in cases { earlier[period, default: [:]][c.cut] = (c.cycleStart, c.truth - c.predicted) }
        }
        return levels.indices.filter { total[$0] > 0 }
            .map { BandCoverage(level: levels[$0], inside: inside[$0], total: total[$0]) }
    }
}
