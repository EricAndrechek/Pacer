import Foundation

/// `pacer doctor --json`: how each thing that Pacer reads and needs is doing.
public struct DoctorAnswer: Decodable, Sendable, Equatable {
    public let checks: [Check]
    public let accounts: [Account]

    public struct Check: Decodable, Sendable, Equatable {
        public enum State: String, Decodable, Sendable {
            case ok
            /// Good to know.
            case note
            /// Something to do.
            case todo
            /// It could not be looked at.
            case unknown
        }

        /// A word for programs, as `transcripts`.
        public let about: String
        public let state: State
        /// For a person. It can be another one with the next version.
        public let text: String
        /// What to type in a terminal, one after the other.
        public let run: [String]?
    }

    public struct Account: Decodable, Sendable, Equatable {
        public let name: String
    }
}

extension PacerProgram {
    public func doctor() async throws -> DoctorAnswer {
        try await answer(to: ["doctor", "--json"])
    }
}
