import Foundation
import Synchronization

/// What a transcript line says about its turn beyond what the store keeps
/// (#543): read off the line, carried to the raw archive, and read by nothing
/// else yet.
///
/// The archive holds observations so a field Pacer has no use for today is
/// still there when it does, after Claude Code has deleted the transcript.
/// Every value is the line's own, as written: no mapping, no default, no
/// value worked out from another. Nil means the line did not carry the field
/// (or carried it in a shape Pacer doesn't read), never "standard" or "no".
///
/// Only numbers, enum-like labels and short ids. Never message text, prompts,
/// tool inputs or outputs, file contents, or paths beyond the raw `cwd` the
/// store already keeps (that is #221's territory, and a privacy line).
/// `docs/duckdb-archive.md` lists each field with the line key it comes from,
/// and the fields deliberately left in the transcript.
///
/// **One shared box per distinct value, not a copy per turn.** A full scan
/// holds every kept turn at once (about 705k on a real tree), and these
/// fields as plain stored properties would add about 300 bytes to each of
/// them. They barely vary: within a session nearly all of them repeat turn
/// after turn. So the values live in an immutable box, and equal values share
/// one (`intern`): a turn carries one pointer.
public struct LineObservations: Sendable, Hashable {

    /// The values, one per field. Plain data, so two equal sets of
    /// observations compare and hash equal whichever box holds them.
    public struct Fields: Sendable, Hashable {
        /// `message.stop_reason`: `end_turn`, `tool_use`, … on a finished
        /// message, nil on a mid-stream copy. The archive keeps it so it can
        /// tell a finished copy from a partial one (rule 7) itself.
        public var stopReason: String?
        /// `message.usage.service_tier`: `standard`, `priority`, `batch`.
        public var serviceTier: String?
        /// `message.usage.server_tool_use.web_search_requests` (web search
        /// bills per request).
        public var webSearchRequests: Int?
        /// `message.usage.server_tool_use.web_fetch_requests`.
        public var webFetchRequests: Int?
        /// How many model calls `message.usage.iterations` lists (#218): the
        /// array's length as written, nil when the line has no such array.
        public var iterationCount: Int?
        /// The `type` of the call this turn is (`message`,
        /// `fallback_message`): each call's own on a split response
        /// (`JSONLLineParser.expand`), the one call's on a single-call one.
        public var iterationType: String?
        /// `message.diagnostics.cache_miss_reason.type`: why the prompt cache
        /// missed (`messages_changed`, `tools_changed`, …).
        public var cacheMissReason: String?
        /// `isSidechain`: a subagent's turn.
        public var isSidechain: Bool?
        /// `agentId`: which subagent run, on a subagent's turns.
        public var agentId: String?
        /// `isApiErrorMessage`, as written (the entry's own flag reads a
        /// missing one as false).
        public var isApiError: Bool?
        /// `requestedModel`: the model asked for, which differs from
        /// `message.model` when another one answered.
        public var requestedModel: String?
        /// `advisorModel`: the advisor model the session ran with.
        public var advisorModel: String?
        /// `effort`: the reasoning effort setting (`medium`, `high`, `xhigh`,
        /// …).
        public var effort: String?
        /// `perTurnEffort`: the effort this turn ran at. On a real tree it
        /// equals `effort` wherever both are written, and is written on a few
        /// turns `effort` is not; both are kept, as written.
        public var perTurnEffort: String?
        /// `promptCacheRequested`: the cache lifetime asked for (`5m`, `1h`),
        /// which decides which cache-write tier the turn bills.
        public var promptCacheRequested: String?
        /// `sessionKind`: `bg` for a background session.
        public var sessionKind: String?
        /// `gitBranch`: the branch the session's `cwd` was on.
        public var gitBranch: String?
        /// `attributionAgent`: the subagent type (`general-purpose`,
        /// `Explore`, a user-defined agent's name).
        public var attributionAgent: String?
        /// `attributionSkill`: the skill the turn ran under.
        public var attributionSkill: String?
        /// `attributionPlugin`: the plugin the turn ran under.
        public var attributionPlugin: String?
        /// `attributionMcpServer`: the MCP server the turn was for.
        public var attributionMcpServer: String?
        /// `attributionMcpTool`: the MCP tool the turn was for.
        public var attributionMcpTool: String?
        /// Which transcript the line was read from, by where it sits under its
        /// root's `projects/` (#222): `main` (`<project>/<session>.jsonl`),
        /// `subagent` (`…/<session>/subagents/<agent>.jsonl`) or `workflow`
        /// (`…/subagents/workflows/<run>/<agent>.jsonl`); nil for any other
        /// layout. The file's path itself is never kept.
        public var fileKind: String?

        public init(
            stopReason: String? = nil, serviceTier: String? = nil,
            webSearchRequests: Int? = nil, webFetchRequests: Int? = nil,
            iterationCount: Int? = nil, iterationType: String? = nil,
            cacheMissReason: String? = nil, isSidechain: Bool? = nil, agentId: String? = nil,
            isApiError: Bool? = nil, requestedModel: String? = nil, advisorModel: String? = nil,
            effort: String? = nil, perTurnEffort: String? = nil,
            promptCacheRequested: String? = nil, sessionKind: String? = nil,
            gitBranch: String? = nil, attributionAgent: String? = nil,
            attributionSkill: String? = nil, attributionPlugin: String? = nil,
            attributionMcpServer: String? = nil, attributionMcpTool: String? = nil,
            fileKind: String? = nil
        ) {
            self.stopReason = stopReason
            self.serviceTier = serviceTier
            self.webSearchRequests = webSearchRequests
            self.webFetchRequests = webFetchRequests
            self.iterationCount = iterationCount
            self.iterationType = iterationType
            self.cacheMissReason = cacheMissReason
            self.isSidechain = isSidechain
            self.agentId = agentId
            self.isApiError = isApiError
            self.requestedModel = requestedModel
            self.advisorModel = advisorModel
            self.effort = effort
            self.perTurnEffort = perTurnEffort
            self.promptCacheRequested = promptCacheRequested
            self.sessionKind = sessionKind
            self.gitBranch = gitBranch
            self.attributionAgent = attributionAgent
            self.attributionSkill = attributionSkill
            self.attributionPlugin = attributionPlugin
            self.attributionMcpServer = attributionMcpServer
            self.attributionMcpTool = attributionMcpTool
            self.fileKind = fileKind
        }
    }

    private final class Box: Sendable {
        let fields: Fields
        init(_ fields: Fields) { self.fields = fields }
    }

    private let box: Box

    /// The values. Read-only: a changed copy is a new `LineObservations`.
    public var fields: Fields { box.fields }

    /// Observations equal to `fields`, sharing a box with every other equal
    /// set made since the table was last cleared.
    public init(_ fields: Fields) {
        box = Self.intern(fields)
    }

    /// A line that carried none of them: what every entry not read from a
    /// transcript holds (a restore, a test fixture).
    public static let none = LineObservations(Fields())

    /// Whether the line carried none of them.
    public var isEmpty: Bool { box.fields == Fields() }

    /// Copy with some fields changed.
    public func with(_ change: (inout Fields) -> Void) -> LineObservations {
        var copy = box.fields
        change(&copy)
        return LineObservations(copy)
    }

    public static func == (a: LineObservations, b: LineObservations) -> Bool {
        a.box === b.box || a.box.fields == b.box.fields
    }

    public func hash(into hasher: inout Hasher) { hasher.combine(box.fields) }

    // MARK: - Interning

    /// Distinct values seen, each with the one box that holds it. Bounded:
    /// past `internLimit` it starts again, which only costs sharing (a box
    /// already handed out stays valid, it just isn't found again).
    private static let table = Mutex<[Fields: Box]>([:])
    static let internLimit = 50_000

    private static func intern(_ fields: Fields) -> Box {
        table.withLock { table in
            if let known = table[fields] { return known }
            if table.count >= internLimit { table.removeAll(keepingCapacity: true) }
            let box = Box(fields)
            table[fields] = box
            return box
        }
    }
}
