import Foundation
import PacerCore

/// What a `pace` run can touch, injectable so the commands can be tested
/// in-process: output, the clock, sleeping, the network, and `git`.
public struct PaceIO: @unchecked Sendable {
    public var out: (String) -> Void
    public var err: (String) -> Void
    public var now: () -> Date
    public var sleep: (TimeInterval) -> Void
    /// One GET. Nil for a transport failure (nothing listening, a timeout, a
    /// missing `file://` path); a nil status for a non-HTTP URL, which
    /// `pace.sh` saw as curl's `000` and treated as a success.
    public var get: (URLRequest) -> PaceResponse?
    /// The branch checked out at a path, for `sessions`.
    public var gitBranch: (String) -> String?
    /// A short pause that is not a wait for Pacer: a `status` that lost the
    /// race to refresh a verdict naps while the winner writes it (#266).
    /// Separate from `sleep`, which opens Pacer's stream on first use.
    public var nap: (TimeInterval) -> Void
    /// Where `pacer feedback` may send. Off by default, so a test (or any
    /// caller that builds its own `PaceIO`) never reaches the network.
    public var telemetry: PaceTelemetry
    /// Where this run's answers came from, for the run log: the app's local
    /// API, the store directly, or (never asked) neither.
    public var source: () -> CLIRunLog.Source
    /// The default login as the app last wrote it down (#343): what lets
    /// `status` notice a verdict gated before a login switch without asking
    /// Pacer anything. Nil when there is none to read, which skips the check.
    public var loginMarker: () -> DefaultLoginMarker?
    /// Default-login changes the app judged, explained or not (#382). Empty
    /// when there is none to read.
    public var loginChanges: () -> [LoginChangeAudit.Entry]
    /// `pacer plugin` (#132): a terminal to ask at, and `claude` to run. Off
    /// unless a caller passes it, so tests never run Claude Code.
    public var plugin: PacePluginIO

    public init(out: @escaping (String) -> Void, err: @escaping (String) -> Void,
                now: @escaping () -> Date, sleep: @escaping (TimeInterval) -> Void,
                get: @escaping (URLRequest) -> PaceResponse?,
                gitBranch: @escaping (String) -> String?,
                nap: @escaping (TimeInterval) -> Void = { Thread.sleep(forTimeInterval: $0) },
                telemetry: PaceTelemetry = .off,
                source: @escaping () -> CLIRunLog.Source = { .none },
                loginMarker: @escaping () -> DefaultLoginMarker? = { nil },
                loginChanges: @escaping () -> [LoginChangeAudit.Entry] = { [] },
                plugin: PacePluginIO = .off) {
        self.out = out
        self.err = err
        self.now = now
        self.sleep = sleep
        self.get = get
        self.gitBranch = gitBranch
        self.nap = nap
        self.telemetry = telemetry
        self.source = source
        self.loginMarker = loginMarker
        self.loginChanges = loginChanges
        self.plugin = plugin
    }

    /// The real thing: stdout, stderr, the wall clock, URLSession and git.
    public static var standard: PaceIO { live(offline: nil) }

    /// The real thing, and when nothing answers on Pacer's port, `offline`
    /// answers from the store instead (#194). Only a transport failure falls
    /// back: a 401, a 503 or a 404 is Pacer's answer, not its absence.
    ///
    /// A sleep (only `wait` and the retry backoff sleep) returns early when
    /// Pacer's stream pushes an event (#256); see `PaceStream`.
    public static func live(offline: PaceOffline?,
                            environment: [String: String] = ProcessInfo.processInfo.environment) -> PaceIO {
        var base = environment["PACER_API"].flatMap { $0.isEmpty ? nil : $0 } ?? "http://127.0.0.1:7223"
        if base.hasSuffix("/") { base.removeLast() }
        let stream = PaceStream(apiBase: base,
                                token: environment["PACE_TOKEN"].flatMap { $0.isEmpty ? nil : $0 })
        let tracker = PaceSourceTracker()
        return PaceIO(
            out: { FileHandle.standardOutput.write(Data($0.utf8)) },
            err: { FileHandle.standardError.write(Data($0.utf8)) },
            now: Date.init,
            sleep: { seconds in
                if let stream { stream.sleep(seconds) } else { Thread.sleep(forTimeInterval: seconds) }
            },
            get: { request in
                if let response = PaceHTTP.get(request) {
                    tracker.note(.api)
                    return response
                }
                let answer = offline?.answer(request)
                if answer != nil { tracker.note(.offline) }
                return answer
            },
            gitBranch: PaceHTTP.gitBranch,
            telemetry: .live(),
            source: { tracker.value },
            loginMarker: { DefaultLoginMarker.read(from: DefaultLoginMarker.fileURL()) },
            loginChanges: { LoginChangeAudit.read(from: LoginChangeAudit.fileURL()) },
            plugin: .live)
    }
}

/// Which way a run's reads were answered. The API wins when both happened
/// (a retry after the port came up), since that is what a caller sees.
final class PaceSourceTracker: @unchecked Sendable {
    private let lock = NSLock()
    private var seen: CLIRunLog.Source = .none
    func note(_ source: CLIRunLog.Source) {
        lock.withLock { if seen != .api { seen = source } }
    }
    var value: CLIRunLog.Source { lock.withLock { seen } }
}

final class PaceFlag: @unchecked Sendable {
    private let lock = NSLock()
    private var value = false
    func set() { lock.withLock { value = true } }
    var isSet: Bool { lock.withLock { value } }
}

/// What `pacer feedback` needs to send a report to Sentry, all injectable.
/// The CLI never starts the Sentry SDK (it must stay a fast offline process);
/// it posts one hand-built envelope (`SentryEnvelope`), once, on request.
public struct PaceTelemetry: @unchecked Sendable {
    /// The public client key, from the CLI bundle's `PacerSentryDSN`. Nil or
    /// empty means this build sends nothing (a source build with no account).
    public var dsn: String?
    public var release: String?
    public var environment: String
    public var installId: String?
    /// The Settings toggle for crash reports. Feedback is a report the user
    /// types themselves, but the same switch is the one "send nothing" control
    /// people know to look for, so it covers this too.
    public var enabled: () -> Bool
    /// One POST; true only for a 2xx. Waits at most ~3 s.
    public var send: (URLRequest) -> Bool

    public init(dsn: String?, release: String?, environment: String, installId: String?,
                enabled: @escaping () -> Bool, send: @escaping (URLRequest) -> Bool) {
        self.dsn = dsn
        self.release = release
        self.environment = environment
        self.installId = installId
        self.enabled = enabled
        self.send = send
    }

    public static let off = PaceTelemetry(dsn: nil, release: nil, environment: "production",
                                          installId: nil, enabled: { false }, send: { _ in false })

    public static func live() -> PaceTelemetry {
        let info = Pace.cliBundle?.infoDictionary ?? [:]
        let version = info["CFBundleShortVersionString"] as? String ?? "0"
        let build = info["CFBundleVersion"] as? String ?? "0"
        #if DEBUG
        let environment = "development"
        #else
        let environment = "production"
        #endif
        // The same install id the app's Sentry uses, so a report and the
        // app's check-in can be told to be one install without any account.
        let installId = (try? PacerStore.sharedContainerURL()
            .appendingPathComponent("Sentry/INSTALLATION"))
            .flatMap { try? String(contentsOf: $0, encoding: .utf8) }
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .flatMap { $0.isEmpty ? nil : $0 }
        return PaceTelemetry(
            dsn: info["PacerSentryDSN"] as? String,
            release: "com.ericandrechek.pacer@\(version)+\(build)",
            environment: environment, installId: installId,
            enabled: { PacerPreferences.telemetryCrashReportsEnabled(from: PacerPreferences.store) },
            send: { request in
                let session = URLSession(configuration: .ephemeral)
                defer { session.finishTasksAndInvalidate() }
                let done = DispatchSemaphore(value: 0)
                let success = PaceFlag()
                session.dataTask(with: request) { _, response, error in
                    if error == nil, let status = (response as? HTTPURLResponse)?.statusCode,
                       (200..<300).contains(status) {
                        success.set()
                    }
                    done.signal()
                }.resume()
                // The request's own timeout is 3 s; this bounds a stuck connect.
                _ = done.wait(timeout: .now() + 3.5)
                return success.isSet
            })
    }
}

public struct PaceResponse: Sendable {
    public let status: Int?
    public let body: String
    public init(status: Int?, body: String) {
        self.status = status
        self.body = body
    }
}

/// The `pace` commands of the `pacer` command line (#194): `accounts`,
/// `sessions`, `report`, `json`, `gate`, `status` and `wait`.
///
/// A port of the bash `pace.sh`, rule for rule, which it replaced: the skill
/// now runs `pacer`, and the script is gone. Its exit codes, state files, flags, environment and
/// output are a contract that CLAUDE.md imports, prompts and `pace-guard.sh`
/// depend on, so this keeps every one of them; `PaceParityTests` runs the
/// frozen script (`Tests/PacerPaceTests/Oracle`) and this against the same
/// fixtures and compares. The deliberate differences are listed there.
public enum Pace {

    /// Run one command line (`["gate", "--cap", "85"]`) and return its exit
    /// status.
    public static func run(_ arguments: [String],
                           environment: [String: String] = ProcessInfo.processInfo.environment,
                           io: PaceIO = .standard) -> Int32 {
        let run = PaceRun(environment: environment, io: io)
        do {
            try run.main(arguments)
            return 0
        } catch let exit as PaceExit {
            return exit.code
        } catch {
            io.err("pace: \(error)\n")
            return 1
        }
    }

    /// `run`, with a start and an end line in the CLI run log (`CLIRunLog`),
    /// so the app can report what the command line does without the CLI
    /// itself talking to anything: two appended lines, no SDK, no store.
    /// Arguments are never logged, only the subcommand name when it is one we
    /// define. Help is not a run worth counting.
    ///
    /// Nor is a run with `PACER_RUN_LOG=skip` in its environment: for a caller
    /// that runs `pacer` many times a minute (a hook, a monitor) and would
    /// otherwise fill the log's 512 KB cap within hours and trim away the
    /// day's own runs. Such runs are not counted at all (docs/telemetry-plan.md,
    /// `cli_command`).
    static let runLogSkipKey = "PACER_RUN_LOG"

    public static func runLogged(_ arguments: [String],
                                 environment: [String: String] = ProcessInfo.processInfo.environment,
                                 io: PaceIO = .standard,
                                 logURL: URL? = CLIRunLog.defaultURL()) -> Int32 {
        let sub = arguments.first ?? "report"
        // After `feedback` only the leading words are flags (`PaceFeedbackArguments`).
        let asksHelp = sub == "feedback"
            ? PaceFeedbackArguments.parse(Array(arguments.dropFirst())) == .help
            : arguments.contains { $0 == "-h" || $0 == "--help" }
        guard !asksHelp, sub != "help", logURL != nil, environment[runLogSkipKey] != "skip" else {
            return run(arguments, environment: environment, io: io)
        }
        let name = CLIRunLog.safeName(sub, known: Set(subcommands).union(["feedback", "help"]))
        let id = CLIRunLog.newRunId()
        // Flag names only, and none for `feedback`, whose arguments are the
        // report's text.
        let flags = sub == "feedback" ? [] : CLIRunLog.flagNames(Array(arguments.dropFirst()), known: flagNames)
        CLIRunLog.recordStart(runId: id, subcommand: name, flags: flags, to: logURL)
        let began = DispatchTime.now().uptimeNanoseconds
        let code = run(arguments, environment: environment, io: io)
        let ms = Int((DispatchTime.now().uptimeNanoseconds &- began) / 1_000_000)
        CLIRunLog.recordEnd(runId: id, subcommand: name, exitCode: code, milliseconds: ms,
                            source: io.source(), to: logURL)
        return code
    }

    /// Every flag `PaceRun.main` accepts, without dashes: the only names the
    /// run log records (`CLIRunLog.flagNames`). Keep in step with its switch.
    static let flagNames: Set<String> = [
        "cap", "margin", "interval", "window", "model", "eta", "account", "max-wait", "max-age",
        "retries", "state", "no-refresh", "resume-headroom", "help", "pacing", "switch-grace",
        "yes", "through-next-pause", "until-pause",
    ]

    /// For the "unknown subcommand" message.
    static let subcommands = ["report", "json", "accounts", "sessions", "gate", "status", "wait", "safecap", "feedback", "mode", "plugin"]

    /// Where `pacer feedback` would have this reported.
    static let issuesURL = "https://github.com/EricAndrechek/Pacer/issues/new"

    /// This command line's version and build, from the bundle it ships in
    /// (Pacer stamps its own on it). Run through the skill's symlink,
    /// `Bundle.main` is the link's folder rather than `PacerCLI.app`, so the
    /// bundle is found again from the executable's real path.
    static var version: String {
        guard let bundle = cliBundle,
              let short = bundle.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String
        else { return "unknown" }
        let build = bundle.object(forInfoDictionaryKey: "CFBundleVersion") as? String
        return build.map { "\(short) (\($0))" } ?? short
    }

    /// The `PacerCLI.app` this process runs from: `Bundle.main` when it has a
    /// version, else found again from the executable's real path.
    static var cliBundle: Bundle? {
        if Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") != nil { return .main }
        var path = [CChar](repeating: 0, count: 4 * Int(MAXPATHLEN))
        guard proc_pidpath(getpid(), &path, UInt32(path.count)) > 0 else { return nil }
        let executable = URL(fileURLWithPath: String(
            decoding: path.prefix { $0 != 0 }.map { UInt8(bitPattern: $0) }, as: UTF8.self))
        // …/PacerCLI.app/Contents/MacOS/pacer
        let app = executable.deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        return Bundle(url: app)
    }

    /// `pacer --help`.
    public static let help = """
    pacer — report Claude usage from Pacer and gate heavy work against
    every rate-limit window, so hitting a limit costs a resumable pause rather
    than a lost run. Reads Pacer's local API when it is on, its data when not.

    Design: ONE poller, MANY cheap readers.
      - An orchestrator runs `gate` once per fan-out wave (a fresh read of
        Pacer), which writes a shared state file.
      - The subagents only ever run `status` — a file read. When the verdict
        has gone stale, one of them re-gates it for all of them, so a hundred
        cost Pacer one read per staleness period.
      - On a trip, `wait` blocks (background-friendly) until the window resets,
        then exits so the launcher is re-invoked to resume.

    Pacing modes: a stop signal, not a budget.
      - gate-only (default inside a Claude Code session): gate, status and
        wait say go / pause / resume and how to wait, with no percentages,
        so usage cannot steer an agent's model, fan-out width or scope.
        report and accounts still answer, under a header saying so.
      - informed (default in a terminal): the numbers, for a session or repo
        whose owner wants agents to plan with them.
      Precedence: --pacing, then PACER_PACING (the user's setting: per
      session, or a repo's .claude/settings.json "env"), then `pacer mode`
      for this session, then the default. An unusable PACER_PACING or mode
      file is skipped with a warning on stderr, never an error.

    Several logins: a PAUSE says whether a login switch can end it. A running
    account switcher's heartbeat (~/.claude/pace/rotation.json) makes a switch
    "expected", and `wait` then holds for it (--switch-grace) instead of
    exiting 20 on a window that resets days away. "With room" (report's
    other-logins line, json's otherAccounts.withRoom) means room to resume
    onto: --resume-headroom points below every account-wide limit, as a wait
    needs; a login under its limit by less is "near its limit" (nearLimit).
    While a switcher's heartbeat is fresh, "with room" counts only the logins
    it targets; the rest are "with room outside the rotation"
    (otherAccounts.withRoomOutsideRotation, and inRotation per login).

    Subcommands:
      accounts               every account: plan, live sessions, windows
      sessions               where the live sessions are, with branches
      report                 human table of every window
      json                   machine JSON of the same
      gate  [--cap N]        read Pacer + write state file; 0=go 10=paused
                             2=no Pacer 4=misconfigured
      safecap                the limit gate applies to each binding window,
                             one per line (label, percent), for scripts
      status                 read the state file; 0=go 10=paused 3=unknown or
                             stale. A stale, expired or missing verdict is
                             re-gated first, by one reader for all of them
                             (--no-refresh: never ask Pacer). So is one
                             gated before the login switched. A GO runs out
                             early when a window it binds is projected to
                             reach its limit: `go (until 22:41Z)`. With
                             --model, the verdict gated for that model: a
                             fan-out of several models gates once for each
      wait  [--cap N]        block until the tripping window resets; 0=resume
                             20=beyond --max-wait (checkpoint & stop) 2=no Pacer.
                             A login switch resumes only onto a login with
                             --resume-headroom left below that window's limit,
                             judged once Pacer's data shows the new login.
                             --through-next-pause: armed while there is room,
                             it re-gates quietly every --interval, then waits
                             out the next pause as wait does and prints one
                             line when it exits. Run it in the background at
                             session start and after each resume, so a session
                             a limit stops mid-step is woken when room is back.
                             --until-pause: the other end. It re-gates every
                             --interval while there is room and exits 10 the
                             moment the gate would say PAUSE (at once if it
                             would now), printing the gate's PAUSE line and
                             recording the pause as gate does; 0 once
                             --max-wait passes with no pause (room remains:
                             re-arm it), 2 with no Pacer. With several
                             sessions on one login, keep
                             one armed per session: its exit is the moment to
                             checkpoint
      mode [gate|informed|clear]
                             print the pacing mode and where it came from, or
                             set it for this Claude Code session (set it only
                             when the user asks; PACER_PACING outranks it)
      feedback [--local] "TEXT"
                             report a wrong verdict or a missing flag: saved to
                             ~/.claude/pace/feedback.jsonl and sent to Pacer's
                             issue tracker (the text only, scrubbed of paths
                             and names). --local, PACER_FEEDBACK=local, or
                             Settings > Privacy > crash reports off keeps it on
                             this machine, with a link to file it on GitHub
      plugin status          how Claude Code gets the pacer skill: skill: plugin,
                             copied (Pacer's copy in ~/.claude/skills), both,
                             or none
      plugin install [--yes] install Pacer's Claude Code plugin with Claude
                             Code's own installer (claude plugin install pacer
                             --marketplace EricAndrechek/Pacer). It changes
                             Claude Code's settings, so it says what it will do
                             and asks y/N at a terminal; elsewhere it needs
                             --yes. Run it only when the user asks

    Flags:
      --model NAME|auto|all  which per-model caps bind (account-wide windows
                             always do); default auto where
                             CLAUDE_CODE_SESSION_ID is set, else all
      --cap N                pause at N%, 0 to 100 (90 or 90%; default: each
                             window's safe limit, see `safecap`)
      --margin N             stop N points below each window's safe limit;
                             with --cap, the lower of the two wins
      --eta DURATION         also pause when a window is projected to fill
                             within DURATION (90m, 2h); default off
      --window SEL           a label or identity substring (5h, 7d, fable);
                             default all
      --account ID|all       whose windows; default this session's login
      --interval S           how often `wait` looks; default 15, floor 5
      --through-next-pause   `wait` armed before a pause (see wait)
      --until-pause          `wait` that exits 10 at the next pause (see wait)
      --max-wait S           longest reset `wait` sleeps for, and how long
                             --until-pause watches; default 21600. A running
                             account switcher's next room (nextRoomAt in its
                             heartbeat) sooner than the reset is held for,
                             up to 10 min past it, within 7 days
      --max-age S            how old a verdict may be before `status` calls
                             it stale; default 900. A GO's projected expiry
                             (`goUntil`) can only shorten it
      --resume-headroom N|auto
                             after a login switch, points `wait` needs below
                             the paused window's limit on the new login to
                             resume; default auto: 20 minutes at the higher
                             of its recent burn there and on the old login,
                             at least 5. 0 resumes on any headroom
      --pacing gate|informed this command's pacing mode (see above)
      --switch-grace S       how long `wait` holds a far-off pause for a switch
                             a running account switcher has a target for, and
                             at most for Pacer's data to follow a login
                             switch; default 600
      --retries N            reads of Pacer before giving up; default 3
      --state FILE           the state file; default state-session-<id>.json
                             in ~/.claude/pace for a Claude Code session,
                             state-<PACE_RUN>.json for a named run, else
                             state.json

    Env: PACER_API (default http://127.0.0.1:7223), PACE_TOKEN (bearer, optional),
      PACE_SESSION_API (override just the session lookup's base URL),
      PACE_MODEL, PACE_MARGIN, PACE_RESUME_HEADROOM, PACE_ACCOUNT, PACE_STATE,
      PACE_RUN (names a per-run state file, so two orchestrations on one
      machine do not overwrite each other's verdict), PACER_PACING
      (gate|informed), PACE_ROTATION (an account switcher's heartbeat file;
      default ~/.claude/pace/rotation.json), PACER_CLAUDE (the `claude` that
      `plugin install` runs; default the first on PATH, then where Claude
      Code's installers put it), CLAUDE_CONFIG_DIR (where `plugin` looks)

    """
}

struct PaceExit: Error {
    let code: Int32
}

/// One run's state: the script's globals, kept as they were so the port can be
/// read against it line by line.
final class PaceRun {
    private let env: [String: String]
    /// `var` so a refreshing `status` can run the gate with its stdout muted.
    private var io: PaceIO

    private var apiBase: String
    private var api: String { apiBase + "/metrics" }
    private var statePath: String
    /// The state file is this session's default one (#265), which `gate`
    /// may prune old siblings of; not one a caller named.
    private var stateIsSessionDefault = false
    /// The verdict a `status` or `wait` that named its model answers from
    /// (#530), fixed before resolving `auto` or inheriting a gate's settings
    /// moves `model`. Nil: the file's latest verdict.
    private var verdictKey: String?
    /// This run holds the lock beside the state file (a refreshing `status`),
    /// so its write must not wait for it.
    private var holdingStateLock = false
    private var account: String
    private var cap: PaceRules.Cap = .safe
    /// Points below each window's safe limit to stop at (#263).
    private var margin = 0
    /// Which of the gating settings were given (flag, or PACE_MODEL). A
    /// `wait` takes the rest from the gate that paused (#258).
    private var given: Set<String> = []
    private var interval = 300
    private var intervalSet = false
    private var window = "all"
    private var maxWait = 21_600
    private var maxAge = 900
    /// `status --no-refresh`: the pure file read, never asking Pacer (#266).
    private var noRefresh = false
    /// `--resume-headroom`: points below the paused window's limit a `wait`
    /// needs on a new login before it resumes onto it (#313). Nil is `auto`.
    private var resumeHeadroom: Int?
    /// The burn of each window this `wait` has read, by account, so a switch
    /// is judged by the rate of the login being left too: those are the
    /// sessions about to move.
    private var seenBurn: [String: Double] = [:]
    /// When the last GO this run wrote runs out, for the gate's line.
    private var lastGoUntil: Date?
    /// Set when the gate's data still named another account than the login
    /// the app wrote down, after waiting for it to catch up (#343): the
    /// verdict is written short-lived, so it is looked at again soon.
    private var loginLag: (login: String, judged: String)?
    private var model: String
    /// Gate-only or informed (`PacingMode`): what agent-facing output says.
    private var mode: PacingMode = .informed
    private var modeSource: PacingMode.Source = .terminalDefault
    /// `--pacing`, if given.
    private var pacingFlag: String?
    /// How long a `wait` holds a pause whose window resets beyond
    /// `--max-wait` while an account switcher says a switch is coming.
    private var switchGrace = 600
    /// `wait --through-next-pause` (#612): armed before any pause, it watches
    /// a GO quietly and waits out the next pause instead of exiting at once.
    private var throughNextPause = false
    /// `wait --until-pause`: the push at the pause. A session gates once per
    /// wave, not per turn, so between gates nothing told it the login had
    /// filled: seven sessions on one login at about 31%/h ran into the hard
    /// limit mid-turn. Watching in the background, this exits the moment
    /// the gate would say PAUSE.
    private var untilPause = false
    /// Since when this `wait` has held for an expected switch.
    private var graceSince: Date?
    /// Whether a switch can end this run's pause, worked out on a PAUSE.
    private var outlook: PaceSwitchOutlook = .none
    /// A running switcher's next room (`nextRoomAt`) as it bore on that
    /// pause, when it was sooner than the window's reset and the switcher
    /// was holding: what `.later` waits for, or, when it does not hold, a
    /// time beyond what a wait holds for.
    private var switcherRoom: PaceRotation.NextRoom?
    private let home: String
    /// The model was `auto` before it was resolved, so a verdict records
    /// that and a later `wait` or refresh asks again rather than reusing
    /// what this session ran at gate time.
    private var modelAuto = false
    private var eta = 0
    private var retries: Int
    private var token: String?

    private var scope: [URLQueryItem] = []
    private var allAccounts = 0
    /// Every point of the last unscoped answer, kept so `report` and `json`
    /// can name the other logins without a second read (#293).
    private var lastPoints: [PaceMetricPoint] = []
    private var want: String

    private var sessionModel = ""
    private var sessionModels: [String] = []
    private var sessionAccount = ""
    private var sessionAccountSince = ""
    /// Other accounts Pacer says this session may still be billing, and the
    /// login change behind that (#357). Judged alongside `sessionAccount`.
    private var sessionMayStillBill: [String] = []
    private var sessionMayStillBillSince = ""
    private var sessionLookedUp = false
    private var autoNote = ""

    private var rows: [PaceRow] = []
    private var fetchReason: String?
    private var httpCode = ""
    private var httpBody = ""

    init(environment: [String: String], io: PaceIO) {
        env = environment
        self.io = io
        var base = environment["PACER_API"].flatMap { $0.isEmpty ? nil : $0 } ?? "http://127.0.0.1:7223"
        if base.hasSuffix("/") { base.removeLast() }
        apiBase = base
        let run = environment["PACE_RUN"].flatMap { $0.isEmpty ? nil : $0 }
        home = environment["HOME"] ?? NSHomeDirectory()
        let dir = "\(home)/.claude/pace"
        if let path = environment["PACE_STATE"].flatMap({ $0.isEmpty ? nil : $0 }) {
            statePath = path
        } else if let run {
            statePath = "\(dir)/state-\(run).json"
        } else if let session = PaceStateFile.sessionTag(environment["CLAUDE_CODE_SESSION_ID"]) {
            // One verdict per session by default (#265). A shared file let a
            // test `gate --cap 50` in one session pause every session on the
            // machine. Subagents run under their parent's session id, so a
            // session's own lanes still share one verdict.
            statePath = "\(dir)/state-session-\(session).json"
            stateIsSessionDefault = true
        } else {
            statePath = "\(dir)/state.json"
        }
        account = environment["PACE_ACCOUNT"] ?? ""
        model = environment["PACE_MODEL"] ?? ""
        if !model.isEmpty { given.insert("model") }
        retries = environment["PACE_RETRIES"].flatMap { Int($0) } ?? 3
        token = environment["PACE_TOKEN"].flatMap { $0.isEmpty ? nil : $0 }
        want = environment["PACE_ACCOUNT"] ?? ""
    }

    // MARK: - Entry

    func main(_ arguments: [String]) throws {
        var args = arguments[...]
        let sub = args.popFirst() ?? "report"
        // Everything after `feedback` is the text, flags and all: it is a
        // report of what was run, and that is what gets quoted.
        if sub == "feedback" { return try cmdFeedback(Array(args)) }
        if sub == "mode" { return try cmdMode(Array(args)) }
        if sub == "plugin" { return try PacePluginCommand(env: env, home: home, io: io).run(Array(args)) }
        while let flag = args.popFirst() {
            func value() throws -> String {
                guard let v = args.popFirst() else { try die("\(flag) needs a value") }
                return v
            }
            switch flag {
            case "--cap":      let v = try value(); cap = try capValue(v); given.insert("cap")
            case "--margin":   margin = try points(try value(), flag); given.insert("margin")
            case "--interval": interval = try integer(try value(), flag); intervalSet = true
            case "--window":   window = try value(); given.insert("window")
            case "--model":    model = try value(); given.insert("model")
            case "--eta":      eta = try duration(try value()); given.insert("eta")
            case "--account":  account = try value()
            case "--max-wait": maxWait = try integer(try value(), flag)
            case "--max-age":  maxAge = try integer(try value(), flag)
            case "--retries":  retries = try integer(try value(), flag)
            case "--state":    statePath = try value(); stateIsSessionDefault = false
            case "--no-refresh": noRefresh = true
            case "--resume-headroom": resumeHeadroom = try room(try value(), flag); given.insert("resume-headroom")
            case "--pacing":   pacingFlag = try value()
            case "--switch-grace": switchGrace = try integer(try value(), flag)
            case "--through-next-pause": throughNextPause = true
            case "--until-pause": untilPause = true
            case "-h", "--help":
                io.out(Pace.help)
                throw PaceExit(code: 0)
            default: try die("unknown flag: \(flag)")
            }
        }
        if interval < 5 { interval = 5 }
        if untilPause, throughNextPause {
            // Opposite ends of a pause: one exits when it starts, the other
            // when it is over. Two waits, run side by side.
            try die("--until-pause exits at the pause and --through-next-pause after it: run them as two waits")
        }
        do {
            let resolved = try PacingMode.resolve(
                flag: pacingFlag, environment: env,
                sessionFile: PaceModeFile.path(home: home, sessionId: env["CLAUDE_CODE_SESSION_ID"]))
            (mode, modeSource) = (resolved.mode, resolved.source)
            // On stderr, so a verdict on stdout reads as it always does.
            for warning in resolved.warnings { io.err("pace: \(warning).\n") }
        } catch {
            // Only `--pacing`, named on this command, gets here.
            try die("\(error)")
        }
        if !given.contains("margin"), let raw = env["PACE_MARGIN"], !raw.isEmpty {
            margin = try points(raw, "PACE_MARGIN")
            given.insert("margin")
        }
        if !given.contains("resume-headroom"), let raw = env["PACE_RESUME_HEADROOM"], !raw.isEmpty {
            resumeHeadroom = try room(raw, "PACE_RESUME_HEADROOM")
            given.insert("resume-headroom")
        }

        // `status` is a file read: it judges the verdict it finds, with no
        // model default (#264), and asks Pacer nothing unless it has to
        // re-gate (#266). It used to look the session up on every call, which
        // with the API off opened the store, once per reader.
        if sub != "status" {
            defaultModel()
            prepare()
        }

        switch sub {
        case "accounts": try cmdAccounts()
        case "sessions": try cmdSessions()
        case "report":   try cmdReport()
        case "json":     try cmdJSON()
        case "gate":     try cmdGate()
        case "status":   try cmdStatus()
        case "safecap":  try cmdSafecap()
        case "wait":     try cmdWait()
        default: try die("unknown subcommand '\(sub)' (\(Pace.subcommands.joined(separator: "|")))")
        }
    }

    /// A caller that names no model, in a session Pacer can identify, is
    /// asking about that session (#264). "Every window binds" paused Opus and
    /// Sonnet work on a Fable cap that never constrained it: 73 false PAUSEs
    /// in a fortnight on one machine. `auto` binds what certainly applies,
    /// and still falls back to every window when Pacer has not seen the
    /// session. `--model all` asks for every window explicitly.
    private func defaultModel() {
        if model.isEmpty, !given.contains("model"),
           let id = env["CLAUDE_CODE_SESSION_ID"], !id.isEmpty {
            model = "auto"
        }
    }

    /// Who is asking, before reading Pacer for them. Which account you are is
    /// not a function of which model you run: an orchestrator passing
    /// `--model opus` once got no session lookup, fell back to the idle
    /// active login, and reported GO at 0% while its own account sat at 65%.
    private func prepare() {
        if account.isEmpty || account == "all" { _ = resolveSession() }
        resolveAutoModel()
        setScope()
    }

    private func die(_ message: String) throws -> Never {
        io.err("pace: \(message)\n")
        throw PaceExit(code: 1)
    }

    private func integer(_ text: String, _ flag: String) throws -> Int {
        guard let v = Int(text) else { try die("\(flag) takes a whole number, not '\(text)'") }
        return v
    }

    /// A margin: whole points, none negative. A margin that raised the limit
    /// above the safe one would be a cap, and `--cap` already says that.
    private func points(_ text: String, _ name: String) throws -> Int {
        guard let v = Int(text), v >= 0 else { try die("\(name) takes a whole number of points, 0 or more, not '\(text)'") }
        return v
    }

    /// A cap: `safe`, or a percentage, with or without its `%`. Over 100 is
    /// 100, the real limit. Anything else is refused as a bad `--margin` is,
    /// not read as 0, which would always pause.
    private func capValue(_ text: String) throws -> PaceRules.Cap {
        if text == "safe" { return .safe }
        let number = text.hasSuffix("%") ? String(text.dropLast()) : text
        guard let v = Double(number), v.isFinite, v >= 0 else {
            try die("--cap takes a percentage from 0 to 100, or safe, not '\(text)'")
        }
        return .value(v > 100 ? "100" : number)
    }

    /// `--resume-headroom`: whole points, or `auto` (nil) for the default.
    private func room(_ text: String, _ name: String) throws -> Int? {
        if text == "auto" { return nil }
        guard let v = Int(text), v >= 0 else {
            try die("\(name) takes a whole number of points, 0 or more, or auto, not '\(text)'")
        }
        return v
    }

    /// "90m" / "2h" / "5400" → seconds. Anything unparseable is a typo worth
    /// stopping for, not a zero to silently ignore.
    private func duration(_ text: String) throws -> Int {
        if text.isEmpty || text == "0" { return 0 }
        let units: [Character: Int] = ["s": 1, "m": 60, "h": 3_600]
        if let unit = text.last, let scale = units[unit], let n = Int(text.dropLast()) { return n * scale }
        if let n = Int(text) { return n }
        try die("cannot read duration '\(text)' (try 90m, 2h, or plain seconds)")
    }

    // MARK: - Reading Pacer

    private func request(_ url: String, query: [URLQueryItem] = []) -> URLRequest? {
        guard var components = URLComponents(string: url) else { return nil }
        if !query.isEmpty { components.queryItems = (components.queryItems ?? []) + query }
        guard let resolved = components.url else { return nil }
        var request = URLRequest(url: resolved, timeoutInterval: 5)
        if let token { request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization") }
        return request
    }

    private func get(_ url: String, query: [URLQueryItem] = []) -> PaceResponse? {
        guard let request = request(url, query: query) else { return nil }
        return io.get(request)
    }

    /// Ask Pacer about *this* session: the model it runs and the account it
    /// bills, keyed by the id Claude Code exports into every command.
    @discardableResult
    private func resolveSession() -> Bool {
        if sessionLookedUp { return false }
        sessionLookedUp = true
        guard let id = env["CLAUDE_CODE_SESSION_ID"], !id.isEmpty else { return false }
        let base = env["PACE_SESSION_API"].flatMap { $0.isEmpty ? nil : $0 } ?? apiBase
        guard let response = get(base + "/v1/session", query: [URLQueryItem(name: "id", value: id)]),
              response.body.contains("\"sessionId\"") else { return false }
        let body = response.body
        sessionModel = Self.quotedField(body, key: "model") ?? ""
        // The login the session's next turn bills to, where Pacer says. The
        // account of its last stored turn stays on the old login after a
        // `/login` until the session writes another turn (#184).
        sessionAccount = Self.quotedField(body, key: "currentAccountId") ?? ""
        if sessionAccount.isEmpty { sessionAccount = Self.quotedField(body, key: "accountId") ?? "" }
        sessionAccountSince = Self.quotedField(body, key: "currentAccountSince") ?? ""
        sessionMayStillBill = Self.strings(in: body, key: "mayStillBillAccountIds")
            .filter { $0 != sessionAccount }
        sessionMayStillBillSince = Self.quotedField(body, key: "mayStillBillSince") ?? ""
        sessionModels = Self.models(in: body)
        return !sessionModel.isEmpty || !sessionAccount.isEmpty
    }

    /// The value on the first line naming `"key"`: the field between its third
    /// and fourth quote, empty for a non-string. Line-oriented, as `pace.sh`
    /// read it, because Pacer's encoder prints one key per line.
    static func quotedField(_ body: String, key: String) -> String? {
        for line in body.split(separator: "\n", omittingEmptySubsequences: false)
        where line.contains("\"\(key)\"") {
            let f = line.split(separator: "\"", omittingEmptySubsequences: false)
            return f.count >= 4 ? String(f[3]) : ""
        }
        return nil
    }

    /// Every string in the `"models"` array.
    static func models(in body: String) -> [String] { strings(in: body, key: "models") }

    /// Every string in the array named `key`; empty when there is none.
    static func strings(in body: String, key: String) -> [String] {
        let lines = body.replacingOccurrences(of: ",", with: "\n").split(separator: "\n")
        var inside = false
        var out: [String] = []
        for line in lines {
            if !inside, line.contains("\"\(key)\"") { inside = true }
            guard inside else { continue }
            var rest = Substring(line)
            while let open = rest.firstIndex(of: "\"") {
                let after = rest.index(after: open)
                guard let close = rest[after...].firstIndex(of: "\"") else { break }
                let value = String(rest[after..<close])
                if value != key { out.append(value) }
                rest = rest[rest.index(after: close)...]
            }
            if line.contains("]") { break }
        }
        return out
    }

    /// `--model auto` means "whatever this session is running". The note
    /// always reads `model auto: …`, so a verdict reached by default says so.
    private func resolveAutoModel() {
        guard model == "auto" else { return }
        modelAuto = true
        if sessionModels.count > 1 {
            // A parent and its subagents at once, and nothing here says which
            // one is asking: bind what certainly applies and nothing else.
            model = PaceRules.ambiguousModel
            autoNote = "model auto: ambiguous (\(sessionModels.joined(separator: ","))) — account-wide windows only; pass --model to gate on yours"
        } else if !sessionModel.isEmpty {
            model = sessionModel
            autoNote = "model auto: detected \(model)"
        } else {
            model = ""
            autoNote = "model auto: unknown — every window binds"
        }
    }

    /// Which login to ask about, and which to keep when the answer arrives.
    /// They have to agree: after a switch, asking for the session's account
    /// while keeping the *active* one filtered every row out (#184).
    private func setScope() {
        scope = []
        want = env["PACE_ACCOUNT"] ?? ""
        if account == "all" {
            // Every login judged, from the flag as from PACE_ACCOUNT: it must
            // not fall back to the session's or the active one.
            want = "all"
        } else if !account.isEmpty {
            scope = [URLQueryItem(name: "account", value: account)]
            want = account
        } else if !sessionAccount.isEmpty, !sessionMayStillBill.isEmpty {
            // In doubt between logins (#357): every account's windows, then
            // kept to the ones this session may be billing, all judged.
            scope = []
            want = ([sessionAccount] + sessionMayStillBill).joined(separator: ",")
        } else if !sessionAccount.isEmpty {
            scope = [URLQueryItem(name: "account", value: sessionAccount)]
            want = sessionAccount
        } else if let dir = env["CLAUDE_CONFIG_DIR"], !dir.isEmpty {
            // Only Pacer can turn a config directory into an id, so the
            // response is taken as already narrowed.
            scope = [URLQueryItem(name: "config_dir", value: dir)]
            want = "all"
        }
    }

    /// Look the session's account up again: a `wait` that resolved once kept
    /// asking about the login it started on (#184). An explicit `--account`
    /// stays.
    private func refreshScope() {
        if account.isEmpty || account == "all" {
            sessionLookedUp = false
            sessionAccount = ""
            sessionAccountSince = ""
            sessionMayStillBill = []
            sessionMayStillBillSince = ""
            resolveSession()
        }
        setScope()
    }

    /// Fill `rows`, or say why not in `fetchReason`:
    /// `off` (nothing answered), `auth` (401/403), `http` (anything else
    /// unhappy) or `empty` (no windows). Retried first: Pacer restarts itself
    /// for updates, and "nothing listening" during one is not "no limits".
    private func fetchRows() -> Bool {
        fetchReason = "off"
        var attempt = 1
        while attempt <= retries {
            if let response = get(api, query: scope) {
                switch response.status {
                case 401, 403:
                    fetchReason = "auth"
                    return false
                case nil, 200:
                    break
                case let code? where code >= 500:
                    // Pacer failing, restarting or busy is not an answer about
                    // the limits: tried again as silence is, and no answer
                    // after the last try.
                    if attempt < retries { io.sleep(TimeInterval(attempt)) }
                    attempt += 1
                    continue
                case let code?:
                    fetchReason = "http"
                    httpCode = String(code)
                    httpBody = response.body.split(separator: "\n", omittingEmptySubsequences: false)
                        .first.map(String.init) ?? ""
                    return false
                }
                if !response.body.isEmpty {
                    let points = PaceMetricsText.parse(response.body)
                    // Counted before narrowing, or the caveat about several
                    // signed-in accounts could never fire.
                    allAccounts = points.filter { $0.name == "pacer_account_info" }.count
                    lastPoints = points
                    rows = Self.rows(from: points, want: want)
                    if !rows.isEmpty {
                        fetchReason = nil
                        return true
                    }
                    fetchReason = "empty"
                    return false
                }
            }
            if attempt < retries { io.sleep(TimeInterval(attempt)) }
            attempt += 1
        }
        return false
    }

    /// One row per (account, window) with a reading, narrowed to one login:
    /// `want` if given (a prefix: `accounts` prints ids cut to 8, #184), else
    /// the login `pacer_account_info` marks active, else the only account.
    /// A comma-separated `want` keeps each login it names, in that order: a
    /// session in doubt between logins is judged on all of them (#357).
    static func rows(from points: [PaceMetricPoint], want: String) -> [PaceRow] {
        struct Slot: Hashable { let account: String; let window: String }
        var order: [Slot] = []
        var seen = Set<Slot>()
        var accounts: [String] = []
        var active = ""
        var pct: [Slot: Double] = [:]
        var live: [Slot: Double] = [:]
        var liveWhole: [Slot: Double] = [:]
        var liveEstimate: [Slot: Bool] = [:]
        var liveBasis: [Slot: String] = [:]
        var fields: [String: [Slot: String]] = [:]
        func slot(_ p: PaceMetricPoint) -> Slot {
            let s = Slot(account: p.label("account"), window: p.label("window"))
            if seen.insert(s).inserted { order.append(s) }
            if !accounts.contains(s.account) { accounts.append(s.account) }
            return s
        }
        let kept: Set<String> = [
            "pacer_rate_limit_reset_seconds", "pacer_rate_limit_hit_eta_seconds",
            "pacer_rate_limit_will_hit", "pacer_rate_limit_burn_percent_per_hour",
            "pacer_rate_limit_recent_burn_percent_per_hour", "pacer_rate_limit_sample_age_seconds",
            "pacer_rate_limit_live_age_seconds", "pacer_rate_limit_coverage_seconds",
            "pacer_rate_limit_short_burn_percent_per_hour",
        ]
        for p in points {
            if p.name == "pacer_account_info" {
                if p.label("active") == "true" { active = p.label("account") }
            } else if p.name == "pacer_rate_limit_used_ratio" {
                // To six places: 0.57 × 100 is a hair under 57, and a reading
                // on a `--cap` must not pass for that.
                pct[slot(p)] = (p.value * 100 * 1_000_000).rounded() / 1_000_000
            } else if p.name == "pacer_rate_limit_live_used_ratio" {
                // A tenth at most: undo the ratio's float error (0.426 × 100).
                live[slot(p)] = (p.value * 1000).rounded() / 10
            } else if p.name == "pacer_rate_limit_live_whole_ratio" {
                liveWhole[slot(p)] = (p.value * 100).rounded()
            } else if p.name == "pacer_rate_limit_live_estimate" {
                liveEstimate[slot(p)] = p.value == 1
            } else if p.name == "pacer_rate_limit_live_basis_info" {
                liveBasis[slot(p)] = p.label("basis")
            } else if kept.contains(p.name) {
                fields[p.name, default: [:]][slot(p)] = p.raw
            }
        }
        var wanted = want
        if wanted.isEmpty { wanted = !active.isEmpty ? active : (accounts.count == 1 ? accounts[0] : "") }
        if wanted == "all" { wanted = "" }
        let prefixes = wanted.split(separator: ",").map(String.init)
        func rank(_ account: String) -> Int? {
            prefixes.isEmpty ? 0 : prefixes.firstIndex { account.hasPrefix($0) }
        }
        let ranked = order.enumerated().sorted {
            (rank($0.element.account) ?? 0, $0.offset) < (rank($1.element.account) ?? 0, $1.offset)
        }.map(\.element)
        return ranked.compactMap { s in
            guard rank(s.account) != nil, let reading = pct[s] else { return nil }
            func f(_ name: String) -> String? { fields[name]?[s] }
            // Judge the live value (#318) when Pacer served one on a reading
            // recent enough for its measured error to hold; else the reading.
            let sampleAge = f("pacer_rate_limit_sample_age_seconds")
            let fresh = sampleAge.map { PaceFormat.number($0) <= PaceRules.liveMaxReadingAge } ?? false
            let livePercent = fresh ? live[s] : nil
            // The gate judges whole points (#318): the estimate cut to a
            // whole number. A Pacer from before the decimal served whole
            // points as `live_used_ratio` and no whole ratio.
            let whole = livePercent.map { liveWhole[s] ?? ($0 + 1e-6).rounded(.down) }
            let estimate = (livePercent != nil && liveEstimate[s] == true) ? livePercent : nil
            return PaceRow(
                account: s.account, identity: s.window,
                label: PaceRules.label(forIdentity: s.window),
                model: PaceRules.model(forIdentity: s.window),
                percent: whole ?? reading,
                resetsIn: f("pacer_rate_limit_reset_seconds"),
                hitEta: f("pacer_rate_limit_hit_eta_seconds"),
                burn: f("pacer_rate_limit_burn_percent_per_hour"),
                willHit: f("pacer_rate_limit_will_hit") ?? "0",
                recentBurn: f("pacer_rate_limit_recent_burn_percent_per_hour"),
                sampleAge: sampleAge,
                reading: livePercent == nil ? nil : reading,
                liveAge: livePercent == nil ? nil : f("pacer_rate_limit_live_age_seconds"),
                estimate: estimate,
                coverage: f("pacer_rate_limit_coverage_seconds"),
                shortBurn: f("pacer_rate_limit_short_burn_percent_per_hour"),
                liveBasis: livePercent == nil ? nil : liveBasis[s])
        }
    }

    // MARK: - Shared pieces

    private var selectedRows: [PaceRow] { PaceRules.selected(rows, window: window) }
    private var bindingRows: [PaceRow] { PaceRules.binding(rows, window: window, model: model) }

    /// A `--window` that matches nothing is a typo, not "no limits".
    ///
    /// `judging` is for the commands that judge by the model too: a window
    /// that exists but binds none of this model's work would leave nothing to
    /// judge and always say go.
    private func requireSelection(judging: Bool = false) throws {
        if window.isEmpty || window == "all" { return }
        if selectedRows.isEmpty {
            io.err("pace: --window '\(window)' matches no window. Available: \(rows.map(\.label).joined(separator: ", "))\n")
            throw PaceExit(code: 1)
        }
        if judging, bindingRows.isEmpty {
            io.err("pace: --window '\(window)' with --model '\(model)' leaves no window to judge. Available: \(rows.map(\.label).joined(separator: ", "))\n")
            throw PaceExit(code: 1)
        }
    }

    private func autoNoteText() -> String { autoNote.isEmpty ? "" : " (\(autoNote))" }

    /// Whose numbers these are, when that had to be inferred.
    private func scopeCaveat() -> String {
        if !want.isEmpty, want != "all" { return "" }
        if allAccounts <= 1 { return "" }
        let judged = Set(rows.map(\.account)).count
        // A profile Pacer knows is answered with its own login: nothing was guessed.
        if scope.contains(where: { $0.name == "config_dir" }), judged <= 1 { return "" }
        let tail = "pass --account, or run where CLAUDE_CODE_SESSION_ID is set)"
        if judged > 1 {
            // Not the active login's alone: every login's windows bind, so
            // the most constrained decides.
            return gateOnly
                ? " (\(allAccounts) accounts signed in and this session could not be identified — this verdict judges every login; \(tail)"
                : " (\(allAccounts) accounts signed in and this session could not be identified — these are every login's numbers, the most constrained deciding; \(tail)"
        }
        if gateOnly {
            return " (\(allAccounts) accounts signed in and this session could not be identified — this verdict is about the active login, which may not be the one billing you; \(tail)"
        }
        return " (\(allAccounts) accounts signed in and this session could not be identified — these are the active login's numbers, which may not be the ones billing you; \(tail)"
    }

    private func tripReason(_ trip: PaceRules.Trip) -> String {
        if trip.why == "room" {
            let limit = trip.limit + Double(trip.room)
            let left = PaceFormat.percent(PaceFormat.awkNumber(max(0, limit - PaceFormat.number(trip.percentText))))
            return "\(trip.label) at \(PaceFormat.percent(trip.percentText))% on \(trip.account.prefix(8)) is \(left) points below its \(PaceFormat.awkNumber(limit))% limit, short of the \(trip.room) a resume needs"
        }
        if trip.why == "eta" {
            return "\(trip.label) at \(PaceFormat.percent(trip.percentText))% is projected to fill in \(PaceFormat.human(trip.hitEta)) (horizon \(PaceFormat.human(eta)))"
        }
        let at = "\(windowName(trip)) at \(PaceFormat.percent(trip.percentText))% >= "
        if case .value(let text) = cap, !trip.fromSafe { return at + "cap \(text)%" }
        if margin > 0 { return at + "safe limit \(trip.safe)% − \(margin)" }
        return at + "safe limit \(PaceFormat.awkNumber(trip.limit))%"
    }

    /// `5h`, or `5h on e34c1234` when more than one login is judged.
    private func windowName(_ trip: PaceRules.Trip) -> String {
        trip.label + (Set(bindingRows.map(\.account)).count > 1 ? " on \(trip.account.prefix(8))" : "")
    }

    /// What the verdict was judged against: the safe limit per window (less
    /// any margin, `5h 97% − 3`), a cap, or with both, the cap and the
    /// margined safe limits, of which each window takes the lower.
    private func capNote() -> String {
        let safe = "safe limit " + bindingRows.map {
            "\(accountTag($0))\($0.label) \(PaceRules.safeLimit($0))%" + (margin > 0 ? " − \(margin)" : "")
        }.joined(separator: ", ")
        switch cap {
        case .safe:
            return safe
        case .value(let text):
            return margin > 0 ? "cap \(text)%, \(safe)" : "cap \(text)%"
        }
    }

    private func summary() -> String {
        bindingRows.map { "\(accountTag($0))\($0.label) \(String(format: "%.0f", $0.percent))%" }
            .joined(separator: ", ")
    }

    /// `e34c1234 ` before a window's label when more than one login is being
    /// judged (#357), so "7d 87%, 7d 2%" says whose is whose. Nothing
    /// otherwise: one login's line reads as it always did.
    private func accountTag(_ row: PaceRow) -> String {
        Set(bindingRows.map(\.account)).count > 1 ? "\(row.account.prefix(8)) " : ""
    }

    /// Why this session is judged on more than one login (#357), said the
    /// way the gate says it could not identify a session: in the verdict.
    /// Empty when it is not.
    private func doubtReason() -> String {
        guard !sessionMayStillBill.isEmpty, Set(rows.map(\.account)).count > 1 else { return "" }
        let others = sessionMayStillBill.map { String($0.prefix(8)) }.joined(separator: ", ")
        let when = PaceFormat.isoFormatter.date(from: sessionMayStillBillSince)
            .map { " at \(PaceFormat.utcClock($0))" } ?? ""
        return "judged on every login this session may be billing: the login moved to "
            + "\(sessionAccount.prefix(8))\(when) without a switch that running sessions follow, "
            + "and this session was running before it, so it may still be on \(others); "
            + "switching away and back with an account switcher moves every session"
    }

    private func doubtNoteText() -> String {
        let reason = doubtReason()
        return reason.isEmpty ? "" : " (\(reason))"
    }

    /// Whether the account this run judges moves with the default login
    /// (#343), decided the way `setScope` picked it: an explicit `--account`
    /// does not; a session Pacer knows does when it is on the default login
    /// (Pacer gives a `currentAccountSince` for exactly those); a pinned
    /// `CLAUDE_CONFIG_DIR` does not; the active login does.
    private var followsLogin: Bool {
        if !account.isEmpty { return false }
        if !sessionAccount.isEmpty { return !sessionAccountSince.isEmpty }
        if let dir = env["CLAUDE_CONFIG_DIR"], !dir.isEmpty { return false }
        return true
    }

    /// The accounts the rows were judged on, in order, once each.
    private var judgedAccounts: [String] {
        var seen = Set<String>()
        return rows.map(\.account).filter { seen.insert($0).inserted }
    }

    /// How long after the app writes a new login a gate whose data still
    /// names the old one waits for it to catch up (#343). The API snapshot
    /// is rebuilt the moment the login moves, so this is about one build. A
    /// disagreement older than this is not lag (a pick in Settings moves the
    /// active account without the login), and waiting would only slow every
    /// gate down.
    static let loginCatchUpWindow: TimeInterval = 60
    /// Looks, 0.5 s apart, a gate takes for the data to catch up: about 5 s.
    static let loginCatchUpLooks = 10
    /// The life of a GO written while the data still disagreed: a minute, so
    /// the next `status` after it re-gates on caught-up data.
    static let laggingGoLife: TimeInterval = 60

    /// After a login switch the API snapshot can still be the old login's
    /// for a build, and a gate that read it would record the old account as
    /// if it were the new login's verdict: exactly the stale GO #343 is
    /// about, shortened to the moments after a switch. So when the account a
    /// login-following gate judged is not the login the app wrote down a
    /// moment ago, look again until it is. If it never is, `loginLag` says so
    /// and the verdict is written short-lived.
    private func catchUpWithLogin() {
        loginLag = nil
        guard followsLogin, let marker = io.loginMarker(),
              io.now().timeIntervalSince(marker.changedAt) < Self.loginCatchUpWindow,
              !judgedAccounts.contains(marker.accountId) else { return }
        for _ in 0..<Self.loginCatchUpLooks {
            io.nap(0.5)
            let kept = (rows, allAccounts)
            refreshScope()
            if !fetchRows() {
                (rows, allAccounts) = kept
                fetchReason = nil
            }
            if judgedAccounts.contains(marker.accountId) || !followsLogin { return }
        }
        loginLag = (marker.accountId, judgedAccounts.joined(separator: ","))
    }

    /// A GO is written with when it runs out (#313), from the rows it was
    /// judged on, so a `wait`'s resume carries one as a gate's GO does.
    private func writeState(_ status: String, trip: String = "", percent: String? = nil,
                            resets: String? = nil, note: String, tripped: PaceRules.Trip? = nil) {
        let now = io.now()
        var life = PaceRules.goLife(goExpiry(), maxAge: maxAge)
        if loginLag != nil { life = min(life, Self.laggingGoLife) }
        lastGoUntil = status == "go" ? now.addingTimeInterval(life) : nil
        PaceStateFile(path: statePath).write(.init(
            status: status, tripWindow: trip, model: model, cap: cap, eta: eta, window: window,
            modelAuto: modelAuto, margin: margin, resumeHeadroom: resumeHeadroom,
            usedPercent: percent, resetsIn: resets,
            note: note + autoNoteText() + doubtNoteText() + lagNoteText(),
            tripIdentity: tripped?.identity ?? "", tripAccount: tripped?.account ?? "",
            tripLimit: tripped?.limit, goUntil: lastGoUntil,
            account: judgedAccounts.joined(separator: ","), accountFlag: account,
            login: io.loginMarker()?.accountId ?? "", followsLogin: followsLogin,
            switchOutlook: status == "paused" ? outlook.rawValue : ""), now: now, lockHeld: holdingStateLock)
    }

    /// The key of the verdict this caller asked for by naming its model
    /// (#530), and any account it named: what a gate run with the same flags
    /// keeps its verdict under. Nil when it named no model, which reads the
    /// latest verdict, as it always did.
    private func requestedVerdictKey() -> String? {
        guard given.contains("model"), !model.isEmpty else { return nil }
        return PaceStateFile.slotKey(model: model, auto: modelAuto || model == "auto", accountFlag: account)
    }

    /// The verdict this caller answers from: its model's own, where the file
    /// keeps one (#530), else the latest. Read afresh on every call, since a
    /// refresh rewrites the file.
    private func callerVerdict() -> PaceStateFile {
        let file = PaceStateFile(path: statePath)
        guard let key = verdictKey else { return file }
        let exact = file.verdict(for: key)
        if let exact, staleness(exact) == nil { return exact }
        // No fresh verdict under that exact name: one gated under another name
        // for the same model answers (W3: `opus` is `claude-opus-5-5`), the
        // most recent that is not stale. Not `auto`'s, not one that judged all
        // models, and none this caller would refuse (another `--margin`,
        // `--cap` or `--account`): that one was never the answer, and taken it
        // stood in the way of gating the caller's own stale verdict again.
        if !modelAuto, model != "auto", model != "all" {
            let flag = account
            let matches = file.keptVerdicts().filter { kept in
                guard kept.key != key, kept.verdict.bare("autoModel") != "true",
                      (kept.verdict.quoted("accountFlag") ?? "") == flag else { return false }
                return mismatch(kept.verdict) == nil
            }.map(\.verdict)
            func newest(_ list: [PaceStateFile]) -> PaceStateFile? {
                list.max { ($0.age(now: io.now()) ?? .max) > ($1.age(now: io.now()) ?? .max) }
            }
            if let fresh = newest(matches.filter { staleness($0) == nil }) { return fresh }
            if let exact { return exact }
            if let old = newest(matches) { return old }
        }
        return exact ?? file
    }

    /// The login the app wrote down, while Pacer's data still names another
    /// account and the switch is recent enough to be lag (#531): within a
    /// gate's catch-up window, or `--switch-grace` when that is longer, as a
    /// wait already holds that long for a switch to come. Nil once the data
    /// names it, for a verdict that does not follow the login, and for a
    /// lasting disagreement (a pick in Settings), which waiting will not fix
    /// and a gate judges as it stands.
    private func loginAhead() -> String? {
        guard followsLogin, let marker = io.loginMarker(),
              io.now().timeIntervalSince(marker.changedAt) < max(Self.loginCatchUpWindow, TimeInterval(switchGrace)),
              !judgedAccounts.contains(marker.accountId) else { return nil }
        return marker.accountId
    }

    /// Said when the gate's data had not caught up with a login switch.
    private func lagNoteText() -> String {
        guard let lag = loginLag else { return "" }
        return " (the login moved to \(lag.login.prefix(8)) moments ago and Pacer's data still says \(lag.judged.prefix(8)); judged on that, re-gating within a minute)"
    }

    /// A GO judged on a reading older than `--max-age` says so: with no recent
    /// readings there is no burn, so the old level is held to the 98% limit
    /// and the GO is weaker than it looks. It stays a GO.
    private func oldReadingText() -> String {
        let old = bindingRows.compactMap { row -> String? in
            guard let age = row.sampleAge.flatMap({ $0.isEmpty ? nil : PaceFormat.number($0) }),
                  age > Double(maxAge) else { return nil }
            return "the \(row.label) reading is \(PaceFormat.human(Int(age))) old"
        }
        return old.isEmpty ? "" : " (\(old.joined(separator: ", ")))"
    }

    private func goExpiry() -> PaceRules.Expiry? {
        PaceRules.goExpiry(bindingRows, cap: cap, margin: margin, horizon: eta)
    }

    /// The gate's GO line says when it runs out only where a window, not the
    /// shelf life, decides that.
    private func untilText() -> String {
        guard let until = lastGoUntil, let expiry = goExpiry(), expiry.seconds < Double(maxAge) else { return "" }
        let at = PaceFormat.utcClock(until)
        if expiry.why == "eta" {
            return " Good until \(at): \(expiry.label) is then projected to fill within \(PaceFormat.human(eta))."
        }
        return " Good until \(at): \(expiry.label) reaches its \(PaceFormat.awkNumber(expiry.limit))% limit in ~\(PaceFormat.human(Int(expiry.seconds.rounded()))) at \(String(format: "%.0f", expiry.burn))%/h."
    }

    /// Inside a session with informed pacing, where the planning guidance is:
    /// the gate's line is how an agent learns the user turned it on.
    private func informedHint() -> String {
        guard mode == .informed, !(env["CLAUDE_CODE_SESSION_ID"] ?? "").isEmpty else { return "" }
        return " Informed pacing is on: the pacer skill's planning.md applies."
    }

    /// What went wrong, and how loudly: `off` is ordinary; `auth` and `http`
    /// are misconfigurations a run must not mistake for "no limits".
    private func apiOffNote() {
        switch fetchReason ?? "off" {
        case "auth":
            io.err("pace: Pacer requires a token and this one was rejected. Set PACE_TOKEN to the token in Pacer → Settings → Integrations. NOT gating — fix this or the run is unpaced.\n")
        case "http":
            io.err("pace: Pacer answered HTTP \(httpCode.isEmpty ? "?" : httpCode) at \(api)\(httpBody.isEmpty ? "" : ": \(httpBody)"). NOT gating.\n")
        case "empty":
            io.out("pace: Pacer answered but reported no rate-limit windows yet — it may not have polled since launch. Proceeding ungated.\n")
        default:
            io.out("pace: no Pacer to read — nothing answered at \(api) and Pacer's data could not be opened. Proceeding ungated.\n")
        }
    }

    private var offExitCode: Int32 {
        switch fetchReason ?? "off" {
        case "auth", "http": return 4
        default: return 2
        }
    }

    // MARK: - Commands

    /// What `report` and `accounts` say first in gate-only mode: they still
    /// answer (a refusal invites workarounds, and the user's own question
    /// deserves its answer), but say what the numbers are not for.
    static let gateOnlyHeader = "pacer: gate-only pacing — these numbers answer the user's question. They never choose a model, fan-out width or scope; `pacer gate` decides when to stop.\n"

    private func cmdReport() throws {
        guard fetchRows() else { apiOffNote(); throw PaceExit(code: offExitCode) }
        try requireSelection()
        if gateOnly { io.out(Self.gateOnlyHeader) }
        let rotating = followsLogin ? rotation() : nil
        let switchComing = rotating?.expectsSwitch(off: judgedAccounts) ?? false
        if !autoNote.isEmpty { io.out("pace: \(autoNote)\n") }
        let doubt = doubtReason()
        if !doubt.isEmpty { io.out("pace: \(doubt)\n") }
        let multi = Set(rows.map(\.account)).count > 1
        let now = io.now()
        for row in selectedRows {
            let prefix = multi ? Self.pad(String(row.account.prefix(8)), 8) + " " : ""
            var rate = ""
            if let recent = row.recentBurn {
                rate = " · \(PaceFormat.signed(recent))%/h now"
                // The last 10 minutes beside it when they climb faster (#614):
                // the rate the gate pads for while usage surges.
                if let short = row.shortBurn,
                   PaceFormat.number(short) - PaceFormat.number(recent) > 5 {
                    rate += " (\(PaceFormat.signed(short)) last 10m)"
                }
                // The engine's smoothed slope beside the measured half-hour
                // rate, when they disagree enough to tell a burst from a climb.
                if let burn = row.burn,
                   abs(PaceFormat.number(recent) - PaceFormat.number(burn)) > 5 {
                    rate += " (\(PaceFormat.signed(burn)) avg)"
                }
            } else if let burn = row.burn {
                rate = " · \(PaceFormat.signed(burn))%/h"
            }
            // A login that fills is left for another when a switcher has one
            // with room: "full in" is this login's, not the machine's.
            let full = (row.willHit == "1" && row.hitEta != nil)
                ? " · full in \(PaceFormat.human(row.hitEta))" + (switchComing && row.model.isEmpty ? " (rotation moves on)" : "")
                : ""
            var mine = ""
            if !model.isEmpty, model != "all", !row.model.isEmpty,
               !PaceRules.binds(windowModel: row.model, wanted: model) {
                mine = "  — binds \(row.model) only"
            }
            // An estimate (#318) is written as every Pacer surface writes it,
            // with its decimal, marked, and the reading it started from:
            // `42.6% est · read 42% 3m ago`. A reading stays `42% used`.
            var shown = Self.pad(PaceFormat.percent(row.percentText), 4, right: true) + "% used"
            if let estimate = row.estimate {
                let age = row.sampleAge.map { " " + PaceFormat.human($0) + " ago" } ?? ""
                shown = Self.pad(PacerMeterFormat.number(estimate, isEstimate: true), 4, right: true) + "% est · read "
                    + PacerMeterFormat.percent(row.readingPercent, isEstimate: false) + age
            }
            io.out(prefix + Self.pad(row.label, 10) + " " + shown
                   + rate + PaceFormat.coverageNote(row.coverage) + full + " · resets in " + Self.pad(PaceFormat.human(row.resetsIn), 7)
                   + " (" + PaceFormat.clock(row.resetsIn, now: now) + ")" + mine + "\n")
        }
        // After the windows, so the lines above are the same for a machine
        // with one login. An agent that read only the active login's windows
        // took them for the machine's capacity (#293).
        if let others = otherLogins() { io.out(others.line(now: now) + "\n") }
        if let rotating {
            io.out(switchComing
                   ? "rotation: on — at this login's limit the account switcher moves sessions to a login with room\n"
                   : "rotation: on, \(rotating.holding ? "holding" : "no target") — no login has room to move to\n")
        }
        if let note = LoginChangeAudit.reportNote(
            unexplained: LoginChangeAudit.unexplained(in: io.loginChanges(), now: now)) {
            io.out(note + "\n")
        }
    }

    /// The logins other than the ones `rows` shows, judged as the gate judges
    /// them. Nil on a one-login machine, and for `--account all`, which
    /// already lists every login.
    private func otherLogins() -> PaceOtherLogins? {
        if account == "all" { return nil }
        var points = lastPoints
        // A scoped answer holds one login; the others need an unscoped read.
        if !scope.isEmpty {
            guard let response = get(api), !response.body.isEmpty else { return nil }
            points = PaceMetricsText.parse(response.body)
        }
        let shown = Set(rows.map(\.account))
        let everything = Self.rows(from: points, want: "all").filter { !shown.contains($0.account) }
        // A running switcher's heartbeat says which of them it would move
        // sessions to: "with room" counts those, so the line agrees with the
        // `rotation:` line beside it. Any controller's, by the heartbeat's
        // general contract (`PaceRotation`); one small file read.
        return PaceOtherLogins(rows: everything, leaving: leavingBurns(), resumeHeadroom: resumeHeadroom,
                               rotation: rotation())
    }

    /// The burn of each window on the login(s) judged, by identity: the work
    /// that would move onto another login, which it needs room for.
    private func leavingBurns() -> [String: Double] {
        var burns: [String: Double] = [:]
        for row in rows {
            if let burn = PaceRules.burnRate(row) { burns[row.identity] = max(burns[row.identity] ?? 0, burn) }
        }
        return burns
    }

    // MARK: - Pacing mode and other logins

    private var gateOnly: Bool { mode == .gate }

    /// An account switcher's heartbeat, if one is running (`PaceRotation`).
    private func rotation() -> PaceRotation? {
        PaceRotation.read(path: PaceRotation.path(home: home, environment: env), now: io.now())
    }

    /// Whether a login switch can end a pause here, and the other logins it
    /// was judged from. Only for a verdict that follows the login: a session
    /// pinned to its own profile, or an `--account`, is not moved by one.
    ///
    /// A running switcher is believed over Pacer's own reading of the other
    /// logins: it knows its exclusions and caps, and when it is holding, no
    /// switch is coming whatever the other logins look like, until the next
    /// room it names (`nextRoomAt`) for a window resetting in `resetsIn`. Not
    /// holding and with no target, it names no switch at all: it counts this
    /// login as having room, so its next room is no time it moves off it
    /// (`PaceRotation.nextRoom`).
    private func switchOutlook(resetsIn: String?) -> (PaceSwitchOutlook, PaceOtherLogins?) {
        switcherRoom = nil
        guard followsLogin else { return (.none, nil) }
        let others = otherLogins()
        if let rotation = rotation() {
            if rotation.expectsSwitch(off: judgedAccounts) { return (.expected, others) }
            switcherRoom = nextRoom(rotation, resetsIn: resetsIn)
            return (switcherRoom?.holds == true ? .later : .none, others)
        }
        if let others, !others.withRoom.isEmpty { return (.possible, others) }
        return (.none, others)
    }

    /// The switcher's next room for a window that resets in `resetsIn`
    /// seconds: nil with no switcher, no reset known, or no room sooner
    /// than it (`PaceRotation.nextRoom`). `dueSince`: when a wait first
    /// found it due, which its grace runs from.
    private func nextRoom(_ rotation: PaceRotation?, resetsIn: String?, dueSince: Date? = nil) -> PaceRotation.NextRoom? {
        guard let rotation, let secs = resetsIn.flatMap(PaceFormat.integer) else { return nil }
        let now = io.now()
        return rotation.nextRoom(before: now.addingTimeInterval(TimeInterval(secs)), now: now,
                                 maxWait: TimeInterval(maxWait), dueSince: dueSince)
    }

    /// `another login in the rotation should have room Tue 5:00 AM (switcher)`:
    /// how every line names a switcher's next room.
    private func roomText(_ room: PaceRotation.NextRoom) -> String {
        "another login in the rotation should have room \(PaceFormat.clock(at: room.at, now: io.now())) (switcher)"
    }

    /// `Sat 6:59 AM`, or `?`, for a window resetting in `seconds`.
    private func resetClock(_ seconds: String?) -> String { PaceFormat.clock(seconds, now: io.now()) }

    /// `this login`, or `login glob0002` for one this session is not known to
    /// bill: judged on every login (`--account all`, or none could be told
    /// apart), the full one may be another's.
    private func pausedLogin(_ trip: PaceRules.Trip) -> String {
        let own = [sessionAccount] + sessionMayStillBill
        return judgedAccounts.count > 1 && !own.contains(trip.account) ? "login \(trip.account.prefix(8))" : "this login"
    }

    /// What a gate-only PAUSE tells an agent: no percentages, only what to
    /// do and when room comes back.
    private func gateOnlyPause(_ trip: PaceRules.Trip) -> String {
        let at = trip.why == "eta" ? "has reached the point the gate stops at" : "is at its limit"
        let clock = resetClock(trip.resetsIn)
        let who = pausedLogin(trip)
        // Another window at its limit has no known reset: nothing says when
        // this pause ends, so "it resumes then" would be a promise.
        if trip.othersUnknownReset {
            return "\(who) \(at) until \(clock) at the earliest; another window at its limit has no known reset. "
                + "Checkpoint, stop, and tell the user."
        }
        let beyond = trip.resetsIn.flatMap(PaceFormat.integer).map { $0 > maxWait } ?? false
        switch outlook {
        case .expected:
            return "\(who) \(at), and the account switcher has a login with room to move to. "
                + "Checkpoint, then run `pacer wait` in the background: it resumes on the switch."
        case .later:
            // Every login in the rotation spent, one sooner than this one: a
            // session told to stop here stopped for good (2026-12-15).
            let room = switcherRoom.map { "; \(roomText($0))" } ?? ""
            return "\(who) \(at) until \(clock)\(room). "
                + "Checkpoint, then run `pacer wait` in the background: it resumes on the switch"
                + (beyond ? "." : " or at the reset.")
        case .possible:
            if beyond {
                // Nothing will switch on its own, and `wait` does not sleep
                // that long: the user decides.
                return "\(who) \(at) until \(clock); another login has room, and a switch to it ends the pause. "
                    + "Checkpoint, stop, and tell the user both."
            }
            return "\(who) \(at); another login has room, and a switch to it ends the pause. "
                + "Checkpoint, tell the user, then run `pacer wait` in the background: it resumes on a switch "
                + "or when the limit resets (\(clock))."
        case .none:
            if beyond, let room = switcherRoom {
                // Sooner than this login's reset, but further off than a
                // wait holds for: the sooner time is the one to tell.
                return "\(who) \(at) until \(clock); \(roomText(room)), later than a wait holds for. "
                    + "Checkpoint, stop, and tell the user when room is back."
            }
            if beyond {
                return "\(who) \(at) until \(clock), longer than a wait sleeps through. "
                    + "Checkpoint, stop, and tell the user when it resets."
            }
            return "\(who) \(at) until \(clock). "
                + "Checkpoint, then run `pacer wait` in the background: it resumes then."
        }
    }

    /// The other-logins line a PAUSE adds in informed mode, with what a
    /// switch would do. `namingRoom: false` where the line before it already
    /// named a next room further off than a wait holds for.
    private func informedOthers(_ others: PaceOtherLogins?, namingRoom: Bool = true) -> String {
        guard let others else { return "" }
        var line = others.line(now: io.now())
        switch outlook {
        case .expected: line += " — the account switcher has a target with room; `pacer wait` resumes on the switch"
        case .later: line += switcherRoom.map { " — \(roomText($0)); `pacer wait` holds for the switch" } ?? ""
        case .possible: line += " — a switch to one ends this pause"
        case .none:
            // Only a room that is further off than a wait holds for, which
            // the gate's informed PAUSE names nowhere else. A wait that stops
            // after its hold for the room ran out finds the room still
            // holding on a fresh read (`.later` made `.none`): "later than a
            // wait holds for" would be false there (0.9.21 review).
            if namingRoom, let room = switcherRoom, !room.holds {
                line += " — \(roomText(room)), later than a wait holds for"
            }
        }
        return line + "\n"
    }

    private func cmdJSON() throws {
        guard fetchRows() else {
            io.out("{\"ok\": false, \"reason\": \"\(fetchReason ?? "off")\"}\n")
            throw PaceExit(code: offExitCode)
        }
        try requireSelection()
        // Whose windows these are, and since when that login has been signed
        // in, so a loop can see a switch without diffing accounts (#184).
        let selected = selectedRows
        let acct = selected.first?.account ?? ""
        let since = (!acct.isEmpty && acct == sessionAccount) ? sessionAccountSince : ""
        var text = "{\n  \"ok\": true,\n  \"at\": \"\(PaceFormat.utcStamp(io.now()))\",\n"
        text += "  \"account\": \(acct.isEmpty ? "null" : "\"\(acct)\""),\n"
        text += "  \"accountSince\": \(since.isEmpty ? "null" : "\"\(since)\""),\n"
        // Only when there is doubt, so a session Pacer is sure of reads as
        // it always did (#357).
        if !sessionMayStillBill.isEmpty {
            text += "  \"mayStillBill\": [" + sessionMayStillBill.map { "\"\($0)\"" }.joined(separator: ", ") + "],\n"
        }
        if let others = otherLogins() { text += "  \"otherAccounts\": " + others.json + ",\n" }
        text += "  \"windows\": [\n"
        text += selected.map { row in
            "    {\"account\": \"\(row.account)\", \"identity\": \"\(row.identity)\", \"label\": \"\(row.label)\", "
            + "\"model\": \"\(row.model)\", \"usedPercent\": \(PaceFormat.awkNumber(row.readingPercent)), "
            + (row.isLive
               ? "\"livePercent\": \(PaceFormat.awkNumber(row.estimate ?? row.readingPercent)), "
                 + "\"liveWholePercent\": \(row.percentText), "
                 + "\"liveIsEstimate\": \(row.isEstimate ? "true" : "false"), "
                 + "\"liveAgeSeconds\": \(row.liveAge ?? "null"), "
               : "")
            + "\"resetsInSeconds\": \(row.resetsIn ?? "null"), "
            + "\"willHitLimit\": \(PaceFormat.number(row.willHit) == 1 ? "true" : "false"), "
            + "\"hitEtaSeconds\": \(row.hitEta ?? "null"), \"burnPercentPerHour\": \(row.burn ?? "null"), "
            + "\"recentBurnPercentPerHour\": \(row.recentBurn ?? "null"), "
            // Only when Pacer resolved one (#614), so a window without a surge
            // reads as it always did.
            + (row.shortBurn.map { "\"shortBurnPercentPerHour\": \($0), " } ?? "")
            + "\"sampleAgeSeconds\": \(row.sampleAge ?? "null"), \"safeLimit\": \(PaceRules.safeLimit(row)), "
            + "\"binds\": \(PaceRules.binds(windowModel: row.model, wanted: model) ? "true" : "false")}"
        }.joined(separator: ",\n")
        if !selected.isEmpty { text += "\n" }
        text += "  ]\n}\n"
        io.out(text)
    }

    private func cmdGate() throws {
        if stateIsSessionDefault { PaceStateFile.pruneSessionFiles(beside: statePath, now: io.now()) }
        guard fetchRows() else {
            writeState("unknown", note: "not gating (\(fetchReason ?? "off"))")
            apiOffNote()
            if (fetchReason ?? "off") == "off" { io.out("pace: no Pacer — proceeding ungated.\n") }
            throw PaceExit(code: offExitCode)
        }
        try requireSelection(judging: true)
        catchUpWithLogin()
        guard let trip = PaceRules.evaluate(bindingRows, cap: cap, margin: margin, horizon: eta) else {
            writeState("go", note: "\(summary()) (\(capNote()))")
            if gateOnly {
                // Go, and nothing else: a percentage here is what agents
                // planned with (`PacingMode`).
                io.out("pace: GO.\(autoNoteText())\(doubtNoteText())\(scopeCaveat())\(lagNoteText())\(oldReadingText())\n")
            } else {
                io.out("pace: GO — \(summary()) (\(capNote())).\(untilText())\(autoNoteText())\(doubtNoteText())\(scopeCaveat())\(lagNoteText())\(oldReadingText())\(informedHint())\n")
            }
            throw PaceExit(code: 0)
        }
        let others = recordPause(trip)
        io.out(pauseLine(trip) + "\n")
        if !gateOnly { io.out(informedOthers(others)) }
        throw PaceExit(code: 10)
    }

    /// Write a PAUSE verdict for `trip`, as `gate` does, and return the other
    /// logins it was judged with. A pause is rare and worth one more read:
    /// whether a switch to another login ends it, which is most of what a
    /// pause means on a machine that rotates logins.
    private func recordPause(_ trip: PaceRules.Trip) -> PaceOtherLogins? {
        let others: PaceOtherLogins?
        (outlook, others) = switchOutlook(resetsIn: trip.resetsIn)
        writeState("paused", trip: trip.label, percent: trip.percentText, resets: trip.resetsIn,
                   note: "\(tripReason(trip)); resets in \(PaceFormat.human(trip.resetsIn))", tripped: trip)
        return others
    }

    /// The gate's PAUSE line, without its newline: what ends the pause and
    /// how to wait in gate-only pacing, the numbers in informed. Needs
    /// `outlook`, so after `recordPause`.
    private func pauseLine(_ trip: PaceRules.Trip) -> String {
        if gateOnly {
            return "pace: PAUSE — \(gateOnlyPause(trip))\(autoNoteText())\(doubtNoteText())\(lagNoteText())"
        }
        return "pace: PAUSE — \(tripReason(trip)), resets in \(PaceFormat.human(trip.resetsIn)) (\(PaceFormat.clock(trip.resetsIn, now: io.now()))).\(trip.othersUnknownReset ? " Another window at its limit has no known reset, so this is the earliest it ends." : "")\(autoNoteText())\(doubtNoteText())\(lagNoteText())"
    }

    /// Why a verdict cannot be obeyed as it stands.
    private enum Staleness {
        case missing
        case old(age: Int)
        /// No readable time, or one more than a minute ahead of the clock (it
        /// was set back): a verdict that cannot say how old it is stands for
        /// nothing.
        case undated
        /// Dated more than a minute ahead of the clock.
        case future
        case expired(trip: String)
        /// A GO past its `goUntil`: a window it binds was projected to reach
        /// its limit by then (#313).
        case spent(until: Date)
        /// The default login is no longer the one the verdict was gated
        /// under, and the verdict follows it (#343): it describes an account
        /// the caller is no longer billing.
        case loginMoved(to: String, gated: String)

        /// For the line saying it was re-gated.
        var reason: String {
            switch self {
            case .missing: return "no verdict yet"
            case .old(let age): return "the verdict was \(age < 60 ? "\(age)s" : "\(age / 60)m") old"
            case .undated: return "the verdict has no readable time"
            case .future: return "the verdict is dated in the future"
            case .expired(let trip): return "the \(trip.isEmpty ? "window" : trip) pause had expired"
            case .spent(let until): return "the go verdict ran out at \(PaceFormat.utcClock(until))"
            case .loginMoved(let to, _): return "the login moved to \(to.prefix(8))"
            }
        }
    }

    /// How far ahead of the clock a verdict's time may be (clocks differ a little).
    private static let clockSkew = 60
    /// How long an `unknown` stands before `status` gates again.
    private static let unknownLife = 60

    private func staleness(_ state: PaceStateFile) -> Staleness? {
        guard state.exists else { return .missing }
        guard let age = state.age(now: io.now()) else { return .undated }
        if age < -Self.clockSkew { return .future }
        if age > maxAge { return .old(age: age) }
        // An `unknown` is what a failed gate leaves. Pacer may be back within
        // the minute, so it must not hold a fan-out blind for a whole shelf life.
        if state.quoted("status") == "unknown", age > Self.unknownLife { return .old(age: age) }
        // One small file read, no Pacer: the login the app wrote down against
        // the one the verdict was gated under. No marker, no check.
        if state.followsLogin, let marker = io.loginMarker(),
           (state.quoted("login") ?? "") != marker.accountId {
            return .loginMoved(to: marker.accountId, gated: state.quoted("account") ?? "")
        }
        if state.quoted("status") == "paused",
           let resetIn = state.bare("resetsInSeconds"), let secs = Int(resetIn), resetIn.allSatisfy(\.isNumber),
           age >= secs {
            return .expired(trip: state.quoted("tripWindow") ?? "")
        }
        if state.quoted("status") == "go", let until = state.goUntil, io.now() >= until {
            return .spent(until: until)
        }
        return nil
    }

    /// Two model names are one model when either contains the other, ignoring
    /// case and punctuation (`PaceRules.binds`' rule for a window's model).
    private static func sameModel(_ a: String, _ b: String) -> Bool {
        let x = PaceRules.normalized(a), y = PaceRules.normalized(b)
        if x.isEmpty || y.isEmpty { return x == y }
        return x.contains(y) || y.contains(x)
    }

    /// Why this caller cannot take that verdict, or nil if it can: it is about
    /// another model, margin, cap or account.
    private func mismatch(_ state: PaceStateFile) -> String? {
        // `--model auto` takes a verdict gated by `auto` without asking Pacer
        // anything; otherwise the session's model is looked up to compare.
        let bothAuto = model == "auto" && state.bare("autoModel") == "true"
        if model == "auto", !bothAuto { prepare() }
        // A verdict is only about the model it was gated for.
        let gatedModel = state.quoted("model") ?? ""
        // Names match as `gate` matches a window's model to the one asked for
        // (W3): the server says "Fable" where a caller says `claude-fable-5-1`.
        // `all` is about everything, so only a verdict that judged everything
        // answers it.
        let gatedAll = gatedModel.isEmpty || gatedModel == "all"
        if !bothAuto, !model.isEmpty {
            let same = model == "all" ? gatedAll : (!gatedAll && Self.sameModel(gatedModel, model))
            if !same {
                return "unknown: last gate was for '\(gatedAll ? "every model" : gatedModel)', not '\(model)' — re-gate."
            }
        }
        // So is a margin: a verdict gated at the safe limit says nothing about
        // a caller who wanted to stop three points short of it (#263).
        let gatedMargin = state.bare("margin").flatMap { Int($0) } ?? 0
        if given.contains("margin"), gatedMargin != margin {
            return "unknown: last gate was with margin \(gatedMargin), not \(margin) — re-gate."
        }
        // A cap likewise: a verdict gated at 85 says nothing about a caller
        // who allows 95. Compared as numbers, so 85 is 85.0.
        if given.contains("cap") {
            let gatedCap = state.bare("cap").map { $0.replacingOccurrences(of: "\"", with: "") } ?? "safe"
            let same: Bool
            switch cap {
            case .safe: same = gatedCap == "safe"
            case .value(let text):
                same = gatedCap != "safe" && Double(gatedCap) != nil && Double(gatedCap) == Double(text)
            }
            if !same {
                let mine: String
                if case .value(let text) = cap { mine = "\(text)%" } else { mine = "safe" }
                return "unknown: last gate was with cap \(gatedCap == "safe" ? "safe" : "\(gatedCap)%"), not \(mine) — re-gate."
            }
        }
        // And an account named outright (#343): a verdict about this
        // session's login says nothing about an account asked for by id.
        let gatedFlag = state.quoted("accountFlag") ?? ""
        if !account.isEmpty, gatedFlag != account {
            return "unknown: last gate was for \(gatedFlag.isEmpty ? "this session's account" : "account '\(gatedFlag)'"), not '\(account)' — re-gate."
        }
        return nil
    }

    private func cmdStatus() throws {
        // A caller that names its model reads that model's verdict (#530):
        // a fan-out of two models is gated once for each.
        verdictKey = requestedVerdictKey()
        // Lanes run for 15-60 minutes and a verdict goes stale in 15, so a
        // lane that only reads went blind partway through (#266). A stale,
        // expired or missing verdict is re-gated here, by one reader for all
        // of them. Not one for another model or margin: re-gating that with
        // its own settings would give this caller the same refusal, and with
        // this caller's, would take the verdict away from its owner.
        if !noRefresh, let stale = staleness(callerVerdict()) {
            if case .missing = stale { refresh(stale) } else if mismatch(callerVerdict()) == nil { refresh(stale) }
        }
        let state = callerVerdict()
        guard state.exists else {
            io.out("pace: no state file (\(statePath)) — run 'gate' first.\n")
            throw PaceExit(code: 3)
        }
        // A verdict has a shelf life: a crashed orchestrator's last word is a
        // snapshot of a window that has since moved.
        switch staleness(state) {
        case .old(let age)?:
            io.out("stale: last gated \(age / 60)m ago (max \(state.quoted("status") == "unknown" ? min(maxAge, Self.unknownLife) : maxAge)s) — treat as unknown and re-gate.\n")
            throw PaceExit(code: 3)
        case .undated?:
            io.out("stale: the verdict has no readable time — treat as unknown and re-gate.\n")
            throw PaceExit(code: 3)
        case .future?:
            io.out("stale: the verdict is dated in the future (the clock was set back?) — treat as unknown and re-gate.\n")
            throw PaceExit(code: 3)
        default:
            break
        }
        if let refusal = mismatch(state) {
            io.out(refusal + "\n")
            throw PaceExit(code: 3)
        }
        let status = state.quoted("status") ?? ""
        // A pause ends when the window that caused it resets, whatever its
        // shelf life says.
        switch staleness(state) {
        case .expired(let trip)?:
            io.out("stale: the \(trip.isEmpty ? "window" : trip) pause has expired — that window reset since; re-gate.\n")
            throw PaceExit(code: 3)
        case .spent(let until)?:
            // Near a limit a GO lasts minutes, not the whole shelf life: past
            // this, the window it was judged on is projected at its limit.
            io.out("stale: the go verdict ran out at \(PaceFormat.utcClock(until)) — at the burn it was gated on, a window it binds is at its limit by now; re-gate.\n")
            throw PaceExit(code: 3)
        case .loginMoved(let to, let gated)?:
            // Whatever it says, it says it about an account this session has
            // stopped billing.
            let was = gated.isEmpty ? "" : " (it was gated for \(gated.split(separator: ",").map { $0.prefix(8) }.joined(separator: ", ")))"
            io.out("stale: the login moved to \(to.prefix(8)) since this verdict was gated\(was); re-gate.\n")
            throw PaceExit(code: 3)
        default:
            break
        }
        switch status {
        case "go":
            io.out(state.goUntil.map { "go (until \(PaceFormat.utcClock($0)))\n" } ?? "go\n")
            throw PaceExit(code: 0)
        case "paused":
            io.out("paused: \(gateOnly ? gateOnlyPausedNote(state) : state.quoted("note") ?? "")\n")
            throw PaceExit(code: 10)
        default:
            io.out("unknown\n")
            throw PaceExit(code: 3)
        }
    }

    /// A paused verdict as a gate-only `status` says it: what to wait for,
    /// never the percentage the full note carries.
    private func gateOnlyPausedNote(_ state: PaceStateFile) -> String {
        // A reset further off than `--max-wait` is what `gate` tells to stop
        // for, and `status` says the same, not "wait for the reset".
        let beyond = state.bare("resetsInSeconds").flatMap(PaceFormat.integer).map { $0 > maxWait } ?? false
        var clock = "?"
        if let stamp = state.quoted("updatedAt"), let written = PaceFormat.isoFormatter.date(from: stamp),
           let resets = state.bare("resetsInSeconds").flatMap(Double.init) {
            let left = max(0, Int(ceil(written.addingTimeInterval(resets).timeIntervalSince(io.now()))))
            clock = PaceFormat.clock(String(left), now: io.now())
        }
        switch state.quoted("switch") ?? "" {
        case PaceSwitchOutlook.expected.rawValue:
            return "checkpoint and wait — the account switcher is moving to a login with room"
        case PaceSwitchOutlook.later.rawValue:
            return "checkpoint and wait — the account switcher expects another login in the rotation to have room before this one resets"
        case PaceSwitchOutlook.possible.rawValue:
            // A wait that stopped (exit 20) recorded it: its reset is beyond
            // what a wait sleeps through.
            if beyond || (state.quoted("note") ?? "").hasPrefix("manual:") {
                return "checkpoint and stop — the limit resets \(clock); another login has room, and a switch to it ends the pause"
            }
            return "checkpoint and wait — another login has room; a switch to it, or the reset (\(clock)), ends the pause"
        default:
            if beyond || (state.quoted("note") ?? "").hasPrefix("manual:") {
                return "checkpoint and stop — the limit resets \(clock)"
            }
            return "checkpoint and wait for the reset (\(clock))"
        }
    }

    /// How many times, 0.1 s apart, a reader that lost the race waits for the
    /// winner's verdict: about 3 s.
    static let refreshNaps = 30

    /// Re-gate a stale or missing verdict, single-flight (#266): of the
    /// readers that find it stale, the one that takes the lock beside the
    /// state file reads Pacer and writes the verdict; the rest wait briefly
    /// for it, and give up (exit 3, as before) if it does not come. So the
    /// cost is one read of Pacer per staleness period, however many lanes.
    private func refresh(_ stale: Staleness) {
        let lock = PaceRefreshLock(path: PaceStateFile(path: statePath).lockPath)
        defer { lock.release() }
        for attempt in 0...Self.refreshNaps {
            switch lock.acquire() {
            case .unavailable:
                // Nowhere to put a lock is nowhere to put a verdict either.
                return
            case .acquired:
                // Another reader may have re-gated while this one waited.
                if staleness(callerVerdict()) == nil { return }
                holdingStateLock = true
                regate(stale)
                holdingStateLock = false
                if staleness(callerVerdict()) == nil {
                    io.err("pace: \(stale.reason) — re-gated.\n")
                }
                return
            case .held:
                if attempt == Self.refreshNaps { return }
                io.nap(0.1)
                if staleness(callerVerdict()) == nil {
                    io.err("pace: \(stale.reason) — another reader re-gated it.\n")
                    return
                }
            }
        }
    }

    /// A gate by the stale verdict's own settings (a missing one's are this
    /// call's), its line unprinted: `status` answers from the file it writes.
    private func regate(_ stale: Staleness) {
        if case .missing = stale { defaultModel() } else { inherit(from: callerVerdict(), force: true) }
        prepare()
        let shown = io
        io.out = { _ in }
        defer { io = shown }
        do { try cmdGate() } catch {}
    }

    /// What a `wait` was not told, it takes from the verdict it is waiting
    /// out (#258). A gate that paused on `--eta 1h` or `--cap 85`, followed by
    /// a bare `wait` as the skill's protocol says, used to judge by the safe
    /// limit alone and "resume" at once, so an orchestrator looped gate →
    /// pause → wait → resume → gate. Flags and PACE_MODEL still win.
    private func inheritFromGate() {
        let state = callerVerdict()
        guard state.exists else { return }
        let taken = inherit(from: state, force: false)
        // Resolved after, not inside: a refresh adopts `auto` before the
        // session has been looked up.
        resolveAutoModel()
        if !taken.isEmpty {
            progress("pace: waiting by the gate's settings (\(taken.joined(separator: ", "))).\n")
        }
    }

    /// A `wait`'s running commentary. An armed wait (`--through-next-pause`,
    /// #612, or `--until-pause`) runs in the background for a whole session,
    /// and everything it prints reaches the agent when it exits: it says one
    /// thing, its exit line.
    private func progress(_ line: String) {
        if !throughNextPause, !untilPause { io.out(line) }
    }

    /// What an armed wait adds to its exit line: arm the next one.
    private var rearmText: String {
        throughNextPause ? " Re-arm `pacer wait --through-next-pause` in the background." : ""
    }

    /// Take a verdict's gating settings: those this call was not given, or
    /// with `force` (a refresh, #266), all of them. Returns the ones that
    /// changed anything, as flags. An `auto` model is left for the caller to
    /// resolve.
    @discardableResult
    private func inherit(from state: PaceStateFile, force: Bool) -> [String] {
        var taken: [String] = []
        if force || !given.contains("cap"), let raw = state.bare("cap"), !raw.isEmpty {
            if !raw.contains("safe") {
                cap = .value(raw)
                taken.append("--cap \(raw)")
            } else {
                cap = .safe
            }
        }
        if force || !given.contains("margin"), let raw = state.bare("margin"), let points = Int(raw) {
            margin = points
            if points > 0 { taken.append("--margin \(points)") }
        }
        if force || !given.contains("resume-headroom"), let raw = state.bare("resumeHeadroom"), !raw.isEmpty {
            if raw.contains("auto") {
                resumeHeadroom = nil
            } else if let points = Int(raw), points >= 0 {
                resumeHeadroom = points
                taken.append("--resume-headroom \(points)")
            }
        }
        if force || !given.contains("eta"), let raw = state.bare("eta"), let seconds = Int(raw) {
            eta = seconds
            if seconds > 0 { taken.append("--eta \(PaceFormat.human(seconds))") }
        }
        if force || !given.contains("model") {
            if state.bare("autoModel") == "true" {
                // Asked again, not reused: which models the session runs
                // changes while it waits.
                model = "auto"
                autoNote = ""
                taken.append("--model auto")
            } else if let m = state.quoted("model"), force || !m.isEmpty {
                model = m
                modelAuto = false
                autoNote = ""
                if !m.isEmpty { taken.append("--model \(m)") }
            }
        }
        if force || !given.contains("window"), let w = state.quoted("window"), !w.isEmpty {
            window = w
            if w != "all" { taken.append("--window \(w)") }
        }
        // An account the gate was told outright (#343). Without it a refresh
        // re-gated this session's login instead, and a bare `wait` read the
        // difference as a switch.
        if account.isEmpty, let flag = state.quoted("accountFlag"), !flag.isEmpty {
            account = flag
            taken.append("--account \(flag)")
        }
        return taken
    }

    /// The gate's own trip, when this wait judges by the gate's rules and the
    /// window binds it (#267). A wait started just after a gate must not
    /// release because the safe limit moved in between; one told another
    /// cap, margin, horizon or window is asking its own question.
    private func seededAnchor() -> PaceRules.Anchor? {
        let state = callerVerdict()
        guard state.exists, state.quoted("status") == "paused",
              let identity = state.quoted("tripIdentity"), !identity.isEmpty,
              let limit = state.bare("tripLimit").flatMap(Double.init),
              let percent = state.bare("usedPercent").flatMap(Double.init) else { return nil }
        let recordedCap = state.bare("cap") ?? ""
        let sameCap: Bool
        switch cap {
        case .safe: sameCap = recordedCap.contains("safe")
        case .value(let text): sameCap = recordedCap == text
        }
        guard sameCap,
              (state.bare("margin").flatMap { Int($0) } ?? 0) == margin,
              (state.bare("eta").flatMap { Int($0) } ?? 0) == eta,
              (state.quoted("window") ?? "all") == window else { return nil }
        let label = state.quoted("tripWindow") ?? PaceRules.label(forIdentity: identity)
        guard PaceRules.watches(label: label, identity: identity, window: window),
              PaceRules.binds(windowModel: PaceRules.model(forIdentity: identity), wanted: model) else { return nil }
        var resetsAt: Date?
        if let stamp = state.quoted("updatedAt"), let written = PaceFormat.isoFormatter.date(from: stamp),
           let resets = state.bare("resetsInSeconds").flatMap(Double.init) {
            resetsAt = written.addingTimeInterval(resets)
        }
        let fromSafe = cap.number.map { limit < $0 } ?? true
        let trip = PaceRules.Trip(
            label: label, percentText: PaceFormat.awkNumber(percent), resetsIn: nil,
            why: percent >= limit ? "cap" : "eta", hitEta: nil, limit: limit,
            identity: identity, account: state.quoted("tripAccount") ?? "",
            safe: Int(limit) + (fromSafe ? margin : 0), fromSafe: fromSafe)
        return PaceRules.Anchor(trip: trip, resetsAt: resetsAt)
    }

    private func anchor(_ trip: PaceRules.Trip) -> PaceRules.Anchor {
        PaceRules.Anchor(trip: trip, resetsAt: trip.resetsIn.map { io.now().addingTimeInterval(PaceFormat.number($0)) })
    }

    /// Seconds until the anchored window resets, as the state file and the
    /// messages print them.
    private func remaining(_ anchor: PaceRules.Anchor) -> String? {
        anchor.resetsAt.map { String(max(0, Int(ceil($0.timeIntervalSince(io.now()))))) }
    }

    private func cmdWait() throws {
        // A wait for one model of a mixed fan-out takes that model's gate (#530).
        verdictKey = requestedVerdictKey()
        inheritFromGate()
        // A switch restores headroom at once and Pacer sees it within
        // seconds, so a waiter looks more often than a reading changes (#184).
        // The API's snapshot is rebuilt about as often.
        if !intervalSet { interval = 15 }
        if untilPause { try watchUntilPause() }
        var held = PaceRules.Anchor?.none
        if let seeded = seededAnchor() { held = seeded }
        var announced = false, overruled = false, everRead = false, fails = 0, lagAnnounced = false
        // The first look of the silence this wait is in: nothing answered since
        // the last reading.
        var silentSince: Date?
        // The switcher's next room this wait last held a far-off pause for,
        // and the one it last said it was waiting for, as it printed it.
        var roomHeld: Date?, roomAnnounced: (at: Date, text: String)?
        // The first look of that hold that found the room due: the room then
        // (`at`) and the look's time (`since`), which the room's grace runs
        // from. Kept whatever later heartbeats say, so a switcher rewriting
        // its next room as about now on every loop cannot hold the wait for
        // days (0.9.21 review).
        var roomDue: (at: Date, since: Date)?
        // The first look of this pause that found a room due, kept when a
        // room named later clears `roomDue`: a switcher alternating a due
        // room with one hours on re-armed a fresh grace at every due look,
        // and the wait never stopped (0.9.21 review).
        var firstDue: Date?
        // Whether the last look held for a next room (a room hold or a lapse
        // hold), not for a switch grace: a grace that flickers off for one
        // look is no room hold to lapse from (0.9.21 review).
        var heldForRoom = false
        // The last fresh heartbeat this wait read; since when its looks have
        // found none fresh; when it last judged one; and whether that look
        // held the pause for the switcher.
        var lastFresh: PaceRotation?, staleSince: Date?, lastLook: Date?, heldForSwitch = false
        // Since when this wait's looks have found the room it was holding for
        // gone (no next room it may hold for, or a switcher no longer
        // holding) or, once due, named later: kept for `freshFor` of those
        // looks, as a stale heartbeat is.
        var lapseSince: Date?
        // The windows at their limit at the last look.
        var wasFull: [PaceRules.Trip] = []
        // In a pause past `--max-wait`, another full window that resets within
        // it, which the wait still holds to, and since when it does.
        var sooner: PaceRules.Anchor?, soonerSince: Date?
        // Since when this pause has had no known reset: it ends after
        // `--max-wait` too, or it never would.
        var undatedSince: Date?
        while true {
            refreshScope()
            if !fetchRows() {
                // A blip is not a reset: Pacer restarts itself for updates, and
                // "the server went away" at 95% must not read as "go ahead".
                if everRead, (fetchReason ?? "off") != "auth" {
                    // Only while Pacer says nothing at all, and only for a
                    // reset this wait may sleep to: a pause with one does not
                    // end early because Pacer went away. It keeps asking, and
                    // the next answer decides. Judged from when the silence
                    // began, so it never holds for longer than `--max-wait`.
                    // Any answer without windows (signed out, a request
                    // refused), and any other pause (a week held for a
                    // switch), has `--max-age` below and no more: held to a
                    // known reset too, they kept a wait for hours or days.
                    if (fetchReason ?? "off") == "off", let anchor = held, let reset = anchor.resetsAt {
                        let since = silentSince ?? io.now()
                        let first = silentSince == nil
                        silentSince = since
                        if reset.timeIntervalSince(since) <= TimeInterval(maxWait) {
                            if io.now() < reset {
                                if first {
                                    progress("pace: Pacer stopped answering (off) — holding the pause until its reset, not resuming.\n")
                                }
                                io.sleep(TimeInterval(interval))
                                continue
                            }
                            // Another window full at the last answer may still
                            // be: it is held for in turn, as ever.
                            let answered = lastLook ?? since
                            if let next = PaceRules.named(wasFull.filter({
                                ($0.identity, $0.account) != (anchor.trip.identity, anchor.trip.account)
                                    && answered.addingTimeInterval($0.resetSeconds) > io.now()
                            })) {
                                held = PaceRules.Anchor(trip: next, resetsAt: next.resetsIn.map { _ in
                                    answered.addingTimeInterval(next.resetSeconds)
                                })
                                continue
                            }
                            // Not a GO on file: nothing confirmed the room, so `status` gates again.
                            writeState("unknown", note: "\(anchor.trip.label) reset was due and Pacer was not answering")
                            io.out(gateOnly ? "pace: the limit has reset and Pacer is not answering. Resume.\(rearmText)\n"
                                   : "pace: reset — the \(anchor.trip.label) window was due to roll over and Pacer is not answering to confirm it. Resume.\(rearmText)\n")
                            throw PaceExit(code: 0)
                        }
                    }
                    fails += 1
                    if fails * interval < maxAge {
                        if fails == 1 {
                            progress("pace: Pacer stopped answering (\(fetchReason ?? "off")) — holding the pause, not resuming.\n")
                        }
                        io.sleep(TimeInterval(interval))
                        continue
                    }
                }
                writeState("unknown", note: "Pacer unreadable while waiting (\(fetchReason ?? "off"))")
                apiOffNote()
                if (fetchReason ?? "off") == "off", !throughNextPause { io.out("pace: cannot gate; proceeding ungated.\n") }
                throw PaceExit(code: offExitCode)
            }
            everRead = true
            fails = 0
            silentSince = nil
            try requireSelection(judging: true)
            func noteBurns() {
                for row in rows {
                    if let burn = PaceRules.burnRate(row) { seenBurn[Self.burnKey(row.account, row.identity)] = burn }
                }
            }
            noteBurns()
            // A login switch the data has not caught up with (#531): the app
            // has written the new login and Pacer's data still names the old
            // one. Judged on that, a wait stopped (exit 20) on the old login's
            // week seconds after a switch onto a login with room, while a gate
            // a moment later said GO. Look again as a gate does, and while the
            // data still lags, judge nothing: neither stop nor resume on the
            // old login's reading.
            catchUpWithLogin()
            noteBurns()
            if let moved = loginAhead() {
                if !lagAnnounced {
                    let was = judgedAccounts.map { String($0.prefix(8)) }.joined(separator: ", ")
                    progress(gateOnly
                           ? "pace: the login switched — waiting for Pacer's data to follow it before judging the new login…\n"
                           : "pace: the login moved to \(moved.prefix(8)) and Pacer's data still says \(was) — waiting for it to follow before judging the new login…\n")
                    lagAnnounced = true
                }
                io.sleep(TimeInterval(interval))
                continue
            }
            lagAnnounced = false
            let full = PaceRules.full(bindingRows, cap: cap, margin: margin, horizon: eta)
            let trip = PaceRules.named(full)
            let fullBefore = wasFull
            wasFull = full
            let accounts = Set(rows.map(\.account))
            let nowOn = accounts.count == 1 ? accounts.first ?? "" : ""

            var current: PaceRules.Anchor
            if let anchored = held {
                current = anchored
            } else {
                // Headroom at the first look: no pause to wait out. An armed
                // wait (#612) has one coming, and watches for it: quietly,
                // writing nothing, so the gate's own verdict stands until it
                // trips. Then it holds the pause as any wait does.
                guard let trip else {
                    if throughNextPause {
                        io.sleep(TimeInterval(interval))
                        continue
                    }
                    writeState("go", note: "headroom restored (\(summary()))")
                    throw PaceExit(code: 0)
                }
                current = anchor(trip)
                held = current
            }
            // Only three things end a pause, and the message names which:
            // the window's cycle reset, the session moved to another login,
            // or its usage really fell. A safe limit that rose is none of them.
            let switched = !nowOn.isEmpty && !current.trip.account.isEmpty && nowOn != current.trip.account
            let release = switched ? nil : PaceRules.release(current, rows: rows, now: io.now(), horizon: eta)
            if switched {
                // The switch held for came: a pause on the new login is a new
                // one, with its own grace and its own next room.
                graceSince = nil
                roomHeld = nil
                roomDue = nil
                firstDue = nil
                roomAnnounced = nil
                lapseSince = nil
                sooner = nil
                soonerSince = nil
            }
            if switched || release != nil {
                undatedSince = nil
                // Of the windows that were full on the login it left, the one
                // that resets soonest is asked for room on the new one.
                let ownReset = remaining(current).map(PaceFormat.number) ?? .infinity
                let leaving = fullBefore.filter { $0.resetSeconds < ownReset }
                    .min { $0.resetSeconds < $1.resetSeconds } ?? current.trip
                if trip == nil, switched, let short = shortOfRoom(on: nowOn, leaving: leaving) {
                    // Under the limit, but every session waiting here would
                    // resume onto it at once and fill it within minutes.
                    let from = current.trip.account.prefix(8)
                    current = short.hold
                    held = current
                    let left = remaining(current) ?? current.trip.resetsIn
                    if gateOnly {
                        progress("pace: switched login, but the new one is short of room — still waiting, for more room or its reset (\(PaceFormat.clock(left, now: io.now()))).\n")
                    } else {
                        progress("pace: account switched (\(from) → \(nowOn.prefix(8))), but \(tripReason(current.trip))\(short.why) — holding for more room or its reset in ~\(PaceFormat.human(left)) (\(PaceFormat.clock(left, now: io.now()))).\n")
                    }
                    announced = true
                    // Said: the "would pass the limit now" line is this one.
                    overruled = true
                } else {
                    guard let trip else {
                        try resume(from: current, switched: switched ? nowOn : nil, release: release)
                    }
                    // Cleared, and the gate's rules still trip: wait that out.
                    if switched {
                        progress(gateOnly
                               ? "pace: switched login, but the new one is at its limit too — still waiting.\n"
                               : "pace: account switched (\(current.trip.account.prefix(8)) → \(nowOn.prefix(8))), but \(tripReason(trip)).\n")
                    }
                    current = anchor(trip)
                    held = current
                    announced = switched
                    overruled = false
                }
            }
            // How it reads now, where this poll has the window: the anchor
            // keeps the limit and the reset, the reading the rest.
            let shown = (trip?.identity == current.trip.identity && trip?.account == current.trip.account)
                ? trip! : current.trip
            let left = remaining(current) ?? shown.resetsIn
            let off = current.trip.account.isEmpty ? judgedAccounts : [current.trip.account]
            let now = io.now()
            // A gap in the wait's own looks longer than a switcher's loop past
            // its interval: the Mac asleep. It starts the stale and lapse
            // clocks over.
            let gap = lastLook.map { now.timeIntervalSince($0) > Double(interval) + 60 } ?? true
            var rotating: PaceRotation?
            if followsLogin {
                if let fresh = rotation() {
                    rotating = fresh
                    lastFresh = fresh
                    staleSince = nil
                } else if heldForSwitch, let kept = lastFresh {
                    // One stale look does not end a hold (0.9.21 review).
                    // After the Mac sleeps, the wait's first look comes
                    // before the switcher, asleep too, has written again; and
                    // the switcher skips its write on a loop with no
                    // readings. Only a heartbeat stale across this wait's own
                    // looks for `freshFor` is a stopped switcher. A gap in
                    // those looks longer than a switcher's loop past the
                    // wait's interval (the Mac asleep) starts that over.
                    if staleSince == nil || gap { staleSince = now }
                    if let since = staleSince, now.timeIntervalSince(since) < PaceRotation.freshFor { rotating = kept }
                } else {
                    staleSince = nil
                }
            }
            lastLook = now
            let heldBefore = heldForRoom
            heldForSwitch = false
            heldForRoom = false
            // The switcher's next room (`nextRoomAt`), when it is sooner than
            // this window's reset. Read again at every look: the switcher
            // moves it earlier when a login is renewed, or later. Its grace
            // runs from the first look that found it due (`roomDue`), this
            // one if none has yet (`PaceRotation.dueSince`: due by this
            // clock, or by the switcher's own).
            let dueNow = rotating?.dueSince(now: now)
            var room = nextRoom(rotating, resetsIn: left, dueSince: roomDue?.since ?? dueNow)
            undatedSince = left == nil ? undatedSince ?? now : nil
            let heldOut = undatedSince.map { now.timeIntervalSince($0) >= TimeInterval(maxWait) } == true
            if let secs = heldOut ? .max : left.flatMap(PaceFormat.integer), secs > maxWait {
                // A window that resets beyond `--max-wait` (a weekly one, and
                // on an Ultra login every pause is weekly) used to end the
                // wait at once with "checkpoint and stop", seconds before a
                // rotation controller switched the login onto one with room.
                // When a running switcher says it has a target, hold for the
                // switch, for `--switch-grace`.
                //
                // A switch this wait was already holding for, which the
                // switcher says it has made onto a login Pacer's data does not
                // show yet (#531), is still coming: its target is the active
                // login now, so it is no longer offered as one. That holds for
                // a switch onto the switcher's next room too.
                let expecting = rotating.map {
                    $0.expectsSwitch(off: off)
                        || ((graceSince != nil || roomHeld != nil) && $0.hasSwitched(off: judgedAccounts))
                } ?? false
                if expecting {
                    if graceSince == nil { graceSince = io.now() }
                } else {
                    graceSince = nil
                }
                if let since = graceSince, io.now().timeIntervalSince(since) < Double(switchGrace) {
                    outlook = .expected
                    writeState("paused", trip: current.trip.label, percent: current.trip.percentText, resets: left,
                               note: "waiting for a login switch: \(tripReason(current.trip)); resets in ~\(PaceFormat.human(left))",
                               tripped: current.trip)
                    if !announced {
                        progress(gateOnly
                               ? "pace: paused — waiting for the account switcher to move to a login with room…\n"
                               : "pace: \(tripReason(shown)) — the account switcher has a login with room; waiting up to \(PaceFormat.human(switchGrace)) for the switch (the window itself resets \(PaceFormat.clock(left, now: io.now())))…\n")
                        announced = true
                    }
                    heldForSwitch = true
                    lapseSince = nil
                    io.sleep(TimeInterval(interval))
                    continue
                }
                // A room that came due and is named later now, not due: a
                // login's reading went missing for a loop, and the switcher
                // skipped it and named the next login's reset. The hold's
                // grace ran from the room that came due, so it cut a later
                // room short at 10 minutes, and stopped at once on one beyond
                // `--max-wait`, saying the switcher expected no room before
                // this reset (0.9.21 review). A room rewritten as about now
                // stays due, so it is never one: its grace still runs out.
                let movedLater = roomDue != nil && rotating?.nextRoomAt != nil && dueNow == nil
                // The room this look holds for. Not after a grace that ran
                // out (`graceSince` still set here): the switcher had a login
                // with room and did not move to it, so it is not moving on
                // its own bar (a per-model weekly cap, a `--cap` below its
                // bar). It also writes its next room as about now while it
                // has a target, and a hold for that slid on with every
                // rewrite until this window reset, days later (0.9.21 review).
                var holdFor = graceSince == nil && !movedLater && room?.holds == true ? room : nil
                // The room that came due has had its grace, and no switch came.
                let dueRanOut = !movedLater
                    && roomDue.map { now.timeIntervalSince($0.since) >= PaceRotation.roomGrace } == true
                if graceSince == nil, holdFor == nil, rotating != nil, let kept = roomHeld,
                   lapseSince != nil || (heldBefore && !dueRanOut) {
                    // The room this wait held for, gone from the heartbeat
                    // (`nextRoomAt` null for a loop, a switcher not holding
                    // for one) or named later after it came due. One look is
                    // not enough to end a hold of hours, as one stale
                    // heartbeat is not (0.9.21 review): a login's reading
                    // goes `unavailable` or `token_expired` for a loop, and
                    // the switcher skips it. Held as before for `freshFor` of
                    // this wait's own looks; a gap in them starts that over.
                    if lapseSince == nil || gap { lapseSince = now }
                    if let since = lapseSince, now.timeIntervalSince(since) < PaceRotation.freshFor {
                        outlook = .later
                        writeState("paused", trip: current.trip.label, percent: current.trip.percentText, resets: left,
                                   note: "waiting for the account switcher's next room (\(PaceFormat.utcStamp(kept))): \(tripReason(current.trip)); resets in ~\(PaceFormat.human(left))",
                                   tripped: current.trip)
                        heldForSwitch = true
                        heldForRoom = true
                        io.sleep(TimeInterval(interval))
                        continue
                    }
                    lapseSince = nil
                    let ranOutThisPause = firstDue.map { now.timeIntervalSince($0) >= PaceRotation.roomGrace } == true
                    if movedLater && !ranOutThisPause {
                        // Still named later: a new room, with its own grace
                        // from when it comes due, held for while the
                        // switcher is holding and it is sooner than this
                        // window's reset. Otherwise the stop below says why.
                        roomDue = nil
                        room = nextRoom(rotating, resetsIn: left, dueSince: dueNow)
                        holdFor = room?.holds == true ? room : nil
                    }
                }
                if let room = holdFor {
                    // Every login in the rotation spent (2026-12-15): the wait
                    // stopped on this login's week, Monday, while another
                    // login's reset came Tuesday and the switcher moved to it,
                    // with nothing left to wake the session. A running
                    // switcher that is holding and names a next room sooner
                    // than this reset is held for, up to `roomGrace` past the
                    // first look that finds it due, within `roomHoldCap`
                    // (`PaceRotation.nextRoom`). Not holding, it is not moving
                    // off this login (a per-model cap, a `--cap` below its
                    // bar), and the wait stops as it always did.
                    //
                    // Due on an earlier look: its grace already runs.
                    let dueBefore = roomDue != nil
                    if roomDue == nil, let since = dueNow {
                        roomDue = (at: room.at, since: since)
                        if firstDue == nil { firstDue = since }
                    }
                    roomHeld = room.at
                    outlook = .later
                    writeState("paused", trip: current.trip.label, percent: current.trip.percentText, resets: left,
                               note: "waiting for the account switcher's next room (\(PaceFormat.utcStamp(room.at))): \(tripReason(current.trip)); resets in ~\(PaceFormat.human(left))",
                               tripped: current.trip)
                    // Said again when the switcher moves it: when the time
                    // it prints changes, by a minute or more. The switcher
                    // works its next room out from a reset's seconds left on
                    // each loop, so it shifts by a second either way, and
                    // across a minute's edge that changed the printed time
                    // with nothing moved. Not once the room was due on an
                    // earlier look: its grace runs from then, whatever time
                    // comes next. A room moved to one due on arrival (by the
                    // switcher's clock, `PaceRotation.dueSince`) is said.
                    let text = roomText(room)
                    var say = true
                    if let last = roomAnnounced {
                        say = !dueBefore && last.text != text && abs(room.at.timeIntervalSince(last.at)) >= 60
                    }
                    if say {
                        let deadline = (roomDue?.since ?? room.at).addingTimeInterval(PaceRotation.roomGrace)
                        let until = Int(deadline.timeIntervalSince(now).rounded())
                        progress(gateOnly
                               ? "pace: paused — \(text), before this login's reset (\(PaceFormat.clock(left, now: io.now()))); waiting for the switch…\n"
                               : "pace: \(tripReason(shown)) — \(text); waiting up to \(PaceFormat.human(until)) for the switch (the window itself resets \(PaceFormat.clock(left, now: io.now())))…\n")
                        roomAnnounced = (at: room.at, text: text)
                        announced = true
                    }
                    heldForSwitch = true
                    heldForRoom = true
                    lapseSince = nil
                    io.sleep(TimeInterval(interval))
                    continue
                }
                // Another window at its limit resets within `--max-wait`. That
                // does not end this pause, but until then the login may be
                // switched, or a session in doubt between two logins (#357)
                // turn out to be on the other one. Naming the sooner window,
                // 0.9.22 waited for it and saw both; stopping here at once
                // missed them. Never past `--max-wait` from the first such look.
                if let kept = sooner, !judgedAccounts.contains(kept.trip.account)
                    || PaceRules.release(kept, rows: rows, now: now, horizon: eta) != nil { sooner = nil }
                if sooner == nil, !heldOut {
                    let since = soonerSince ?? now
                    let room = since.timeIntervalSince(now) + TimeInterval(maxWait)
                    let next = full.filter {
                        $0.resetSeconds <= room
                            && ($0.identity, $0.account) != (current.trip.identity, current.trip.account)
                    }.max { $0.resetSeconds < $1.resetSeconds }
                    if let next {
                        sooner = anchor(next)
                        soonerSince = since
                        progress(gateOnly
                               ? "pace: paused — the limit resets \(PaceFormat.clock(left, now: now)), beyond --max-wait; another window at its limit resets \(PaceFormat.clock(next.resetsIn, now: now)). Holding until then…\n"
                               : "pace: \(tripReason(shown)) and resets in \(PaceFormat.human(left)) — beyond max-wait. \(windowName(next)) is at its limit too and resets in \(PaceFormat.human(next.resetsIn)): holding until then (\(PaceFormat.clock(next.resetsIn, now: now)))…\n")
                    }
                }
                if let sooner {
                    outlook = .none
                    writeState("paused", trip: current.trip.label, percent: current.trip.percentText, resets: left,
                               note: "holding until \(windowName(sooner.trip)) resets (~\(PaceFormat.human(remaining(sooner)))): \(tripReason(current.trip)); resets in ~\(PaceFormat.human(left))",
                               tripped: current.trip)
                    io.sleep(TimeInterval(interval))
                    continue
                }
                let others: PaceOtherLogins?
                (outlook, others) = switchOutlook(resetsIn: left)
                // Judged on this look's heartbeat above: a stop is not
                // recorded as a hold because the file changed in between.
                if outlook == .later { outlook = .none }
                // Nor as a switch to come after a switch grace ran out: the
                // switcher still lists its target and has not moved to it,
                // so `expected` here made an informed stop say "`pacer wait`
                // resumes on the switch" right after "did not switch within
                // 10m" (0.9.21 review). Another login has room, and a switch
                // to it by hand ends the pause: `possible`, as with no
                // switcher.
                if graceSince != nil, outlook == .expected {
                    outlook = others.map { !$0.withRoom.isEmpty } == true ? .possible : .none
                }
                let missed = graceSince != nil ? " The account switcher did not switch within \(PaceFormat.human(switchGrace))." : ""
                writeState("paused", trip: current.trip.label, percent: current.trip.percentText, resets: left,
                           note: "manual: \(current.trip.label) resets in \(PaceFormat.human(left)) (> max-wait \(PaceFormat.human(maxWait))) — checkpoint & stop",
                           tripped: current.trip)
                if graceSince == nil, roomDue == nil, let room, !room.holds {
                    // Sooner than this login's reset, but beyond the longest a
                    // wait holds for: the sooner time is the one to tell. Not
                    // when a hold for the switcher ran out here: that line
                    // says what did not come.
                    let next = PaceFormat.clock(at: room.at, now: io.now())
                    if gateOnly {
                        io.out("pace: \(roomText(room)), sooner than this login's reset (\(PaceFormat.clock(left, now: io.now()))), but later than a wait holds for (\(PaceRotation.roomHoldCapText)). Checkpoint and stop; tell the user when room is back (\(next)).\n")
                    } else {
                        io.out("pace: \(tripReason(shown)) and resets in \(PaceFormat.human(left)); \(roomText(room)), in \(PaceFormat.human(Int(room.at.timeIntervalSince(io.now()).rounded()))) — beyond the \(PaceRotation.roomHoldCapText) a wait holds for. Checkpoint and stop; resume after \(next).\n")
                        progress(informedOthers(others, namingRoom: false))
                    }
                    throw PaceExit(code: 20)
                }
                let ended = roomHeld == nil ? ""
                    : roomHoldEnded(due: roomDue, graceRanOut: graceSince != nil, rotating: rotating, others: others,
                                    resetsIn: secs)
                if heldOut {
                    let reached = gateOnly ? "a limit is reached" : tripReason(shown)
                    io.out("pace: \(reached), and nothing says when it resets. No room in \(PaceFormat.human(maxWait)) of waiting (--max-wait). Checkpoint and stop; tell the user.\(ended)\(missed)\n")
                    if !gateOnly { progress(informedOthers(others)) }
                } else if gateOnly {
                    let room = outlook == .possible ? " Another login has room: a switch to it would end the pause." : ""
                    io.out("pace: the limit resets \(PaceFormat.clock(left, now: io.now())), beyond --max-wait. Checkpoint and stop; tell the user when it resets.\(room)\(ended)\(missed)\n")
                } else {
                    io.out("pace: \(tripReason(shown)) and resets in \(PaceFormat.human(left)) — beyond max-wait. Checkpoint and stop; resume after \(PaceFormat.clock(left, now: io.now())).\(ended)\(missed)\n")
                    progress(informedOthers(others))
                }
                throw PaceExit(code: 20)
            }
            outlook = rotating?.expectsSwitch(off: off) == true ? .expected : (room != nil ? .later : .none)
            let note = current.trip.why == "room"
                ? "waiting for room: \(tripReason(current.trip)); resets in ~\(PaceFormat.human(left))"
                : "waiting for \(current.trip.label) reset (~\(PaceFormat.human(left)))"
            writeState("paused", trip: current.trip.label, percent: current.trip.percentText, resets: left,
                       note: note, tripped: current.trip)
            if !announced {
                // A switcher's next room sooner than the reset is named beside it.
                let clock = PaceFormat.clock(left, now: io.now())
                if gateOnly {
                    progress(room.map { "pace: paused — waiting for room: \(roomText($0)), or the reset (\(clock))…\n" }
                             ?? "pace: paused — waiting for room: a switch to a login with room, or the reset (\(clock))…\n")
                } else {
                    progress("pace: \(tripReason(shown)) — "
                             + (room.map { "\(roomText($0)); waiting for the switch, or " } ?? "waiting ")
                             + "~\(PaceFormat.human(left)) for reset (\(clock))…\n")
                }
                announced = true
            }
            if trip == nil, !overruled, !gateOnly,
               let row = rows.first(where: { $0.identity == current.trip.identity && $0.account == current.trip.account }) {
                progress("pace: \(row.label) at \(PaceFormat.percent(row.percentText))% would pass the limit now (\(PaceFormat.awkNumber(PaceRules.limit(row, cap: cap, margin: margin)))%), but it paused at \(PaceFormat.awkNumber(current.trip.limit))% — holding until that window resets or falls below it.\n")
                overruled = true
            }
            io.sleep(TimeInterval(interval))
        }
    }

    /// What a wait's exit-20 line adds when it had held a far-off pause for
    /// the switcher's next room and stops after all: the soonest reset Pacer
    /// knows of besides this login's, and why the hold ended. `due` is the
    /// room the hold found due, and when; a grace that ran out
    /// (`graceRanOut`) says its own why. Past a due room's grace, no switch
    /// came; otherwise the room went from the heartbeat for longer than a
    /// lapse is held through: a switcher not holding is not moving off this
    /// login, and one still holding expects no room before its reset. A
    /// stopped switcher switches nothing, but the user can switch, or start
    /// it again.
    private func roomHoldEnded(due: (at: Date, since: Date)?, graceRanOut: Bool, rotating: PaceRotation?,
                               others: PaceOtherLogins?, resetsIn secs: Int) -> String {
        let now = io.now()
        var text = ""
        if let free = others?.spentUntil, free < secs {
            text += " Another login's limit resets sooner, \(PaceFormat.clock(String(free), now: now))."
        }
        if rotating == nil {
            text += " The account switcher stopped answering, so no switch is coming."
        } else if graceRanOut {
            // "did not switch within …" follows.
        } else if let due, now >= due.since.addingTimeInterval(PaceRotation.roomGrace) {
            text += " The account switcher expected room by \(PaceFormat.clock(at: due.at, now: now)) and did not switch."
        } else if rotating?.holding == false {
            text += " The account switcher is no longer holding for another login's room, so no switch is coming."
        } else {
            text += " The account switcher no longer expects room before this login's reset."
        }
        return text
    }

    /// `wait --until-pause`: a gate every `--interval`, quietly, until it
    /// would say PAUSE, then the gate's own PAUSE: the verdict written for
    /// every `status` reader, its line printed, exit 10.
    ///
    /// The gate is pull-only and sessions gate once per wave, so on a login
    /// several sessions share, the login filled between two gates and each
    /// session found out from the hard limit, mid-turn. `--through-next-pause`
    /// does not help there: it is silent at the pause by design and speaks
    /// when room is back. This is the push at the pause.
    ///
    /// Judged as `gate` judges, by the same settings (flags, else the gate's
    /// verdict's, as any `wait`), on the login the session is on at each look:
    /// a switch onto a login with room keeps it watching that one. Writes
    /// nothing while there is room, so the gate's verdict stands until it
    /// trips. Exits 0 once `--max-wait` passes with no pause (re-arm it; #649),
    /// 2 with no Pacer, after holding through a restart as `wait` does.
    private func watchUntilPause() throws -> Never {
        let started = io.now()
        var everRead = false, fails = 0
        while true {
            refreshScope()
            if !fetchRows() {
                // A blip is Pacer restarting for an update, not an answer.
                if everRead, (fetchReason ?? "off") != "auth" {
                    fails += 1
                    if fails * interval < maxAge {
                        io.sleep(TimeInterval(interval))
                        continue
                    }
                }
                apiOffNote()
                throw PaceExit(code: offExitCode)
            }
            everRead = true
            fails = 0
            try requireSelection(judging: true)
            catchUpWithLogin()
            // While Pacer's data still names the login just left (#531), judge
            // nothing: the old login's pause is not this session's any more,
            // and the new login has not been read yet.
            if loginAhead() == nil,
               let trip = PaceRules.evaluate(bindingRows, cap: cap, margin: margin, horizon: eta) {
                _ = recordPause(trip)
                io.out(pauseLine(trip) + "\n")
                throw PaceExit(code: 10)
            }
            if io.now().timeIntervalSince(started) >= TimeInterval(maxWait) {
                // 0, not 20: a watch that saw no pause ends with room, which is
                // what 0 means everywhere else. 20 is "checkpoint, stop, tell
                // the user", and a session following that stopped on a quiet
                // six hours (feedback, 2026-12-12).
                io.out("pace: room through \(PaceFormat.human(maxWait)) of watching, no pause (--max-wait). Re-arm `pacer wait --until-pause` in the background while the work goes on.\n")
                throw PaceExit(code: 0)
            }
            io.sleep(TimeInterval(interval))
        }
    }

    static func burnKey(_ account: String, _ identity: String) -> String { account + "\t" + identity }

    /// After a switch to `account`, what a `wait` holds when the new login
    /// passes the gate's rules but has too little room to resume onto (#313):
    /// fewer than `--resume-headroom` points below its limit, by default 20
    /// minutes at the higher of its burn and the old login's, at least 5.
    /// Nil to resume. Resuming on the gate's rules alone once sent every
    /// waiting session onto a login at 97%, which they filled in four minutes.
    ///
    /// Only the window that paused the wait is asked: a 5-hour pause needs
    /// 5-hour room. Five points of a weekly window is hours of work, and the
    /// gate's own rules already judge every window. Of several that were full,
    /// it is the one that resets soonest, though the pause is named for the
    /// last: a short window is the one the waiting sessions fill in minutes.
    private func shortOfRoom(on account: String, leaving held: PaceRules.Trip) -> (hold: PaceRules.Anchor, why: String)? {
        guard let row = bindingRows.first(where: { $0.account == account && $0.identity == held.identity })
        else { return nil }
        let limit = PaceRules.limit(row, cap: cap, margin: margin)
        let needed = PaceRules.resumeHeadroom(
            row, fixed: resumeHeadroom,
            oldBurn: seenBurn[Self.burnKey(held.account, row.identity)])
        guard limit - row.percent < Double(needed.points) else { return nil }
        let trip = PaceRules.Trip(
            label: row.label, percentText: row.percentText, resetsIn: row.resetsIn, why: "room",
            hitEta: row.hitEta, limit: limit - Double(needed.points), identity: row.identity,
            account: row.account, safe: PaceRules.safeLimit(row),
            fromSafe: cap.number.map { limit < $0 } ?? true, room: needed.points)
        var why = ""
        if let burn = needed.burn {
            let whose = needed.fromOldLogin ? "the old login's " : ""
            why = " (\(PaceFormat.human(Int(PaceRules.resumeRunway))) at \(whose)\(String(format: "%.0f", burn))%/h)"
        }
        return (anchor(trip), why)
    }

    /// The pause is over: say why, record it, exit 0. An armed wait (#612)
    /// says to arm the next one in the same line.
    private func resume(from anchor: PaceRules.Anchor, switched newAccount: String?,
                        release: PaceRules.Release?) throws -> Never {
        let label = anchor.trip.label
        if let newAccount {
            // Why the headroom came back matters: a reset is the window
            // rolling over, a switch is another login's window entirely.
            writeState("go", note: "account switched — headroom on \(newAccount.prefix(8)) (\(summary()))")
            io.out(gateOnly ? "pace: room is back — switched to a login with room. Resume.\(rearmText)\n"
                   : "pace: account switched (\(anchor.trip.account.prefix(8)) → \(newAccount.prefix(8))) — headroom on the new login (\(summary())). Resume.\(rearmText)\n")
        } else {
            switch release ?? .reset {
            case .reset:
                writeState("go", note: "reset — \(label) rolled over (\(summary()))")
                io.out(gateOnly ? "pace: room is back — the limit reset. Resume.\(rearmText)\n"
                       : "pace: reset — the \(label) window rolled over; headroom restored (\(summary())). Resume.\(rearmText)\n")
            case .drop where anchor.trip.why == "room":
                let now = rows.first { $0.identity == anchor.trip.identity && $0.account == anchor.trip.account }
                let at = now.map { PaceFormat.percent($0.percentText) } ?? "?"
                writeState("go", note: "room on \(anchor.trip.account.prefix(8)) — \(label) at \(at)% (\(summary()))")
                io.out(gateOnly ? "pace: room is back on the new login. Resume.\(rearmText)\n"
                       : "pace: room on the new login — \(label) at \(at)%, at least \(anchor.trip.room) points below its limit (\(summary())). Resume.\(rearmText)\n")
            case .drop:
                let now = rows.first { $0.identity == anchor.trip.identity && $0.account == anchor.trip.account }
                let at = now.map { PaceFormat.percent($0.percentText) } ?? "?"
                writeState("go", note: "\(label) fell to \(at)%, below the \(PaceFormat.awkNumber(anchor.trip.limit))% it paused at (\(summary()))")
                io.out(gateOnly ? "pace: room is back. Resume.\(rearmText)\n"
                       : "pace: usage fell — \(label) at \(at)%, below the \(PaceFormat.awkNumber(anchor.trip.limit))% it paused at (\(summary())). Resume.\(rearmText)\n")
            case .forecast:
                writeState("go", note: "\(label) no longer projected to fill within \(PaceFormat.human(eta)) (\(summary()))")
                io.out(gateOnly ? "pace: room is back. Resume.\(rearmText)\n"
                       : "pace: forecast cleared — \(label) is no longer projected to fill within \(PaceFormat.human(eta)) (\(summary())). Resume.\(rearmText)\n")
            }
        }
        throw PaceExit(code: 0)
    }

    /// `pacer mode [gate|informed|clear]`: print the pacing mode and where it
    /// came from, or set (or clear) it for this Claude Code session. Agents
    /// set it only when the user asks; the run log records each use.
    private func cmdMode(_ words: [String]) throws {
        var choice: String?
        for word in words {
            if word == "-h" || word == "--help" { io.out(Pace.help); throw PaceExit(code: 0) }
            guard choice == nil else { try die("mode takes one word: gate, informed or clear") }
            choice = word
        }
        let file = PaceModeFile.path(home: home, sessionId: env["CLAUDE_CODE_SESSION_ID"])
        if let choice {
            guard let file else {
                try die("`pacer mode \(choice)` sets this Claude Code session's mode, and this is not one (CLAUDE_CODE_SESSION_ID is unset). Set PACER_PACING=gate or informed instead.")
            }
            if choice == "clear" {
                PaceModeFile(path: file).remove()
            } else {
                guard let chosen = PacingMode(name: choice) else {
                    try die("'\(choice)' is not a pacing mode (gate, informed, or clear)")
                }
                guard PaceModeFile(path: file).write(chosen, now: io.now()) else { try die("could not write \(file)") }
            }
        }
        let resolved: PacingMode.Resolution
        do {
            resolved = try PacingMode.resolve(flag: nil, environment: env, sessionFile: file)
        } catch {
            try die("\(error)")
        }
        for warning in resolved.warnings { io.err("pace: \(warning).\n") }
        io.out("pacing: \(resolved.mode.title) (\(resolved.source.text))\n")
        // A session choice under an explicit PACER_PACING does nothing: the
        // user's setting wins, by design.
        if choice != nil, choice != "clear", resolved.source == .environment {
            io.out("PACER_PACING is set, and it outranks a session's `pacer mode`: the choice is saved but has no effect while it is set.\n")
        }
        switch resolved.mode {
        case .gate:
            io.out("Agents get go, pause and resume, and how to wait: no usage numbers. For numbers, `pacer mode informed` (this session) or PACER_PACING=informed (a repo's .claude/settings.json \"env\").\n")
        case .informed:
            io.out("Agents get the numbers too, and the pacer skill's planning.md applies. `pacer mode gate` turns them off for this session.\n")
        }
    }

    /// The limit `gate` would apply to each binding window, one per line
    /// (`5h         97`), for scripts (#263): the safe limit, less `--margin`,
    /// capped by `--cap`. The model note goes to stderr so stdout stays two
    /// columns.
    private func cmdSafecap() throws {
        guard fetchRows() else { apiOffNote(); throw PaceExit(code: offExitCode) }
        try requireSelection(judging: true)
        if !autoNote.isEmpty { io.err("pace: \(autoNote)\n") }
        for row in bindingRows {
            io.out(Self.pad(row.label, 10) + " "
                   + PaceFormat.awkNumber(PaceRules.limit(row, cap: cap, margin: margin)) + "\n")
        }
    }

    /// `pacer feedback "<text>"`: a problem with Pacer, reported through
    /// Pacer (#268) rather than worked around in an agent's memory, where the
    /// workaround outlives the fix. One JSON line in a local inbox, and a
    /// pre-filled GitHub issue link for the user to open if they choose.
    /// By default the text is also sent to Pacer's Sentry project (Eric's
    /// decision, 2026-11-02), so a wrong verdict reaches the person who can fix
    /// it; `--local`, `PACER_FEEDBACK=local` and the Settings toggle keep it
    /// here. Sending can fail and never fails the command: the local copy and
    /// the GitHub link are already the answer.
    private func cmdFeedback(_ allWords: [String]) throws {
        let parsed = PaceFeedbackArguments.parse(allWords)
        let text: String
        var keepLocal = env["PACER_FEEDBACK"] == "local"
        switch parsed {
        case .help:
            io.out(PaceFeedbackArguments.usage)
            throw PaceExit(code: 0)
        case .unknownFlag(let flag):
            io.err("pace: feedback does not take \(flag). Text that starts with a dash goes after --.\n")
            io.err(PaceFeedbackArguments.usage)
            throw PaceExit(code: 1)
        case .report(let reportText, let local):
            text = reportText
            keepLocal = keepLocal || local
        }
        guard !text.isEmpty else {
            try die("feedback needs the text: pacer feedback \"what you ran, what it printed\"")
        }
        let now = io.now()
        let state = PaceStateFile(path: statePath)
        var entry: [String: Any] = [
            "ts": PaceFormat.utcStamp(now), "text": text, "version": Pace.version,
            "cwd": FileManager.default.currentDirectoryPath, "stateFile": statePath,
        ]
        if let id = env["CLAUDE_CODE_SESSION_ID"], !id.isEmpty { entry["sessionId"] = id }
        var verdict: [String: Any]?
        if let data = FileManager.default.contents(atPath: statePath) {
            verdict = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any]
            entry["lastVerdict"] = verdict ?? String(decoding: data, as: UTF8.self)
        }
        let inbox = "\(env["HOME"] ?? NSHomeDirectory())/.claude/pace/feedback.jsonl"
        guard let json = SafeJSON.data(entry, options: [.sortedKeys, .withoutEscapingSlashes]),
              Self.append(Data(json + [UInt8(ascii: "\n")]), to: inbox) else {
            try die("could not write \(inbox)")
        }
        // The issue body is public once filed, so it carries what the report
        // needs and nothing about the machine: no paths, no session id.
        var body = text + "\n\n---\npacer \(Pace.version)"
        if verdict != nil || state.exists {
            let status = state.quoted("status") ?? "?"
            let note = state.quoted("note") ?? ""
            body += "\nLast verdict: \(status)\(note.isEmpty ? "" : " — \(note)")"
            let cap = (state.bare("cap") ?? "?").replacingOccurrences(of: "\"", with: "")
            body += " (model \(state.quoted("model").map { $0.isEmpty ? "every" : $0 } ?? "?"), cap \(cap), margin \(state.bare("margin") ?? "0"))"
        }
        body += "\nReported with `pacer feedback`."
        let title = "pacer feedback: " + (text.count > 60 ? String(text.prefix(59)) + "…" : text)
        let url = Pace.issuesURL + "?title=" + Self.queryEncoded(title)
            + "&body=" + Self.queryEncoded(String(body.prefix(4_000)))
        let sent = !keepLocal && sendFeedback(text, verdict: state.quoted("status"))
        if sent {
            io.out("pace: feedback saved to \(inbox) and sent to Pacer's issue tracker. Add --local to keep it on this machine.\n")
        } else {
            let attempted = !keepLocal && io.telemetry.enabled() && !(io.telemetry.dsn?.isEmpty ?? true)
            let why = attempted ? "it could not be sent, so nothing left this machine" : "nothing was sent anywhere"
            io.out("pace: feedback saved to \(inbox) — \(why).\n")
            io.out("To file it as an issue, open:\n\(url)\n")
        }
    }

    /// One POST of the scrubbed text. Only enumerable context goes along (the
    /// last verdict's kind); no paths, accounts, session ids or the state file.
    private func sendFeedback(_ text: String, verdict: String?) -> Bool {
        let t = io.telemetry
        guard t.enabled(), let raw = t.dsn, !raw.isEmpty, let dsn = SentryEnvelope.DSN(raw) else { return false }
        // Same daily feedback budget as the app's sheet (this path bypasses the
        // SDK's hooks). Over it, the caller prints the GitHub issue link.
        #if DEBUG
        TelemetryBudget.shared.useLimits(.debug)
        #endif
        guard TelemetryBudget.shared.take(.feedback) else { return false }
        defer { TelemetryBudget.shared.flush() }
        var tags: [String: String] = [:]
        if let verdict, ["go", "paused", "unknown"].contains(verdict) { tags["last_verdict"] = verdict }
        guard let envelope = SentryEnvelope.feedback(
            message: text, release: t.release, environment: t.environment, tags: tags,
            installId: t.installId, home: env["HOME"] ?? NSHomeDirectory(), now: io.now())
        else { return false }
        return t.send(SentryEnvelope.request(envelope, dsn: dsn, timeout: 3))
    }

    /// One `write(2)` on an `O_APPEND` descriptor, so two sessions reporting
    /// at once add two whole lines rather than interleaving.
    static func append(_ data: Data, to path: String) -> Bool {
        try? FileManager.default.createDirectory(
            atPath: (path as NSString).deletingLastPathComponent, withIntermediateDirectories: true)
        let fd = open(path, O_WRONLY | O_CREAT | O_APPEND | O_CLOEXEC, 0o644)
        guard fd >= 0 else { return false }
        defer { close(fd) }
        return data.withUnsafeBytes { write(fd, $0.baseAddress, $0.count) } == data.count
    }

    /// Percent-encoded for a query value: only RFC 3986's unreserved
    /// characters left as they are, so `+`, `&` and `#` in the text survive.
    static func queryEncoded(_ text: String) -> String {
        var unreserved = CharacterSet.alphanumerics.intersection(CharacterSet(charactersIn: Unicode.Scalar(0)...Unicode.Scalar(127)))
        unreserved.insert(charactersIn: "-._~")
        return text.addingPercentEncoding(withAllowedCharacters: unreserved) ?? ""
    }

    /// How many accounts, on what plan, with how many sessions drawing on
    /// each, and where each window stands. One read of `/metrics`.
    private func cmdAccounts() throws {
        // A 5xx is tried again as `fetchRows` does, then it is no answer.
        var response: PaceResponse?
        for attempt in 1...max(1, retries) {
            response = get(api)
            guard let status = response?.status, status >= 500 else { break }
            response = nil
            if attempt < retries { io.sleep(TimeInterval(attempt)) }
        }
        fetchReason = "off"
        guard let response, !response.body.isEmpty else {
            apiOffNote()
            throw PaceExit(code: offExitCode)
        }
        var order: [String] = []
        var plan: [String: String] = [:], active: [String: String] = [:]
        var live: [String: String] = [:], windows: [String: [String]] = [:]
        func note(_ a: String) { if !order.contains(a) { order.append(a) } }
        let points = PaceMetricsText.parse(response.body)
        for p in points {
            let a = p.label("account")
            switch p.name {
            case "pacer_account_info":
                note(a)
                plan[a] = p.label("plan")
                active[a] = p.label("active")
            case "pacer_account_active_sessions":
                live[a] = p.raw
            case "pacer_rate_limit_used_ratio":
                note(a)
                let w = p.label("window")
                let label: String
                if w == "five_hour" { label = "5h" }
                else if w == "seven_day" { label = "7d" }
                else {
                    let parts = w.split(separator: "|", omittingEmptySubsequences: false)
                    label = parts.count >= 2 && !parts[1].isEmpty ? String(parts[1]) : String(parts.first ?? "")
                }
                windows[a, default: []].append("\(label) \(Int(p.value * 100 + 0.5))%")
            default:
                break
            }
        }
        guard !order.isEmpty else {
            io.out("pace: Pacer reports no accounts yet.\n")
            return
        }
        // Each login judged the way `report` judges other logins: whether a
        // switch onto it would have room for the work on the active one, and
        // whether a running switcher would pick it.
        let all = Self.rows(from: points, want: "all")
        let activeId = order.first { active[$0] == "true" } ?? ""
        var leaving: [String: Double] = [:]
        for row in all where row.account == activeId {
            if let burn = PaceRules.burnRate(row) { leaving[row.identity] = max(leaving[row.identity] ?? 0, burn) }
        }
        let judged = order.count > 1 ? PaceOtherLogins(rows: all, leaving: leaving, resumeHeadroom: resumeHeadroom) : nil
        let targets = rotation()?.targets ?? []
        if gateOnly { io.out(Self.gateOnlyHeader) }
        var text = "\(order.count) account\(order.count == 1 ? "" : "s")\n"
        for a in order {
            let planText = (plan[a] ?? "").isEmpty ? "plan unknown" : plan[a]!
            text += "\n  " + Self.pad(String(a.prefix(8)), 10) + " " + planText
                + (active[a] == "true" ? " · active login" : "") + "\n"
            let count = live[a] ?? "0"
            text += "    \(count) session\(PaceFormat.number(count) == 1 && live[a] != nil ? "" : "s") drawing on it now\n"
            if let w = windows[a], !w.isEmpty { text += "    " + w.joined(separator: "  ") + "\n" }
            if let login = judged?.logins.first(where: { $0.account == a }) {
                var state: String
                if login.hasRoom {
                    state = "room"
                } else if login.isNear {
                    state = "near its limit"
                } else {
                    state = "spent" + (login.freeIn.map { " until " + PaceFormat.until($0, now: io.now()) } ?? "")
                }
                if a != activeId, targets.contains(where: { PaceRotation.same(a, $0) }) { state += " · rotation target" }
                text += "    \(state)\n"
            }
        }
        text += "\nA window is account-wide: every session on a login draws on it. With several logins, no one login's % is the machine's capacity.\n"
        io.out(text)
    }

    /// Where the other sessions are. The branch is read here, at the moment
    /// of asking: it changes without producing a turn for Pacer to notice.
    ///
    /// Decoded as JSON rather than line by line. `pace.sh`'s awk also treated
    /// the response's closing brace as the end of a session, so it printed
    /// the last session twice.
    private func cmdSessions() throws {
        guard let response = get(apiBase + "/v1/sessions", query: scope),
              response.body.contains("\"sessions\"") else {
            apiOffNote()
            throw PaceExit(code: offExitCode)
        }
        let object = (try? JSONSerialization.jsonObject(with: Data(response.body.utf8))) as? [String: Any]
        let sessions = object?["sessions"] as? [[String: Any]] ?? []
        var printed = false
        for s in sessions {
            func str(_ key: String) -> String { s[key] as? String ?? "" }
            let project = str("project"), path = str("projectPath")
            guard !project.isEmpty || !path.isEmpty else { continue }
            let current = str("currentAccountId")
            let acct = String((current.isEmpty ? str("accountId") : current).prefix(8))
            let modelName = str("model").isEmpty ? "?" : str("model")
            var branch = ""
            var isDir: ObjCBool = false
            if !path.isEmpty, FileManager.default.fileExists(atPath: path, isDirectory: &isDir), isDir.boolValue,
               let b = io.gitBranch(path), !b.isEmpty {
                branch = " (\(b))"
            }
            var whereText = project + branch
            // Truncated rather than shoving every later column out of line;
            // the full path is on the same row.
            if whereText.count > 34 { whereText = String(whereText.prefix(33)) + "…" }
            let repo = str("repository")
            // Billing another login than the one it is listed under, maybe (#357).
            let others = (s["mayStillBillAccountIds"] as? [String] ?? []).map { String($0.prefix(8)) }
            let doubt = others.isEmpty ? "" : "  (may still bill \(others.joined(separator: ", ")))"
            io.out(Self.pad(str("activity"), 7) + " " + Self.pad(acct, 9) + " " + Self.pad(whereText, 34) + " "
                   + Self.pad(modelName, 18) + " " + path + (repo.isEmpty ? "" : "  ← \(repo)") + doubt + "\n")
            printed = true
        }
        if !printed { io.out("No sessions in the last hour.\n") }
    }

    /// `printf '%-Ns'` / `'%Ns'`.
    static func pad(_ s: String, _ width: Int, right: Bool = false) -> String {
        let fill = String(repeating: " ", count: max(0, width - s.count))
        return right ? fill + s : s + fill
    }
}
