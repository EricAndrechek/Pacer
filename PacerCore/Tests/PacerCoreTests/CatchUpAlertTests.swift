import Foundation
import Testing
@testable import PacerCore

// #422: a crossing that happened while Pacer was not reading says so, once,
// for the highest threshold. The same jump read minutes apart is an ordinary
// banner.

@Suite("Catch-up alerts")
struct CatchUpAlertTests {

    private let t0 = Date(timeIntervalSince1970: 1_790_000_000)
    private let reset = Date(timeIntervalSince1970: 1_790_500_000)

    /// The banners the real path would post for 40% then 99% read `apart` seconds apart.
    private func banners(apart: TimeInterval) -> [String] {
        var state = AlertCrossingState()
        _ = state.advance("a|seven_day", percent: 40, resetsAt: reset, sampledAt: t0)
        guard let step = state.advance("a|seven_day", percent: 99, resetsAt: reset,
                                       sampledAt: t0.addingTimeInterval(apart)) else { return [] }
        let toPost = RateLimitAlertRules.toPost(
            windowKey: "seven_day", previous: step.previousPercent, current: 99,
            thresholds: [50, 75, 90], resetsAt: reset, notified: { _ in false })
        // Only the highest is posted, as `postThresholdCrossings` does.
        guard let highest = toPost.last else { return [] }
        return [RateLimitAlertRules.thresholdBody(
            label: "7-day", percent: 99, threshold: highest.threshold, estimated: false,
            catchUp: step.catchUp)]
    }

    @Test func aJumpAcrossATwoDayGapPostsOneCatchUpBanner() {
        #expect(banners(apart: 2 * 86400)
                == ["7-day usage reached 99% while Pacer wasn't reading (40%, 2 days ago)."])
    }

    @Test func theSameJumpFiveMinutesApartPostsTheOrdinaryBanner() {
        #expect(banners(apart: 5 * 60) == ["7-day usage hit 99% (threshold 90%)."])
    }

    @Test func theGapEdgeIsTheCoverageDefinition() {
        #expect(banners(apart: ReadingCoverage.maxGap).first?.contains("hit 99%") == true)
        #expect(banners(apart: ReadingCoverage.maxGap + 1).first?.contains("wasn't reading") == true)
    }

    @Test func theAgeIsPlainWords() {
        func earlier(_ s: TimeInterval) -> String? {
            RateLimitAlertRules.CatchUp(previousPercent: 40, previousAt: t0, at: t0.addingTimeInterval(s))?.earlier
        }
        #expect(earlier(45 * 60) == "40%, 45 min ago")
        #expect(earlier(5 * 3600) == "40%, 5 hr ago")
        #expect(earlier(3 * 86400) == "40%, 3 days ago")
    }

    @Test func anEstimateIsNeverACatchUp() {
        let catchUp = RateLimitAlertRules.CatchUp(previousPercent: 40, previousAt: t0,
                                                  at: t0.addingTimeInterval(86400))
        #expect(RateLimitAlertRules.thresholdBody(label: "7-day", percent: 99, threshold: 90,
                                                  estimated: true, catchUp: catchUp)
                == "7-day usage is estimated at 99% (threshold 90%).")
    }

    /// The unit follows the rounded count, so no count reaches the next
    /// unit's threshold.
    @Test func theAgeNeverReadsAsTheNextUnitsThreshold() {
        typealias C = RateLimitAlertRules.CatchUp
        #expect(C.age(10) == "1 min ago")
        #expect(C.age(29) == "1 min ago")
        #expect(C.age(59 * 60) == "59 min ago")
        #expect(C.age(59 * 60 + 29) == "59 min ago")
        #expect(C.age(59 * 60 + 30) == "1 hr ago")
        #expect(C.age(3599) == "1 hr ago")
        #expect(C.age(3600) == "1 hr ago")
        #expect(C.age(90 * 60) == "2 hr ago")
        #expect(C.age(47 * 3600 + 1799) == "47 hr ago")
        #expect(C.age(47 * 3600 + 1800) == "2 days ago")
        #expect(C.age(48 * 3600) == "2 days ago")
        #expect(C.age(3 * 86400) == "3 days ago")
    }
}
