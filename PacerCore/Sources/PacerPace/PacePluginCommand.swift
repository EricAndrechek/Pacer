import Foundation
import PacerCore

/// What `pacer plugin` needs from the world beyond stdout and stderr: whether
/// someone is at a terminal to answer, their answer, and a way to run
/// `claude`. Off by default, so a test (or any caller that builds its own
/// `PaceIO`) never runs Claude Code.
public struct PacePluginIO: Sendable {
    public var isInteractive: @Sendable () -> Bool
    public var readLine: @Sendable () -> String?
    public var run: ClaudePluginInstall.Runner

    public init(isInteractive: @escaping @Sendable () -> Bool,
                readLine: @escaping @Sendable () -> String?,
                run: @escaping ClaudePluginInstall.Runner) {
        self.isInteractive = isInteractive
        self.readLine = readLine
        self.run = run
    }

    /// Nobody to ask, and nothing runs.
    public static let off = PacePluginIO(isInteractive: { false }, readLine: { nil }, run: { _, _, _ in nil })

    /// A terminal when stdin is one; Claude Code's installer for real.
    public static let live = PacePluginIO(
        isInteractive: { isatty(STDIN_FILENO) == 1 },
        readLine: { Swift.readLine() },
        run: ClaudePluginInstall.processRunner)
}

/// `pacer plugin status` and `pacer plugin install` (#132): how Claude Code
/// gets the `pacer` skill, and installing Pacer's plugin with Claude Code's
/// own installer.
///
/// `install` changes Claude Code's settings, so it says exactly what it will
/// do and asks first: y/N at a terminal, `--yes` anywhere else. Without an
/// answer it runs nothing (`ClaudePluginInstall.run`).
struct PacePluginCommand {
    let env: [String: String]
    let home: String
    let io: PaceIO

    static let usage = """
    usage: pacer plugin status
           pacer plugin install [--yes]

    """

    func run(_ words: [String]) throws {
        if words.contains("-h") || words.contains("--help") { io.out(Self.usage); return }
        var rest = words[...]
        switch rest.popFirst() {
        case "status":
            guard rest.isEmpty else { try die("`plugin status` takes no arguments") }
            status()
        case "install":
            var yes = false
            for word in rest {
                guard word == "--yes" || word == "-y" else { try die("`plugin install` takes only --yes") }
                yes = true
            }
            try install(yes: yes)
        case nil:
            io.out(Self.usage)
        case let other?:
            try die("unknown plugin command '\(other)' (status|install)")
        }
    }

    private var homeURL: URL { URL(fileURLWithPath: home, isDirectory: true) }
    private var plugin: ClaudePlugin { ClaudePlugin.forEnvironment(env, home: homeURL) }
    private var copyDirectory: URL { SkillDelivery.copyDirectory(home: homeURL) }

    // MARK: status

    private func status() {
        let state = plugin.state()
        let copy = ClaudeSkillInstaller.installedCopy(at: copyDirectory)
        let copied: Bool
        if case .pacers = copy { copied = true } else { copied = false }
        let delivery = SkillDelivery.of(copied: copied, plugin: state.isDelivering)
        io.out("skill: \(delivery.rawValue)\n")
        io.out("plugin: \(Self.describe(state))\n")
        io.out("copy: \(describe(copy))\n")
        if delivery == .both {
            io.out("Claude Code loads the skill twice. Remove the copy in Pacer's Settings → Integrations once nothing points at it.\n")
        }
    }

    static func describe(_ state: ClaudePlugin.State) -> String {
        switch state {
        case .notInstalled:
            return "not installed (pacer plugin install)"
        case .installed(let version, let enabled):
            let name = ClaudePlugin.pluginId + (version.map { " \($0)" } ?? "")
            switch enabled {
            case true?: return "\(name), on"
            case false?: return "\(name), off (claude plugin enable \(ClaudePlugin.pluginId))"
            case nil: return "\(name), on or off unknown: Claude Code's settings.json could not be read"
            }
        }
    }

    private func describe(_ copy: ClaudeSkillInstaller.InstalledCopy) -> String {
        let path = copyDirectory.path.replacingOccurrences(of: home, with: "~")
        switch copy {
        case .none: return "none"
        case .pacers(let version, false): return "\(path), Pacer's (\(version))"
        case .pacers(let version, true): return "\(path), Pacer's (\(version)), edited"
        case .foreign: return "\(path), not Pacer's"
        }
    }

    // MARK: install

    private func install(yes: Bool) throws {
        let before = plugin.state()
        if before.isInstalled {
            io.out("The Pacer plugin is already installed: \(Self.describe(before)).\n")
            io.out("To update it: \(ClaudePlugin.updateCommand)\n")
            return
        }
        let plan: ClaudePluginInstall.Plan
        switch ClaudePluginInstall.plan(environment: env, home: homeURL) {
        case .success(let found): plan = found
        case .failure(let why):
            try die("\(why.message) (\(ClaudePlugin.installCommand))")
        }
        io.out("This runs Claude Code's own installer:\n  \(plan.commandLine)\nwhich:\n")
        for change in ClaudePluginInstall.changes { io.out("  - \(change)\n") }

        let confirmed: Bool
        if yes {
            confirmed = true
        } else if io.plugin.isInteractive() {
            io.out("Install? [y/N] ")
            let answer = (io.plugin.readLine() ?? "").trimmingCharacters(in: .whitespaces).lowercased()
            confirmed = answer == "y" || answer == "yes"
        } else {
            try die("this changes Claude Code's settings, so it asks first: run it in a terminal, or pass --yes")
        }

        switch ClaudePluginInstall.run(plan, confirmed: confirmed, environment: env, runner: io.plugin.run) {
        case .declined:
            io.out("Nothing changed.\n")
            throw PaceExit(code: 1)
        case .failed(let why):
            try die(why.message)
        case .installed:
            let after = plugin.state()
            io.out("Installed: \(after.isInstalled ? Self.describe(after) : ClaudePlugin.pluginId). "
                   + "New Claude Code sessions load it; /reload-plugins loads it in a running one.\n")
            if case .pacers = ClaudeSkillInstaller.installedCopy(at: copyDirectory) {
                io.out("Pacer's copy in ~/.claude/skills/pacer is still there, so Claude Code loads the skill twice: remove it in Pacer's Settings → Integrations once nothing points at it.\n")
            }
        }
    }

    private func die(_ message: String) throws -> Never {
        io.err("pace: \(message)\n")
        throw PaceExit(code: 1)
    }
}
