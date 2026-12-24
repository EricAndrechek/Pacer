import Foundation
import PacerClient
import PacerCore
import PacerUI

/// The accounts as Settings lists them, to be named.
public struct AccountSettings: Equatable, Sendable {
    public struct Account: Equatable, Sendable, Identifiable {
        public let id: String
        public let name: String
        public let plan: String?
        public let detail: String?
        public let fiveHourPercent: Double?
        public let sevenDayPercent: Double?
        public let hasFiveHour: Bool
        /// Claude Code uses it, and it is not signed out.
        public let isSignedIn: Bool
        /// The other programs that used it lately. Only where there are several accounts: with one
        /// there is nothing to tell apart.
        public let clients: AccountClients
        /// When its login ends, beside its name a few days ahead.
        public let login: AccountLogin?
    }

    public let accounts: [Account]

    /// Without what was said of them (`/v1/settings`, 160 kB): that changes when somebody changes
    /// it, and these with every reading. The card asks for the names by themselves, on `settings`.
    public init(_ daemon: PacerClient) async throws {
        try await self.init(accounts: daemon.accounts())
    }

    public init(accounts answer: Accounts) {
        let known = answer.accounts.filter { !$0.unattributed }
        accounts = known.map { account in
            let login = AccountLogin(account)
            return Account(
                id: account.id, name: account.label, plan: account.plan,
                // Where the name is another one.
                detail: account.organizationName.flatMap { $0 == account.label ? nil : $0 },
                fiveHourPercent: account.limits?.fiveHourPercent, sevenDayPercent: account.limits?.sevenDayPercent,
                // One with a week and no session has no such limit, as Ultra.
                hasFiveHour: account.limits?.fiveHourPercent != nil || account.limits?.sevenDayPercent == nil,
                isSignedIn: account.isActive && login?.isSignedOut != true,
                clients: known.count > 1 ? AccountClients(account) : .none, login: login)
        }
    }
}

/// What there is to show in the menu bar.
///
/// Only what a choice is drawn from, so that a new reading is another answer, and the card drawn
/// again, when a whole percent moved and not each time.
public struct MenuBarChoices: Equatable, Sendable {
    /// Of the account that is signed in: which there are, what each is called, and how full it is
    /// in whole percent, as a choice says it. Not when it was read or resets, nor the estimate
    /// between two readings.
    public let windows: [MenuBarWindowItem]
    public let accounts: [Account]

    /// An account that a chip can be of.
    public struct Account: Equatable, Sendable, Identifiable {
        public let id: String
        public let name: String
        /// One with a week and no session has no such limit, as Ultra.
        public let hasFiveHour: Bool
    }

    public init(_ daemon: PacerClient) async throws {
        async let snapshot = daemon.snapshot(account: nil)
        accounts = try await AccountSettings(daemon).accounts.map {
            Account(id: $0.id, name: $0.name, hasFiveHour: $0.hasFiveHour)
        }
        windows = try await snapshot.limits.items.map(\.asChoice)
    }
}

extension MenuBarWindowItem {
    /// As a choice in Settings shows it.
    var asChoice: MenuBarWindowItem {
        MenuBarWindowItem(
            key: key, displayName: displayName,
            usedPercentage: usedPercentage.map { Double(SafeInt.value($0, rounding: .toNearestOrAwayFromZero)) },
            resetsAt: nil, duration: duration, group: group, isScoped: isScoped)
    }
}
