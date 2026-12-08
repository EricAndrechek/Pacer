#if canImport(CDuckDB)
import CDuckDB
import Foundation
import SwiftData
import Testing
@testable import PacerCore

/// The transcript metadata tables of the raw archive (#275): `turn_start`,
/// `tool_use`, `tool_result` (joined by the `tool_call` view) and `agent`.
///
/// - Every archive, whatever it was written by, opens with the same tables,
///   and records schema 4.
/// - The two ingest paths archive the same rows: the line scanner's
///   (`TranscriptMetadataExtractor`, queued) and the bulk importer's
///   (`ArchiveImporter.metadataSQL`, staged as parquet), over one tree of
///   every shape (`TranscriptMetadataFixtures.makeFullTree`).
/// - A table keeps one row per identity: a re-read, a replay, a staged file
///   ingested twice adds nothing.
///
/// `RawArchive` and `ArchiveImporter` live in the app target, beside DuckDB,
/// so this runs where DuckDB is linked: `bin/dev-ingest-parity.sh --fixtures`
/// (`make test-ingest-parity`, CI's app job).
@Suite("Archive metadata", .serialized)
struct ArchiveMetadataTests {

    typealias F = TranscriptMetadataFixtures

    static let tables: [String] = ["turn_start", "tool_use", "tool_result", "agent"]

    static func query(_ url: URL, _ sql: String) -> [[String]] {
        RawArchiveObservationTests.query(url, sql)
    }

    /// Every metadata table's columns and types, and the view's, in order.
    static func shape(_ url: URL) -> [[String]] {
        query(url, """
            SELECT table_name, column_name, data_type FROM information_schema.columns
            WHERE table_name IN ('turn_start', 'tool_use', 'tool_result', 'agent', 'tool_call')
            ORDER BY table_name, ordinal_position
            """)
    }

    /// Every row of `table`, every value as text, sorted. Cast in SQL: the
    /// value accessors `query` reads with can't read a UUID column.
    static func dump(_ url: URL, _ table: String) -> [[String]] {
        query(url, "SELECT COLUMNS(*)::VARCHAR FROM \(table) ORDER BY ALL")
    }

    static func count(_ url: URL, _ table: String) -> Int {
        Int(query(url, "SELECT COUNT(*) FROM \(table)").first?.first ?? "") ?? -1
    }

    static func lineMetadata(_ root: ClaudePathResolver.ResolvedRoot) async throws -> TranscriptMetadata {
        try await JSONLScanner().scan(roots: [root], collectMetadata: true) { (_: ParsedUsageEntry) in }.metadata
    }

    /// The bulk metadata query's rows for `root` (the pass `ArchiveSync`
    /// runs after a full scan): its staged files, and its agents.
    static func bulkMetadata(_ root: ClaudePathResolver.ResolvedRoot, staging: URL) throws
        -> (files: [URL], agents: TranscriptMetadata) {
        let spill = staging.appendingPathComponent("spill", isDirectory: true)
        defer { try? FileManager.default.removeItem(at: spill) }
        let agents = try ArchiveImporter.stageMetadata(spill: spill, roots: [root], into: staging)
        let files = try FileManager.default.contentsOfDirectory(at: staging, includingPropertiesForKeys: nil)
            .filter { $0.pathExtension == "parquet" }
        return (files, agents)
    }

    // MARK: - The tables

    /// An archive from before #352 (v1), one from before #543 (v2), one from
    /// before #275 (v3) and a fresh one end with the same metadata tables, in
    /// the same column order, and the turns they held.
    @Test func everyArchiveGainsTheSameTables() throws {
        let v1 = try RawArchiveMigrationTests.tempURL()
        let v2 = try RawArchiveMigrationTests.tempURL()
        let v3 = try RawArchiveMigrationTests.tempURL()
        let fresh = try RawArchiveMigrationTests.tempURL()
        defer {
            for url in [v1, v2, v3, fresh] { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
        }
        for url in [v1, v2, v3] { try RawArchiveMigrationTests.writeOriginalArchive(at: url) }
        for name in ["account_id", "speed", "inference_geo"] {
            _ = Self.query(v2, "ALTER TABLE turn ADD COLUMN \(name) VARCHAR")
        }
        for column in RawArchive.addedColumns {
            _ = Self.query(v3, "ALTER TABLE turn ADD COLUMN \(column.name) \(column.type)")
        }
        for (url, version) in [(v2, "2"), (v3, "3")] {
            _ = Self.query(url, "CREATE TABLE archive_meta(key VARCHAR PRIMARY KEY, value VARCHAR)")
            _ = Self.query(url, "INSERT INTO archive_meta VALUES ('schema_version', '\(version)')")
        }
        for url in [v1, v2, v3, fresh] { _ = try RawArchive(url: url) }

        let expected = Self.shape(fresh)
        var tables: [String] = []
        for row in expected where tables.last != row[0] { tables.append(row[0]) }
        #expect(tables == ["agent", "tool_call", "tool_result", "tool_use", "turn_start"])
        let turnStart = expected.filter { $0[0] == "turn_start" }.map { $0[1] }
        #expect(turnStart.first == "ts" && turnStart.dropFirst().first == "uuid" && turnStart.last == "text_chars")
        for url in [v1, v2, v3] {
            #expect(Self.shape(url) == expected)
            #expect(Self.count(url, "turn") == 1)
        }
        for url in [v1, v2, v3, fresh] {
            #expect(Self.query(url, "SELECT value FROM archive_meta WHERE key = 'schema_version'") == [["4"]])
            for table in Self.tables + ["tool_call"] { #expect(Self.count(url, table) == 0) }
        }
        // Opened again: nothing to create, nothing changed.
        _ = try RawArchive(url: v1)
        #expect(Self.shape(v1) == expected)
    }

    // MARK: - Both ingest paths

    /// The line scanner's rows and the bulk importer's, archived, are the same
    /// rows, value for value.
    @Test func bothIngestPathsArchiveTheSameRows() async throws {
        let (root, dir) = try F.makeFullTree()
        defer { try? FileManager.default.removeItem(at: dir) }
        let lineURL = try RawArchiveMigrationTests.tempURL()
        let bulkURL = try RawArchiveMigrationTests.tempURL()
        defer {
            for url in [lineURL, bulkURL] { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
        }

        let line = try await Self.lineMetadata(root)
        do { try RawArchive(url: lineURL).appendMetadata(line) }

        let staging = dir.appendingPathComponent("staging", isDirectory: true)
        let bulk = try Self.bulkMetadata(root, staging: staging)
        #expect(bulk.files.count == 1)
        do {
            let archive = try RawArchive(url: bulkURL)
            for file in bulk.files { try archive.ingestStagedMetadata(parquet: file) }
            try archive.appendMetadata(bulk.agents)
        }

        #expect(bulk.agents.agents == line.agents)
        for table in Self.tables {
            let fromLines = Self.dump(lineURL, table)
            #expect(!fromLines.isEmpty, "\(table)")
            #expect(Self.dump(bulkURL, table) == fromLines, "\(table)")
        }
        #expect(Self.dump(bulkURL, "tool_call") == Self.dump(lineURL, "tool_call"))

        // What the tree holds: seven turn starts in the main transcript, one
        // each of the subagent and the workflow agent; four tool calls, two
        // answered; two agents. Replays and the hidden copy add nothing.
        #expect(Self.count(lineURL, "turn_start") == 9)
        #expect(Self.count(lineURL, "tool_use") == 4)
        #expect(Self.count(lineURL, "tool_result") == 2)
        #expect(Self.count(lineURL, "agent") == 2)
        // The resumed copy of the peer message is earlier, so it is the one kept.
        #expect(Self.query(lineURL, """
            SELECT session_id, CAST(ts AS VARCHAR) FROM turn_start
            WHERE uuid = '11111111-2222-4333-8444-555555555552'
            """) == [["s-resumed", "2026-03-01 12:00:59.7"]])
        // A tool call, both halves.
        #expect(Self.query(lineURL, """
            SELECT name, mcp_server, caller_type, input_chars, result_chars, is_error, turn_key
            FROM tool_call WHERE tool_use_id = 'toolu_01MCP'
            """) == [["mcp__acme_srv__list_things", "acme_srv", "direct", "9", "5", "false", "msg_1:req_1"]])
        #expect(Self.query(lineURL, "SELECT input_chars FROM tool_use WHERE tool_use_id IN ('toolu_01SUB', 'toolu_01SUB2') ORDER BY tool_use_id")
                == [["13"], ["0"]])
        #expect(Self.query(lineURL, "SELECT workflow_run_id, agent_type, in_workflow_run FROM agent WHERE file_kind = 'workflow'")
                == [["wf_run1", "workflow-subagent", "true"]])
    }

    /// A free-form label over 64 characters is kept to its first 64 by both
    /// ingest paths, the same 64 (code points, so a combining mark counts).
    @Test func longLabelsAreCappedAlikeByBothPaths() async throws {
        let (root, dir) = try F.makeLongLabelTree()
        defer { try? FileManager.default.removeItem(at: dir) }
        let lineURL = try RawArchiveMigrationTests.tempURL()
        let bulkURL = try RawArchiveMigrationTests.tempURL()
        defer {
            for url in [lineURL, bulkURL] { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
        }
        let line = try await Self.lineMetadata(root)
        do { try RawArchive(url: lineURL).appendMetadata(line) }
        let bulk = try Self.bulkMetadata(root, staging: dir.appendingPathComponent("staging", isDirectory: true))
        do {
            let archive = try RawArchive(url: bulkURL)
            for file in bulk.files { try archive.ingestStagedMetadata(parquet: file) }
            try archive.appendMetadata(bulk.agents)
        }
        for table in Self.tables {
            let fromLines = Self.dump(lineURL, table)
            #expect(!fromLines.isEmpty || table == "tool_result", "\(table)")
            #expect(Self.dump(bulkURL, table) == fromLines, "\(table)")
        }
        let capped = Self.query(lineURL, """
            SELECT max(length(entrypoint)), max(length(origin_kind)), max(length(prompt_source)),
                   max(length(turn_origin)), max(length(scheduled_task_id)), max(length(wakeup_source))
            FROM turn_start
            """)
        #expect(capped == [Array(repeating: "64", count: 6)])
        #expect(Self.query(lineURL, "SELECT max(length(name)), max(length(mcp_server)), max(length(caller_type)) FROM tool_use")
                == [["64", "64", "64"]])
        #expect(Self.query(lineURL, "SELECT length(agent_type), length(effort), length(requested_model) FROM agent")
                == [["64", "64", "64"]])
    }

    // MARK: - One row per identity

    /// Read again, replayed at another instant, staged twice: nothing new. An
    /// agent whose meta changed is a second row.
    @Test func aReReadAddsNoRows() async throws {
        let (root, dir) = try F.makeFullTree()
        defer { try? FileManager.default.removeItem(at: dir) }
        let url = try RawArchiveMigrationTests.tempURL()
        defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
        let archive = try RawArchive(url: url)

        let first = try await Self.lineMetadata(root)
        let added = try archive.appendMetadata(first)
        #expect(added.total == Int64(first.count))
        let before = try archive.metadataRowCounts()

        // The same rows; a fresh scanner reading every file again; a full
        // scan's staged file, twice.
        #expect(try archive.appendMetadata(first).total == 0)
        #expect(try archive.appendMetadata(try await Self.lineMetadata(root)).total == 0)
        let staging = dir.appendingPathComponent("staging", isDirectory: true)
        let bulk = try Self.bulkMetadata(root, staging: staging)
        for file in bulk.files {
            #expect(try archive.ingestStagedMetadata(parquet: file).total == 0)
            #expect(try archive.ingestStagedMetadata(parquet: file).total == 0)
        }
        #expect(try archive.appendMetadata(bulk.agents).total == 0)
        #expect(try archive.metadataRowCounts() == before)

        // A replay half a second off, as a resumed session writes one.
        var replay = TranscriptMetadata()
        var start = try #require(first.turnStarts.first)
        start.timestampMicros += 500_000
        start.sessionId = "s-other"
        replay.turnStarts = [start]
        var use = try #require(first.toolUses.first)
        use.timestampMicros -= 400_000
        replay.toolUses = [use]
        #expect(try archive.appendMetadata(replay).total == 0)

        // Twice in one batch: once.
        var twice = TranscriptMetadata()
        var fresh = ToolResultRow(timestampMicros: 1_772_366_400_000_000, toolUseId: "toolu_NEW")
        fresh.resultChars = 3
        twice.toolResults = [fresh, fresh]
        #expect(try archive.appendMetadata(twice).toolResults == 1)

        // An agent read again after its meta changed.
        var changed = TranscriptMetadata()
        var agent = try #require(first.agents.first)
        agent.effort = "xhigh"
        changed.agents = [agent, agent]
        #expect(try archive.appendMetadata(changed).agents == 1)
        #expect(try archive.metadataRowCounts().agents == before.agents + 1)
    }

    // MARK: - The bulk pass, after the scan

    /// A full scan reads no metadata itself: it asks for the pass, and the
    /// archive pass after it runs it, takes the queue too, and leaves nothing
    /// staged.
    @Test func aFullScanAsksAndTheArchivePassRunsIt() async throws {
        let (root, dir) = try F.makeFullTree()
        defer { try? FileManager.default.removeItem(at: dir) }
        let url = try RawArchiveMigrationTests.tempURL()
        defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
        let staging = dir.appendingPathComponent("staging", isDirectory: true)
        let imported = try ArchiveImporter(metadataStaging: staging).importAll(roots: [root], aliases: [:])
        #expect(imported.metadata.isEmpty)
        let request = try #require(ArchiveImporter.metadataPassRequest(in: staging))
        #expect(request == .init(directories: [root.projectsDirectory.path], attempts: 0))
        #expect(try FileManager.default.contentsOfDirectory(atPath: staging.path) == [ArchiveImporter.metadataPassFile])
        let queue = ArchiveMetadataQueue()
        queue.enqueue(try await Self.lineMetadata(root))
        let container = try PacerStore.makeInMemoryContainer()

        await Self.pass(container, url, queue: queue, staging: staging)

        #expect(queue.count == 0)
        #expect(try FileManager.default.contentsOfDirectory(atPath: staging.path).isEmpty)
        #expect(Self.count(url, "turn_start") == 9)
        #expect(Self.count(url, "tool_use") == 4)
        #expect(Self.count(url, "tool_result") == 2)
        #expect(Self.count(url, "agent") == 2)
    }

    /// A pass a quit cut short (its attempt counted, part of its rows in, a
    /// file half written) is retried once on the next pass: it finishes, adds
    /// only what was missing, and clears the request. One cut short twice is
    /// dropped, and runs no more.
    @Test func anInterruptedPassIsRetriedOnceWithNoDuplicates() async throws {
        let (root, dir) = try F.makeFullTree()
        defer { try? FileManager.default.removeItem(at: dir) }
        let url = try RawArchiveMigrationTests.tempURL()
        defer { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
        let staging = dir.appendingPathComponent("staging", isDirectory: true)
        let container = try PacerStore.makeInMemoryContainer()

        // The state a quit mid-pass leaves: the request with one attempt
        // counted, some rows appended, a partial file.
        let line = try await Self.lineMetadata(root)
        var some = TranscriptMetadata()
        some.turnStarts = Array(line.turnStarts.prefix(4))
        some.toolUses = Array(line.toolUses.prefix(1))
        some.agents = Array(line.agents.prefix(1))
        do { try RawArchive(url: url).appendMetadata(some) }
        try ArchiveImporter.writeMetadataPass(.init(directories: [root.projectsDirectory.path], attempts: 1),
                                              in: staging)
        try Data("PAR1 cut".utf8).write(to: staging.appendingPathComponent("metadata-1-x.partial"))

        await Self.pass(container, url, queue: ArchiveMetadataQueue(), staging: staging)

        #expect(ArchiveImporter.metadataPassRequest(in: staging) == nil)
        #expect(try FileManager.default.contentsOfDirectory(atPath: staging.path).isEmpty)
        #expect(Self.count(url, "turn_start") == 9)
        #expect(Self.count(url, "tool_use") == 4)
        #expect(Self.count(url, "tool_result") == 2)
        #expect(Self.count(url, "agent") == 2)
        // One row per identity: nothing appended twice.
        #expect(Self.query(url, "SELECT COUNT(*) - COUNT(DISTINCT uuid) FROM turn_start") == [["0"]])
        #expect(Self.query(url, "SELECT COUNT(*) - COUNT(DISTINCT tool_use_id) FROM tool_use") == [["0"]])

        // Cut short twice: dropped, nothing read.
        let other = try RawArchiveMigrationTests.tempURL()
        defer { try? FileManager.default.removeItem(at: other.deletingLastPathComponent()) }
        try ArchiveImporter.writeMetadataPass(
            .init(directories: [root.projectsDirectory.path], attempts: ArchiveImporter.maxMetadataPassAttempts),
            in: staging)
        await Self.pass(container, other, queue: ArchiveMetadataQueue(), staging: staging)
        #expect(ArchiveImporter.metadataPassRequest(in: staging) == nil)
        #expect(Self.count(other, "turn_start") == 0)
    }

    @ArchiveActor
    static func pass(_ container: ModelContainer, _ url: URL, queue: ArchiveMetadataQueue, staging: URL) {
        ArchiveSync(container: container, archiveURL: url, metadataQueue: queue, metadataStaging: staging)
            .syncNewTurns()
    }
}
#endif
