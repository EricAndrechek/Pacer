import Darwin

/// Which lines of a transcript can hold a billable turn, decided from their
/// bytes, before any JSON is parsed.
///
/// `JSONLLineParser` makes entries only from a line whose `type` decodes to
/// the string `assistant`, and every other field it reads sits on that same
/// line: session, `cwd`, version, entrypoint, usage, iterations (#218),
/// thinking tokens (#362). The scanner reads nothing from any other line. In
/// a line's bytes, a `type` of `assistant` is one of:
///
/// - `"assistant"` itself, quotes and all: how Claude Code (Node's
///   `JSON.stringify`) and any compact writer spells it, with or without
///   spaces around the colon;
/// - a spelling with an escaped letter. `assistant`'s letters are a, i, n, s
///   and t, U+0061 to U+0074, so the escape is `\u006X` or `\u007X`;
/// - a line in UTF-16 or UTF-32, which `JSONDecoder` reads too. Such a line
///   holds NUL bytes, which UTF-8 JSON never does: a control character inside
///   a string must be escaped.
///
/// A line with none of these can't be a turn, so the scanner skips it without
/// parsing it: on a real transcript tree, 85% of the bytes (request logs, tool
/// results, attachments). A line that has one is decoded in full, and the
/// decoder decides, exactly as before: a user line quoting `"assistant"`, or a
/// request log carrying `"role":"assistant"`, costs a decode and yields
/// nothing. `ArchiveImporter` skips on the first pattern alone
/// (`contains(json, '"assistant"')`); the other two keep the line scanner
/// accepting every line it ever accepted.
enum TurnLineFilter {

    /// The offset in `buffer` of the first pattern at or after `start`, or nil.
    ///
    /// Two implementations of one search, because a debug build is what
    /// `make install` puts on the owner's Mac by default: Swift's SIMD types
    /// are lane loops without the optimizer (12 MB/s in a debug build, against
    /// 3.9 GB/s optimized), while plain 64-bit arithmetic stays fast in both
    /// (580 MB/s debug, about 1 GB/s optimized). Each build takes the faster;
    /// `TurnLineFilterTests` holds both to a byte-by-byte search in every build.
    static func firstMatch(in buffer: UnsafeRawBufferPointer, from start: Int) -> Int? {
        #if DEBUG
        firstMatchByWords(in: buffer, from: start)
        #else
        firstMatchByVectors(in: buffer, from: start)
        #endif
    }

    /// 16 positions a step. Each step loads the bytes at offsets 0, 1, 3 and 10
    /// from each position, which is enough to rule out all three patterns at
    /// once, and checks the 16 positions one by one only when one could start
    /// there. XOR and OR, not `.==`: Swift lowers SIMD bitwise operations to
    /// vector instructions, and its comparisons lane by lane. Side by side on
    /// 100 MB of a real transcript, optimized: 3.9 GB/s, against 17 MB/s for
    /// the same test written with `.==` and 264 MB/s for libc `memmem` on
    /// `"assistant"` alone. A lane that is zero after the XORs matched.
    static func firstMatchByVectors(in buffer: UnsafeRawBufferPointer, from start: Int) -> Int? {
        guard let base = buffer.baseAddress else { return nil }
        let end = buffer.count
        var i = start
        while i + 26 <= end {
            if blockMayMatch(base, i) {
                for k in i..<(i + 16) where matches(base, at: k, end: end) { return k }
            }
            i += 16
        }
        while i < end {
            if matches(base, at: i, end: end) { return i }
            i += 1
        }
        return nil
    }

    /// The same test as `firstMatchByVectors`, 8 positions a step in one
    /// 64-bit word per load.
    static func firstMatchByWords(in buffer: UnsafeRawBufferPointer, from start: Int) -> Int? {
        guard let base = buffer.baseAddress else { return nil }
        let end = buffer.count
        var i = start
        while i + 18 <= end {
            if wordMayMatch(base, i) {
                for k in i..<(i + 8) where matches(base, at: k, end: end) { return k }
            }
            i += 8
        }
        while i < end {
            if matches(base, at: i, end: end) { return i }
            i += 1
        }
        return nil
    }

    /// Whether `line` holds one of the patterns.
    static func mayHoldTurn(_ line: UnsafeRawBufferPointer) -> Bool {
        firstMatch(in: line, from: 0) != nil
    }

    private typealias Bytes = SIMD16<UInt8>

    /// Whether one of the patterns may start at one of `p[i..<i+16]`. Reads
    /// `p[i..<i+26]`. Never false where one does start.
    @inline(__always)
    private static func blockMayMatch(_ p: UnsafeRawPointer, _ i: Int) -> Bool {
        let b0 = p.loadUnaligned(fromByteOffset: i, as: Bytes.self)
        let b1 = p.loadUnaligned(fromByteOffset: i + 1, as: Bytes.self)
        let b3 = p.loadUnaligned(fromByteOffset: i + 3, as: Bytes.self)
        let b10 = p.loadUnaligned(fromByteOffset: i + 10, as: Bytes.self)
        // `"a` and a `"` 10 bytes on: where `"assistant"` can start.
        let quoted = (b0 ^ Bytes(repeating: 0x22)) | (b1 ^ Bytes(repeating: 0x61))
            | (b10 ^ Bytes(repeating: 0x22))
        // `\u` and a `0` 3 bytes on: where `\u00` can start.
        let escaped = (b0 ^ Bytes(repeating: 0x5C)) | (b1 ^ Bytes(repeating: 0x75))
            | (b3 ^ Bytes(repeating: 0x30))
        let zero = zeroLanes(quoted) | zeroLanes(escaped) | zeroLanes(b0)
        return (zero[0] | zero[1]) != 0
    }

    /// `blockMayMatch` for `p[i..<i+8]`, reading `p[i..<i+18]`.
    @inline(__always)
    private static func wordMayMatch(_ p: UnsafeRawPointer, _ i: Int) -> Bool {
        let b0 = p.loadUnaligned(fromByteOffset: i, as: UInt64.self)
        let b1 = p.loadUnaligned(fromByteOffset: i + 1, as: UInt64.self)
        let b3 = p.loadUnaligned(fromByteOffset: i + 3, as: UInt64.self)
        let b10 = p.loadUnaligned(fromByteOffset: i + 10, as: UInt64.self)
        let quoted = (b0 ^ 0x2222_2222_2222_2222) | (b1 ^ 0x6161_6161_6161_6161) | (b10 ^ 0x2222_2222_2222_2222)
        let escaped = (b0 ^ 0x5C5C_5C5C_5C5C_5C5C) | (b1 ^ 0x7575_7575_7575_7575) | (b3 ^ 0x3030_3030_3030_3030)
        return (zeroByte(quoted) | zeroByte(escaped) | zeroByte(b0)) != 0
    }

    @inline(__always)
    private static func zeroByte(_ x: UInt64) -> UInt64 {
        (x &- 0x0101_0101_0101_0101) & ~x & 0x8080_8080_8080_8080
    }

    /// Nonzero in a 64-bit half that has a zero byte, zero in one that has
    /// none (the classic bit trick, exact as to whether there is one).
    @inline(__always)
    private static func zeroLanes(_ v: Bytes) -> SIMD2<UInt64> {
        let x = unsafeBitCast(v, to: SIMD2<UInt64>.self)
        return (x &- SIMD2(repeating: 0x0101_0101_0101_0101)) & ~x & SIMD2(repeating: 0x8080_8080_8080_8080)
    }

    /// Whether a pattern starts at `p[i]`, reading no further than `p[end - 1]`.
    @inline(__always)
    private static func matches(_ p: UnsafeRawPointer, at i: Int, end: Int) -> Bool {
        switch p.load(fromByteOffset: i, as: UInt8.self) {
        case 0x00:
            return true
        case 0x22:  // "assistant"
            return i + 11 <= end
                && p.loadUnaligned(fromByteOffset: i, as: UInt64.self) == assistantHead
                && p.loadUnaligned(fromByteOffset: i + 7, as: UInt32.self) == assistantTail
        case 0x5C:  // \u006 or \u007
            guard i + 5 <= end else { return false }
            let digit = p.load(fromByteOffset: i + 4, as: UInt8.self)
            return p.load(fromByteOffset: i + 1, as: UInt8.self) == 0x75
                && p.load(fromByteOffset: i + 2, as: UInt8.self) == 0x30
                && p.load(fromByteOffset: i + 3, as: UInt8.self) == 0x30
                && (digit == 0x36 || digit == 0x37)
        default:
            return false
        }
    }

    // MARK: - With the user records (#275)

    /// `firstMatch`, with one more pattern: `"type":"user"`, how a user
    /// record's `type` is written. The scanner reads user records only when
    /// it collects the transcript metadata for the raw archive (#275): what
    /// started each turn, and each tool result's size. `isUser` says which
    /// pattern was found, the turn patterns first where both start at one
    /// offset (they can't: they begin with different bytes).
    ///
    /// One pass for all four patterns, not a second pass for the new one: a
    /// pass over every byte is what this filter costs, and a debug build
    /// (what `make install` builds by default) runs it at under 1 GB/s.
    static func firstCandidate(in buffer: UnsafeRawBufferPointer, from start: Int) -> (offset: Int, isUser: Bool)? {
        #if DEBUG
        firstCandidateByWords(in: buffer, from: start)
        #else
        firstCandidateByVectors(in: buffer, from: start)
        #endif
    }

    /// `firstMatchByVectors` with the user pattern: two more loads a step,
    /// at offsets 8 and 12, where `"type":"user"` has its `u` and closing `"`.
    static func firstCandidateByVectors(in buffer: UnsafeRawBufferPointer, from start: Int) -> (offset: Int, isUser: Bool)? {
        guard let base = buffer.baseAddress else { return nil }
        let end = buffer.count
        var i = start
        while i + 28 <= end {
            if blockMayMatchWithUser(base, i) {
                for k in i..<(i + 16) {
                    if let isUser = candidate(base, at: k, end: end) { return (k, isUser) }
                }
            }
            i += 16
        }
        while i < end {
            if let isUser = candidate(base, at: i, end: end) { return (i, isUser) }
            i += 1
        }
        return nil
    }

    /// The same test as `firstCandidateByVectors`, 8 positions a step.
    static func firstCandidateByWords(in buffer: UnsafeRawBufferPointer, from start: Int) -> (offset: Int, isUser: Bool)? {
        guard let base = buffer.baseAddress else { return nil }
        let end = buffer.count
        var i = start
        while i + 20 <= end {
            if wordMayMatchWithUser(base, i) {
                for k in i..<(i + 8) {
                    if let isUser = candidate(base, at: k, end: end) { return (k, isUser) }
                }
            }
            i += 8
        }
        while i < end {
            if let isUser = candidate(base, at: i, end: end) { return (i, isUser) }
            i += 1
        }
        return nil
    }

    /// Whether `line` holds `"type":"user"`.
    static func holdsUserType(_ line: UnsafeRawBufferPointer) -> Bool {
        guard let base = line.baseAddress else { return false }
        var i = 0
        while i + 13 <= line.count {
            if matchesUser(base, at: i, end: line.count) { return true }
            i += 1
        }
        return false
    }

    /// false for a turn pattern at `p[i]`, true for the user pattern, nil for neither.
    @inline(__always)
    private static func candidate(_ p: UnsafeRawPointer, at i: Int, end: Int) -> Bool? {
        if matches(p, at: i, end: end) { return false }
        if matchesUser(p, at: i, end: end) { return true }
        return nil
    }

    /// `blockMayMatch`, or `"t` with a `u` 8 bytes on and a `"` 12 on. Reads
    /// `p[i..<i+28]`.
    @inline(__always)
    private static func blockMayMatchWithUser(_ p: UnsafeRawPointer, _ i: Int) -> Bool {
        let b0 = p.loadUnaligned(fromByteOffset: i, as: Bytes.self)
        let b1 = p.loadUnaligned(fromByteOffset: i + 1, as: Bytes.self)
        let b3 = p.loadUnaligned(fromByteOffset: i + 3, as: Bytes.self)
        let b8 = p.loadUnaligned(fromByteOffset: i + 8, as: Bytes.self)
        let b10 = p.loadUnaligned(fromByteOffset: i + 10, as: Bytes.self)
        let b12 = p.loadUnaligned(fromByteOffset: i + 12, as: Bytes.self)
        let quote = b0 ^ Bytes(repeating: 0x22)
        let quoted = quote | (b1 ^ Bytes(repeating: 0x61)) | (b10 ^ Bytes(repeating: 0x22))
        let escaped = (b0 ^ Bytes(repeating: 0x5C)) | (b1 ^ Bytes(repeating: 0x75))
            | (b3 ^ Bytes(repeating: 0x30))
        let user = quote | (b1 ^ Bytes(repeating: 0x74)) | (b8 ^ Bytes(repeating: 0x75))
            | (b12 ^ Bytes(repeating: 0x22))
        let zero = zeroLanes(quoted) | zeroLanes(escaped) | zeroLanes(user) | zeroLanes(b0)
        return (zero[0] | zero[1]) != 0
    }

    /// `blockMayMatchWithUser` for `p[i..<i+8]`, reading `p[i..<i+20]`.
    @inline(__always)
    private static func wordMayMatchWithUser(_ p: UnsafeRawPointer, _ i: Int) -> Bool {
        let b0 = p.loadUnaligned(fromByteOffset: i, as: UInt64.self)
        let b1 = p.loadUnaligned(fromByteOffset: i + 1, as: UInt64.self)
        let b3 = p.loadUnaligned(fromByteOffset: i + 3, as: UInt64.self)
        let b8 = p.loadUnaligned(fromByteOffset: i + 8, as: UInt64.self)
        let b10 = p.loadUnaligned(fromByteOffset: i + 10, as: UInt64.self)
        let b12 = p.loadUnaligned(fromByteOffset: i + 12, as: UInt64.self)
        let quote = b0 ^ 0x2222_2222_2222_2222
        let quoted = quote | (b1 ^ 0x6161_6161_6161_6161) | (b10 ^ 0x2222_2222_2222_2222)
        let escaped = (b0 ^ 0x5C5C_5C5C_5C5C_5C5C) | (b1 ^ 0x7575_7575_7575_7575) | (b3 ^ 0x3030_3030_3030_3030)
        let user = quote | (b1 ^ 0x7474_7474_7474_7474) | (b8 ^ 0x7575_7575_7575_7575)
            | (b12 ^ 0x2222_2222_2222_2222)
        return (zeroByte(quoted) | zeroByte(escaped) | zeroByte(user) | zeroByte(b0)) != 0
    }

    /// Whether `"type":"user"` starts at `p[i]`, reading no further than `p[end - 1]`.
    @inline(__always)
    private static func matchesUser(_ p: UnsafeRawPointer, at i: Int, end: Int) -> Bool {
        i + 13 <= end
            && p.loadUnaligned(fromByteOffset: i, as: UInt64.self) == userHead
            && p.loadUnaligned(fromByteOffset: i + 8, as: UInt32.self) == userTail
            && p.load(fromByteOffset: i + 12, as: UInt8.self) == 0x22
    }

    /// `"type":"user"` as loads: bytes 0-7 (`"type":"`) and 8-11 (`user`).
    private static let userType: [UInt8] = Array(#""type":"user""#.utf8)
    private static let userHead: UInt64 = userType.withUnsafeBytes {
        $0.loadUnaligned(fromByteOffset: 0, as: UInt64.self)
    }
    private static let userTail: UInt32 = userType.withUnsafeBytes {
        $0.loadUnaligned(fromByteOffset: 8, as: UInt32.self)
    }

    /// `"assistant"` as two overlapping loads: bytes 0-7 and 7-10.
    private static let assistant: [UInt8] = Array(#""assistant""#.utf8)
    private static let assistantHead: UInt64 = assistant.withUnsafeBytes {
        $0.loadUnaligned(fromByteOffset: 0, as: UInt64.self)
    }
    private static let assistantTail: UInt32 = assistant.withUnsafeBytes {
        $0.loadUnaligned(fromByteOffset: 7, as: UInt32.self)
    }
}
