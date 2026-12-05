import PacerTestSandbox
import Foundation
import Testing
@testable import PacerCore

/// The scanner decodes only the lines `TurnLineFilter` keeps. It must keep
/// every line the decoder would turn into an entry, and its fast search must
/// find exactly what a plain byte-by-byte search finds.
@Suite("Turn line filter")
struct TurnLineFilterTests {

    static let opus = "claude-opus-5-5"

    /// The first offset at or after `start` where a pattern begins, one byte
    /// at a time.
    static func naive(_ bytes: [UInt8], from start: Int) -> Int? {
        let assistant = Array(#""assistant""#.utf8)
        for i in start..<max(start, bytes.count) {
            if bytes[i] == 0 { return i }
            if i + 11 <= bytes.count, bytes[i..<(i + 11)].elementsEqual(assistant) { return i }
            if i + 5 <= bytes.count, bytes[i] == 0x5C, bytes[i + 1] == 0x75, bytes[i + 2] == 0x30,
               bytes[i + 3] == 0x30, bytes[i + 4] == 0x36 || bytes[i + 4] == 0x37 { return i }
        }
        return nil
    }

    /// The search, through both implementations: they must agree with each
    /// other, and the caller checks the answer against `naive`.
    static func firstMatch(_ bytes: [UInt8], from start: Int) -> Int? {
        bytes.withUnsafeBytes { buffer in
            let vectors = TurnLineFilter.firstMatchByVectors(in: buffer, from: start)
            let words = TurnLineFilter.firstMatchByWords(in: buffer, from: start)
            #expect(vectors == words)
            #expect(TurnLineFilter.firstMatch(in: buffer, from: start) == words)
            return words
        }
    }

    static func mayHoldTurn(_ line: String) -> Bool {
        Array(line.utf8).withUnsafeBytes { TurnLineFilter.mayHoldTurn($0) }
    }

    /// Random bytes built from the patterns, their pieces and near misses, so
    /// every pattern turns up at every offset of the 16-byte steps, cut short
    /// by the buffer's end, and next to things that nearly match.
    @Test func findsWhatAPlainSearchFinds() {
        let pieces: [[UInt8]] = [
            #""assistant""#, #""assistan"#, #"assistant""#, #""Assistant""#, #""assistant\""#,
            #"\u0061"#, #"\u0074"#, #"\u006E"#, #"\u0041"#, #"\u00"#, #"\u0"#, #"\u"#, #"\\u0073"#,
            #"""#, "a", "x", "\\", "0", "6", "7", "u", " ", "\n", #"":""#,
        ].map { Array($0.utf8) } + [[0x00], [0xC3, 0xA9]]
        var rng = TranscriptLineReaderTests.SplitMix64(state: 362)
        for _ in 0..<3000 {
            var bytes: [UInt8] = []
            for _ in 0..<Int.random(in: 0...60, using: &rng) {
                // Mostly filler, so a match is the exception, as in a transcript.
                bytes += Int.random(in: 0..<4, using: &rng) == 0
                    ? pieces.randomElement(using: &rng)!
                    : Array(repeating: UInt8(ascii: "x"), count: Int.random(in: 1...20, using: &rng))
            }
            for start in Set([0, Int.random(in: 0...bytes.count, using: &rng), bytes.count]) {
                #expect(Self.firstMatch(bytes, from: start) == Self.naive(bytes, from: start))
            }
        }
    }

    /// Each pattern at every offset of a step, in buffers that end just
    /// after it and just inside it.
    @Test func findsEachPatternAtEveryOffset() {
        // Each pattern, and how many of its bytes make a match: an escape
        // matches on `\u006` or `\u007`, before its last hex digit.
        let patterns: [(bytes: [UInt8], matched: Int)] = [
            (Array(#""assistant""#.utf8), 11), (Array(#"\u0061"#.utf8), 5),
            (Array(#"\u0074"#.utf8), 5), ([0], 1),
        ]
        for (pattern, matched) in patterns {
            for offset in 0..<40 {
                for after in 0..<20 {
                    let bytes = Array(repeating: UInt8(ascii: "x"), count: offset) + pattern
                        + Array(repeating: UInt8(ascii: "x"), count: after)
                    #expect(Self.firstMatch(bytes, from: 0) == offset)
                    #expect(Self.firstMatch(bytes, from: offset + 1) == nil)
                    // Cut one byte short of a match: none.
                    #expect(Self.firstMatch(Array(bytes[..<(offset + matched - 1)]), from: 0) == nil)
                }
            }
        }
    }

    /// Every way a JSON line can spell an assistant turn that the decoder
    /// accepts is kept. Escaped letters and UTF-16 are allowed by JSON, and
    /// the scanner read them before the filter, so it still does.
    @Test func keepsEverySpellingTheDecoderReadsAsATurn() throws {
        let rest = #""timestamp":"2026-03-01T12:00:00.000Z","requestId":"r1","message":{"id":"m1","model":"\#(Self.opus)","usage":{"input_tokens":1,"output_tokens":2}}}"#
        let spellings = [
            #"{"type":"assistant","#,
            #"{"type" : "assistant" ,"#,
            #"{"type":"\u0061ssistant","#,
            #"{"type":"assis\u0074a\u006Et","#,
            #"{"t\u0079pe":"assistant","#,
        ]
        for head in spellings {
            let line = head + rest
            #expect(JSONLLineParser.parse(line: line) != nil, "\(head)")
            #expect(Self.mayHoldTurn(line), "\(head)")
        }
        // UTF-16 holds NUL bytes, so it is kept whether or not it decodes.
        var utf16 = Data([0xFF, 0xFE])
        for unit in (#"{"type":"assistant","# + rest).utf16 { withUnsafeBytes(of: unit.littleEndian) { utf16.append(contentsOf: $0) } }
        #expect(utf16.withUnsafeBytes { TurnLineFilter.mayHoldTurn($0) })
    }

    /// Lines that hold the filter's bytes or the word "usage" without being a
    /// turn: the decoder still decides, and makes nothing of them. And lines
    /// the filter skips make nothing either.
    @Test func linesThatOnlyQuoteAssistantOrUsageMakeNoEntry() async throws {
        let notTurns = [
            // Skipped: the quotes inside a string are escaped.
            #"{"type":"user","message":{"role":"user","content":"say \"assistant\" and \"usage\""}}"#,
            // Kept, then rejected: a value that is "assistant", on a user line.
            #"{"type":"user","timestamp":"2026-03-01T12:00:00.000Z","message":{"role":"assistant","model":"\#(Self.opus)","usage":{"input_tokens":5,"output_tokens":5}}}"#,
            // Kept, then rejected: a request log replaying an assistant turn.
            #"{"type":"api-request","timestamp":"2026-03-01T12:00:00.000Z","params":{"messages":[{"role":"assistant","content":"{\"type\":\"assistant\",\"message\":{\"usage\":{\"input_tokens\":9}}}"}]}}"#,
            // Skipped: not the word on its own.
            #"{"type":"assistant-draft","timestamp":"2026-03-01T12:00:00.000Z","message":{"model":"\#(Self.opus)","usage":{"input_tokens":5}}}"#,
            // Skipped: usage numbers, but no turn.
            #"{"type":"cost-state","modelUsage":{"\#(Self.opus)":{"inputTokens":5632,"outputTokens":32851}}}"#,
        ]
        for line in notTurns { #expect(JSONLLineParser.parseAll(line: Data(line.utf8)).isEmpty, "\(line)") }
        #expect(!Self.mayHoldTurn(notTurns[0]))
        #expect(Self.mayHoldTurn(notTurns[1]))
        #expect(Self.mayHoldTurn(notTurns[2]))
        #expect(!Self.mayHoldTurn(notTurns[3]))
        #expect(!Self.mayHoldTurn(notTurns[4]))

        // Through the scanner, beside one real turn: that turn, and nothing else.
        let fm = FileManager.default
        let base = TestSandbox.root.appendingPathComponent("pacer-filter-fixture-\(UUID().uuidString)")
        let proj = base.appendingPathComponent("projects/-tmp-acme")
        try fm.createDirectory(at: proj, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: base) }
        let turn = #"{"type":"assistant","timestamp":"2026-03-01T12:00:01.000Z","requestId":"r1","message":{"id":"m1","model":"\#(Self.opus)","stop_reason":"end_turn","usage":{"input_tokens":1,"output_tokens":2}}}"#
        try ((notTurns + [turn]).joined(separator: "\n") + "\n")
            .write(to: proj.appendingPathComponent("s.jsonl"), atomically: true, encoding: .utf8)
        let root = ClaudePathResolver.ResolvedRoot(root: base, projectsDirectory: base.appendingPathComponent("projects"))
        final class Box: @unchecked Sendable { var keys: [String?] = [] }
        let box = Box()
        let result = try await JSONLScanner().scan(roots: [root]) { (entry: ParsedUsageEntry) in box.keys.append(entry.dedupKey) }
        #expect(box.keys == ["m1:r1"])
        #expect(result.progress.entriesParsed == 1)
    }

    /// The scanner, decoding only the lines the filter keeps, against the old
    /// read path decoding every line: the same entries, field for field, the
    /// same counts and cursors, over the fixture trees of the ingest-parity
    /// and scanner suites.
    @Test func theScannerMatchesTheOldReadPath() async throws {
        let tree = try IngestParityTests.makeTree()
        defer { try? FileManager.default.removeItem(at: tree) }
        let root = ClaudePathResolver.ResolvedRoot(
            root: tree, projectsDirectory: tree.appendingPathComponent("projects", isDirectory: true))
        let reference = try JSONLIngestBench.referenceScan(root)
        final class Box: @unchecked Sendable { var entries: [ParsedUsageEntry] = [] }
        let box = Box()
        let result = try await JSONLScanner().scan(roots: [root]) { (entry: ParsedUsageEntry) in box.entries.append(entry) }
        #expect(!box.entries.isEmpty)
        #expect(result.progress.entriesParsed == reference.parsed)
        #expect(result.progress.duplicatesDropped == reference.repeats)
        let mine: [ParsedUsageEntry: Int] = Dictionary(box.entries.map { ($0, 1) }, uniquingKeysWith: +)
        let theirs: [ParsedUsageEntry: Int] = Dictionary(reference.entries.map { ($0, 1) }, uniquingKeysWith: +)
        #expect(mine == theirs)
        let offsets: [String: Int64] = result.updatedCursors.mapValues(\.byteOffset)
        #expect(offsets == reference.offsets)
    }
}
