import Foundation
import SwiftData
import Testing
@testable import PacerCore
@testable import PacerUI

/// A used limit reset, found in stored readings (#594): the meter falling
/// to about zero mid-cycle with the reset time unchanged.
@Suite struct LimitResetUseTests {

    typealias Reading = LimitResetUse.Reading

    private static let week: TimeInterval = 7 * 86400
    /// Mid-cycle: the week resets three days on.
    private static let now = Date(timeIntervalSince1970: 1_900_000_000)
    private static let resets = now.addingTimeInterval(3 * 86400)

    /// A reading `minutes` after `now`'s start of story, with the server's
    /// usual jitter on the reset time (correctness rule 9): never the same
    /// instant twice.
    private static func reading(_ minutes: Double, _ percent: Double,
                                resets: Date? = LimitResetUseTests.resets,
                                jitter: Double? = nil) -> Reading {
        let at = now.addingTimeInterval(minutes * 60)
        let wobble = jitter ?? (minutes.truncatingRemainder(dividingBy: 7) - 3) * 0.137
        return Reading(at: at, percent: percent, resetsAt: resets.map { $0.addingTimeInterval(wobble) })
    }

    private static func detect(_ readings: [Reading]) -> [LimitResetUse] {
        LimitResetUse.detect(in: readings, duration: week)
    }

    // MARK: - One window

    @Test("a fall from a real level to zero mid-cycle, reset time unchanged, is a use")
    func aUse() {
        let uses = Self.detect([
            Self.reading(0, 97), Self.reading(5, 100), Self.reading(10, 100),
            Self.reading(15, 0), Self.reading(20, 1), Self.reading(25, 3),
        ])
        #expect(uses == [LimitResetUse(at: Self.now.addingTimeInterval(15 * 60),
                                       topAt: Self.now.addingTimeInterval(10 * 60), droppedFrom: 100)])
    }

    @Test("the reset time jitters between polls and the fall is still found (rule 9)")
    func jitterIsNotAnotherCycle() {
        // Every reading a different reset instant, up to 0.4 s either way.
        let readings = [
            Self.reading(0, 80, jitter: -0.4), Self.reading(5, 80, jitter: 0.31),
            Self.reading(10, 0, jitter: -0.07), Self.reading(15, 0, jitter: 0.4),
        ]
        #expect(Set(readings.compactMap(\.resetsAt)).count == 4)
        #expect(Self.detect(readings).map(\.droppedFrom) == [80])
    }

    @Test("the newest reading alone is never a use: the next one has to stay down")
    func needsTheNextReading() {
        let fall = [Self.reading(0, 60), Self.reading(5, 60), Self.reading(10, 0)]
        #expect(Self.detect(fall).isEmpty)
        #expect(Self.detect(fall + [Self.reading(15, 0)]).count == 1)
    }

    @Test("one reading out of step, corrected by the next, is not a use")
    func aBadReadingIsNotAUse() {
        #expect(Self.detect([
            Self.reading(0, 88), Self.reading(5, 0), Self.reading(10, 88), Self.reading(15, 89),
        ]).isEmpty)
        // A client that is behind puts the old level back once; the fall
        // that holds is the use.
        let uses = Self.detect([
            Self.reading(0, 88), Self.reading(5, 0), Self.reading(6, 88),
            Self.reading(10, 0), Self.reading(15, 1),
        ])
        #expect(uses.map(\.at) == [Self.now.addingTimeInterval(10 * 60)])
    }

    @Test("a cycle boundary is not a use")
    func aRolloverIsNotAUse() {
        // The window runs out: the next reading is zero under the next
        // week's reset time.
        let end = Self.now.addingTimeInterval(20 * 60)
        let next = end.addingTimeInterval(Self.week)
        #expect(Self.detect([
            Self.reading(0, 95, resets: end), Self.reading(10, 96, resets: end),
            Self.reading(21, 0, resets: next), Self.reading(26, 0, resets: next),
        ]).isEmpty)
        // Zero with no reset time yet (the window has not re-anchored).
        #expect(Self.detect([
            Self.reading(0, 95, resets: end), Self.reading(10, 96, resets: end),
            Self.reading(21, 0, resets: nil), Self.reading(26, 0, resets: nil),
        ]).isEmpty)
        // Zero still carrying the old reset time, now past.
        #expect(Self.detect([
            Self.reading(0, 95, resets: end), Self.reading(10, 96, resets: end),
            Self.reading(21, 0, resets: end), Self.reading(26, 0, resets: end),
        ]).isEmpty)
    }

    @Test("not from a low level, and not to a level that is not zero")
    func thresholds() {
        #expect(Self.detect([Self.reading(0, 9), Self.reading(5, 0), Self.reading(10, 0)]).isEmpty)
        #expect(Self.detect([Self.reading(0, 10), Self.reading(5, 1), Self.reading(10, 1)]).count == 1)
        #expect(Self.detect([Self.reading(0, 90), Self.reading(5, 2), Self.reading(10, 2)]).isEmpty)
        #expect(Self.detect([Self.reading(0, 90), Self.reading(5, 60), Self.reading(10, 60)]).isEmpty)
        // Too few readings to say anything.
        #expect(Self.detect([Self.reading(0, 90), Self.reading(5, 0)]).isEmpty)
        #expect(Self.detect([]).isEmpty)
    }

    @Test("falls within the hour are one use; a day apart they are two")
    func merging() {
        let twice = Self.detect([
            Self.reading(0, 90), Self.reading(5, 0), Self.reading(10, 0), Self.reading(15, 40),
            Self.reading(20, 0), Self.reading(25, 0),
        ])
        #expect(twice.map(\.droppedFrom) == [90])
        let apart = Self.detect([
            Self.reading(0, 90), Self.reading(5, 0), Self.reading(10, 0),
            Self.reading(1440, 70), Self.reading(1445, 0), Self.reading(1450, 0),
        ])
        #expect(apart.map(\.droppedFrom) == [90, 70])
    }

    // MARK: - Several accounts, several windows

    private static func use(_ minutes: Double, from: Double = 100, shared: Bool = false) -> LimitResetUse {
        LimitResetUse(at: now.addingTimeInterval(minutes * 60),
                      topAt: now.addingTimeInterval(minutes * 60 - 60), droppedFrom: from, isShared: shared)
    }

    @Test("a fall another account had within the hour is Anthropic's, not a use")
    func shared() {
        let uses = [Self.use(0), Self.use(600)]
        #expect(LimitResetUse.marking(uses, sharedWith: []).map(\.isShared) == [false, false])
        let near = Self.now.addingTimeInterval(-59 * 60)
        #expect(LimitResetUse.marking(uses, sharedWith: [near]).map(\.isShared) == [true, false])
        let far = Self.now.addingTimeInterval(-61 * 60)
        #expect(LimitResetUse.marking(uses, sharedWith: [far]).map(\.isShared) == [false, false])
        // Marking again with nothing elsewhere takes the mark back off.
        let marked = LimitResetUse.marking(uses, sharedWith: [near])
        #expect(LimitResetUse.marking(marked, sharedWith: []).map(\.isShared) == [false, false])
    }

    @Test("one window says it for a use: the one that fell furthest, the earlier on a tie")
    func oneWindowSpeaks() {
        let at = Self.now
        // 5-hour untouched; 7-day from 100; a model's weekly window from 30.
        #expect(LimitResetUse.chipTimes([[], [Self.use(0)], [Self.use(1, from: 30)]])
                == [nil, at, nil])
        // A full reset from the same level on both: the first column.
        #expect(LimitResetUse.chipTimes([[Self.use(1)], [Self.use(0)]])
                == [at.addingTimeInterval(60), nil])
        // A shared reset is said too: the chip does not claim whose it was.
        #expect(LimitResetUse.chipTimes([[Self.use(0, shared: true)], [Self.use(0, shared: true)]])
                == [at, nil])
        // Two uses a day apart in one window: its newest.
        #expect(LimitResetUse.chipTimes([[Self.use(0), Self.use(1440, from: 60)]])
                == [at.addingTimeInterval(1440 * 60)])
        // Two uses a day apart, each furthest in a different window.
        #expect(LimitResetUse.chipTimes([[Self.use(0)], [Self.use(1, from: 20), Self.use(1440, from: 80)]])
                == [at, at.addingTimeInterval(1440 * 60)])
        #expect(LimitResetUse.chipTimes([]).isEmpty)
    }

    // MARK: - In the pace card's reduction

    /// One account's 7-day readings every five minutes for two days up to
    /// `now`, newest first as the card loads them: climbing to 100, with a
    /// fall to zero `fallMinutesAgo` back when given.
    private static func fixed(fallMinutesAgo: Double?) -> [LimitSamplePoint] {
        var out: [LimitSamplePoint] = []
        var level = 40.0
        var minutes = -2880.0
        while minutes <= 0 {
            if let fall = fallMinutesAgo, minutes == -fall { level = 0 }
            let wobble = (minutes.truncatingRemainder(dividingBy: 11)) * 0.03
            out.append(LimitSamplePoint(
                sampledAt: now.addingTimeInterval(minutes * 60), window: RateLimitWindowName.sevenDay,
                usedPercentage: level, resetsAt: resets.addingTimeInterval(wobble)))
            level = min(100, level + 0.5)
            minutes += 5
        }
        return out.reversed()
    }

    private static func prep(fallMinutesAgo: Double?) -> PaceSeriesPrep {
        PaceSeriesPrep.prepare(fixed: fixed(fallMinutesAgo: fallMinutesAgo), scoped: [], windows: [], now: now)
    }

    @Test("the window that fell gets a ring at the top of the fall and says when")
    func theCardMarksAUse() throws {
        let prep = Self.prep(fallMinutesAgo: 600)
        let fellAt = Self.now.addingTimeInterval(-600 * 60)
        #expect(prep.sevenDay.resetUses.map(\.at) == [fellAt])
        #expect(prep.sevenDay.resetUses.first?.droppedFrom == 100)
        #expect(prep.sevenDay.resetEarlyAt == fellAt)
        #expect(prep.fiveHour.resetUses.isEmpty)
        // The line itself is the one the share image draws: no ring until
        // the dashboard layers it on.
        let base = try #require(prep.sevenDay.baseChart)
        #expect(base.resetUses.isEmpty)
        let marked = base.withResetUses(prep.sevenDay.resetUses)
        #expect(marked.resetUses == [.init(time: fellAt.addingTimeInterval(-300), value: 100)])
        #expect(marked.points == base.points)
        // And it survives the forecast and the live value being layered on.
        let projected = marked.withProjection([.init(time: Self.now, value: 50)], crossesFullAt: nil, claimed: false)
        #expect(projected.resetUses == marked.resetUses)
    }

    @Test("no fall, no mark; the reduction is what it was")
    func noUseNoMark() {
        let prep = Self.prep(fallMinutesAgo: nil)
        #expect(prep.sevenDay.resetUses.isEmpty)
        #expect(prep.sevenDay.resetEarlyAt == nil)
        #expect(prep.resetUseTimes.isEmpty)
        #expect(prep.resolvingResetUses(sharedWith: [Self.now]) == prep)
    }

    @Test("only the current cycle: a fall before the last rollover draws nothing")
    func onlyTheCurrentCycle() {
        // The same story, a week earlier, then this week's readings on top.
        let lastWeek = Self.fixed(fallMinutesAgo: 600).map {
            LimitSamplePoint(sampledAt: $0.sampledAt.addingTimeInterval(-Self.week), window: $0.window,
                             usedPercentage: $0.usedPercentage,
                             resetsAt: $0.resetsAt?.addingTimeInterval(-Self.week))
        }
        let thisWeek = Self.fixed(fallMinutesAgo: nil)
        let prep = PaceSeriesPrep.prepare(fixed: thisWeek + lastWeek, scoped: [], windows: [], now: Self.now)
        #expect(prep.sevenDay.resetUses.isEmpty)
    }

    @Test("several accounts falling within the hour: rings, and the chip says it as well")
    func severalAccountsAtOnce() {
        let a = Self.prep(fallMinutesAgo: 600)
        let b = Self.prep(fallMinutesAgo: 585)
        let quiet = Self.prep(fallMinutesAgo: nil)
        let together = PaceSeriesPrep.resolvingResetUses([a, b, quiet])
        #expect(together[0].sevenDay.resetUses.map(\.isShared) == [true])
        #expect(together[1].sevenDay.resetUses.map(\.isShared) == [true])
        #expect(together[0].sevenDay.resetEarlyAt == Self.now.addingTimeInterval(-600 * 60))
        #expect(together[1].sevenDay.resetEarlyAt == Self.now.addingTimeInterval(-585 * 60))
        #expect(together[2] == quiet)
        // One account alone: its own use.
        let alone = PaceSeriesPrep.resolvingResetUses([a, quiet])
        #expect(alone[0].sevenDay.resetEarlyAt == Self.now.addingTimeInterval(-600 * 60))
        // Two accounts a day apart: each its own.
        let apart = PaceSeriesPrep.resolvingResetUses([a, Self.prep(fallMinutesAgo: 2040)])
        #expect(apart.allSatisfy { $0.sevenDay.resetEarlyAt != nil })
        // An account that is not loaded fell too: the same answer.
        let elsewhere = PaceSeriesPrep.resolvingResetUses(
            [a], elsewhere: [Self.now.addingTimeInterval(-590 * 60)])
        #expect(elsewhere[0].sevenDay.resetUses.map(\.isShared) == [true])
        #expect(elsewhere[0].sevenDay.resetEarlyAt == Self.now.addingTimeInterval(-600 * 60))
        // Resolved again with nothing elsewhere, it is the account's own again.
        #expect(PaceSeriesPrep.resolvingResetUses(elsewhere)[0] == a)
    }

    @Test("a reset that empties the 7-day window and a model's: two rings, one chip")
    func oneUseTwoWindows() {
        let identity = "weekly_scoped|Sample|"
        let fellAt = Self.now.addingTimeInterval(-600 * 60)
        var scoped: [ScopedSamplePoint] = []
        for point in Self.fixed(fallMinutesAgo: 600) {
            // The model's window stood at a fifth of the account's.
            scoped.append(ScopedSamplePoint(sampledAt: point.sampledAt, identity: identity,
                                            percent: point.usedPercentage / 5, resetsAt: point.resetsAt))
        }
        let row = ScopedWindowRow(identity: identity, label: "Sample", group: "weekly",
                                  percent: scoped[0].percent, resetsAt: scoped[0].resetsAt,
                                  severity: "normal", isActive: false, sampledAt: scoped[0].sampledAt)
        let prep = PaceSeriesPrep.prepare(fixed: Self.fixed(fallMinutesAgo: 600), scoped: scoped,
                                          windows: [row], now: Self.now)
        #expect(prep.sevenDay.resetUses.map(\.at) == [fellAt])
        #expect(prep.scoped.first?.resetUses.map(\.at) == [fellAt])
        #expect(prep.sevenDay.resetEarlyAt == fellAt)
        #expect(prep.scoped.first?.resetEarlyAt == nil)
    }

    // MARK: - The words

    @Test("the chip's words")
    func words() {
        let at = Self.now
        #expect(PacerLimitResets.earlyText(at: at) == "reset early \(pacerWeekdayClock(at))")
        #expect(PacerLimitResets.earlyShortText == "reset early")
        #expect(PacerLimitResets.earlyHelp(at: at)
            == "Reset before its scheduled time, \(pacerWeekdayClock(at)): the meter fell to zero mid-cycle with its reset time unchanged. Pacer can't tell a limit reset you used from one Anthropic made.")
    }

    // MARK: - Accounts that are not loaded

    private static func makeContext() throws -> ModelContext {
        ModelContext(try ModelContainer(
            for: RateLimitSample.self, Account.self,
            configurations: ModelConfiguration(isStoredInMemoryOnly: true)))
    }

    @MainActor
    @Test("the store says which other accounts fell near a use, and only those")
    func fallsElsewhere() throws {
        let context = try Self.makeContext()
        func insert(_ account: String, _ minutes: Double, _ percent: Double,
                    window: String = RateLimitWindowName.sevenDay) {
            context.insert(RateLimitSample(
                sampledAt: Self.now.addingTimeInterval(minutes * 60), window: window,
                usedPercentage: percent, resetsAt: Self.resets,
                source: RateLimitSource.oauth, accountId: account))
        }
        // orgB fell twenty minutes after the use; orgC only climbed; orgD
        // fell, but a day earlier.
        for (minutes, percent) in [(0.0, 70.0), (10, 71), (20, 0), (30, 0), (40, 1)] {
            insert("orgB", minutes, percent)
        }
        for (minutes, percent) in [(0.0, 20.0), (15, 21), (30, 22), (45, 23)] {
            insert("orgC", minutes, percent)
        }
        for (minutes, percent) in [(-1440.0, 90.0), (-1430, 0), (-1420, 0), (0, 5), (30, 6)] {
            insert("orgD", minutes, percent)
        }
        try context.save()

        let use = Self.now
        #expect(LimitResetUse.fallsElsewhere(in: context, accounts: ["orgB", "orgC", "orgD"], near: [use])
                == [Self.now.addingTimeInterval(20 * 60)])
        #expect(LimitResetUse.fallsElsewhere(in: context, accounts: ["orgC", "orgD"], near: [use]).isEmpty)
        #expect(LimitResetUse.fallsElsewhere(in: context, accounts: [], near: [use]).isEmpty)
        #expect(LimitResetUse.fallsElsewhere(in: context, accounts: ["orgB"], near: []).isEmpty)
    }
}
