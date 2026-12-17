import Foundation
import PacerCore
import Testing
import PacerTestSandbox
@testable import PacerPace

/// `pacer wait` with a running account switcher that names its next room
/// (`nextRoomAt` in its heartbeat; `PaceRotation.nextRoom`).
///
/// On 2026-12-15 every login in an owner's rotation was spent. A session's
/// plain `pacer wait` exited 20 on the active login's weekly reset, five days
/// off. Another login reset 19 hours later and the switcher moved to it, but
/// the session had stopped, and nothing woke it. Fictional accounts.
@Suite("pace: wait holds for a switcher's next room")
struct PaceNextRoomTests {
    typealias Fixtures = PacePacingModeTests

    /// Every login spent: this one's week resets in 5 days, the other's in 19 hours.
    static let allSpent = Fixtures.login("acct-main0000", active: true, seven: 0.99, sevenReset: 432_000)
        + Fixtures.login("acct-other000", active: false, seven: 0.99, sevenReset: 68_400)
    /// The switcher has moved to the other login, whose week has just reset.
    static let switched = Fixtures.login("acct-main0000", active: false, seven: 0.99, sevenReset: 432_000)
        + Fixtures.login("acct-other000", active: true, seven: 0.05, sevenReset: 604_000)
    /// A window resetting further off than a week (9 days), and another
    /// login's (8 days).
    static let farOff = Fixtures.login("acct-main0000", active: true, seven: 0.99, sevenReset: 777_600)
        + Fixtures.login("acct-other000", active: false, seven: 0.99, sevenReset: 700_000)

    /// The switcher's heartbeat, stamped `at`. `nextRoomAt` is the field's
    /// raw JSON (`"\"…Z\""`, `null`, `12345`), or nil to leave it out.
    /// `holding` defaults to having no target, as when every login is spent.
    static func heartbeat(_ box: PaceSandbox, at: Date, nextRoomAt: String?, active: String = "acct-mai",
                          targets: [String] = [], holding: Bool? = nil) throws {
        let dir = box.dir.appendingPathComponent(".claude/pace")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let list = targets.map { "\"\($0)\"" }.joined(separator: ", ")
        let room = nextRoomAt.map { ", \"nextRoomAt\": \($0)" } ?? ""
        try "{\"v\": 1, \"updatedAt\": \"\(PaceFormat.utcStamp(at))\", \"active\": \"\(active)\", \"holding\": \(holding ?? targets.isEmpty), \"targets\": [\(list)]\(room)}\n"
            .write(to: dir.appendingPathComponent("rotation.json"), atomically: true, encoding: .utf8)
    }

    /// An instant as the switcher writes it, quoted.
    static func stamp(_ date: Date) -> String { "\"\(PaceFormat.utcStamp(date))\"" }

    /// How every line names a next room at `date`.
    static func room(_ date: Date, now: Date) -> String {
        "another login in the rotation should have room \(PaceFormat.clock(at: date, now: now)) (switcher)"
    }

    // MARK: - The contract

    @Test func nextRoomAtIsReadLenientlyAndAnythingElseIsAbsent() throws {
        let path = TestSandbox.path + "pace-rotation-\(UUID().uuidString).json"
        defer { try? FileManager.default.removeItem(atPath: path) }
        let now = Date()
        func read(_ field: String?) throws -> PaceRotation? {
            let room = field.map { ", \"nextRoomAt\": \($0)" } ?? ""
            try "{\"v\": 1, \"updatedAt\": \"\(PaceFormat.utcStamp(now))\", \"active\": \"a1b2c3d4\", \"holding\": true, \"targets\": []\(room)}\n"
                .write(toFile: path, atomically: true, encoding: .utf8)
            return PaceRotation.read(path: path, now: now)
        }
        let at = try #require(PaceFormat.isoFormatter.date(from: "2026-12-15T05:00:00Z"))
        #expect(try read("\"2026-12-15T05:00:00Z\"")?.nextRoomAt == at)
        let fractional = try #require(try read("\"2026-12-15T05:00:00.250Z\"")?.nextRoomAt)
        #expect(abs(fractional.timeIntervalSince(at) - 0.25) < 0.001)
        // Absent, null, or not an instant: no next room, and the heartbeat
        // itself still reads.
        let unusable: [String?] = [nil, "null", "\"\"", "\"tomorrow\"", "\"2026-12-15\"", "\"2026-12-15T05:00:00\"",
                                   "1765774800", "true", "[\"2026-12-15T05:00:00Z\"]", "{}"]
        for field in unusable {
            let rotation = try #require(try read(field), "\(field ?? "absent")")
            #expect(rotation.nextRoomAt == nil, "\(field ?? "absent")")
            #expect(rotation.holding)
        }
    }

    @Test func aNextRoomCountsWhenSoonerThanTheResetWithinItsGraceAndAWeek() {
        let now = Date(timeIntervalSince1970: 1_800_000_000)
        let day: TimeInterval = 86_400
        func rotation(_ at: Date?) -> PaceRotation {
            PaceRotation(updatedAt: now, active: "a1b2c3d4", holding: true, targets: [], nextRoomAt: at)
        }
        let reset = now + 5 * day
        func room(_ at: Date?, before: Date = reset, maxWait: TimeInterval = 21_600) -> PaceRotation.NextRoom? {
            rotation(at).nextRoom(before: before, now: now, maxWait: maxWait)
        }
        #expect(room(nil) == nil)
        // Sooner than the reset: held for.
        #expect(room(now + day) == .init(at: now + day, holds: true))
        // No sooner: the reset ends the pause first.
        #expect(room(reset) == nil)
        // Passed: held for ten more minutes, then the room it expected did not come.
        #expect(room(now - 599)?.holds == true)
        #expect(room(now - 600) == nil)
        // A wait's grace runs from the look that first found it due, whatever
        // the room says since: an hour past, or rewritten as just now.
        for at in [now - 3_600, now] {
            #expect(rotation(at).nextRoom(before: reset, now: now, maxWait: 21_600, dueSince: now - 599)?.holds == true)
            #expect(rotation(at).nextRoom(before: reset, now: now, maxWait: 21_600, dueSince: now - 600) == nil)
        }
        // Sooner, but beyond a week: named, not held for.
        let far = now + 9 * day
        #expect(room(now + 8 * day, before: far) == .init(at: now + 8 * day, holds: false))
        #expect(room(now + 7 * day, before: far)?.holds == true)
        // A --max-wait longer than that is the caller's own.
        #expect(room(now + 8 * day, before: far, maxWait: 9 * day)?.holds == true)
        // Not holding: the controller counts the active account as having
        // room, and its next room is no switch to wait for.
        let notHolding = PaceRotation(updatedAt: now, active: "a1b2c3d4", holding: false, targets: [],
                                      nextRoomAt: now + day)
        #expect(notHolding.nextRoom(before: reset, now: now, maxWait: 21_600) == nil)
    }

    /// Due by the wait's clock (from the look), or by the switcher's own:
    /// within `freshFor` of its stamp (from the room itself).
    @Test func aNextRoomIsDueByEitherClock() {
        let now = Date(timeIntervalSince1970: 1_800_000_000)
        func due(_ at: TimeInterval?, stamped: TimeInterval = 0) -> Date? {
            PaceRotation(updatedAt: now + stamped, active: "a1b2c3d4", holding: true, targets: [],
                         nextRoomAt: at.map { now + $0 }).dueSince(now: now)
        }
        #expect(due(nil) == nil)
        #expect(due(-3_600) == now)
        #expect(due(0) == now)
        #expect(due(90) == now + 90)
        #expect(due(180) == now + 180)
        #expect(due(181) == nil)
        // Stamped a minute ago: its own clock is a minute behind this one.
        #expect(due(120, stamped: -60) == now + 120)
        #expect(due(121, stamped: -60) == nil)
    }

    // MARK: - wait

    /// The incident, with a switcher that says when it expects room: the wait
    /// holds past --max-wait, and resumes on the switch.
    @Test func aWaitHoldsForTheSwitchersNextRoomAndResumesOnTheSwitch() throws {
        let clock = PaceTestClock()
        let start = clock.now
        let box = try PaceSandbox(metrics: Self.allSpent)
        let next = start.addingTimeInterval(68_400)
        try Self.heartbeat(box, at: start, nextRoomAt: Self.stamp(next))
        var midWait = ""
        let result = runPace(box, ["wait", "--model", "opus"], extra: Fixtures.inSession(), clock: clock, onSleep: { n in
            if n == 1 { midWait = box.stateText }
            if n == 3 {
                try? box.setMetrics(Self.switched)
                try? Self.heartbeat(box, at: clock.now, nextRoomAt: "null", active: "acct-oth")
            }
        })
        #expect(result.status == 0, "\(result.out)")
        #expect(result.out.contains("pace: paused — \(Self.room(next, now: start)), before this login's reset ("
                                    + "\(PaceFormat.clock("432000", now: start))); waiting for the switch…\n"), "\(result.out)")
        #expect(result.out.contains("pace: room is back — switched to a login with room. Resume."), "\(result.out)")
        #expect(!result.out.contains("Checkpoint and stop"), "\(result.out)")
        #expect(!Fixtures.hasPercent(result.out), "\(result.out)")
        #expect(midWait.contains("\"status\": \"paused\""), "\(midWait)")
        #expect(midWait.contains("\"switch\": \"later\""), "\(midWait)")
    }

    /// The incident's own shape, through to the switch: every login spent, so
    /// the switcher is holding throughout (its weekly bar sits below Pacer's
    /// limit), with its next room a fixed instant 19 hours out. The wait
    /// holds the whole 19 hours, and resumes on the switch.
    @Test func aHoldingSwitchersRoomNineteenHoursOutIsHeldThroughToTheSwitch() throws {
        let clock = PaceTestClock()
        let start = clock.now
        let box = try PaceSandbox(metrics: Self.allSpent)
        let next = start.addingTimeInterval(68_400)
        try Self.heartbeat(box, at: start, nextRoomAt: Self.stamp(next))
        let result = runPace(box, ["wait", "--model", "opus", "--interval", "3600"], extra: Fixtures.inSession(),
                             clock: clock, onSleep: { n in
            if n < 20 {
                try? Self.heartbeat(box, at: clock.now, nextRoomAt: Self.stamp(next))
            } else {
                // An hour past the room: the switcher has moved to the login whose week reset.
                try? box.setMetrics(Self.switched)
                try? Self.heartbeat(box, at: clock.now, nextRoomAt: "null", active: "acct-oth")
            }
        })
        #expect(result.status == 0, "\(result.out)")
        #expect(clock.now.timeIntervalSince(start) >= 68_400, "held \(clock.now.timeIntervalSince(start)) s")
        #expect(result.out.contains("pace: room is back — switched to a login with room. Resume."), "\(result.out)")
        #expect(!result.out.contains("Checkpoint and stop"), "\(result.out)")
    }

    /// A switcher that is not holding counts the active login as having room
    /// by its own bar, and will not move off it when another login's room
    /// comes: Pacer is paused on a window it does not share (a per-model
    /// weekly cap, a `--cap` below its bar). The live heartbeat looks like
    /// this whenever the active account has room: no targets, a next room
    /// days away. A wait held for that room for days and stopped at this
    /// window's reset after all (0.9.21 review). It stops at once, as it
    /// always did, word for word, and the gate says to stop.
    @Test func aSwitcherThatIsNotHoldingHoldsNoWaitForItsNextRoom() throws {
        let start = PaceTestClock().now
        let next = start.addingTimeInterval(68_400)
        let bare = try PaceSandbox(metrics: Self.allSpent)
        let before = runPace(bare, ["wait", "--model", "opus"], extra: Fixtures.inSession(), clock: PaceTestClock(start))
        #expect(before.status == 20, "\(before.out)")
        let box = try PaceSandbox(metrics: Self.allSpent)
        try Self.heartbeat(box, at: start, nextRoomAt: Self.stamp(next), holding: false)
        var sleeps = 0
        let result = runPace(box, ["wait", "--model", "opus"], extra: Fixtures.inSession(), clock: PaceTestClock(start),
                             onSleep: { sleeps = $0 })
        #expect(result.status == 20, "\(result.out)")
        #expect(sleeps == 0, "\(sleeps)")
        #expect(result.out == before.out, "\(result.out)")
        #expect(box.stateText.contains("\"switch\": \"none\""), "\(box.stateText)")
        // The gate: no `later`, and no room named as one to wait for.
        let gate = runPace(box, ["gate", "--model", "opus"], extra: Fixtures.inSession(), clock: PaceTestClock(start))
        #expect(gate.status == 10, "\(gate.out)")
        #expect(gate.out.contains("longer than a wait sleeps through. Checkpoint, stop, and tell the user when it resets."),
                "\(gate.out)")
        #expect(!gate.out.contains("another login in the rotation should have room"), "\(gate.out)")
        #expect(box.stateText.contains("\"switch\": \"none\""), "\(box.stateText)")
    }

    /// A target that flickers, with a switcher that is not holding: on one
    /// loop it has a login with room (`nextRoomAt` about now), on the next
    /// not, naming that login's weekly reset days away. Each loop without the
    /// target ended the switch grace, and the next room held the wait until
    /// the target came back and the grace started over, for as long as the
    /// flicker lasted (0.9.21 review). It is bounded by the grace now.
    @Test func aFlickeringTargetOfASwitcherThatIsNotHoldingIsBounded() throws {
        let clock = PaceTestClock()
        let start = clock.now
        let box = try PaceSandbox(metrics: Self.allSpent)
        let weekly = start.addingTimeInterval(3 * 86_400)
        func beat(_ n: Int) {
            if n % 2 == 0 {
                try? Self.heartbeat(box, at: clock.now, nextRoomAt: Self.stamp(clock.now), targets: ["acct-oth"],
                                    holding: false)
            } else {
                try? Self.heartbeat(box, at: clock.now, nextRoomAt: Self.stamp(weekly), holding: false)
            }
        }
        beat(0)
        let result = runPace(box, ["wait", "--model", "opus", "--interval", "60"], extra: Fixtures.inSession(),
                             clock: clock, onSleep: beat)
        #expect(result.status == 20, "\(result.out)")
        #expect(!result.out.contains("TEST: wait overran"), "\(result.out)")
        let held = clock.now.timeIntervalSince(start)
        #expect(held <= 600 + 60, "held \(held) s")
        #expect(!result.out.contains("another login in the rotation should have room"), "\(result.out)")
    }

    /// The switcher moves onto its next room before Pacer's data shows the
    /// new login (#531): the switch the wait held for is made, not called
    /// off, though the heartbeat no longer names a next room.
    @Test func aSwitchOntoTheNextRoomPacersDataHasNotShownYetIsWaitedFor() throws {
        let clock = PaceTestClock()
        let box = try PaceSandbox(metrics: Self.allSpent)
        try Self.heartbeat(box, at: clock.now, nextRoomAt: Self.stamp(clock.now.addingTimeInterval(68_400)))
        let result = runPace(box, ["wait", "--model", "opus"], extra: Fixtures.inSession(), clock: clock, onSleep: { n in
            if n == 3 { try? Self.heartbeat(box, at: clock.now, nextRoomAt: "null", active: "acct-oth") }
            if n == 5 { try? box.setMetrics(Self.switched) }
        })
        #expect(result.status == 0, "\(result.out)")
        #expect(result.out.contains("pace: room is back — switched to a login with room. Resume."), "\(result.out)")
        #expect(!result.out.contains("Checkpoint and stop"), "\(result.out)")
    }

    @Test func aNextRoomBeyondAWeekStopsTheWaitAndNamesIt() throws {
        for informed in [false, true] {
            let clock = PaceTestClock()
            let start = clock.now
            let box = try PaceSandbox(metrics: Self.farOff)
            let next = start.addingTimeInterval(8 * 86_400)
            try Self.heartbeat(box, at: start, nextRoomAt: Self.stamp(next))
            let env = Fixtures.inSession(informed ? ["PACER_PACING": "informed"] : [:])
            let result = runPace(box, ["wait", "--model", "opus"], extra: env, clock: clock)
            #expect(result.status == 20, "\(result.out)")
            // Dated: a weekday alone would be next week's.
            let when = PaceFormat.clock(at: next, now: start)
            #expect(when.split(separator: " ").count == 5, "\(when)")
            #expect(result.out.contains(Self.room(next, now: start)), "\(result.out)")
            if informed {
                #expect(result.out.contains("— beyond the 7 days a wait holds for. Checkpoint and stop; resume after \(when).\n"),
                        "\(result.out)")
                // Once: the other-logins line after it does not say it again.
                #expect(result.out.components(separatedBy: Self.room(next, now: start)).count == 2, "\(result.out)")
            } else {
                #expect(result.out.contains("), but later than a wait holds for (7 days). Checkpoint and stop; tell the user when room is back (\(when)).\n"),
                        "\(result.out)")
                #expect(!Fixtures.hasPercent(result.out), "\(result.out)")
            }
            #expect(box.stateText.contains("\"switch\": \"none\""), "\(box.stateText)")
        }
    }

    /// The switcher can move its next room while a wait holds for it: each
    /// look judges the heartbeat as it is then.
    @Test func aNextRoomMovedBeyondAWeekMidWaitStopsAndNamesIt() throws {
        let clock = PaceTestClock()
        let start = clock.now
        let box = try PaceSandbox(metrics: Self.farOff)
        let first = start.addingTimeInterval(86_400), moved = start.addingTimeInterval(8 * 86_400)
        try Self.heartbeat(box, at: start, nextRoomAt: Self.stamp(first))
        let result = runPace(box, ["wait", "--model", "opus"], extra: Fixtures.inSession(), clock: clock, onSleep: { n in
            try? Self.heartbeat(box, at: clock.now, nextRoomAt: Self.stamp(n >= 2 ? moved : first))
        })
        #expect(result.status == 20, "\(result.out)")
        #expect(result.out.contains("pace: paused — \(Self.room(first, now: start))"), "\(result.out)")
        #expect(result.out.contains("pace: \(Self.room(moved, now: start)), sooner than this login's reset"), "\(result.out)")
    }

    /// A login renewed: the switcher's next room comes five minutes from now
    /// instead of three days. The wait says so, and the deadline is the new
    /// room's, not the one it started with.
    @Test func aNextRoomMovedEarlierIsFollowedAndItsDeadlineApplies() throws {
        let clock = PaceTestClock()
        let start = clock.now
        let box = try PaceSandbox(metrics: Self.allSpent)
        let first = start.addingTimeInterval(3 * 86_400), earlier = start.addingTimeInterval(300)
        try Self.heartbeat(box, at: start, nextRoomAt: Self.stamp(first))
        let result = runPace(box, ["wait", "--model", "opus", "--interval", "60"],
                             extra: Fixtures.inSession(["PACER_PACING": "informed"]), clock: clock, onSleep: { n in
            // The switcher keeps looping; from its second loop it expects
            // room sooner. It never switches.
            try? Self.heartbeat(box, at: clock.now, nextRoomAt: Self.stamp(n >= 2 ? earlier : first))
        })
        #expect(result.status == 20, "\(result.out)")
        #expect(result.out.contains("— \(Self.room(first, now: start)); waiting up to "), "\(result.out)")
        #expect(result.out.contains("— \(Self.room(earlier, now: start)); waiting up to "), "\(result.out)")
        // Held until ten minutes past the earlier room, one look after.
        let deadline = earlier.addingTimeInterval(PaceRotation.roomGrace)
        #expect(clock.now >= deadline && clock.now < deadline.addingTimeInterval(60), "\(clock.now) vs \(deadline)")
        #expect(result.out.contains("The account switcher expected room by \(PaceFormat.clock(at: earlier, now: clock.now)) and did not switch."),
                "\(result.out)")
        // The soonest reset Pacer knows of besides this login's.
        #expect(result.out.contains("Another login's limit resets sooner, \(PaceFormat.clock("68400", now: clock.now))."),
                "\(result.out)")
    }

    /// A switcher that never switches, writing its next room as about now on
    /// every loop, as the real one does whenever a login has room by its
    /// bar: Pacer paused on a window the switcher does not count as spent (a
    /// per-model weekly cap, a `--cap` below its bar). Each rewrite moved the
    /// room's grace on, and the wait sat silent until this window reset, days
    /// later (0.9.21 review). With a target throughout, the switch grace runs
    /// out and no hold for the room follows it; with none, the room's grace
    /// runs from the first look that found it due; with a target on every
    /// other loop, the two together. All stop within both graces.
    @Test func aSwitcherThatNeverSwitchesEndsTheWaitWithinItsGraces() throws {
        let cases: [(name: String, targets: (Int) -> [String])] = [
            ("a target", { _ in ["acct-oth"] }),
            ("no target", { _ in [] }),
            ("a target on every other loop", { $0 % 2 == 0 ? ["acct-oth"] : [] }),
        ]
        for (name, targets) in cases {
            let clock = PaceTestClock()
            let start = clock.now
            let box = try PaceSandbox(metrics: Self.allSpent)
            try Self.heartbeat(box, at: start, nextRoomAt: Self.stamp(start), targets: targets(0))
            let result = runPace(box, ["wait", "--model", "opus", "--interval", "60"], extra: Fixtures.inSession(),
                                 clock: clock, onSleep: { n in
                try? Self.heartbeat(box, at: clock.now, nextRoomAt: Self.stamp(clock.now), targets: targets(n))
            })
            #expect(result.status == 20, "\(name): \(result.out)")
            #expect(!result.out.contains("TEST: wait overran"), "\(name): \(result.out)")
            let held = clock.now.timeIntervalSince(start)
            #expect(held <= 600 + PaceRotation.roomGrace, "\(name): held \(held) s")
            #expect(!result.out.contains("later than a wait holds for"), "\(name): \(result.out)")
            switch name {
            case "a target":
                #expect(held <= 600 + 60, "\(name): held \(held) s")
                #expect(result.out.contains("The account switcher did not switch within 10m.\n"), "\(name): \(result.out)")
            case "no target":
                #expect(held <= PaceRotation.roomGrace + 60, "\(name): held \(held) s")
                #expect(result.out.contains("The account switcher expected room by \(PaceFormat.clock(at: start, now: clock.now)) and did not switch."),
                        "\(name): \(result.out)")
            default:
                #expect(result.out.contains("and did not switch."), "\(name): \(result.out)")
            }
        }
    }

    /// A controller that writes its next room a fixed step ahead of its own
    /// stamp on every loop (`updatedAt` + 90 s), never a fixed instant. By the
    /// wait's clock it never came due, and the hold slid on with every write
    /// until this window reset, days later (0.9.21 review). Within
    /// `freshFor` of the stamp it is due by the controller's own clock, so
    /// its grace runs out as a room written as about now does: from the
    /// first room it named, never later than 10 minutes past it.
    @Test func aNextRoomSlidingAFixedStepAheadComesDueByTheSwitchersClock() throws {
        for step in [30, 90, 180] as [TimeInterval] {
            let clock = PaceTestClock()
            let start = clock.now
            let box = try PaceSandbox(metrics: Self.allSpent)
            try Self.heartbeat(box, at: start, nextRoomAt: Self.stamp(start.addingTimeInterval(step)))
            let result = runPace(box, ["wait", "--model", "opus", "--interval", "60"], extra: Fixtures.inSession(),
                                 clock: clock, onSleep: { _ in
                try? Self.heartbeat(box, at: clock.now, nextRoomAt: Self.stamp(clock.now.addingTimeInterval(step)))
            })
            #expect(result.status == 20, "\(step): \(result.out)")
            #expect(!result.out.contains("TEST: wait overran"), "\(step): \(result.out)")
            let held = clock.now.timeIntervalSince(start)
            #expect(held >= step + PaceRotation.roomGrace && held < step + PaceRotation.roomGrace + 60,
                    "\(step): held \(held) s")
            #expect(result.out.contains("The account switcher expected room by \(PaceFormat.clock(at: start.addingTimeInterval(step), now: clock.now)) and did not switch."),
                    "\(step): \(result.out)")
        }
    }

    /// The room came due, then the switcher named a later one: a login's
    /// reading went `unavailable` for a loop and the switcher skipped it,
    /// naming the next login's reset. The hold's grace ran from the room that
    /// came due, so a later room within `--max-wait` was cut 10 minutes after
    /// it, and one beyond stopped the wait at once, saying the switcher
    /// "no longer expects room before this login's reset" (0.9.21 review).
    /// Now it is held as before across the wait's own looks for `freshFor`,
    /// then followed as a new room while the switcher holds, and the switch
    /// it waits for comes past the old room's grace.
    @Test func aRoomThatMovesLaterAfterItCameDueIsFollowedAsANewRoom() throws {
        for later in [7_200, 28_800] as [TimeInterval] {
            let clock = PaceTestClock()
            let start = clock.now
            let box = try PaceSandbox(metrics: Self.allSpent)
            let first = start.addingTimeInterval(600), moved = start.addingTimeInterval(later)
            try Self.heartbeat(box, at: start, nextRoomAt: Self.stamp(first))
            var lapsed = ""
            let result = runPace(box, ["wait", "--model", "opus", "--interval", "60"], extra: Fixtures.inSession(),
                                 clock: clock, onSleep: { n in
                if n == 13 { lapsed = box.stateText }
                if n == 25 {
                    try? box.setMetrics(Self.switched)
                    try? Self.heartbeat(box, at: clock.now, nextRoomAt: "null", active: "acct-oth")
                } else {
                    try? Self.heartbeat(box, at: clock.now, nextRoomAt: Self.stamp(n >= 12 ? moved : first))
                }
            })
            #expect(result.status == 0, "\(later): \(result.out)")
            #expect(clock.now.timeIntervalSince(start) >= 1_500, "\(later): \(clock.now.timeIntervalSince(start))")
            #expect(result.out.contains("pace: paused — \(Self.room(first, now: start)), before this login's reset"),
                    "\(later): \(result.out)")
            #expect(result.out.contains("pace: paused — \(Self.room(moved, now: start)), before this login's reset"),
                    "\(later): \(result.out)")
            #expect(result.out.contains("pace: room is back — switched to a login with room. Resume."), "\(later): \(result.out)")
            #expect(!result.out.contains("Checkpoint and stop"), "\(later): \(result.out)")
            #expect(!result.out.contains("no longer expects room"), "\(later): \(result.out)")
            // The look the room moved: still holding for the one that came due.
            #expect(lapsed.contains("\"switch\": \"later\""), "\(later): \(lapsed)")
            #expect(lapsed.contains("next room (\(PaceFormat.utcStamp(first)))"), "\(later): \(lapsed)")
        }
    }

    /// A switch grace is not a room hold. The switcher held for a far room
    /// (19 hours), then named a target (a switch grace starts), and a loop
    /// without one cleared the grace; the lapse for "the room this wait held
    /// for, gone" was then entered from the grace's own hold, and the next
    /// target started the grace again. Repeated, the wait held until the
    /// window reset, days later (0.9.21 review). It stops about
    /// `--switch-grace` after the first target at the latest.
    @Test func aSwitchGraceThatFlickersOffDoesNotHoldTheWaitToTheReset() throws {
        let clock = PaceTestClock()
        let start = clock.now
        let box = try PaceSandbox(metrics: Self.allSpent)
        try Self.heartbeat(box, at: start, nextRoomAt: Self.stamp(start.addingTimeInterval(68_400)), holding: true)
        var firstTarget: Date?
        let result = runPace(box, ["wait", "--model", "opus", "--interval", "60"], extra: Fixtures.inSession(),
                             clock: clock, onSleep: { n in
            if n % 4 == 3 {
                try? Self.heartbeat(box, at: clock.now, nextRoomAt: "null", holding: false)
            } else {
                if firstTarget == nil { firstTarget = clock.now }
                try? Self.heartbeat(box, at: clock.now, nextRoomAt: Self.stamp(clock.now), targets: ["acct-oth"], holding: false)
            }
        })
        #expect(result.status == 20, "\(result.out)")
        #expect(!result.out.contains("TEST: wait overran"), "\(result.out)")
        let held = clock.now.timeIntervalSince(firstTarget ?? start)
        #expect(held < 600 + PaceRotation.freshFor + 60, "held \(held) s")
    }

    /// A room that came due, then named later for a few loops, then due
    /// again, over and over: each later run expired the lapse and cleared the
    /// due room, and the next due look began a fresh grace, so the wait held
    /// until the window reset (0.9.21 review). The grace runs from the first
    /// due look of the pause, whatever the switcher writes between.
    @Test func aDueRoomThatKeepsReturningHasOneGraceNotOneEachTime() throws {
        let clock = PaceTestClock()
        let start = clock.now
        let box = try PaceSandbox(metrics: Self.allSpent)
        try Self.heartbeat(box, at: start, nextRoomAt: Self.stamp(start), holding: true)
        let result = runPace(box, ["wait", "--model", "opus", "--interval", "60"], extra: Fixtures.inSession(),
                             clock: clock, onSleep: { n in
            let room = n % 5 == 4 ? clock.now : clock.now.addingTimeInterval(7_200)
            try? Self.heartbeat(box, at: clock.now, nextRoomAt: Self.stamp(room), holding: true)
        })
        #expect(result.status == 20, "\(result.out)")
        #expect(!result.out.contains("TEST: wait overran"), "\(result.out)")
        let held = clock.now.timeIntervalSince(start)
        #expect(held < PaceRotation.roomGrace + PaceRotation.freshFor + 120, "held \(held) s")
    }

    /// One loop's heartbeat without the room the wait is holding for: no
    /// next room (null, or left out), one past this login's reset, or a
    /// switcher not holding. Each ended a hold of hours at once, as one stale
    /// heartbeat did before (0.9.21 review). The hold goes on, and the switch
    /// it waits for ends it.
    @Test func aNextRoomGoneForOneLookDoesNotEndTheHold() throws {
        let cases: [(name: String, room: (Date) -> String?, holding: Bool)] = [
            ("null", { _ in "null" }, true),
            ("left out", { _ in nil }, true),
            ("past this reset", { Self.stamp($0.addingTimeInterval(500_000)) }, true),
            ("not holding", { Self.stamp($0.addingTimeInterval(68_400)) }, false),
        ]
        for (name, blip, holding) in cases {
            let clock = PaceTestClock()
            let start = clock.now
            let box = try PaceSandbox(metrics: Self.allSpent)
            let next = start.addingTimeInterval(68_400)
            try Self.heartbeat(box, at: start, nextRoomAt: Self.stamp(next))
            let result = runPace(box, ["wait", "--model", "opus"], extra: Fixtures.inSession(), clock: clock, onSleep: { n in
                switch n {
                case 3:
                    try? Self.heartbeat(box, at: clock.now, nextRoomAt: blip(start), holding: holding)
                case 6:
                    try? box.setMetrics(Self.switched)
                    try? Self.heartbeat(box, at: clock.now, nextRoomAt: "null", active: "acct-oth")
                default:
                    try? Self.heartbeat(box, at: clock.now, nextRoomAt: Self.stamp(next))
                }
            })
            #expect(result.status == 0, "\(name): \(result.out)")
            #expect(result.out.contains("pace: room is back — switched to a login with room. Resume."), "\(name): \(result.out)")
            #expect(!result.out.contains("Checkpoint and stop"), "\(name): \(result.out)")
        }
    }

    /// The room gone for good: after `freshFor` of the wait's own looks, the
    /// wait stops, and says why truly. A switcher still holding no longer
    /// expects room before this login's reset; one not holding is not moving.
    @Test func aNextRoomGoneForGoodEndsTheHoldAndSaysWhy() throws {
        let cases: [(room: String, holding: Bool, why: String)] = [
            ("null", true, "The account switcher no longer expects room before this login's reset."),
            ("left", false, "The account switcher is no longer holding for another login's room, so no switch is coming."),
        ]
        for (field, holding, why) in cases {
            let clock = PaceTestClock()
            let start = clock.now
            let box = try PaceSandbox(metrics: Self.allSpent)
            let next = start.addingTimeInterval(68_400)
            try Self.heartbeat(box, at: start, nextRoomAt: Self.stamp(next))
            var gone: Date?
            let result = runPace(box, ["wait", "--model", "opus"], extra: Fixtures.inSession(), clock: clock, onSleep: { n in
                if n >= 3 {
                    if gone == nil { gone = clock.now }
                    try? Self.heartbeat(box, at: clock.now, nextRoomAt: field == "null" ? "null" : Self.stamp(next),
                                        holding: holding)
                } else {
                    try? Self.heartbeat(box, at: clock.now, nextRoomAt: Self.stamp(next))
                }
            })
            #expect(result.status == 20, "\(field): \(result.out)")
            let after = clock.now.timeIntervalSince(try #require(gone))
            #expect(after >= PaceRotation.freshFor && after < PaceRotation.freshFor + 15, "\(field): \(after)")
            #expect(result.out.contains("beyond --max-wait. Checkpoint and stop; tell the user when it resets."), "\(field): \(result.out)")
            #expect(result.out.contains(why), "\(field): \(result.out)")
            #expect(!result.out.contains("stopped answering"), "\(field): \(result.out)")
        }
    }

    /// A room that came due as a fixed instant, then slides a fixed step
    /// ahead of the switcher's stamp on every loop. It stays due by the
    /// switcher's clock, so it never reads as a room moved later and
    /// followed afresh: the hold still ends 10 minutes past the room that
    /// came due.
    @Test func aDueRoomThatThenSlidesAFixedStepAheadStillEndsTheHold() throws {
        let clock = PaceTestClock()
        let start = clock.now
        let box = try PaceSandbox(metrics: Self.allSpent)
        let first = start.addingTimeInterval(600)
        try Self.heartbeat(box, at: start, nextRoomAt: Self.stamp(first))
        let result = runPace(box, ["wait", "--model", "opus", "--interval", "60"], extra: Fixtures.inSession(),
                             clock: clock, onSleep: { n in
            let room = n < 12 ? first : clock.now.addingTimeInterval(90)
            try? Self.heartbeat(box, at: clock.now, nextRoomAt: Self.stamp(room))
        })
        #expect(result.status == 20, "\(result.out)")
        #expect(!result.out.contains("TEST: wait overran"), "\(result.out)")
        let deadline = first.addingTimeInterval(PaceRotation.roomGrace)
        #expect(clock.now >= deadline && clock.now < deadline.addingTimeInterval(60), "\(clock.now) vs \(deadline)")
        #expect(result.out.contains("The account switcher expected room by \(PaceFormat.clock(at: first, now: clock.now)) and did not switch."),
                "\(result.out)")
    }

    /// A switcher that dies mid-hold, seen by a wait whose looks are further
    /// apart than a heartbeat stays fresh (`--interval 300`). Every look
    /// after the first finds it stale. The gap rule restarts the stale clock
    /// only for a gap longer than a switcher's loop past the wait's own
    /// interval, so regular looks, however far apart, still count, and the
    /// hold ends on the second stale look. So does one for a room that
    /// stays gone from a live heartbeat.
    @Test func aWaitWithLooksSpacedPastAHeartbeatsFreshnessStillEndsTheHold() throws {
        for dead in [true, false] {
            let clock = PaceTestClock()
            let start = clock.now
            let box = try PaceSandbox(metrics: Self.allSpent)
            try Self.heartbeat(box, at: start, nextRoomAt: Self.stamp(start.addingTimeInterval(68_400)))
            var sleeps = 0
            let result = runPace(box, ["wait", "--model", "opus", "--interval", "300"], extra: Fixtures.inSession(),
                                 clock: clock, onSleep: { n in
                sleeps = n
                if !dead { try? Self.heartbeat(box, at: clock.now, nextRoomAt: "null") }
            })
            #expect(result.status == 20, "dead \(dead): \(result.out)")
            #expect(sleeps == 2, "dead \(dead): \(sleeps) sleeps")
            #expect(result.out.contains(dead ? "The account switcher stopped answering, so no switch is coming."
                                              : "The account switcher no longer expects room before this login's reset."),
                    "dead \(dead): \(result.out)")
        }
    }

    /// A switcher that dies mid-hold while the Mac also sleeps through part
    /// of the stale stretch. The sleep restarts the stale clock once (the
    /// first look after it is not enough), and the wait's regular looks after
    /// it still end the hold, `freshFor` after the wake.
    @Test func aDeadSwitcherStillEndsTheHoldAcrossASleep() throws {
        let clock = PaceTestClock()
        let start = clock.now
        let box = try PaceSandbox(metrics: Self.allSpent)
        try Self.heartbeat(box, at: start, nextRoomAt: Self.stamp(start.addingTimeInterval(68_400)))
        var woke: Date?
        let result = runPace(box, ["wait", "--model", "opus"], extra: Fixtures.inSession(), clock: clock, onSleep: { n in
            // Stale from the 13th look on; asleep for an hour after the 15th.
            if n == 15 {
                clock.advance(3_600)
                woke = clock.now
            }
        })
        #expect(result.status == 20, "\(result.out)")
        #expect(!result.out.contains("TEST: wait overran"), "\(result.out)")
        let after = clock.now.timeIntervalSince(try #require(woke))
        #expect(after >= PaceRotation.freshFor && after < PaceRotation.freshFor + 15, "\(after)")
        #expect(result.out.contains("The account switcher stopped answering, so no switch is coming."), "\(result.out)")
    }

    /// Informed, a wait whose hold for the room ran out reads the heartbeat
    /// once more for its other-logins line, and finds the room still about
    /// now: a hold, not a room further off than a wait holds for. The line
    /// must not say "later than a wait holds for" (0.9.21 review).
    @Test func anInformedStopAfterTheHoldDoesNotCallTheRoomTooFar() throws {
        let clock = PaceTestClock()
        let start = clock.now
        let box = try PaceSandbox(metrics: Self.allSpent)
        try Self.heartbeat(box, at: start, nextRoomAt: Self.stamp(start))
        let result = runPace(box, ["wait", "--model", "opus", "--interval", "60"],
                             extra: Fixtures.inSession(["PACER_PACING": "informed"]), clock: clock, onSleep: { _ in
            try? Self.heartbeat(box, at: clock.now, nextRoomAt: Self.stamp(clock.now))
        })
        #expect(result.status == 20, "\(result.out)")
        #expect(result.out.contains("and did not switch."), "\(result.out)")
        #expect(!result.out.contains("later than a wait holds for"), "\(result.out)")
        #expect(box.stateText.contains("\"switch\": \"none\""), "\(box.stateText)")
    }

    /// The switcher works its next room out from a reset's seconds left on
    /// each loop, so it shifts by a second either way, across a minute's edge
    /// when the reset is on the hour. Said once, not on every shift.
    @Test func aNextRoomThatShiftsBySecondsIsSaidOnce() throws {
        let start = PaceTestClock().now
        // On a minute's edge, then a second either side of it.
        let next = Date(timeIntervalSince1970: floor(start.addingTimeInterval(68_400).timeIntervalSince1970 / 60) * 60)
        func shifted(_ n: Int) -> Date { next.addingTimeInterval(TimeInterval(n % 3 - 1)) }
        for informed in [false, true] {
            let clock = PaceTestClock(start)
            let box = try PaceSandbox(metrics: Self.allSpent)
            try Self.heartbeat(box, at: start, nextRoomAt: Self.stamp(shifted(0)))
            let env = Fixtures.inSession(informed ? ["PACER_PACING": "informed"] : [:])
            let result = runPace(box, ["wait", "--model", "opus"], extra: env, clock: clock, onSleep: { n in
                if n == 8 {
                    try? box.setMetrics(Self.switched)
                    try? Self.heartbeat(box, at: clock.now, nextRoomAt: "null", active: "acct-oth")
                } else {
                    try? Self.heartbeat(box, at: clock.now, nextRoomAt: Self.stamp(shifted(n)))
                }
            })
            #expect(result.status == 0, "\(result.out)")
            let said = result.out.components(separatedBy: "another login in the rotation should have room").count - 1
            #expect(said == 1, "informed \(informed): \(result.out)")
        }
    }

    /// The switcher stops mid-hold (its heartbeat goes stale): today's rule
    /// again, stop on the far-off reset, naming the soonest reset Pacer knows.
    @Test func aSwitcherThatStopsDuringTheHoldEndsItAndNamesTheSoonestReset() throws {
        let clock = PaceTestClock()
        let start = clock.now
        let box = try PaceSandbox(metrics: Self.allSpent)
        try Self.heartbeat(box, at: start, nextRoomAt: Self.stamp(start.addingTimeInterval(68_400)))
        var sleeps = 0
        let result = runPace(box, ["wait", "--model", "opus"], extra: Fixtures.inSession(), clock: clock,
                             onSleep: { sleeps = $0 })
        #expect(result.status == 20, "\(result.out)")
        // It held until the heartbeat was older than a running switcher's,
        // and then stayed so across its own looks for as long again.
        #expect(Double(sleeps * 15) > 2 * PaceRotation.freshFor && sleeps < 30, "\(sleeps)")
        #expect(result.out.contains("beyond --max-wait. Checkpoint and stop; tell the user when it resets."), "\(result.out)")
        #expect(result.out.contains("Another login's limit resets sooner, \(PaceFormat.clock("68400", now: clock.now))."),
                "\(result.out)")
        #expect(result.out.contains("The account switcher stopped answering, so no switch is coming."), "\(result.out)")
        #expect(!Fixtures.hasPercent(result.out), "\(result.out)")
    }

    /// The Mac sleeps through part of a hold. The wait's first look after it
    /// finds the heartbeat as old as the sleep: the switcher, asleep too, has
    /// not written since. One stale look is not a stopped switcher (0.9.21
    /// review): the hold goes on, the switcher's next write is believed, and
    /// the switch it makes ends the wait.
    @Test func aHeartbeatStaleOnTheFirstLookAfterASleepKeepsTheHold() throws {
        let clock = PaceTestClock()
        let start = clock.now
        let box = try PaceSandbox(metrics: Self.allSpent)
        let next = start.addingTimeInterval(68_400)
        try Self.heartbeat(box, at: start, nextRoomAt: Self.stamp(next))
        var afterSleep = ""
        let result = runPace(box, ["wait", "--model", "opus"], extra: Fixtures.inSession(), clock: clock, onSleep: { n in
            switch n {
            case 3:
                // Asleep for eight hours; nothing written meanwhile.
                clock.advance(8 * 3_600)
            case 4:
                afterSleep = box.stateText
                try? Self.heartbeat(box, at: clock.now, nextRoomAt: Self.stamp(next))
            case 6:
                try? box.setMetrics(Self.switched)
                try? Self.heartbeat(box, at: clock.now, nextRoomAt: "null", active: "acct-oth")
            default:
                try? Self.heartbeat(box, at: clock.now, nextRoomAt: Self.stamp(next))
            }
        })
        #expect(result.status == 0, "\(result.out)")
        #expect(result.out.contains("pace: room is back — switched to a login with room. Resume."), "\(result.out)")
        #expect(!result.out.contains("Checkpoint and stop"), "\(result.out)")
        #expect(!result.out.contains("stopped answering"), "\(result.out)")
        // The look after the sleep still held for the switcher's next room.
        #expect(afterSleep.contains("\"switch\": \"later\""), "\(afterSleep)")
    }

    /// No heartbeat, or one with no usable next room: the wait stops as it
    /// always has, word for word.
    @Test func withNoNextRoomTheWaitStopsAsItAlwaysHas() throws {
        let start = PaceTestClock().now
        func run(_ heartbeat: String??) throws -> PaceResult {
            let box = try PaceSandbox(metrics: Self.allSpent)
            if case .some(let field) = heartbeat { try Self.heartbeat(box, at: start, nextRoomAt: field) }
            return runPace(box, ["wait", "--model", "opus"], extra: Fixtures.inSession(), clock: PaceTestClock(start))
        }
        let before = try run(.none)
        #expect(before.status == 20, "\(before.out)")
        #expect(before.out.contains("pace: the limit resets \(PaceFormat.clock("432000", now: start)), beyond --max-wait. Checkpoint and stop; tell the user when it resets.\n"),
                "\(before.out)")
        // Left out, null, not an instant, or no sooner than the reset.
        let fields: [String?] = [nil, "null", "\"tomorrow\"", "1765774800", "\"2026-12-15T05:00:00\"",
                                 Self.stamp(start.addingTimeInterval(500_000))]
        for field in fields {
            let result = try run(.some(field))
            #expect(result.status == 20, "\(field ?? "absent"): \(result.out)")
            #expect(result.out == before.out, "\(field ?? "absent"): \(result.out)")
        }
    }

    /// A pause that resets within --max-wait still names a sooner next room.
    @Test func aWaitForANearResetNamesASoonerNextRoom() throws {
        let clock = PaceTestClock()
        let start = clock.now
        let fiveFull = Fixtures.login("acct-main0000", active: true, five: 0.99, seven: 0.3, fiveReset: 10_800)
            + Fixtures.login("acct-other000", active: false, five: 0.99, seven: 0.3, fiveReset: 3_600)
        let fiveSwitched = Fixtures.login("acct-main0000", active: false, five: 0.99, seven: 0.3, fiveReset: 10_800)
            + Fixtures.login("acct-other000", active: true, five: 0.02, seven: 0.3, fiveReset: 18_000)
        let box = try PaceSandbox(metrics: fiveFull)
        let next = start.addingTimeInterval(3_600)
        try Self.heartbeat(box, at: start, nextRoomAt: Self.stamp(next))
        var midWait = ""
        let result = runPace(box, ["wait", "--model", "opus"], extra: Fixtures.inSession(), clock: clock, onSleep: { n in
            if n == 1 { midWait = box.stateText }
            if n == 2 {
                try? box.setMetrics(fiveSwitched)
                try? Self.heartbeat(box, at: clock.now, nextRoomAt: "null", active: "acct-oth")
            }
        })
        #expect(result.status == 0, "\(result.out)")
        #expect(result.out.contains("pace: paused — waiting for room: \(Self.room(next, now: start)), or the reset ("
                                    + "\(PaceFormat.clock("10800", now: start)))…\n"), "\(result.out)")
        #expect(midWait.contains("\"switch\": \"later\""), "\(midWait)")
    }

    // MARK: - gate and status

    /// The gate's PAUSE is where a session decides to wait or stop: with a
    /// next room to hold for, it says wait.
    @Test func theGatesPauseSaysToWaitForTheSwitchersNextRoom() throws {
        let start = PaceTestClock().now
        let box = try PaceSandbox(metrics: Self.allSpent)
        let next = start.addingTimeInterval(68_400)
        try Self.heartbeat(box, at: start, nextRoomAt: Self.stamp(next))
        let gate = runPace(box, ["gate", "--model", "opus"], extra: Fixtures.inSession(), clock: PaceTestClock(start))
        #expect(gate.status == 10, "\(gate.out)")
        #expect(gate.out.contains("pace: PAUSE — this login is at its limit until \(PaceFormat.clock("432000", now: start)); "
                                  + "\(Self.room(next, now: start)). Checkpoint, then run `pacer wait` in the background: it resumes on the switch."),
                "\(gate.out)")
        #expect(box.stateText.contains("\"switch\": \"later\""), "\(box.stateText)")
        let status = runPace(box, ["status", "--model", "opus", "--no-refresh"], extra: Fixtures.inSession(),
                             clock: PaceTestClock(start))
        #expect(status.status == 10, "\(status.out)")
        #expect(status.out.contains("paused: checkpoint and wait — the account switcher expects another login in the rotation to have room before this one resets"),
                "\(status.out)")
        // Informed: the numbers, and the next room beside the other logins.
        let informed = runPace(box, ["gate", "--model", "opus"], extra: Fixtures.inSession(["PACER_PACING": "informed"]),
                               clock: PaceTestClock(start))
        #expect(informed.out.contains(" — \(Self.room(next, now: start)); `pacer wait` holds for the switch\n"), "\(informed.out)")
    }

    @Test func theGatesPauseNamesANextRoomBeyondAWeekAndSaysStop() throws {
        let start = PaceTestClock().now
        let box = try PaceSandbox(metrics: Self.farOff)
        let next = start.addingTimeInterval(8 * 86_400)
        try Self.heartbeat(box, at: start, nextRoomAt: Self.stamp(next))
        let gate = runPace(box, ["gate", "--model", "opus"], extra: Fixtures.inSession(), clock: PaceTestClock(start))
        #expect(gate.status == 10, "\(gate.out)")
        #expect(gate.out.contains("; \(Self.room(next, now: start)), later than a wait holds for. Checkpoint, stop, and tell the user when room is back."),
                "\(gate.out)")
        #expect(box.stateText.contains("\"switch\": \"none\""), "\(box.stateText)")
    }
}
