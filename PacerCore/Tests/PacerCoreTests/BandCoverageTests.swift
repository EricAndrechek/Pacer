import Foundation
import Testing
@testable import PacerCore

/// `forecast.band_coverage`: of the pick's graded outcomes, the share inside
/// the band the engine would have shown then, calibrated walk-forward on the
/// cycles before (`UsageIntelligenceEngine.bandCoverage`).
@Suite("Band coverage")
struct BandCoverageTests {
    static let fiveHours: TimeInterval = 5 * 3600
    static let grading = EngineSelfEval.rlGrading
    static let cut = 0.55
    static let start = Date(timeIntervalSince1970: 1_790_000_000)

    /// One outcome per cycle at one band cut, the model forecasting 50 and
    /// the outcome `50 + residual`.
    static func records(_ residuals: [Double], method: String = "m") -> [EngineSelfEval.Record] {
        residuals.enumerated().map { i, r in
            let reset = start.addingTimeInterval(Double(i) * 6 * 3600)
            return EngineSelfEval.Record(method: method, bucket: grading.bucket(cut),
                                         periodKey: EngineSelfEval.periodKeyRL(reset), predicted: 50, truth: 50 + r)
        }
    }

    static func coverage(_ records: [EngineSelfEval.Record], spanStart: String? = nil) -> [BandCoverage] {
        UsageIntelligenceEngine.bandCoverage(records: records, method: "m", duration: fiveHours,
                                             calendar: Calendar(identifier: .gregorian), grading: grading,
                                             spanStart: spanStart)
    }

    /// By hand. Fewer than ten cycles, so every stratum is too thin and the
    /// pooled calibrator draws; fewer than `conformalBlockMinCycles`, so each
    /// cycle counts its one residual. A band needs eight residuals, so only
    /// the 9th and 10th cycles are checked.
    /// - 9th, against [-4 -3 -2 -1 1 2 3 4] (n = 8): the 80% band takes ranks
    ///   ⌈9·0.1⌉ = 1 and ⌈9·0.9⌉ = 9 → 8, so 50 + [-4, 4]; the 50% band ranks
    ///   ⌈9·0.25⌉ = 3 and ⌈9·0.75⌉ = 7, so 50 + [-2, 3]. Its outcome, +3.5, is
    ///   inside the first and outside the second.
    /// - 10th, against those and 3.5 (n = 9): 80% ranks 1 and 9, 50 + [-4, 4];
    ///   50% ranks 3 and 8, 50 + [-2, 3.5]. Its outcome, -5, is outside both.
    @Test func aHandComputedCase() {
        let rs: [Double] = [-4, -3, -2, -1, 1, 2, 3, 4, 3.5, -5]
        let all = Self.coverage(Self.records(rs))
        #expect(all == [BandCoverage(level: 0.8, inside: 1, total: 2), BandCoverage(level: 0.5, inside: 0, total: 2)])
        #expect(all.first?.share == 0.5)
        #expect(all.map(\.levelName) == ["80", "50"])

        // Over a span from the 10th cycle: only its outcome, still against
        // the band the nine before it calibrate.
        let tenth = EngineSelfEval.periodKeyRL(Self.start.addingTimeInterval(9 * 6 * 3600))
        #expect(Self.coverage(Self.records(rs), spanStart: tenth)
                == [BandCoverage(level: 0.8, inside: 0, total: 1), BandCoverage(level: 0.5, inside: 0, total: 1)])

        // Another model's rows, and a cut no band is made at, change nothing.
        var mixed = Self.records(rs) + Self.records(rs.map { -$0 }, method: "other")
        mixed.append(EngineSelfEval.Record(method: "m", bucket: Self.grading.bucket(0.1),
                                           periodKey: EngineSelfEval.periodKeyRL(Self.start), predicted: 0, truth: 90))
        #expect(Self.coverage(mixed) == all)
    }

    /// No outcome with a band to check (too few cycles before any), nothing
    /// to send: the check-in sends one series per entry.
    @Test func nothingWithoutGradedBands() {
        #expect(Self.coverage(Self.records([-4, -3, -2, -1, 1, 2, 3, 4])).isEmpty)
        #expect(Self.coverage([]).isEmpty)
    }
}
