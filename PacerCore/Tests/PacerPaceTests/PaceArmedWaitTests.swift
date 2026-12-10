import Foundation
import PacerCore
import Testing
import PacerTestSandbox
@testable import PacerPace

/// A `wait` armed before the pause (#612). A session stopped at the hard
/// limit cannot start a wait of its own, so on 2026-12-09 nothing woke the
/// sessions that ran into it: the owner did, one by one. An armed wait is
/// already running when that happens. Fictional accounts.
@Suite("pace: a wait armed before the pause")
struct PaceArmedWaitTests {

    static func five(_ ratio: String, resets: Int = 600, account: String = "acct-0001",
                     active: Bool = true) -> String {
        """
        pacer_rate_limit_used_ratio{account="\(account)",window="five_hour"} \(ratio)
        pacer_rate_limit_reset_seconds{account="\(account)",window="five_hour"} \(resets)
        pacer_account_info{account="\(account)",name="a",active="\(active)"} 1

        """
    }

    static func lines(_ text: String) -> [Substring] {
        text.split(separator: "\n", omittingEmptySubsequences: true)
    }

    /// GO: it stays, quietly, writing nothing. The gate trips: it holds the
    /// pause. The window resets: it exits 0 with one line, which says to arm
    /// the next one.
    @Test func anArmedWaitStaysThroughAGoAndWaitsOutTheNextPause() throws {
        let box = try PaceSandbox(metrics: Self.five("0.40"))
        var polls = 0
        var stateWhileGo = "unset"
        let result = runPace(box, ["wait", "--through-next-pause", "--interval", "5"], onSleep: { n in
            polls = n
            if n == 2 { stateWhileGo = box.stateText }
            // Usage climbs past the limit (98% with no burn measured).
            if n == 3 { try? box.setMetrics(Self.five("0.99")) }
            // The next cycle.
            if n == 5 { try? box.setMetrics(Self.five("0.03", resets: 18_000)) }
        })
        #expect(result.status == 0, "\(result.out)")
        #expect(polls == 5, "\(result.out)")
        #expect(stateWhileGo.isEmpty, "an armed wait wrote a verdict while GO: \(stateWhileGo)")
        #expect(Self.lines(result.out).count == 1, "\(result.out)")
        #expect(result.out.contains("pace: reset — the 5h window rolled over"), "\(result.out)")
        #expect(result.out.hasSuffix("Resume. Re-arm `pacer wait --through-next-pause` in the background.\n"),
                "\(result.out)")
        #expect(box.stateText.contains("\"status\": \"go\""))
        #expect(box.stateText.contains("reset — 5h rolled over"))
    }

    /// Once tripped it is a `wait`: the pause is recorded as one, for every
    /// `status` reader.
    @Test func anArmedWaitRecordsThePauseItHolds() throws {
        let box = try PaceSandbox(metrics: Self.five("0.40"))
        var whilePaused = ""
        let result = runPace(box, ["wait", "--through-next-pause"], onSleep: { n in
            if n == 1 { try? box.setMetrics(Self.five("0.99")) }
            if n == 3 { whilePaused = box.stateText }
            if n == 4 { try? box.setMetrics(Self.five("0.03", resets: 18_000)) }
        })
        #expect(result.status == 0, "\(result.out)")
        #expect(whilePaused.contains("\"status\": \"paused\""), "\(whilePaused)")
        #expect(whilePaused.contains("waiting for 5h reset"), "\(whilePaused)")
    }

    /// A pause that resets beyond `--max-wait`: checkpoint and stop, 20.
    @Test func anArmedWaitPastMaxWaitStops() throws {
        let box = try PaceSandbox(metrics: Self.five("0.40"))
        let result = runPace(box, ["wait", "--through-next-pause", "--max-wait", "600"], onSleep: { n in
            if n == 2 { try? box.setMetrics(Self.five("0.99", resets: 7_200)) }
        })
        #expect(result.status == 20, "\(result.out)")
        #expect(Self.lines(result.out).count == 1, "\(result.out)")
        #expect(result.out.contains("beyond max-wait. Checkpoint and stop"), "\(result.out)")
        #expect(!result.out.contains("Re-arm"), "\(result.out)")
    }

    /// No Pacer at all: 2, one line.
    @Test func anArmedWaitWithNoPacerExits2() throws {
        let box = try PaceSandbox(metrics: nil)
        let result = runPace(box, ["wait", "--through-next-pause", "--retries", "1"])
        #expect(result.status == 2, "\(result.out)")
        #expect(Self.lines(result.out).count == 1, "\(result.out)")
        #expect(result.out.contains("no Pacer to read"), "\(result.out)")
    }

    /// Pacer restarting while armed is not the end of the watch; Pacer gone
    /// for longer than `--max-age` is, with 2.
    @Test func anArmedWaitHoldsThroughARestartAndStopsWhenPacerIsGone() throws {
        let box = try PaceSandbox(metrics: Self.five("0.40"))
        var polls = 0
        let back = runPace(box, ["wait", "--through-next-pause", "--interval", "5", "--retries", "1"], onSleep: { n in
            polls = n
            if n == 1 { try? FileManager.default.removeItem(at: box.metricsURL) }
            if n == 2 { try? box.setMetrics(Self.five("0.99")) }
            if n == 4 { try? box.setMetrics(Self.five("0.03", resets: 18_000)) }
        })
        #expect(back.status == 0, "\(back.out)")
        #expect(polls == 4, "\(back.out)")
        #expect(Self.lines(back.out).count == 1, "\(back.out)")

        try box.setMetrics(Self.five("0.40"))
        let gone = runPace(box, ["wait", "--through-next-pause", "--interval", "5", "--retries", "1",
                                 "--max-age", "10"], onSleep: { n in
            if n == 1 { try? FileManager.default.removeItem(at: box.metricsURL) }
        })
        #expect(gone.status == 2, "\(gone.out)")
        #expect(Self.lines(gone.out).count == 1, "\(gone.out)")
    }

    /// `--account` judges that login, not the active one: the active login
    /// has room, the named one is at its limit, and the wait holds for it.
    @Test func anArmedWaitJudgesTheAccountItIsGiven() throws {
        let box = try PaceSandbox(metrics: Self.five("0.40", account: "acct-work")
                                  + Self.five("0.99", account: "acct-home", active: false))
        var polls = 0
        let result = runPace(box, ["wait", "--through-next-pause", "--account", "acct-home"], onSleep: { n in
            polls = n
            if n == 2 {
                try? box.setMetrics(Self.five("0.40", account: "acct-work")
                                    + Self.five("0.02", resets: 18_000, account: "acct-home", active: false))
            }
        })
        #expect(result.status == 0, "\(result.out)")
        #expect(polls == 2, "it judged the active login, which never paused:\n\(result.out)")
        #expect(result.out.contains("Re-arm"), "\(result.out)")
    }

    /// Gate-only pacing (a session's default): one line, no percentage.
    @Test func aGateOnlyArmedWaitSaysNoPercentages() throws {
        let box = try PaceSandbox(metrics: Self.five("0.40"))
        let result = runPace(box, ["wait", "--through-next-pause", "--model", "opus"],
                             extra: ["CLAUDE_CODE_SESSION_ID": "0f3c9a12-aaaa-bbbb-cccc-1234567890ab",
                                     "PACER_PACING": "gate"],
                             onSleep: { n in
            if n == 2 { try? box.setMetrics(Self.five("0.99")) }
            if n == 3 { try? box.setMetrics(Self.five("0.03", resets: 18_000)) }
        })
        #expect(result.status == 0, "\(result.out)")
        #expect(result.out == "pace: room is back — the limit reset. Resume. Re-arm `pacer wait --through-next-pause` in the background.\n",
                "\(result.out)")
        #expect(result.out.range(of: #"\d+(\.\d+)?%"#, options: .regularExpression) == nil)
    }

    /// A plain `wait` at headroom still leaves at once.
    @Test func aPlainWaitAtHeadroomStillLeavesAtOnce() throws {
        let box = try PaceSandbox(metrics: Self.five("0.40"))
        var polls = 0
        let result = runPace(box, ["wait"], onSleep: { polls = $0 })
        #expect(result.status == 0)
        #expect(polls == 0)
        #expect(!result.out.contains("Re-arm"))
    }
}
