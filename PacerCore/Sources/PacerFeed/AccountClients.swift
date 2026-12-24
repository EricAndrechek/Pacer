import Foundation
import PacerClient
import PacerUI

/// The programs that used an account lately, as the chips beside its name (#245): a Claude Desktop
/// that ran a session on it, and whatever a newer engine names.
///
/// Never Claude Code, as 0.9's `PacerClientChip.others` left out its CLI: every screen marks the
/// login that is signed in its own way, "signed in" or "Active", and a session on another one is
/// one of its sessions, which the screens count already.
public struct AccountClients: Equatable, Sendable {
    private struct Used: Equatable, Sendable {
        let chip: PacerClientChip
        /// Until when it counts. Nil where the engine did not say when it was used.
        let until: Date?
    }

    private let used: [Used]

    public static let none = AccountClients(used: [])

    /// The engine says those of the last 30 minutes. One goes when that passed, also where nothing
    /// new was asked since: on a quiet Mac nothing is.
    static let window: TimeInterval = 30 * 60

    private init(used: [Used]) { self.used = used }

    public init(_ account: Accounts.Account) {
        used = (account.clients ?? []).compactMap { client in
            // To the minute: the chips are looked at once a minute, and a program at work is
            // used every few seconds.
            Self.chip(client.app).map { Used(chip: $0, until: client.lastAt.map { ($0 + Self.window).toTheMinute }) }
        }
    }

    /// In the order the engine has them, the newest first.
    public func chips(at now: Date) -> [PacerClientChip] {
        used.filter { $0.until.map { now < $0 } ?? true }.map(\.chip)
    }

    /// What the menu says beside the name: "Desktop".
    public func labels(at now: Date) -> [String] { chips(at: now).map(\.label) }

    /// As 0.9 called them. A word of a newer engine is said as it is.
    private static func chip(_ app: String) -> PacerClientChip? {
        switch app {
        case "claude-code":
            nil
        case "claude-desktop":
            PacerClientChip(id: app, label: "Desktop",
                            help: "Desktop ran a session on this account in the last 30 minutes.")
        default:
            PacerClientChip(id: app, label: app.split(separator: "-").map(\.capitalized).joined(separator: " "),
                            help: "Used this account in the last 30 minutes.")
        }
    }
}
