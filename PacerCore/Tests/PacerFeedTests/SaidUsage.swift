import Foundation
import PacerClient
import PacerCore
import PacerTestSandbox

/// `/v1/usage` in the daemon's words, of the few numbers that a test is about.
enum Said {
    static func usage(_ rows: [String], projects: String = "[]", sessions: String = "[]") -> String {
        """
        {"generatedAt":"2026-12-18T20:00:00Z","projects":\(projects),"sessions":\(sessions),
        "rows":[\(rows.joined(separator: ","))]}
        """
    }

    /// `of` is what it is by, as `"date": "2026-12-18"`. Half of the cost is output, half cache reads.
    static func row(_ of: [String: String], usd: Double? = 1, output: Int = 10, cacheRead: Int = 90,
                    sessions: Int = 1, unpriced: Int = 0) -> String {
        let names = of.sorted { $0.key < $1.key }.map { #""\#($0.key)":"\#($0.value)","# }.joined()
        let cost = usd.map {
            #""costUSD":\#($0),"cost":{"input":0,"output":\#($0 / 2),"cacheRead":\#($0 / 2),"cacheCreation5m":0,"cacheCreation1h":0},"#
        } ?? ""
        return """
        {\(names)\(cost)"requests":1,"sessions":\(sessions),"firstAt":"2026-12-18T14:00:00Z",
        "lastAt":"2026-12-18T15:30:00Z","input":0,"output":\(output),"cacheRead":\(cacheRead),
        "cacheCreation5m":0,"cacheCreation1h":0,"unpriced":\(unpriced)}
        """
    }

    /// Nine in the morning of a day here, wherever the test runs.
    static func morning(_ year: Int, _ month: Int, _ day: Int, hour: Int = 9) -> Date {
        Calendar.current.date(from: DateComponents(year: year, month: month, day: day, hour: hour)) ?? .distantPast
    }

    /// Asks a daemon that answers each question with what `answer` has for its path.
    static func asking<Value>(_ answer: @escaping @Sendable (String) -> String,
                              _ ask: (PacerClient) async throws -> Value) async throws -> (Value, Set<String>) {
        let daemon = FakeDaemon { $0.answer(body: answer($0.path)) }
        defer { daemon.stop() }
        return (try await ask(PacerClient(socket: daemon.socket)), Set(daemon.questions))
    }
}
