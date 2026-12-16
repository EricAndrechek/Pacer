import Foundation
import PacerCore
import Testing
import PacerTestSandbox
@testable import PacerPace

/// Gate-only and informed pacing (`PacingMode`), and what a pause says when
/// another login can end it (`PaceRotation`, `PaceSwitchOutlook`).
///
/// Agents planned with the gate's numbers: a login at 68% of its week made
/// them keep fan-outs lean and pick weaker models, with two other logins
/// idle. Inside a session the gate now says go or pause and how to wait,
/// nothing more; a person in a terminal still gets the numbers. Fictional
/// accounts.
@Suite("pace: pacing modes and switch-aware pauses")
struct PacePacingModeTests {

    static let session = "0f3c9a12-aaaa-bbbb-cccc-1234567890ab"

    static func login(_ name: String, active: Bool, five: Double? = nil, seven: Double,
                      fiveReset: Int = 6000, sevenReset: Int = 400_000) -> String {
        var text = "pacer_account_info{account=\"\(name)\",name=\"x\",active=\"\(active)\"} 1\n"
        if let five {
            text += "pacer_rate_limit_used_ratio{account=\"\(name)\",window=\"five_hour\"} \(five)\n"
            text += "pacer_rate_limit_reset_seconds{account=\"\(name)\",window=\"five_hour\"} \(fiveReset)\n"
        }
        text += "pacer_rate_limit_used_ratio{account=\"\(name)\",window=\"seven_day\"} \(seven)\n"
        text += "pacer_rate_limit_reset_seconds{account=\"\(name)\",window=\"seven_day\"} \(sevenReset)\n"
        return text
    }

    /// The active login with room: GO.
    static let roomy = login("acct-main0000", active: true, five: 0.12, seven: 0.32)
        + login("acct-other000", active: false, five: 0.1, seven: 0.1)
    /// The active login at its 5-hour limit, another with room.
    static let fiveFull = login("acct-main0000", active: true, five: 0.99, seven: 0.32)
        + login("acct-other000", active: false, five: 0.1, seven: 0.1)
    /// An Ultra-style login at its weekly limit, resetting days away, and
    /// another with room: the case `wait` used to give up on at once.
    static let weekFull = login("acct-main0000", active: true, seven: 0.99, sevenReset: 300_000)
        + login("acct-other000", active: false, seven: 0.11)
    /// The same switched: the other login is now the active one.
    static let weekSwitched = login("acct-main0000", active: false, seven: 0.99, sevenReset: 300_000)
        + login("acct-other000", active: true, seven: 0.11)
    /// Alone at its weekly limit.
    static let weekFullAlone = login("acct-main0000", active: true, seven: 0.99, sevenReset: 300_000)

    /// A session's environment with the mode left to its own default.
    static func inSession(_ more: [String: String] = [:]) -> [String: String] {
        ["CLAUDE_CODE_SESSION_ID": session, "PACER_PACING": ""].merging(more) { $1 }
    }

    /// `nextRoomIn`: a `nextRoomAt` that many seconds after `updatedAt`, as
    /// a switcher with a target writes it (0: about now); nil leaves it out.
    static func heartbeat(_ box: PaceSandbox, holding: Bool = false, targets: [String] = ["acct-oth"],
                          active: String = "acct-mai", age: TimeInterval = 10,
                          nextRoomIn: TimeInterval? = nil) throws {
        let dir = box.dir.appendingPathComponent(".claude/pace")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let at = Date().addingTimeInterval(-age)
        let stamp = PaceFormat.utcStamp(at)
        let list = targets.map { "\"\($0)\"" }.joined(separator: ", ")
        let room = nextRoomIn.map { ", \"nextRoomAt\": \"\(PaceFormat.utcStamp(at.addingTimeInterval($0)))\"" } ?? ""
        try "{\"v\": 1, \"updatedAt\": \"\(stamp)\", \"active\": \"\(active)\", \"holding\": \(holding), \"targets\": [\(list)]\(room)}\n"
            .write(to: dir.appendingPathComponent("rotation.json"), atomically: true, encoding: .utf8)
    }

    static func hasPercent(_ text: String) -> Bool {
        text.range(of: #"\d+(\.\d+)?%"#, options: .regularExpression) != nil
    }

    /// Seen live on the first real switch (pacer-manager, 2026-11-24): the
    /// loop that switched wrote the account it had just switched to as a
    /// target. A target that is the heartbeat's own `active` is no switch to come.
    @Test func aHeartbeatNeverOffersTheActiveAccountAsATarget() throws {
        let path = TestSandbox.path + "pace-rotation-\(UUID().uuidString).json"
        defer { try? FileManager.default.removeItem(atPath: path) }
        let now = Date()
        try "{\"v\": 1, \"updatedAt\": \"\(PaceFormat.utcStamp(now))\", \"active\": \"a1b2c3d4\", \"holding\": false, \"targets\": [\"e5f6a7b8\", \"a1b2c3d4\"]}\n"
            .write(toFile: path, atomically: true, encoding: .utf8)
        let rotation = try #require(PaceRotation.read(path: path, now: now))
        #expect(rotation.targets == ["e5f6a7b8"])
        // A session on the account just switched to, with no other target: no switch is coming.
        #expect(!rotation.expectsSwitch(off: ["a1b2c3d4-full-org-id", "e5f6a7b8"]))
    }

    // MARK: - Which mode

    @Test func theModeComesFromTheFlagThenTheEnvironmentThenTheSessionFileThenTheDefault() throws {
        let home = TestSandbox.path + "pace-home-\(UUID().uuidString)"
        defer { try? FileManager.default.removeItem(atPath: home) }
        let file = try #require(PaceModeFile.path(home: home, sessionId: Self.session))
        let session = ["CLAUDE_CODE_SESSION_ID": Self.session]
        func resolved(_ flag: String?, _ env: [String: String]) throws -> PacingMode.Resolution {
            try PacingMode.resolve(flag: flag, environment: env, sessionFile: file)
        }

        #expect(try resolved(nil, session) == .init(mode: .gate, source: .sessionDefault))
        #expect(try PacingMode.resolve(flag: nil, environment: [:], sessionFile: nil)
                == .init(mode: .informed, source: .terminalDefault))

        // The session file decides only while the environment says nothing.
        #expect(PaceModeFile(path: file).write(.informed, now: Date()))
        #expect(try resolved(nil, session) == .init(mode: .informed, source: .sessionFile))
        // A repo set to gate-only keeps an agent's `pacer mode informed` out.
        let repo = session.merging(["PACER_PACING": "gate"]) { $1 }
        #expect(try resolved(nil, repo) == .init(mode: .gate, source: .environment))
        #expect(try resolved("informed", repo) == .init(mode: .informed, source: .flag))
        #expect(throws: (any Error).self) { try PacingMode.resolve(flag: "loud", environment: [:], sessionFile: nil) }
    }

    /// A typo in a repo's settings.json must not take every gate out of its
    /// exit-code contract: it is skipped, said once on stderr, and the next
    /// source decides.
    @Test func aBadPacingValueFallsBackWithAWarning() throws {
        let box = try PaceSandbox(metrics: Self.fiveFull)
        let env = Self.inSession(["PACER_PACING": "chatty"])
        let gate = runPace(box, ["gate", "--model", "opus"], extra: env)
        #expect(gate.status == 10, "\(gate.out)")
        #expect(gate.out.contains("pace: PACER_PACING 'chatty' is not a pacing mode (gate or informed); ignoring it.\n"),
                "\(gate.out)")
        #expect(gate.out.contains("pace: PAUSE — this login is at its limit"), "the session default, gate-only: \(gate.out)")
        let status = runPace(box, ["status", "--model", "opus", "--no-refresh"], extra: env)
        #expect(status.status == 10, "\(status.out)")
        let wait = runPace(box, ["wait", "--model", "opus"], extra: env, onSleep: { n in
            if n == 2 { try? box.setMetrics(Self.roomy) }
        })
        #expect(wait.status == 0, "\(wait.out)")
        // In a terminal the default is informed.
        let terminal = runPace(box, ["gate", "--model", "opus"], extra: ["PACER_PACING": "chatty"])
        #expect(terminal.status == 0, "\(terminal.out)")
        #expect(terminal.out.contains("pace: GO — 5h 12%"), "\(terminal.out)")
        // `--pacing` is named on the command itself, so a bad one is an error.
        #expect(runPace(box, ["gate", "--pacing", "chatty"]).status == 1)
    }

    @Test func aDamagedModeFileFallsBackWithAWarning() throws {
        let box = try PaceSandbox(metrics: Self.roomy)
        let file = try #require(PaceModeFile.path(home: box.dir.path, sessionId: Self.session))
        try FileManager.default.createDirectory(atPath: (file as NSString).deletingLastPathComponent,
                                                withIntermediateDirectories: true)
        try "{\n  \"mo".write(toFile: file, atomically: true, encoding: .utf8)
        let gate = runPace(box, ["gate", "--model", "opus"], extra: Self.inSession())
        #expect(gate.status == 0, "\(gate.out)")
        #expect(gate.out.contains("is unreadable; ignoring it (`pacer mode clear` removes it)."), "\(gate.out)")
        #expect(gate.out.contains("pace: GO."), "\(gate.out)")
    }

    @Test func pacerModeUnderAnExplicitEnvironmentSaysItHasNoEffect() throws {
        let box = try PaceSandbox(metrics: Self.roomy)
        let env = Self.inSession(["PACER_PACING": "gate"])
        let set = runPace(box, ["mode", "informed"], extra: env)
        #expect(set.out.hasPrefix("pacing: gate-only (PACER_PACING"), "\(set.out)")
        #expect(set.out.contains("PACER_PACING is set, and it outranks a session's `pacer mode`"), "\(set.out)")
        #expect(runPace(box, ["gate", "--model", "opus"], extra: env).out.hasPrefix("pace: GO."))
    }

    @Test func pacerModeSetsPrintsAndClearsTheSessionsChoice() throws {
        let box = try PaceSandbox(metrics: Self.roomy)
        let shown = runPace(box, ["mode"], extra: Self.inSession())
        #expect(shown.out.hasPrefix("pacing: gate-only (the default inside a Claude Code session)"), "\(shown.out)")

        let set = runPace(box, ["mode", "informed"], extra: Self.inSession())
        #expect(set.status == 0)
        #expect(set.out.hasPrefix("pacing: informed (set for this session with `pacer mode`)"), "\(set.out)")
        let go = runPace(box, ["gate"], extra: Self.inSession())
        #expect(go.out.contains("pace: GO — 5h 12%"), "\(go.out)")
        #expect(go.out.contains("Informed pacing is on"), "\(go.out)")

        _ = runPace(box, ["mode", "clear"], extra: Self.inSession())
        #expect(runPace(box, ["gate"], extra: Self.inSession()).out.hasPrefix("pace: GO."))

        // Another session is not affected by this one's choice.
        _ = runPace(box, ["mode", "informed"], extra: Self.inSession())
        let other = runPace(box, ["gate"], extra: Self.inSession(["CLAUDE_CODE_SESSION_ID": "77aa0000-1111"]))
        #expect(other.out.hasPrefix("pace: GO."), "\(other.out)")
    }

    @Test func pacerModeOutsideASessionPointsAtTheEnvironment() throws {
        let box = try PaceSandbox(metrics: Self.roomy)
        let result = runPace(box, ["mode", "informed"])
        #expect(result.status == 1)
        #expect(result.out.contains("Set PACER_PACING=gate or informed instead"), "\(result.out)")
        #expect(runPace(box, ["mode"]).out.hasPrefix("pacing: informed (the default outside a Claude Code session)"))
    }

    // MARK: - What gate-only says

    @Test func aGateOnlyGoIsJustGo() throws {
        let box = try PaceSandbox(metrics: Self.login("acct-main0000", active: true, five: 0.12, seven: 0.32))
        let result = runPace(box, ["gate", "--model", "opus"], extra: Self.inSession())
        #expect(result.status == 0)
        #expect(result.out == "pace: GO.\n", "\(result.out)")
        // With several logins and a session Pacer cannot place, it still says
        // whose verdict this is, without a number.
        let several = runPace(try PaceSandbox(metrics: Self.roomy), ["gate", "--model", "opus"], extra: Self.inSession())
        #expect(several.out.hasPrefix("pace: GO. (2 accounts signed in and this session could not be identified — this verdict is about the active login"),
                "\(several.out)")
        #expect(!Self.hasPercent(several.out), "\(several.out)")
    }

    @Test func aTerminalStillGetsTheNumbers() throws {
        let box = try PaceSandbox(metrics: Self.roomy)
        let result = runPace(box, ["gate"])
        #expect(result.out.hasPrefix("pace: GO — 5h 12%, 7d 32%"), "\(result.out)")
        #expect(!result.out.contains("Informed pacing is on"), "\(result.out)")
    }

    @Test func aGateOnlyPauseNamesTheOtherLoginWithoutAPercentage() throws {
        let box = try PaceSandbox(metrics: Self.fiveFull)
        let result = runPace(box, ["gate", "--model", "opus"], extra: Self.inSession())
        #expect(result.status == 10)
        #expect(result.out.hasPrefix("pace: PAUSE — this login is at its limit; another login has room"), "\(result.out)")
        #expect(result.out.contains("run `pacer wait` in the background"), "\(result.out)")
        #expect(!Self.hasPercent(result.out), "\(result.out)")
        #expect(box.stateText.contains("\"switch\": \"possible\""), "\(box.stateText)")
        // The full reason stays in the state file for informed readers.
        #expect(box.stateText.contains("5h at 99% >= safe limit"), "\(box.stateText)")

        let status = runPace(box, ["status", "--model", "opus", "--no-refresh"], extra: Self.inSession())
        #expect(status.status == 10)
        #expect(status.out.hasPrefix("paused: checkpoint and wait — another login has room"), "\(status.out)")
        #expect(!Self.hasPercent(status.out), "\(status.out)")
    }

    @Test func aPauseWithARunningSwitcherSaysTheSwitchIsComing() throws {
        let box = try PaceSandbox(metrics: Self.fiveFull)
        try Self.heartbeat(box)
        let result = runPace(box, ["gate", "--model", "opus"], extra: Self.inSession())
        #expect(result.status == 10, "a switch is coming, but this login is at its limit now")
        #expect(result.out.contains("the account switcher has a login with room to move to"), "\(result.out)")
        #expect(box.stateText.contains("\"switch\": \"expected\""), "\(box.stateText)")
        let status = runPace(box, ["status", "--model", "opus", "--no-refresh"], extra: Self.inSession())
        #expect(status.out.hasPrefix("paused: checkpoint and wait — the account switcher is moving"), "\(status.out)")
    }

    @Test func aHoldingSwitcherIsBelievedOverTheOtherLoginsNumbers() throws {
        let box = try PaceSandbox(metrics: Self.fiveFull)
        try Self.heartbeat(box, holding: true, targets: [])
        let result = runPace(box, ["gate", "--model", "opus"], extra: Self.inSession())
        #expect(result.out.hasPrefix("pace: PAUSE — this login is at its limit until "), "\(result.out)")
        #expect(box.stateText.contains("\"switch\": \"none\""), "\(box.stateText)")
    }

    @Test func aStaleHeartbeatIsAStoppedSwitcher() throws {
        let box = try PaceSandbox(metrics: Self.fiveFull)
        try Self.heartbeat(box, age: 600)
        let result = runPace(box, ["gate", "--model", "opus"], extra: Self.inSession())
        #expect(result.out.contains("another login has room"), "\(result.out)")
    }

    @Test func anInformedPauseAddsTheOtherLoginsAndWhatASwitchWouldDo() throws {
        let box = try PaceSandbox(metrics: Self.fiveFull)
        try Self.heartbeat(box)
        let result = runPace(box, ["gate", "--model", "opus"])
        #expect(result.out.contains("pace: PAUSE — 5h at 99% >= safe limit"), "\(result.out)")
        #expect(result.out.contains("other logins: 1 with room (5h 10%, 7d 10%) — the account switcher has a target with room"),
                "\(result.out)")
    }

    @Test func gateOnlyReportAndAccountsAnswerUnderAHeader() throws {
        let box = try PaceSandbox(metrics: Self.roomy)
        let report = runPace(box, ["report"], extra: Self.inSession())
        #expect(report.out.hasPrefix("pacer: gate-only pacing — these numbers answer the user's question."), "\(report.out)")
        #expect(report.out.contains("5h"), "\(report.out)")
        let accounts = runPace(box, ["accounts"], extra: Self.inSession())
        #expect(accounts.out.hasPrefix("pacer: gate-only pacing"), "\(accounts.out)")
        // json stays machine-readable.
        let json = runPace(box, ["json"], extra: Self.inSession())
        #expect(json.out.hasPrefix("{"), "\(json.out)")
        // A terminal gets no header.
        #expect(runPace(box, ["report"]).out.hasPrefix("5h"))
    }

    @Test func accountsSaysWhichLoginsHaveRoomAndWhichTheSwitcherWouldPick() throws {
        let box = try PaceSandbox(metrics: Self.weekFull + Self.login("acct-near000", active: false, seven: 0.95))
        try Self.heartbeat(box)
        let out = runPace(box, ["accounts"]).out
        #expect(out.contains("    spent until "), "\(out)")
        #expect(out.contains("    room · rotation target\n"), "\(out)")
        #expect(out.contains("    near its limit\n"), "\(out)")
        #expect(out.contains("no one login's % is the machine's capacity"), "\(out)")
    }

    @Test func aReportWithARunningSwitcherSaysRotationIsOn() throws {
        let box = try PaceSandbox(metrics: Self.fiveFull)
        try Self.heartbeat(box)
        let out = runPace(box, ["report"]).out
        #expect(out.contains("rotation: on — at this login's limit the account switcher moves sessions"), "\(out)")
    }

    // MARK: - wait and the switch

    @Test func aWaitHoldsAFarOffPauseForAnExpectedSwitchAndResumesOnIt() throws {
        let box = try PaceSandbox(metrics: Self.weekFull)
        try Self.heartbeat(box)
        let result = runPace(box, ["wait", "--model", "opus"], extra: Self.inSession(), onSleep: { n in
            if n == 2 { try? box.setMetrics(Self.weekSwitched) }
        })
        #expect(result.status == 0, "\(result.out)")
        #expect(result.out.contains("pace: paused — waiting for the account switcher to move to a login with room…"),
                "\(result.out)")
        #expect(result.out.contains("pace: room is back — switched to a login with room. Resume."), "\(result.out)")
        #expect(!Self.hasPercent(result.out), "\(result.out)")
    }

    @Test func withoutASwitcherAFarOffPauseStillChecksPointsAndStops() throws {
        let box = try PaceSandbox(metrics: Self.weekFullAlone)
        let result = runPace(box, ["wait", "--model", "opus"], extra: Self.inSession())
        #expect(result.status == 20, "\(result.out)")
        #expect(result.out.contains("beyond --max-wait. Checkpoint and stop; tell the user when it resets."), "\(result.out)")
        #expect(!Self.hasPercent(result.out), "\(result.out)")
    }

    @Test func aFarOffPauseWithNoSwitcherTellsTheUserRatherThanWaiting() throws {
        let box = try PaceSandbox(metrics: Self.weekFull)
        let result = runPace(box, ["gate", "--model", "opus"], extra: Self.inSession())
        #expect(result.out.contains("another login has room, and a switch to it ends the pause. Checkpoint, stop, and tell the user both."),
                "\(result.out)")
    }

    @Test func aWaitWithNoSwitcherButAnotherLoginWithRoomSaysSo() throws {
        let box = try PaceSandbox(metrics: Self.weekFull)
        let result = runPace(box, ["wait", "--model", "opus"], extra: Self.inSession())
        #expect(result.status == 20, "\(result.out)")
        #expect(result.out.contains("Another login has room: a switch to it would end the pause."), "\(result.out)")
    }

    /// With no next room, and with the one a switcher that has a target
    /// writes: about now (`nextRoomAt` = `updatedAt`, rewritten every loop).
    /// Once the grace is out, that must not start a hold of its own: it slid
    /// on with every rewrite until the paused window reset, days later
    /// (0.9.21 review).
    @Test func theSwitchGraceRunsOut() throws {
        for nextRoomIn in [nil, 0] as [TimeInterval?] {
            let box = try PaceSandbox(metrics: Self.weekFull)
            try Self.heartbeat(box, nextRoomIn: nextRoomIn)
            let result = runPace(box, ["wait", "--model", "opus", "--switch-grace", "0"], extra: Self.inSession())
            #expect(result.status == 20, "\(String(describing: nextRoomIn)): \(result.out)")
            #expect(result.out.contains("The account switcher did not switch within"), "\(result.out)")
            #expect(!result.out.contains("TEST: wait overran"), "\(result.out)")
        }
    }

    /// After the switch grace runs out, the stop must not record a switch to
    /// come: `expected` made an informed stop say "`pacer wait` resumes on
    /// the switch" right after "did not switch within 10m", and `status` say
    /// "the account switcher is moving to a login with room" (0.9.21 review).
    /// The switcher's target has room, so a switch by hand ends the pause:
    /// `possible`, and `status` says to stop.
    @Test func aSwitchGraceThatRanOutPromisesNoSwitch() throws {
        for informed in [false, true] {
            let box = try PaceSandbox(metrics: Self.weekFull)
            try Self.heartbeat(box, nextRoomIn: 0)
            let env = Self.inSession(informed ? ["PACER_PACING": "informed"] : [:])
            let result = runPace(box, ["wait", "--model", "opus", "--switch-grace", "0"], extra: env)
            #expect(result.status == 20, "\(result.out)")
            #expect(result.out.contains("The account switcher did not switch within"), "\(result.out)")
            #expect(!result.out.contains("resumes on the switch"), "\(result.out)")
            #expect(box.stateText.contains("\"switch\": \"possible\""), "\(box.stateText)")
            if informed {
                #expect(result.out.contains(" — a switch to one ends this pause\n"), "\(result.out)")
            } else {
                #expect(result.out.contains("Another login has room: a switch to it would end the pause."), "\(result.out)")
                let status = runPace(box, ["status", "--model", "opus", "--no-refresh"], extra: Self.inSession())
                #expect(status.status == 10, "\(status.out)")
                #expect(status.out.hasPrefix("paused: checkpoint and stop — the limit resets "), "\(status.out)")
                #expect(status.out.contains("another login has room, and a switch to it ends the pause"), "\(status.out)")
            }
        }
    }

    /// Gone across the wait's own looks for as long as a heartbeat stays
    /// fresh: a stopped switcher, before the grace is out. One look without
    /// it is not (`PaceNextRoomTests`).
    @Test func aSwitcherThatStopsMidWaitEndsTheHold() throws {
        let clock = PaceTestClock()
        let start = clock.now
        let box = try PaceSandbox(metrics: Self.weekFull)
        try Self.heartbeat(box)
        let result = runPace(box, ["wait", "--model", "opus"], extra: Self.inSession(), clock: clock, onSleep: { n in
            if n == 2 {
                try? FileManager.default.removeItem(at: box.dir.appendingPathComponent(".claude/pace/rotation.json"))
            }
        })
        #expect(result.status == 20, "\(result.out)")
        let held = clock.now.timeIntervalSince(start)
        #expect(held > PaceRotation.freshFor && held < 600, "\(held)")
        #expect(!result.out.contains("did not switch within"), "\(result.out)")
    }

    // MARK: - wait and a switch Pacer's data has not caught up with (#531)

    /// Seen live (2026-11-25): a wait held a far-off pause for the
    /// switcher, the switcher switched, and the wait's next look still found
    /// the old login in Pacer's data while the heartbeat no longer offered a
    /// target. It exited 20 on the old login's week; a gate a moment later
    /// said GO.
    @Test func aWaitThatSeesTheSwitchBeforePacersDataResumesOnTheNewLogin() throws {
        let box = try PaceSandbox(metrics: Self.weekFull)
        try Self.heartbeat(box)
        let login = PaceLoginChangeTests.Login("acct-main0000")
        let result = runPace(box, ["wait", "--model", "opus"], extra: Self.inSession(), onSleep: { n in
            if n == 2 {
                // The switch: the switcher has nothing left to move to, and
                // the app has written the new login. Its data still has the
                // old one.
                try? Self.heartbeat(box, targets: [], active: "acct-oth")
                login.set("acct-other000", changed: -1)
            }
            if n == 4 { try? box.setMetrics(Self.weekSwitched) }
        }, nap: { _ in }, marker: login.read)
        #expect(result.status == 0, "\(result.out)")
        #expect(result.out.contains("pace: room is back — switched to a login with room. Resume."), "\(result.out)")
        #expect(!result.out.contains("Checkpoint and stop"), "\(result.out)")
        #expect(box.stateText.contains("\"status\": \"go\""))
        #expect(box.stateText.contains("\"account\": \"acct-other000\""))
    }

    @Test func aWaitStartedJustAfterASwitchJudgesTheNewLogin() throws {
        // No switcher: the login moved a second ago (by hand), and the data
        // still names the old login, at its week's limit days from a reset.
        let box = try PaceSandbox(metrics: Self.weekFull)
        let login = PaceLoginChangeTests.Login("acct-other000", changed: -1)
        let result = runPace(box, ["wait", "--model", "opus"], extra: Self.inSession(), onSleep: { n in
            if n == 1 { try? box.setMetrics(Self.weekSwitched) }
        }, nap: { _ in }, marker: login.read)
        #expect(result.status == 0, "\(result.out)")
        #expect(result.out.contains("pace: the login switched — waiting for Pacer's data to follow it"), "\(result.out)")
        #expect(!result.out.contains("Checkpoint and stop"), "\(result.out)")
        #expect(box.stateText.contains("\"account\": \"acct-other000\""))
    }

    @Test func aWaitLooksAgainForTheNewLoginAsAGateDoes() throws {
        // Pacer's data follows the switch within the gate's few looks: no
        // hold, no sleep, judged on the new login straight away.
        let box = try PaceSandbox(metrics: Self.weekFull)
        let login = PaceLoginChangeTests.Login("acct-other000", changed: -1)
        var naps = 0, sleeps = 0
        let result = runPace(box, ["wait", "--model", "opus"], extra: Self.inSession(), onSleep: { sleeps = $0 }, nap: { _ in
            naps += 1
            if naps == 3 { try? box.setMetrics(Self.weekSwitched) }
        }, marker: login.read)
        #expect(result.status == 0, "\(result.out)")
        #expect(naps == 3)
        #expect(sleeps == 0, "\(result.out)")
        #expect(!result.out.contains("waiting for Pacer's data"), "\(result.out)")
        #expect(box.stateText.contains("\"account\": \"acct-other000\""))
    }

    @Test func aWaitWhoseSwitcherHasSwitchedHoldsForPacersData() throws {
        // The switcher switches, and Pacer has not noticed yet: no new login
        // written down, the old one still in the data. The switch the wait
        // was holding for is made, not called off.
        let box = try PaceSandbox(metrics: Self.weekFull)
        try Self.heartbeat(box)
        let result = runPace(box, ["wait", "--model", "opus"], extra: Self.inSession(), onSleep: { n in
            if n == 2 { try? Self.heartbeat(box, targets: [], active: "acct-oth") }
            if n == 4 { try? box.setMetrics(Self.weekSwitched) }
        }, nap: { _ in })
        #expect(result.status == 0, "\(result.out)")
        #expect(result.out.contains("pace: room is back — switched to a login with room. Resume."), "\(result.out)")
    }

    @Test func aSwitcherAlreadyOnAnotherLoginStartsNoHold() throws {
        // A heartbeat that says it is elsewhere, with no switch this wait was
        // told of, is judged as a gate judges it: nothing is coming.
        let box = try PaceSandbox(metrics: Self.weekFull)
        try Self.heartbeat(box, targets: [], active: "acct-oth")
        let result = runPace(box, ["wait", "--model", "opus"], extra: Self.inSession(), nap: { _ in })
        #expect(result.status == 20, "\(result.out)")
    }

    @Test func aLastingDisagreementWithTheLoginStillStops() throws {
        // The login moved an hour ago and the data has not followed: not lag,
        // so the wait judges what Pacer says, as a gate does.
        let box = try PaceSandbox(metrics: Self.weekFullAlone)
        let login = PaceLoginChangeTests.Login("acct-other000", changed: -3_600)
        var naps = 0
        let result = runPace(box, ["wait", "--model", "opus"], extra: Self.inSession(),
                             nap: { _ in naps += 1 }, marker: login.read)
        #expect(result.status == 20, "\(result.out)")
        #expect(naps == 0)
    }

    @Test func anInformedWaitStillPrintsTheNumbers() throws {
        let box = try PaceSandbox(metrics: Self.weekFull)
        try Self.heartbeat(box)
        let result = runPace(box, ["wait", "--model", "opus"], onSleep: { n in
            if n == 2 { try? box.setMetrics(Self.weekSwitched) }
        })
        #expect(result.status == 0, "\(result.out)")
        #expect(result.out.contains("7d at 99% >= safe limit"), "\(result.out)")
        #expect(result.out.contains("— headroom on the new login (7d 11%). Resume."), "\(result.out)")
    }
}
