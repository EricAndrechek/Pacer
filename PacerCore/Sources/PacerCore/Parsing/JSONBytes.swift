import Darwin

/// A forward reader over one JSON document's bytes, for the transcript
/// metadata (#275): it walks a line, decodes the handful of short values it is
/// asked for, counts the characters of the long ones, and skips the rest
/// without building anything.
///
/// Why not `JSONDecoder`: the metadata lives on user records, and four fifths
/// of those bytes are tool results, each written twice on its line
/// (`message.content` and `toolUseResult`). Decoding them would build every
/// string of every result to count one and throw both away, which is the cost
/// #548's filter exists to avoid. Here a string is skipped eight bytes at a
/// time while none is a quote or a backslash, and counted in the same pass
/// when its length is wanted.
///
/// Deliberately not a validator. It reads well-formed JSON exactly, and on
/// anything else it either stops (`failed`) or reads what it can; a line that
/// stops makes no rows (correctness rule 6). Containers it skips are matched
/// by depth only, and a stray comma is passed over. That leniency only ever
/// shows on lines `JSONDecoder` and DuckDB would both reject.
struct JSONBytes {

    /// A string value's raw bytes, between its quotes.
    struct Token {
        let start: Int
        let end: Int
        /// It holds a backslash escape, so its bytes are not its text.
        let escaped: Bool
        /// Its length in Unicode scalars, when it was read counting
        /// (`string(counting:)`): what `String.unicodeScalars.count`, Python's
        /// `len` and DuckDB's `length()` all give.
        let scalars: Int64

        var byteCount: Int { end - start }
    }

    let base: UnsafeRawPointer
    let end: Int
    private(set) var i: Int
    /// Set once the reader meets something it can't read past. Every read
    /// after that returns nothing.
    private(set) var failed = false

    init?(_ buffer: UnsafeRawBufferPointer) {
        guard let base = buffer.baseAddress, buffer.count > 0 else { return nil }
        self.base = base
        self.end = buffer.count
        self.i = 0
    }

    private init(base: UnsafeRawPointer, start: Int, end: Int) {
        self.base = base
        self.end = end
        self.i = start
    }

    /// A reader over `start..<end` of the same buffer: a value the caller
    /// skipped once and now wants to read.
    func sub(_ start: Int, _ end: Int) -> JSONBytes { JSONBytes(base: base, start: start, end: end) }

    @inline(__always) private func at(_ k: Int) -> UInt8 { base.load(fromByteOffset: k, as: UInt8.self) }

    private mutating func fail() { failed = true; i = end }

    /// The first byte of the next value, after whitespace; nil at the end.
    mutating func peek() -> UInt8? {
        while i < end {
            switch at(i) {
            case 0x20, 0x0A, 0x0D, 0x09: i += 1
            default: return at(i)
            }
        }
        return nil
    }

    // MARK: - Containers

    /// At `{`: consume it.
    mutating func enterObject() -> Bool {
        guard !failed, peek() == 0x7B else { return false }
        i += 1
        return true
    }

    /// At `[`: consume it.
    mutating func enterArray() -> Bool {
        guard !failed, peek() == 0x5B else { return false }
        i += 1
        return true
    }

    /// Inside an object: the next member's key, with the reader at its value,
    /// which the caller must then read or skip; nil at the closing `}`
    /// (consumed) or when the object can't be read.
    mutating func nextKey() -> Token? {
        guard !failed, var b = peek() else { fail(); return nil }
        if b == 0x2C {
            i += 1
            guard let next = peek() else { fail(); return nil }
            b = next
        }
        if b == 0x7D { i += 1; return nil }
        guard b == 0x22, let key = string(), peek() == 0x3A else { fail(); return nil }
        i += 1
        return key
    }

    /// Inside an array: true with the reader at the next element, which the
    /// caller must then read or skip; false at the closing `]` (consumed) or
    /// when the array can't be read.
    mutating func nextElement() -> Bool {
        guard !failed, var b = peek() else { fail(); return false }
        if b == 0x2C {
            i += 1
            guard let next = peek() else { fail(); return false }
            b = next
        }
        if b == 0x5D { i += 1; return false }
        return true
    }

    // MARK: - Values

    /// At a string: read it, counting its scalars if asked; nil (and the
    /// value skipped) for any other value.
    mutating func string(counting: Bool = false) -> Token? {
        guard !failed, let b = peek() else { return nil }
        guard b == 0x22 else { skipValue(); return nil }
        i += 1
        let start = i
        var escaped = false
        // Continuation bytes, and what escapes span beyond the one scalar
        // each makes: the length is the bytes less both.
        var continuation: Int64 = 0
        var escapeExtra: Int64 = 0
        while true {
            while i + 8 <= end {
                let w = base.loadUnaligned(fromByteOffset: i, as: UInt64.self)
                if Self.hasByte(w, 0x22) || Self.hasByte(w, 0x5C) { break }
                if counting { continuation += Self.continuationBytes(w) }
                i += 8
            }
            guard i < end else { fail(); return nil }
            let c = at(i)
            if c == 0x22 { break }
            if c == 0x5C {
                escaped = true
                guard i + 1 < end else { fail(); return nil }
                if at(i + 1) == 0x75 {   // \uXXXX; a surrogate pair's two make one scalar
                    guard i + 6 <= end, let high = hex4(i + 2) else { fail(); return nil }
                    if (0xD800...0xDBFF).contains(high), i + 12 <= end, at(i + 6) == 0x5C, at(i + 7) == 0x75,
                       let low = hex4(i + 8), (0xDC00...0xDFFF).contains(low) {
                        escapeExtra += 11
                        i += 12
                    } else {
                        escapeExtra += 5
                        i += 6
                    }
                } else {
                    escapeExtra += 1
                    i += 2
                }
                continue
            }
            if counting, c & 0xC0 == 0x80 { continuation += 1 }
            i += 1
        }
        let token = Token(start: start, end: i, escaped: escaped,
                          scalars: counting ? Int64(i - start) - continuation - escapeExtra : 0)
        i += 1
        return token
    }

    /// At a string: its text; nil (and the value skipped) for anything else.
    mutating func text() -> String? {
        guard let token = string() else { return nil }
        return decode(token)
    }

    /// At `true` or `false`: its value; nil (and the value skipped) otherwise.
    mutating func bool() -> Bool? {
        guard !failed, let b = peek() else { return nil }
        if b == 0x74, matches("true") { i += 4; return true }
        if b == 0x66, matches("false") { i += 5; return false }
        skipValue()
        return nil
    }

    /// At a whole number that fits in 64 bits (no fraction, no exponent):
    /// its value; nil (and the value skipped) otherwise.
    mutating func integer() -> Int64? {
        guard !failed, let b = peek() else { return nil }
        guard b == 0x2D || (0x30...0x39).contains(b) else { skipValue(); return nil }
        let start = i
        skipValue()
        var k = start
        let negative = at(k) == 0x2D
        if negative { k += 1 }
        guard k < i else { return nil }
        var value: Int64 = 0
        while k < i {
            let digit = Int64(at(k)) - 0x30
            guard (0...9).contains(digit) else { return nil }
            let (times, o1) = value.multipliedReportingOverflow(by: 10)
            let (sum, o2) = times.addingReportingOverflow(digit)
            guard !o1, !o2 else { return nil }
            value = sum
            k += 1
        }
        return negative ? -value : value
    }

    /// Skip the next value, whatever it is.
    mutating func skipValue() {
        guard !failed, let b = peek() else { fail(); return }
        switch b {
        case 0x22:
            _ = string()
        case 0x7B, 0x5B:
            var depth = 0
            while i < end {
                switch at(i) {
                case 0x22:
                    guard string() != nil else { return }
                    continue
                case 0x7B, 0x5B:
                    depth += 1
                case 0x7D, 0x5D:
                    depth -= 1
                    if depth == 0 { i += 1; return }
                default:
                    break
                }
                i += 1
            }
            fail()
        default:
            // A number or a literal: to the next delimiter.
            let start = i
            while i < end {
                switch at(i) {
                case 0x2C, 0x7D, 0x5D, 0x20, 0x0A, 0x0D, 0x09: break
                default: i += 1; continue
                }
                break
            }
            if i == start { fail() }
        }
    }

    /// Characters (Unicode scalars) of every string value in the next value,
    /// at any depth; object keys are not counted. Nil when the value can't
    /// be read.
    mutating func stringValueScalars(depth: Int = 0) -> Int64? {
        guard !failed, depth < 512, let b = peek() else { return nil }
        switch b {
        case 0x22:
            return string(counting: true)?.scalars
        case 0x7B:
            i += 1
            var total: Int64 = 0
            while nextKey() != nil {
                guard let n = stringValueScalars(depth: depth + 1) else { return nil }
                total += n
            }
            return failed ? nil : total
        case 0x5B:
            i += 1
            var total: Int64 = 0
            while nextElement() {
                guard let n = stringValueScalars(depth: depth + 1) else { return nil }
                total += n
            }
            return failed ? nil : total
        default:
            skipValue()
            return failed ? nil : 0
        }
    }

    // MARK: - Tokens

    /// Whether the token's text is `literal`.
    func equals(_ token: Token, _ literal: StaticString) -> Bool {
        let n = literal.utf8CodeUnitCount
        if !token.escaped {
            return token.byteCount == n && memcmp(base + token.start, literal.utf8Start, n) == 0
        }
        return decode(token) == literal.description
    }

    /// The token's text, escapes decoded. A `\u` escape that is half of a
    /// surrogate pair, alone, becomes U+FFFD.
    func decode(_ token: Token) -> String {
        let raw = UnsafeRawBufferPointer(start: base + token.start, count: token.byteCount)
        guard token.escaped else { return String(decoding: raw, as: UTF8.self) }
        var out: [UInt8] = []
        out.reserveCapacity(token.byteCount)
        var k = token.start
        while k < token.end {
            let c = at(k)
            guard c == 0x5C, k + 1 < token.end else { out.append(c); k += 1; continue }
            let e = at(k + 1)
            switch e {
            case 0x6E: out.append(0x0A); k += 2
            case 0x74: out.append(0x09); k += 2
            case 0x72: out.append(0x0D); k += 2
            case 0x62: out.append(0x08); k += 2
            case 0x66: out.append(0x0C); k += 2
            case 0x75:
                guard k + 6 <= token.end, let high = hex4(k + 2) else { out.append(c); k += 1; continue }
                var scalar: Unicode.Scalar? = Unicode.Scalar(high)
                var width = 6
                if (0xD800...0xDBFF).contains(high), k + 12 <= token.end, at(k + 6) == 0x5C,
                   at(k + 7) == 0x75, let low = hex4(k + 8), (0xDC00...0xDFFF).contains(low) {
                    scalar = Unicode.Scalar(0x10000 + ((high - 0xD800) << 10) + (low - 0xDC00))
                    width = 12
                }
                let decoded: Unicode.Scalar = scalar ?? "\u{FFFD}"
                out.append(contentsOf: String(Character(decoded)).utf8)
                k += width
            default:   // \" \\ \/ and anything else: the character itself
                out.append(e)
                k += 2
            }
        }
        return String(decoding: out, as: UTF8.self)
    }

    /// Whether the token's text starts with `prefix`. Reads the raw bytes
    /// unless an escape could stand in the way.
    func hasPrefix(_ token: Token, _ prefix: StaticString) -> Bool {
        let n = prefix.utf8CodeUnitCount
        let head = min(n, token.byteCount)
        let raw = UnsafeRawBufferPointer(start: base + token.start, count: head)
        if !raw.contains(0x5C) {
            return head == n && memcmp(base + token.start, prefix.utf8Start, n) == 0
        }
        return decode(token).utf8.starts(with: UnsafeBufferPointer(start: prefix.utf8Start, count: n))
    }

    // MARK: - Plumbing

    private func matches(_ literal: StaticString) -> Bool {
        let n = literal.utf8CodeUnitCount
        return i + n <= end && memcmp(base + i, literal.utf8Start, n) == 0
    }

    private func hex4(_ k: Int) -> UInt32? {
        var value: UInt32 = 0
        for j in k..<(k + 4) {
            let c = at(j)
            let digit: UInt32
            switch c {
            case 0x30...0x39: digit = UInt32(c - 0x30)
            case 0x41...0x46: digit = UInt32(c - 0x41 + 10)
            case 0x61...0x66: digit = UInt32(c - 0x61 + 10)
            default: return nil
            }
            value = value << 4 | digit
        }
        return value
    }

    /// Whether any byte of `w` is `byte`.
    @inline(__always)
    static func hasByte(_ w: UInt64, _ byte: UInt8) -> Bool {
        let x = w ^ (UInt64(byte) &* 0x0101_0101_0101_0101)
        return (x &- 0x0101_0101_0101_0101) & ~x & 0x8080_8080_8080_8080 != 0
    }

    /// How many bytes of `w` are UTF-8 continuation bytes (`10xxxxxx`).
    @inline(__always)
    static func continuationBytes(_ w: UInt64) -> Int64 {
        Int64((w & ~(w << 1) & 0x8080_8080_8080_8080).nonzeroBitCount)
    }
}
