import Foundation
import PacerClient
import PacerCore
@testable import PacerFeed
import PacerTestSandbox
import PacerUI
import SwiftUI
import Testing

/// The Projects tab and the detail of a project, of the answers that the Rust tests check too and
/// of some made up for what those do not have.
@Suite struct ProjectsTests {
    private static let site = "folder:w1:/work/acme/site"
    private static let api = "folder:w1:/work/globex/api"

    /// `usage` is the answer to every question of what was used.
    private func daemon(_ usage: String) throws -> FakeDaemon {
        let (projects, collections) = try (Recorded.text("projects.json"), Recorded.text("collections.json"))
        return FakeDaemon { request in
            switch request.path {
            case "/v1/projects": request.answer(body: projects)
            case "/v1/collections": request.answer(body: collections)
            default: request.answer(body: usage)
            }
        }
    }

    private func row(_ project: String?, cost: Double, _ more: String = "") -> String {
        let project = project.map { #""project":"\#($0)","# } ?? ""
        return """
            {\(project)"requests":2,"sessions":3,"input":10,"output":5,"cacheRead":0,"cacheCreation5m":0,
            "cacheCreation1h":0,"unpriced":0,"costUSD":\(cost),
            "cost":{"input":\(cost),"output":0,"cacheRead":0,"cacheCreation5m":0,"cacheCreation1h":0}\(more)}
            """
    }

    private func answer(_ rows: String...) -> String {
        #"{"generatedAt":"2026-10-15T20:00:00Z","rows":[\#(rows.joined(separator: ","))]}"#
    }

    @Test func theMostExpensiveIsFirstAndSaysWhereItIsAndWhatItIsIn() async throws {
        let daemon = try daemon(answer(
            row(nil, cost: 1), row(Self.site, cost: 2, #","lastAt":"2026-10-15T19:00:00Z""#), row(Self.api, cost: 6)))
        defer { daemon.stop() }
        let tab = try await ProjectsTab(
            PacerClient(socket: daemon.socket), .init(account: "a/1", range: .all))
        #expect(daemon.questions.first == "/v1/usage?grain=all&by=project&account=a/1")
        #expect(tab.rows.map(\.label) == ["api", "site", "(unknown)"])
        #expect(tab.rows.map(\.id) == [Self.api, Self.site, Usage.unknown])
        #expect(tab.rows.map(\.subtitle) == ["/work/globex/api", "/work/acme/site", nil])
        #expect(tab.rows.map(\.extra.place) == [.missing, .git, nil])
        #expect(tab.rows.map(\.extra.collections) == [["c1"], ["c2"], []])
        #expect(tab.rows[1].extra.lastActive == Date(timeIntervalSince1970: 1_792_090_800))
        #expect(tab.rows[1].color == pacerProjectColor(seed: "", hex: "#2f80ed"))
    }

    private func tab(projects: String = "[]", collections: String = "[]") throws -> ProjectsTab {
        ProjectsTab(
            used: try Recorded.read(answer(row("p1", cost: 1))),
            projects: try Recorded.read(#"{"projects":\#(projects),"others":[],"pairs":[],"suggestions":[]}"#),
            collections: try Recorded.read(#"{"collections":\#(collections)}"#))
    }

    /// The hash of what an older Pacer made it of, which the import took along.
    @Test func aProjectKeepsItsColourUntilSomebodyChoosesAnother() throws {
        func color(_ more: String) throws -> Color? {
            try tab(projects: #"[{"id":"p1","name":"site","path":"/work/acme/site"\#(more)}]"#).rows[0].color
        }
        // FNV-1a of "/work/acme/old-site", its bits mixed as `pacerFNV1a` does.
        let seed = #","colorSeed":"1528d6912e9d6793""#
        #expect(try color(seed) == pacerProjectColor(seed: "/work/acme/old-site"))
        #expect(try color(seed) != color(""))
        #expect(try color("") == pacerProjectColor(seed: "/work/acme/site"))
        #expect(try color(seed + ##","hex":"#2f80ed""##) == pacerProjectColor(seed: "", hex: "#2f80ed"))
    }

    @Test func collectionsAreListedWithTheNewestFirst() throws {
        func collection(_ id: String, order: Int) -> String {
            #"{"id":"\#(id)","name":"\#(id)","order":\#(order),"projects":[],"inside":[],"folders":[],"except":[],"holds":["p1"]}"#
        }
        let all = [collection("a", order: 1), collection("b", order: 2), collection("c", order: 2)]
        let tab = try tab(collections: "[\(all.joined(separator: ","))]")
        #expect(tab.collections.map(\.id) == ["b", "c", "a"])
        #expect(tab.rows[0].extra.collections == ["b", "c", "a"])
    }

    @Test func aRangeBeginsWithItsFirstDay() async throws {
        let daemon = try daemon(answer())
        defer { daemon.stop() }
        _ = try await ProjectsTab(PacerClient(socket: daemon.socket), .init(account: nil, range: .sevenDays))
        let first = try #require(Calendar.current.date(byAdding: .day, value: -6, to: PacerClock.now))
        #expect(daemon.questions.first == "/v1/usage?from=\(DayKey.of(first))&grain=all&by=project")
    }

    @Test func aSearchLooksAtNamesAndPlacesInTheCollection() async throws {
        let daemon = try daemon(answer(row(Self.site, cost: 2), row(Self.api, cost: 6), row(nil, cost: 1)))
        defer { daemon.stop() }
        let tab = try await ProjectsTab(PacerClient(socket: daemon.socket), .init(account: nil, range: .all))
        #expect(tab.rows(in: "", matching: "ACME ").map(\.label) == ["site"])
        #expect(tab.rows(in: "", matching: " ").count == 3)
        #expect(tab.rows(in: "c1", matching: "").map(\.label) == ["api"])
        #expect(tab.rows(in: "c1", matching: "acme").isEmpty)
        // One that was deleted while its page was open.
        #expect(tab.rows(in: "gone", matching: "").isEmpty)
    }

    @Test func aCollectionIsWhatItsProjectsComeToAndWhatItIsMadeOf() throws {
        func collection(_ id: String, holds: [String], inside: [String] = []) -> String {
            let (holds, inside) = (Recorded.list(holds), Recorded.list(inside))
            return #"{"id":"\#(id)","name":"\#(id)","order":0,"projects":[],"inside":\#(inside),"folders":[],"except":[],"holds":\#(holds)}"#
        }
        let all = [
            collection("all", holds: ["p1", "p2", "p3", "p4"], inside: ["one", "two"]),
            collection("one", holds: ["p1", "p2"]),
            collection("two", holds: ["p2", "p3", "never used"]),
        ]
        let tab = ProjectsTab(
            used: try Recorded.read(answer(row("p1", cost: 10), row("p2", cost: 20), row("p3", cost: 30), row("p4", cost: 40))),
            projects: try Recorded.read(#"{"projects":[],"others":[],"pairs":[],"suggestions":[]}"#),
            collections: try Recorded.read(#"{"collections":[\#(all.joined(separator: ","))]}"#))
        let whole = try #require(tab["all"])
        #expect(whole.used == 4)
        #expect(whole.costUSD == 100)
        #expect(whole.tokens == 60)
        #expect(whole.parts.map(\.name) == ["two", "Directly in all", "one"])
        #expect(whole.parts.map(\.share) == [0.5, 0.4, 0.3])
        #expect(whole.partsOverlap)
        #expect(tab["two"]?.used == 2)
        #expect(tab["two"]?.parts == [])
        #expect(tab.collectionsByCost.map(\.id) == ["all", "two", "one"])
    }

    @Test func aProjectWithoutAPriceForAllOfItIsMarkedAndSoIsWhatHoldsIt() throws {
        let holds = { (id: String, project: String) in
            #"{"id":"\#(id)","name":"\#(id)","order":0,"projects":[],"inside":[],"folders":[],"except":[],"holds":["\#(project)"]}"#
        }
        let usage = answer(row("p1", cost: 10), row("p2", cost: 0).replacingOccurrences(of: #""unpriced":0"#, with: #""unpriced":2"#))
        let tab = ProjectsTab(
            used: try Recorded.read(usage),
            projects: try Recorded.read(#"{"projects":[],"others":[],"pairs":[],"suggestions":[]}"#),
            collections: try Recorded.read(#"{"collections":[\#(holds("one", "p1")),\#(holds("two", "p2"))]}"#))
        #expect(tab.rows.map(\.pricePendingModels) == [[], [PacerPricePending.unnamed]])
        #expect(tab["one"]?.pricePendingModels == [])
        #expect(tab["two"]?.pricePendingModels == [PacerPricePending.unnamed])
    }

    @Test func theDetailOfOne() async throws {
        let site = Self.site
        let answers: [String: String] = [
            "grain=day": answer(
                row(nil, cost: 3, #","date":"2026-10-14","model":"claude-opus-5""#),
                row(nil, cost: 1, #","date":"2026-10-12","model":"claude-opus-5""#),
                row(nil, cost: 2, #","date":"2026-10-14","model":"claude-haiku-5""#)),
            "by=model": answer(row(nil, cost: 4, #","model":"claude-opus-5""#), row(nil, cost: 2, #","model":"claude-haiku-5""#)),
            "by=session": answer(row(site, cost: 6, #","session":"s1","firstAt":"2026-10-14T09:00:00Z","lastAt":"2026-10-14T10:00:00Z""#)),
            "by=subfolder": #"""
                {"generatedAt":"2026-10-15T20:00:00Z","subfolders":[{"id":"","path":"/work/acme/site","worktrees":2},
                {"id":"web"}],"rows":[\#(row(nil, cost: 5, #","subfolder":"""#)),\#(row(nil, cost: 1, #","subfolder":"web""#))]}
                """#,
        ]
        let projects = try Recorded.text("projects.json")
        let daemon = FakeDaemon { request in
            let found = ["grain=day", "by=model", "by=session", "by=subfolder"].first { request.path.contains($0) }
            request.answer(body: found.flatMap { answers[$0] } ?? projects)
        }
        defer { daemon.stop() }
        let numbers = try await ProjectNumbers(
            PacerClient(socket: daemon.socket), .init(id: site, account: "a/1", range: .all))
        let asked = daemon.questions.filter { $0 != "/v1/projects" }
        #expect(asked.count == 4)
        #expect(asked.allSatisfy { $0.contains("project=folder:w1:/work/acme/site") && $0.contains("account=a/1") })
        #expect(numbers.project?.name == "site")
        #expect(numbers.days.map(\.id) == ["2026-10-12", "2026-10-14"])
        #expect(numbers.days.map(\.total) == [1, 5])
        #expect(numbers.models.map(\.label) == ["Opus 5", "Haiku 5"])
        #expect(numbers.sessions.map(\.id) == ["s1"])
        #expect(numbers.folders.map(\.label) == ["(root)", "web"])
        #expect(numbers.folders.map(\.subtitle) == ["+2 worktrees", nil])
        #expect(numbers.folders.map(\.extra.path) == ["/work/acme/site", nil])
        #expect(numbers.summary.breakdown.total == 6)
        #expect(numbers.summary.stats.map(\.value) == ["1", "2", "$3.00"])
    }

    /// As when somebody joins it with another while its detail is open.
    @Test func theDetailOfOneThatBecamePartOfAnotherIsThatOfTheOther() async throws {
        let projects = #"""
            {"projects":[{"id":"git:app","name":"app","also":["folder:old"]}],"others":[],"pairs":[],"suggestions":[]}
            """#
        let nothing = answer()
        let daemon = FakeDaemon { $0.answer(body: $0.path == "/v1/projects" ? projects : nothing) }
        defer { daemon.stop() }
        let numbers = try await ProjectNumbers(
            PacerClient(socket: daemon.socket), .init(id: "folder:old", account: nil, range: .all))
        #expect(numbers.project?.name == "app")
        #expect(daemon.questions.filter { $0.contains("project=git:app") }.count == 4)
    }

    /// The strip begins with the range, but with the first use for all time.
    @Test func theFirstCardOfAProjectNobodyUsedHasNoMean() throws {
        let now = try #require(ISO8601DateFormatter().date(from: "2026-10-15T12:00:00Z"))
        let none = ProjectNumbers.summary(days: [], models: 0, sessions: 0, since: nil, now: now)
        #expect(none.stats.map(\.value) == ["0", "0", "–"])
        #expect(none.activity == .empty)
        let inAWeek = ProjectNumbers.summary(days: [], models: 0, sessions: 0, since: "2026-10-09", now: now)
        #expect(inAWeek.activity != .empty)
    }
}
