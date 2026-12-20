import Foundation
import Observation

/// Which account's usage the app is showing: one, or all of them.
///
/// Persisted, because it is a reading posture rather than a transient filter: someone who works
/// in one account all afternoon should not have to pick it again every time the dashboard opens.
///
/// What is asked of the daemon takes `accountId` as it is. Without one it sums what was used,
/// and answers about limits for the account that is logged in, as two accounts' limits do not
/// add up.
@MainActor
@Observable
public final class UsageScope {
    public static let shared = UsageScope()

    public nonisolated static let key = "PacerUsageScopeAccountId"

    /// Nil means every account together.
    public private(set) var accountId: String?

    private init() {
        accountId = Self.storedAccountId
    }

    public func select(_ accountId: String?) {
        self.accountId = accountId
        PacerPreferences.store.set(accountId, forKey: Self.key)
    }

    /// The chosen one as it is stored, for the widgets: they are drawn by another process.
    public nonisolated static var storedAccountId: String? {
        PacerPreferences.store.string(forKey: key)
    }

    /// For this process only: a render walks the accounts beside the owner's Pacer, which reads
    /// the stored one.
    public func selectEphemeral(_ accountId: String?) {
        self.accountId = accountId
    }
}
