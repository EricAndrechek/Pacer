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
/// - where the read ended: through the last `\n` read. Bytes after it are a
///   line Claude Code has not finished writing: not delivered, not counted, so
///   the cursor stays before them and the next scan reads that line whole.
///
/// And one thing it did not: a read that resumes at a cursor first checks the
/// 64 bytes before it against a hash taken when the cursor was saved. A
/// transcript only ever grows by appending, so they can differ only if the
/// file was replaced; then the read starts over from byte 0 (dedup, rules 1
/// and 7, makes the turns read twice a no-op). Without it, a replacement
/// longer than the old file was read from the old offset, mid-line, and the
/// turns before that offset never were. A cursor with no hash (saved before
/// this, or by a bulk import) resumes unchecked, as before, and gets one.
enum TranscriptLineReader {

    /// Bytes asked of each read.
    static let chunkBytes = 1 << 20

    /// How many bytes before a cursor its hash covers.
    static let tailBytes = 64

    /// FNV-1a, 64-bit: the same in every process and every build, which
    /// Swift's seeded `Hasher` is not, so it can be stored.
    static func hash(_ bytes: some Sequence<UInt8>) -> Int64 {
        var h: UInt64 = 0xCBF2_9CE4_8422_2325
        for byte in bytes { h = (h ^ UInt64(byte)) &* 0x0000_0100_0000_01B3 }
        return Int64(bitPattern: h)
    }

    struct Outcome: Equatable {
        /// Just past the last complete line: where the next read resumes.
        let end: Int64
        /// `hash` of the up to `tailBytes` bytes before `end`; nil at 0.
        let tailHash: Int64?
        /// The bytes before the offset asked for were not the ones its hash
        /// was taken of, or the file no longer reached it: read from 0 instead.
        let restarted: Bool
    }

    /// Which lines `read` hands over.
    enum Lines {
        /// Every complete line.
        case all
        /// Only the lines that can hold a billable turn (`TurnLineFilter`).
        /// The others are never looked at byte by byte, let alone decoded.
        case turnCandidates
    }

    /// Read `url` from `offset` to its end, calling `line` with each complete
    /// line `lines` asks for; the buffer it gets is valid only during the
    /// call. `tailHash`, the cursor's, is checked first (see above). The end
    /// returned counts every complete line, handed over or not. `chunkBytes`
    /// is for tests.
    static func read(
        _ url: URL, from offset: Int64, expecting tailHash: Int64? = nil, lines: Lines = .all,
        chunkBytes: Int = TranscriptLineReader.chunkBytes,
        line: (UnsafeRawBufferPointer) -> Void
    ) throws -> Outcome {
        let handle = try FileHandle(forReadingFrom: url)
        defer { try? handle.close() }
        let fd = handle.fileDescriptor

        // The bytes before the offset: checked, and the start of the tail
        // whose hash the next cursor keeps.
        var start = offset
        var tail: [UInt8] = []
        var restarted = false
        if offset > 0 {
            let want = Int(min(Int64(tailBytes), offset))
            tail = try readFully(fd, count: want, at: offset - Int64(want))
            if tail.count < want || (tailHash != nil && hash(tail) != tailHash) {
                start = 0
                tail = []
                restarted = true
            }
        }

        var capacity = 2 * chunkBytes
        var buffer = UnsafeMutableRawPointer.allocate(byteCount: capacity, alignment: 16)
        defer { buffer.deallocate() }
        // `buffer[0..<filled]`: an unfinished line (no newline in it), then
        // whatever the last read brought.
        var filled = 0
        var position = start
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
                case .all: forEachLine(in: region, line)
                case .turnCandidates: forEachTurnCandidate(in: region, line)
                }
            }
            consumed += Int64(complete)
            if complete >= tailBytes {
                tail = Array(UnsafeRawBufferPointer(start: buffer + (complete - tailBytes), count: tailBytes))
            } else {
                tail += UnsafeRawBufferPointer(start: buffer, count: complete)
                if tail.count > tailBytes { tail.removeFirst(tail.count - tailBytes) }
            }
            filled -= complete
            if filled > 0 { memmove(buffer, buffer + complete, filled) }
        }
        let end = start + consumed
        return Outcome(end: end, tailHash: end > 0 ? hash(tail) : nil, restarted: restarted)
    }

    /// Up to `count` bytes at `offset`: fewer only where the file ends.
    private static func readFully(_ fd: Int32, count: Int, at offset: Int64) throws -> [UInt8] {
        var bytes = [UInt8](repeating: 0, count: count)
        var got = 0
        while got < count {
            let n = bytes.withUnsafeMutableBytes { pread(fd, $0.baseAddress! + got, count - got, off_t(offset) + off_t(got)) }
            if n < 0 {
                if errno == EINTR { continue }
                throw POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO)
            }
            if n == 0 { break }
            got += n
        }
        return Array(bytes[..<got])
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
}
