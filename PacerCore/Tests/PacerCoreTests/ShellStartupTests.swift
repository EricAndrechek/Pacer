import Foundation
import PacerTestSandbox
import Testing
@testable import PacerCore

/// Telemetry that a person's shell turns on for what it starts, read from the files that set it up.
/// What is on the PATH is in `CommandLinkTests`.
@Suite struct ShellStartupTests {
    private let home = URL(filePath: TestSandbox.path).appending(path: "home \(UUID().uuidString)")

    private func startup(_ files: [String: String]) throws -> ShellStartup {
        for (name, text) in files {
            let file = home.appending(path: name)
            try FileManager.default.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
            try text.write(to: file, atomically: true, encoding: .utf8)
        }
        return ShellStartup(home: home, zdotdir: nil)
    }

    @Test("What gives one of its variables a value, for everything or for one command", arguments: [
        "export OTEL_LOGS_EXPORTER=otlp",
        "  OTEL_LOGS_EXPORTER=\"otlp\"",
        "export PATH=/usr/bin OTEL_LOGS_EXPORTER=otlp",
        "[ -f ~/.x ]&&export OTEL_LOGS_EXPORTER=otlp",
        "alias claude='OTEL_LOGS_EXPORTER=otlp claude'",
        "set -gx OTEL_LOGS_EXPORTER otlp",
        "set --global --export OTEL_LOGS_EXPORTER otlp",
    ])
    func found(_ line: String) throws {
        let startup = try startup([".zshrc": "# mine\n\(line)\n"])
        #expect(startup.telemetry == .init(name: "OTEL_LOGS_EXPORTER", path: "~/.zshrc"))
    }

    @Test("What only reads one, takes it away, or is for something else", arguments: [
        "# export OTEL_LOGS_EXPORTER=otlp",
        "export EDITOR=vi # OTEL_LOGS_EXPORTER=otlp",
        "unset OTEL_LOGS_EXPORTER",
        "echo \"$OTEL_LOGS_EXPORTER\"",
        "export MY_OTEL_THING=1",
        "export HOTEL_ROOM=1",
        "set -e OTEL_LOGS_EXPORTER",
        "set -gx EDITOR $OTEL_EDITOR",
        "alias web='docker run -e OTEL_LOGS_EXPORTER=otlp web'",
    ])
    func notFound(_ line: String) throws {
        #expect(try startup([".zshrc": line + "\n"]).telemetry == nil)
    }

    @Test("Also who turned Claude Code's off, and in a file of another shell")
    func everyFile() throws {
        let off = try startup([".bash_profile": "export CLAUDE_CODE_ENABLE_TELEMETRY=0\n"])
        #expect(off.telemetry == .init(name: "CLAUDE_CODE_ENABLE_TELEMETRY", path: "~/.bash_profile"))
        let fish = try startup([".bash_profile": "", ".config/fish/config.fish": "set -Ux OTEL_SERVICE_NAME acme\n"])
        #expect(fish.telemetry == .init(name: "OTEL_SERVICE_NAME", path: "~/.config/fish/config.fish"))
    }
}
