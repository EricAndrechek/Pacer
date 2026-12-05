import Foundation

/// Canonical view of a parsed JSONL line that we care about for usage
/// tracking. Models the `assistant` message shape Claude Code writes per
/// API turn. All other line types ("user", "permission-mode",
/// "file-history-snapshot", attachments, etc.) decode to nil and are
/// dropped by the parser.
///
/// Field choices match ccusage's `usageDataSchema`
/// (apps/ccusage/src/data-loader.ts:167-193) plus the cache_creation
/// 5m/1h split that ccusage doesn't currently parse — Pacer keeps that
/// breakdown because Anthropic bills the two tiers at different rates.
public struct ParsedUsageEntry: Sendable, Equatable, Hashable {
    public let timestamp: Date
    public let model: String
    public let breakdown: TokenBreakdown

    /// Stored cost from Claude Code, when present. Anthropic doesn't
    /// always populate this — old lines often lack it. ccusage's `auto`
    /// cost mode prefers this when present, computes from tokens
    /// otherwise.
    public let storedCostUSD: Double?

    /// `${messageId}:${requestId}` when both are present, nil otherwise.
    /// **The most important field for correctness.** Sessions that get
    /// resumed cause Claude Code to write new JSONL files that replay
    /// prior turns; without dedup on this composite key, totals inflate
    /// 2-3× for active users. ccusage discovered this; we mirror.
    public let dedupKey: String?

    public let sessionId: String?
    /// Canonicalized project path — what aggregation and queries
    /// bucket on. Worktree segments stripped + user aliases applied.
    public let projectPath: String?
    /// The raw `cwd` Claude Code wrote in the JSONL line, BEFORE any
    /// canonicalization or alias resolution. Preserved so the
    /// project-detail view can show a sub-path breakdown (e.g. which
    /// subdirs of a git repo the user worked in) even after the
    /// canonical path collapsed them all into the repo root.
    ///
    /// Nil iff the JSONL line had no `cwd` — same condition that
    /// makes `projectPath` nil.
    public let originalProjectPath: String?
    public let claudeCodeVersion: String?
    /// The Claude Code data root this line was read from, or nil for the
    /// default root (`~/.claude`).
    ///
    /// Carries the ONE fact that separates two accounts running at the same
    /// time. A session pinned to its own `CLAUDE_CONFIG_DIR` writes to that
    /// profile's own `projects/` directory, and that directory belongs to
    /// exactly one account — so the root a turn was found under is decisive
    /// where a timestamp is not, because with concurrent sessions the
    /// activation trail has two answers for the same instant.
    ///
    /// Nil means the default login, which is the only case the trail can
    /// answer on time alone.
    public let rootPath: String?
    /// Which client wrote the line: `"cli"`, `"claude-desktop"`, `"sdk-cli"`,
    /// `"local-agent"` (Desktop's agent mode), or nil on lines older than the
    /// field.
    ///
    /// Claude Desktop runs its own Claude Code and writes its transcripts into
    /// the same `~/.claude/projects` as the CLI, but bills its own login, which
    /// need not be the CLI's. The timestamp and the root both point at the
    /// default login for those turns, so this is the only field on the line
    /// that says they are not the CLI's. See `DesktopSessionDirectory`.
    public let entrypoint: String?
    public let isApiErrorMessage: Bool
    /// `usage.speed`: `"fast"` for a fast-mode response, `"standard"` (or
    /// nil, on lines older than the field) otherwise. Fast mode bills at a
    /// premium (#218); see `PriceLedger.cost`.
    public let speed: String?
    /// `usage.inference_geo`: where the request ran when the caller asked
    /// for data residency (`"us"` costs 1.1x on Claude 4.6+), nil otherwise.
    public let inferenceGeo: String?
    /// `usage.output_tokens_details.thinking_tokens`: the thinking share of
    /// `output_tokens` (a subset, so cost is unaffected: thinking bills at the
    /// output rate). Nil when the line does not report it, which is every line
    /// from a Claude Code that predates the field; 0 only when reported as 0.
    /// Not part of `TokenBreakdown`, so no total, rollup or price can count it
    /// a second time.
    public let thinkingTokens: Int?
    /// One of several model calls split out of a multi-iteration response
    /// (`JSONLLineParser.expand`).
    public let isIterationPart: Bool
    /// The rest of what the line says about the turn, for the raw archive
    /// only (#543): stop reason, service tier, server tool calls, subagent,
    /// effort, attribution. Nothing the store keeps or any total reads. See
    /// `LineObservations`.
    public let observed: LineObservations

    /// Whether this line is the **finished** message rather than a
    /// mid-stream snapshot of it — i.e. whether `message.stop_reason` was
    /// set.
    ///
    /// Claude Code appends the same assistant message to the transcript
    /// several times while it streams. Every copy shares a `dedupKey`, and
    /// `input`/`cache_read` are identical across them, but `output_tokens`
    /// climbs to its real value only on the last one:
    ///
    ///     18:31:20.543  output=1    stop_reason=null
    ///     18:31:22.947  output=1    stop_reason=null
    ///     18:31:23.564  output=289  stop_reason="tool_use"
    ///
    /// Dedup used to be first-wins (inherited from ccusage, which is right
    /// for *replayed* duplicates and wrong for *streamed* ones), so we kept
    /// the `output=1` row and dropped the `output=289` one. Measured on a
    /// frozen 1,697-file corpus that discarded 29.5M output tokens — 63% of
    /// the output total actually recorded.
    ///
    /// Verified across that corpus: of 54,046 dedup keys, **zero** had a
    /// complete copy whose output wasn't also the maximum, so this flag and
    /// "highest output wins" never disagree. 6.3% of keys never get a
    /// complete copy at all (interrupted messages), which is why incomplete
    /// lines are still kept rather than filtered — see
    /// `supersedes(_:)`.
    public let isComplete: Bool

    /// Should this entry replace `other`, which shares its `dedupKey`?
    ///
    /// Prefer the finished message; between two equally-finished (or two
    /// equally-unfinished) copies prefer the larger output, which is what a
    /// later stream snapshot always is. Total and deterministic, so scan
    /// order can't change the result.
    public func supersedes(_ other: ParsedUsageEntry) -> Bool {
        if isComplete != other.isComplete { return isComplete }
        return breakdown.outputTokens > other.breakdown.outputTokens
    }

    /// Explicit init — defaulting `originalProjectPath` keeps old
    /// test fixtures compiling without touching their named-argument
    /// call sites.
    public init(
        timestamp: Date,
        model: String,
        breakdown: TokenBreakdown,
        storedCostUSD: Double? = nil,
        dedupKey: String? = nil,
        sessionId: String? = nil,
        projectPath: String? = nil,
        originalProjectPath: String? = nil,
        claudeCodeVersion: String? = nil,
        rootPath: String? = nil,
        entrypoint: String? = nil,
        isApiErrorMessage: Bool = false,
        isComplete: Bool = true,
        speed: String? = nil,
        inferenceGeo: String? = nil,
        isIterationPart: Bool = false,
        thinkingTokens: Int? = nil,
        observed: LineObservations = .none
    ) {
        self.thinkingTokens = thinkingTokens
        self.observed = observed
        self.isComplete = isComplete
        self.speed = speed
        self.inferenceGeo = inferenceGeo
        self.isIterationPart = isIterationPart
        self.timestamp = timestamp
        self.model = model
        self.breakdown = breakdown
        self.storedCostUSD = storedCostUSD
        self.dedupKey = dedupKey
        self.sessionId = sessionId
        self.projectPath = projectPath
        self.originalProjectPath = originalProjectPath
        self.claudeCodeVersion = claudeCodeVersion
        self.rootPath = rootPath
        self.entrypoint = entrypoint
        self.isApiErrorMessage = isApiErrorMessage
    }

    /// Whether this entry carries something a row stored before #218 can't
    /// have: a fast-mode or residency marker, or a per-iteration split. A
    /// re-read of history patches those onto the stored row.
    ///
    /// Residency counts only where pricing reads it: through
    /// `Region(usageGeo:)`, which prices anything but `us`/`eu` as global.
    /// Claude Code writes `"not_available"` on about a third of turns, and
    /// counting that as detail had the upgrade rewrite 262k of a real store's
    /// 744k rows — a whole-table fetch, then the largest save of the cycle —
    /// to change nothing any cost reads.
    public var carriesPricingDetail: Bool {
        speed?.lowercased() == "fast"
            || (inferenceGeo.flatMap(CanonicalModelID.Region.init(usageGeo:)).map { $0 != .global } ?? false)
            || isIterationPart
    }

    /// The `entrypoint` Claude Desktop's built-in Claude Code writes.
    public static let desktopEntrypoint = "claude-desktop"
    /// The `entrypoint` Claude Desktop's agent mode (Cowork) writes (#250).
    public static let desktopAgentEntrypoint = "local-agent"

    /// Whether Claude Desktop wrote this line rather than the CLI: its Claude
    /// Code, or its agent mode. Either way the CLI's trail is the wrong
    /// answer for the turn's account.
    public var isFromDesktop: Bool {
        entrypoint == Self.desktopEntrypoint || entrypoint == Self.desktopAgentEntrypoint
    }
}

/// The five billable token categories Anthropic prices independently:
/// input, output, cache_read, and cache_creation split into 5m / 1h
/// ephemeral tiers. Older Claude Code lines (pre-2.1.x) only emit the
/// summed `cache_creation_input_tokens`; the parser treats that as the
/// 5m tier (cheaper) so we don't over-estimate cost on legacy data.
public struct TokenBreakdown: Sendable, Equatable, Hashable {
    public var inputTokens: Int64
    public var outputTokens: Int64
    public var cacheReadTokens: Int64
    public var cacheCreation5mTokens: Int64
    public var cacheCreation1hTokens: Int64

    public init(
        inputTokens: Int64 = 0,
        outputTokens: Int64 = 0,
        cacheReadTokens: Int64 = 0,
        cacheCreation5mTokens: Int64 = 0,
        cacheCreation1hTokens: Int64 = 0
    ) {
        self.inputTokens = inputTokens
        self.outputTokens = outputTokens
        self.cacheReadTokens = cacheReadTokens
        self.cacheCreation5mTokens = cacheCreation5mTokens
        self.cacheCreation1hTokens = cacheCreation1hTokens
    }

    public static let zero = TokenBreakdown()

    /// Every token, all five categories. **This is what "tokens" means** on
    /// every surface that shows, ranks or charts a token count (#215), and
    /// what ccusage's `totalTokens` is.
    ///
    /// Three definitions used to coexist — input + output, input + output +
    /// cache reads, and this one — so the same project read differently on
    /// two screens, and Top Days ranked by input + output put months-old days
    /// first while cache reads and writes, ~98% of a real store's tokens and
    /// what drives cost, went uncounted.
    public var all: Int64 {
        inputTokens + outputTokens + cacheReadTokens + cacheWrite
    }

    /// Input + output: the tokens no cache served or stored. A surface that
    /// shows this labels it "uncached tokens", never just "tokens".
    public var uncached: Int64 {
        inputTokens + outputTokens
    }

    /// Both cache-write tiers.
    public var cacheWrite: Int64 {
        cacheCreation5mTokens + cacheCreation1hTokens
    }

    public static func + (a: TokenBreakdown, b: TokenBreakdown) -> TokenBreakdown {
        var sum = a
        sum.add(b)
        return sum
    }

    public static func += (a: inout TokenBreakdown, b: TokenBreakdown) { a.add(b) }

    public mutating func add(_ other: TokenBreakdown) {
        inputTokens += other.inputTokens
        outputTokens += other.outputTokens
        cacheReadTokens += other.cacheReadTokens
        cacheCreation5mTokens += other.cacheCreation5mTokens
        cacheCreation1hTokens += other.cacheCreation1hTokens
    }
}

/// On-the-wire shape of one JSONL line, decoded with full leniency:
/// every field is optional so a malformed or new-shape line decodes to
/// "type: nil, message: nil" without throwing.
struct RawJSONLine: Decodable {
    let type: String?
    let timestamp: String?
    let sessionId: String?
    let cwd: String?
    let version: String?
    let costUSD: Double?
    let requestId: String?
    let entrypoint: String?
    let isApiErrorMessage: Bool?
    let message: RawMessage?
    /// The envelope's archive-only fields (#543), see `LineObservations`.
    let isSidechain: Bool?
    let agentId: String?
    let requestedModel: String?
    let advisorModel: String?
    let effort: String?
    let perTurnEffort: String?
    let promptCacheRequested: String?
    let sessionKind: String?
    let gitBranch: String?
    let attributionAgent: String?
    let attributionSkill: String?
    let attributionPlugin: String?
    let attributionMcpServer: String?
    let attributionMcpTool: String?

    enum CodingKeys: String, CodingKey {
        case type, timestamp, sessionId, cwd, version, costUSD, requestId, entrypoint,
             isApiErrorMessage, message, isSidechain, agentId, requestedModel, advisorModel,
             effort, perTurnEffort,
             promptCacheRequested, sessionKind, gitBranch, attributionAgent, attributionSkill,
             attributionPlugin, attributionMcpServer, attributionMcpTool
    }

    /// The fields Pacer counts by decode as they always have (a bad one fails
    /// the line). The archive-only ones (#543) are decoded leniently: a shape
    /// Pacer doesn't expect drops that field, never the billable turn (rule 6).
    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        type = try c.decodeIfPresent(String.self, forKey: .type)
        timestamp = try c.decodeIfPresent(String.self, forKey: .timestamp)
        sessionId = try c.decodeIfPresent(String.self, forKey: .sessionId)
        cwd = try c.decodeIfPresent(String.self, forKey: .cwd)
        version = try c.decodeIfPresent(String.self, forKey: .version)
        costUSD = try c.decodeIfPresent(Double.self, forKey: .costUSD)
        requestId = try c.decodeIfPresent(String.self, forKey: .requestId)
        entrypoint = try c.decodeIfPresent(String.self, forKey: .entrypoint)
        isApiErrorMessage = try c.decodeIfPresent(Bool.self, forKey: .isApiErrorMessage)
        message = try c.decodeIfPresent(RawMessage.self, forKey: .message)
        func lenient<T: Decodable>(_ key: CodingKeys) -> T? {
            (try? c.decodeIfPresent(T.self, forKey: key)) ?? nil
        }
        isSidechain = lenient(.isSidechain)
        agentId = lenient(.agentId)
        requestedModel = lenient(.requestedModel)
        advisorModel = lenient(.advisorModel)
        effort = lenient(.effort)
        perTurnEffort = lenient(.perTurnEffort)
        promptCacheRequested = lenient(.promptCacheRequested)
        sessionKind = lenient(.sessionKind)
        gitBranch = lenient(.gitBranch)
        attributionAgent = lenient(.attributionAgent)
        attributionSkill = lenient(.attributionSkill)
        attributionPlugin = lenient(.attributionPlugin)
        attributionMcpServer = lenient(.attributionMcpServer)
        attributionMcpTool = lenient(.attributionMcpTool)
    }

    struct RawMessage: Decodable {
        let id: String?
        let model: String?
        let usage: RawUsage?
        /// `"end_turn"` / `"tool_use"` / … once the message finishes, `nil`
        /// while it is still streaming. This is the *completeness* signal:
        /// Claude Code writes the same assistant message to the transcript
        /// several times as it streams, and only the final line carries the
        /// real `output_tokens`. See `ParsedUsageEntry.isComplete`.
        let stop_reason: String?
        /// `diagnostics.cache_miss_reason.type`, archive-only (#543).
        let cacheMissReason: String?

        enum CodingKeys: String, CodingKey { case id, model, usage, stop_reason, diagnostics }

        init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            id = try c.decodeIfPresent(String.self, forKey: .id)
            model = try c.decodeIfPresent(String.self, forKey: .model)
            usage = try c.decodeIfPresent(RawUsage.self, forKey: .usage)
            stop_reason = try c.decodeIfPresent(String.self, forKey: .stop_reason)
            cacheMissReason = (try? c.decodeIfPresent(RawDiagnostics.self, forKey: .diagnostics))?
                .flatMap { $0.cacheMissReason }
        }
    }

    /// `message.diagnostics`, of which only the cache-miss reason's `type` is
    /// read. Lenient throughout.
    struct RawDiagnostics: Decodable {
        let cacheMissReason: String?
        enum CodingKeys: String, CodingKey { case cache_miss_reason }
        enum ReasonKeys: String, CodingKey { case type }
        init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            let reason = try? c.nestedContainer(keyedBy: ReasonKeys.self, forKey: .cache_miss_reason)
            cacheMissReason = (try? reason?.decodeIfPresent(String.self, forKey: .type)) ?? nil
        }
    }

    struct RawUsage: Decodable {
        let input_tokens: Int64?
        let output_tokens: Int64?
        let cache_read_input_tokens: Int64?
        let cache_creation_input_tokens: Int64?
        let cache_creation: RawCacheCreation?
        let speed: String?
        let inference_geo: String?
        /// `output_tokens_details.thinking_tokens`, decoded leniently: an
        /// unexpected shape drops this field, never the billable turn.
        let thinking_tokens: Int?
        /// One entry per model call behind this response — e.g. a `message`
        /// attempt on one model and a `fallback_message` on another (#218).
        let iterations: [RawIteration]?
        /// How many elements `iterations` has as written, readable or not;
        /// nil when it is missing or not an array. Archive-only (#543).
        let iterationCount: Int?
        /// On a single-call response, that call's `type` as written, read on
        /// its own: a call whose token counts don't decode still says which
        /// call it was, as the bulk importer reads it
        /// (`ArchiveImporter.observedSQL`). Nil otherwise. Archive-only (#543).
        let singleIterationType: String?
        /// `service_tier` and `server_tool_use`'s counts, archive-only (#543).
        let service_tier: String?
        let webSearchRequests: Int?
        let webFetchRequests: Int?

        enum CodingKeys: String, CodingKey {
            case input_tokens, output_tokens, cache_read_input_tokens,
                 cache_creation_input_tokens, cache_creation, speed, inference_geo, iterations,
                 output_tokens_details, service_tier, server_tool_use
        }

        /// The token counts decode as before (a bad one fails the line, as it
        /// always has). The newer fields are decoded leniently: a shape Pacer
        /// doesn't expect drops that field, never the whole billable turn.
        init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            input_tokens = try c.decodeIfPresent(Int64.self, forKey: .input_tokens)
            output_tokens = try c.decodeIfPresent(Int64.self, forKey: .output_tokens)
            cache_read_input_tokens = try c.decodeIfPresent(Int64.self, forKey: .cache_read_input_tokens)
            cache_creation_input_tokens = try c.decodeIfPresent(Int64.self, forKey: .cache_creation_input_tokens)
            cache_creation = try? c.decodeIfPresent(RawCacheCreation.self, forKey: .cache_creation)
            speed = try? c.decodeIfPresent(String.self, forKey: .speed)
            inference_geo = try? c.decodeIfPresent(String.self, forKey: .inference_geo)
            thinking_tokens = (try? c.decodeIfPresent(RawOutputDetails.self, forKey: .output_tokens_details))?
                .flatMap { $0.thinking_tokens }
            let list = (try? c.decodeIfPresent(LenientList<RawIteration>.self, forKey: .iterations)) ?? nil
            iterations = list?.items
            iterationCount = list?.count
            if list?.count != 1 {
                singleIterationType = nil
            } else if let call = list?.items.first {
                singleIterationType = call.type
            } else {
                // The one call didn't decode (rare): its `type` on its own.
                let typeOnly = (try? c.decodeIfPresent(LenientList<RawIterationType>.self,
                                                       forKey: .iterations)) ?? nil
                singleIterationType = typeOnly?.items.first?.type
            }
            service_tier = (try? c.decodeIfPresent(String.self, forKey: .service_tier)) ?? nil
            let tools = (try? c.decodeIfPresent(RawServerToolUse.self, forKey: .server_tool_use)) ?? nil
            webSearchRequests = tools?.web_search_requests
            webFetchRequests = tools?.web_fetch_requests
        }
    }

    /// `usage.server_tool_use`, each count decoded leniently.
    struct RawServerToolUse: Decodable {
        let web_search_requests: Int?
        let web_fetch_requests: Int?
        enum CodingKeys: String, CodingKey { case web_search_requests, web_fetch_requests }
        init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            web_search_requests = (try? c.decodeIfPresent(Int.self, forKey: .web_search_requests)) ?? nil
            web_fetch_requests = (try? c.decodeIfPresent(Int.self, forKey: .web_fetch_requests)) ?? nil
        }
    }

    struct RawOutputDetails: Decodable {
        let thinking_tokens: Int?
        init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            thinking_tokens = try? c.decodeIfPresent(Int.self, forKey: .thinking_tokens)
        }
        enum CodingKeys: String, CodingKey { case thinking_tokens }
    }

    struct RawIteration: Decodable {
        let type: String?
        let model: String?
        let input_tokens: Int64?
        let output_tokens: Int64?
        let cache_read_input_tokens: Int64?
        let cache_creation_input_tokens: Int64?
        let cache_creation: RawCacheCreation?
    }

    /// A call's `type` alone, decoded leniently: for a call `RawIteration`
    /// can't read (a token count of another shape), whose `type` is still the
    /// line's own.
    struct RawIterationType: Decodable {
        let type: String?
        enum CodingKeys: String, CodingKey { case type }
        init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            type = (try? c.decodeIfPresent(String.self, forKey: .type)) ?? nil
        }
    }

    /// An array whose unreadable elements are skipped rather than failing it.
    struct LenientList<T: Decodable>: Decodable {
        let items: [T]
        /// Every element, read or skipped.
        let count: Int
        init(from decoder: Decoder) throws {
            var c = try decoder.unkeyedContainer()
            var out: [T] = []
            while !c.isAtEnd {
                if let item = try? c.decode(T.self) { out.append(item) }
                else { _ = try? c.decode(Skip.self) }
            }
            items = out
            count = c.count ?? out.count
        }
        private struct Skip: Decodable {}
    }

    struct RawCacheCreation: Decodable {
        let ephemeral_5m_input_tokens: Int64?
        let ephemeral_1h_input_tokens: Int64?
    }
}
