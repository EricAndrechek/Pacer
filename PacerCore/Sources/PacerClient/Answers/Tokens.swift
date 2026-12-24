import Foundation

/// `/v1/tokens`: the tokens of Claude logins that the daemon asks for limits with. No answer ever
/// has a token: each is named by its fingerprint. `/v1/changes` tells nobody of them, so whoever
/// shows them asks again every few seconds while they are shown.
public struct HeldTokens: Decodable, Sendable, Equatable {
    /// When the daemon last looked at them: every five seconds while limits are asked for.
    public let generatedAt: Date
    /// Whether one can be added now: limits are asked for, and the daemon has the code that asks.
    public let canAdd: Bool
    /// Those of one account together, in the order they are asked with.
    public let tokens: [HeldToken]
}

public struct HeldToken: Decodable, Sendable, Equatable, Identifiable {
    /// Twelve hex digits of its SHA-256.
    public let fingerprint: String
    /// The public id of the account that it answered for, as in `Accounts`. Nil until it answered.
    public let account: String?
    /// As Claude Code or Desktop say it, as `Ultra` or `Max 5x`.
    public let plan: String?
    /// `claude-code` (a file), `keychain` (Claude Code's item in a Mac's keychain), `claude-swap`,
    /// `desktop` (Claude Desktop), `added` (by somebody), or a word of a newer engine.
    public let source: String
    /// Pacer keeps a copy, so it is asked with while it works, wherever else it is gone from.
    public let isKept: Bool
    /// Whether it can be taken away here. Not Claude Code's or claude-swap's while they have it.
    public let isRemovable: Bool
    public let endsAt: Date?
    /// What came of the last question with it: `answered`, `refused`, `too-often`, `signed-out`,
    /// `no-network`, `not-understood`, or a word of a newer engine. Nil before the first.
    public let lastAnswer: String?
    public let lastAskedAt: Date?
    /// When it is asked with next, if nothing changes, and in the past where that is due. Nil when
    /// it is not asked with again: it ended, the server does not accept it, or it is for requests
    /// only.
    public let nextAskAt: Date?
    /// When claude-swap last got an answer with this same token: Pacer leaves a token to it while it
    /// is answered, so this can be later than `lastAskedAt`. Nil from an engine that does not say.
    public let switcherAnsweredAt: Date?

    public var id: String { fingerprint }
}

/// `POST /v1/tokens`, when the token answered for an account.
public struct TokenAdded: Decodable, Sendable, Equatable {
    /// False when the daemon keeps it at its next look at the tokens, within seconds.
    public let isKept: Bool
    public let token: HeldToken
}

/// `DELETE /v1/tokens/<fingerprint>`.
public struct TokenRemoved: Decodable, Sendable, Equatable {
    /// The whole fingerprint of the one taken away.
    public let fingerprint: String
    /// False when the daemon does it at its next look.
    public let isDone: Bool
}

extension PacerClient {
    public func tokens() async throws -> HeldTokens {
        try await answer("/v1/tokens")
    }

    /// Asks Anthropic once with it, through the daemon, which keeps it if that answered for an
    /// account. That takes up to about half a minute.
    ///
    /// The token goes into the body of the request and nowhere else: it is in no error, and this
    /// module has no log. Where it was not kept, the error is `.refused` with the daemon's sentence,
    /// which never repeats it.
    public func addToken(_ token: String) async throws -> TokenAdded {
        let body = try? JSONEncoder().encode(["token": token])
        return try await sayingWhy(to: HTTPRequest(
            method: .post, path: "/v1/tokens", body: String(decoding: body ?? Data(), as: UTF8.self),
            // Anthropic gets 30 s, and the daemon waits up to 10 s for its next look.
            patience: .seconds(60)))
    }

    /// Takes away one that Pacer keeps. `.notFound` where none has that fingerprint any more, or
    /// from an engine that keeps no tokens.
    @discardableResult
    public func removeToken(_ fingerprint: String) async throws -> TokenRemoved {
        let plain = CharacterSet(charactersIn: "0123456789abcdefABCDEF")
        let path = "/v1/tokens/" + (fingerprint.addingPercentEncoding(withAllowedCharacters: plain) ?? "")
        return try await sayingWhy(to: HTTPRequest(method: .delete, path: path))
    }

    /// Where it was not done, the daemon says why in a sentence for the person, also with the
    /// statuses that mean nothing elsewhere: 409 (limits are not asked for, or the token is
    /// Claude Code's), 413 (what was pasted is far too long), 422 (Anthropic refused it), 429 and
    /// 502.
    private func sayingWhy<Answer: Decodable & Sendable>(to request: HTTPRequest) async throws -> Answer {
        do {
            return try await answer(to: request)
        } catch PacerClientError.unexpected(let status, let sentence)
                    where [409, 413, 422, 429, 502].contains(status) && !sentence.isEmpty {
            throw PacerClientError.refused(sentence)
        }
    }
}
