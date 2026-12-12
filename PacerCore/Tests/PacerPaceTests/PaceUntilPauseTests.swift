import Foundation
import PacerCore
import Testing
@testable import PacerPace

/// `wait --until-pause`: the push at the pause. Seven sessions on one login at
/// about 31%/h gated once per wave and found out from the hard limit,
/// mid-turn; an armed `--through-next-pause` is silent at the pause by
/// design. This exits 10 the moment the gate would say PAUSE. Fictional
/// accounts.
@Suite("pace: a wait that exits at the pause")
struct PaceUntilPauseTests {

    static func five(_ ratio: String, resets: Int = 6_000, account: String = "acct-0001",
                     active: Bool = true, seven: String = "0.30") -> String {
        """
        pacer_rate_limit_used_ratio{account="\(account)",window="five_hour"} \(ratio)
        pacer_rate_limit_reset_seconds{account="\(account)",window="five_hour"} \(resets)
        pacer_rate_limit_used_ratio{account="\(account)",window="seven_day"} \(seven)
        pacer_rate_limit_reset_seconds{account="\(account)",window="seven_day"} 300000
        pacer_account_info{account="\(account)",name="a",active="\(active)"} 1

        """
    }

    static func lines(_ text: String) -> [Substring] {
        text.split(separator: "\n", omittingEmptySubsequences: true)
    }

    /// Room, quietly, writing nothing; then the gate would pause: one line,
    /// the gate's own, exit 10, and the pause recorded for `status` readers.
    @Test func itWatchesQuietlyAndExitsAtThePause() throws {
        let box = try PaceSandbox(metrics: Self.five("0.40"))
        var polls = 0
        var stateWhileGo = "unset"
        let result = runPace(box, ["wait", "--until-pause"], onSleep: { n in
            polls = n
            if n == 1 { stateWhileGo = box.stateText }
            if n == 2 { try? box.setMetrics(Self.five("0.99")) }
        })
        #expect(result.status == 10, "\(result.out)")
        #expect(polls == 2, "\(result.out)")
        #expect(stateWhileGo.isEmpty, "it wrote a verdict while there was room: \(stateWhileGo)")
        #expect(Self.lines(result.out).count == 1, "\(result.out)")
        #expect(result.out.hasPrefix("pace: PAUSE — 5h at 99% >= safe limit "), "\(result.out)")
        #expect(result.out.contains(", resets in 1h 40m ("), "\(result.out)")
        #expect(box.stateText.contains("\"status\": \"paused\""), "\(box.stateText)")
        #expect(box.stateText.contains("\"tripWindow\": \"5h\""), "\(box.stateText)")
        // The verdict a `status` reader now finds is the pause.
        #expect(runPace(box, ["status", "--no-refresh"]).status == 10)
    }

    /// Short of room already: exit 10 at once, without a single sleep.
    @Test func roomShortAtTheStartExitsAtOnce() throws {
        let box = try PaceSandbox(metrics: Self.five("0.99"))
        var polls = 0
        let result = runPace(box, ["wait", "--until-pause"], onSleep: { polls = $0 })
        #expect(result.status == 10, "\(result.out)")
        #expect(polls == 0)
        #expect(Self.lines(result.out).count == 1, "\(result.out)")
    }

    /// A switch onto a login with room keeps it watching, now that login:
    /// the old one filling is no longer this session's pause; the new one
    /// filling is.
    @Test func itFollowsALoginSwitch() throws {
        let box = try PaceSandbox(metrics: Self.five("0.90", account: "org-work")
                                  + Self.five("0.20", account: "org-home", active: false))
        var polls = 0
        let result = runPace(box, ["wait", "--until-pause"], onSleep: { n in
            polls = n
            // The switch: org-home is the login now, with room.
            if n == 1 {
                try? box.setMetrics(Self.five("0.90", account: "org-work", active: false)
                                    + Self.five("0.20", account: "org-home"))
            }
            // The login left behind fills: not this session's any more.
            if n == 2 {
                try? box.setMetrics(Self.five("0.99", account: "org-work", active: false)
                                    + Self.five("0.30", account: "org-home"))
            }
            if n == 4 {
                try? box.setMetrics(Self.five("0.99", account: "org-work", active: false)
                                    + Self.five("0.99", account: "org-home"))
            }
        })
        #expect(result.status == 10, "\(result.out)")
        #expect(polls == 4, "it stopped on the login it had left:\n\(result.out)")
        #expect(box.stateText.contains("\"tripAccount\": \"org-home\""), "\(box.stateText)")
    }

    /// An explicit `--account` stays on that login, as `gate --account` does.
    @Test func anExplicitAccountIsWatchedWhateverTheActiveLogin() throws {
        let box = try PaceSandbox(metrics: Self.five("0.20", account: "org-work")
                                  + Self.five("0.40", account: "org-home", active: false))
        var polls = 0
        let result = runPace(box, ["wait", "--until-pause", "--account", "org-home"], onSleep: { n in
            polls = n
            if n == 2 {
                try? box.setMetrics(Self.five("0.20", account: "org-work")
                                    + Self.five("0.99", account: "org-home", active: false))
            }
        })
        #expect(result.status == 10, "\(result.out)")
        #expect(polls == 2, "\(result.out)")
    }

    /// `--window 7d` watches the week only: the 5-hour window filling is not
    /// the pause it was asked about.
    @Test func itWatchesOnlyTheWindowItIsGiven() throws {
        let box = try PaceSandbox(metrics: Self.five("0.40"))
        var polls = 0
        let result = runPace(box, ["wait", "--until-pause", "--window", "7d"], onSleep: { n in
            polls = n
            if n == 1 { try? box.setMetrics(Self.five("0.99")) }
            if n == 3 { try? box.setMetrics(Self.five("0.99", seven: "0.995")) }
        })
        #expect(result.status == 10, "\(result.out)")
        #expect(polls == 3, "\(result.out)")
        #expect(result.out.hasPrefix("pace: PAUSE — 7d at "), "\(result.out)")
        // A selector that matches nothing is a typo, not a free pass.
        #expect(runPace(try PaceSandbox(metrics: Self.five("0.40")),
                        ["wait", "--until-pause", "--window", "fable"]).status == 1)
    }

    /// The gate's settings are its settings: a session that gated at a cap
    /// is told at that cap.
    @Test func itJudgesByTheGatesSettings() throws {
        let box = try PaceSandbox(metrics: Self.five("0.40"))
        #expect(runPace(box, ["gate", "--cap", "85"]).status == 0)
        let result = runPace(box, ["wait", "--until-pause"], onSleep: { n in
            if n == 1 { try? box.setMetrics(Self.five("0.86")) }
        })
        #expect(result.status == 10, "\(result.out)")
        #expect(result.out.contains(">= cap 85%"), "\(result.out)")
    }

    /// No pause within `--max-wait`: 0 (room remains, re-arm), one line. Not
    /// 20, which tells a session to stop and tell the user.
    @Test func noPauseWithinMaxWaitIsZero() throws {
        let box = try PaceSandbox(metrics: Self.five("0.40"))
        final class Clock: @unchecked Sendable {
            private let lock = NSLock()
            private var at = Date()
            private(set) var sleeps = 0
            var now: Date { lock.withLock { at } }
            func sleep(_ s: TimeInterval) { lock.withLock { at = at.addingTimeInterval(s); sleeps += 1 } }
        }
        let clock = Clock()
        let capture = PaceCapture()
        let io = PaceIO(out: capture.append, err: capture.append, now: { clock.now },
                        sleep: { clock.sleep($0) }, get: { PaceHTTP.get($0) }, gitBranch: { _ in nil })
        let env = ["HOME": box.dir.path, "PATH": "/usr/bin:/bin", "PACER_API": "file://\(box.dir.path)",
                   "PACE_STATE": box.stateURL.path]
        let status = Pace.run(["wait", "--until-pause", "--max-wait", "60"], environment: env, io: io)
        #expect(status == 0, "\(capture.text)")
        #expect(capture.text.contains("Re-arm"), "\(capture.text)")
        // Looks at 0, 15, 30, 45 and 60 seconds: four sleeps of the default 15.
        #expect(clock.sleeps == 4, "\(capture.text)")
        #expect(Self.lines(capture.text).count == 1, "\(capture.text)")
        #expect(capture.text.contains("Re-arm `pacer wait --until-pause`"), "\(capture.text)")
        #expect(box.stateText.isEmpty, "\(box.stateText)")
    }

    /// No Pacer: 2, "no signal", as everywhere. A restart mid-watch is held
    /// through; Pacer gone past `--max-age` is 2.
    @Test func noSignalIsTwo() throws {
        let none = runPace(try PaceSandbox(metrics: nil), ["wait", "--until-pause", "--retries", "1"])
        #expect(none.status == 2, "\(none.out)")
        #expect(none.out.contains("no Pacer to read"), "\(none.out)")

        let box = try PaceSandbox(metrics: Self.five("0.40"))
        let restart = runPace(box, ["wait", "--until-pause", "--retries", "1", "--interval", "5"], onSleep: { n in
            if n == 1 { try? FileManager.default.removeItem(at: box.metricsURL) }
            if n == 2 { try? box.setMetrics(Self.five("0.99")) }
        })
        #expect(restart.status == 10, "\(restart.out)")
        #expect(Self.lines(restart.out).count == 1, "\(restart.out)")

        try box.setMetrics(Self.five("0.40"))
        let gone = runPace(box, ["wait", "--until-pause", "--retries", "1", "--interval", "5",
                                 "--max-age", "10"], onSleep: { n in
            if n == 1 { try? FileManager.default.removeItem(at: box.metricsURL) }
        })
        #expect(gone.status == 2, "\(gone.out)")
    }

    /// Gate-only pacing (a session's default): the gate-only PAUSE line, no
    /// percentage.
    @Test func aGateOnlyPauseSaysNoPercentages() throws {
        let box = try PaceSandbox(metrics: Self.five("0.40"))
        let result = runPace(box, ["wait", "--until-pause", "--model", "opus"],
                             extra: ["CLAUDE_CODE_SESSION_ID": "0f3c9a12-aaaa-bbbb-cccc-1234567890ab",
                                     "PACER_PACING": "gate"],
                             onSleep: { n in if n == 1 { try? box.setMetrics(Self.five("0.99")) } })
        #expect(result.status == 10, "\(result.out)")
        #expect(result.out.hasPrefix("pace: PAUSE — this login is at its limit until "), "\(result.out)")
        #expect(result.out.range(of: #"\d+(\.\d+)?%"#, options: .regularExpression) == nil, "\(result.out)")
    }

    /// The two armed waits are opposite ends of a pause, run side by side.
    @Test func bothArmedWaitsAtOnceAreRefused() throws {
        let box = try PaceSandbox(metrics: Self.five("0.40"))
        let result = runPace(box, ["wait", "--until-pause", "--through-next-pause"])
        #expect(result.status == 1, "\(result.out)")
        #expect(result.out.contains("run them as two waits"), "\(result.out)")
    }

    /// The run log records the flag by name.
    @Test func theFlagIsKnownToTheRunLog() {
        #expect(Pace.flagNames.contains("until-pause"))
        #expect(CLIRunLog.flagNames(["--until-pause", "--max-wait", "60"], known: Pace.flagNames)
                == ["max-wait", "until-pause"])
    }
}
