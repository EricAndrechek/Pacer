import Foundation
import PacerClient
import PacerCore
import PacerUI

// What the window says around its tabs: its title, the pill in its toolbar, and whose numbers
// it shows.

public extension ShownLimits {
    /// "5h 23% • 7d 41%", which the Dock and ⌘-Tab show too, with an estimate's decimal as the menu
    /// bar has it: "5h 23.4%". Empty until something was read.
    func title(now: Date) -> String {
        windows.filter { !$0.isScoped }.compactMap { window in
            let row = window.fuelRow(now: now)
            guard let shown = row.shown else { return nil }
            return "\(window.shortName) \(PacerMeterFormat.percent(shown, isEstimate: row.estimate != nil))"
        }.joined(separator: " • ")
    }
}

/// An account to choose from.
public struct ScopeChoice: Equatable, Sendable, Identifiable {
    public let id: String
    public let name: String
    public let isSignedIn: Bool

    public init(id: String, name: String, isSignedIn: Bool) {
        self.id = id
        self.name = name
        self.isSignedIn = isSignedIn
    }

    public static func read(_ daemon: PacerClient) async throws -> [ScopeChoice] {
        try await daemon.accounts().accounts.filter { !$0.unattributed }.map {
            ScopeChoice(id: $0.id, name: $0.label, isSignedIn: $0.isActive)
        }
    }
}

/// The toolbar's menu of accounts. Not there while there is nothing to choose.
public struct ScopeMenu: Equatable, Sendable {
    public let choices: [ScopeChoice]
    /// Nil is all of them.
    public let chosen: String?

    /// `accounts` is nil until the daemon has answered.
    public init(_ accounts: [ScopeChoice]?, chosen: String?) {
        var choices = accounts ?? []
        // One that was chosen in an older Pacer, before the daemon knows of it. Without it the menu
        // would say that all are shown.
        if accounts != nil, let chosen, !choices.contains(where: { $0.id == chosen }) {
            choices.append(ScopeChoice(id: chosen, name: "Unknown account", isSignedIn: false))
        }
        self.choices = choices
        self.chosen = chosen
    }

    /// Also with one account, where that one is chosen: nothing else leads back to all.
    public var isShown: Bool { choices.count > 1 || chosen != nil && !choices.isEmpty }

    public var label: String { choices.first { $0.id == chosen }?.name ?? "All accounts" }
}

/// When Pacer last heard of anything.
public struct LastHeard: Equatable, Sendable {
    /// From a session.
    public var usedAt: Date?
    /// From the limits.
    public var readAt: Date?

    public init(usedAt: Date?, readAt: Date?) {
        self.usedAt = usedAt
        self.readAt = readAt
    }

    /// `account` is nil for all of them together.
    ///
    /// Both to the minute: the pill says "active", "live" or minutes, and while an agent works both
    /// move every few seconds. To the second it was another pill each time, in its tooltip alone,
    /// and a toolbar's item that is drawn again has the whole toolbar laid out again.
    public init(_ daemon: PacerClient, account: String?) async throws {
        let snapshot = try await daemon.snapshot(account: account)
        self.init(usedAt: snapshot.session?.lastActiveAt.toTheMinute, readAt: snapshot.dataSource.lastSampleAt?.toTheMinute)
    }
}

/// The pill in the toolbar: "active" while an agent works, "live", or how old the numbers are.
public struct FreshnessPill: Equatable, Sendable {
    public let state: FreshnessPulse.Freshness
    public let text: String
    public let help: String

    /// `heard` is nil until it was asked.
    public init(_ heard: LastHeard?, now: Date) {
        guard let heard else {
            (state, text, help) = (.none, "—", "")
            return
        }
        if let usedAt = heard.usedAt, LiveSessionActivity.from(lastSeen: usedAt, now: now) == .active {
            (state, text) = (.live, "active")
            help = "Claude Code active — last write \(usedAt.formatted(date: .omitted, time: .shortened))"
            return
        }
        guard let last = [heard.usedAt, heard.readAt].compactMap({ $0 }).max() else {
            (state, text, help) = (.none, "no data yet", "No activity yet.")
            return
        }
        let age = now.timeIntervalSince(last)
        state = age < 120 ? .live : age < 600 ? .recent : .stale
        text = state == .live ? "live" : PacerReadAge.string(last, now: now)
        help = "Last activity: \(last.formatted(date: .numeric, time: .shortened))"
    }
}
