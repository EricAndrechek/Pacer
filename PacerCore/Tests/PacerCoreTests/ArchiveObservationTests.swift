import Foundation
import SwiftData
import Testing
@testable import PacerCore

/// What a transcript line says about its turn beyond what the store keeps
/// (#543, #222), from the line to the ledger the raw archive's writer reads.
///
/// Every value is the line's own: these tests write each field into a line by
/// hand and expect it back unchanged, and expect nil wherever the line did not
/// carry the field or carried it in another shape. The DuckDB half (the
/// archive's columns, the bulk importer, the writer) is tested where DuckDB
/// links: `RawArchiveObservationTests` and `IngestParityTests`, through
/// `make test-ingest-parity`.
@Suite("Archive observations")
struct ArchiveObservationTests {

    /// A line carrying every field, as Claude Code writes them (values taken
    /// from a real line's shapes, names changed).
    static let everyField = """
        {"type":"assistant","timestamp":"2026-11-04T14:50:06.469Z","requestId":"r1",\
        "sessionId":"s1","cwd":"/tmp/acme","version":"2.1.316","entrypoint":"cli",\
        "isSidechain":true,"agentId":"a0123456789abcdef","requestedModel":"claude-opus-5-5",\
        "advisorModel":"claude-fable-5-2","effort":"xhigh","perTurnEffort":"high",\
        "promptCacheRequested":"1h","sessionKind":"bg","gitBranch":"feat/acme",\
        "attributionAgent":"Explore","attributionSkill":"acme-skill","attributionPlugin":"globex",\
        "attributionMcpServer":"acme-mcp","attributionMcpTool":"list_things",\
        "isApiErrorMessage":false,\
        "message":{"id":"m1","model":"claude-opus-5-5","stop_reason":"tool_use",\
        "diagnostics":{"cache_miss_reason":{"type":"tools_changed"}},\
        "usage":{"input_tokens":2,"output_tokens":666,"cache_read_input_tokens":240594,\
        "cache_creation_input_tokens":872,\
        "cache_creation":{"ephemeral_5m_input_tokens":0,"ephemeral_1h_input_tokens":872},\
        "service_tier":"priority","speed":"standard","inference_geo":"global",\
        "server_tool_use":{"web_search_requests":3,"web_fetch_requests":1},\
        "output_tokens_details":{"thinking_tokens":435},\
        "iterations":[{"input_tokens":2,"output_tokens":666,"type":"message"}]}}}
        """

    static let expected = LineObservations.Fields(
        stopReason: "tool_use", serviceTier: "priority", webSearchRequests: 3, webFetchRequests: 1,
        iterationCount: 1, iterationType: "message", cacheMissReason: "tools_changed",
        isSidechain: true, agentId: "a0123456789abcdef", isApiError: false,
        requestedModel: "claude-opus-5-5", advisorModel: "claude-fable-5-2", effort: "xhigh",
        perTurnEffort: "high", promptCacheRequested: "1h", sessionKind: "bg", gitBranch: "feat/acme",
        attributionAgent: "Explore", attributionSkill: "acme-skill", attributionPlugin: "globex",
        attributionMcpServer: "acme-mcp", attributionMcpTool: "list_things", fileKind: "subagent")

    // MARK: - The parser

    @Test func everyFieldIsReadAsWritten() throws {
        let entries = JSONLLineParser.parseAll(line: Data(Self.everyField.utf8), fileKind: "subagent")
        let entry = try #require(entries.first)
        #expect(entries.count == 1)
        #expect(entry.observed.fields == Self.expected)
        // The fields Pacer counts are untouched.
        #expect(entry.breakdown == TokenBreakdown(inputTokens: 2, outputTokens: 666,
                                                  cacheReadTokens: 240_594, cacheCreation1hTokens: 872))
        #expect(entry.thinkingTokens == 435 && entry.entrypoint == "cli" && entry.isComplete)
    }

    @Test func aLineWithoutThemObservesNothing() throws {
        let line = """
            {"type":"assistant","timestamp":"2026-05-06T20:00:00.123Z","requestId":"r1",\
            "message":{"id":"m1","model":"claude-opus-4-7","usage":{"input_tokens":1,"output_tokens":5}}}
            """
        let entry = try #require(JSONLLineParser.parse(line: line))
        #expect(entry.observed == .none && entry.observed.isEmpty)
    }

    /// Rule 6: a field in a shape Pacer doesn't read drops that field, never
    /// the billable turn.
    @Test func aMalformedObservationNeverCostsTheTurn() throws {
        let line = """
            {"type":"assistant","timestamp":"2026-05-06T20:00:00.123Z","requestId":"r1",\
            "isSidechain":"yes","agentId":7,"effort":["x"],"gitBranch":{"a":1},\
            "message":{"id":"m1","model":"claude-opus-4-7","stop_reason":"end_turn","diagnostics":5,\
            "usage":{"input_tokens":1,"output_tokens":5,"service_tier":3,\
            "server_tool_use":{"web_search_requests":"three","web_fetch_requests":2},\
            "iterations":"several"}}}
            """
        let entry = try #require(JSONLLineParser.parse(line: line))
        #expect(entry.breakdown.outputTokens == 5)
        #expect(entry.observed.fields == LineObservations.Fields(stopReason: "end_turn",
                                                                 webFetchRequests: 2))
    }

    /// A split response (#218): each call keeps its own `type`; the server
    /// tool counts are the response's and ride on the final call only, as its
    /// stored cost does; the rest describe the line and every call keeps them.
    @Test func aSplitResponseGivesEachCallItsOwnType() throws {
        let line = """
            {"type":"assistant","timestamp":"2026-05-06T20:00:00.123Z","requestId":"r1",\
            "isSidechain":false,"perTurnEffort":"medium",\
            "message":{"id":"m1","model":"claude-opus-5-5","stop_reason":"end_turn",\
            "usage":{"input_tokens":10,"output_tokens":50,"service_tier":"standard",\
            "server_tool_use":{"web_search_requests":2,"web_fetch_requests":0},\
            "iterations":[{"type":"message","model":"claude-fable-5-1","input_tokens":40,"output_tokens":4},\
            {"type":"fallback_message","model":"claude-opus-5-5","input_tokens":10,"output_tokens":50}]}}}
            """
        let parts = JSONLLineParser.parseAll(line: Data(line.utf8))
        #expect(parts.map(\.dedupKey) == ["m1:r1#0", "m1:r1"])
        let shared = LineObservations.Fields(
            stopReason: "end_turn", serviceTier: "standard", iterationCount: 2,
            isSidechain: false, perTurnEffort: "medium")
        var first = shared
        first.iterationType = "message"
        var last = shared
        last.iterationType = "fallback_message"
        last.webSearchRequests = 2
        last.webFetchRequests = 0
        #expect(parts.map(\.observed.fields) == [first, last])
    }

    @Test func equalObservationsAreEqualWhereverTheyCameFrom() {
        let a = LineObservations(Self.expected)
        let b = LineObservations(Self.expected)
        var other = Self.expected
        other.agentId = "another"
        #expect(a == b && a.hashValue == b.hashValue)
        #expect(a != LineObservations(other))
        #expect(a.with { $0.agentId = "another" } == LineObservations(other))
        #expect(LineObservations(.init()) == .none)
    }

    // MARK: - Where a transcript sits

    @Test func aTranscriptsKindIsWhereItSits() {
        let root = ClaudePathResolver.ResolvedRoot(
            root: URL(fileURLWithPath: "/u/.claude"),
            projectsDirectory: URL(fileURLWithPath: "/u/.claude/projects"))
        let p = "/u/.claude/projects/-tmp-acme"
        #expect(root.fileKind(forFile: "\(p)/s1.jsonl") == "main")
        #expect(root.fileKind(forFile: "\(p)/s1/subagents/agent-a1.jsonl") == "subagent")
        #expect(root.fileKind(forFile: "\(p)/s1/subagents/workflows/wf_1/agent-a2.jsonl") == "workflow")
        // Another layout, or another root's file: not guessed.
        #expect(root.fileKind(forFile: "\(p)/s1/other/agent-a1.jsonl") == nil)
        #expect(root.fileKind(forFile: "\(p)/s1/subagents/x/agent-a1.jsonl") == nil)
        #expect(root.fileKind(forFile: "/elsewhere/projects/-tmp-acme/s1.jsonl") == nil)
    }

    @Test func anAgentModeRootIsKnownByItsShape() {
        let base = "/Users/u/Library/Application Support/Claude"
        #expect(DesktopSessionDirectory.isAgentSessionRoot(
            "\(base)/local-agent-mode-sessions/user/org/local_abc/.claude"))
        #expect(DesktopSessionDirectory.isAgentSessionRoot(
            "\(base)/local-agent-mode-sessions/user/org/agent/local_abc/.claude"))
        #expect(!DesktopSessionDirectory.isAgentSessionRoot("/Users/u/.claude"))
        #expect(!DesktopSessionDirectory.isAgentSessionRoot(
            "\(base)/claude-code-sessions/user/org/local_abc/.claude"))
        #expect(!DesktopSessionDirectory.isAgentSessionRoot(
            "\(base)/local-agent-mode-sessions/user/org/local_abc"))
        #expect(!DesktopSessionDirectory.isAgentSessionRoot(
            "\(base)/local-agent-mode-sessions/user/org/session/.claude"))
    }

    // MARK: - The ledger

    static func entry(_ key: String?, output: Int64 = 10, at seconds: Double = 0,
                      agent: String = "a1", complete: Bool = true) -> ParsedUsageEntry {
        ParsedUsageEntry(
            timestamp: Date(timeIntervalSince1970: 1_790_000_000 + seconds), model: "claude-opus-5-5",
            breakdown: TokenBreakdown(inputTokens: 1, outputTokens: output), dedupKey: key,
            sessionId: "s1", projectPath: "/tmp/acme", originalProjectPath: "/tmp/acme",
            rootPath: "/u/.claude", entrypoint: "cli", isComplete: complete,
            observed: LineObservations(.init(stopReason: complete ? "end_turn" : nil, agentId: agent)))
    }

    static func key(_ e: ParsedUsageEntry) -> ArchiveObservationLedger.Key {
        ArchiveObservationLedger.key(of: e)
    }

    static func taken(_ e: ParsedUsageEntry) -> [(ArchiveObservationLedger.Key, ArchiveObservations)] {
        [(Self.key(e), ArchiveObservations(e))]
    }

    @Test func theLedgerHoldsEachCopyApartUntilTaken() {
        let ledger = ArchiveObservationLedger()
        let first = Self.entry("m1:r1", agent: "a1")
        ledger.record(first)
        #expect(ledger.observations(for: Self.key(first))
                == ArchiveObservations(rootPath: "/u/.claude", entrypoint: "cli", line: first.observed))
        // Another copy of the same turn is an entry of its own: neither copy's
        // row is ever handed the other's values.
        let later = Self.entry("m1:r1", output: 50, agent: "a2")
        ledger.record(later)
        #expect(ledger.count == 2)
        #expect(Self.key(later) != Self.key(first))
        #expect(ledger.observations(for: Self.key(first))?.line.fields.agentId == "a1")
        #expect(ledger.observations(for: Self.key(later))?.line.fields.agentId == "a2")
        // The same copy recorded again replaces its entry.
        ledger.record(Self.entry("m1:r1", output: 50, agent: "a3"))
        #expect(ledger.count == 2)
        #expect(ledger.observations(for: Self.key(later))?.line.fields.agentId == "a3")
        // A keyless turn is its own entry, keyed by what the archive keeps of it.
        let keyless = Self.entry(nil, at: 5)
        ledger.record(keyless)
        #expect(ledger.count == 3)
        #expect(Self.key(keyless) == ArchiveObservationLedger.key(
            dedupKey: nil, sampledAt: keyless.timestamp, model: keyless.model,
            breakdown: keyless.breakdown))
        #expect(Self.key(keyless) != Self.key(Self.entry(nil, output: 11, at: 5)))
        // Taken once archived: that copy's entry only.
        ledger.consume(Self.taken(first))
        #expect(ledger.observations(for: Self.key(first)) == nil && ledger.count == 2)
        #expect(ledger.observations(for: Self.key(later))?.line.fields.agentId == "a3")
        // And only while it holds what was archived: a copy recorded again
        // since with other values waits for the append that writes them.
        ledger.consume(Self.taken(later))
        #expect(ledger.observations(for: Self.key(later))?.line.fields.agentId == "a3")
        ledger.consume(Self.taken(Self.entry("m1:r1", output: 50, agent: "a3")))
        #expect(ledger.observations(for: Self.key(later)) == nil && ledger.count == 1)
    }

    @Test func theLedgerDropsWhatWaitedTooLongAndTheEarliestRecordedPastItsCapacity() {
        let ledger = ArchiveObservationLedger(capacity: 10)
        let now = Date(timeIntervalSince1970: 1_800_000_000)
        // Generations of two records: [old0, old1], [old2, new].
        for i in 0..<3 {
            ledger.record(Self.entry("old\(i):r", at: Double(i)), now: now.addingTimeInterval(-40 * 3600))
        }
        ledger.record(Self.entry("new:r", at: 9), now: now)
        #expect(ledger.evict(recordedBefore: now.addingTimeInterval(-36 * 3600)) == 3)
        #expect(Array(ledger.snapshot().keys) == [Self.key(Self.entry("new:r"))])
        #expect(ledger.count == 1)

        // Eleven copies into ten places: the earliest-recorded fifth goes.
        let full = ArchiveObservationLedger(capacity: 10)
        for i in 0..<11 { full.record(Self.entry("m\(i):r", at: Double(i)), now: now) }
        #expect(full.count == 9)
        for i in 0..<2 { #expect(full.observations(for: Self.key(Self.entry("m\(i):r"))) == nil) }
        for i in 2..<11 { #expect(full.observations(for: Self.key(Self.entry("m\(i):r"))) != nil) }

        // By when it was recorded, not the turn's own time: a re-read records
        // in the order it reads.
        let reread = ArchiveObservationLedger(capacity: 10)
        for i in 0..<11 { reread.record(Self.entry("m\(i):r", at: Double(100 - i)), now: now) }
        #expect(reread.observations(for: Self.key(Self.entry("m0:r"))) == nil)
        #expect(reread.observations(for: Self.key(Self.entry("m10:r"))) != nil)

        // A copy recorded again moves to the newest generation, so its old
        // generation going doesn't take it.
        let moved = ArchiveObservationLedger(capacity: 10)
        moved.record(Self.entry("kept:r", agent: "a1"), now: now)
        moved.record(Self.entry("m0:r"), now: now)
        moved.record(Self.entry("kept:r", agent: "a2"), now: now)
        for i in 1..<10 { moved.record(Self.entry("m\(i):r"), now: now) }
        #expect(moved.count == 10)
        #expect(moved.observations(for: Self.key(Self.entry("m0:r"))) == nil)
        #expect(moved.observations(for: Self.key(Self.entry("kept:r")))?.line.fields.agentId == "a2")
    }

    /// The persister records the copy each stored row now holds: an insert, an
    /// upgrade to the finished copy, a re-read's pricing patch. Not a
    /// duplicate it skipped, and not a turn restored from the archive, which
    /// the archive already holds.
    @ScanActor
    @Test func thePersisterRecordsWhatItStoresAndNothingElse() throws {
        let container = try PacerStore.makeInMemoryContainer()
        let persister = try SamplePersister(context: ModelContext(container))
        let ledger = ArchiveObservationLedger()
        persister.observationLedger = ledger

        let partial = Self.entry("m1:r1", output: 3, agent: "a1", complete: false)
        #expect(try persister.insert(partial))
        #expect(ledger.observations(for: Self.key(partial))?.line == partial.observed)
        // The finished copy upgrades the row, and is recorded as its own copy;
        // the partial copy's entry stays its own, for a sync that reads the
        // row before this cycle saves.
        let finished = Self.entry("m1:r1", output: 50, agent: "a1")
        #expect(try !persister.insert(finished))
        #expect(ledger.observations(for: Self.key(finished))?.line == finished.observed)
        #expect(ledger.observations(for: Self.key(partial))?.line == partial.observed)
        try persister.flush()
        // A replay at equal output changes no row, so nothing is recorded.
        #expect(try !persister.insert(Self.entry("m1:r1", output: 50, agent: "replayed")))
        #expect(ledger.observations(for: Self.key(finished))?.line.fields.agentId == "a1")
        // A re-read's pricing patch rewrites the row, and is recorded.
        persister.backfillsPricingDetail = true
        let fast = ParsedUsageEntry(
            timestamp: finished.timestamp, model: finished.model, breakdown: finished.breakdown,
            dedupKey: "m1:r1", speed: "fast",
            observed: finished.observed.with { $0.agentId = "patched" })
        #expect(try !persister.insert(fast))
        #expect(ledger.observations(for: Self.key(finished))?.line.fields.agentId == "patched")
        persister.backfillsPricingDetail = false
        try persister.flush()

        ledger.consume(ledger.snapshot().map { ($0.key, $0.value) })
        let restored = RestoredTurn(
            sampledAt: Date(timeIntervalSince1970: 1_790_000_100), date: "2026-09-21", localHour: 9,
            model: "claude-opus-5-5", breakdown: TokenBreakdown(outputTokens: 7), dedupKey: "m9:r9",
            thinkingTokens: 4)
        #expect(try persister.restore(restored, projectPath: "/tmp/acme") == .inserted)
        #expect(ledger.count == 0)
    }
}
