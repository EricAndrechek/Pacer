import Foundation

/// What an answer is about. When one changed, whatever was drawn from it is asked for again.
/// `core/docs/api.md` has which routes belong to which.
public enum Topic: String, CaseIterable, Sendable {
    case usage, sessions, limits, accounts, projects, settings, gaps, widgets
}

/// What the stream of changes says.
public enum Change: Equatable, Sendable {
    /// The daemon answers, for the first time or again. What changed in between comes next.
    case connected
    /// Answers about these can be other ones now.
    case changed(Set<Topic>)
    /// The daemon does not answer, or its stream ended. It is tried again by itself.
    case away(PacerClientError)
}

extension PacerClient {
    /// The daemon says something at least every 20 s, so after this it is gone.
    private static let silence: Duration = .seconds(50)

    /// What changes, for as long as somebody listens. Where the daemon is gone it connects again
    /// after `pause(1)`, `pause(2)` and so on, and asks for what changed since.
    public func changes(pause: @escaping @Sendable (_ attempt: Int) -> Duration = Self.growing) -> AsyncStream<Change> {
        let (stream, said) = AsyncStream.makeStream(of: Change.self)
        let work = Task {
            var since: UInt64?
            var failures = 0
            while !Task.isCancelled {
                let end = await listen(since: since) { said.yield($0) }
                guard !Task.isCancelled else { break }
                since = end.revision ?? since
                failures = end.revision == nil ? failures + 1 : 1
                said.yield(.away(end.reason))
                try? await Task.sleep(for: pause(failures))
            }
            said.finish()
        }
        said.onTermination = { _ in work.cancel() }
        return stream
    }

    /// A quarter of a second at first, as an update replaces the daemon within about one, and at
    /// most 15 s, which costs nothing and is soon enough for one that was off.
    public static let growing: @Sendable (Int) -> Duration = { attempt in
        min(.milliseconds(250 << min(attempt - 1, 6)), .seconds(15))
    }

    /// One connection, until it ends: why, and the last revision it told of.
    private func listen(since: UInt64?, say: @escaping @Sendable (Change) -> Void) async
        -> (revision: UInt64?, reason: PacerClientError) {
        let path = Self.address("/v1/changes", [("since", since.map { String($0) })])
        do {
            return try await onALine(to: socket, patience: Self.silence) { [memo, load] line in
                var answer = try HTTPAnswer(to: HTTPRequest(path: path), on: line)
                guard answer.status == 200 else {
                    return (nil, answer.status == 503 ? .busy : .unexpected(status: answer.status, ""))
                }
                // Answers are kept while this tells of every change, and not a moment longer: once
                // it ends, nobody would hear of one.
                memo?.connected()
                defer { memo?.disconnected() }
                say(.connected)
                var last: UInt64?
                var events = ServerSentEvents()
                do {
                    while let piece = try answer.next() {
                        for event in events.take(piece) where event.name == "changes" {
                            // Before anybody is told, so that whoever asks again because of it is
                            // answered anew. Of any topic, also one this app does not know.
                            memo?.empty()
                            load.changed()
                            guard let told = try? JSONDecoder().decode(Told.self, from: event.data) else { continue }
                            last = told.revision
                            // A newer daemon's topics are for a newer app's answers.
                            let topics = Set(told.topics.compactMap(Topic.init))
                            if !topics.isEmpty { say(.changed(topics)) }
                        }
                    }
                    return (last, .brokenOff)
                } catch {
                    return (last, error as? PacerClientError ?? .brokenOff)
                }
            }
        } catch {
            return (nil, error as? PacerClientError ?? .away)
        }
    }

    private struct Told: Decodable {
        let revision: UInt64
        let topics: [String]
    }
}

/// Cuts a stream into its events. Comments, as the daemon's sign of life, are none.
struct ServerSentEvents {
    struct Event: Equatable {
        var name: String
        var data: Data
    }

    private var waiting = Data()

    mutating func take(_ piece: Data) -> [Event] {
        waiting.append(piece)
        var events: [Event] = []
        while let end = waiting.range(of: Data("\n\n".utf8)) {
            let text = String(decoding: waiting[..<end.lowerBound], as: UTF8.self)
            waiting = Data(waiting[end.upperBound...])
            var name = "message"
            var data: [Substring] = []
            for row in text.split(separator: "\n") {
                guard let colon = row.firstIndex(of: ":"), colon != row.startIndex else { continue }
                let value = row[row.index(after: colon)...].drop { $0 == " " }
                switch row[..<colon] {
                case "event": name = String(value)
                case "data": data.append(value)
                default: break
                }
            }
            if !data.isEmpty { events.append(Event(name: name, data: Data(data.joined(separator: "\n").utf8))) }
        }
        return events
    }
}
