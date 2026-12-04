import Foundation
import Testing
@testable import PacerCore

/// `TranscriptLineReader` must hand the scanner exactly what its old
/// byte-by-byte loop did: every complete non-empty line, in order, without its
/// `\n`, and the bytes consumed through the last `\n`, leaving an unfinished
/// line for the next scan (correctness rules 3 and 6). Checked against a
/// plain split of the same bytes, over random files and read sizes small
/// enough that lines cross, end on and start on read boundaries, and lines
/// longer than the buffer make it grow.
@Suite("Transcript line reader")
struct TranscriptLineReaderTests {

    /// Deterministic, so a failure reproduces.
    struct SplitMix64: RandomNumberGenerator {
        var state: UInt64
        mutating func next() -> UInt64 {
            state &+= 0x9E37_79B9_7F4A_7C15
            var z = state
            z = (z ^ (z >> 30)) &* 0xBF58_476D_1CE4_E5B9
            z = (z ^ (z >> 27)) &* 0x94D0_49BB_1331_11EB
            return z ^ (z >> 31)
        }
    }

    /// What the old loop delivered for `bytes` read from `offset`.
    static func expected(_ bytes: [UInt8], from offset: Int) -> (lines: [[UInt8]], consumed: Int64) {
        let rest = bytes[offset...]
        guard let last = rest.lastIndex(of: 0x0A) else { return ([], 0) }
        let lines = rest[..<last].split(separator: 0x0A, omittingEmptySubsequences: true).map(Array.init)
        return (lines, Int64(last + 1 - offset))
    }

    static func read(_ url: URL, from offset: Int64 = 0, lines which: TranscriptLineReader.Lines = .all,
                     chunkBytes: Int = TranscriptLineReader.chunkBytes)
        throws -> (lines: [[UInt8]], consumed: Int64) {
        var lines: [[UInt8]] = []
        let consumed = try TranscriptLineReader.read(url, from: offset, lines: which, chunkBytes: chunkBytes) {
            lines.append(Array($0))
        }
        return (lines, consumed)
    }

    /// Random lines: empty ones, `\r\n` endings, short and long lines, a few
    /// longer than the buffer, some holding a `TurnLineFilter` pattern, and
    /// sometimes no final newline.
    static func randomFile(_ rng: inout SplitMix64, chunk: Int) -> [UInt8] {
        let alphabet = Array(#"{}":,ab\ 0123"#.utf8) + [0x0D, 0x00, 0xC3, 0xA9]
        let patterns = [#""assistant""#, #"\u0061"#].map { Array($0.utf8) }
        var bytes: [UInt8] = []
        for _ in 0..<Int.random(in: 0...40, using: &rng) {
            if Int.random(in: 0..<4, using: &rng) == 0 { bytes += patterns.randomElement(using: &rng)! }
            let length: Int
            switch Int.random(in: 0..<10, using: &rng) {
            case 0: length = 0
            case 1: length = Int.random(in: (chunk * 2)...(chunk * 4 + 1), using: &rng)
            case 2, 3: length = Int.random(in: 1...max(1, chunk), using: &rng)
            default: length = Int.random(in: 1...300, using: &rng)
            }
            for _ in 0..<length { bytes.append(alphabet.randomElement(using: &rng)!) }
            if Int.random(in: 0..<5, using: &rng) == 0 { bytes.append(0x0D) }
            bytes.append(0x0A)
        }
        if Bool.random(using: &rng) {
            for _ in 0..<Int.random(in: 1...200, using: &rng) { bytes.append(alphabet.randomElement(using: &rng)!) }
        }
        return bytes
    }

    func temporaryFile(_ bytes: [UInt8]) throws -> URL {
        let url = FileManager.default.temporaryDirectory
            .appendingPathComponent("pacer-line-reader-\(UUID().uuidString).jsonl")
        try Data(bytes).write(to: url)
        return url
    }

    @Test(arguments: [1, 2, 3, 16, 64, 1000, TranscriptLineReader.chunkBytes])
    func readsWhatAPlainSplitReads(chunk: Int) throws {
        var rng = SplitMix64(state: UInt64(chunk))
        for _ in 0..<(chunk == TranscriptLineReader.chunkBytes ? 5 : 60) {
            let bytes = Self.randomFile(&rng, chunk: min(chunk, 4096))
            let url = try temporaryFile(bytes)
            defer { try? FileManager.default.removeItem(at: url) }

            let whole = try Self.read(url, chunkBytes: chunk)
            let want = Self.expected(bytes, from: 0)
            #expect(whole.lines == want.lines)
            #expect(whole.consumed == want.consumed)

            // Resuming where a scan left off: after any line.
            let starts = [0] + bytes.indices.filter { bytes[$0] == 0x0A }.map { $0 + 1 }
            for offset in starts.shuffled(using: &rng).prefix(3) {
                let resumed = try Self.read(url, from: Int64(offset), chunkBytes: chunk)
                let wantResumed = Self.expected(bytes, from: offset)
                #expect(resumed.lines == wantResumed.lines)
                #expect(resumed.consumed == wantResumed.consumed)
            }
        }
    }

    /// The same bytes through the loop the scanner used before, verbatim.
    @Test func readsWhatTheOldLoopRead() throws {
        var rng = SplitMix64(state: 2026_12_04)
        for _ in 0..<40 {
            let bytes = Self.randomFile(&rng, chunk: 70_000)
            let url = try temporaryFile(bytes)
            defer { try? FileManager.default.removeItem(at: url) }
            var old: [[UInt8]] = []
            let oldConsumed = try JSONLIngestBench.legacyLines(of: url) { old.append(Array($0)) }
            let new = try Self.read(url)
            #expect(new.lines == old)
            #expect(new.consumed == oldConsumed)
        }
    }

    /// Only the lines holding a pattern are handed over, the rest are still
    /// consumed: the cursor moves past the lines it skipped.
    @Test(arguments: [1, 7, 64, 1000, TranscriptLineReader.chunkBytes])
    func handsOverOnlyTurnCandidates(chunk: Int) throws {
        var rng = SplitMix64(state: UInt64(chunk) &+ 99)
        for _ in 0..<(chunk == TranscriptLineReader.chunkBytes ? 5 : 40) {
            let bytes = Self.randomFile(&rng, chunk: min(chunk, 4096))
            let url = try temporaryFile(bytes)
            defer { try? FileManager.default.removeItem(at: url) }
            let want = Self.expected(bytes, from: 0)
            let got = try Self.read(url, lines: .turnCandidates, chunkBytes: chunk)
            #expect(got.lines == want.lines.filter { $0.withUnsafeBytes(TurnLineFilter.mayHoldTurn) })
            #expect(got.consumed == want.consumed)
        }
    }

    @Test func leavesAnUnfinishedLastLine() throws {
        let url = try temporaryFile(Array("one\ntwo\nthr".utf8))
        defer { try? FileManager.default.removeItem(at: url) }
        let got = try Self.read(url, chunkBytes: 4)
        #expect(got.lines == [Array("one".utf8), Array("two".utf8)])
        #expect(got.consumed == 8)
    }

    @Test func readsNothingFromAFileWithNoNewline() throws {
        let url = try temporaryFile(Array("no newline yet".utf8))
        defer { try? FileManager.default.removeItem(at: url) }
        let got = try Self.read(url)
        #expect(got.lines.isEmpty)
        #expect(got.consumed == 0)
    }

    @Test func readsNothingPastTheEnd() throws {
        let url = try temporaryFile(Array("a\n".utf8))
        defer { try? FileManager.default.removeItem(at: url) }
        let got = try Self.read(url, from: 2)
        #expect(got.lines.isEmpty)
        #expect(got.consumed == 0)
    }

    @Test func throwsForAMissingFile() {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("pacer-missing-\(UUID().uuidString)")
        #expect(throws: (any Error).self) { try Self.read(url) }
    }
}
