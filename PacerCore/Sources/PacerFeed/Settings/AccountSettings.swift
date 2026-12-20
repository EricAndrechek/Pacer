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
        public let isSignedIn: Bool
        /// The other programs that used it lately. Only where there are several accounts: with one
        /// there is nothing to tell apart.
        public let clients: AccountClients
    }

    public let accounts: [Account]
    /// The names among them.
    public let settings: Settings

    public init(_ daemon: PacerClient) async throws {
        // Before the accounts: a name that comes in between is then in what is shown.
        settings = try await daemon.settings()
        let known = try await daemon.accounts().accounts.filter { !$0.unattributed }
        accounts = known.map { account in
            Account(
                id: account.id, name: account.label, plan: account.plan,
                // Where the name is another one.
                detail: account.organizationName.flatMap { $0 == account.label ? nil : $0 },
                fiveHourPercent: account.limits?.fiveHourPercent, sevenDayPercent: account.limits?.sevenDayPercent,
                // One with a week and no session has no such limit, as Ultra.
                hasFiveHour: account.limits?.fiveHourPercent != nil || account.limits?.sevenDayPercent == nil,
                isSignedIn: account.isActive,
                clients: known.count > 1 ? AccountClients(account) : .none)
        }
    }
}

/// What there is to show in the menu bar.
public struct MenuBarChoices: Equatable, Sendable {
    /// Of the account that is signed in.
    public let windows: [MenuBarWindowItem]
    public let accounts: [AccountSettings.Account]

    public init(_ daemon: PacerClient) async throws {
        async let snapshot = daemon.snapshot(account: nil)
        accounts = try await AccountSettings(daemon).accounts
        windows = try await snapshot.limits.items
    }
}
