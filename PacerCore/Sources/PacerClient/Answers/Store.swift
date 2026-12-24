import Foundation

/// `/v1/store`: how large the store is, and how far Pacer is with what it reads into it.
public struct Store: Decodable, Sendable, Equatable {
    /// Pacer's data folder, where the store is. Nil of an engine older than it.
    public let folder: String?
    /// On the disk, with what belongs to it.
    public let bytes: Int64
    /// What agents wrote themselves, which Pacer reads and never changes. Nil until all is read.
    public let transcripts: Transcripts?
    /// Everything there was to read has been read once, and since then only what is new is.
    public let isRead: Bool
    /// While there is much of it.
    public let reading: Reading?
    /// The last time that an older Pacer's history was taken in, or is. Nil where it never was.
    public let imported: Import?

    public struct Transcripts: Decodable, Sendable, Equatable {
        public let files: Int
        public let bytes: Int64
    }

    public struct Reading: Decodable, Sendable, Equatable {
        public let files: Int
        public let of: Int
    }

    public struct Import: Decodable, Sendable, Equatable {
        /// Of the Pacer that did it.
        public let version: String
        public let build: Int?
        public let beganAt: Date
        /// What it is at, for a person. Nil when it does nothing any more.
        public let doing: String?
        /// And how much of all of it is done, from 0 to 1.
        public let share: Double?
        /// Nil also where it was cut off.
        public let endedAt: Date?
        /// All of it is here, and what it comes to is what it came to.
        public let isWhole: Bool
        /// What somebody had set up came along, also where something else is missing. An engine
        /// that does not say so did it only where all is whole.
        public let hasSettings: Bool?
        /// Why it is not whole.
        public let trouble: String?
        /// What somebody had set up and is not here. Nil where that is nothing.
        public let left: [LeftOut]?
    }

    public struct LeftOut: Decodable, Sendable, Equatable {
        /// What it is and why, in one word of `core/docs/api.md`.
        public let kind: String
        /// What it was called, or the folder that it is about.
        public let name: String?

        public init(kind: String, name: String? = nil) {
            self.kind = kind
            self.name = name
        }
    }

    private enum CodingKeys: String, CodingKey { case folder, bytes, transcripts, isRead, reading, imported = "import" }
}

/// `/v1/api-token`. No answer ever has the token itself.
public struct APIToken: Decodable, Sendable, Equatable {
    public let isSet: Bool
}

extension PacerClient {
    public func store() async throws -> Store {
        try await answer("/v1/store")
    }

    /// Whether whoever asks at the port needs one.
    public func apiToken() async throws -> APIToken {
        try await answer("/v1/api-token")
    }

    /// Nil takes it away.
    @discardableResult
    public func setAPIToken(_ token: String?) async throws -> APIToken {
        guard let token else {
            return try await answer(to: HTTPRequest(method: .delete, path: "/v1/api-token"))
        }
        let body = try? JSONEncoder().encode(["token": token])
        return try await answer(to: HTTPRequest(
            method: .put, path: "/v1/api-token", body: String(decoding: body ?? Data(), as: UTF8.self)))
    }
}
