import Foundation
import PacerClient
import PacerCore
@testable import PacerFeed
import PacerTestSandbox
import Testing

/// What people set up about projects: what their windows show of it, and what is said to the
/// daemon when they change it.
@Suite struct ProjectSetUpTests {
    /// Says what is in `answers`, and of every setting that was never said.
    private func daemon(_ answers: [String: String] = [:]) -> FakeDaemon {
        FakeDaemon { request in
            request.answer(body: answers[request.path] ?? #"{"name":"project.color","about":["p"],"here":false}"#)
        }
    }

    // MARK: Which are one

    private static let projects = #"""
        {"projects":[
          {"id":"git:app","name":"app","path":"/w/app","state":"repository","also":["folder:old","folder:tree"]},
          {"id":"folder:a","name":"a","path":"/w/a","state":"gone"},
          {"id":"folder:b","name":"b","path":"/w/b","state":"plain"},
          {"id":"git:far","name":"far","repository":"https://example.com/far"}],
         "others":[{"id":"folder:old","name":"old","path":"/w/old"},{"id":"folder:tree","name":"tree","path":"/w/tree"}],
         "pairs":[
          {"project":"folder:old","other":"git:app","one":true,"saidAt":"2026-10-14T00:00:00Z"},
          {"project":"folder:a","other":"folder:b","one":false,"saidAt":"2026-10-15T00:00:00Z"}],
         "suggestions":[{"project":"folder:a","other":"git:far","why":"They have the same name."}]}
        """#

    @Test func whatPeopleSaidIsApartFromWhatWasFound() throws {
        let joins = ProjectJoins(try Recorded.read(Self.projects))
        #expect(joins.joined.map(\.project.name) == ["old"])
        #expect(joins.joined.map(\.other.name) == ["app"])
        #expect(joins.joined.map(\.project.place) == ["/w/old"])
        #expect(joins.found.map(\.project.name) == ["tree"])
        #expect(joins.found.map(\.other.place) == ["/w/app"])
        #expect(joins.apart.map(\.other.name) == ["b"])
        #expect(joins.suggestions.map(\.why) == ["They have the same name."])
        #expect(joins.suggestions.map(\.pair.other.place) == ["https://example.com/far"])
    }

    @Test func thoseToPickFromAreTheLastUsedFirstAndThoseThatAreGoneBeforeThem() throws {
        let used: Usage = try Recorded.read(#"""
            {"generatedAt":"2026-10-15T20:00:00Z","rows":[
             {"project":"folder:b","lastAt":"2026-10-15T00:00:00Z","requests":1,"sessions":1,"input":0,"output":0,
              "cacheRead":0,"cacheCreation5m":0,"cacheCreation1h":0,"unpriced":0}]}
            """#)
        let choices = ProjectChoices(projects: try Recorded.read(Self.projects), used: used.rows)
        #expect(choices.all.map(\.name) == ["b", "a", "app", "far"])
        #expect(choices.sources(for: "folder:b").map(\.name) == ["a", "app", "far"])
        #expect(choices.sources(for: "git:app").map(\.name) == ["a", "b", "far"])
        #expect(choices.sources(for: "git:app", matching: "EXAMPLE").map(\.name) == ["far"])
        #expect(choices["git:app"]?.ids == ["git:app", "folder:old", "folder:tree"])
    }

    @Test func oneOfAnotherAndTwoOfTheirOwnAndNothingSaid() async throws {
        let daemon = daemon()
        defer { daemon.stop() }
        let client = PacerClient(socket: daemon.socket)
        try await client.join("folder:a", to: "git:far")
        try await client.keepApart("folder:a", "git:far")
        try await client.forget(.init(project: .init(id: "folder:a", name: "a", place: nil),
                                      other: .init(id: "git:far", name: "far", place: nil)))
        #expect(daemon.changes == [
            #"PUT /v1/settings/project.pair/folder:a/git:far {"one":true,"other":"git:far","project":"folder:a"}"#,
            #"PUT /v1/settings/project.pair/folder:a/git:far {"one":false,"other":"git:far","project":"folder:a"}"#,
            "DELETE /v1/settings/project.pair/folder:a/git:far",
        ])
    }

    // MARK: What one may cost

    @Test func aBudgetIsSaidWholeAndOneWithoutALimitIsNone() async throws {
        let daemon = daemon()
        defer { daemon.stop() }
        let client = PacerClient(socket: daemon.socket)
        try await client.setBudget(BudgetDraft(on: true, dayUSD: 20), of: "p")
        try await client.setBudget(BudgetDraft(on: true), of: "p")
        #expect(daemon.changes == [
            #"PUT /v1/settings/project.budget/p {"day_usd":20,"on":true}"#,
            "DELETE /v1/settings/project.budget/p",
        ])
    }

    // MARK: Collections

    private static let collections = #"""
        {"collections":[
          {"id":"c1","name":"Work","order":1,"projects":["p1"],"inside":["c2"],"folders":["/w/*/api"],"except":["p9"],"holds":["p1","p2","p3"]},
          {"id":"c2","name":"Acme","hex":"#2f80ed","order":4,"projects":["p2"],"inside":[],"folders":[],"except":[],"holds":["p2"]}]}
        """#

    private func said(_ change: (PacerClient) async throws -> Void) async throws -> [String] {
        let daemon = daemon(["/v1/collections": Self.collections])
        defer { daemon.stop() }
        try await change(PacerClient(socket: daemon.socket))
        return daemon.changes
    }

    private func collection(_ id: String) throws -> Collections.Collection {
        let all: Collections = try Recorded.read(Self.collections)
        return try #require(all[id])
    }

    @Test func aNewOneIsFirstAndItsFoldersAreWholePaths() async throws {
        var draft = CollectionDraft()
        draft.name = " Mine "
        draft.projects = ["p1"]
        draft.folders = ["~/Code", "  ", "/w/**/web-*"]
        let said = try await said { [draft] in try await $0.save(draft) }
        let home = NSHomeDirectory()
        #expect(said == [
            #"PUT /v1/settings/collection/\#(draft.id) {"except":[],"inside":[],"name":"Mine","order":0,"projects":["p1"]}"#,
            #"PUT /v1/settings/collection.folders/\#(draft.id) {"folders":["\#(home)/Code","/w/**/web-*"]}"#,
        ])
    }

    /// And its folders are not said again where they are the same.
    @Test func aNewNameKeepsItsPlaceAndItsColour() async throws {
        let work = try collection("c1")
        var draft = CollectionDraft(work)
        draft.name = "Job"
        let said = try await said { [draft] in try await $0.save(draft) }
        let hex = try #require(work.madeHex)
        #expect(said == [
            #"PUT /v1/settings/collection/c1 {"except":["p9"],"hex":"\#(hex)","inside":["c2"],"name":"Job","order":1,"projects":["p1"]}"#,
        ])
    }

    @Test func aDeletedOneIsInNoOtherAnyMore() async throws {
        #expect(try await said { try await $0.removeCollection("c2") } == [
            #"PUT /v1/settings/collection/c1 {"inside":[]}"#,
            "DELETE /v1/settings/collection/c2",
        ])
        #expect(try await said { try await $0.removeCollection("c1") } == [
            "DELETE /v1/settings/collection.folders/c1",
            "DELETE /v1/settings/collection/c1",
        ])
    }

    @Test func aProjectThatAFolderPutsInIsTakenOutAsAnException() async throws {
        #expect(try await said { try await $0.add("p9", toCollection: "c1") } == [
            #"PUT /v1/settings/collection/c1 {"except":[],"projects":["p1","p9"]}"#,
        ])
        // The daemon here holds it whatever is said, as one whose folder is in a rule.
        #expect(try await said { try await $0.take("p3", outOfCollection: "c1") } == [
            #"PUT /v1/settings/collection/c1 {"projects":["p1"]}"#,
            #"PUT /v1/settings/collection/c1 {"except":["p9","p3"]}"#,
        ])
    }

    @Test func aProjectIsInByAnyOfItsNames() throws {
        let app = try #require(ProjectChoices(projects: try Recorded.read(Self.projects), used: [])["git:app"])
        var draft = CollectionDraft()
        draft.projects = ["folder:old", "p1"]
        #expect(draft.has(app))
        draft.toggle(app)
        #expect(draft.projects == ["p1"])
        draft.except = ["folder:tree"]
        draft.toggle(app)
        #expect(draft.projects == ["p1", "git:app"])
        #expect(draft.except.isEmpty)
    }

    @Test func whatAFolderWouldPutIn() async throws {
        let daemon = daemon(["/v1/projects?inside=/w/%2A": Self.projects])
        defer { daemon.stop() }
        let client = PacerClient(socket: daemon.socket)
        #expect(try await FolderMatches(client, " /w/* ").names == ["a", "app", "b", "far"])
        #expect(try await FolderMatches(client, " ").names.isEmpty)
        #expect(daemon.questions.count == 1)
    }
}
