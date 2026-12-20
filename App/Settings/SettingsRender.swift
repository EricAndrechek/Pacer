import Foundation
import PacerClient
import PacerCore
import PacerFeed
import SwiftUI

/// The cards of Settings that say how this Mac is, with something made up in its place, for
/// pictures.
struct SettingsRender: View {
    struct Case {
        let name: String
        var width: CGFloat = 720
        let scheme: ColorScheme
        let view: SettingsRender
    }

    private enum Shown {
        case thisMac
        case claudeCode(ClaudeCodeLines)
        case question(SetupChanges, yes: String?, isNew: Bool)
    }

    private let shown: Shown

    static var states: [Case] {
        func both(_ name: String, width: CGFloat = 720, _ shown: Shown) -> [Case] {
            [Case(name: name, width: width, scheme: .dark, view: Self(shown: shown)),
             Case(name: name + "-light", width: width, scheme: .light, view: Self(shown: shown))]
        }
        return both("this-mac", .thisMac)
            + claudeCode.flatMap { both("claude-" + $0.name, .claudeCode($0.lines)) }
            + questions.flatMap { both("claude-asks-" + $0.name, width: 420, .question($0.changes, yes: $0.yes, isNew: $0.isNew)) }
    }

    var body: some View {
        switch shown {
        case .thisMac:
            VStack(alignment: .leading, spacing: 16) {
                SourcesCard(sample: Self.sources)
                StorageCard(sample: Self.store)
                CommandLineCard(sample: .on)
            }
            .padding(20)
            .background(Color(nsColor: .windowBackgroundColor))
        case .claudeCode(let lines):
            ClaudeCodeCard(sample: lines).padding(20).background(Color(nsColor: .windowBackgroundColor))
        case .question(let changes, let yes, let isNew):
            ClaudeCodeQuestion(changes: changes, yes: yes, isNew: isNew).background(Color(nsColor: .windowBackgroundColor))
        }
    }

    // MARK: - Claude Code

    private static var claudeCode: [(name: String, lines: ClaudeCodeLines)] {
        func answer(_ limits: Bool, _ requests: String, _ agents: Bool) -> SetupAnswer {
            made(#"{"limits":{"on":\#(limits)},"requests":{\#(requests)},"agents":{"on":\#(agents)},"changes":[],"byHand":[]}"#)
        }
        let on = #""on":true"#
        let all = answer(true, on, true)
        let others = answer(true, #""on":false,"why":"other","name":"OTEL_LOGS_EXPORTER","path":"~/.claude/settings.json""#, false)
        let shell = ShellStartup.Telemetry(name: "OTEL_EXPORTER_OTLP_ENDPOINT", path: "~/.zshrc")
        return [
            ("all", ClaudeCodeLines(.init(all), inBackground: true)),
            ("one-off", ClaudeCodeLines(.init(answer(true, on, false), hasOldCopy: true), inBackground: true)),
            ("other-telemetry", ClaudeCodeLines(.init(others), inBackground: true)),
            ("shell-telemetry", ClaudeCodeLines(.init(answer(true, #""on":false"#, false), shell: shell), inBackground: true)),
            ("no-background", ClaudeCodeLines(.init(answer(true, #""on":false"#, true)), inBackground: false)),
            ("on-no-background", ClaudeCodeLines(.init(all), inBackground: false)),
            ("writing", ClaudeCodeLines(.init(all), inBackground: true, move: .init(part: .agents, on: false, isWriting: true))),
            ("failed", ClaudeCodeLines(
                .init(answer(false, #""on":false"#, false), isOutOfDate: true), inBackground: true,
                failed: [.limits: "Pacer left ~/.claude/settings.json alone: it is read-only."])),
        ]
    }

    private static var questions: [(name: String, changes: SetupChanges, yes: String?, isNew: Bool)] {
        func changes(_ changes: String = "", byHand: String = "") -> SetupChanges {
            SetupChanges(made(#"{"limits":{"on":true},"agents":{"on":false},"changes":[\#(changes)],"byHand":[\#(byHand)]}"#))
        }
        let path = #""path":"~/.claude/settings.json""#
        let telling = #"\"env\": {\n  \"CLAUDE_CODE_ENABLE_TELEMETRY\": \"1\",\n  \"OTEL_LOGS_EXPORTER\": \"otlp\",\n  \"OTEL_EXPORTER_OTLP_LOGS_ENDPOINT\": \"http://127.0.0.1:7225/v1/logs\"\n}"#
        let names = #""CLAUDE_CODE_ENABLE_TELEMETRY","OTEL_LOGS_EXPORTER","OTEL_EXPORTER_OTLP_LOGS_ENDPOINT""#
        return [
            ("on", changes(#"{\#(path),"adds":["\#(telling)"],"removes":[]}"#), "Turn On", false),
            ("off", changes(#"{\#(path),"adds":[],"removes":[\#(names)]}"#), "Turn Off", false),
            ("new", changes(#"{\#(path),"adds":["\"enabledPlugins\": { \"pacer-agents@pacer-local\": false }"],"removes":[]}"#),
             "Turn Off", true),
            ("by-hand", changes(byHand: #"{\#(path),"why":"it is not JSON that Pacer can read","adds":"\"enabledPlugins\": { \"pacer-agents@pacer-local\": true }"}"#),
             nil, false),
        ]
    }

    // MARK: - The rest

    private static let sources = SourceLines(made(#"""
        {"checks":[
         {"about":"transcripts","state":"ok","text":"1,480 files in ~/.claude/projects, read a minute ago."},
         {"about":"claude","state":"ok","text":"Claude Code 2.1 is set up in ~/.claude/settings.json."},
         {"about":"statusline","state":"note","text":"No session has sent its limits yet. The next one does."},
         {"about":"limits","state":"todo","text":"Claude Code runs without the plugin that sends its limits.","run":["pacer setup"]}],
         "accounts":[]}
        """#))

    private static let store = StorageCard.Sample(store: made(#"""
        {"bytes":412000000,"isRead":true,"transcripts":{"files":1480,"bytes":2900000000},
         "import":{"version":"1.0.0","beganAt":"2026-01-01T10:00:00Z","endedAt":"2026-01-01T10:05:00Z","isWhole":true,
          "hasSettings":true,"left":[
           {"kind":"account_alert","name":"Weekly 70%"},{"kind":"account_alert","name":"Saga 85%"},
           {"kind":"pace_alerts"},{"kind":"desktop_transcripts","name":"/work/initech/claude"},
           {"kind":"kept_apart","name":"/work/acme/site-next"}]}}
        """#), logs: 5_200_000, old: 1_430_000_000)

    private static func made<Answer: Decodable>(_ text: String) -> Answer {
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        do { return try decoder.decode(Answer.self, from: Data(text.utf8)) } catch { fatalError("\(error)") }
    }
}
