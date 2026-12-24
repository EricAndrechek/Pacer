import Foundation
@testable import PacerClient
import PacerTestSandbox
import Testing

/// The answers that the Rust tests check, read here by path: one set of files for both languages,
/// so a field that is renamed there fails here.
@Suite struct RecordedAnswerTests {
    private static let core = URL(filePath: #filePath)
        .appending(path: "../../../../core").standardizedFileURL
    private static let api = core.appending(path: "testdata/api")
    private static let screens = core.appending(path: "crates/pacer/tests/screens")

    /// A client of a daemon that answers with `file`, as the daemon would.
    private func client(of file: URL) throws -> (PacerClient, FakeDaemon) {
        let body = try String(contentsOf: file, encoding: .utf8)
        let daemon = FakeDaemon { $0.answer(body: body) }
        return (PacerClient(socket: daemon.socket), daemon)
    }

    @Test func howThingsAre() async throws {
        let (client, daemon) = try client(of: Self.api.appending(path: "snapshot.json"))
        defer { daemon.stop() }
        let now = try await client.snapshot()
        #expect(daemon.questions == ["/v1/snapshot"])
        #expect(now.generatedAt == date("2026-10-15T20:00:00Z"))
        #expect(now.limits.windows.map(\.identity).prefix(2) == ["five_hour", "seven_day"])
        #expect(now.limits.fiveHour?.usedPercent == 37)
        #expect(now.limits.fiveHour?.resetsAt == date("2026-10-15T21:00:00Z"))
        // As the server said it of the windows of one model.
        #expect(now.limits.scoped?.first?.isActive == false)
        #expect(now.limits.scoped?.first?.severity == "normal")
        #expect(now.cost.todayUSD > 0)
        #expect(now.session?.project == "site")
    }

    @Test func oneAccount() async throws {
        let (client, daemon) = try client(of: Self.api.appending(path: "snapshot-of-an-account.json"))
        defer { daemon.stop() }
        let now = try await client.snapshot(account: "bbbb")
        #expect(daemon.questions == ["/v1/snapshot?account=bbbb"])
        #expect(now.account?.hasPrefix("bbbb") == true)
    }

    @Test func theAccounts() async throws {
        let (client, daemon) = try client(of: Self.api.appending(path: "accounts.json"))
        defer { daemon.stop() }
        let answer = try await client.accounts()
        #expect(answer.parallelism == "sequential")
        let active = try #require(answer.accounts.first { $0.isActive })
        #expect(active.id == answer.activeAccountId)
        #expect(active.limits?.sevenDayPercent == 44)
        #expect(active.usage?.cacheCreation1h == 105_000)
        #expect(active.activeSessions == 1)
        // Nobody else used it, and nothing was spent over the plan, or an engine does not say.
        #expect(active.clients == [])
        #expect(active.overageUsd == nil && active.overageAt == nil)
    }

    @Test func theSessions() async throws {
        let (client, daemon) = try client(of: Self.api.appending(path: "sessions.json"))
        defer { daemon.stop() }
        let answer = try await client.sessions(within: 3600, account: "unattributed")
        #expect(daemon.questions == ["/v1/sessions?within=3600&account=unattributed"])
        #expect(answer.sessions.first?.id == "s-busy")
        #expect(answer.sessions.first?.activity == "active")
    }

    @Test func oneSession() async throws {
        let (client, daemon) = try client(of: Self.api.appending(path: "session.json"))
        defer { daemon.stop() }
        let session = try await client.session(id: "s-busy")
        #expect(session?.models == ["claude-opus-5-5", "claude-fable-5-1"])
    }

    /// Every question of the Rust tests, as this client puts it.
    private static let questions: [String: UsageQuestion] = [
        "usage-of-days-by-model.json": UsageQuestion(grain: .day, by: [.model]),
        "usage-of-hours.json": UsageQuestion(from: .day("2026-10-15"), to: .day("2026-10-15"), grain: .hour),
        "usage-of-sessions.json": UsageQuestion(from: .day("2026-10-09"), by: [.session]),
        "usage-of-projects.json": UsageQuestion(by: [.project, .folder]),
        "usage-of-accounts-today.json": UsageQuestion(from: .day("2026-10-15"), by: [.account]),
        "usage-of-nothing.json": UsageQuestion(from: .day("2020-01-01"), to: .day("2020-01-31"), grain: .month, by: [.model]),
        "usage-of-subfolders.json": UsageQuestion(by: [.subfolder, .project]),
    ]

    @Test func eachQuestionAboutUse() async throws {
        let asked = try JSONDecoder().decode([String: String].self, from: Data(contentsOf: Self.screens.appending(path: "questions.json")))
        // The forecasts are asked of in `whereTodayWillLikelyEnd`.
        #expect(Set(asked.keys.filter { $0.hasPrefix("usage-of") }) == Set(Self.questions.keys))
        for (file, question) in Self.questions {
            let (client, daemon) = try client(of: Self.screens.appending(path: file))
            defer { daemon.stop() }
            let answer = try await client.usage(question)
            #expect(parts(daemon.questions[0]) == parts(asked[file] ?? "").union(["grain=\(question.grain.rawValue)"]), "\(file)")
            #expect(answer.rows.isEmpty == (file == "usage-of-nothing.json"), "\(file)")
        }
    }

    @Test func aRowOfUse() async throws {
        let (client, daemon) = try client(of: Self.screens.appending(path: "usage-of-days-by-model.json"))
        defer { daemon.stop() }
        let row = try #require(try await client.usage(UsageQuestion()).rows.first)
        #expect(row.date == "2026-09-28")
        #expect(row.model == "claude-opus-5-5")
        #expect(row.tokens == 1200 + 3400 + 90_000 + 1000 + 20_000)
        #expect(row.costUSD == 0.2558)
        #expect(row.cost?.cacheCreation1h == 0.16)
    }

    @Test func theNamesOfWhatWasUsed() async throws {
        let (client, daemon) = try client(of: Self.screens.appending(path: "usage-of-sessions.json"))
        defer { daemon.stop() }
        let answer = try await client.usage(UsageQuestion())
        #expect(answer.projects?.first?.name == "site")
        #expect(answer.sessions?.first?.id == "s-busy")
    }

    @Test func theLimitsOfEveryAccount() async throws {
        let (client, daemon) = try client(of: Self.screens.appending(path: "limits.json"))
        defer { daemon.stop() }
        let answer = try await client.limits()
        #expect(daemon.questions == ["/v1/limits"])
        #expect(answer.accounts.map(\.limits.windows.count) == [3, 2])
        #expect(answer.accounts.first?.account?.hasPrefix("aaaa") == true)
        #expect(answer.accounts.first?.limits.sevenDay?.lengthSeconds == 604_800)
        // The second account's week fell to zero mid-cycle; nothing else did.
        #expect(answer.accounts.last?.limits.sevenDay?.resetEarlyAt == date("2026-10-15T19:00:00Z"))
        #expect(answer.accounts.first?.limits.windows.allSatisfy { $0.resetEarlyAt == nil } == true)
    }

    /// What an account has beside its limits: what it spent over the plan, and the programs on it.
    @Test func overThePlanAndTheProgramsOnAnAccount() async throws {
        let (client, daemon) = try client(of: Self.screens.appending(path: "accounts.json"))
        defer { daemon.stop() }
        let answer = try await client.accounts()
        #expect(daemon.questions == ["/v1/accounts"])
        let first = try #require(answer.accounts.first)
        #expect(first.overageUsd == 12.5)
        #expect(first.overageAt == date("2026-10-15T19:55:00Z"))
        #expect(first.clients?.map(\.app) == ["claude-code"])
        #expect(first.clients?.first?.lastAt == date("2026-10-15T19:58:00Z"))
        #expect(answer.accounts.dropFirst().allSatisfy { $0.overageUsd == nil && $0.clients == [] })
    }

    @Test func theReadings() async throws {
        let (client, daemon) = try client(of: Self.screens.appending(path: "readings-of-a-window.json"))
        defer { daemon.stop() }
        let answer = try await client.readings(
            ReadingsQuestion(from: .day("2026-10-15"), account: "bbbb", windows: ["seven_day"]))
        #expect(daemon.questions == ["/v1/limits/readings?from=2026-10-15&account=bbbb&window=seven_day"])
        // Read at 30%, fallen to zero mid-cycle, and climbing again.
        #expect(answer.readings.map(\.usedPercent) == [30, 2, 1, 5.5])
        #expect(answer.windows.first?.lengthSeconds == 604_800)
    }

    /// Today's cost at midnight, said with its range and its record; and of an account whose days
    /// are still being read, only why not.
    @Test func whereTodayWillLikelyEnd() async throws {
        let (asker, daemon) = try client(of: Self.screens.appending(path: "usage-forecast.json"))
        defer { daemon.stop() }
        let said = try await asker.usageForecast()
        #expect(daemon.questions == ["/v1/usage/forecast"])
        #expect(said.atMidnightUSD == 0.61 && said.lowUSD == 0.5 && said.highUSD == 0.88)
        #expect(said.typicalMissPercent == 18.3 && said.days == 16)
        #expect(said.endsAt == date("2026-10-16T00:00:00Z") && said.why == nil)
        let (other, building) = try client(of: Self.screens.appending(path: "usage-forecast-of-an-account.json"))
        defer { building.stop() }
        let unsaid = try await other.usageForecast(account: "bbbb")
        #expect(building.questions == ["/v1/usage/forecast?account=bbbb"])
        #expect(unsaid.atMidnightUSD == nil && unsaid.typicalMissPercent == nil && unsaid.why == "building")
        #expect(unsaid.costUSD == 0.034344)
    }

    /// Every token, under its account, in the order they are asked with; and each named by its
    /// fingerprint only.
    @Test func theTokens() async throws {
        let (client, daemon) = try client(of: Self.screens.appending(path: "tokens.json"))
        defer { daemon.stop() }
        let answer = try await client.tokens()
        #expect(daemon.questions == ["/v1/tokens"])
        #expect(answer.canAdd && answer.generatedAt == date("2026-10-15T20:00:00Z"))
        #expect(answer.tokens.map(\.source) == ["claude-code", "keychain", "desktop", "keychain", "imported", "unknown", "added", "claude-swap"])
        let unknown = try #require(answer.tokens.first)
        #expect(unknown.account == nil && unknown.lastAnswer == nil && !unknown.isRemovable && !unknown.isKept)
        let kept = answer.tokens[1]
        #expect(kept.fingerprint == "5d0e7a2c9b31" && kept.isKept && kept.isRemovable)
        #expect(kept.lastAnswer == "too-often" && kept.endsAt == date("2026-10-15T21:30:00Z"))
        #expect(kept.lastAskedAt == date("2026-10-15T19:57:00Z"))
        #expect(answer.tokens[2].plan == "Max 20x")
        let added = answer.tokens[6]
        #expect(added.lastAnswer == "signed-out" && added.nextAskAt == nil)
        #expect(answer.tokens.allSatisfy { $0.fingerprint.count == 12 })
        // `/v1/changes` tells of none, so each question is asked, and none is kept.
        #expect(!AnswerMemo.isTold("/v1/tokens"))
    }

    @Test func idsAreQuoted() {
        let question = UsageQuestion(from: .at(date("2026-10-15T19:00:00Z")), only: [.project: ["a&b c+d", "x"]])
        #expect(PacerClient.address("/v1/usage", question.parameters)
            == "/v1/usage?from=2026-10-15T19:00:00Z&grain=all&project=a%26b%20c%2Bd&project=x")
    }

    private func date(_ text: String) -> Date { try! Date(text, strategy: .iso8601) }
    private func parts(_ address: String) -> Set<String> {
        Set(address.split(separator: "?").last?.split(separator: "&").map(String.init) ?? [])
    }
}
