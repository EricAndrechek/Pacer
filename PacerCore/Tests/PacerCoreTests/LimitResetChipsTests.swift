import AppKit
import Foundation
import SwiftUI
import Testing
@testable import PacerCore
@testable import PacerUI

/// The words on an account's limit-resets chip and in its hover (#594).
@Suite struct LimitResetChipsTests {

    private static let now = Date(timeIntervalSince1970: 1_900_000_000)

    private static func grant(_ kind: LimitResetStatus.Kind, left: Int, endsIn: TimeInterval? = nil,
                              paused: Bool = false) -> LimitResetStatus.Grant {
        LimitResetStatus.Grant(kind: kind, left: left, total: left,
                               endsAt: endsIn.map { now.addingTimeInterval($0) },
                               usableNow: false, paused: paused)
    }

    private static func status(_ grants: [LimitResetStatus.Grant], eligible: Bool = true,
                               readAt: Date = now) -> LimitResetStatus {
        LimitResetStatus(grants: grants, cooldownUntil: nil, eligible: eligible,
                         ineligibleReason: nil, readAt: readAt)
    }

    @Test("one limit reset, two limit resets")
    func pluralisation() {
        #expect(PacerLimitResets.countText(1) == "1 limit reset")
        #expect(PacerLimitResets.countText(2) == "2 limit resets")
        #expect(PacerLimitResets.countText(11) == "11 limit resets")
    }

    @Test("each kind by Anthropic's name for what it refills")
    func kindNames() {
        #expect(PacerLimitResets.name(.session) == "5-hour limit reset")
        #expect(PacerLimitResets.name(.weekly) == "Weekly limit reset")
        #expect(PacerLimitResets.name(.fable) == "Fable limit reset")
        #expect(PacerLimitResets.name(.full) == "Full limit reset")
    }

    @Test("the hover: a line per kind held, how many are left, and when they lapse")
    func hoverLines() {
        let inTwoDays = Self.now.addingTimeInterval(2 * 86400)
        let inAMonth = Self.now.addingTimeInterval(30 * 86400)
        let status = Self.status([
            Self.grant(.fable, left: 1, endsIn: 30 * 86400),
            Self.grant(.weekly, left: 1, endsIn: 2 * 86400),
            Self.grant(.session, left: 2),
            Self.grant(.full, left: 1, paused: true),
        ])
        // Claude Code's order, whatever order the server listed them in. A
        // weekday names a day inside the coming week; a date, one beyond it.
        #expect(PacerLimitResets.helpLines(status, now: Self.now) == [
            "5-hour limit reset · 2 left",
            "Weekly limit reset · 1 left · use by \(pacerWeekdayClock(inTwoDays))",
            "Fable limit reset · 1 left · use by \(pacerMonthDay(inAMonth))",
        ])
        #expect(PacerLimitResets.useByText(Self.now.addingTimeInterval(7 * 86400 - 1), now: Self.now)
                == pacerWeekdayClock(Self.now.addingTimeInterval(7 * 86400 - 1)))
        #expect(PacerLimitResets.useByText(Self.now.addingTimeInterval(7 * 86400), now: Self.now)
                == pacerMonthDay(Self.now.addingTimeInterval(7 * 86400)))
        // Two grants of one kind are one line, lapsing when the first does.
        let twice = Self.status([
            Self.grant(.weekly, left: 1, endsIn: 3 * 86400), Self.grant(.weekly, left: 2, endsIn: 86400),
        ])
        #expect(PacerLimitResets.helpLines(twice, now: Self.now)
                == ["Weekly limit reset · 3 left · use by \(pacerWeekdayClock(Self.now.addingTimeInterval(86400)))"])
    }

    @Test("the chip's number is the resets held, across kinds")
    func chipCount() {
        let status = Self.status([Self.grant(.weekly, left: 1), Self.grant(.fable, left: 1)])
        #expect(PacerLimitResets.countText(status.heldCount(at: Self.now)) == "2 limit resets")
    }

    @MainActor
    @Test("the chip draws only for a status that holds a reset; otherwise nothing at all")
    func chipDrawsOnlyWhenHeld() {
        func width(_ status: LimitResetStatus, at now: Date = Self.now) -> CGFloat {
            NSHostingView(rootView: PacerLimitResetsChip(status: status, now: now)).fittingSize.width
        }
        #expect(width(Self.status([Self.grant(.weekly, left: 1)])) > 40)
        // Nothing left, paused, lapsed, not eligible, or not read for a day.
        #expect(width(Self.status([Self.grant(.weekly, left: 0)])) == 0)
        #expect(width(Self.status([Self.grant(.weekly, left: 1, paused: true)])) == 0)
        #expect(width(Self.status([Self.grant(.weekly, left: 1, endsIn: -60)])) == 0)
        #expect(width(Self.status([Self.grant(.weekly, left: 1)], eligible: false)) == 0)
        #expect(width(Self.status([Self.grant(.weekly, left: 1)]),
                      at: Self.now.addingTimeInterval(86_401)) == 0)
        #expect(width(Self.status([])) == 0)
    }

    @Test("a status read before the account's newest used reset is not shown")
    func aStatusFromBeforeAUseIsStale() {
        let status = Self.status([Self.grant(.weekly, left: 2)])
        #expect(status.wasRead(after: nil))
        #expect(status.wasRead(after: Self.now.addingTimeInterval(-60)))
        #expect(status.wasRead(after: Self.now))
        #expect(!status.wasRead(after: Self.now.addingTimeInterval(60)))
    }
}
