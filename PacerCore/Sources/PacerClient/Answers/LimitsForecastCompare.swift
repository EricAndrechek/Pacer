import Foundation

/// `/v1/limits/forecast/compare`: every way the daemon has of saying where one limit ends at its
/// reset, each with its record at this point of a window, best first (`core/docs/api.md`).
///
/// Everything but the names is optional, and a rule this client cannot read is left out rather
/// than the whole answer: the route is new, and a field it adds or drops must not empty the sheet.
public struct LimitsForecastCompare: Decodable, Sendable, Equatable {
    public let account: String?
    /// The limit's `identity`, as in `/v1/limits`.
    public let window: String?
    public let resetsAt: Date?
    public let usedPercent: Double?
    /// How many finished windows the records are made of: of this limit, and of the same limit of
    /// other accounts.
    public let ownWindows: Int?
    public let otherWindows: Int?
    /// The rule `chosen-by-record` takes its numbers from now, as `rule` in `/v1/limits/forecast`.
    public let chosen: String?
    /// Best first by `typicalMissPercent`; those without a record last.
    public let rules: [Rule]
    /// Why none is shown, in the words of `/v1/limits/forecast`: `building`, `firstWindow`, …
    public let why: String?

    public struct Rule: Decodable, Sendable, Equatable {
        /// `past-recent-pace`, `average-pace`, … There can be new ones.
        public let rule: String
        /// Where this rule has the limit at the reset.
        public let atResetPercent: Double?
        /// The range four in five of its earlier ones held.
        public let lowPercent: Double?
        public let highPercent: Double?
        /// How far its call has typically been off at this point of a window, in points. Absent
        /// without a record.
        public let typicalMissPercent: Double?
        /// That its record is better than the average pace's.
        public let beatsPace: Bool?
        /// The one the dashboard shows. None is where the forecast is withheld.
        public let shown: Bool?

        public init(
            rule: String, atResetPercent: Double?, lowPercent: Double? = nil, highPercent: Double? = nil,
            typicalMissPercent: Double? = nil, beatsPace: Bool? = nil, shown: Bool? = nil
        ) {
            self.rule = rule
            self.atResetPercent = atResetPercent
            self.lowPercent = lowPercent
            self.highPercent = highPercent
            self.typicalMissPercent = typicalMissPercent
            self.beatsPace = beatsPace
            self.shown = shown
        }

        private enum Field: String, CodingKey {
            case rule, atResetPercent, lowPercent, highPercent, typicalMissPercent, beatsPace, shown
        }

        /// Without a name it is nothing; a field of the wrong kind is one that is not there.
        public init(from decoder: any Decoder) throws {
            let fields = try decoder.container(keyedBy: Field.self)
            rule = try fields.decode(String.self, forKey: .rule)
            atResetPercent = try? fields.decodeIfPresent(Double.self, forKey: .atResetPercent)
            lowPercent = try? fields.decodeIfPresent(Double.self, forKey: .lowPercent)
            highPercent = try? fields.decodeIfPresent(Double.self, forKey: .highPercent)
            typicalMissPercent = try? fields.decodeIfPresent(Double.self, forKey: .typicalMissPercent)
            beatsPace = try? fields.decodeIfPresent(Bool.self, forKey: .beatsPace)
            shown = try? fields.decodeIfPresent(Bool.self, forKey: .shown)
        }
    }

    public init(
        account: String?, window: String?, resetsAt: Date?, usedPercent: Double?, ownWindows: Int? = nil,
        otherWindows: Int? = nil, chosen: String? = nil, rules: [Rule], why: String? = nil
    ) {
        self.account = account
        self.window = window
        self.resetsAt = resetsAt
        self.usedPercent = usedPercent
        self.ownWindows = ownWindows
        self.otherWindows = otherWindows
        self.chosen = chosen
        self.rules = rules
        self.why = why
    }

    private enum Field: String, CodingKey {
        case account, window, resetsAt, usedPercent, ownWindows, otherWindows, chosen, rules, why
    }

    public init(from decoder: any Decoder) throws {
        let fields = try decoder.container(keyedBy: Field.self)
        account = try? fields.decodeIfPresent(String.self, forKey: .account)
        window = try? fields.decodeIfPresent(String.self, forKey: .window)
        resetsAt = try? fields.decodeIfPresent(Date.self, forKey: .resetsAt)
        usedPercent = try? fields.decodeIfPresent(Double.self, forKey: .usedPercent)
        ownWindows = try? fields.decodeIfPresent(Int.self, forKey: .ownWindows)
        otherWindows = try? fields.decodeIfPresent(Int.self, forKey: .otherWindows)
        chosen = try? fields.decodeIfPresent(String.self, forKey: .chosen)
        rules = ((try? fields.decodeIfPresent([Readable<Rule>].self, forKey: .rules)) ?? []).compactMap(\.value)
        why = try? fields.decodeIfPresent(String.self, forKey: .why)
    }
}

/// One of a list, or nil where it cannot be read, so that the others still are.
private struct Readable<Value: Decodable>: Decodable {
    let value: Value?

    init(from decoder: any Decoder) throws {
        value = try? Value(from: decoder)
    }
}
