import Foundation
import PacerClient
import PacerCore
import PacerUI
import SwiftUI

/// What the Models tab shows beyond the columns that every table has: the id to copy, on how many
/// days it was used, and on which one last.
public struct ModelTableExtra: PacerUsageExtra, Equatable, Sendable {
    public static let days = "days"
    /// The Last active column. "lastSeen", the id it had as "Last seen", so that a stored sort
    /// carries over.
    public static let lastSeen = "lastSeen"

    /// Empty when the row is a class.
    public let model: String
    public let activeDays: Int
    /// `2026-12-18`, which as text is in the order of time.
    public let lastSeen: String

    public func sortKey(forColumn id: String) -> PacerUsageSortKey? {
        switch id {
        case Self.days:     .number(Double(activeDays))
        case Self.lastSeen: .text(lastSeen)
        default:            nil
        }
    }
}

/// What a row of the Models tab stands for. The raw values are kept in the defaults.
public enum ModelGrouping: String, CaseIterable, Identifiable, Sendable {
    case none
    /// All versions of one as one, in a colour of its own.
    case family

    public var id: String { rawValue }
    public var label: String {
        switch self {
        case .none:   "Model"
        case .family: "Class"
        }
    }

    /// What a model counts for, what that is called, and its colour. One that is in no class that
    /// Pacer knows is one of its own.
    func group(_ model: String) -> (id: String, name: String, color: Color) {
        if self == .family, let family = PacerModelIdentity(model).family {
            return (family.rawValue, family.label, PacerModelPalette.classColor(family))
        }
        let name = pacerModelDisplayName(model)
        // As it was: by the shown name, so that the same model under two ids has one colour.
        return (model, name, self == .family ? pacerGeneratedColor(name) : pacerModelColor(name))
    }
}

/// What the Models tab draws: each model's share, what was used of each day by day, and all of
/// them as a table.
public struct ModelsUsed: Equatable, Sendable {
    public struct Question: Equatable, Sendable {
        /// Nil for all of them together.
        public var account: String?
        public var range: TimeRange

        public init(account: String?, range: TimeRange) {
            self.account = account
            self.range = range
        }
    }

    /// The same use by model or by class. Both are in the value, as a click on the one or the
    /// other asks nobody for anything.
    public struct Split: Equatable, Sendable {
        /// The dearest first.
        public var rows: [PacerUsageRow<ModelTableExtra>] = []
        public var trend = Trend()
    }

    /// Tokens day by day.
    public struct Trend: Equatable, Sendable {
        public struct Mark: Equatable, Identifiable, Sendable {
            public var day: String
            public var name: String
            public var tokens: Int
            public var id: String { "\(day)|\(name)" }
        }

        /// A day under the pointer.
        public struct Day: Equatable, Sendable {
            public var tokens = 0
            /// The most used first.
            public var parts: [Mark] = []
        }

        /// By day and then by name. The chart has its days in the order in which they come here.
        public var marks: [Mark] = []
        public var days: [String: Day] = [:]
        public var names: [String] = []
        /// Of `names`.
        public var colors: [Color] = []
        public var axis = pacerDateAxis([])
    }

    public var byModel: Split
    public var byClass: Split

    public func split(_ grouping: ModelGrouping) -> Split { grouping == .none ? byModel : byClass }

    public init(_ daemon: PacerClient, _ question: Question, now: Date = PacerClock.now) async throws {
        let rows = try await daemon.usage(UsageQuestion(
            from: question.range.since(now: now).map { .day(DayKey.of($0)) }, grain: .day, by: [.model],
            only: question.account.map { [.account: [$0]] } ?? [:])).rows
        byModel = Split(rows, .none)
        byClass = Split(rows, .family)
    }
}

extension ModelsUsed.Split {
    private struct Group {
        var name: String
        var color: Color
        var models: Set<String> = []
        var used = CostBreakdown.zero
        var cost = 0.0
        var days: [String: Int] = [:]
        var unpriced: Set<String> = []
    }

    /// `rows` are by day and model.
    init(_ rows: [Usage.Row], _ grouping: ModelGrouping) {
        var groups: [String: Group] = [:]
        for row in rows {
            guard let day = row.date else { continue }
            let model = row.model ?? Usage.unknown
            let (id, name, color) = grouping.group(model)
            var group = groups[id] ?? Group(name: name, color: color)
            group.models.insert(model)
            group.used += row.breakdown
            group.cost += row.costUSD ?? 0
            group.days[day, default: 0] += row.tokens
            if row.unpriced > 0 { group.unpriced.insert(model) }
            groups[id] = group
        }
        self.rows = groups.map { id, group in
            let versions = "\(group.models.count) version\(group.models.count == 1 ? "" : "s")"
            return PacerUsageRow(
                id: id, label: group.name, subtitle: grouping == .none ? id : versions, color: group.color,
                tokens: group.used.tokens, costParts: group.used.cost, cost: group.cost,
                pricePendingModels: group.unpriced.sorted(),
                extra: ModelTableExtra(model: grouping == .none ? id : "", activeDays: group.days.count,
                                       lastSeen: group.days.keys.max() ?? ""))
        }.sorted { $0.cost != $1.cost ? $0.cost > $1.cost : $0.id < $1.id }
        trend = ModelsUsed.Trend(groups.values.map { ($0.name, $0.color, $0.days) })
    }
}

extension ModelsUsed.Trend {
    init(_ groups: [(name: String, color: Color, days: [String: Int])]) {
        var tokens: [String: [String: Int]] = [:]
        var shown: [String: Color] = [:]
        for group in groups {
            shown[group.name] = group.color
            // Two ids of one model have one name, and are one part of a bar.
            for (day, used) in group.days { tokens[day, default: [:]][group.name, default: 0] += used }
        }
        for (day, parts) in tokens.sorted(by: { $0.key < $1.key }) {
            let parts = parts.map { Mark(day: day, name: $0.key, tokens: $0.value) }.sorted { $0.name < $1.name }
            marks += parts
            days[day] = Day(tokens: parts.reduce(0) { $0 + $1.tokens },
                            parts: parts.sorted { $0.tokens > $1.tokens })
        }
        names = shown.keys.sorted()
        colors = names.compactMap { shown[$0] }
        axis = pacerDateAxis(Array(tokens.keys))
    }
}
