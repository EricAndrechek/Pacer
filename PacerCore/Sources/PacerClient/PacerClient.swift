import Foundation

/// Asks Pacer's daemon, `pacerd`, over its socket. `core/docs/api.md` says what it answers; the
/// types here have its names.
///
/// This module knows no view and no other part of Pacer. What people see is made of these answers
/// in the app and in PacerUI.
public struct PacerClient: Sendable {
    public let socket: String
    /// One answer for each question while nothing changed (`AnswerMemo`), shared by every copy of
    /// this client: `CoreFeed.shared.client` is handed to each view's read. Nil asks every time.
    let memo: AnswerMemo?
    /// What it asked, counted (`PacerClientLoad`).
    let load: PacerClientLoad

    /// How long an answer may stay silent. The longest one of a big history takes about 3 s.
    private static let patience: Duration = .seconds(30)
    /// A busy daemon is asked this often before the caller hears of it.
    private static let attempts = 3

    public init(socket: String) {
        self.init(socket: socket, memo: AnswerMemo())
    }

    init(socket: String, memo: AnswerMemo?, load: PacerClientLoad = .ofThisProcess) {
        self.socket = socket
        self.memo = memo
        self.load = load
    }

    public func about() async throws -> About {
        try await answer("/")
    }

    /// The same once the daemon took in what it was told of, so that the next answer has it. Where
    /// that takes longer than a moment it says that nothing is `upToDate`.
    public func catchUp() async throws -> About {
        let about: About = try await answer("/?fresh")
        // The daemon answers this before its change stream wakes, so a read that follows, a
        // shortcut's, could be handed what was kept before what this waited for.
        memo?.empty()
        return about
    }

    /// How things are now: of `account`, or of all with the limits of the one logged in.
    public func snapshot(account: String? = nil) async throws -> Snapshot {
        try await answer("/v1/snapshot", [("account", account)])
    }

    /// The same with all that the daemon says, for whoever passes it on.
    public func wholeSnapshot() async throws -> Whole<Snapshot> {
        try await answer("/v1/snapshot")
    }

    public func accounts() async throws -> Accounts {
        try await answer("/v1/accounts")
    }

    /// Sessions used in the last `seconds`, the latest first.
    public func sessions(within seconds: Int? = nil, account: String? = nil) async throws -> Sessions {
        try await answer("/v1/sessions", [("within", seconds.map { String($0) }), ("account", account)])
    }

    /// One session, or nil when there is none with this id.
    public func session(id: String) async throws -> Session? {
        do {
            return try await answer("/v1/session", [("id", id)])
        } catch PacerClientError.notFound {
            return nil
        }
    }

    public func usage(_ question: UsageQuestion) async throws -> Usage {
        try await answer("/v1/usage", question.parameters)
    }

    /// Today and yesterday beside the days before them, of `account` or of all together.
    public func usageCompared(account: String? = nil) async throws -> UsageCompared {
        try await answer("/v1/usage/compared", [("account", account)])
    }

    /// Where today will likely stand at midnight, of `account` or of all of them.
    public func usageForecast(account: String? = nil) async throws -> SpendForecast {
        try await answer("/v1/usage/forecast", [("account", account)])
    }

    public func limits() async throws -> AllLimits {
        try await answer("/v1/limits")
    }

    /// Where each limit of every account will likely stand when it resets.
    public func limitsForecast() async throws -> LimitsForecast {
        try await answer("/v1/limits/forecast")
    }

    /// Every way of saying where one limit of `account` ends at its reset, each with its record:
    /// what the forecast was chosen from. `notFound` where there is nothing to compare yet, and of
    /// a daemon older than the route.
    public func limitsForecastCompare(account: String?, window: String) async throws -> LimitsForecastCompare {
        try await answer("/v1/limits/forecast/compare", [("account", account), ("window", window)])
    }

    /// How often each limit was nearly or fully used, of `account` or of every one.
    public func limitCycles(account: String? = nil) async throws -> LimitCycles {
        try await answer("/v1/limits/cycles", [("account", account)])
    }

    public func readings(_ question: ReadingsQuestion) async throws -> Readings {
        try await answer("/v1/limits/readings", question.parameters)
    }

    // MARK: - Asking

    func answer<Answer: Decodable & Sendable>(_ path: String,
                                              _ parameters: [(String, String?)] = []) async throws -> Answer {
        try await answer(to: HTTPRequest(path: Self.address(path, parameters)))
    }

    func answer<Answer: Decodable & Sendable>(to request: HTTPRequest) async throws -> Answer {
        let (body, landed) = try await body(of: request)
        load.decoded(body.count)
        let answer: Answer
        do {
            let decoder = JSONDecoder()
            decoder.dateDecodingStrategy = .iso8601
            answer = try decoder.decode(Answer.self, from: body)
        } catch {
            // One that is written while it is read has no length, so this is how it tells that it
            // broke off: what came is no JSON.
            let whole = (try? JSONSerialization.jsonObject(with: body, options: .fragmentsAllowed)) != nil
            throw whole ? PacerClientError.unreadable : PacerClientError.brokenOff
        }
        // Read whole, so it can be handed to the next who asks.
        if let landed { memo?.keep(landed) }
        return answer
    }

    /// From the daemon, or as it answered a moment ago (`AnswerMemo`).
    private func body(of request: HTTPRequest) async throws -> (Data, AnswerMemo.Landed?) {
        guard let memo else { return (try await ask(request), nil) }
        guard request.method == .get else {
            // What this client changed is in every answer from now on, also where it failed
            // without saying so (`noAnswer`), so none from before it is handed out.
            defer { memo.empty() }
            return (try await ask(request), nil)
        }
        return try await memo.body(of: request.path) { [self] in try await ask(request) }
    }

    /// The body of a 200. Waits and asks again while the daemon is busy, also for a change: one
    /// that it was too busy for was not made.
    private func ask(_ request: HTTPRequest) async throws -> Data {
        var asked = 0
        while true {
            let (status, body, retryAfter) = try await once(request)
            let sentence = String(decoding: body, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
            asked += 1
            switch status {
            // 202: taken, and done at the daemon's next look (`/v1/tokens`).
            case 200, 202: return body
            case 400 where sentence.hasPrefix("Unknown account "): throw PacerClientError.unknownAccount
            case 400: throw PacerClientError.refused(sentence)
            case 404: throw PacerClientError.notFound
            case 503 where asked < Self.attempts:
                try await Task.sleep(for: .seconds(min(max(retryAfter ?? 1, 0), 5)))
            case 503: throw PacerClientError.busy
            default: throw PacerClientError.unexpected(status: status, sentence)
            }
        }
    }

    private func once(_ request: HTTPRequest) async throws -> (status: Int, body: Data, retryAfter: Double?) {
        try await onALine(to: socket, patience: request.patience ?? Self.patience) { [load] line in
            var answer = try HTTPAnswer(to: request, on: line)
            let body = try answer.whole()
            load.asked(request.path, received: body.count)
            return (answer.status, body, answer.header("Retry-After").flatMap(Double.init))
        }
    }

    static func address(_ path: String, _ parameters: [(String, String?)]) -> String {
        // Letters and digits only: the daemon reads a `+` as a space, and an id may have an `&`.
        let plain = CharacterSet(charactersIn: "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-._~:/,")
        let said = parameters.compactMap { name, value in
            value.map { "\(name)=\($0.addingPercentEncoding(withAllowedCharacters: plain) ?? "")" }
        }
        return said.isEmpty ? path : path + "?" + said.joined(separator: "&")
    }
}

/// An answer as this client reads it, beside all of it, with the fields that it does not know.
public struct Whole<Answer: Decodable & Sendable>: Decodable, Sendable {
    public let answer: Answer
    public let json: JSON

    public init(from decoder: any Decoder) throws {
        answer = try Answer(from: decoder)
        json = try JSON(from: decoder)
    }
}

/// Why there is no answer.
public enum PacerClientError: Error, Equatable, Sendable {
    /// Nobody listens at the socket.
    case away
    /// It took the question, and nothing came back for too long.
    case noAnswer
    /// It has too much to do, also when asked again.
    case busy
    /// The question is wrong, in the daemon's words.
    case refused(String)
    /// The question is about an account that it knows nothing of. It can come to know it, as once
    /// what an older Pacer kept was taken in.
    case unknownAccount
    /// No such session, or no such route: an older daemon.
    case notFound
    /// The answer ended before it was whole.
    case brokenOff
    /// Not an answer this client knows.
    case unreadable
    case unexpected(status: Int, String)

    /// The engine understood and said no, as it does to a value that names an account it does not know.
    public var isRefusal: Bool {
        switch self {
        case .refused, .unknownAccount: true
        default: false
        }
    }

    /// In one sentence for the person who asked.
    public var whyNoAnswer: String {
        switch self {
        case .away: "Pacer's engine is not running."
        case .busy: "Pacer's engine is busy. Try again in a moment."
        case .noAnswer, .brokenOff: "Pacer's engine stopped answering."
        case .refused(let why): why
        case .unknownAccount: "Pacer knows nothing of this account yet."
        case .notFound: "This Pacer's engine is older than the app and does not know that."
        case .unreadable, .unexpected: "Pacer's engine said something the app does not understand."
        }
    }
}

/// Runs `body` with a connection of its own on a thread that may block, and ends the connection
/// when the task is cancelled.
func onALine<Value: Sendable>(to socket: String, patience: Duration,
                              _ body: @escaping @Sendable (SocketLine) throws -> Value) async throws -> Value {
    try Task.checkCancellation()
    let cancel = Cancellation()
    return try await withTaskCancellationHandler {
        try await withCheckedThrowingContinuation { continuation in
            lines.async {
                continuation.resume(with: Result {
                    let line = try SocketLine(to: socket, patience: patience)
                    defer { line.close() }
                    try cancel.of(line)
                    do {
                        return try body(line)
                    } catch {
                        // A connection that was shut down looks like one that broke off.
                        throw cancel.isCancelled ? CancellationError() : error
                    }
                })
            }
        }
    } onCancel: {
        cancel()
    }
}

private let lines = DispatchQueue(label: "pacer.client", qos: .userInitiated, attributes: .concurrent)
