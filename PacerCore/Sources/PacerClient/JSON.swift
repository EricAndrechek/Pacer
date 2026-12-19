import Foundation

/// The value of a setting. Not a type of its own for each, as one can have fields that this app
/// does not know, and they have to be there when it is sent back.
public enum JSON: Hashable, Sendable {
    case null
    case bool(Bool)
    case number(Double)
    case text(String)
    case list([JSON])
    case object([String: JSON])

    public var bool: Bool? { if case .bool(let it) = self { it } else { nil } }
    public var number: Double? { if case .number(let it) = self { it } else { nil } }
    public var text: String? { if case .text(let it) = self { it } else { nil } }
    public var list: [JSON]? { if case .list(let it) = self { it } else { nil } }
    public var object: [String: JSON]? { if case .object(let it) = self { it } else { nil } }

    /// A field of an object.
    public subscript(_ field: String) -> JSON? { object?[field] }

    public static func texts(_ texts: [String]) -> JSON { .list(texts.map(JSON.text)) }
}

extension JSON: Codable {
    public init(from decoder: any Decoder) throws {
        let it = try decoder.singleValueContainer()
        if it.decodeNil() {
            self = .null
        } else if let bool = try? it.decode(Bool.self) {
            self = .bool(bool)
        } else if let number = try? it.decode(Double.self) {
            self = .number(number)
        } else if let text = try? it.decode(String.self) {
            self = .text(text)
        } else if let list = try? it.decode([JSON].self) {
            self = .list(list)
        } else {
            self = .object(try it.decode([String: JSON].self))
        }
    }

    public func encode(to encoder: any Encoder) throws {
        var it = encoder.singleValueContainer()
        switch self {
        case .null: try it.encodeNil()
        case .bool(let bool): try it.encode(bool)
        case .number(let number): try it.encode(number)
        case .text(let text): try it.encode(text)
        case .list(let list): try it.encode(list)
        case .object(let object): try it.encode(object)
        }
    }
}

extension JSON: ExpressibleByBooleanLiteral, ExpressibleByFloatLiteral, ExpressibleByIntegerLiteral,
    ExpressibleByStringLiteral, ExpressibleByArrayLiteral, ExpressibleByDictionaryLiteral {
    public init(booleanLiteral value: Bool) { self = .bool(value) }
    public init(floatLiteral value: Double) { self = .number(value) }
    public init(integerLiteral value: Int) { self = .number(Double(value)) }
    public init(stringLiteral value: String) { self = .text(value) }
    public init(arrayLiteral elements: JSON...) { self = .list(elements) }
    public init(dictionaryLiteral elements: (String, JSON)...) {
        self = .object(Dictionary(elements, uniquingKeysWith: { $1 }))
    }
}
