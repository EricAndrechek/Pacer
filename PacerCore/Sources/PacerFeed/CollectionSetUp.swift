import Foundation
import PacerClient
import PacerCore

/// A collection as its editor fills it in.
public struct CollectionDraft: Equatable, Sendable, Identifiable {
    /// The daemon's, also for a new one: whoever makes a collection makes up its id.
    public let id: String
    public let isNew: Bool
    public var name = ""
    /// Nil for the colour made of its name.
    public var hex: String?
    /// The projects picked by hand.
    public var projects: [String] = []
    /// Other collections.
    public var inside: [String] = []
    /// Folders of this computer, and patterns of them.
    public var folders: [String] = []
    /// What is not in it although one of the above says so.
    public var except: [String] = []

    /// A new one.
    public init() {
        id = UUID().uuidString.lowercased()
        isNew = true
    }

    public init(_ collection: Collections.Collection) {
        id = collection.id
        isNew = false
        name = collection.name
        hex = collection.hex
        projects = collection.projects
        inside = collection.inside
        folders = collection.folders
        except = collection.except
    }

    public func has(_ project: ProjectChoices.Choice) -> Bool { projects.contains { project.ids.contains($0) } }

    /// Puts a project in by hand, or takes it out again, by each of its names.
    public mutating func toggle(_ project: ProjectChoices.Choice) {
        let wasIn = has(project)
        projects.removeAll { project.ids.contains($0) }
        guard !wasIn else { return }
        projects.append(project.id)
        except.removeAll { project.ids.contains($0) }
    }

    /// As it is saved: nothing empty, and no `~`, which is another folder for each person.
    var settled: CollectionDraft {
        var draft = self
        draft.name = name.trimmingCharacters(in: .whitespacesAndNewlines)
        draft.folders = folders.compactMap(Self.wholePath)
        return draft
    }

    /// A folder or pattern as the daemon takes it. Nil for nothing.
    public static func wholePath(_ folder: String) -> String? {
        let folder = folder.trimmingCharacters(in: .whitespacesAndNewlines)
        return folder.isEmpty ? nil : (folder as NSString).expandingTildeInPath
    }
}

public extension PacerClient {
    /// The newest one is listed first.
    func save(_ draft: CollectionDraft) async throws {
        let draft = draft.settled
        let before = try await collections().collections
        let was = before.first { $0.id == draft.id }
        let first = (before.map(\.order).min() ?? 1) - 1
        // A colour made of the name would be another one with the next name.
        let hex = draft.hex ?? was.flatMap { $0.hex == nil && $0.name != draft.name ? $0.madeHex : nil }
        try await change(.collection(draft.id)) {
            $0["name"] = .text(draft.name)
            $0["hex"] = hex.map(JSON.text)
            $0["order"] = .number(Double(was?.order ?? first))
            $0["projects"] = .texts(draft.projects)
            $0["inside"] = .texts(draft.inside)
            $0["except"] = .texts(draft.except)
        }
        guard draft.folders != (was?.folders ?? []) else { return }
        if draft.folders.isEmpty {
            try await remove(.collectionFolders(draft.id))
        } else {
            try await change(.collectionFolders(draft.id)) { $0["folders"] = .texts(draft.folders) }
        }
    }

    /// Its projects stay as they are. Collections that had it inside have it no more.
    func removeCollection(_ id: String) async throws {
        let all = try await collections()
        for other in all.collections where other.inside.contains(id) {
            try await change(.collection(other.id)) { $0["inside"] = .texts(other.inside.filter { $0 != id }) }
        }
        if all[id]?.folders.isEmpty == false { try await remove(.collectionFolders(id)) }
        try await remove(.collection(id))
    }

    func add(_ project: String, toCollection id: String) async throws {
        guard let collection = try await collections()[id] else { return }
        try await change(.collection(id)) {
            $0["projects"] = .texts(collection.projects.filter { $0 != project } + [project])
            $0["except"] = .texts(collection.except.filter { $0 != project })
        }
    }

    /// Also where a folder or a collection inside it is why the project is in it.
    func take(_ project: String, outOfCollection id: String) async throws {
        guard let collection = try await collections()[id] else { return }
        try await change(.collection(id)) { $0["projects"] = .texts(collection.projects.filter { $0 != project }) }
        guard try await collections()[id]?.holds.contains(project) == true else { return }
        try await change(.collection(id)) { $0["except"] = .texts(collection.except + [project]) }
    }
}

extension Collections {
    subscript(_ id: String) -> Collection? { collections.first { $0.id == id } }
}

/// Every collection, and what can be put into one.
public struct CollectionsSetUp: Equatable, Sendable {
    /// As they are listed.
    public let collections: [Collections.Collection]
    /// By name.
    public let projects: [ProjectChoices.Choice]

    public init(_ daemon: PacerClient) async throws {
        collections = try await daemon.collections().collections
        projects = ProjectChoices(projects: try await daemon.projects(), used: []).all
    }

    public subscript(_ id: String) -> Collections.Collection? { collections.first { $0.id == id } }
}

/// The names of the projects that a folder or a pattern would put into a collection.
public struct FolderMatches: Equatable, Sendable {
    public let names: [String]

    public init(_ daemon: PacerClient, _ folder: String) async throws {
        guard let folder = CollectionDraft.wholePath(folder) else {
            names = []
            return
        }
        names = try await daemon.projects(inside: folder).projects.map(\.name)
            .sorted { $0.localizedStandardCompare($1) == .orderedAscending }
    }
}
