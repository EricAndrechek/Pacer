import Foundation
import Testing
@testable import PacerCore

/// What somebody set a widget to: in this version, and in Pacer 0.9 before an update.
@Suite("What widgets are set to")
struct WidgetSettingsTests {
    private static let fable = "weekly_scoped|Fable|"
    private let now = moment("2026-10-15T20:00:00Z")

    private func limits(without gone: Set<String> = []) throws -> WidgetLimits {
        let file = try RecordedWidgetFile.changed { file in
            var accounts = file["accounts"] as? [[String: Any]] ?? []
            let windows = accounts[0]["windows"] as? [[String: Any]] ?? []
            accounts[0]["windows"] = windows.filter { !gone.contains($0["identity"] as? String ?? "") }
            file["accounts"] = accounts
        }
        return WidgetLimits(file, account: nil, at: now)
    }

    /// What stands in each of the two places, for what they were set to.
    @Test(arguments: [
        (nil, nil, [], ["five_hour", "seven_day"]),
        ("five_hour", "seven_day", [], ["five_hour", "seven_day"]),
        ("seven_day", fable, [], ["seven_day", fable]),
        ("seven_day", nil, [], ["seven_day", "five_hour"]),
        // Never the same one twice.
        ("seven_day", "seven_day", [], ["seven_day", fable]),
        ("five_hour", "seven_day", ["five_hour"], ["seven_day", fable]),
        ("five_hour", "seven_day", ["five_hour", fable], ["seven_day"]),
        // One that is gone, as a model's that the plan no longer limits.
        ("weekly_scoped|Opus|", fable, [], ["five_hour", fable]),
        ("five_hour", fable, [fable], ["five_hour", "seven_day"]),
    ] as [(String?, String?, Set<String>, [String])])
    func twoLimits(left: String?, right: String?, gone: Set<String>, shown: [String]) throws {
        let pair = try limits(without: gone).pair(left, right)
        #expect([pair.left.id, pair.right?.id].compactMap { $0 } == shown)
    }

    @Test func theLimitsToChooseFrom() throws {
        #expect(try limits().choices == [
            .init(id: "five_hour", name: "5-hour", about: "Session limit · all models"),
            .init(id: "seven_day", name: "7-day", about: "Weekly limit · all models"),
            .init(id: Self.fable, name: "Fable", about: "Per-model · weekly"),
        ])
    }

    /// macOS forgets what a widget was set to when it gets no name for it.
    @Test func oneThatIsGoneKeepsItsName() throws {
        #expect(try limits(without: [Self.fable]).choice(for: Self.fable).id == Self.fable)
        let other = WidgetLimits(try RecordedWidgetFile.read(), account: RecordedWidgetFile.other, at: now)
        #expect(other.choice(for: Self.fable) == .init(id: Self.fable, name: "Fable", about: nil))
        // An account without it shows the week there, so that is what it says.
        #expect(try limits(without: ["five_hour"]).choice(for: "five_hour").id == "seven_day")
        // The defaults, before there is a file.
        #expect(WidgetLimits(nil, account: nil, at: now).choice(for: "seven_day").name == "7-day")
    }

    @Test func aProjectById() throws {
        let file = try RecordedWidgetFile.read()
        #expect(WidgetProjectChoice("id-of-api", in: file) == .one(.init(id: "id-of-api", name: "api")))
        #expect(WidgetProjectChoice("id-of-nothing", in: file) == .gone)
        // macOS forgets what it gets no name for, and this one can be in the next file again.
        #expect(WidgetProjectChoice.name(of: "id-of-nothing", in: file) == "id-of-nothing")
        #expect(WidgetProjectChoice.name(of: "git:github.com/acme/shop", in: nil) == "shop")
    }

    /// Pacer 0.9 kept the whole path of the folder.
    @Test func aProjectThatPacer09WasSetTo() throws {
        let file = try RecordedWidgetFile.read()
        #expect(WidgetProjectChoice("/Users/someone/work/api", in: file) == .one(.init(id: "id-of-api", name: "api")))
        #expect(WidgetProjectChoice.name(of: "/Users/someone/work/api", in: file) == "api")
        #expect(WidgetProjectChoice("/Users/someone/work/gone", in: file) == .gone)

        let two = try RecordedWidgetFile.changed {
            $0["projects"] = [["id": "1", "name": "api"], ["id": "2", "name": "api"]]
        }
        #expect(WidgetProjectChoice("/Users/someone/work/api", in: two) == .several(name: "api"))
        #expect(WidgetProjectChoice.name(of: "/Users/someone/work/api", in: two) == "api")
        // The daemon has written none yet.
        #expect(WidgetProjectChoice.name(of: "/Users/someone/work/api", in: nil) == "api")
        #expect(WidgetProjectChoice.name(of: "id-of-api", in: nil) == "id-of-api")
    }
}
