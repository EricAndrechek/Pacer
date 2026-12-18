import Foundation
import Testing
@testable import PacerPace

/// The port against the original: `pace.sh` and `Pace.run` on the same
/// fixture and arguments must exit with the same code, print the same text and
/// leave the same state file. Only wall-clock text (`Fri 5:00 PM`, `"at"`,
/// `"updatedAt"`) and the sandbox path are normalised.
///
/// Deliberate differences, not exercised here:
/// - `--account all` judges every login, as `PACE_ACCOUNT=all` does; the
///   script read the active login alone (#691, Q3).
/// - A reading on a `--cap` is at the cap: the script compared a ratio times
///   100 that falls a hair short (0.45 x 100), so 45% passed `--cap 45`. The
///   port rounds to six places (Q5). So are the limit's floor of 50 (Q4), a
///   bad `--cap` being exit 1, `status` comparing `--cap`, a 5xx being retried,
///   and the pause naming the window that resets last (Q1).
/// - `sessions` lists each session once. `pace.sh`'s awk took the response's
///   closing brace for the end of a session and printed the last one twice.
/// - A non-numeric `--interval`, `--max-wait`, `--max-age` or `--retries` is an
///   error. `pace.sh` let bash arithmetic fail later, at whichever line first
///   used it.
/// - `wait` is not compared: its output depends on how the world changes
///   between polls. `PaceCommandTests` covers it case by case.
/// - With nothing to read, the message says "no Pacer" rather than "API off":
///   the port reads Pacer's data when the API is off, so exit 2 now means
///   there is no Pacer at all. `renamed` maps the script's two sentences.
/// - The state file also records the gate's `eta` and `window`, so a later
///   `wait` judges by the same rules (#258), and whether its model came from
///   `auto` (#264), so that `wait` asks again, the gate's `--margin`
///   (#263), and for a pause, which window tripped on which account at what
///   limit, so a `wait` holds that window until it clears (#267);
///   `withoutAddedKeys` drops those lines from the port's file before
///   comparing.
/// - `status` re-gates a stale, expired or missing verdict (#266); the
///   script only reported it. The port's `status` steps run with
///   `--no-refresh`, which is the script's pure file read, so what they
///   print is still compared.
/// - The port has subcommands the script did not (`safecap`, #263;
///   `feedback`, #268), so its
///   "unknown subcommand" message lists more; `renamed` maps the list.
/// - A PAUSE (in the informed mode a terminal gets) adds an `other logins:`
///   line saying whether a switch ends it, and `accounts` a line per login
///   saying whether it has room, with a reworded footer;
///   `withoutOtherLogins` drops and maps those. The state file records the
///   pause's `switch` outlook; `withoutAddedKeys` drops it. Gate-only output
///   (the default inside a session) is not compared: the harness has none.
/// - With `CLAUDE_CODE_SESSION_ID` set and no `--model`, the port gates as
///   `--model auto` (#264); `pace.sh` let every window bind. Not exercised:
///   the harness runs without a session id, where both bind every window.
/// - A GO records when it runs out, `goUntil`: the soonest binding window's
///   headroom at its burn, within `--max-age` (#313). `status` prints such a
///   GO as `go (until 22:41Z)` and treats it as stale after;
///   `withoutGoUntil` maps that line back to the script's `go`, and
///   `withoutAddedKeys` drops the key. The gate's GO line says when it runs
///   out only where a window projects inside `--max-age`, which no fixture
///   here does, so that line is still compared as it was.
/// - The state file records the account(s) a verdict judged, any explicit
///   `--account`, the default login it was gated under and whether it
///   follows that login (#343), so `status` re-gates a verdict once the login
///   moves; `withoutAddedKeys` drops them. The harness has no login marker,
///   so nothing here is re-gated for it.
/// - On a login switch, `wait` resumes only onto a login with
///   `--resume-headroom` below the paused window's limit (#313), which the
///   state file records for a later `wait`; `withoutAddedKeys` drops it.
///   `wait` is not compared (above).
/// - With Pacer's live value (#318, `pacer_rate_limit_live_used_ratio`) on a
///   reading under 15 minutes old, a window is judged on the live value and
///   padded by its measured error rather than by the burn over the reading's
///   age; `json` adds `livePercent` and `liveAgeSeconds`, and `report` shows
///   the reading beside it. The script never saw such a series, and no
///   fixture here carries one, so every case below still takes the reading
///   rule. `PaceCommandTests` covers the live one.
/// - With other logins on the machine, `report` adds an `other logins:` line
///   and `json` an `otherAccounts` field (#293); `withoutOtherLogins` drops
///   them from the port's output. `PaceOtherLoginsTests` covers them.
/// - After the latest verdict, written as the script wrote it, the state file
///   keeps each gated model's own verdict under `"verdicts"` (#530), so a
///   `status` naming its model answers from that model's gate;
///   `withoutAddedKeys` drops the section. The one case here that reads
///   another model's verdict finds none for its model and gets the script's
///   refusal. `PaceVerdictPerModelTests` covers the rest.
@Suite("pace: parity with pace.sh")
struct PaceParityTests {

    static var scriptPath: String {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()   // PacerPaceTests
            .deletingLastPathComponent()   // Tests
            .deletingLastPathComponent()   // PacerCore
            .deletingLastPathComponent()   // repo root
            .appendingPathComponent("PacerCore/Tests/PacerPaceTests/Oracle/pace.sh").path
    }

    /// Every field the parser reads, two logins, fractional percentages, a
    /// reset already due, windows named by model, by surface and by kind.
    static let rich = """
    pacer_account_info{account="org-work",name="Work",plan="Max 20×",tier="default_claude_max_20x",active="true"} 1
    pacer_account_info{account="org-home",name="Home",plan="",active="false"} 1
    pacer_account_active_sessions{account="org-work"} 3
    pacer_account_active_sessions{account="org-home"} 1
    pacer_rate_limit_used_ratio{account="org-work",window="five_hour"} 0.4567
    pacer_rate_limit_reset_seconds{account="org-work",window="five_hour"} 7322
    pacer_rate_limit_burn_percent_per_hour{account="org-work",window="five_hour"} 12.5
    pacer_rate_limit_recent_burn_percent_per_hour{account="org-work",window="five_hour"} 31.25
    pacer_rate_limit_sample_age_seconds{account="org-work",window="five_hour"} 125
    pacer_rate_limit_will_hit{account="org-work",window="five_hour"} 1
    pacer_rate_limit_hit_eta_seconds{account="org-work",window="five_hour"} 5400
    pacer_rate_limit_used_ratio{account="org-work",window="seven_day"} 0.8333
    pacer_rate_limit_reset_seconds{account="org-work",window="seven_day"} 400000
    pacer_rate_limit_burn_percent_per_hour{account="org-work",window="seven_day"} 1.2
    pacer_rate_limit_used_ratio{account="org-work",window="weekly_scoped|Fable|"} 0
    pacer_rate_limit_reset_seconds{account="org-work",window="weekly_scoped|Fable|"} 400000
    pacer_rate_limit_used_ratio{account="org-work",window="daily|claude-opus-5|web"} 0.5
    pacer_rate_limit_used_ratio{account="org-work",window="something||cli"} 0.25
    pacer_rate_limit_reset_seconds{account="org-work",window="something||cli"} 59
    pacer_rate_limit_used_ratio{account="org-home",window="five_hour"} 0.99
    pacer_rate_limit_reset_seconds{account="org-home",window="five_hour"} -5
    pacer_rate_limit_used_ratio{account="org-home",window="seven_day"} 1
    pacer_rate_limit_reset_seconds{account="org-home",window="seven_day"} 90061
    pacer_up 1
    """

    struct Case: CustomTestStringConvertible, Sendable {
        let fixture: String?
        let steps: [[String]]
        let env: [String: String]
        var testDescription: String { steps.map { $0.joined(separator: " ") }.joined(separator: " ; ") }
    }

    static let cases: [Case] = {
        var out: [Case] = []
        let commands: [[String]] = [
            ["report"], ["json"], ["gate"], ["accounts"],
            ["gate", "--cap", "85"], ["gate", "--cap", "99.5"],
            ["gate", "--eta", "2h"],
            ["gate", "--model", "opus"], ["gate", "--model", "fable"], ["gate", "--model", "claude-opus-5-5"],
            ["report", "--model", "fable"], ["json", "--model", "opus"],
            ["report", "--account", "org-home"], ["gate", "--account", "org-h", "--cap", "50"],
            ["json", "--window", "5h"], ["gate", "--window", "7d"], ["report", "--window", "cli"],
            ["gate", "--window", "nope"], ["report", "--window", "weekly_scoped"],
            ["gate", "--eta", "soon"], ["gate", "--bogus"], ["frobnicate"],
            ["status"],
        ]
        for fixture in [PaceFixtures.metrics, rich] {
            for c in commands { out.append(Case(fixture: fixture, steps: [c], env: [:])) }
            // A verdict, then what a subagent reads of it.
            out.append(Case(fixture: fixture, steps: [["gate", "--cap", "85"], ["status"]], env: [:]))
            out.append(Case(fixture: fixture, steps: [["gate", "--cap", "85", "--model", "opus"],
                                                      ["status", "--model", "fable"]], env: [:]))
            out.append(Case(fixture: fixture, steps: [["gate"], ["status", "--model", "opus"]], env: [:]))
            out.append(Case(fixture: fixture, steps: [["gate", "--cap", "85"]],
                            env: ["PACE_MODEL": PaceRules.ambiguousModel]))
            out.append(Case(fixture: fixture, steps: [["report"]],
                            env: ["PACE_MODEL": PaceRules.ambiguousModel]))
            out.append(Case(fixture: fixture, steps: [["json"]], env: ["PACE_ACCOUNT": "org-home"]))
        }
        // Pacer off.
        for c in [["report"], ["json"], ["gate"], ["accounts"], ["sessions"]] {
            out.append(Case(fixture: nil, steps: [c + ["--retries", "1"]], env: [:]))
        }
        return out
    }()

    /// The port's output without the other-logins line and field, which the
    /// script never had.
    static func withoutOtherLogins(_ text: String) -> String {
        text.split(separator: "\n", omittingEmptySubsequences: false)
            .filter { !$0.hasPrefix("other logins:") && !$0.hasPrefix("  \"otherAccounts\":") }
            .filter { line in !accountStates.contains { line.hasPrefix("    " + $0) } }
            .joined(separator: "\n")
            .replacingOccurrences(of: Self.accountsFooter, with: Self.scriptAccountsFooter)
    }

    /// `accounts`' line per login saying whether it has room, which the
    /// script never printed.
    static let accountStates = ["room", "near its limit", "spent"]
    /// `accounts`' footer, reworded so a percentage is not read as the
    /// machine's capacity, and the script's.
    static let accountsFooter = "A window is account-wide: every session on a login draws on it. With several logins, no one login's % is the machine's capacity."
    static let scriptAccountsFooter = "A window is account-wide: every session above draws on the same percentage."

    private struct Outcome: Equatable {
        let status: Int32
        let output: String
        let state: String
    }

    @Test("pace.sh and the port agree", arguments: cases)
    func agree(_ c: Case) throws {
        let script = try runSteps(c) { box, args, env in
            let r = Self.runScript(args, env: env)
            return PaceResult(status: r.status, out: Self.renamed(r.out))
        }
        let port = try runSteps(c) { box, args, env in
            let capture = PaceCapture()
            let io = PaceIO(out: capture.append, err: capture.append, now: Date.init,
                            sleep: { _ in }, get: PaceHTTP.get, gitBranch: { _ in nil })
            let ported = args.first == "status" ? args + ["--no-refresh"] : args
            return PaceResult(status: Pace.run(ported, environment: env, io: io),
                              out: Self.withoutOtherLogins(Self.withoutGoUntil(capture.text)))
        }.map { Outcome(status: $0.status, output: $0.output, state: Self.withoutAddedKeys($0.state)) }
        #expect(port.count == script.count)
        for (i, (s, p)) in zip(script, port).enumerated() {
            #expect(p.status == s.status, "step \(i): exit \(p.status), pace.sh \(s.status)\n\(s.output)")
            #expect(p.output == s.output, "step \(i) output\n--- pace.sh\n\(s.output)--- port\n\(p.output)")
            #expect(p.state == s.state, "step \(i) state\n--- pace.sh\n\(s.state)--- port\n\(p.state)")
        }
    }

    /// Each step in its own sandbox, then normalised.
    private func runSteps(_ c: Case,
                          _ run: (PaceSandbox, [String], [String: String]) throws -> PaceResult) throws -> [Outcome] {
        let box = try PaceSandbox(metrics: c.fixture)
        var env = ["HOME": box.dir.path, "PATH": "/usr/bin:/bin",
                   "PACER_API": "file://\(box.dir.path)", "PACE_STATE": box.stateURL.path,
                   "PACE_RETRIES": "1"]
        for (k, v) in c.env { env[k] = v }
        return try c.steps.map { args in
            let r = try run(box, args, env)
            return Outcome(status: r.status, output: Self.normalised(r.out, box),
                           state: Self.normalised(box.stateText, box))
        }
    }

    /// The keys the script never wrote.
    static let addedKeys = ["eta", "window", "autoModel", "margin", "tripIdentity", "tripAccount", "tripLimit",
                            "goUntil", "resumeHeadroom", "account", "accountFlag", "login", "followsLogin", "switch"]

    /// `status`'s `go (until 22:41Z)` as the script's `go`.
    static func withoutGoUntil(_ text: String) -> String {
        text.replacingOccurrences(of: #"(?m)^go \(until \d{2}:\d{2}Z\)$"#, with: "go", options: .regularExpression)
    }

    /// The port's state file minus the keys the script never wrote, and minus
    /// the per-model verdicts after the latest one (#530).
    static func withoutAddedKeys(_ state: String) -> String {
        let latest = state.range(of: ",\n  \"verdicts\": {").map { String(state[..<$0.lowerBound]) + "\n}\n" } ?? state
        return latest.split(separator: "\n", omittingEmptySubsequences: false)
            .filter { line in !addedKeys.contains { line.contains("\"\($0)\": ") } }
            .joined(separator: "\n")
    }

    /// The script's "API off" wording, as the port now says it.
    static func renamed(_ text: String) -> String {
        text.replacingOccurrences(
                of: #"Pacer API unreachable at (\S+) — it is opt-in and likely just off \(Pacer → Settings → Integrations\)\. Proceed normally\."#,
                with: "pace: no Pacer to read — nothing answered at $1 and Pacer's data could not be opened. Proceeding ungated.",
                options: .regularExpression)
            .replacingOccurrences(of: "pace: API off — proceeding ungated.", with: "pace: no Pacer — proceeding ungated.")
            .replacingOccurrences(of: "(report|json|accounts|sessions|gate|status|wait)",
                                  with: "(\(Pace.subcommands.joined(separator: "|")))")
    }

    static func normalised(_ text: String, _ box: PaceSandbox) -> String {
        var t = text.replacingOccurrences(of: box.dir.path, with: "<dir>")
        t = t.replacingOccurrences(of: #"\b(Mon|Tue|Wed|Thu|Fri|Sat|Sun) \d{1,2}:\d{2} (AM|PM)\b"#,
                                   with: "<clock>", options: .regularExpression)
        t = t.replacingOccurrences(of: #""(at|updatedAt)": "[0-9T:Z-]+""#, with: "\"$1\": \"<now>\"",
                                   options: .regularExpression)
        return t
    }

    static func runScript(_ args: [String], env: [String: String]) -> PaceResult {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/bin/bash")
        process.arguments = [scriptPath] + args
        process.environment = env
        let pipe = Pipe()
        process.standardOutput = pipe
        process.standardError = pipe
        do { try process.run() } catch { return PaceResult(status: -1, out: "\(error)") }
        let data = pipe.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        return PaceResult(status: process.terminationStatus, out: String(decoding: data, as: UTF8.self))
    }
}
