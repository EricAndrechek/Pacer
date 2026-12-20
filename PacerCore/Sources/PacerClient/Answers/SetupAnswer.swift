import Foundation

/// `pacer setup --json`: what is set up, and what it would change. `core/docs/setup.md`, "For a
/// program that asks the person itself", has every field.
public struct SetupAnswer: Decodable, Sendable, Equatable {
    /// The version that was used here last. Nil where none ever was.
    public let claudeCode: String?
    /// The first `pacer` that a terminal or an agent finds.
    public let command: Command?
    public let limits: Switch
    public let agents: Switch
    /// Whether Claude Code tells of each request it makes. Nil from an older program.
    public let requests: Requests?
    /// Whether a statusline has Pacer's step in front of it. Nil from an older program.
    public let statuslineStep: Bool?
    public let changes: [Change]
    public let byHand: [ByHand]
    /// The folder that Pacer's own files would be written to. Nil where they are there.
    public let ownFiles: String?
    /// Only after something was to be done.
    public let done: Done?

    public struct Command: Decodable, Sendable, Equatable {
        public let path: String
        /// Whether it is the one that answers.
        public let isThis: Bool
    }

    /// One of the two plugins.
    public struct Switch: Decodable, Sendable, Equatable {
        public let on: Bool
        /// What keeps it from working, or would.
        public let trouble: String?
    }

    /// What has Claude Code tell the engine of its requests, which is telemetry.
    public struct Requests: Decodable, Sendable, Equatable {
        public let on: Bool
        /// Nil also where they are off and nothing speaks against them.
        public let why: Why?

        /// Why they are off.
        public enum Why: Sendable, Equatable {
            /// Somebody set telemetry up for something else, or turned it off. Without a `path` it is
            /// the program's own environment that has the variable.
            case other(name: String, path: String?)
            /// Nobody would listen.
            case noService
            /// This Claude Code does not say which request it was.
            case old
            /// The person said no.
            case declined
            /// In a sentence.
            case trouble(String)
        }

        private enum Key: CodingKey { case on, why, name, path, trouble }

        public init(from decoder: any Decoder) throws {
            let fields = try decoder.container(keyedBy: Key.self)
            on = try fields.decode(Bool.self, forKey: .on)
            let word = try fields.decodeIfPresent(String.self, forKey: .why)
            let trouble = try fields.decodeIfPresent(String.self, forKey: .trouble)
            why = switch word {
            case "other": .other(name: try fields.decodeIfPresent(String.self, forKey: .name) ?? "OTEL_*",
                                 path: try fields.decodeIfPresent(String.self, forKey: .path))
            case "no-service": .noService
            case "old": .old
            case "declined": .declined
            default: (trouble ?? word).map(Why.trouble)
            }
        }
    }

    /// To one settings file of Claude Code's.
    public struct Change: Decodable, Sendable, Equatable {
        public let path: String
        /// The file itself, where `path` is a link.
        public let linkTo: String?
        /// Each entry as JSON.
        public let adds: [String]
        public let removes: [String]
        /// What goes in front of the statusline's command.
        public let inFront: String?
    }

    /// A settings file that is left alone.
    public struct ByHand: Decodable, Sendable, Equatable {
        public let path: String
        public let why: String
        /// All that is to be in it.
        public let adds: String
        public let inFront: String?
    }

    public struct Done: Decodable, Sendable, Equatable {
        /// Nothing is left to do for anybody.
        public let isAll: Bool
        public let failed: [Failed]

        public struct Failed: Decodable, Sendable, Equatable {
            /// `settings`, `service` or `linger`.
            public let about: String
            /// Of a settings file.
            public let path: String?
            public let why: String
        }
    }
}

/// What is to be in Claude Code's settings. Always all of it, so that nothing is left to what was
/// said before.
public struct SetupWish: Hashable, Sendable {
    public var limits: Bool
    public var agents: Bool
    /// That Claude Code tells the engine of each request it makes. Some are in no transcript.
    public var requests: Bool

    public init(limits: Bool, agents: Bool, requests: Bool) {
        self.limits = limits
        self.agents = agents
        self.requests = requests
    }

    var words: [String] {
        ["setup", "--json", limits ? "--limits" : "--no-limits", agents ? "--agents" : "--no-agents",
         requests ? "--background-requests" : "--no-background-requests"]
    }
}

extension PacerProgram {
    /// What would be changed. Changes nothing.
    public func lookAtSetup(for wish: SetupWish) async throws -> SetupAnswer {
        try await answer(to: wish.words)
    }

    /// Does it. Only ever for somebody who has just pressed the button that says so: it writes
    /// Claude Code's settings.
    public func setUp(_ wish: SetupWish) async throws -> SetupAnswer {
        try await answer(to: wish.words + ["--yes"])
    }
}
