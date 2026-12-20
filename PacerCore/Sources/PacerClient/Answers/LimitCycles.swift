import Foundation

/// `/v1/limits/cycles`: how full each limit was when its window ended, over all that is known.
public struct LimitCycles: Decodable, Sendable, Equatable {
    public let cycles: [OfOne]

    public struct OfOne: Decodable, Sendable, Equatable {
        /// Nil for those of whom nobody knows whose they are.
        public let account: String?
        /// The `identity` of a window, as in `/v1/limits`.
        public let window: String
        /// How many ended.
        public let finished: Int
        /// In how many of them 90% were used, or more.
        public let over90: Int
        /// In how many of them all was used.
        public let full: Int
    }
}
