import Foundation

/// When a question begins or ends: a day of this computer's time zone, which is in it, or a
/// moment, to the quarter of an hour.
public enum When: Hashable, Sendable {
    /// As `2026-12-18`.
    case day(String)
    case at(Date)

    var parameter: String {
        switch self {
        case .day(let day): day
        case .at(let moment): moment.formatted(.iso8601)
        }
    }
}

/// What to ask `/v1/usage`. Without anything it is one row with all there ever was.
///
/// Two that are equal ask for the same, so one can be in the key of a view's `.task(id:)`.
public struct UsageQuestion: Hashable, Sendable {
    public enum Grain: String, Sendable { case all, month, day, hour, quarter }
    public enum Part: String, Sendable {
        case agent, account, project, model, session, folder
        /// Where in its project a folder is, which is one in all worktrees. Only for `by`, and not
        /// together with `folder`.
        case subfolder
    }

    public var from: When?
    public var to: When?
    public var grain: Grain
    public var by: [Part]
    /// Only what is of one of these. Several of one part add up.
    public var only: [Part: [String]]

    public init(from: When? = nil, to: When? = nil, grain: Grain = .all, by: [Part] = [],
                only: [Part: [String]] = [:]) {
        self.from = from
        self.to = to
        self.grain = grain
        self.by = by
        self.only = only
    }

    var parameters: [(String, String?)] {
        [("from", from?.parameter), ("to", to?.parameter), ("grain", grain.rawValue),
         ("by", by.isEmpty ? nil : by.map(\.rawValue).joined(separator: ","))]
            + only.sorted { $0.key.rawValue < $1.key.rawValue }
                .flatMap { part, ids in ids.map { (part.rawValue, $0) } }
    }
}

/// `/v1/usage`: what was used, by stretches of time and by whatever was asked for.
public struct Usage: Decodable, Sendable, Equatable {
    public let generatedAt: Date
    public let from: Date?
    public let to: Date?
    /// The oldest first. A stretch in which nothing was used has none.
    public let rows: [Row]
    /// Of `by: [.project]` and `[.session]`: what to show for the ids.
    public let projects: [Project]?
    /// Of `by: [.session]`.
    public let sessions: [Session]?
    /// Of `by: [.subfolder]`.
    public let subfolders: [Subfolder]?
    public let allUnderstood: Bool?
    public let notUnderstood: [NotUnderstood]?

    public struct Row: Decodable, Sendable, Equatable {
        /// The stretch, by `grain`: `2026-12`, `2026-12-18`, or when the hour or the quarter began.
        public let month: String?
        public let date: String?
        public let at: Date?
        /// The ids of what it is by. Nil where nobody knows it.
        public let agent: String?
        public let account: String?
        public let project: String?
        public let model: String?
        public let session: String?
        public let folder: String?
        /// Below the top of its repository, and empty at the top.
        public let subfolder: String?

        public let requests: Int
        /// Do not add up over rows, as one session can be in several.
        public let sessions: Int
        public let firstAt: Date?
        public let lastAt: Date?

        public let input: Int
        public let output: Int
        public let cacheRead: Int
        public let cacheCreation5m: Int
        public let cacheCreation1h: Int
        /// How much of `output` it is.
        public let thinking: Int?
        /// Input of an agent that does not say whether it came from a cache, in none of the others.
        public let inputMixed: Int?

        /// By the price at the time of each request. Nil when none of them has a known one.
        public let costUSD: Double?
        public let cost: Cost?
        /// How many requests are in no cost, because nobody knows their price.
        public let unpriced: Int

        /// All tokens there are.
        public var tokens: Int { input + output + cacheRead + cacheCreation5m + cacheCreation1h + (inputMixed ?? 0) }
    }

    /// What each kind of token cost.
    public struct Cost: Decodable, Sendable, Equatable {
        public let input: Double
        public let output: Double
        public let cacheRead: Double
        public let cacheCreation5m: Double
        public let cacheCreation1h: Double
    }

    public struct Project: Decodable, Sendable, Equatable, Identifiable {
        public let id: String
        public let name: String
        public let path: String?
        public let repository: String?
    }

    public struct Session: Decodable, Sendable, Equatable, Identifiable {
        public let id: String
        /// What a person called it.
        public let name: String?
        /// The version of the agent that it ended with.
        public let client: String?
        public let model: String?
        /// The one it was in last.
        public let project: String?
    }

    public struct Subfolder: Decodable, Sendable, Equatable, Identifiable {
        public let id: String
        /// That folder in the repository itself, on this computer.
        public let path: String?
        /// In how many other worktrees of it it was used. Nil without any.
        public let worktrees: Int?
    }
}
