import Foundation
import Testing
@testable import PacerCore

@Suite("LaneStallCause (#500)")
struct LaneStallCauseTests {
    private let now = Date(timeIntervalSince1970: 1_800_000_000)

    private func lane(_ id: String, cooldown: TimeInterval?, refused: String? = nil,
                      backoff: Bool = false) -> TokenLaneStatus {
        TokenLaneStatus(
            id: id, source: .keychain, organizationId: nil, account: .primary,
            expiresAt: nil, lastPolledAt: nil,
            cooldownUntil: cooldown.map { now.addingTimeInterval($0) },
            consecutiveFailures: 1, priority: 0, accountKey: nil,
            refusedReason: refused, inRefusalBackoff: backoff)
    }

    @Test func refusedAndBackedOffSaysRefusedWithTheNextTry() {
        let lanes = [lane("a", cooldown: 3_600, backoff: true),
                     lane("b", cooldown: 7_200, refused: "x")]
        #expect(LaneStallCause.decide(lanes: lanes, now: now)
                == .refused(retryAt: now.addingTimeInterval(3_600)))
    }

    @Test func plainRateLimitingStaysRateLimited() {
        let lanes = [lane("a", cooldown: 300), lane("b", cooldown: 600)]
        #expect(LaneStallCause.decide(lanes: lanes, now: now)
                == .coolingDown(retryAt: now.addingTimeInterval(300)))
    }

    @Test func switcherCoveredLaneHasNoBackoffFlagSoItReadsAsCooling() {
        // Switcher data lifts the backoff: the flag is gone, ordinary cooling stays.
        let lanes = [lane("a", cooldown: 900, backoff: false)]
        #expect(LaneStallCause.decide(lanes: lanes, now: now)
                == .coolingDown(retryAt: now.addingTimeInterval(900)))
    }

    @Test func oneLaneCoolingForAnotherReasonKeepsTheOldWording() {
        let lanes = [lane("a", cooldown: 3_600, backoff: true), lane("b", cooldown: 120)]
        #expect(LaneStallCause.decide(lanes: lanes, now: now)
                == .coolingDown(retryAt: now.addingTimeInterval(120)))
    }

    @Test func nothingWaitingIsNil() {
        let lanes = [lane("a", cooldown: -5, backoff: true), lane("b", cooldown: nil)]
        #expect(LaneStallCause.decide(lanes: lanes, now: now) == nil)
    }
}
