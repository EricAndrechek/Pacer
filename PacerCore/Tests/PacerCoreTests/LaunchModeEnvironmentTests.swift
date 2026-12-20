import Foundation
import Testing
@testable import PacerCore

// The Pacer a diagnostic run starts (`DiagnosticLaunchHandoff.launchNew`) is the user's own: it must not carry any variable
// that puts a Pacer in a launch mode, or it starts as another render (#570).
// `bin/check-launch-environment.sh` shows which launch call honours the
// cleaned environment; these pin what the cleaning removes and keeps.

@Suite("Launch mode environment")
struct LaunchModeEnvironmentTests {

    /// The repository root, from this file (PacerCore/Tests/PacerCoreTests/).
    static let repo = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent().deletingLastPathComponent()
        .deletingLastPathComponent().deletingLastPathComponent()

    @Test("every mode's variable is removed, so the started Pacer is a normal launch")
    func everyModeRemoved() {
        var environment = ["HOME": "/Users/x"]
        for mode in LaunchMode.allCases { environment[mode.environmentKey] = "1" }
        environment["PACER_RENDER_LIVE"] = "all"
        #expect(LaunchMode.active(in: environment) == Set(LaunchMode.allCases))

        let cleaned = LaunchMode.environmentForRealLaunch(from: environment)
        #expect(LaunchMode.active(in: cleaned).isEmpty)
        for mode in LaunchMode.allCases {
            #expect(cleaned[mode.environmentKey] == nil, "\(mode) kept \(mode.environmentKey)")
            #expect(mode.environmentKey.hasPrefix(LaunchMode.environmentNamespace))
        }
    }

    @Test("what a render and the screenshot run carry is removed")
    func renderEnvironmentRemoved() {
        let render: [String: String] = [
            "PACER_SCREENSHOT_MODE": "1", "PACER_RENDER_LIVE": "auto", "PACER_SCREENSHOT_DIR": "/tmp/r",
            "PACER_RENDER_PAGES": "", "PACER_SOCKET": "/tmp/r/pacer.sock",
            "PACER_RENDER_UPDATE_STATE": "ready", "PACER_ISOLATED_DEFAULTS": "1",
            "DYLD_INSERT_LIBRARIES": "/x/libfixedclock.dylib", "PACER_FIXED_NOW": "1764000000", "TZ": "UTC",
            "CLAUDE_CONFIG_DIR": "/tmp/frozen",
        ]
        #expect(LaunchMode.environmentForRealLaunch(from: render).isEmpty)
    }

    @Test("everything else is kept")
    func unrelatedKept() {
        let unrelated: [String: String] = [
            "HOME": "/Users/x", "PATH": "/usr/bin:/bin", "USER": "x", "TMPDIR": "/var/folders/x/",
            "LANG": "en_CA.UTF-8", "SSH_AUTH_SOCK": "/tmp/agent", "__CF_USER_TEXT_ENCODING": "0x1F5:0x0:0x52",
            "CI": "true", "XDG_CONFIG_HOME": "/Users/x/.config", "TZDIR": "/usr/share/zoneinfo",
            "CLAUDE_CODE_SESSION_ID": "abc", "PACE_STATE": "/tmp/pace", "MY_PACER_NOTE": "1",
        ]
        var environment = unrelated
        environment["PACER_SCREENSHOT_MODE"] = "1"
        environment["PACER_RENDER_LIVE"] = "all"
        #expect(LaunchMode.environmentForRealLaunch(from: environment) == unrelated)
    }

    /// Every `PACER_…` name in the app's and PacerCore's sources: a new mode,
    /// or a new setting of one, is removed without a list to update.
    @Test("every Pacer variable the sources read is removed")
    func everySourceVariableRemoved() throws {
        let names = try Self.pacerNames(under: ["App", "PacerCore/Sources", "Widgets"])
        #expect(names.contains("PACER_RENDER_LIVE"))
        #expect(names.contains("PACER_TOOLTIP_SELFTEST_DIR"))
        for name in names {
            #expect(LaunchMode.isLaunchModeVariable(name), "\(name) would reach the user's Pacer")
        }
    }

    /// The variables each script sets on the command that starts a run
    /// (`VAR=value \` lines, and `VAR=value …/MacOS/Pacer`), not the
    /// script's own (`APP=…`, `X=…; \`), and those that `bin/fixed-clock.sh`
    /// prints for it (`"VAR=$value"`).
    @Test("every variable a script sets before starting a run is removed")
    func everyScriptVariableRemoved() throws {
        let scripts = ["bin/dev-render-live.sh", "bin/dev-screenshots.sh", "bin/fixed-clock.sh",
                       "bin/verify-menubar-tooltip.sh", "Makefile"]
        var found: Set<String> = []
        let continued = try NSRegularExpression(pattern: #"^[ \t]*@?([A-Z_][A-Z0-9_]*)=('[^']*'|"[^"]*"|[^\s;]*)[ \t]+\\$"#,
                                                options: .anchorsMatchLines)
        let inline = try NSRegularExpression(pattern: #"\b([A-Z_][A-Z0-9_]*)=('[^']*'|"[^"]*"|[^\s$();]+)[ \t]+(?=[^\n]*MacOS/Pacer\b)"#)
        let printed = try NSRegularExpression(pattern: #""([A-Z_][A-Z0-9_]*)=\$"#)
        for script in scripts {
            let text = try String(contentsOf: Self.repo.appendingPathComponent(script), encoding: .utf8)
            let range = NSRange(text.startIndex..., in: text)
            for regex in [continued, inline, printed] {
                for match in regex.matches(in: text, range: range) {
                    found.insert(String(text[Range(match.range(at: 1), in: text)!]))
                }
            }
        }
        // The ones that select a mode, or would change what a Pacer reads.
        for expected in ["PACER_SCREENSHOT_MODE", "PACER_RENDER_LIVE", "PACER_TOOLTIP_SELFTEST",
                         "DYLD_INSERT_LIBRARIES", "TZ"] {
            #expect(found.contains(expected), "did not find \(expected) in the scripts")
        }
        for name in found {
            #expect(LaunchMode.isLaunchModeVariable(name), "\(name) would reach the user's Pacer")
        }
    }

    // MARK: - The scripts

    /// A Pacer that an agent's `make install` opened took the session's telemetry for the person's own.
    @Test("what our scripts open has nothing of the shell that they run in")
    func cleanEnvironment() throws {
        let process = Process()
        process.executableURL = Self.repo.appending(path: "bin/clean-env.sh")
        process.arguments = ["env"]
        process.environment = [
            "HOME": "/Users/x", "USER": "x", "SHELL": "/bin/zsh", "PATH": "/opt/homebrew/bin:/usr/bin:/bin", "TMPDIR": "/tmp/a b/",
            "CLAUDECODE": "1", "CLAUDE_CODE_ENABLE_TELEMETRY": "1", "CLAUDE_CONFIG_DIR": "/tmp/x",
            "OTEL_LOGS_EXPORTER": "otlp", "PACER_RENDER_LIVE": "all", "DYLD_INSERT_LIBRARIES": "",
        ]
        let output = Pipe()
        process.standardOutput = output
        try process.run()
        let said = String(decoding: output.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
        process.waitUntilExit()
        #expect(process.terminationStatus == 0)
        #expect(Set(said.split(separator: "\n").map(String.init))
                == ["HOME=/Users/x", "USER=x", "SHELL=/bin/zsh", "TMPDIR=/tmp/a b/", "PATH=/usr/bin:/bin:/usr/sbin:/sbin"])
    }

    /// Not those for a Mac of their own: `vm-check.sh`, and `update-from-release.sh`, whose Pacer is to
    /// have the variables that keep it from telling anybody of itself.
    @Test("every script that opens the person's Pacer opens it so")
    func everyOpenIsClean() throws {
        let opens = try NSRegularExpression(pattern: #"\bopen (-[a-zA-Z]+ )*"?(/Applications/Pacer\.app|\$[{(]?INSTALLED_APP)"#)
        let names = try FileManager.default.contentsOfDirectory(atPath: Self.repo.appending(path: "bin").path)
            .filter { $0.hasSuffix(".sh") && !["vm-check.sh", "update-from-release.sh", "clean-env.sh"].contains($0) }
        var found = 0
        for path in names.map({ "bin/" + $0 }) + ["Makefile"] {
            let text = try String(contentsOf: Self.repo.appending(path: path), encoding: .utf8)
            for line in text.split(separator: "\n") where !line.drop(while: { $0 == " " }).hasPrefix("#") {
                let range = NSRange(line.startIndex..., in: line)
                guard opens.firstMatch(in: String(line), range: range) != nil else { continue }
                found += 1
                #expect(line.contains("bin/clean-env.sh"), "\(path): \(line)")
            }
        }
        #expect(found >= 3)
    }

    // MARK: - The command

    @Test("a background hand-off opens a new instance with -g")
    func backgroundCommand() {
        let app = URL(fileURLWithPath: "/Applications/Pacer.app", isDirectory: true)
        #expect(LaunchHandoff.openCommand(app: app, LaunchHandoff.Request(activate: false))
                == ["/usr/bin/open", "-n", "-g", "-a", "/Applications/Pacer.app"])
    }

    @Test("an open that asked for the front leaves -g out and says so, and URLs follow the app")
    func activatingCommandWithURLs() {
        let app = URL(fileURLWithPath: "/Applications/Pacer.app", isDirectory: true)
        let urls = [URL(string: "pacer://dashboard")!, URL(string: "pacer://projects?x=1")!]
        #expect(LaunchHandoff.openCommand(app: app, LaunchHandoff.Request(urls: urls, activate: true))
                == ["/usr/bin/open", "-n", "-a", "/Applications/Pacer.app",
                    "pacer://dashboard", "pacer://projects?x=1", "--args", LaunchOrigin.windowArgument])
    }

    // MARK: -

    static func pacerNames(under directories: [String]) throws -> Set<String> {
        let regex = try NSRegularExpression(pattern: #""(PACER_[A-Z0-9_]+)""#)
        var names: Set<String> = []
        for directory in directories {
            let root = repo.appendingPathComponent(directory)
            guard let walker = FileManager.default.enumerator(at: root, includingPropertiesForKeys: nil) else { continue }
            var files: [URL] = []
            while let next = walker.nextObject() as? URL {
                if next.pathExtension == "swift" { files.append(next) }
            }
            for file in files {
                let text = try String(contentsOf: file, encoding: .utf8)
                for match in regex.matches(in: text, range: NSRange(text.startIndex..., in: text)) {
                    names.insert(String(text[Range(match.range(at: 1), in: text)!]))
                }
            }
        }
        return names
    }
}
