import Foundation

/// `/v1/limits`: how full the limits of every account are. As dear as the snapshot of one of them.
public struct AllLimits: Decodable, Sendable, Equatable {
    public let generatedAt: Date
    public let accounts: [OfOne]

    public struct OfOne: Decodable, Sendable, Equatable {
        /// Nil for those of whom nobody knows whose they are.
        public let account: String?
        public let limits: Snapshot.Limits
        /// Why the provider's server says nothing newer. Nil when nothing is in the way.
        public let trouble: Snapshot.Trouble?
    }
}
