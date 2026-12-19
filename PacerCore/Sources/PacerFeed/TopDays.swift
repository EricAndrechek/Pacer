import Foundation
import PacerClient
import PacerCore
import PacerUI

/// What History → Top days ranks by. The raw values are stored, so they stay as they are: `date`,
/// `tokens` and `cost` were the first three, and every other one is that of the `UsageColumn` it
/// sorts.
public enum TopDaysSort: String, CaseIterable, Identifiable, Sendable {
    case date, tokens, cost
    case input, output, cacheRead, cacheWrite, cacheWrite5m, cacheWrite1h
    case hitRate, outShare, mix
    public var id: String { rawValue }

    /// A stored sort, retired column ids included: "writeShare" (Write %) ranks by Hit %, the
    /// column that replaced it. Anything unknown ranks by cost.
    public init(stored raw: String) {
        self = TopDaysSort(rawValue: UsageColumn.migratedId(raw)) ?? .cost
    }

    /// The table column this sort is. `date` is the label column.
    public var column: UsageColumn {
        self == .date ? .name : UsageColumn(rawValue: rawValue) ?? .cost
    }

    /// The sort for a table column: the label column is the date.
    public init(column: UsageColumn) {
        self = column == .name ? .date : TopDaysSort(rawValue: column.rawValue) ?? .cost
    }

    /// What the card is called when it ranks by this.
    public func title(descending: Bool) -> String {
        switch self {
        case .cost:         "Most expensive days"
        case .tokens:       "Heaviest token days"
        case .date:         descending ? "Most recent days" : "Earliest days"
        case .input:        "Heaviest input days"
        case .output:       "Heaviest output days"
        case .cacheRead:    "Heaviest cache-read days"
        case .cacheWrite:   "Heaviest cache-write days"
        case .cacheWrite5m: "Heaviest 5m-write days"
        case .cacheWrite1h: "Heaviest 1h-write days"
        case .hitRate:      descending ? "Best-cached days" : "Least-cached days"
        case .outShare:     descending ? "Most output-heavy days" : "Least output-heavy days"
        case .mix:          descending ? "Most uncached days" : "Most cached days"
        }
    }
}

public extension PacerUsageRow where Extra == PacerUsageNoExtra {
    /// One for each day, of rows of `grain: .day` by model. Its id is the day's key, by which it
    /// sorts too.
    static func days(_ rows: [Usage.Row]) -> [Self] {
        var used: [String: CostBreakdown] = [:]
        var costs: [String: Double] = [:]
        var unpriced: [String: [String]] = [:]
        for row in rows {
            guard let day = row.date else { continue }
            used[day, default: .zero] += row.breakdown
            costs[day, default: 0] += row.costUSD ?? 0
            if row.unpriced > 0 { unpriced[day, default: []].append(row.model ?? Usage.unknown) }
        }
        return used.map { day, used in
            Self(id: day, label: DayNames.short(day), sortLabel: day, tokens: used.tokens,
                 costParts: used.cost, cost: costs[day], pricePendingModels: unpriced[day] ?? [])
        }.sorted { $0.id < $1.id }
    }
}

/// What people read for a day's key.
public enum DayNames {
    /// "Fri Dec 18", with the weekday, as one sees there who always uses much on Wednesdays.
    public static func short(_ day: String) -> String { text(day, shortFormat) }

    /// "Friday, December 18, 2026"
    public static func full(_ day: String) -> String { text(day, fullFormat) }

    private static func text(_ day: String, _ format: DateFormatter) -> String {
        key.date(from: day).map(format.string) ?? day
    }

    // Not changed after they are made, which makes them safe on any thread.
    nonisolated(unsafe) private static let key: DateFormatter = {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.calendar = Calendar(identifier: .gregorian)
        formatter.dateFormat = "yyyy-MM-dd"
        return formatter
    }()
    nonisolated(unsafe) private static let shortFormat: DateFormatter = {
        let formatter = DateFormatter()
        formatter.dateFormat = "EEE MMM d"
        return formatter
    }()
    nonisolated(unsafe) private static let fullFormat: DateFormatter = {
        let formatter = DateFormatter()
        formatter.dateStyle = .full
        return formatter
    }()
}
