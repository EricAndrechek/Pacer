import Foundation

/// `/v1/usage/compared`: today and yesterday beside one's own days before them. Each is left out
/// where there are too few days to say it.
public struct UsageCompared: Decodable, Sendable, Equatable {
    public let today: Today?
    public let yesterday: Yesterday?

    public struct Today: Decodable, Sendable, Equatable {
        /// As `2026-12-20`.
        public let date: String
        public let costUSD: Double
        /// What was spent by this hour on the same days of the week, in the middle of them.
        public let usualByNowUSD: Double
        /// The first by the second.
        public let ratio: Double
        /// How many days that usual one is of.
        public let days: Int
        /// The share of those days that had cost less by this hour, from 0 to 1. Nil of an engine
        /// older than it.
        public let percentile: Double?

        private enum CodingKeys: String, CodingKey {
            case date, costUSD = "costUsd", usualByNowUSD = "usualByNowUsd", ratio, days, percentile
        }
    }

    public struct Yesterday: Decodable, Sendable, Equatable {
        public let date: String
        public let costUSD: Double
        /// 1 for the one that cost most.
        public let rank: Int
        /// Among how many days.
        public let of: Int

        private enum CodingKeys: String, CodingKey {
            case date, costUSD = "costUsd", rank, of
        }
    }
}
