import PacerTestSandbox
import Foundation
import Testing
@testable import PacerCore

/// The transcript metadata the raw archive keeps (#275), as the line scanner
/// reads it: what started each turn, each tool call and the size of its
/// result, each subagent's spawn settings. Sizes, labels and ids only.
///
/// The fixtures are the shapes #275 names, written as Claude Code writes them
/// (fields from a real tree, values invented): a Monitor notification, a peer
/// message, a scheduled turn, a compaction summary, and a subagent transcript
/// with its `meta.json`; plus tool calls, the other notifications, and lines
/// that must make nothing. `ArchiveMetadataTests` (where DuckDB is linked)
/// holds the bulk importer to the same rows on the same tree.
@Suite("Transcript metadata")
struct TranscriptMetadataTests {

    typealias F = TranscriptMetadataFixtures

    // MARK: - Lines

    static func rows(_ line: String, kind: String? = "main") -> TranscriptMetadataExtractor.LineRows {
        TranscriptMetadataExtractor.rows(in: line, fileKind: kind)
    }

    static func micros(_ iso: String) -> Int64 {
        JSONLLineParser.timestampMicros(iso)!
    }

    /// Characters of a message's string content, the way Python's `len` and
    /// DuckDB's `length()` count them.
    static func contentScalars(_ line: String) throws -> Int64 {
        let object = try #require(try JSONSerialization.jsonObject(with: Data(line.utf8)) as? [String: Any])
        let message = try #require(object["message"] as? [String: Any])
        let content = try #require(message["content"] as? String)
        return Int64(content.unicodeScalars.count)
    }

    @Test func aMonitorNotificationKeepsItsKindAndIdsButNotItsText() throws {
        let start = try #require(Self.rows(F.monitor).turnStart)
        #expect(start.uuid == "11111111-2222-4333-8444-555555555551")
        #expect(start.timestampMicros == Self.micros("2026-03-01T12:00:00.000Z"))
        #expect(start.originKind == "task-notification")
        #expect(start.turnOrigin == "task_notification")
        #expect(start.promptSource == "system")
        #expect(start.entrypoint == "cli")
        #expect(start.notificationKind == "monitor")
        #expect(start.notificationTaskId == "bmx7q2k9a")
        #expect(start.notificationStatus == nil)
        #expect(start.notificationToolUseId == nil)
        #expect(start.isSidechain == false)
        #expect(start.textChars == (try Self.contentScalars(F.monitor)))
        // The description and the event are nowhere in the row.
        #expect(!String(describing: start).contains("watch the build"))
        #expect(!String(describing: start).contains("passed"))
    }

    @Test func aPeerMessageKeepsItsOriginButNotItsSenderOrBody() throws {
        let start = try #require(Self.rows(F.peer).turnStart)
        #expect(start.originKind == "peer")
        #expect(start.turnOrigin == "peer")
        #expect(start.isMeta == true)
        #expect(start.notificationKind == nil)
        // "Can you check the deploy? é👍🏽": 29 scalars, the emoji and its
        // skin tone two of them.
        #expect(start.textChars == (try Self.contentScalars(F.peer)))
        #expect(start.textChars == 29)
        let text = String(describing: start)
        for secret in ["acme-manager", "cc-socks", "deploy", "prompting"] { #expect(!text.contains(secret)) }
    }

    @Test func aScheduledTurnKeepsItsTaskAndWakeup() throws {
        let start = try #require(Self.rows(F.scheduled).turnStart)
        #expect(start.turnOrigin == "scheduled")
        #expect(start.scheduledTaskId == "31ec599a")
        #expect(start.wakeupSource == "loop_wakeup")
        #expect(start.isMeta == true)
        #expect(start.originKind == nil)
        #expect(start.textChars == 21)
    }

    @Test func aCompactionSummaryIsMarked() throws {
        let start = try #require(Self.rows(F.compaction).turnStart)
        #expect(start.isCompactSummary == true)
        #expect(start.isMeta == nil)
        #expect(start.notificationKind == nil)
        #expect(start.textChars == (try Self.contentScalars(F.compaction)))
    }

    @Test func notificationsAreToldApartByTheirTags() throws {
        let background = try #require(Self.rows(F.backgroundDone).turnStart)
        #expect(background.notificationKind == "background_command")
        #expect(background.notificationStatus == "completed")
        #expect(background.notificationTaskId == "b1234abcd")
        #expect(background.notificationToolUseId == "toolu_01BG")

        // In a text block, as some notifications arrive.
        let agent = try #require(Self.rows(F.agentFailed).turnStart)
        #expect(agent.notificationKind == "agent_finished")
        #expect(agent.notificationStatus == "failed")
        #expect(agent.notificationTaskId == "a0123456789abcdef")

        let odd = try #require(Self.rows(F.oddNotification).turnStart)
        #expect(odd.notificationKind == "other")
        #expect(odd.notificationStatus == nil)
        #expect(odd.notificationTaskId == nil)
    }

    @Test func aToolCallIsReadFromBothItsHalves() throws {
        let use = try #require(Self.rows(F.toolUse).toolUses.first)
        #expect(use.toolUseId == "toolu_01MCP")
        #expect(use.name == "mcp__acme_srv__list_things")
        #expect(use.mcpServer == "acme_srv")
        #expect(use.callerType == "direct")
        #expect(use.turnKey == "msg_1:req_1")
        // "héllo" + "ab" + "c\n": string values only, at any depth.
        #expect(use.inputChars == 9)
        #expect(Self.rows(F.toolUse).turnStart == nil)

        let lines = Self.rows(F.toolResult)
        #expect(lines.turnStart == nil)
        let result = try #require(lines.toolResults.first)
        #expect(result.toolUseId == "toolu_01MCP")
        #expect(result.resultChars == 5)   // "abc" + "dé"; the image counts nothing
        #expect(result.isError == false)

        let bash = try #require(Self.rows(F.toolUseBash).toolUses.first)
        #expect(bash.name == "Bash" && bash.mcpServer == nil && bash.inputChars == 6)
        #expect(Self.rows(F.toolUseBash).toolUses.count == 1)
        let error = try #require(Self.rows(F.toolError).toolResults.first)
        #expect(error.isError == true && error.resultChars == 18)
    }

    @Test func linesThatMakeNothing() {
        let none: [String] = [
            "",
            "not json",
            #"{"type":"user","message":{"content":"no uuid"},"timestamp":"2026-03-01T12:00:00.000Z"}"#,
            #"{"type":"user","uuid":"not-a-uuid","message":{"content":"x"},"timestamp":"2026-03-01T12:00:00.000Z"}"#,
            #"{"type":"user","uuid":"11111111-2222-4333-8444-555555555551","message":{"content":"no time"}}"#,
            #"{"type":"attachment","uuid":"11111111-2222-4333-8444-555555555551","timestamp":"2026-03-01T12:00:00.000Z"}"#,
            #"{"type":"user","uuid":"11111111-2222-4333-8444-555555555551","timestamp":"2026-03-01T12:00:00.000Z","message":{"content":"cut"#,
            #"{"type":"assistant","timestamp":"2026-03-01T12:00:00.000Z","message":{"content":[{"type":"text","text":"hi"}]}}"#,
        ]
        for line in none { #expect(Self.rows(line).isEmpty, "\(line)") }
    }

    @Test func fieldsOfAnotherTypeReadNil() throws {
        let line = #"{"type":"user","uuid":"11111111-2222-4333-8444-55555555555A","timestamp":"2026-03-01T12:00:00.000Z","sessionId":7,"isMeta":"yes","turnOrigin":["peer"],"origin":"human","message":{"content":{"text":"x"}}}"#
        let start = try #require(Self.rows(line).turnStart)
        #expect(start.uuid == "11111111-2222-4333-8444-55555555555a")
        #expect(start.sessionId == nil && start.isMeta == nil && start.turnOrigin == nil)
        #expect(start.originKind == nil && start.textChars == nil)
    }

    @Test func aMessageBeforeItsTypeAndEscapesReadTheSame() throws {
        let line = #"{"message":{"content":"tab\there é👍 \"q\""},"type":"user","uuid":"11111111-2222-4333-8444-555555555551","timestamp":"2026-03-01T12:00:00.000Z"}"#
        let start = try #require(Self.rows(line).turnStart)
        #expect(start.textChars == (try Self.contentScalars(line)))
        #expect(start.textChars == 15)
    }

    @Test func unknownLabelsAreKeptAsWritten() throws {
        let line = #"{"type":"user","uuid":"11111111-2222-4333-8444-555555555551","timestamp":"2026-03-01T12:00:00.000Z","turnOrigin":"some_new_origin","origin":{"kind":"brand-new"},"message":{"content":"x"}}"#
        let start = try #require(Self.rows(line).turnStart)
        #expect(start.turnOrigin == "some_new_origin" && start.originKind == "brand-new")
    }

    @Test func mcpServerNames() {
        #expect(TranscriptMetadataExtractor.mcpServer("mcp__github__create_issue") == "github")
        #expect(TranscriptMetadataExtractor.mcpServer("mcp__plugin_slack_slack__send") == "plugin_slack_slack")
        #expect(TranscriptMetadataExtractor.mcpServer("mcp___a__b") == "_a")
        #expect(TranscriptMetadataExtractor.mcpServer("mcp____x") == nil)
        #expect(TranscriptMetadataExtractor.mcpServer("mcp__noTool") == nil)
        #expect(TranscriptMetadataExtractor.mcpServer("Bash") == nil)
    }

    // MARK: - The filter

    /// The first offset of a turn pattern or `"type":"user"`, one byte at a time.
    static func naiveCandidate(_ bytes: [UInt8], from start: Int) -> (Int, Bool)? {
        let user = Array(#""type":"user""#.utf8)
        for i in start..<max(start, bytes.count) {
            if TurnLineFilterTests.naive(bytes, from: i) == i { return (i, false) }
            if i + 13 <= bytes.count, bytes[i..<(i + 13)].elementsEqual(user) { return (i, true) }
        }
        return nil
    }

    @Test func theFilterFindsUserRecordsAsAPlainSearchDoes() {
        // Typed loop, not an untyped `map` over a literal: Xcode 16's type
        // checker times out on the latter (#580).
        let texts: [String] = [
            #""type":"user""#, #""type":"use"#, #"type":"user""#, #""type":"User""#, #""type": "user""#,
            #""assistant""#, #""t"#, #"u"#, #"""#, "x", " ", "\n", #"a"#,
        ]
        var pieces: [[UInt8]] = []
        for text in texts { pieces.append(Array(text.utf8)) }
        pieces.append([0x00])
        var rng = TranscriptLineReaderTests.SplitMix64(state: 275)
        for _ in 0..<3000 {
            var bytes: [UInt8] = []
            for _ in 0..<Int.random(in: 0...50, using: &rng) {
                if Int.random(in: 0..<4, using: &rng) == 0 {
                    bytes += pieces.randomElement(using: &rng)!
                } else {
                    bytes += Array(repeating: UInt8(ascii: "x"), count: Int.random(in: 1...20, using: &rng))
                }
            }
            let start = bytes.isEmpty ? 0 : Int.random(in: 0..<bytes.count, using: &rng)
            let expected = Self.naiveCandidate(bytes, from: start)
            bytes.withUnsafeBytes { buffer in
                let vectors = TurnLineFilter.firstCandidateByVectors(in: buffer, from: start)
                let words = TurnLineFilter.firstCandidateByWords(in: buffer, from: start)
                #expect(vectors?.offset == expected?.0 && vectors?.isUser == expected?.1)
                #expect(words?.offset == expected?.0 && words?.isUser == expected?.1)
            }
        }
    }

    /// With the user records on, a line is a turn candidate exactly when it
    /// was without them, and every user record is handed over too.
    @Test func theReaderKeepsTheTurnCandidatesItHadAndAddsTheUserRecords() throws {
        let dir = TestSandbox.root.appendingPathComponent("metadata-reader-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let quoting = #"{"type":"user","uuid":"11111111-2222-4333-8444-555555555551","timestamp":"2026-03-01T12:00:00.000Z","message":{"content":"hi"},"toolUseResult":{"who":"assistant"}}"#
        let lines: [String] = [F.monitor, F.toolUse, #"{"type":"progress","x":1}"#, quoting,
                               F.toolResult, F.peer]
        let url = dir.appendingPathComponent("t.jsonl")
        try Data((lines.joined(separator: "\n") + "\n").utf8).write(to: url)

        var turnOnly: [String] = []
        _ = try TranscriptLineReader.read(url, from: 0, lines: .turnCandidates) { line in
            turnOnly.append(String(decoding: line, as: UTF8.self))
        }
        var both: [String] = []
        var flaggedTurn: [String] = []
        _ = try TranscriptLineReader.read(url, from: 0, lines: .turnAndUserCandidates) { line, isTurn in
            let text = String(decoding: line, as: UTF8.self)
            both.append(text)
            if isTurn { flaggedTurn.append(text) }
        }
        #expect(flaggedTurn == turnOnly)
        #expect(turnOnly == [F.toolUse, quoting])
        #expect(both == [F.monitor, F.toolUse, quoting, F.toolResult, F.peer])
    }

    // MARK: - The scanner

    @Test func aScanReadsEachRowOnceAndTheAgentsMeta() async throws {
        let (root, dir) = try F.makeTree()
        defer { try? FileManager.default.removeItem(at: dir) }
        let scanner = JSONLScanner()
        let result = try await scanner.scan(roots: [root], collectMetadata: true) { (_: ParsedUsageEntry) in }
        let metadata = result.metadata
        // Five turn starts in the main transcript and one of the
        // subagent's own; its replays of the peer message and the tool call
        // are the same rows.
        #expect(metadata.turnStarts.count == 6)
        #expect(Set(metadata.turnStarts.map(\.uuid)).count == 6)
        #expect(metadata.toolUses.count == 1)
        #expect(metadata.toolResults.count == 1)
        // The replayed peer message, at one instant in both: the main
        // transcript's path sorts first (`s-main.jsonl` < `s-main/…`).
        let peer = try #require(metadata.turnStarts.first { $0.uuid.hasSuffix("552") })
        #expect(peer.fileKind == "main")
        let own = try #require(metadata.turnStarts.first { $0.uuid.hasPrefix("22222222") })
        #expect(own.fileKind == "subagent" && own.agentId == "a0123456789abcdef" && own.isSidechain == true)

        let agent = try #require(metadata.agents.first)
        #expect(metadata.agents.count == 1)
        #expect(agent.agentId == "a0123456789abcdef")
        #expect(agent.sessionId == "s-main")
        #expect(agent.fileKind == "subagent")
        #expect(agent.agentType == "general-purpose")
        #expect(agent.requestedModel == "sonnet")
        #expect(agent.spawnDepth == 2 && agent.requestShape == "background")
        #expect(agent.requestNonInteractive == true && agent.isBuiltIn == true && agent.isFork == false)
        #expect(agent.toolUseId == "toolu_01SPAWN" && agent.parentAgentId == "aparent0000000000")
        #expect(agent.effort == "high" && agent.pickedEffortModel == "claude-opus-5-5")
        #expect(agent.spawnedWithWorktree == true)
        let text = String(describing: agent)
        for secret in ["secret", "Research", "/Users/u"] { #expect(!text.contains(secret)) }

        // Without the metadata asked for, the turns are the same and nothing else is read.
        let plain = try await JSONLScanner().scan(roots: [root]) { (_: ParsedUsageEntry) in }
        #expect(plain.metadata.isEmpty)
        #expect(plain.progress.entriesAccepted == result.progress.entriesAccepted)
        #expect(plain.progress.entriesParsed == result.progress.entriesParsed)

        // Read again from the cursors it left: nothing new, and the meta,
        // unchanged, is not read again.
        let again = try await scanner.scan(roots: [root], cursors: result.updatedCursors,
                                           collectMetadata: true) { (_: ParsedUsageEntry) in }
        #expect(again.metadata.isEmpty)
    }

    @Test func theQueueHandsOverInOrderAndKeepsItsBound() {
        let queue = ArchiveMetadataQueue(capacity: 3)
        var first = TranscriptMetadata()
        first.toolUses = [ToolUseRow(timestampMicros: 1, toolUseId: "a"), ToolUseRow(timestampMicros: 2, toolUseId: "b")]
        var second = TranscriptMetadata()
        second.toolUses = [ToolUseRow(timestampMicros: 3, toolUseId: "c")]
        queue.enqueue(first)
        queue.enqueue(second)
        queue.enqueue(TranscriptMetadata())
        #expect(queue.count == 3)
        #expect(queue.drain().toolUses.map(\.toolUseId) == ["a", "b", "c"])
        #expect(queue.count == 0 && queue.drain().isEmpty)
        // Over the bound, the earliest batch goes whole.
        queue.enqueue(first)
        queue.enqueue(first)
        #expect(queue.count == 2)
    }
}
