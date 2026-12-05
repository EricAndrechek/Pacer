import Darwin
import Foundation

/// Reads a transcript's complete lines from a byte offset, a megabyte at a
/// time, without touching each byte in Swift.
///
/// The scanner used to append every byte to the line it was building and copy
/// each finished line out: a Swift loop over every byte, plus an allocation
/// per line, before any JSON was parsed. This finds newlines with `memchr`
/// (vectorised in libSystem), hands each line over as a view into its read
/// buffer, and keeps only the unfinished line between reads. Plain 1 MB
/// reads, not a memory map: measured on the same transcripts for the status
/// line, reads of 256 KB to 4 MB all performed alike and beat `mmap`, which
/// would also turn a file truncated under it into a crash.
///
/// What a caller sees is what the old loop gave it (correctness rules 3, 6):
/// - every complete line, without its `\n` (a `\r` before it stays), in file
///   order; an empty line is never delivered;
/// - the bytes consumed, through the last `\n` read. Bytes after it are a line
///   Claude Code has not finished writing: not delivered, not counted, so the
///   cursor stays before them and the next scan reads that line whole.
enum TranscriptLineReader {

    /// Bytes asked of each read.
    static let chunkBytes = 1 << 20

    /// Which lines `read` hands over.
    enum Lines {
        /// Every complete line.
        case all
        /// Only the lines that can hold a billable turn (`TurnLineFilter`).
        /// The others are never looked at byte by byte, let alone decoded.
        case turnCandidates
        /// Those, and the user records (`"type":"user"`), whose metadata the
        /// raw archive keeps (#275). Each line says whether it is a turn
        /// candidate: exactly the lines `turnCandidates` hands over are.
        case turnAndUserCandidates
    }

    /// Read `url` from `offset` to its end, calling `line` with each complete
    /// line `lines` asks for; the buffer it gets is valid only during the
    /// call. Returns the bytes consumed from `offset`, every complete line
    /// counted whether handed over or not. `chunkBytes` is for tests.
    static func read(
        _ url: URL, from offset: Int64, lines: Lines = .all,
        chunkBytes: Int = TranscriptLineReader.chunkBytes,
        line: (UnsafeRawBufferPointer) -> Void
    ) throws -> Int64 {
        try read(url, from: offset, lines: lines, chunkBytes: chunkBytes) { buffer, _ in line(buffer) }
    }

    /// `read`, telling each line handed over whether it is a turn candidate:
    /// always, but for `turnAndUserCandidates`' user records.
    static func read(
        _ url: URL, from offset: Int64, lines: Lines = .all,
        chunkBytes: Int = TranscriptLineReader.chunkBytes,
        candidate line: (UnsafeRawBufferPointer, Bool) -> Void
    ) throws -> Int64 {
        let handle = try FileHandle(forReadingFrom: url)
        defer { try? handle.close() }
        let fd = handle.fileDescriptor

        var capacity = 2 * chunkBytes
        var buffer = UnsafeMutableRawPointer.allocate(byteCount: capacity, alignment: 16)
        defer { buffer.deallocate() }
        // `buffer[0..<filled]`: an unfinished line (no newline in it), then
        // whatever the last read brought.
        var filled = 0
        var position = offset
        var consumed: Int64 = 0

        while true {
            // An unfinished line close to filling the buffer: grow it. Lines of
            // several MB are ordinary (a request log, a large tool input).
            if capacity - filled < (chunkBytes + 1) / 2 {
                let grown = UnsafeMutableRawPointer.allocate(byteCount: capacity * 2, alignment: 16)
                grown.copyMemory(from: buffer, byteCount: filled)
                buffer.deallocate()
                buffer = grown
                capacity *= 2
            }
            let got = pread(fd, buffer + filled, min(chunkBytes, capacity - filled), off_t(position))
            if got < 0 {
                if errno == EINTR { continue }
                throw POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO)
            }
            if got == 0 { break }
            position += Int64(got)
            // The carried bytes hold no newline: search only the new ones.
            let searched = filled
            filled += got
            guard let complete = endOfLastLine(in: buffer, from: searched, to: filled) else { continue }

            // A pool per read. Decoding a line can autorelease (dates go
            // through Objective-C), and a scan is one long task that nothing
            // else drains: when reads came back autoreleased, a full re-read
            // through this path (the bulk importer's fallback) kept every chunk
            // of a 13 GB transcript tree alive until the scan ended, and the
            // footprint climbed past 17 GB.
            autoreleasepool {
                let region = UnsafeRawBufferPointer(start: buffer, count: complete)
                switch lines {
                case .all: forEachLine(in: region) { line($0, true) }
                case .turnCandidates: forEachTurnCandidate(in: region) { line($0, true) }
                case .turnAndUserCandidates: forEachTurnOrUserCandidate(in: region, line)
                }
            }
            consumed += Int64(complete)
            filled -= complete
            if filled > 0 { memmove(buffer, buffer + complete, filled) }
        }
        return consumed
    }

    /// Just past the last newline in `p[from..<to]`, or nil if it holds none.
    /// Forward, a `memchr` per line: libc has no `memrchr` here, and the
    /// search runs at memory speed either way.
    static func endOfLastLine(in p: UnsafeRawPointer, from: Int, to: Int) -> Int? {
        var end: Int?
        var i = from
        while i < to, let newline = memchr(p + i, 0x0A, to - i) {
            i = p.distance(to: UnsafeRawPointer(newline)) + 1
            end = i
        }
        return end
    }

    /// Each non-empty line of `region`, which ends with a newline.
    static func forEachLine(in region: UnsafeRawBufferPointer, _ line: (UnsafeRawBufferPointer) -> Void) {
        guard let base = region.baseAddress else { return }
        var start = 0
        while start < region.count, let newline = memchr(base + start, 0x0A, region.count - start) {
            let end = base.distance(to: UnsafeRawPointer(newline))
            if end > start { line(UnsafeRawBufferPointer(start: base + start, count: end - start)) }
            start = end + 1
        }
    }

    /// Each line of `region` (which ends with a newline) that holds one of
    /// `TurnLineFilter`'s patterns. The filter's pass finds the next pattern,
    /// and only then are that line's ends looked for, so the lines between
    /// cost the pass alone.
    static func forEachTurnCandidate(in region: UnsafeRawBufferPointer, _ line: (UnsafeRawBufferPointer) -> Void) {
        guard let base = region.baseAddress else { return }
        var from = 0  // always the start of a line
        while let hit = TurnLineFilter.firstMatch(in: region, from: from) {
            let start = endOfLastLine(in: base, from: from, to: hit) ?? from
            // A pattern holds no newline and the region ends with one, so the
            // line's end is after the hit.
            guard let newline = memchr(base + hit, 0x0A, region.count - hit) else { return }
            let end = base.distance(to: UnsafeRawPointer(newline))
            line(UnsafeRawBufferPointer(start: base + start, count: end - start))
            from = end + 1
        }
    }

    /// Each line of `region` (which ends with a newline) that holds one of
    /// `TurnLineFilter`'s patterns or `"type":"user"`, with whether it holds
    /// one of the former. One filter pass finds the first of either; a line
    /// whose first is the user pattern is searched on for a turn pattern, so
    /// a line is a turn candidate here exactly when `forEachTurnCandidate`
    /// would hand it over.
    static func forEachTurnOrUserCandidate(
        in region: UnsafeRawBufferPointer, _ line: (UnsafeRawBufferPointer, Bool) -> Void
    ) {
        guard let base = region.baseAddress else { return }
        var from = 0  // always the start of a line
        while let hit = TurnLineFilter.firstCandidate(in: region, from: from) {
            let start = endOfLastLine(in: base, from: from, to: hit.offset) ?? from
            guard let newline = memchr(base + hit.offset, 0x0A, region.count - hit.offset) else { return }
            let end = base.distance(to: UnsafeRawPointer(newline))
            var isTurn = !hit.isUser
            if hit.isUser {
                let rest = UnsafeRawBufferPointer(start: base + hit.offset + 1, count: end - hit.offset - 1)
                isTurn = TurnLineFilter.firstMatch(in: rest, from: 0) != nil
            }
            line(UnsafeRawBufferPointer(start: base + start, count: end - start), isTurn)
            from = end + 1
        }
    }
}
