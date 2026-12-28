import Foundation
import PacerClient
import PacerUI

/// When an account's login ends, how it is signed in again, and whether it is signed out
/// (`/v1/accounts`).
///
/// A login of Claude Code's lasts as long as its sign-in, about a month, and only signing in again
/// renews it. After its end the account's sessions go on until the last token it gave ends, and
/// then they stop. With several accounts one of them falls due about every week, so each screen
/// that names an account says it a little ahead (`chip(at:within:)`), and nothing further away.
/// Settings lists the accounts to look after them, and says each one's day always (`listed(at:)`).
public struct AccountLogin: Equatable, Sendable {
    public enum Renew: Equatable, Sendable {
        /// `/login` in Claude Code.
        case claudeCode
        /// `cswap login <slot>`.
        case claudeSwap(slot: Int)
        /// A word of a newer engine.
        case other
    }

    public let endsAt: Date
    public let renew: Renew
    public let isSignedOut: Bool

    /// How far ahead the pace card says it, and Settings in orange.
    public static let cardAhead: TimeInterval = 3 * 86_400
    /// How far ahead the menu says it: it is read at a glance, and has room for little.
    public static let menuAhead: TimeInterval = 86_400

    public init(endsAt: Date, renew: Renew, isSignedOut: Bool) {
        self.endsAt = endsAt
        self.renew = renew
        self.isSignedOut = isSignedOut
    }

    /// Nil where the engine says nothing of its login: none is read, limits are off, or it is older.
    public init?(_ account: Accounts.Account) {
        guard let endsAt = account.loginEndsAt else { return nil }
        let renew: Renew = switch (account.renewWith?.kind, account.renewWith?.slot) {
        case ("claude-swap", let slot?): .claudeSwap(slot: slot)
        case ("claude-code", _): .claudeCode
        default: .other
        }
        self.init(endsAt: endsAt, renew: renew, isSignedOut: account.signedOut ?? false)
    }

    /// How it is signed in again, as its tooltip says it.
    public var help: String {
        switch renew {
        case .claudeCode: "Sign in again with /login in Claude Code"
        case .claudeSwap(let slot): "Renew with `cswap login \(slot)`"
        case .other: "Sign in again to renew it"
        }
    }

    /// What is said beside the account's name at `now`: that it is signed out, that its login
    /// ended, or when it ends where that is within `ahead`. Nil where there is nothing to say yet.
    public func chip(at now: Date, within ahead: TimeInterval) -> PacerLoginChip? {
        if isSignedOut { return PacerLoginChip(kind: .signedOut, text: "signed out", help: help) }
        if endsAt <= now { return PacerLoginChip(kind: .ended, text: "login ended", help: help) }
        guard endsAt.timeIntervalSince(now) <= ahead else { return nil }
        // Within a few days the weekday says which one.
        let text = "login ends \(pacerWeekdayShort(endsAt)) \(pacerClockTime(endsAt))"
        return PacerLoginChip(kind: .ending, text: text, help: help)
    }

    /// The same for the list of accounts in Settings, which also says the day of an end that is
    /// further away, quietly. The weekday would not say which week, and the tooltip has the time.
    public func listed(at now: Date) -> PacerLoginChip {
        if let chip = chip(at: now, within: Self.cardAhead) { return chip }
        return PacerLoginChip(kind: .later, text: "login ends \(pacerMonthDay(endsAt))",
                              help: "\(pacerMinuteExact(endsAt)). \(help).")
    }
}
