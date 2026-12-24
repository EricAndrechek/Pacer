import Foundation
import Testing
@testable import PacerCore

/// Which widgets are asked for, and how often.
@Suite("Widgets drawn again")
@MainActor
struct WidgetReloadTests {
    private let now = moment("2026-10-15T20:00:00Z")

    private func kinds(_ change: (inout [String: Any]) -> Void) throws -> Set<String> {
        let before = WidgetContents(try RecordedWidgetFile.read(), account: nil, at: now)
        let after = WidgetContents(try RecordedWidgetFile.changed(change), account: nil, at: now)
        return Set(after.kinds(unlike: before))
    }

    private func changeAccount(_ file: inout [String: Any], _ change: (inout [String: Any]) -> Void) {
        var accounts = file["accounts"] as? [[String: Any]] ?? []
        change(&accounts[0])
        file["accounts"] = accounts
    }

    @Test func onlyThoseThatWouldLookDifferent() throws {
        #expect(try kinds { _ in }.isEmpty)
        let limits = try kinds { file in
            changeAccount(&file) { account in
                var windows = account["windows"] as? [[String: Any]] ?? []
                windows[0]["usedPercent"] = 41
                account["windows"] = windows
            }
        }
        #expect(limits == [WidgetKinds.paceChart, WidgetKinds.paceGauges])
        let session = try kinds { file in
            changeAccount(&file) { account in
                var session = account["session"] as? [String: Any] ?? [:]
                session["lastActiveAt"] = "2026-10-15T19:59:00Z"
                account["session"] = session
            }
        }
        #expect(session == [WidgetKinds.liveSession])
        let renamed = try kinds { $0["projects"] = [["id": "id-of-api", "name": "API"], ["id": "id-of-site", "name": "site"]] }
        #expect(renamed == [WidgetKinds.topProjects])
    }

    /// As the daemon's first one is, which no widget has to be drawn for.
    @Test func anEmptyFileIsAsGoodAsNone() throws {
        let empty = try RecordedWidgetFile.changed { file in
            (file["accounts"], file["projects"], file["activeAccountId"]) = ([Any](), [Any](), nil)
        }
        #expect(WidgetContents(empty, account: nil, at: now) == WidgetContents(nil, account: nil, at: now))
        #expect(WidgetContents(try RecordedWidgetFile.read(), account: nil, at: now) != WidgetContents(nil, account: nil, at: now))
    }

    /// The server says the same reset some seconds off each time, and a widget has whole percents.
    @Test func notForWhatNobodySees() throws {
        let same = try kinds { file in
            changeAccount(&file) { account in
                var windows = account["windows"] as? [[String: Any]] ?? []
                windows[0]["usedPercent"] = 37.2
                windows[0]["resetsAt"] = "2026-10-15T21:00:07Z"
                account["windows"] = windows
            }
        }
        #expect(same.isEmpty)
    }

    @Test func allOfThemAtFirstAndForAnotherAccount() throws {
        let file = try RecordedWidgetFile.read()
        let one = WidgetContents(file, account: RecordedWidgetFile.one, at: now)
        #expect(one.kinds(unlike: nil) == WidgetKinds.all)
        let other = WidgetContents(file, account: RecordedWidgetFile.other, at: now)
        #expect(Set(other.kinds(unlike: one)) == Set(WidgetKinds.all))
    }

    @Test func theFirstAtOnceAndTheRestAsOneAfterTheInterval() async throws {
        var sent: [String] = []
        let reloads = WidgetReloads(interval: { $0 == "slow" ? .seconds(600) : .milliseconds(150) }) { sent.append($0) }
        reloads.setPlaced(["a", "slow"], at: now)
        reloads.request("a")
        #expect(sent == ["a"])
        for _ in 0..<5 {
            reloads.request("a")
            reloads.request("slow")
        }
        #expect(sent == ["a", "slow"])
        let limit = ContinuousClock.now + .seconds(20)
        while sent.count < 3, ContinuousClock.now < limit { try await Task.sleep(for: .milliseconds(20)) }
        #expect(sent == ["a", "slow", "a"])
    }

    /// Until macOS has said which kinds are placed, every kind is asked for, as before: an ask that
    /// fails must not leave a placed widget without its reloads. Once it has said none, nothing is.
    @Test func everyKindIsAskedForUntilMacOSHasSaidWhatIsPlaced() {
        var sent: [String] = []
        let reloads = WidgetReloads { sent.append($0) }
        #expect(reloads.shouldAsk(at: now))
        for kind in WidgetKinds.all { reloads.request(kind) }
        #expect(Set(sent) == Set(WidgetKinds.all))
        sent.removeAll()
        reloads.setPlaced([], at: now)
        for kind in WidgetKinds.all { reloads.request(kind) }
        #expect(sent.isEmpty)
    }

    @Test func onlyThePlacedKindIsAskedFor() {
        var sent: [String] = []
        let reloads = WidgetReloads { sent.append($0) }
        reloads.setPlaced([WidgetKinds.paceGauges], at: now)
        for kind in WidgetKinds.all { reloads.request(kind) }
        #expect(sent == [WidgetKinds.paceGauges])
    }

    @Test func aKindPlacedLaterIsAskedForOnceKnown() {
        var sent: [String] = []
        let reloads = WidgetReloads { sent.append($0) }
        reloads.setPlaced([], at: now)
        reloads.request(WidgetKinds.liveSession)
        #expect(sent.isEmpty)
        // A change of the widgets' file while none is placed asks again at once.
        #expect(reloads.shouldAsk(at: now.addingTimeInterval(5), widgetsChanged: true))
        reloads.setPlaced([WidgetKinds.liveSession], at: now.addingTimeInterval(5))
        reloads.request(WidgetKinds.liveSession)
        #expect(sent == [WidgetKinds.liveSession])
        // With one known, a change of the file does not ask.
        #expect(!reloads.shouldAsk(at: now.addingTimeInterval(10), widgetsChanged: true))
    }

    @Test func macOSIsAskedAgainEveryTenMinutes() {
        let reloads = WidgetReloads { _ in }
        reloads.setPlaced([WidgetKinds.paceGauges], at: now)
        #expect(!reloads.shouldAsk(at: now.addingTimeInterval(599)))
        #expect(reloads.shouldAsk(at: now.addingTimeInterval(600)))
        reloads.setPlaced([], at: now.addingTimeInterval(600))
        #expect(!reloads.shouldAsk(at: now.addingTimeInterval(1199)))
        #expect(reloads.shouldAsk(at: now.addingTimeInterval(1200)))
    }
}
