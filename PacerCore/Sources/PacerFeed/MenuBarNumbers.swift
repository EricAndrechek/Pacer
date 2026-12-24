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
        let only: [UsageQuestion.Part: [String]] = .ofAccount(question.account)
        // The question of today's three cards, to the letter (`TodaysParts`): by the hour, which
        // this sums. So the two are put to the engine once (`AnswerMemo`), where the sum alone was
        // a question of its own with every change, for a number that is in the other's answer.
        let today = try await daemon.usage(UsageQuestion(
            from: .day(DayKey.of(now)), grain: .hour, by: [.model], only: only)).rows
        costUSD = today.reduce(0) { $0 + ($1.costUSD ?? 0) }
        tokens = today.reduce(0) { $0 + $1.tokens }
        unpricedModels = today.pendingModels
        // In the morning the one of yesterday stays, until something is used.
        let used = today.isEmpty
            ? try await daemon.usage(UsageQuestion(
                from: .day(DayKey.of(now.addingTimeInterval(-7 * 86_400))), by: [.model], only: only)).rows
            : today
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
    /// Nil where it goes without saying, and where it is signed out: that is said instead.
    public let signedIn: Bool?
    /// The other programs that used it lately, "Desktop": only where each account has a block.
    public let clients: [String]
    public let windows: [MenuBarWindowItem]
    /// When its login ends: said a day ahead, also where there is no name.
    public let login: AccountLogin?
    /// By the limit's key: where the daemon has it at the reset of this cycle.
    var forecasts: [String: PaceCard.AtReset] = [:]

    init(
        id: String, name: String?, signedIn: Bool?, clients: [String], windows: [MenuBarWindowItem],
        login: AccountLogin? = nil, forecasts: [String: PaceCard.AtReset] = [:]
    ) {
        self.id = id
        self.name = name
        // Signed out, it is in use by nobody, whatever Claude Code last signed in with.
        self.signedIn = login?.isSignedOut == true ? nil : signedIn
        self.clients = clients
        self.windows = windows
        self.login = login
        self.forecasts = forecasts
    }

    /// One account's block, as where each has its own: for pictures.
    public init(_ account: Accounts.Account, windows: [MenuBarWindowItem]) {
        self.init(id: account.id, name: account.label, signedIn: account.isActive ? true : nil, clients: [],
                  windows: windows, login: AccountLogin(account))
    }

    /// What is said of its login beside the name at `now`, nil where nothing is yet.
    public func loginChip(at now: Date) -> PacerLoginChip? {
        login?.chip(at: now, within: AccountLogin.menuAhead)
    }

    /// What the caption says of the limits ahead.
    public struct Ahead: Equatable, Sendable {
        public let words: String
        public let isWarning: Bool
    }

    /// "5-hour may hit limit in 45 min", of the one that may be reached first where such a claim
    /// was right often enough before; else "≈85% by then", of the limit whose reset the caption
    /// says. Nil where the caption says nothing, or of a limit that is full already.
    public func ahead(now: Date) -> Ahead? {
        let facts = MenuBarWindows.captionFacts(windows, now: now)
        guard !facts.isEmpty else { return nil }
        let warnings = windows.compactMap { window -> (window: MenuBarWindowItem, at: Date?)? in
            guard let said = forecasts[window.key], said.mayHit, let filled = window.fuelRow(now: now).filled,
                  filled < 100 else { return nil }
            return (window, said.mayHitAt)
        }.sorted { ($0.at ?? .distantFuture) < ($1.at ?? .distantFuture) }
        if let first = warnings.first {
            let when = first.at.flatMap { at in
                at > now ? " in \(MenuBarWindows.roughly(at.timeIntervalSince(now)))" : nil
            } ?? ""
            return Ahead(words: "\(first.window.captionName) may hit limit\(when)", isWarning: true)
        }
        guard let named = facts.last?.item, let filled = named.fuelRow(now: now).filled, filled < 100,
              let said = forecasts[named.key], said.isNews(beside: filled) else { return nil }
        return Ahead(words: "≈\(SafeInt.value(said.percent, rounding: .toNearestOrAwayFromZero))% by then", isWarning: false)
    }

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
        // A daemon that does not answer it yet, or not right now, leaves the menu as it was.
        let forecasts = (try? await daemon.limitsForecast().forecasts) ?? []
        func ahead(of account: String?, _ windows: [MenuBarWindowItem]) -> [String: PaceCard.AtReset] {
            let theirs = forecasts.filter { $0.account == account }
            let pairs = windows.compactMap { window in
                PaceCard.forecast(of: window, in: theirs, now: now).map { (window.key, $0) }
            }
            return Dictionary(pairs) { first, _ in first }
        }
        if each.count > 1 {
            let limits = try await daemon.limits().accounts
            return each.map { account in
                let windows = limits.first { $0.account == account.id }?.limits.items ?? MenuBarWindows.unread
                return MenuBlock(
                    id: account.id, name: account.label, signedIn: account.isActive ? true : nil,
                    clients: clients[account.id] ?? [], windows: windows, login: AccountLogin(account),
                    forecasts: ahead(of: account.id, windows))
            }
        }
        let shown = known.first { $0.id == (question.scope ?? answer.activeAccountId) }
        let name = known.count > 1 ? shown?.label : nil
        let windows = try await daemon.snapshot(account: question.scope).limits.items
        return [MenuBlock(
            id: shown?.id ?? "", name: name, signedIn: name == nil ? nil : shown?.isActive, clients: [],
            windows: windows, login: shown.flatMap(AccountLogin.init), forecasts: ahead(of: shown?.id, windows))]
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
                // Its moments to the minute: all that is drawn of them is an age, and a limit that
                // is read again with the same number is then the same item (`Date.toTheMinute`).
                usedPercentage: window.usedPercent, sampledAt: window.sampledAt.toTheMinute, resetsAt: window.resetsAt,
                duration: window.lengthSeconds.map(TimeInterval.init) ?? MenuBarWindows.duration(group: window.group),
                group: window.group, isScoped: isScoped, isActive: window.isActive == true,
                live: LiveEstimate(window)?.asDrawn(resetsAt: window.resetsAt))
        }
        // Every plan has a week, so one without it was not read yet. One with a week and no
        // session has no such limit, as Ultra.
        if sevenDay == nil { items += MenuBarWindows.unread.filter { $0.key == RateLimitWindowName.sevenDay } }
        return MenuBarWindows.ordered(items)
    }
}

extension LiveEstimate {
    /// What a window of `/v1/limits` says between two readings. Nil where it says nothing, as an
    /// engine from before the estimates does.
    init?(_ window: Snapshot.Window) {
        self.init(percent: window.livePercentage, isEstimate: window.liveIsEstimate, until: window.liveUntil,
                  low: window.liveLowPercent, high: window.liveHighPercent, asOf: window.liveAsOf)
    }
}
