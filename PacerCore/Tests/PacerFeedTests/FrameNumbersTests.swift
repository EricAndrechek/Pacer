import Foundation
import PacerClient
import PacerCore
@testable import PacerFeed
import PacerTestSandbox
import PacerUI
import Testing

@Suite struct FrameNumbersTests {
    private static let now = Date(timeIntervalSince1970: 1_792_065_600)

    private func recorded<Value>(_ name: String, _ ask: (PacerClient) async throws -> Value) async throws -> Value {
        let file = URL(filePath: #filePath).appending(path: "../../../../core/testdata/api/\(name)").standardizedFileURL
        let body = try String(contentsOf: file, encoding: .utf8)
        let daemon = FakeDaemon { $0.answer(body: body) }
        defer { daemon.stop() }
        return try await ask(PacerClient(socket: daemon.socket))
    }

    @Test func theTitleHasTheTwoLimitsOfTheAccount() async throws {
        let limits = try await recorded("snapshot.json") { try await ShownLimits($0, .init(account: nil, pinned: [])) }
        // A minute after the answer was recorded, and a day later, when the session is over.
        let at = try #require(limits.windows.first?.sampledAt)
        #expect(limits.title(now: at.addingTimeInterval(60)) == "5h 37% • 7d 44%")
        #expect(limits.title(now: at.addingTimeInterval(86_400)) == "5h 0% • 7d 44%")
        #expect(ShownLimits(windows: MenuBarWindows.unread).title(now: at) == "")
    }

    @Test func usageOfNobodyIsNoAccountToChoose() async throws {
        let choices = try await recorded("accounts.json") { try await ScopeChoice.read($0) }
        #expect(choices.first == ScopeChoice(
            id: "aaaaaaaa-1111-4111-8111-0000000000a1", name: "Account 00a1", isSignedIn: true))
        #expect(!choices.contains { $0.name.lowercased().contains("unattributed") })
    }

    /// The control names what is chosen, also one that nobody knows, or it could not be left.
    @Test func theControlHasTheAccountThatIsChosen() {
        let acme = ScopeChoice(id: "acme", name: "Acme", isSignedIn: true)
        #expect(!ScopeMenu([acme], chosen: nil).isShown)
        // Nothing else leads back to all of them.
        #expect(ScopeMenu([acme], chosen: "acme").isShown)
        let menu = ScopeMenu([acme], chosen: "globex")
        #expect(menu.isShown && menu.label == "Unknown account")
        #expect(menu.choices.map(\.id) == ["acme", "globex"])
    }

    @Test func thePillHearsOfSessionsAndOfLimits() async throws {
        let heard = try await recorded("snapshot.json") { try await LastHeard($0, account: nil) }
        #expect(try #require(heard.usedAt) > #require(heard.readAt))
    }

    private func pill(used: TimeInterval? = nil, read: TimeInterval? = nil) -> FreshnessPill {
        func at(_ age: TimeInterval?) -> Date? { age.map { Self.now.addingTimeInterval(-$0) } }
        return FreshnessPill(LastHeard(usedAt: at(used), readAt: at(read)), now: Self.now)
    }

    @Test func itSaysWhatIsGoingOnOrHowOldTheNumbersAre() {
        #expect(pill(used: 200, read: 3000).text == "active")
        #expect(pill(used: 400, read: 60).text == "live")
        #expect(pill(used: 400, read: 5000).text == PacerReadAge.string(Self.now.addingTimeInterval(-400), now: Self.now))
        #expect(pill(used: 400, read: 5000).state == .recent)
        #expect(pill(used: 4000, read: 5000).state == .stale)
        #expect(pill().text == "no data yet")
        #expect(FreshnessPill(nil, now: Self.now).text == "—")
    }
}
