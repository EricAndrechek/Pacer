import Foundation
import PacerClient

/// Which projects are one: what people said, what the daemon found out and what it suggests.
public struct ProjectJoins: Equatable, Sendable {
    /// What to show for a project, or for what was one before it became part of another.
    public struct Side: Equatable, Sendable, Identifiable {
        public let id: String
        public let name: String
        /// Its folder on this computer, or else its repository.
        public let place: String
    }

    public struct Pair: Equatable, Sendable, Identifiable {
        /// Part of `other`, where they are one.
        public let project: Side
        public let other: Side
        public var id: String { "\(project.id) \(other.id)" }

        public init(project: Side, other: Side) {
            self.project = project
            self.other = other
        }
    }

    public struct Suggestion: Equatable, Sendable, Identifiable {
        public let pair: Pair
        public let why: String
        public var id: String { pair.id }
    }

    /// People said that they are one. The last one said first, as in `apart`.
    public let joined: [Pair]
    /// The daemon found out that they are one.
    public let found: [Pair]
    /// People said that they are two.
    public let apart: [Pair]
    public let suggestions: [Suggestion]

    public init(_ daemon: PacerClient) async throws { self.init(try await daemon.projects()) }

    init(_ answer: Projects) {
        var known: [String: Side] = [:]
        for it in answer.others { known[it.id] = Side(id: it.id, name: it.name, place: it.path ?? it.repository) }
        for it in answer.projects { known[it.id] = Side(id: it.id, name: it.name, place: it.path ?? it.repository) }
        func pair(_ project: String, _ other: String) -> Pair {
            Pair(project: known[project] ?? Side(id: project, name: project, place: nil),
                 other: known[other] ?? Side(id: other, name: other, place: nil))
        }

        let said = answer.pairs.sorted { $0.saidAt > $1.saidAt }
        joined = said.filter(\.one).map { pair($0.project, $0.other) }
        apart = said.filter { !$0.one }.map { pair($0.project, $0.other) }
        let byHand = Set(said.filter(\.one).flatMap { [$0.project, $0.other] })
        found = answer.projects.flatMap { project in
            (project.also ?? []).filter { !byHand.contains($0) }.map { pair($0, project.id) }
        }
        suggestions = answer.suggestions.map { Suggestion(pair: pair($0.project, $0.other), why: $0.why) }
    }
}

public extension ProjectJoins.Side {
    init(id: String, name: String, place: String?) {
        self.init(id: id, name: name, place: place ?? name)
    }
}

/// Every project, to pick those from that are one.
public struct ProjectChoices: Equatable, Sendable {
    public struct Choice: Equatable, Sendable, Identifiable {
        public let id: String
        /// Its own, and the others that count for it.
        public let ids: Set<String>
        public let name: String
        /// Its folder on this computer, or else its repository.
        public let detail: String
        public let place: ProjectPlace?
        public let lastActive: Date?

        /// Its folder is gone, so it is probably the old name of another one.
        public var isMissing: Bool { place == .missing }
    }

    /// The one used last first.
    public let all: [Choice]

    public init(_ daemon: PacerClient) async throws {
        let used = try await daemon.usage(UsageQuestion(by: [.project])).rows
        self.init(projects: try await daemon.projects(), used: used)
    }

    init(projects: Projects, used: [Usage.Row]) {
        let last = Dictionary(used.compactMap { row in row.project.map { ($0, row.lastAt) } }) { first, _ in first }
        all = projects.projects.map {
            Choice(id: $0.id, ids: Set([$0.id] + ($0.also ?? [])), name: $0.name, detail: $0.path ?? $0.repository ?? $0.name,
                   place: $0.place, lastActive: last[$0.id] ?? nil)
        }
        .sorted { one, other in
            let (a, b) = (one.lastActive ?? .distantPast, other.lastActive ?? .distantPast)
            return a != b ? a > b : one.name.localizedStandardCompare(other.name) == .orderedAscending
        }
    }

    public subscript(_ id: String) -> Choice? { all.first { $0.id == id } }

    /// What can become part of `target`, those first whose folder is gone.
    public func sources(for target: String, matching search: String = "") -> [Choice] {
        let rest = all.filter { $0.id != target }
        let wanted = search.trimmingCharacters(in: .whitespaces)
        return (rest.filter(\.isMissing) + rest.filter { !$0.isMissing }).filter {
            wanted.isEmpty || $0.name.localizedCaseInsensitiveContains(wanted)
                || $0.detail.localizedCaseInsensitiveContains(wanted)
        }
    }
}

public extension PacerClient {
    /// From now on `project` is part of `other`, with all it ever used.
    func join(_ project: String, to other: String) async throws {
        try await say(true, project, other)
    }

    /// They are two, whatever the daemon finds out about them. It suggests them no more.
    func keepApart(_ project: String, _ other: String) async throws {
        try await say(false, project, other)
    }

    /// Nobody said anything about the two.
    func forget(_ pair: ProjectJoins.Pair) async throws {
        try await remove(.projectPair(pair.project.id, pair.other.id))
    }

    private func say(_ one: Bool, _ project: String, _ other: String) async throws {
        try await change(.projectPair(project, other)) {
            $0["one"] = .bool(one)
            $0["project"] = .text(project)
            $0["other"] = .text(other)
        }
    }
}
