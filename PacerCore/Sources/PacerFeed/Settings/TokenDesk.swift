import Foundation
import Observation
import PacerClient
import PacerCore

/// Adds a token and takes one away, through the daemon at its socket: the Tokens card's buttons.
///
/// A token is somebody's credential. It goes from the field into one request, and is kept nowhere
/// on its way: the field is emptied before it is sent, whatever comes of it, nothing here holds it,
/// and no log line, breadcrumb or analytics event has it. What is shown afterwards is the daemon's
/// answer, which names a token by its fingerprint and never repeats it.
@MainActor
@Observable
public final class TokenDesk {
    /// What came of the last token that was added.
    public enum Added: Equatable, Sendable {
        case asking
        /// `isNow` false: Anthropic answered, and the daemon keeps it at its next look.
        case kept(fingerprint: String, account: String?, isNow: Bool)
        /// In the daemon's words, as that a token from `claude setup-token` cannot give readings.
        case refused(EngineSentence)
    }

    public private(set) var added: Added?
    /// Those on their way out: each keeps its row until the daemon has let it go.
    public private(set) var removing: Set<String> = []
    /// Why the last one was not taken away.
    public private(set) var trouble: EngineSentence?
    /// One more with each change made here, so that the list is asked for again at once.
    public private(set) var changes = 0

    @ObservationIgnored private let client: PacerClient
    @ObservationIgnored private let log: @Sendable (String) -> Void

    public init(client: PacerClient, log: @escaping @Sendable (String) -> Void = { Log.write("Tokens", $0) }) {
        self.client = client
        self.log = log
    }

    /// For a picture: what the field says below it.
    public init(showing added: Added?) {
        self.client = PacerClient(socket: "")
        self.log = { _ in }
        self.added = added
    }

    public var isAsking: Bool { added == .asking }

    /// Sends what was typed, and empties `field` at once.
    public func add(from field: inout String) {
        let typed = field
        field = ""
        let token = typed.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !token.isEmpty, !isAsking else { return }
        added = .asking
        Task { [client, log] in
            let added = await Self.send(token, with: client, log: log)
            self.added = added
            changes += 1
        }
    }

    /// Something new was typed: what was said of the last one goes, as in 0.9.
    public func typed() {
        if !isAsking { added = nil }
    }

    public func remove(_ fingerprint: String) {
        guard !removing.contains(fingerprint) else { return }
        removing.insert(fingerprint)
        trouble = nil
        Task { [client, log] in
            do {
                let removed = try await client.removeToken(fingerprint)
                log(removed.isDone ? "remove: done" : "remove: done at the next look")
            } catch PacerClientError.notFound {
                // Gone already, as the list shows a moment later.
                log("remove: none such")
            } catch {
                let error = error as? PacerClientError ?? .unreadable
                log("remove: not done (\(Self.word(error)))")
                trouble = EngineSentence(error.whyNotRemoved)
                removing.remove(fingerprint)
            }
            changes += 1
        }
    }

    /// What the daemon lists now: those of `removing` that it has let go of are gone.
    public func settled(by listed: Set<String>) {
        let left = removing.intersection(listed)
        if left != removing { removing = left }
    }

    /// Off the main actor: the token is in this function's frame and in the request, and nowhere
    /// else. A refusal is said by its kind only in the log.
    nonisolated private static func send(_ token: String, with client: PacerClient,
                                         log: @Sendable (String) -> Void) async -> Added {
        do {
            let answer = try await client.addToken(token)
            log(answer.isKept ? "add: kept" : "add: kept at the next look")
            return .kept(fingerprint: answer.token.fingerprint, account: answer.token.account, isNow: answer.isKept)
        } catch {
            let error = error as? PacerClientError ?? .unreadable
            log("add: not kept (\(word(error)))")
            return .refused(EngineSentence(error.whyNotAdded))
        }
    }

    /// Fixed words for the log, never what the daemon said.
    nonisolated private static func word(_ error: PacerClientError) -> String {
        switch error {
        case .away: "away"
        case .noAnswer: "no answer"
        case .busy: "busy"
        case .refused: "refused"
        case .unknownAccount: "unknown account"
        case .notFound: "not found"
        case .brokenOff: "broken off"
        case .unreadable: "unreadable"
        case .unexpected(let status, _): "status \(status)"
        }
    }
}

extension PacerClientError {
    /// Why a token was not added, in one sentence for the person who pasted it.
    var whyNotAdded: String {
        switch self {
        case .away: "Pacer's engine is not running, so nothing was added."
        case .busy: "Pacer's engine is busy and added nothing. Try again in a moment."
        case .noAnswer, .brokenOff: "Pacer's engine stopped answering. Look whether it was kept."
        case .refused(let why): why
        case .notFound: "This Pacer's engine is older than the app and cannot keep tokens."
        case .unknownAccount, .unreadable, .unexpected: whyNoAnswer
        }
    }

    /// Why one was not taken away.
    var whyNotRemoved: String {
        switch self {
        case .refused(let why): why
        case .away: "Pacer's engine is not running, so nothing was removed."
        case .busy: "Pacer's engine is busy and removed nothing. Try again in a moment."
        case .noAnswer, .brokenOff: "Pacer's engine stopped answering. Look whether it was removed."
        case .notFound, .unknownAccount, .unreadable, .unexpected: whyNoAnswer
        }
    }
}
