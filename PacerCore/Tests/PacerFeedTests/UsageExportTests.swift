import Foundation
import PacerClient
import PacerCore
import PacerTestSandbox
import Testing
@testable import PacerFeed

/// The files of File → Export. Their columns are those of Pacer 0.9: people have sheets on them.
@Suite struct UsageExportTests {
    /// What the daemon answers to each question, by how its path begins; the whole first.
    private func saved(_ export: UsageExport, of account: String? = nil, over old: String? = nil,
                       _ answer: @escaping @Sendable (String) -> String) async throws -> (String, Set<String>) {
        let file = URL(filePath: FakeDaemon.place()).appendingPathExtension("csv")
        try old.map { try Data($0.utf8).write(to: file) }
        let (_, asked) = try await Said.asking(answer) { try await export.save(to: file, of: account, from: $0) }
        return (try String(contentsOf: file, encoding: .utf8), asked)
    }

    @Test func aRowForEachModelOfEachDayAsTheDaemonRecordedThem() async throws {
        let days = try Recorded.text("usage-of-days-by-model.json")
        let (text, _) = try await saved(.dailyByModel) { path in
            path.contains("grain=day") && path.contains("to=") ? Said.usage([]) : path.contains("grain=day") ? days
                : Said.usage([Said.row([:], usd: 1)])
        }
        let lines = text.split(separator: "\n", omittingEmptySubsequences: false)
        #expect(lines.prefix(3) == [
            "date,model,input_tokens,output_tokens,cache_read_tokens,cache_creation_5m_tokens,cache_creation_1h_tokens,total_cost_usd",
            "2026-09-28,claude-opus-5-5,1200,3400,90000,1000,20000,0.255800",
            "2026-10-01,claude-haiku-4-5-20251001,300,150,0,0,0,0.001050",
        ])
        // Nobody knows its price, which is not 0.
        #expect(lines.contains("2026-10-13,claude-model-without-a-price,100,200,300,0,0,"))
        #expect(lines.count == 12 && lines.last == "")
    }

    @Test func theDaysAreAskedForAYearAtATimeAndOfTheAccountThatIsShown() async throws {
        let (text, asked) = try await saved(.dailyTotals, of: "acme") { path in
            if path.contains("grain=all") {
                return Said.usage([Said.row([:])]).replacingOccurrences(of: "2026-12-18T14", with: "2024-07-01T14")
            }
            let year = ["2024", "2025"].first { path.contains("from=\($0)-01-01&to=\($0)-12-31") } ?? "2026"
            return Said.usage([Said.row(["date": "\(year)-08-01"], usd: 2)])
        }
        let thisYear = Calendar.pacerGregorian.component(.year, from: PacerClock.now)
        #expect(asked.count == 1 + thisYear - 2023)
        #expect(asked.allSatisfy { $0.contains("account=acme") })
        #expect(asked.contains("/v1/usage?from=\(thisYear)-01-01&grain=day&account=acme"))
        #expect(text.hasPrefix("""
        date,input_tokens,output_tokens,cache_read_tokens,cache_creation_5m_tokens,cache_creation_1h_tokens,total_cost_usd
        2024-08-01,0,10,90,0,0,2.000000
        2025-08-01,0,10,90,0,0,2.000000
        2026-08-01,0,10,90,0,0,2.000000

        """))
    }

    @Test func aRowForEachProjectByItsFolder() async throws {
        let projects = """
        [{"id":"b","name":"shop","path":"/work/globex, inc/shop"},{"id":"a","name":"api","path":"/work/acme/api"},
        {"id":"c","name":"elsewhere","repository":"github.com/acme/elsewhere"}]
        """
        let rows = [Said.row(["project": "b"], usd: 3, sessions: 4), Said.row(["project": "c"], usd: nil, unpriced: 1),
                    Said.row([:]), Said.row(["project": "a"])]
        let (text, _) = try await saved(.projectTotals) { _ in Said.usage(rows, projects: projects) }
        #expect(text == """
        project_path,input_tokens,output_tokens,cache_read_tokens,sessions,last_seen,total_cost_usd
        (unknown),0,10,90,1,2026-12-18T15:30:00Z,1.000000
        /work/acme/api,0,10,90,1,2026-12-18T15:30:00Z,1.000000
        "/work/globex, inc/shop",0,10,90,4,2026-12-18T15:30:00Z,3.000000
        github.com/acme/elsewhere,0,10,90,1,2026-12-18T15:30:00Z,

        """)
    }

    @Test func nothingUsedIsAFileWithItsColumns() async throws {
        let (text, _) = try await saved(.dailyTotals, over: "what was there\nbefore\n") { _ in Said.usage([]) }
        #expect(text == """
        date,input_tokens,output_tokens,cache_read_tokens,cache_creation_5m_tokens,cache_creation_1h_tokens,total_cost_usd

        """)
    }

    @Test func theOldFileStaysWhenTheDaemonGoesAway() async throws {
        let file = URL(filePath: FakeDaemon.place()).appendingPathExtension("csv")
        try Data("of last week\n".utf8).write(to: file)
        let daemon = FakeDaemon { request in
            guard request.path.contains("grain=day") else { return request.answer(body: Said.usage([Said.row([:])])) }
            request.send("HTTP/1.1 200 OK\r\n\r\n{\"generatedAt\":\"2026-12-18T20:00:00Z\",\"rows\":[")
            request.hangUp()
        }
        defer { daemon.stop() }
        await #expect(throws: PacerClientError.brokenOff) {
            try await UsageExport.dailyTotals.save(to: file, of: nil, from: PacerClient(socket: daemon.socket))
        }
        #expect(try String(contentsOf: file, encoding: .utf8) == "of last week\n")
    }
}
