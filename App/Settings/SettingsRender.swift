import Foundation
import PacerClient
import PacerFeed
import SwiftUI

/// The cards of Settings that say how this Mac is, with something made up in its place, for
/// pictures.
struct SettingsRender: View {
    struct Case {
        let name: String
        let scheme: ColorScheme
        let view: SettingsRender
    }

    static var states: [Case] {
        [Case(name: "this-mac", scheme: .dark, view: Self()), Case(name: "this-mac-light", scheme: .light, view: Self())]
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            SourcesCard(sample: Self.sources)
            ClaudeSkillCard(sample: Self.skill)
            StorageCard(sample: Self.store)
            CommandLineCard(sample: .on)
        }
        .padding(20)
        .background(Color(nsColor: .windowBackgroundColor))
    }

    private static let sources = SourceLines(made(#"""
        {"checks":[
         {"about":"transcripts","state":"ok","text":"1,480 files in ~/.claude/projects, read a minute ago."},
         {"about":"claude","state":"ok","text":"Claude Code 2.1 is set up in ~/.claude/settings.json."},
         {"about":"statusline","state":"note","text":"No session has sent its limits yet. The next one does."},
         {"about":"limits","state":"todo","text":"Claude Code runs without the plugin that sends its limits.","run":["pacer setup"]}],
         "accounts":[]}
        """#))

    private static let skill = SkillLine(made(#"""
        {"limits":{"on":true},"agents":{"on":false},"changes":[],"byHand":[]}
        """#), hasOldCopy: true)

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
