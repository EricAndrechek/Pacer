import Foundation
import PacerClient
import PacerUI

/// Where the limits on the dashboard are from and how old they are, for the chip beside its title.
public struct LimitSource: Equatable, Sendable {
    /// Whose they are, where there are several who it could be.
    public let owner: String?
    /// `oauth`, `plugin` or `statusline`.
    public let source: String
    /// To the minute: it is shown as an age, and read again every few seconds (`Date.toTheMinute`).
    public let readAt: Date
    private let trouble: Snapshot.Trouble?

    /// Nil when nothing was ever read. `account` is nil for the one that is logged in.
    public static func read(_ daemon: PacerClient, account: String?) async throws -> LimitSource? {
        let said = try await daemon.snapshot(account: account).dataSource
        guard let source = said.source, let readAt = said.lastSampleAt else { return nil }
        let answer = try await daemon.accounts()
        let known = answer.accounts.filter { !$0.unattributed }
        let owner = known.count > 1 ? known.first { $0.id == account ?? answer.activeAccountId } : nil
        return LimitSource(owner: owner?.label, source: source, readAt: readAt.toTheMinute, trouble: said.trouble)
    }

    /// "Acme · via oauth".
    public var text: String { (owner.map { "\($0) · " } ?? "") + "via \(source)" }

    /// Why there is nothing newer, once that is worth a warning. Whoever turned the questions off
    /// needs none.
    public func warning(at now: Date) -> String? {
        guard now.timeIntervalSince(readAt) > 15 * 60, let trouble, trouble.why != "off" else { return nil }
        let reason = trouble.sentence ?? "Recent polls failed."
        return "No fresh data since \(PacerReadAge.string(readAt, now: now)). \(reason)"
    }
}

extension Snapshot.Trouble {
    /// Nil for a word that this app does not know.
    var sentence: String? {
        let next = nextTryAt.map { " Next try \($0.formatted(date: .omitted, time: .shortened))." } ?? ""
        return switch why {
        case "off": "Pacer is set not to ask Anthropic for limits."
        case "no-login": "Pacer has no token for this account."
        case "login-ended": "The OAuth token has expired. Open or restart Claude Code to refresh it."
        case "signed-out": "Anthropic no longer accepts this account's login. Sign in to Claude Code again."
        case "refused": "Anthropic is refusing to share this account's usage.\(next)"
        case "too-often": "Polls are backing off because Anthropic is rate-limiting its usage endpoint.\(next)"
        case "no-network": "Anthropic cannot be reached.\(next)"
        case "not-understood": "Anthropic's answer has a form this Pacer does not know.\(next)"
        default: nil
        }
    }
}
