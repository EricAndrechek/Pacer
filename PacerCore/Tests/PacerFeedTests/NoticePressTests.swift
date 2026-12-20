import Foundation
import PacerClient
import PacerFeed
import Testing

@Suite struct NoticePressTests {
    private let told: [AnyHashable: Any] = [
        "pacer.mutes": "alerts.muted_until/claude-code/anthropic%2Facme/week", "pacer.until": "1766300000000",
    ]

    @Test func aMuteSaysWhatItSets() {
        let week = SettingName.alertsMutedUntil(agent: "claude-code", account: "anthropic/acme", limit: "week")
        #expect(NoticePress(action: "pacer.mute", userInfo: told) == .mute(week, until: 1_766_300_000_000))
        #expect(NoticePress(action: "pacer.mute", userInfo: [:]) == nil)
    }

    @Test func anythingElseOpensPacer() {
        // The button, and the notice itself.
        for action in ["pacer.open", "com.apple.UNNotificationDefaultActionIdentifier"] {
            #expect(NoticePress(action: action, userInfo: told) == .open)
        }
    }

    /// The engine writes them, and nobody else sees that they are the same.
    @Test func theEngineHasTheSameWords() throws {
        let engine = URL(filePath: #filePath)
            .appending(path: "../../../../core/crates/platform-native/src/notices/mac.rs").standardizedFileURL
        let source = try String(contentsOf: engine, encoding: .utf8)
        for word in [NoticePress.muteAction, NoticePress.mutes, NoticePress.until] {
            #expect(source.contains("&str = \"\(word)\";"))
        }
    }
}
