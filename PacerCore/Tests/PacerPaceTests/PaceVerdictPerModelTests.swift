import Foundation
import Testing
@testable import PacerPace

/// #530: an orchestrator whose fan-out runs two models gates once for each,
/// and each model's subagents answer from their own model's gate. The state
/// file kept one verdict, so `gate --model sonnet` then `gate --model opus`
/// left the Sonnet subagents with "unknown: last gate was for 'opus'".
/// Fictional accounts.
@Suite("pace: one verdict per model in a state file")
struct PaceVerdictPerModelTests {

    /// Room on every account-wide window; Opus's own weekly cap is spent.
    static let opusCapped = """
    pacer_rate_limit_used_ratio{account="org-work",window="five_hour"} 0.40
    pacer_rate_limit_reset_seconds{account="org-work",window="five_hour"} 6000
    pacer_rate_limit_used_ratio{account="org-work",window="seven_day"} 0.30
    pacer_rate_limit_reset_seconds{account="org-work",window="seven_day"} 300000
    pacer_rate_limit_used_ratio{account="org-work",window="weekly_scoped|Opus|"} 0.99
    pacer_rate_limit_reset_seconds{account="org-work",window="weekly_scoped|Opus|"} 300000
    pacer_account_info{account="org-work",name="w",active="true"} 1
    """

    @Test func eachModelAnswersFromItsOwnGate() throws {
        let box = try PaceSandbox(metrics: Self.opusCapped)
        #expect(runPace(box, ["gate", "--model", "sonnet"]).status == 0)
        #expect(runPace(box, ["gate", "--model", "opus"]).status == 10)
        let log = PaceRequestLog()
        let sonnet = runPace(box, ["status", "--model", "sonnet"], onGet: log.record)
        #expect(sonnet.status == 0, "\(sonnet.out)")
        #expect(sonnet.out.hasPrefix("go"), "\(sonnet.out)")
        let opus = runPace(box, ["status", "--model", "opus"], onGet: log.record)
        #expect(opus.status == 10, "\(opus.out)")
        #expect(opus.out.contains("Opus at 99%"), "\(opus.out)")
        // Both are file reads.
        #expect(log.all.isEmpty, "\(log.all)")
        // A reader that names no model gets the latest verdict, as it did.
        #expect(runPace(box, ["status"]).status == 10)
        // A model nobody gated is still refused, not handed another's verdict.
        let fable = runPace(box, ["status", "--model", "fable"])
        #expect(fable.status == 3)
        #expect(fable.out.hasPrefix("unknown: last gate was for 'opus', not 'fable'"), "\(fable.out)")
    }

    @Test func eachVerdictKeepsItsOwnExpiry() throws {
        let box = try PaceSandbox(metrics: Self.opusCapped)
        #expect(runPace(box, ["gate", "--model", "sonnet", "--window", "5h"]).status == 0)
        try age(box, by: 7200)
        #expect(runPace(box, ["gate", "--model", "opus"]).status == 10)

        // Opus's verdict is fresh: read from the file.
        let fresh = PaceRequestLog()
        #expect(runPace(box, ["status", "--model", "opus"], onGet: fresh.record).status == 10)
        #expect(fresh.all.isEmpty, "\(fresh.all)")

        // Sonnet's went stale on its own clock and is re-gated by its own
        // settings, once.
        let log = PaceRequestLog()
        let sonnet = runPace(box, ["status", "--model", "sonnet"], onGet: log.record)
        #expect(sonnet.status == 0, "\(sonnet.out)")
        #expect(sonnet.out.contains("the verdict was 120m old — re-gated"), "\(sonnet.out)")
        #expect(log.count("metrics") == 1)
        let state = PaceStateFile(path: box.stateURL.path)
        let sonnetVerdict = try #require(state.verdict(for: PaceStateFile.slotKey(model: "sonnet", auto: false, accountFlag: "")))
        #expect(sonnetVerdict.quoted("window") == "5h")
        #expect((sonnetVerdict.age(now: Date()) ?? 9_999) < 60)

        // And the re-gate left Opus's verdict alone.
        let after = PaceRequestLog()
        #expect(runPace(box, ["status", "--model", "opus"], onGet: after.record).status == 10)
        #expect(after.all.isEmpty, "\(after.all)")
        #expect(runPace(box, ["status", "--model", "sonnet"], onGet: after.record).status == 0)
        #expect(after.all.isEmpty, "\(after.all)")
    }

    @Test func anOlderReaderSeesTheLatestVerdictAndAnOlderWriterDegradesToUnknown() throws {
        let box = try PaceSandbox(metrics: Self.opusCapped)
        _ = runPace(box, ["gate", "--model", "sonnet"])
        _ = runPace(box, ["gate", "--model", "opus"])
        // Still one JSON object.
        let object = try #require(try JSONSerialization.jsonObject(with: Data(box.stateText.utf8)) as? [String: Any])
        #expect(object["model"] as? String == "opus")
        #expect(object["status"] as? String == "paused")
        // An older `pacer` reads the first line naming each key: every one of
        // them is the latest verdict's.
        let lines = box.stateText.split(separator: "\n")
        let topLevel = lines.prefix { !$0.contains("\"verdicts\"") }
        for key in ["status", "model", "cap", "margin", "note", "updatedAt", "goUntil", "login", "account"] {
            let first = lines.first { $0.contains("\"\(key)\"") }
            #expect(first.map { line in topLevel.contains { $0 == line } } == true, "\(key)")
        }

        // A file an older `pacer` wrote has no per-model verdicts: a Sonnet
        // reader gets the refusal it always did, never a crash or Opus's pause.
        let older = box.stateText.components(separatedBy: ",\n  \"verdicts\": {")[0] + "\n}\n"
        try older.write(to: box.stateURL, atomically: true, encoding: .utf8)
        let sonnet = runPace(box, ["status", "--model", "sonnet"])
        #expect(sonnet.status == 3, "\(sonnet.out)")
        #expect(sonnet.out.hasPrefix("unknown: last gate was for 'opus', not 'sonnet'"), "\(sonnet.out)")
        // And a gate for another model keeps the older `pacer`'s verdict as
        // that model's own.
        _ = runPace(box, ["gate", "--model", "sonnet"])
        #expect(runPace(box, ["status", "--model", "opus"]).status == 10)
        #expect(runPace(box, ["status", "--model", "sonnet"]).status == 0)
    }

    @Test func aWaitTakesItsOwnModelsGate() throws {
        let fiveAt90 = """
        pacer_rate_limit_used_ratio{account="org-work",window="five_hour"} 0.90
        pacer_rate_limit_reset_seconds{account="org-work",window="five_hour"} 6000
        pacer_account_info{account="org-work",name="w",active="true"} 1
        """
        let box = try PaceSandbox(metrics: fiveAt90)
        #expect(runPace(box, ["gate", "--model", "sonnet", "--cap", "85"]).status == 10)
        #expect(runPace(box, ["gate", "--model", "opus"]).status == 0)
        // Sonnet's wait judges by Sonnet's gate: its cap, and its pause.
        let wait = runPace(box, ["wait", "--model", "sonnet"], onSleep: { n in
            if n == 1 { try? box.setMetrics(fiveAt90.replacingOccurrences(of: "} 0.90", with: "} 0.10")) }
        })
        #expect(wait.status == 0, "\(wait.out)")
        #expect(wait.out.contains("waiting by the gate's settings (--cap 85)"), "\(wait.out)")
        #expect(wait.out.contains("usage fell"), "it waited instead of resuming at once: \(wait.out)")
        // Opus's GO is still there for Opus.
        #expect(runPace(box, ["status", "--model", "opus"]).status == 0)
    }

    @Test func anAccountGatedByNameKeepsItsOwnVerdict() throws {
        let box = try PaceSandbox(metrics: PaceFixtures.metrics)
        #expect(runPace(box, ["gate", "--model", "opus", "--account", "org-home", "--cap", "50"]).status == 10)
        #expect(runPace(box, ["gate", "--model", "opus"]).status == 0)
        let home = runPace(box, ["status", "--model", "opus", "--account", "org-home"])
        #expect(home.status == 10, "\(home.out)")
        #expect(runPace(box, ["status", "--model", "opus"]).status == 0)
    }

    @Test func slotKeys() {
        #expect(PaceStateFile.slotKey(model: "sonnet", auto: false, accountFlag: "") == "sonnet")
        #expect(PaceStateFile.slotKey(model: "claude-opus-5", auto: true, accountFlag: "") == "auto")
        #expect(PaceStateFile.slotKey(model: "opus", auto: false, accountFlag: "org-home") == "opus@org-home")
        #expect(PaceStateFile.slotKey(model: "", auto: false, accountFlag: "") == "")
        // Nothing that would break the file's JSON.
        #expect(PaceStateFile.slotKey(model: "a\"b\\c", auto: false, accountFlag: "") == "abc")
    }
}
