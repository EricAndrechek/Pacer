import Foundation
import PacerCore
import Testing
import PacerTestSandbox
@testable import PacerPace

/// A stop margin that follows a surge (#614). On 2026-12-09 a dozen sessions
/// on one login took its 5-hour window from 73% to 100% in 16 minutes; the
/// gate padded for the half hour's slower rate, said GO at 88% and 91%, and
/// the sessions ran into the hard limit mid-step. Fictional accounts.
@Suite("pace: a stop margin that follows a surge")
struct PaceSurgeMarginTests {

    static func row(_ percent: Double, recent: String? = nil, short: String? = nil, age: String = "0",
                    resets: String = "7200") -> PaceRow {
        PaceRow(account: "acct-0001", identity: "five_hour", label: "5h", model: "", percent: percent,
                resetsIn: resets, hitEta: nil, burn: nil, willHit: "0", recentBurn: recent, sampleAge: age,
                shortBurn: short)
    }

    // MARK: - The margin (#614)

    /// With no surge, the margin is what it was: a short rate at or under the
    /// half hour's changes nothing.
    @Test func aSteadyBurnKeepsItsMargin() {
        // 60%/h over a fresh reading and one poll: 5 points.
        #expect(PaceRules.safeLimit(Self.row(80, recent: "60")) == 95)
        #expect(PaceRules.safeLimit(Self.row(80, recent: "60", short: "60")) == 95)
        #expect(PaceRules.safeLimit(Self.row(80, recent: "60", short: "48")) == 95)
        #expect(PaceRules.burnRate(Self.row(80, recent: "60", short: "48")) == 60)
        // A reading three minutes old pads for those minutes too, as before.
        #expect(PaceRules.safeLimit(Self.row(80, recent: "60", short: "40", age: "180")) == 92)
    }

    /// 2026-12-09 at 88%: the half hour read 33 points in 1,570 s, the last
    /// 10 minutes 15 points in 403 s. Padded for the half hour the gate let
    /// the run on to 93%; padded for the surge it stops here.
    @Test func aSurgePadsMore() {
        let half = String(33.0 / 1570 * 3600), surge = String(15.0 / 403 * 3600)
        #expect(PaceRules.safeLimit(Self.row(88, recent: half)) == 93)
        #expect(PaceRules.safeLimit(Self.row(88, recent: half, short: surge)) == 88)
        #expect(PaceRules.evaluate([Self.row(88, recent: half)], cap: .safe, horizon: 0) == nil)
        #expect(PaceRules.evaluate([Self.row(88, recent: half, short: surge)], cap: .safe, horizon: 0)?.why == "cap")
        // A short rate with no half hour behind it (a Pacer whose half hour
        // could not resolve one) still pads.
        #expect(PaceRules.burnRate(Self.row(88, short: "134")) == 134)
        // So does a live value's padding, by band: a surge is its 60+ band,
        // four minutes of burn there (#631): ⌈70 × 4 / 60⌉ = ⌈4.67⌉ = 5.
        var live = Self.row(88, recent: "30", short: "70")
        live.reading = 87
        live.liveAge = "0"
        #expect(PaceRules.safeLimit(live) == 95)
        live.shortBurn = nil
        #expect(PaceRules.safeLimit(live) == 98)
    }

    /// A GO's "good until" is the headroom to the limit at the burn: a surge
    /// both lowers the limit and climbs to it faster.
    @Test func aSurgeShortensTheGoodUntil() throws {
        // Steady: limit 95, 15 points at 60%/h is 15 minutes.
        let steady = try #require(PaceRules.goExpiry([Self.row(80, recent: "60")], cap: .safe, horizon: 0))
        #expect(abs(steady.seconds - 900) < 0.01)
        #expect(steady.burn == 60)
        // Surging at 120%/h: limit 90, 10 points at 120%/h is 5 minutes.
        let surging = try #require(PaceRules.goExpiry([Self.row(80, recent: "60", short: "120")],
                                                      cap: .safe, horizon: 0))
        #expect(abs(surging.seconds - 300) < 0.01)
        #expect(surging.burn == 120)
        #expect(surging.limit == 90)
    }

    static func metrics(_ ratio: String, recent: String?, short: String?) -> String {
        var text = """
        pacer_rate_limit_used_ratio{account="acct-0001",window="five_hour"} \(ratio)
        pacer_rate_limit_reset_seconds{account="acct-0001",window="five_hour"} 7200
        pacer_rate_limit_sample_age_seconds{account="acct-0001",window="five_hour"} 0
        pacer_account_info{account="acct-0001",name="a",active="true"} 1

        """
        if let recent {
            text += "pacer_rate_limit_recent_burn_percent_per_hour{account=\"acct-0001\",window=\"five_hour\"} \(recent)\n"
        }
        if let short {
            text += "pacer_rate_limit_short_burn_percent_per_hour{account=\"acct-0001\",window=\"five_hour\"} \(short)\n"
        }
        return text
    }

    /// The same through the metrics Pacer serves: the gate reads the series
    /// and pauses, and says how fast the last 10 minutes climbed.
    @Test func theGateReadsTheShortBurnFromPacer() throws {
        let box = try PaceSandbox(metrics: Self.metrics("0.88", recent: "75.67", short: "134"))
        let gate = runPace(box, ["gate"])
        #expect(gate.status == 10, "\(gate.out)")
        #expect(gate.out.contains("5h at 88% >= safe limit 88%"), "\(gate.out)")
        let report = runPace(box, ["report"])
        #expect(report.out.contains("+76%/h now (+134 last 10m)"), "\(report.out)")
        let json = runPace(box, ["json"])
        #expect(json.out.contains("\"shortBurnPercentPerHour\": 134, "), "\(json.out)")
        #expect(json.out.contains("\"safeLimit\": 88"), "\(json.out)")

        // Without it, the reading as before: GO, with the old margin.
        try box.setMetrics(Self.metrics("0.88", recent: "75.67", short: nil))
        let before = runPace(box, ["gate"])
        #expect(before.status == 0, "\(before.out)")
        #expect(before.out.contains("safe limit 5h 93%"), "\(before.out)")
        #expect(!runPace(box, ["json"]).out.contains("shortBurn"))
        #expect(!runPace(box, ["report"]).out.contains("last 10m"))
    }

    /// The GO line's "good until" follows the surge.
    @Test func aGoLineSaysTheSurgeRate() throws {
        let box = try PaceSandbox(metrics: Self.metrics("0.80", recent: "60", short: "120"))
        let gate = runPace(box, ["gate"])
        #expect(gate.status == 0, "\(gate.out)")
        #expect(gate.out.contains("5h reaches its 90% limit in ~5m at 120%/h."), "\(gate.out)")
    }
}
