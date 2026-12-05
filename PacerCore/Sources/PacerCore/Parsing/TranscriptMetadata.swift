import Foundation

/// What a transcript says about how its session ran, beyond the billed turns
/// (#275): what started each turn, every tool call and the size of what it
/// returned, and each subagent's spawn settings. The raw archive keeps them in
/// tables of their own beside `turn` (`turn_start`, `tool_use`, `tool_result`,
/// `agent`), because Claude Code deletes the transcripts after 30 days and
/// nothing else holds them.
///
/// **Metadata only, by rule.** Sizes (characters), enum-like labels as written,
/// ids the transcript already carries (`uuid`, `tool_use_id`, `agentId`,
/// `sessionId`, a task id), and tool and MCP server names. Never prompt text,
/// tool input or output, file contents, paths, or any other free text: a
/// Monitor's description, a peer's name and a subagent's description stay in
/// the transcript (#221 is where text would go, opt-in). Nothing here is sent
/// anywhere; these rows are local, like the rest of the archive.
///
/// Every value is read the same way by both ingest paths: the line scanner
/// (`TranscriptMetadataExtractor`) on live cycles, `ArchiveImporter`'s SQL on a
/// full scan. `ArchiveMetadataTests` pins them together.
///
/// Instants are whole microseconds since 1970 (`JSONLLineParser.timestampMicros`),
/// not `Date`: the archive stores microseconds, and a `Date` rounds through a
/// `Double` on the way.
public struct TurnStartRow: Sendable, Hashable {
    /// The line's `timestamp`.
    public var timestampMicros: Int64
    /// The line's `uuid`, lowercased: the row's identity. A resumed session or
    /// a forked subagent replays the line with the same `uuid` into another
    /// transcript; the archive keeps one row per `uuid`.
    public var uuid: String
    public var sessionId: String?
    /// Where the transcript sat (`ResolvedRoot.fileKind`): `main`, `subagent`,
    /// `workflow`. Never the path.
    public var fileKind: String?
    public var isSidechain: Bool?
    public var agentId: String?
    public var entrypoint: String?
    /// `origin.kind`: `human`, `peer`, `task-notification`, …
    public var originKind: String?
    /// `promptSource`: `typed`, `queued`, `system`, `sdk`, …
    public var promptSource: String?
    /// `turnOrigin`: `human`, `peer`, `task_notification`, `scheduled`, …
    public var turnOrigin: String?
    /// `scheduledTaskId`: which scheduled task fired the turn.
    public var scheduledTaskId: String?
    /// `wakeupSource`: `schedule_wakeup`, `loop_wakeup`.
    public var wakeupSource: String?
    public var isMeta: Bool?
    public var isCompactSummary: Bool?
    /// What kind of `<task-notification>` the message is, when it is one:
    /// `monitor` (it carries an `<event>`), `background_command`,
    /// `agent_finished`, else `other`. Nil for any other message. Worked out
    /// from the notification's tags only; its summary and event text are
    /// never kept (`TranscriptMetadataExtractor.notification`).
    public var notificationKind: String?
    /// The notification's `<status>` (`completed`, `failed`, `killed`, …),
    /// `<task-id>` and `<tool-use-id>`, each only when it is a short token
    /// (`TranscriptMetadataExtractor.isToken`).
    public var notificationStatus: String?
    public var notificationTaskId: String?
    public var notificationToolUseId: String?
    /// Characters (Unicode scalars) of the message's text: the content when
    /// it is a string, else the sum over its `text` blocks. Nil when the
    /// content is neither.
    public var textChars: Int64?

    public init(timestampMicros: Int64, uuid: String) {
        self.timestampMicros = timestampMicros
        self.uuid = uuid
    }
}

/// One `tool_use` block of an assistant message.
public struct ToolUseRow: Sendable, Hashable {
    public var timestampMicros: Int64
    /// The block's `id` (`toolu_…`): the row's identity, and what joins it to
    /// its `ToolResultRow`.
    public var toolUseId: String
    public var sessionId: String?
    public var fileKind: String?
    public var isSidechain: Bool?
    public var agentId: String?
    /// `<message.id>:<requestId>`, the turn's `dedup_key` in `turn`, when the
    /// line has both.
    public var turnKey: String?
    /// The tool's name, as written (`Bash`, `mcp__github__create_issue`).
    public var name: String?
    /// The MCP server of an `mcp__<server>__<tool>` name.
    public var mcpServer: String?
    /// `caller.type`: `direct`, …
    public var callerType: String?
    /// Characters (Unicode scalars) of every string value in `input`, at any
    /// depth; keys, numbers and punctuation not counted. Nil without `input`.
    public var inputChars: Int64?

    public init(timestampMicros: Int64, toolUseId: String) {
        self.timestampMicros = timestampMicros
        self.toolUseId = toolUseId
    }
}

/// One `tool_result` block of a user record.
public struct ToolResultRow: Sendable, Hashable {
    public var timestampMicros: Int64
    /// The block's `tool_use_id`: the row's identity.
    public var toolUseId: String
    public var sessionId: String?
    public var fileKind: String?
    public var isSidechain: Bool?
    public var agentId: String?
    /// Characters (Unicode scalars) of the result: its `content` when that is
    /// a string, else the sum over its `text` blocks (images and other blocks
    /// count nothing). Nil when `content` is missing or neither.
    public var resultChars: Int64?
    /// `is_error`, as written; nil when absent.
    public var isError: Bool?

    public init(timestampMicros: Int64, toolUseId: String) {
        self.timestampMicros = timestampMicros
        self.toolUseId = toolUseId
    }
}

/// A subagent's `agent-<id>.meta.json`, beside its transcript: how it was
/// spawned. Its `description` and `name` (text the model wrote), the worktree's
/// path and the workflow phase's label are never read.
public struct AgentRow: Sendable, Hashable {
    /// From the file's name, `agent-<id>.meta.json`: the `agentId` its lines carry.
    public var agentId: String
    /// The session directory the `subagents/` folder sits in.
    public var sessionId: String?
    /// `subagent`, or `workflow` for `subagents/workflows/<run>/`.
    public var fileKind: String?
    /// `<run>` of `subagents/workflows/<run>/` (`wf_…`).
    public var workflowRunId: String?
    public var agentType: String?
    /// `model`, as asked for (`sonnet`, `opus`, `inherit`, a model id).
    public var requestedModel: String?
    public var isFork: Bool?
    public var isBuiltIn: Bool?
    public var spawnDepth: Int64?
    /// `requestShape`: `background`, `foreground`.
    public var requestShape: String?
    public var requestNonInteractive: Bool?
    /// `toolUseId`: the `Agent` tool call that spawned it.
    public var toolUseId: String?
    public var parentAgentId: String?
    public var effort: String?
    public var pickedEffortModel: String?
    /// `spawnedWithWorktree`, as written. The worktree's path is not kept.
    public var spawnedWithWorktree: Bool?
    public var inWorkflowRun: Bool?

    public init(agentId: String) {
        self.agentId = agentId
    }
}

/// The metadata rows a scan read, one per identity (`TranscriptMetadataSelection`).
public struct TranscriptMetadata: Sendable, Equatable {
    public var turnStarts: [TurnStartRow] = []
    public var toolUses: [ToolUseRow] = []
    public var toolResults: [ToolResultRow] = []
    public var agents: [AgentRow] = []

    public init(turnStarts: [TurnStartRow] = [], toolUses: [ToolUseRow] = [],
                toolResults: [ToolResultRow] = [], agents: [AgentRow] = []) {
        self.turnStarts = turnStarts
        self.toolUses = toolUses
        self.toolResults = toolResults
        self.agents = agents
    }

    public var count: Int { turnStarts.count + toolUses.count + toolResults.count + agents.count }
    public var isEmpty: Bool { count == 0 }

    public mutating func append(_ other: TranscriptMetadata) {
        turnStarts.append(contentsOf: other.turnStarts)
        toolUses.append(contentsOf: other.toolUses)
        toolResults.append(contentsOf: other.toolResults)
        agents.append(contentsOf: other.agents)
    }
}

/// One value a copy is ranked by when two copies tie on time and file, in the
/// order SQL ranks it: NULL first, then false before true, numbers by value,
/// text by bytes (DuckDB's binary collation, as `ParsedUsageEntry.isKept`
/// compares paths).
enum MetadataTieValue: Comparable {
    case null
    case bool(Bool)
    case int(Int64)
    case text(String)

    init(_ value: String?) { self = value.map { .text($0) } ?? .null }
    init(_ value: Bool?) { self = value.map { .bool($0) } ?? .null }
    init(_ value: Int64?) { self = value.map { .int($0) } ?? .null }

    static func < (a: Self, b: Self) -> Bool {
        switch (a, b) {
        case (.null, .null): return false
        case (.null, _): return true
        case (_, .null): return false
        case let (.bool(x), .bool(y)): return !x && y
        case let (.int(x), .int(y)): return x < y
        case let (.text(x), .text(y)): return x.utf8.lexicographicallyPrecedes(y.utf8)
        // One column never holds two kinds.
        default: return false
        }
    }
}

/// A metadata row the selection reduces by identity.
protocol SelectableMetadataRow {
    var selectionKey: String { get }
    var timestampMicros: Int64 { get }
    /// Every other column, in `RawArchive`'s column order: what breaks a tie
    /// between two copies read from one file at one instant.
    var tieValues: [MetadataTieValue] { get }
}

extension SelectableMetadataRow {
    /// Whether this copy, read from `file`, is the one to keep over `other`,
    /// read from `otherFile`: the earliest, then the file whose path sorts
    /// first by bytes, as `ParsedUsageEntry.isKept` breaks a turn's ties
    /// (#334), then the row's own values. Total, so neither the order files
    /// are read in nor the ingest path changes which copy is kept.
    /// `ArchiveImporter.metadataSQL` ranks the same way.
    func isKept(from file: String, over other: Self, from otherFile: String) -> Bool {
        if timestampMicros != other.timestampMicros { return timestampMicros < other.timestampMicros }
        if file != otherFile { return file.utf8.lexicographicallyPrecedes(otherFile.utf8) }
        return tieValues.lexicographicallyPrecedes(other.tieValues)
    }
}

extension TurnStartRow: SelectableMetadataRow {
    var selectionKey: String { uuid }
    var tieValues: [MetadataTieValue] {
        [.init(sessionId), .init(fileKind), .init(isSidechain), .init(agentId), .init(entrypoint),
         .init(originKind), .init(promptSource), .init(turnOrigin), .init(scheduledTaskId),
         .init(wakeupSource), .init(isMeta), .init(isCompactSummary), .init(notificationKind),
         .init(notificationStatus), .init(notificationTaskId), .init(notificationToolUseId),
         .init(textChars)]
    }
}

extension ToolUseRow: SelectableMetadataRow {
    var selectionKey: String { toolUseId }
    var tieValues: [MetadataTieValue] {
        [.init(sessionId), .init(fileKind), .init(isSidechain), .init(agentId), .init(turnKey),
         .init(name), .init(mcpServer), .init(callerType), .init(inputChars)]
    }
}

extension ToolResultRow: SelectableMetadataRow {
    var selectionKey: String { toolUseId }
    var tieValues: [MetadataTieValue] {
        [.init(sessionId), .init(fileKind), .init(isSidechain), .init(agentId),
         .init(resultChars), .init(isError)]
    }
}

/// One copy per identity, by `SelectableMetadataRow.isKept`, in the order each
/// identity first appeared.
struct KeptMetadataCopies<Row: SelectableMetadataRow> {
    private(set) var rows: [Row] = []
    private var files: [String] = []
    private var slotByKey: [String: Int] = [:]

    mutating func offer(_ row: Row, from file: String) {
        if let slot = slotByKey[row.selectionKey] {
            if row.isKept(from: file, over: rows[slot], from: files[slot]) {
                rows[slot] = row
                files[slot] = file
            }
            return
        }
        slotByKey[row.selectionKey] = rows.count
        rows.append(row)
        files.append(file)
    }
}

/// The metadata rows of one scan, reduced to one copy per identity: a turn
/// start per `uuid`, a tool use and a tool result per `tool_use_id` (rule 1,
/// for metadata). Replays are common: on a real tree 30% of user records and
/// 41% of tool calls appear in more than one transcript (forked subagents
/// replay their parent's conversation, resumed sessions theirs), nearly
/// always at the same instant. Which copy is kept is decided by
/// `SelectableMetadataRow.isKept`, the same rule the bulk importer's SQL
/// ranks by, so the two ingest paths keep the same copy.
///
/// Agents are kept once per distinct row: a `meta.json` read again unchanged
/// is the same row.
public struct TranscriptMetadataSelection {
    private var turnStarts = KeptMetadataCopies<TurnStartRow>()
    private var toolUses = KeptMetadataCopies<ToolUseRow>()
    private var toolResults = KeptMetadataCopies<ToolResultRow>()
    private var agents: [AgentRow] = []
    private var seenAgents: Set<AgentRow> = []

    public init() {}

    public mutating func offer(_ line: TranscriptMetadataExtractor.LineRows, from file: String) {
        if let start = line.turnStart { turnStarts.offer(start, from: file) }
        for use in line.toolUses { toolUses.offer(use, from: file) }
        for result in line.toolResults { toolResults.offer(result, from: file) }
    }

    public mutating func offer(_ agent: AgentRow) {
        guard seenAgents.insert(agent).inserted else { return }
        agents.append(agent)
    }

    public var metadata: TranscriptMetadata {
        TranscriptMetadata(turnStarts: turnStarts.rows, toolUses: toolUses.rows,
                           toolResults: toolResults.rows, agents: agents)
    }
}
