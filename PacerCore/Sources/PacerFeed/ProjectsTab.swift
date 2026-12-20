import Foundation
import PacerClient
import PacerCore
import PacerUI
import SwiftUI

/// The Projects tab: what was used in each project, and the collections they are in.
public struct ProjectsTab: Equatable, Sendable {
    public typealias Row = PacerUsageRow<ProjectExtra>

    public struct Question: Hashable, Sendable {
        /// Nil for all of them together.
        public var account: String?
        public var range: TimeRange

        public init(account: String?, range: TimeRange) {
            self.account = account
            self.range = range
        }
    }

    /// Every project that was used, the most expensive first. The id is the daemon's, and
    /// `Usage.unknown` where nobody knows the project.
    public let rows: [Row]
    /// The newest first.
    public let collections: [Collection]

    public struct Collection: Equatable, Sendable, Identifiable {
        public let id: String
        public let name: String
        public let color: Color
        public let holds: Set<String>
        /// How many of those were used.
        public let used: Int
        public let costUSD: Double
        public let tokens: Int64
        /// The models in the cost that have no price yet (`PacerPricePending`).
        public let pricePendingModels: [String]
        /// What it costs by the collections inside it, the most expensive first. Empty without any.
        public let parts: [Part]
        /// A project is in more than one of them, so that their shares are more than the whole.
        public let partsOverlap: Bool
    }

    public struct Part: Equatable, Sendable, Identifiable {
        public let id: String
        public let name: String
        /// Nil for the projects that are in it themselves.
        public let color: Color?
        public let costUSD: Double
        public let share: Double
    }

    public init(_ daemon: PacerClient, _ question: Question) async throws {
        let used = try await daemon.usage(UsageQuestion(
            from: question.range.since.map { .day(DayKey.of($0)) }, by: [.project],
            only: question.account.map { [.account: [$0]] } ?? [:]))
        let projects = try await daemon.projects()
        let collections = try await daemon.collections()
        self.init(used: used, projects: projects, collections: collections)
    }

    init(used: Usage, projects: Projects, collections: Collections) {
        let known = Dictionary(projects.projects.map { ($0.id, $0) }) { first, _ in first }
        let collections = collections.newestFirst
        rows = used.rows.map { row in
            let project = row.project.flatMap { known[$0] }
            let holding = collections.filter { $0.holds.contains(row.project ?? "") }
            let amounts = row.breakdown
            return Row(
                id: row.project ?? Usage.unknown, label: project?.name ?? Usage.unknown,
                subtitle: project?.path ?? project?.repository,
                color: pacerProjectColor(project),
                tokens: amounts.tokens, costParts: amounts.cost, cost: row.costUSD ?? 0,
                pricePendingModels: row.pendingModels,
                extra: ProjectExtra(
                    sessions: row.sessions, lastActive: row.lastAt, place: project?.place,
                    path: project?.path, collections: holding.map(\.id)))
        }
        .sorted { $0.cost != $1.cost ? $0.cost > $1.cost : $0.label < $1.label }

        let rows = rows
        func sum(of holds: Set<String>) -> (used: Int, costUSD: Double, tokens: Int64) {
            let held = rows.filter { holds.contains($0.id) }
            return (held.count, held.reduce(0) { $0 + $1.cost }, held.reduce(0) { $0 + $1.tokens.all })
        }
        self.collections = collections.map { collection in
            let holds = Set(collection.holds)
            let whole = sum(of: holds)
            var parts: [Part] = []
            var rest = holds
            for inner in collections where collection.inside.contains(inner.id) && whole.costUSD > 0 {
                let cost = sum(of: Set(inner.holds)).costUSD
                parts.append(Part(id: inner.id, name: inner.name, color: pacerCollectionColor(inner),
                                  costUSD: cost, share: cost / whole.costUSD))
                rest.subtract(inner.holds)
            }
            let direct = parts.isEmpty ? 0 : sum(of: rest).costUSD
            if direct > 0 {
                parts.append(Part(id: "", name: "Directly in \(collection.name)", color: nil,
                                  costUSD: direct, share: direct / whole.costUSD))
            }
            return Collection(
                id: collection.id, name: collection.name, color: pacerCollectionColor(collection),
                holds: holds, used: whole.used, costUSD: whole.costUSD, tokens: whole.tokens,
                pricePendingModels: Set(rows.filter { holds.contains($0.id) }.flatMap(\.pricePendingModels)).sorted(),
                parts: parts.sorted { $0.costUSD > $1.costUSD },
                partsOverlap: parts.reduce(0) { $0 + $1.share } > 1.001)
        }
    }

    /// The projects of one collection, or of all for "", whose name or place has `search` in it.
    public func rows(in collection: String, matching search: String) -> [Row] {
        var rows = rows
        if !collection.isEmpty {
            let holds = self[collection]?.holds ?? []
            rows.removeAll { !holds.contains($0.id) }
        }
        let wanted = search.trimmingCharacters(in: .whitespaces)
        guard !wanted.isEmpty else { return rows }
        return rows.filter {
            $0.label.localizedCaseInsensitiveContains(wanted)
                || $0.subtitle?.localizedCaseInsensitiveContains(wanted) == true
        }
    }

    public subscript(_ collection: String) -> Collection? { collections.first { $0.id == collection } }

    /// The most expensive first.
    public var collectionsByCost: [Collection] {
        collections.sorted { $0.costUSD != $1.costUSD ? $0.costUSD > $1.costUSD : $0.id < $1.id }
    }
}

/// What a project's row has beside the standard columns.
public struct ProjectExtra: PacerUsageExtra, Equatable, Sendable {
    /// Ids of columns.
    public static let sessions = "sessions"
    public static let lastActive = "lastActive"

    public let sessions: Int
    public let lastActive: Date?
    public let place: ProjectPlace?
    /// Its folder on this computer.
    public let path: String?
    /// The collections that hold it, the newest first.
    public let collections: [String]

    public func sortKey(forColumn id: String) -> PacerUsageSortKey? {
        switch id {
        case Self.sessions: .number(Double(sessions))
        case Self.lastActive: .date(lastActive ?? .distantPast)
        default: nil
        }
    }
}

/// What is at a project's folder.
public enum ProjectPlace: Equatable, Sendable { case git, noGit, missing }

public extension Projects.Project {
    /// Nil where nobody could look, and for what a newer daemon says.
    var place: ProjectPlace? {
        switch state {
        case "repository": .git
        case "plain": .noGit
        case "gone": .missing
        default: nil
        }
    }
}

/// The chosen colour, or else the one that it had in an older Pacer, or one made of what is the same
/// wherever the project is: its repository's address, or else its folder.
func pacerProjectColor(_ project: Projects.Project?) -> Color {
    if let project, project.hex == nil, let seed = project.colorSeed { return pacerGeneratedColor(hash: seed.hash) }
    return pacerProjectColor(seed: project?.repository ?? project?.path ?? project?.id ?? Usage.unknown,
                             hex: project?.hex)
}

extension Collections {
    /// As every list of them is, in the order of older Pacers too, whose numbers the import took over:
    /// the one that was made last has the largest.
    var newestFirst: [Collection] {
        collections.sorted { $0.order != $1.order ? $0.order > $1.order : $0.name < $1.name }
    }
}

extension Collections.Collection {
    /// The colour it has without a chosen one.
    var madeHex: String? { pacerHexString(from: pacerCollectionColor(seed: name)) }
}

/// The chosen colour, or one made of its name.
public func pacerCollectionColor(_ collection: Collections.Collection) -> Color {
    pacerCollectionColor(seed: collection.name, hex: collection.hex)
}
