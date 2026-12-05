import Foundation

/// Running Claude Code's own installer for Pacer's plugin, on the user's say-so
/// (#132). Settings' Install button and `pacer plugin install` both come here.
///
/// Installing writes `extraKnownMarketplaces` and `enabledPlugins` into
/// `~/.claude/settings.json` (plugins/loading.md), which is the user's file:
/// AGENTS.md allows that only with an explicit confirmation per write. So
/// nothing here runs without one. `run` takes the user's answer, and a "no"
/// returns before anything is launched. Pacer never edits the file itself:
/// `claude plugin install` does the writing (plugins/install.md: "Run
/// `claude plugin install` in your shell to install a plugin without starting
/// a Claude Code session, for example from a setup script").
public enum ClaudePluginInstall {

    /// What the confirmation tells the user before they answer. One list, so
    /// the app's dialog and the command line say the same.
    public static let changes: [String] = [
        "adds the Pacer marketplace (\(ClaudePlugin.marketplaceRepo)) to Claude Code's user settings (~/.claude/settings.json)",
        "installs the \(ClaudePlugin.pluginName) plugin there and turns it on, for every project",
        "downloads it from GitHub into ~/.claude/plugins",
    ]

    /// `claude` and its arguments: the one-step install (plugins/cli-reference.md,
    /// `--marketplace`, Claude Code 2.1.292 or later), with `--json` for one
    /// result line to read.
    public static let arguments = [
        "plugin", "install", ClaudePlugin.pluginName, "--marketplace", ClaudePlugin.marketplaceRepo, "--json",
    ]

    /// Long enough for a first clone of the marketplace (Claude Code's own git
    /// timeout is 120 s, host-marketplace.md).
    public static let timeout: TimeInterval = 180

    /// The install, ready to confirm: which `claude` will run it.
    public struct Plan: Equatable, Sendable, Identifiable {
        public let claude: URL
        public var id: String { claude.path }
        public init(claude: URL) { self.claude = claude }

        /// What it runs, as the user would type it.
        public var commandLine: String {
            ([claude.path] + ClaudePluginInstall.arguments.filter { $0 != "--json" }).joined(separator: " ")
        }
    }

    public enum Failure: Error, Equatable, Sendable {
        /// No `claude` on this Mac that Pacer can find.
        case claudeNotFound
        /// A Claude Code from before the one-step install.
        case tooOld
        /// Claude Code ran and said no: its own message.
        case failed(String)
        /// `claude` could not be started.
        case couldNotRun
        case timedOut

        /// Terse, and says what to do.
        public var message: String {
            switch self {
            case .claudeNotFound:
                return "Claude Code's `claude` command was not found. Run the command in Terminal instead."
            case .tooOld:
                return "This Claude Code is too old to install it in one step. Update it (`claude update`), then try again."
            case .failed(let why):
                return "Claude Code did not install it: \(why)"
            case .couldNotRun:
                return "Could not start `claude`. Run the command in Terminal instead."
            case .timedOut:
                return "Claude Code did not finish within \(Int(ClaudePluginInstall.timeout / 60)) minutes. Run the command in Terminal to see why."
            }
        }
    }

    public enum Outcome: Equatable, Sendable {
        /// The user said no: nothing ran.
        case declined
        /// Claude Code said it installed it.
        case installed
        case failed(Failure)
    }

    // MARK: - Finding `claude`

    /// Where Claude Code's installers put `claude`, after `$PACER_CLAUDE` and
    /// the PATH: a GUI app's PATH is the system's, without any of these. The
    /// same idea as the plugin's `pacer` script, which looks for the app in
    /// the places it is installed.
    public static func knownLocations(home: URL) -> [String] {
        [
            home.appendingPathComponent(".local/bin/claude").path,       // the native installer
            home.appendingPathComponent(".claude/local/claude").path,    // a "local" install
            "/opt/homebrew/bin/claude",                                  // Homebrew, Apple silicon
            "/usr/local/bin/claude",                                     // Homebrew on Intel, npm -g
            home.appendingPathComponent(".npm-global/bin/claude").path,
            home.appendingPathComponent(".bun/bin/claude").path,
            home.appendingPathComponent(".volta/bin/claude").path,
        ]
    }

    /// The `claude` to run: `$PACER_CLAUDE` when set, else the first on the
    /// PATH, else the first known location. Nil when there is none.
    public static func locateClaude(environment: [String: String], home: URL,
                                    isExecutable: (String) -> Bool = {
                                        FileManager.default.isExecutableFile(atPath: $0)
                                    }) -> URL? {
        var candidates: [String] = []
        if let explicit = environment["PACER_CLAUDE"], !explicit.isEmpty { candidates.append(explicit) }
        // Absolute entries only: "." or "bin" would run whatever `claude` sits
        // in the folder Pacer happens to be in.
        for dir in (environment["PATH"] ?? "").split(separator: ":") where dir.hasPrefix("/") {
            candidates.append(String(dir) + "/claude")
        }
        candidates += knownLocations(home: home)
        return candidates.first(where: isExecutable).map { URL(fileURLWithPath: $0) }
    }

    /// The plan, or why there is none.
    public static func plan(environment: [String: String], home: URL,
                            isExecutable: (String) -> Bool = {
                                FileManager.default.isExecutableFile(atPath: $0)
                            }) -> Result<Plan, Failure> {
        guard let claude = locateClaude(environment: environment, home: home, isExecutable: isExecutable)
        else { return .failure(.claudeNotFound) }
        return .success(Plan(claude: claude))
    }

    /// The environment `claude` runs in: the caller's, with `claude`'s own
    /// folder and the usual tool folders on the PATH. An npm-installed
    /// `claude` is a Node script that needs `node` beside it, and the clone
    /// needs `git`; an app's PATH has neither folder.
    public static func childEnvironment(base: [String: String], claude: URL) -> [String: String] {
        var env = base
        var path = (base["PATH"] ?? "").split(separator: ":").map(String.init).filter { !$0.isEmpty }
        for dir in [claude.deletingLastPathComponent().path, "/opt/homebrew/bin", "/usr/local/bin",
                    "/usr/bin", "/bin", "/usr/sbin", "/sbin"] where !path.contains(dir) {
            path.append(dir)
        }
        env["PATH"] = path.joined(separator: ":")
        return env
    }

    // MARK: - Running it

    /// What a run of `claude` came back with.
    public struct CommandResult: Equatable, Sendable {
        public let status: Int32
        public let stdout: String
        public let stderr: String
        public let timedOut: Bool

        public init(status: Int32, stdout: String, stderr: String, timedOut: Bool = false) {
            self.status = status
            self.stdout = stdout
            self.stderr = stderr
            self.timedOut = timedOut
        }
    }

    /// Runs an executable with arguments and an environment. Nil when it
    /// could not be started. Injected, so tests never run `claude`.
    public typealias Runner = @Sendable (URL, [String], [String: String]) -> CommandResult?

    /// The install, if and only if the user said yes. Blocks for as long as
    /// Claude Code takes (seconds, a clone): call it off the main thread.
    public static func run(_ plan: Plan, confirmed: Bool,
                           environment: [String: String],
                           runner: Runner = processRunner) -> Outcome {
        guard confirmed else { return .declined }
        guard let result = runner(plan.claude, arguments, childEnvironment(base: environment, claude: plan.claude))
        else { return .failed(.couldNotRun) }
        if let failure = failure(in: result) { return .failed(failure) }
        return .installed
    }

    /// Claude Code's answer, read: its `--json` line (`{"outcome":"ok"|"failed",
    /// "message":…}`) when there is one, else the exit status and stderr.
    static func failure(in result: CommandResult) -> Failure? {
        if result.timedOut { return .timedOut }
        let all = result.stdout + "\n" + result.stderr
        // Commander's wording for a flag it does not know: an older Claude
        // Code, before `--marketplace` (2.1.292) or `--json` (2.1.268).
        if all.contains("unknown option '--marketplace'") || all.contains("unknown option '--json'") {
            return .tooOld
        }
        let json = result.stdout.split(separator: "\n").reversed().lazy.compactMap { line -> [String: Any]? in
            guard line.hasPrefix("{"), let data = line.data(using: .utf8) else { return nil }
            return (try? JSONSerialization.jsonObject(with: data)) as? [String: Any]
        }.first
        if let json {
            if json["outcome"] as? String == "ok", result.status == 0 { return nil }
            if let message = json["message"] as? String, !message.isEmpty { return .failed(oneLine(message)) }
        }
        if result.status == 0, json == nil { return nil }
        let said = result.stderr.split(separator: "\n").last.map(String.init)
            ?? result.stdout.split(separator: "\n").last.map(String.init)
            ?? "exit status \(result.status)"
        return .failed(oneLine(said))
    }

    /// First line, without Claude Code's ✘ mark, capped: it goes in a caption.
    static func oneLine(_ text: String) -> String {
        var line = text.split(separator: "\n").first.map(String.init) ?? text
        line = line.replacingOccurrences(of: "✘", with: "").trimmingCharacters(in: .whitespaces)
        return line.count > 200 ? String(line.prefix(199)) + "…" : line
    }

    /// After SIGTERM, how long a child gets before the whole group is killed.
    public static let killGrace: TimeInterval = 5

    /// The real runner: the child in its own process group (so `git` and
    /// anything else it started die with it), stdout and stderr read in full,
    /// SIGTERM to the group after `timeout`, SIGKILL after a further
    /// `killGrace`. Reads are polled, never waited on to EOF: a grandchild
    /// that outlives the child and holds a pipe cannot keep this from returning.
    public static let processRunner: Runner = { executable, arguments, environment in
        runProcess(executable, arguments, environment, timeout: timeout, grace: killGrace)
    }

    static func runProcess(_ executable: URL, _ arguments: [String], _ environment: [String: String],
                           timeout: TimeInterval, grace: TimeInterval) -> CommandResult? {
        var outPipe: [Int32] = [0, 0], errPipe: [Int32] = [0, 0]
        guard pipe(&outPipe) == 0 else { return nil }
        guard pipe(&errPipe) == 0 else { close(outPipe[0]); close(outPipe[1]); return nil }
        var actions: posix_spawn_file_actions_t? = nil
        posix_spawn_file_actions_init(&actions)
        var attr: posix_spawnattr_t? = nil
        posix_spawnattr_init(&attr)
        defer { posix_spawn_file_actions_destroy(&actions); posix_spawnattr_destroy(&attr) }
        posix_spawn_file_actions_addopen(&actions, 0, "/dev/null", O_RDONLY, 0)
        posix_spawn_file_actions_adddup2(&actions, outPipe[1], 1)
        posix_spawn_file_actions_adddup2(&actions, errPipe[1], 2)
        for fd in outPipe + errPipe { posix_spawn_file_actions_addclose(&actions, fd) }
        posix_spawnattr_setflags(&attr, Int16(POSIX_SPAWN_SETPGROUP))
        posix_spawnattr_setpgroup(&attr, 0)

        let argv = ([executable.path] + arguments).map { strdup($0) } + [nil]
        let envp = environment.map { strdup("\($0.key)=\($0.value)") } + [nil]
        defer { argv.forEach { free($0) }; envp.forEach { free($0) } }
        var pid: pid_t = 0
        let spawned = posix_spawn(&pid, executable.path, &actions, &attr, argv, envp)
        close(outPipe[1]); close(errPipe[1])
        defer { close(outPipe[0]); close(errPipe[0]) }
        guard spawned == 0 else { return nil }
        for fd in [outPipe[0], errPipe[0]] { _ = fcntl(fd, F_SETFL, fcntl(fd, F_GETFL) | O_NONBLOCK) }

        var out = Data(), err = Data()
        func drain(_ fd: Int32, into data: inout Data) {
            var buffer = [UInt8](repeating: 0, count: 65536)
            while true {
                let n = read(fd, &buffer, buffer.count)
                if n > 0 { data.append(buffer, count: n) } else { return }
            }
        }
        var status: Int32 = 0
        var exited = false
        var timedOut = false
        var termSentAt: Date?
        let deadline = Date().addingTimeInterval(timeout)
        while !exited {
            var fds = [pollfd(fd: outPipe[0], events: Int16(POLLIN), revents: 0),
                       pollfd(fd: errPipe[0], events: Int16(POLLIN), revents: 0)]
            _ = poll(&fds, 2, 50)
            drain(outPipe[0], into: &out)
            drain(errPipe[0], into: &err)
            if waitpid(pid, &status, WNOHANG) == pid { exited = true; break }
            let now = Date()
            if termSentAt == nil, now >= deadline {
                timedOut = true
                termSentAt = now
                kill(-pid, SIGTERM)
            } else if let sent = termSentAt, now.timeIntervalSince(sent) >= grace {
                kill(-pid, SIGKILL)
                termSentAt = now  // keep killing each round until it is reaped
            }
        }
        // Whatever a surviving group member still holds is not waited for.
        if timedOut { kill(-pid, SIGKILL) }
        drain(outPipe[0], into: &out)
        drain(errPipe[0], into: &err)
        let code: Int32 = (status & 0x7f) == 0 ? (status >> 8) & 0xff : 128 + (status & 0x7f)
        return CommandResult(status: code,
                             stdout: String(decoding: out, as: UTF8.self),
                             stderr: String(decoding: err, as: UTF8.self),
                             timedOut: timedOut)
    }
}
