import Foundation

/// `/`: who answers.
public struct About: Decodable, Sendable, Equatable {
    public let name: String
    public let version: String
    /// Which of two of one version is the newer one. Nil for one that came in no app.
    public let build: Int?
    public let schemaVersion: Int
    /// Which store it keeps.
    public let store: String?
    /// The agents' sources of which everything is in the store. Empty while a history is read
    /// for the first time.
    public let upToDate: [String]?
    /// How many folders were not looked at yet, so that projects in them go by their paths.
    public let foldersLeft: Int?
    /// How it stands with the setting `api.port`.
    public let port: Port?
    /// Whether the system shows alerts, as the daemon last found it: `shown`, `refused`, `not_asked`
    /// or `nowhere`. Nil where they are off.
    public let notices: String?

    public struct Port: Decodable, Sendable, Equatable {
        /// Where it answers now, as `http://127.0.0.1:7223`.
        public let at: String?
        /// Why it does not though it is on, or lets nobody in.
        public let trouble: String?
        public let asksForToken: Bool
    }
}

/// Which engine it is: the one that answers, or the app's own.
public struct EngineBuild: Equatable, Sendable {
    public let version: String
    public let build: Int?

    public init(version: String, build: Int?) {
        self.version = version
        self.build = build
    }

    public init(_ about: About) { self.init(version: about.version, build: about.build) }

    /// From what the program says to `--version`: "pacer 0.1.0", and in a line of its own "build 5".
    public init?(printed: String) {
        let words = printed.split { $0.isWhitespace }
        guard words.count > 1, words[0] == "pacer" else { return nil }
        let after = words.firstIndex(of: "build").map { words.index(after: $0) }
        self.init(version: String(words[1]), build: after.flatMap { words.indices.contains($0) ? Int(words[$0]) : nil })
    }

    /// False also where nobody can tell, as with the same version of a program that has no build.
    public func isOlder(than other: EngineBuild) -> Bool {
        switch version.compare(other.version, options: .numeric) {
        case .orderedAscending: return true
        case .orderedDescending: return false
        case .orderedSame:
            guard let build, let others = other.build else { return false }
            return build < others
        }
    }
}

/// Uses that an agent told in a way the daemon does not know, so that more was used than is
/// shown.
public struct NotUnderstood: Decodable, Sendable, Equatable {
    public let agent: String
    public let lines: Int?
    public let since: Date?
    public let until: Date?
    public let clients: [String]?
    public let numbers: [String]?
    public let nothingSince: Date?
    public let deleted: Bool?
}
