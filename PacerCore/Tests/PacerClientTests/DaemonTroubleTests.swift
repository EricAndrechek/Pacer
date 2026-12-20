import Foundation
@testable import PacerClient
import PacerTestSandbox
import Testing

/// What the client does when the daemon is away, busy, replaced or gone in the middle.
@Suite struct DaemonTroubleTests {
    private let everything = #"{"generatedAt":"2026-10-15T20:00:00Z","accounts":[]}"#

    @Test func nobodyListens() async {
        let client = PacerClient(socket: FakeDaemon.place())
        await #expect(throws: PacerClientError.away) { try await client.accounts() }
        // A path that no socket can have.
        let long = PacerClient(socket: "/tmp/" + String(repeating: "x", count: 200))
        await #expect(throws: PacerClientError.away) { try await long.accounts() }
    }

    @Test func aBusyOneIsAskedAgain() async throws {
        let body = everything
        let daemon = FakeDaemon { request in
            if request.number == 0 { request.answer("503 Service Unavailable", "Retry-After: 0\r\n", body: "busy") }
            else { request.answer(body: body) }
        }
        _ = try await PacerClient(socket: daemon.socket).accounts()
        #expect(daemon.questions.count == 2)
    }

    @Test func oneThatStaysBusy() async {
        let daemon = FakeDaemon { $0.answer("503 Service Unavailable", "Retry-After: 0\r\n", body: "busy") }
        await #expect(throws: PacerClientError.busy) { try await PacerClient(socket: daemon.socket).accounts() }
        #expect(daemon.questions.count == 3)
    }

    @Test func itsSentenceIsKept() async {
        let daemon = FakeDaemon { $0.answer("400 Bad Request", body: "No such account: zzzz.\n") }
        await #expect(throws: PacerClientError.refused("No such account: zzzz.")) {
            try await PacerClient(socket: daemon.socket).snapshot(account: "zzzz")
        }
    }

    @Test func noSuchSession() async throws {
        let daemon = FakeDaemon { $0.answer("404 Not Found", body: "No such session.") }
        #expect(try await PacerClient(socket: daemon.socket).session(id: "s") == nil)
    }

    @Test func anAnswerBreaksOff() async {
        // With a length, in chunks, and without either, as the long ones have it.
        let heads = ["Content-Length: 500\r\n", "Transfer-Encoding: chunked\r\n", "Connection: close\r\n"]
        for head in heads {
            let daemon = FakeDaemon { request in
                let start = #"{"generatedAt":"2026-10-"#
                let body = head.contains("chunked") ? "40\r\n\(start)" : start
                request.send("HTTP/1.1 200 OK\r\n\(head)\r\n\(body)")
            }
            await #expect(throws: PacerClientError.brokenOff, "\(head)") {
                try await PacerClient(socket: daemon.socket).accounts()
            }
        }
    }

    @Test func chunksArePutTogether() async throws {
        let body = everything
        let daemon = FakeDaemon { request in
            request.send("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n")
            for piece in [body.prefix(7), body.dropFirst(7)] {
                request.send("\(String(piece.utf8.count, radix: 16))\r\n\(piece)\r\n")
            }
            request.send("0\r\n\r\n")
        }
        #expect(try await PacerClient(socket: daemon.socket).accounts().accounts.isEmpty)
    }

    @Test func anAnswerOfAnotherKind() async {
        let daemon = FakeDaemon { $0.answer(body: #"{"answer":42}"#) }
        await #expect(throws: PacerClientError.unreadable) { try await PacerClient(socket: daemon.socket).accounts() }
    }

    @Test func aFieldItDoesNotKnow() async throws {
        let daemon = FakeDaemon { $0.answer(body: #"{"generatedAt":"2026-10-15T20:00:00Z","accounts":[],"mood":{"good":true}}"#) }
        #expect(try await PacerClient(socket: daemon.socket).accounts().activeAccountId == nil)
    }

    /// The scope that was kept is of an account that went away, or of one that is not read yet.
    @Test func anAccountThatItDoesNotKnow() async {
        let daemon = FakeDaemon { $0.answer("400 Bad Request", body: "Unknown account \"acme-2\". Known: acme\n") }
        let client = PacerClient(socket: daemon.socket)
        await #expect(throws: PacerClientError.unknownAccount) { try await client.usage(UsageQuestion()) }
        // Nothing else that it refuses is taken for that.
        let other = FakeDaemon { $0.answer("400 Bad Request", body: "from is no day.\n") }
        await #expect(throws: PacerClientError.refused("from is no day.")) {
            try await PacerClient(socket: other.socket).usage(UsageQuestion())
        }
    }

    @Test func aCancelledQuestionHangsUp() async throws {
        let daemon = FakeDaemon { $0.waitForTheEnd() }
        let client = PacerClient(socket: daemon.socket)
        let question = Task { try await client.accounts() }
        #expect(await eventually { daemon.questions.count == 1 })
        question.cancel()
        await #expect(throws: CancellationError.self) { try await question.value }
        #expect(await eventually { daemon.ended.count.withLock { $0 } == 1 })
    }

    // MARK: - The stream

    private static let stream = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n"
    private static func event(_ revision: Int, _ topics: String...) -> String {
        "event: changes\ndata: {\"revision\":\(revision),\"topics\":[\(topics.map { "\"\($0)\"" }.joined(separator: ","))]}\n\n"
    }

    @Test func changesAreTold() async {
        let daemon = FakeDaemon { request in
            request.send(Self.stream + ": keepalive\n\n" + Self.event(1, "usage", "limits", "weather"))
            // Cut where it hurts, and one about nothing that this client knows.
            let next = Self.event(2, "weather") + Self.event(3, "projects")
            request.send(String(next.prefix(30)))
            request.send(String(next.dropFirst(30)))
            request.waitForTheEnd()
        }
        var told: [Change] = []
        for await change in PacerClient(socket: daemon.socket).changes() {
            told.append(change)
            if told.count == 3 { break }
        }
        #expect(told == [.connected, .changed([.usage, .limits]), .changed([.projects])])
        // Whoever stops listening hangs up.
        #expect(await eventually { daemon.ended.count.withLock { $0 } == 1 })
    }

    @Test func aDaemonIsReplaced() async {
        let place = FakeDaemon.place()
        let old = FakeDaemon(at: place) { request in
            request.send(Self.stream + Self.event(41, "usage"))
        }
        var new: FakeDaemon?
        var told: [Change] = []
        let pauses = Pauses()
        for await change in PacerClient(socket: place).changes(pause: pauses.pause) {
            told.append(change)
            if change == .away(.brokenOff), new == nil {
                old.stop()
                new = FakeDaemon(at: place) { request in
                    request.send(Self.stream + Self.event(5, "usage", "accounts"))
                    request.waitForTheEnd()
                }
            }
            if change == .changed([.usage, .accounts]) { break }
        }
        #expect(told.prefix(3) == [.connected, .changed([.usage]), .away(.brokenOff)])
        #expect(told.suffix(2) == [.connected, .changed([.usage, .accounts])])
        // It asks for what it missed, also of one that counts anew and does not know the number.
        #expect(new?.questions.first == "/v1/changes?since=41")
        _ = old
    }

    @Test func thePauseGrowsAndBeginsAnew() async {
        let place = FakeDaemon.place()
        let pauses = Pauses()
        var daemon: FakeDaemon?
        var aways = 0
        for await change in PacerClient(socket: place).changes(pause: pauses.pause) {
            guard case .away = change else { continue }
            aways += 1
            if aways == 3 {
                daemon = FakeDaemon(at: place) { $0.send(Self.stream + Self.event(1, "usage")) }
            }
            if aways >= 4, pauses.asked.contains(1), pauses.asked.drop(while: { $0 < 3 }).contains(1) { break }
        }
        #expect(pauses.asked.prefix(3) == [1, 2, 3])
        #expect(daemon != nil)
        let usual = (1...10).map(PacerClient.growing)
        #expect(usual[0] == .milliseconds(250) && usual[2] == .seconds(1) && usual[9] == .seconds(15))
    }
}

/// Pauses that are over at once, and how often each was asked for.
private final class Pauses: @unchecked Sendable {
    private let lock = NSLock()
    private var attempts: [Int] = []

    var asked: [Int] { lock.withLock { attempts } }
    var pause: @Sendable (Int) -> Duration {
        { attempt in
            self.lock.withLock { self.attempts.append(attempt) }
            return .milliseconds(20)
        }
    }
}

/// Waits until `true`, and gives up after a time that a loaded Mac still keeps.
func eventually(_ what: @Sendable () -> Bool) async -> Bool {
    for _ in 0..<500 {
        if what() { return true }
        try? await Task.sleep(for: .milliseconds(20))
    }
    return what()
}
