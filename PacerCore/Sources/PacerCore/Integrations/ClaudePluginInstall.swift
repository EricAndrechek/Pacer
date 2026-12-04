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
        for dir in (environment["PATH"] ?? "").split(separator: ":") where !dir.isEmpty {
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

    /// The real runner: `Process`, stdout and stderr read in full, killed
    /// after `timeout`.
    public static let processRunner: Runner = { executable, arguments, environment in
        let process = Process()
        process.executableURL = executable
        process.arguments = arguments
        process.environment = environment
        process.standardInput = FileHandle.nullDevice
        let out = Pipe(), err = Pipe()
        process.standardOutput = out
        process.standardError = err
        let done = DispatchSemaphore(value: 0)
        process.terminationHandler = { _ in done.signal() }
        do { try process.run() } catch { return nil }
        // Drain both pipes while it runs, or a chatty child blocks on a full one.
        let reads = DispatchGroup()
        let buffers = Buffers()
        DispatchQueue.global(qos: .utility).async(group: reads) {
            buffers.setOut(out.fileHandleForReading.readDataToEndOfFile())
        }
        DispatchQueue.global(qos: .utility).async(group: reads) {
            buffers.setErr(err.fileHandleForReading.readDataToEndOfFile())
        }
        var timedOut = false
        if done.wait(timeout: .now() + timeout) == .timedOut {
            timedOut = true
            process.terminate()
            done.wait()
        }
        reads.wait()
        return CommandResult(status: process.terminationStatus,
                             stdout: String(decoding: buffers.out, as: UTF8.self),
                             stderr: String(decoding: buffers.err, as: UTF8.self),
                             timedOut: timedOut)
    }

    private final class Buffers: @unchecked Sendable {
        private let lock = NSLock()
        private var o = Data(), e = Data()
        func setOut(_ d: Data) { lock.withLock { o = d } }
        func setErr(_ d: Data) { lock.withLock { e = d } }
        var out: Data { lock.withLock { o } }
        var err: Data { lock.withLock { e } }
    }
}
