import Foundation
import PacerClient
import PacerCore

// The two tiles at the top of the dashboard: what happens, and what it came to today.

/// What the last hour cost, and the session that runs.
public struct HappeningNow: Equatable, Sendable {
    public struct Question: Equatable, Sendable {
        /// Nil for all of them together.
        public var account: String?
        /// When it is asked, as nothing tells that an hour went by.
        public var minute: Date

        public init(account: String?, minute: Date) {
            self.account = account
            self.minute = minute
        }
    }

    public struct Session: Equatable, Sendable {
        public let id: String
        public let project: String
        /// Of all it ever did.
        public let costUSD: Double
        public let pricePendingModels: [String]
        public let firstAt: Date
        public let lastAt: Date

        /// "25 min", "1.4 hr", and from two days on whole days: "44 day". A session that was begun
        /// weeks ago and gone on with is a thing that happens, and "1063.3 hr" is not how anybody
        /// says it.
        public var length: String {
            let hours = lastAt.timeIntervalSince(firstAt) / 3600
            guard hours < 48 else { return "\(SafeInt.value(hours / 24, rounding: .toNearestOrAwayFromZero)) day" }
            guard hours < 1 else { return String(format: "%.1f hr", hours) }
            return "\(max(1, SafeInt.value(hours * 60, rounding: .toNearestOrAwayFromZero))) min"
        }
    }

    public struct Last: Equatable, Sendable {
        public let at: Date
        public let model: String?
    }

    public let account: String?
    /// Of the last hour, and up to a quarter of one more: use is kept by the quarter.
    public let costUSD: Double
    /// What of it has no price yet (`PacerPricePending`).
    public let pricePendingModels: [String]
    public let tokens: Int64
    public let requests: Int
    /// Whatever was used last, however long ago.
    public let last: Last?
    /// The one that did that, if it was in the last hour.
    public let session: Session?

    public init(_ daemon: PacerClient, _ question: Question) async throws {
        account = question.account
        let only: [UsageQuestion.Part: [String]] = .ofAccount(question.account)
        func latest(from: When?) async throws -> Usage.Row? {
            let usage = try await daemon.usage(UsageQuestion(from: from, by: [.model], only: only))
            return usage.rows.newest
        }
        let hour = try await daemon.usage(UsageQuestion(
            from: .at(question.minute.addingTimeInterval(-3600)), by: [.model, .session], only: only))
        costUSD = hour.rows.reduce(0) { $0 + ($1.costUSD ?? 0) }
        pricePendingModels = hour.rows.pendingModels
        tokens = hour.rows.reduce(0) { $0 + Int64($1.tokens) }
        requests = hour.rows.reduce(0) { $0 + $1.requests }

        var newest = hour.rows.newest
        let id = newest?.session
        if newest == nil {
            // The whole history only for somebody who was away for a week.
            let week = question.minute.addingTimeInterval(-7 * 86_400)
            newest = try await latest(from: .at(week))
            if newest == nil { newest = try await latest(from: nil) }
        }
        last = newest.flatMap { row in row.lastAt.map { Last(at: $0, model: row.model) } }

        guard let id else { session = nil; return }
        let whole = try await daemon.usage(UsageQuestion(by: [.session], only: [.session: [id]]))
        session = whole.sessionRows.first.map { row in
            Session(id: id, project: row.extra.projectName, costUSD: row.cost,
                    pricePendingModels: row.pricePendingModels, firstAt: row.extra.firstSeenAt, lastAt: row.extra.lastSeenAt)
        }
    }

    /// Something was used in the last ten minutes.
    public func isLive(at now: Date) -> Bool { Self.isFresh(last?.at, at: now) }

    /// The session, as long as it counts as one that runs.
    public func running(at now: Date) -> Session? {
        session.flatMap { Self.isFresh($0.lastAt, at: now) ? $0 : nil }
    }

    private static func isFresh(_ at: Date?, at now: Date) -> Bool {
        at.map { now.timeIntervalSince($0) < 600 } ?? false
    }
}

private extension [Usage.Row] {
    var newest: Usage.Row? { self.max { ($0.lastAt ?? .distantPast) < ($1.lastAt ?? .distantPast) } }
}

/// What today came to, beside what the owner wants to spend in a day.
public struct TodaysSum: Equatable, Sendable {
    public let account: String?
    public let used: TodaysUse
    /// From the alert for a day's cost. Nil while that one is off.
    public let budgetUSD: Double?

    public init(_ daemon: PacerClient, account: String?, now: Date = PacerClock.now) async throws {
        self.account = account
        used = try await TodaysUse(daemon, .init(account: account), now: now)
        let alert = try await daemon.setting(.alertDayCost).value
        budgetUSD = alert?["on"]?.bool == true ? alert?["usd"]?.number.flatMap { $0 > 0 ? $0 : nil } : nil
    }
}

/// What was spent this month beyond what the plan includes, of the account whose limits are shown:
/// the one looked at, and of all of them the one signed in, as 0.9 had it. Two accounts' extra use
/// is not one quota that was gone over.
public struct Overage: Equatable, Sendable {
    /// In US dollars. Nil where nothing was spent over it, or nobody knows.
    public let usd: Double?

    public init(_ daemon: PacerClient, account: String?) async throws {
        let answer = try await daemon.accounts()
        let whose = account ?? answer.activeAccountId
        usd = answer.accounts.first { $0.id == whose }?.overageUsd.flatMap { $0 > 0 ? $0 : nil }
    }
}
