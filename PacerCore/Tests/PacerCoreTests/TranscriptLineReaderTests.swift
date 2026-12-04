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
        let outcome = try TranscriptLineReader.read(url, from: offset, lines: which, chunkBytes: chunkBytes) {
            lines.append(Array($0))
        }
        return (lines, outcome.end - offset)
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

    // MARK: - Resuming at a cursor

    /// Read `url` from `offset`, checking `tailHash`, and keep what came.
    static func resume(_ url: URL, at offset: Int64, expecting tailHash: Int64?, chunkBytes: Int = 64)
        throws -> (lines: [[UInt8]], outcome: TranscriptLineReader.Outcome) {
        var lines: [[UInt8]] = []
        let outcome = try TranscriptLineReader.read(url, from: offset, expecting: tailHash, chunkBytes: chunkBytes) {
            lines.append(Array($0))
        }
        return (lines, outcome)
    }

    /// The hash a read leaves is of the 64 bytes before where it ended (fewer
    /// near the start), however the reads fell, from wherever it began.
    @Test func theTailHashIsOfTheBytesBeforeTheEnd() throws {
        var rng = SplitMix64(state: 64)
        for chunk in [1, 5, 64, 100, 5000] {
            for _ in 0..<30 {
                let bytes = Self.randomFile(&rng, chunk: chunk)
                let url = try temporaryFile(bytes)
                defer { try? FileManager.default.removeItem(at: url) }
                let starts = [0] + bytes.indices.filter { bytes[$0] == 0x0A }.map { $0 + 1 }
                for offset in starts.shuffled(using: &rng).prefix(3) {
                    let read = try Self.resume(url, at: Int64(offset), expecting: nil, chunkBytes: chunk).outcome
                    let end = Int(read.end)
                    #expect(!read.restarted)
                    #expect(read.tailHash == (end == 0 ? nil
                        : TranscriptLineReader.hash(bytes[max(0, end - TranscriptLineReader.tailBytes)..<end])))
                }
            }
        }
    }

    /// Claude Code appends: the bytes before the cursor are unchanged, the
    /// check passes, and only what was appended is read.
    @Test func anAppendedFileResumesAtItsCursor() throws {
        let url = try temporaryFile(Array("first line\nsecond line\n".utf8))
        defer { try? FileManager.default.removeItem(at: url) }
        let before = try Self.resume(url, at: 0, expecting: nil).outcome
        let handle = try FileHandle(forWritingTo: url)
        try handle.seekToEnd()
        try handle.write(contentsOf: Data("third line\nunfinished".utf8))
        try handle.close()

        let after = try Self.resume(url, at: before.end, expecting: before.tailHash)
        #expect(!after.outcome.restarted)
        #expect(after.lines == [Array("third line".utf8)])
        #expect(after.outcome.end == before.end + 11)
    }

    /// A longer file with other bytes before the cursor is a replacement: read
    /// from the start. Trusting the offset read it from mid-line, and never
    /// read the lines before it at all.
    @Test func aReplacedFileIsReadFromTheStart() throws {
        let url = try temporaryFile(Array("old one\nold two\n".utf8))
        defer { try? FileManager.default.removeItem(at: url) }
        let before = try Self.resume(url, at: 0, expecting: nil).outcome
        let replacement = Array("new first line\nnew second line\nnew third\n".utf8)
        try Data(replacement).write(to: url)

        let after = try Self.resume(url, at: before.end, expecting: before.tailHash)
        #expect(after.outcome.restarted)
        #expect(after.lines == ["new first line", "new second line", "new third"].map { Array($0.utf8) })
        #expect(after.outcome.end == Int64(replacement.count))
        #expect(after.outcome.tailHash == TranscriptLineReader.hash(replacement.suffix(64)))

        // The same file with the same size: checked, and read again too.
        let sameSize = try temporaryFile(Array("aaaa\nbbbb\n".utf8))
        defer { try? FileManager.default.removeItem(at: sameSize) }
        let seen = try Self.resume(sameSize, at: 0, expecting: nil).outcome
        try Data("cccc\ndddd\n".utf8).write(to: sameSize)
        let reread = try Self.resume(sameSize, at: seen.end, expecting: seen.tailHash)
        #expect(reread.outcome.restarted)
        #expect(reread.lines == ["cccc", "dddd"].map { Array($0.utf8) })
    }

    /// A cursor saved before the check, or by a bulk import, has no hash: it
    /// resumes where it says, as before, and comes away with one.
    @Test func aCursorWithoutAHashResumesUnchecked() throws {
        let url = try temporaryFile(Array("abc\ndef\nghi\n".utf8))
        defer { try? FileManager.default.removeItem(at: url) }
        let read = try Self.resume(url, at: 4, expecting: nil)
        #expect(!read.outcome.restarted)
        #expect(read.lines == ["def", "ghi"].map { Array($0.utf8) })
        #expect(read.outcome.tailHash == TranscriptLineReader.hash(Array("abc\ndef\nghi\n".utf8)))
    }

    /// A file that no longer reaches the offset (cut short between the look
    /// and the read) is read from the start as well.
    @Test func aFileShorterThanTheOffsetIsReadFromTheStart() throws {
        let url = try temporaryFile(Array("abc\n".utf8))
        defer { try? FileManager.default.removeItem(at: url) }
        let read = try Self.resume(url, at: 100, expecting: 42)
        #expect(read.outcome.restarted)
        #expect(read.lines == [Array("abc".utf8)])
        #expect(read.outcome.end == 4)
    }

    @Test func throwsForAMissingFile() {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("pacer-missing-\(UUID().uuidString)")
        #expect(throws: (any Error).self) { try Self.read(url) }
    }
}
