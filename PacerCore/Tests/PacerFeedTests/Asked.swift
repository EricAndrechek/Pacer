import Foundation
import PacerClient
import PacerTestSandbox

/// What a screen makes of the answers that a test says, and what it asked for.
struct Asked<Value> {
    let value: Value
    let questions: [String]

    init(_ answer: @escaping @Sendable (FakeDaemon.Request) -> Void,
         _ ask: (PacerClient) async throws -> Value) async throws {
        let daemon = FakeDaemon(answer)
        defer { daemon.stop() }
        value = try await ask(PacerClient(socket: daemon.socket))
        questions = daemon.questions
    }
}

/// Answers as short as a test can write them.
enum Say {
    static let calendar = {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(identifier: "UTC")!
        return calendar
    }()

    /// Of October 2026: `at("15 20:00")`.
    static func at(_ dayAndTime: String) -> Date { try! Date(iso(dayAndTime), strategy: .iso8601) }
    /// "15 20:00", or "15 20:00:07" where the seconds matter.
    static func iso(_ dayAndTime: String) -> String {
        let seconds = dayAndTime.count(where: { $0 == ":" }) == 2 ? "" : ":00"
        return "2026-10-\(dayAndTime.replacingOccurrences(of: " ", with: "T"))\(seconds)Z"
    }

    static func usage(_ rows: [String], more: String = "") -> String {
        #"{"generatedAt":"2026-10-15T20:00:00Z","rows":[\#(rows.joined(separator: ","))]\#(more)}"#
    }

    /// `what` has the row's own fields, as `"model":"claude-opus-5-5"`. Its cost is all output.
    static func row(_ what: String, requests: Int = 1, output: Int = 1000, cost: Double? = 1) -> String {
        let cost = cost.map {
            #""costUSD":\#($0),"cost":{"input":0,"output":\#($0),"cacheRead":0,"cacheCreation5m":0,"cacheCreation1h":0},"unpriced":0"#
        } ?? #""unpriced":\#(requests)"#
        return """
        {\(what),"requests":\(requests),"sessions":1,"input":0,"output":\(output),"cacheRead":0,
        "cacheCreation5m":0,"cacheCreation1h":0,\(cost)}
        """
    }

    /// An account. The first of a list is logged in. `more` has fields of some, by name:
    /// `["Acme": #","overageUsd":12"#]`.
    static func accounts(_ names: [String], lastUsed: String = "15 19:00", more: [String: String] = [:]) -> String {
        let accounts = names.enumerated().map { number, name in
            """
            {"id":"\(name.lowercased())","label":"\(name)","displayName":"\(name)","isActive":\(number == 0),
            "unattributed":\(name == "Unattributed"),"lastSeenAt":"\(iso(lastUsed))","plan":"Max 5x",
            "usage":{"costUSD":1,"input":1,"output":1,"cacheRead":1,"cacheCreation5m":1,"cacheCreation1h":1}\(more[name] ?? "")}
            """
        }
        let active = names.first.map { #""activeAccountId":"\#($0.lowercased())","# } ?? ""
        return #"{"generatedAt":"2026-10-15T20:00:00Z",\#(active)"accounts":[\#(accounts.joined(separator: ","))]}"#
    }
}
