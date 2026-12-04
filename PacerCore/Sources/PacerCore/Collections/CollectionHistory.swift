import Foundation
import SwiftData

/// What the History tab draws when it is scoped to a project collection (#200).
///
/// History's cards read the daily rollups (`DailyAggregate`, one row per day
/// and model), which have no project dimension. A collection's days come from
/// `ProjectDailyAggregate` (or `AccountProjectDailyAggregate` when an account
/// is scoped) instead: the rows of the collection's member projects, each
/// split by model through its `modelBreakdownJSON`, folded back into the same
/// `DailyRow` shape, so every card runs the code it runs unscoped. No new
/// rollup, no new index: the read is the rollups' existing `date` index, and
/// the fold is O(project-day rows in the window).
public struct CollectionHistoryData: Sendable {
    /// The inputs this was built for. A view shows it only while they still
    /// match what is selected: a read for an earlier collection or account
    /// lands late and must not be drawn (AGENTS.md, "An async answer checks it
    /// is still wanted").
    public struct Key: Sendable, Hashable {
        public let collectionId: String
        public let accountId: String?
        /// First day read, `nil` for all time.
        public let since: String?
        public init(collectionId: String, accountId: String?, since: String?) {
            self.collectionId = collectionId
            self.accountId = accountId
            self.since = since
        }
    }

    /// A session's span, the two fields the heatmap buckets it by.
    public struct SessionSpan: Sendable {
        public let sessionId: String
        public let firstSeenAt: Date
        public let lastSeenAt: Date
        public init(sessionId: String, firstSeenAt: Date, lastSeenAt: Date) {
            self.sessionId = sessionId
            self.firstSeenAt = firstSeenAt
            self.lastSeenAt = lastSeenAt
        }
    }

    public let key: Key
    /// A new value per read, so a card keys its refresh on it even when the
    /// numbers came out identical.
    public let serial = UUID()
    /// The collection's resolved leaf projects.
    public let members: Set<String>
    /// Days of the window, by model, summed over the members.
    public let rows: [DailyRow]
    /// The members' sessions with a turn in the window.
    public let sessions: [SessionSpan]
    /// Distinct members with a project-day row, by day, for the "projects" count
    /// of whichever range a card shows.
    public let projectDays: [(date: String, path: String)]

    public init(key: Key, members: Set<String>, rows: [DailyRow], sessions: [SessionSpan],
                projectDays: [(date: String, path: String)]) {
        self.key = key
        self.members = members
        self.rows = rows
        self.sessions = sessions
        self.projectDays = projectDays
    }
}

public enum CollectionHistory {

    /// The members' project-day rows as daily rows by model: for each
    /// (date, model), the sum over the members of that model's share of the
    /// project-day.
    ///
    /// A row whose split does not decode (or is missing, as on a row written
    /// before the split was stored) still counts, under `unknownModel`, so a
    /// day's total is always the sum of its project rows (the invariant the
    /// tests pin) rather than silently short.
    public static let unknownModel = "unknown"

    public static func dailyRows(
        from rows: [any ProjectDailyReadable], members: Set<String>
    ) -> [DailyRow] {
        let decoder = JSONDecoder()
        var byKey: [String: (date: String, model: String, sum: CostBreakdown)] = [:]
        for row in rows where members.contains(row.projectPath) {
            var models = ProjectModelBreakdowns.decode(row.modelBreakdownJSON, using: decoder) ?? [:]
            let modelTokens = models.values.reduce(TokenBreakdown.zero) { $0 + $1.tokens }
            if models.isEmpty || modelTokens != row.tokens {
                models = [unknownModel: CostBreakdown(cost: row.costComponents, tokens: row.tokens)]
            }
            for (model, b) in models {
                let k = "\(row.date)|\(model)"
                var entry = byKey[k] ?? (row.date, model, .zero)
                entry.sum += b
                byKey[k] = entry
            }
        }
        return byKey.values.map { e in
            DailyRow(
                date: e.date, model: e.model,
                inputTokens: e.sum.tokens.inputTokens, outputTokens: e.sum.tokens.outputTokens,
                cacheReadTokens: e.sum.tokens.cacheReadTokens,
                cacheCreation5mTokens: e.sum.tokens.cacheCreation5mTokens,
                cacheCreation1hTokens: e.sum.tokens.cacheCreation1hTokens,
                totalCostUSD: e.sum.cost.total, cost: e.sum.cost)
        }
        .sorted { $0.date != $1.date ? $0.date > $1.date : $0.model < $1.model }
    }

    /// One read of everything the scoped History needs, in its own context so
    /// it can run off the main actor. Resolving the collection against the
    /// projects present in the window is enough: a rule-matched project with no
    /// activity in the window contributes nothing to it anyway.
    public static func load(
        container: ModelContainer, collectionId: String, accountId: String?, since: Date?
    ) -> CollectionHistoryData {
        let context = ModelContext(container)
        let sinceKey = since.map(TokenSample.formatDate)
        let key = CollectionHistoryData.Key(
            collectionId: collectionId, accountId: accountId, since: sinceKey)

        let rows: [any ProjectDailyReadable]
        if let accountId {
            let d = sinceKey.map { cutoff in
                FetchDescriptor<AccountProjectDailyAggregate>(predicate: #Predicate {
                    $0.date >= cutoff && $0.accountId == accountId
                })
            } ?? FetchDescriptor<AccountProjectDailyAggregate>(predicate: #Predicate {
                $0.accountId == accountId
            })
            rows = (try? context.fetch(d)) ?? []
        } else {
            let d = sinceKey.map { cutoff in
                FetchDescriptor<ProjectDailyAggregate>(predicate: #Predicate { $0.date >= cutoff })
            } ?? FetchDescriptor<ProjectDailyAggregate>()
            rows = (try? context.fetch(d)) ?? []
        }

        let collections = (try? context.fetch(FetchDescriptor<ProjectCollection>())) ?? []
        let byID = Dictionary(collections.map { ($0.id, $0) }, uniquingKeysWith: { a, _ in a })
        let known = Array(Set(rows.map(\.projectPath)))
        let members = CollectionResolver.resolve(collectionId, collections: byID, knownPaths: known)

        let daily = dailyRows(from: rows, members: members)
        let projectDays = rows.filter { members.contains($0.projectPath) }
            .map { (date: $0.date, path: $0.projectPath) }

        var spans: [CollectionHistoryData.SessionSpan] = []
        if let accountId {
            let d = since.map { s in
                FetchDescriptor<AccountSessionInfo>(predicate: #Predicate {
                    $0.accountId == accountId && $0.lastSeenAt >= s
                })
            } ?? FetchDescriptor<AccountSessionInfo>(predicate: #Predicate { $0.accountId == accountId })
            for s in (try? context.fetch(d)) ?? [] where members.contains(s.projectPath) {
                spans.append(.init(sessionId: s.sessionId, firstSeenAt: s.firstSeenAt, lastSeenAt: s.lastSeenAt))
            }
        } else {
            let d = since.map { s in
                FetchDescriptor<SessionInfo>(predicate: #Predicate { $0.lastSeenAt >= s })
            } ?? FetchDescriptor<SessionInfo>()
            for s in (try? context.fetch(d)) ?? [] where members.contains(s.projectPath) {
                spans.append(.init(sessionId: s.sessionId, firstSeenAt: s.firstSeenAt, lastSeenAt: s.lastSeenAt))
            }
        }
        return CollectionHistoryData(
            key: key, members: members, rows: daily, sessions: spans, projectDays: projectDays)
    }
}
