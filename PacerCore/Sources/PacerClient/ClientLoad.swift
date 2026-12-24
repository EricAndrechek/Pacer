import Foundation
import Synchronization

/// What was asked of the daemon: how much load the app puts on the engine, and how much it reads
/// itself. For measuring (`make render-live HOLD=…` prints it for each page); nothing in the app
/// goes by it.
///
/// Counted where it happens, so nothing can ask around it: a question when its answer came over
/// the socket, an answer's bytes when they are decoded, a change when the stream tells of one.
public final class PacerClientLoad: Sendable {
    public struct Count: Equatable, Sendable {
        /// Questions put to the daemon. One that is answered from `AnswerMemo` is none.
        public var questions = 0
        /// Bytes of the answers that came over the socket.
        public var received = 0
        /// Bytes that were decoded: each reader decodes an answer for itself, also a kept one.
        public var decoded = 0
        /// Events of the change stream.
        public var changes = 0

        public static func - (a: Count, b: Count) -> Count {
            Count(questions: a.questions - b.questions, received: a.received - b.received,
                  decoded: a.decoded - b.decoded, changes: a.changes - b.changes)
        }
    }

    /// Of every client of this process, unless one was made with its own (a test's).
    public static let ofThisProcess = PacerClientLoad()

    private let questions = Atomic<Int>(0)
    private let received = Atomic<Int>(0)
    private let decoded = Atomic<Int>(0)
    private let changes = Atomic<Int>(0)
    /// By the kind of question (`kind(of:)`): questions and their answers' bytes.
    private let routes = Mutex<[String: Route]>([:])

    /// What one address was asked, all its questions together.
    public struct Route: Equatable, Sendable {
        public var questions = 0
        public var received = 0

        public init(questions: Int = 0, received: Int = 0) {
            self.questions = questions
            self.received = received
        }
    }

    init() {}

    /// By the kind of question, as "/v1/usage?from&grain=day&by=model".
    public var byRoute: [String: Route] { routes.withLock { $0 } }

    /// An address without what is somebody's: of an account, a session, a project or a moment only
    /// that it was named. How it is cut up stays, as that is what makes a question large.
    static func kind(of address: String) -> String {
        guard let mark = address.firstIndex(of: "?") else { return address }
        var named: [String] = []
        for part in address[address.index(after: mark)...].split(separator: "&") {
            let name = String(part.prefix { $0 != "=" })
            let said = ["by", "grain"].contains(name) ? String(part) : name
            if !named.contains(said) { named.append(said) }
        }
        return address[..<mark] + "?" + named.joined(separator: "&")
    }

    public var now: Count {
        Count(questions: questions.load(ordering: .relaxed), received: received.load(ordering: .relaxed),
              decoded: decoded.load(ordering: .relaxed), changes: changes.load(ordering: .relaxed))
    }

    func asked(_ path: String, received bytes: Int) {
        questions.add(1, ordering: .relaxed)
        received.add(bytes, ordering: .relaxed)
        let route = Self.kind(of: path)
        routes.withLock {
            $0[route, default: Route()].questions += 1
            $0[route, default: Route()].received += bytes
        }
    }

    func decoded(_ bytes: Int) { decoded.add(bytes, ordering: .relaxed) }

    func changed() { changes.add(1, ordering: .relaxed) }
}
