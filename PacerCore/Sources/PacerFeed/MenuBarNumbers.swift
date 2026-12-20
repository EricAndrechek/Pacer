import Foundation
import PacerClient
import PacerCore
import PacerUI

// What the menu bar draws, as plain values, and how each is read. A card has its own file like
// this one: here `swift test` reaches it, which nothing in the app itself is.

/// The limits that the icon, the chips and the title of the window show.
public struct ShownLimits: Equatable, Sendable {
    public struct Question: Equatable, Sendable {
        /// Nil for the account that is logged in.
        public var account: String?
        /// Accounts with a chip of their own.
        public var pinned: [String]

        public init(account: String?, pinned: [String]) {
            self.account = account
            self.pinned = pinned
        }
    }

    public struct Pinned: Equatable, Sendable {
        public var name: String
        public var windows: [MenuBarWindowItem]
    }

    public var windows: [MenuBarWindowItem]
    public var pinned: [String: Pinned] = [:]

    public init(windows: [MenuBarWindowItem]) { self.windows = windows }

    public init(_ daemon: PacerClient, _ question: Question) async throws {
        self.init(windows: try await daemon.snapshot(account: question.account).limits.items)
        guard !question.pinned.isEmpty else { return }
        for account in try await daemon.accounts().accounts where question.pinned.contains(account.id) {
            let windows = try await daemon.snapshot(account: account.id).limits.items
            pinned[account.id] = Pinned(name: account.label, windows: windows)
        }
    }
}

/// What was used today.
public struct TodaysUse: Equatable, Sendable {
    public struct Question: Equatable, Sendable {
        /// Nil for all of them together.
        public var account: String?
        /// How often the menu was opened, as each time asks anew.
        public var opening: Int

        public init(account: String?, opening: Int = 0) {
            self.account = account
            self.opening = opening
        }
    }

    /// Of the requests with a known price.
    public var costUSD: Double
    public var tokens: Int
    /// The one used last, today or in the days before.
    public var latestModel: String?
    /// Those that nobody knows the price of, so that they are in no cost.
    public var unpricedModels: [String]

    public init(_ daemon: PacerClient, _ question: Question, now: Date = Date()) async throws {
        let only: [UsageQuestion.Part: [String]] = question.account.map { [.account: [$0]] } ?? [:]
        func models(from day: Date) async throws -> [Usage.Row] {
            let from = When.day(DayKey.of(day))
            return try await daemon.usage(UsageQuestion(from: from, by: [.model], only: only)).rows
        }
        let today = try await models(from: now)
        costUSD = today.reduce(0) { $0 + ($1.costUSD ?? 0) }
        tokens = today.reduce(0) { $0 + $1.tokens }
        unpricedModels = today.pendingModels
        // In the morning the one of yesterday stays, until something is used.
        let used = today.isEmpty ? try await models(from: now.addingTimeInterval(-7 * 86_400)) : today
        latestModel = used.max { ($0.lastAt ?? .distantPast) < ($1.lastAt ?? .distantPast) }?.model
    }
}

/// An account in the menu, with a bar for each of its limits.
public struct MenuBlock: Equatable, Sendable, Identifiable {
    public struct Question: Equatable, Sendable {
        /// Nil for all accounts.
        public var scope: String?
        public var opening: Int

        public init(scope: String?, opening: Int) {
            self.scope = scope
            self.opening = opening
        }
    }

    public let id: String
    /// Nil for somebody with one account, who has nothing to ask.
    public let name: String?
    /// Nil where it goes without saying.
    public let signedIn: Bool?
    /// The other programs that used it lately, "Desktop": only where each account has a block.
    public let clients: [String]
    public let windows: [MenuBarWindowItem]

    /// Before the first answer: the two limits that every plan has, without a number.
    public static let unread = MenuBlock(id: "", name: nil, signedIn: nil, clients: [], windows: MenuBarWindows.unread)

    /// "signed in · Desktop": what is said beside the name, after a green dot, of an account that is
    /// in use. Empty for one that is not.
    public var inUse: [String] { (signedIn == true ? ["signed in"] : []) + clients }

    /// One block for each account where sessions have logins of their own, as then each of them can
    /// be the next one that somebody works on. One for each that is worked on when that is several at
    /// once, as then each has limits that can stop somebody: a Claude Desktop that runs a session on
    /// one is that too. Else one, of the account that is looked at or logged in: a second one would
    /// be noise in what is read at a glance.
    public static func read(
        _ daemon: PacerClient, _ question: Question, now: Date = PacerClock.now
    ) async throws -> [MenuBlock] {
        let answer = try await daemon.accounts()
        let known = answer.accounts.filter { !$0.unattributed }
        let clients = Dictionary(known.map { ($0.id, AccountClients($0).labels(at: now)) }) { first, _ in first }
        let used = known.filter { $0.isActive || ($0.activeSessions ?? 0) > 0 || clients[$0.id]?.isEmpty == false }
        let each = answer.parallelism == "concurrent" ? known : used
        if each.count > 1 {
            let limits = try await daemon.limits().accounts
            return each.map { account in
                MenuBlock(
                    id: account.id, name: account.label, signedIn: account.isActive ? true : nil,
                    clients: clients[account.id] ?? [],
                    windows: limits.first { $0.account == account.id }?.limits.items ?? MenuBarWindows.unread)
            }
        }
        let shown = known.first { $0.id == (question.scope ?? answer.activeAccountId) }
        let name = known.count > 1 ? shown?.label : nil
        return [MenuBlock(
            id: shown?.id ?? "", name: name, signedIn: name == nil ? nil : shown?.isActive, clients: [],
            windows: try await daemon.snapshot(account: question.scope).limits.items)]
    }
}

// MARK: - Limits as rows

public extension Snapshot.Limits {
    /// In the order people see them everywhere.
    var items: [MenuBarWindowItem] {
        // Never read, for an account seen for the first time.
        guard !windows.isEmpty else { return MenuBarWindows.unread }
        var items = windows.map { window in
            let isScoped = ![RateLimitWindowName.fiveHour, RateLimitWindowName.sevenDay].contains(window.identity)
            return MenuBarWindowItem(
                key: window.identity,
                // Who told it called it “Fable”, or by the id of the model that was asked.
                displayName: isScoped ? pacerModelDisplayName(window.label) : MenuBarWindows.name(of: window.identity),
                usedPercentage: window.usedPercent, sampledAt: window.sampledAt, resetsAt: window.resetsAt,
                duration: window.lengthSeconds.map(TimeInterval.init) ?? MenuBarWindows.duration(group: window.group),
                group: window.group, isScoped: isScoped, isActive: window.isActive == true)
        }
        // Every plan has a week, so one without it was not read yet. One with a week and no
        // session has no such limit, as Ultra.
        if sevenDay == nil { items += MenuBarWindows.unread.filter { $0.key == RateLimitWindowName.sevenDay } }
        return MenuBarWindows.ordered(items)
    }
}
