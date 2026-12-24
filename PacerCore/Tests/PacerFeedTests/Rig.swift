import Foundation
@testable import PacerClient
import PacerCore
import PacerTestSandbox
import Synchronization
@testable import PacerFeed

/// A feed on a daemon, a gate and displays that the test controls.
@MainActor
final class Rig {
    let daemon: FakeDaemon
    let changes: Changes
    let gate: ViewRefreshGate
    let feed: CoreFeed
    private let displays: Displays

    /// What the daemon says on its stream, to everyone who listens.
    final class Changes: Sendable {
        private let open = Mutex<[FakeDaemon.Request]>([])
        private let revision = Mutex(0)

        func listen(_ request: FakeDaemon.Request) {
            request.send("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
            open.withLock { $0.append(request) }
            request.waitForTheEnd()
        }

        /// How many ever came, also those that are gone.
        var listeners: Int { open.withLock { $0.count } }

        func hangUp() { open.withLock { $0 }.forEach { $0.hangUp() } }

        func say(_ topics: String...) {
            let revision = revision.withLock { $0 += 1; return $0 }
            let named = topics.map { "\"\($0)\"" }.joined(separator: ",")
            for request in open.withLock({ $0 }) {
                request.send("event: changes\ndata: {\"revision\":\(revision),\"topics\":[\(named)]}\n\n")
            }
        }
    }

    private final class Displays {
        var asleep = false
    }

    static let engine = CoreFeed.Engine.answering(EngineBuild(version: "1.2.3", build: 7))

    /// `answer` is to everything that is not the stream or the version. `keepsAnswers` false asks
    /// the daemon each time, as the app did before `AnswerMemo`.
    init(patience: Duration = .seconds(60), keepsAnswers: Bool = true,
         _ answer: @escaping @Sendable (FakeDaemon.Request) -> Void = { _ in }) {
        let changes = Changes()
        let displays = Displays()
        daemon = FakeDaemon { request in
            switch request.path {
            case let path where path.hasPrefix("/v1/changes"): changes.listen(request)
            case "/": request.answer(body: #"{"name":"pacer","version":"1.2.3","build":7,"schemaVersion":1}"#)
            default: answer(request)
            }
        }
        gate = ViewRefreshGate(allDisplaysAsleep: { displays.asleep }, screenLocked: { false }, log: { _ in })
        let client = keepsAnswers ? PacerClient(socket: daemon.socket) : PacerClient(socket: daemon.socket, memo: nil)
        feed = CoreFeed(client: client, gate: gate, patience: patience)
        self.changes = changes
        self.displays = displays
    }

    func start() async {
        feed.start()
        _ = await until { self.feed.engine == Self.engine }
    }

    func sleep() {
        displays.asleep = true
        gate.displaysReported(asleep: true)
    }

    func wake() {
        displays.asleep = false
        gate.displaysReported(asleep: false)
    }
}

/// Waits until `true`, and gives up after a time that a loaded Mac still keeps.
@MainActor
func until(_ what: () -> Bool) async -> Bool {
    for _ in 0..<1500 {
        if what() { return true }
        try? await Task.sleep(for: .milliseconds(20))
    }
    return what()
}

/// For what must not happen: long enough for it to have happened.
@MainActor
func aMoment() async {
    try? await Task.sleep(for: .milliseconds(300))
}
