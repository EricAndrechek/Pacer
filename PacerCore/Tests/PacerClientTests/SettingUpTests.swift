import Foundation
@testable import PacerClient
import PacerTestSandbox
import Testing

/// What people set up: the recorded answers of the Rust tests, and what is sent to change it.
@Suite struct SettingUpTests {
    private static let screens = URL(filePath: #filePath)
        .appending(path: "../../../../core/crates/pacer/tests/screens").standardizedFileURL

    private func client(of file: String) throws -> (PacerClient, FakeDaemon) {
        let body = try String(contentsOf: Self.screens.appending(path: file), encoding: .utf8)
        let daemon = FakeDaemon { $0.answer(body: body) }
        return (PacerClient(socket: daemon.socket), daemon)
    }

    @Test func aNameInOneText() {
        let one = SettingName(key: "alerts.muted_until/claude-code/anthropic%2Facme%251/week")
        #expect(one == .alertsMutedUntil(agent: "claude-code", account: "anthropic/acme%1", limit: "week"))
        // Where nobody knows whose the limit is.
        #expect(SettingName(key: "alerts.muted_until/claude-code//week")?.about == ["claude-code", "", "week"])
        #expect(SettingName(key: "alerts.on") == .alertsOn)
        #expect(SettingName(key: "") == nil && SettingName(key: "alerts.on/%z") == nil)
    }

    @Test func allOfThem() async throws {
        let (client, daemon) = try client(of: "settings.json")
        defer { daemon.stop() }
        let settings = try await client.settings()
        #expect(daemon.questions == ["/v1/settings"])
        #expect(settings[.alertsOn]?.value == true)
        #expect(settings[.alertDayCost]?.value == ["on": false, "usd": 50])
        // Nobody said anything, and no rule is the same for everybody.
        #expect(settings[.updateAutomatic]?.value == nil)
        // What was said cannot be used, so what holds without it does.
        #expect(settings[.alertDaySummary]?.problem == "hour is not a whole number")
        #expect(settings[.alertDaySummary]?.value?["hour"]?.number == 21)
        #expect(settings.named("alert.rule").first?.name == .alertRule("r1"))
        #expect(settings[.alertLimit(agent: "claude-code", limit: "seven_day")]?.value?["at"] == [75, 90])
    }

    @Test func theProjects() async throws {
        let (client, daemon) = try client(of: "projects.json")
        defer { daemon.stop() }
        let answer = try await client.projects()
        #expect(daemon.questions == ["/v1/projects"])
        let site = try #require(answer.projects.first)
        #expect(site.name == "site")
        #expect(site.hex == "#2f80ed")
        #expect(site.budget?.dayUSD == 1.5)
        #expect(site.budget?.usedInWeekUSD == 0.560517)
        #expect(answer.projects.map(\.state) == ["repository", "gone"])
        #expect(answer.pairs.first?.one == false)
        #expect(answer.suggestions.isEmpty)
        #expect(answer.others.isEmpty)
    }

    @Test func theProjectsInAFolder() async throws {
        let (client, daemon) = try client(of: "projects-in-a-folder.json")
        defer { daemon.stop() }
        let answer = try await client.projects(inside: "/work/*/site")
        #expect(daemon.questions == ["/v1/projects?inside=/work/%2A/site"])
        #expect(answer.projects.map(\.name) == ["site"])
    }

    @Test func whereInAProject() async throws {
        let (client, daemon) = try client(of: "usage-of-subfolders.json")
        defer { daemon.stop() }
        let answer = try await client.usage(UsageQuestion(by: [.subfolder, .project]))
        #expect(daemon.questions == ["/v1/usage?grain=all&by=subfolder,project"])
        let site = answer.rows.filter { $0.project == "folder:w1:/work/acme/site" }
        #expect(site.map(\.subfolder) == ["", "docs"])
        #expect(answer.subfolders?.first { $0.id == "" }?.path != nil)
    }

    @Test func theCollections() async throws {
        let (client, daemon) = try client(of: "collections.json")
        defer { daemon.stop() }
        let answer = try await client.collections()
        #expect(daemon.questions == ["/v1/collections"])
        // The highest `order` first, as the app and `pacer config` list them.
        #expect(answer.collections.map(\.name) == ["Acme", "Work"])
        #expect(answer.collections.last?.holds == ["folder:w1:/work/globex/api"])
        #expect(answer.collections.last?.folders == ["/work/*/api"])
    }

    /// As the Rust tests ask for it: `questions.json`.
    @Test func eachNameIsItsPath() throws {
        let file = Self.screens.appending(path: "questions.json")
        let asked = try JSONDecoder().decode([String: String].self, from: Data(contentsOf: file))
        #expect(SettingName.alertRule("r1").path == asked["setting.json"])
        #expect(SettingName.alertLimit(agent: "claude-code", limit: "five_hour|Large|").path == asked["setting-nobody-said.json"])
        #expect(SettingName.projectBudget("git:github.com/acme/app").path == "/v1/settings/project.budget/git:github.com%2Facme%2Fapp")
        #expect(SettingName.projectColor("folder:w:/w/a b%é").path == "/v1/settings/project.color/folder:w:%2Fw%2Fa%20b%25%C3%A9")
        #expect(SettingName.alertsMutedUntil(agent: "claude-code", account: nil, limit: "week").path
            == "/v1/settings/alerts.muted_until/claude-code//week")
    }

    @Test func aChangeKeepsTheFieldsItDoesNotKnow() async throws {
        let before = #"{"name":"project.budget","about":["p"],"here":false,"value":{"on":false,"day_usd":12.5,"mood":{"a":[1,null,"x"]}}}"#
        let daemon = FakeDaemon { request in
            request.answer(body: request.method == "GET" ? before
                : #"{"name":"project.budget","about":["p"],"here":false,"value":\#(request.body)}"#)
        }
        defer { daemon.stop() }
        let after = try await PacerClient(socket: daemon.socket).change(.projectBudget("p")) {
            $0["on"] = true
            $0["week_usd"] = 80
        }
        #expect(daemon.changes == [
            #"PUT /v1/settings/project.budget/p {"day_usd":12.5,"mood":{"a":[1,null,"x"]},"on":true,"week_usd":80}"#,
        ])
        #expect(after.value?["week_usd"] == 80)
    }

    @Test func oneThatWasNeverSaidBeginsWithNothing() async throws {
        let daemon = FakeDaemon { $0.answer(body: #"{"name":"project.color","about":["p"],"here":false}"#) }
        defer { daemon.stop() }
        try await PacerClient(socket: daemon.socket).change(.projectColor("p")) { $0["hex"] = "#2f80ed" }
        #expect(daemon.changes == [##"PUT /v1/settings/project.color/p {"hex":"#2f80ed"}"##])
    }

    @Test func yesAndNoAndMoments() async throws {
        let daemon = FakeDaemon { $0.answer(body: #"{"name":"alerts.on","here":true}"#) }
        defer { daemon.stop() }
        let client = PacerClient(socket: daemon.socket)
        try await client.set(.alertsOn, to: true)
        try await client.set(.alertsMutedUntil(agent: "claude-code", account: "a1", limit: "week"), to: .number(1_766_300_000_000))
        try await client.remove(.alertsOn)
        #expect(daemon.changes == [
            "PUT /v1/settings/alerts.on true",
            "PUT /v1/settings/alerts.muted_until/claude-code/a1/week 1766300000000",
            "DELETE /v1/settings/alerts.on",
        ])
    }

    @Test func whatWasRefusedIsSaidInItsWords() async throws {
        let daemon = FakeDaemon { $0.answer("400 Bad Request", body: "hex is not a color, as #2f80ed\n") }
        defer { daemon.stop() }
        let error = await #expect(throws: PacerClientError.self) {
            try await PacerClient(socket: daemon.socket).set(.projectColor("p"), to: ["hex": "blue"])
        }
        #expect(error?.whyNotSaved == "Not saved: hex is not a color, as #2f80ed")
    }

    /// A daemon that is busy made no change, so it is asked again.
    @Test func aBusyOneIsToldAgain() async throws {
        let daemon = FakeDaemon { request in
            if request.number == 0 { request.answer("503 Service Unavailable", "Retry-After: 0\r\n", body: "busy") }
            else { request.answer(body: #"{"name":"alerts.on","here":true,"value":false}"#) }
        }
        defer { daemon.stop() }
        let setting = try await PacerClient(socket: daemon.socket).set(.alertsOn, to: false)
        #expect(daemon.changes.count == 2)
        #expect(setting.value == false)
    }
}
