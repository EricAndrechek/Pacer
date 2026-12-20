/// A Rust function's name as macOS writes it into a crash report
/// (`_RNvNtCslElat0oqjV8_3std7process5abort`) made readable (`std::process::abort`).
///
/// Sentry would do it, but the hash in it differs with every version, and the scrubber takes a name
/// that long for a token. Only the names are read, in their order, and none of the types: what it
/// is called is for a person, and to see that two crashes are the same.
///
/// The form: https://doc.rust-lang.org/rustc/symbol-mangling/v0.html
enum RustSymbol {
    /// After each of these comes a number that ends with `_`: a crate's hash, or a place before
    /// this one.
    private static let beforeNumber = Array("sBKLG".utf8)

    static func readable(_ symbol: String) -> String? {
        guard symbol.hasPrefix("_R") else { return nil }
        let text = Array(symbol.utf8.dropFirst(2))
        var names: [String] = []
        var at = 0
        while at < text.count {
            switch text[at] {
            case UInt8(ascii: "0")...UInt8(ascii: "9"):
                var length = 0
                while at < text.count, text[at] >= 0x30, text[at] <= 0x39, length <= text.count {
                    length = length * 10 + Int(text[at] - 0x30)
                    at += 1
                }
                // Between the length and a name that begins with a digit or one of these.
                if at < text.count, text[at] == UInt8(ascii: "_") { at += 1 }
                guard length <= text.count - at else { return nil }
                if length > 0 { names.append(String(decoding: text[at..<(at + length)], as: UTF8.self)) }
                at += length
            case let letter where beforeNumber.contains(letter):
                let end = text[at...].firstIndex(of: UInt8(ascii: "_")) ?? at
                at = end + 1
            default:
                at += 1
            }
        }
        return names.isEmpty ? nil : names.joined(separator: "::")
    }
}
