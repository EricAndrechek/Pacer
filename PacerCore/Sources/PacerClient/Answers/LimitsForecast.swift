import Foundation

/// `/v1/limits/forecast`: where each limit will likely stand when it resets, worked out by the
/// daemon from how this person's earlier windows went on (`core/docs/api.md`).
public struct LimitsForecast: Decodable, Sendable, Equatable {
    public let forecasts: [Forecast]

    public init(forecasts: [Forecast]) {
        self.forecasts = forecasts
    }

    public struct Forecast: Decodable, Sendable, Equatable {
        /// Nil for an amount that is nobody's.
        public let account: String?
        /// The limit's `identity`, as in `/v1/limits`.
        public let window: String
        public let resetsAt: Date?
        /// Absent where `why` says why not.
        public let atResetPercent: Double?
        /// The calibrated range: four in five of the earlier ones held. Absent until there are
        /// enough of them.
        public let lowPercent: Double?
        public let highPercent: Double?
        /// Which way of saying it was chosen by its record. There can be new ones.
        public let rule: String?
        /// That the limit may be reached before the reset, said only where such a claim was right
        /// often enough before.
        public let mayHit: Bool?
        /// When it may be reached, only of a limit shorter than a day.
        public let mayHitInSeconds: Double?
        /// Instead of `atResetPercent`: `building`, `early`, `firstWindow`, … There can be new ones.
        public let why: String?

        public init(
            account: String?, window: String, resetsAt: Date?, atResetPercent: Double?,
            lowPercent: Double? = nil, highPercent: Double? = nil, rule: String? = nil,
            mayHit: Bool? = nil, mayHitInSeconds: Double? = nil, why: String? = nil
        ) {
            self.account = account
            self.window = window
            self.resetsAt = resetsAt
            self.atResetPercent = atResetPercent
            self.lowPercent = lowPercent
            self.highPercent = highPercent
            self.rule = rule
            self.mayHit = mayHit
            self.mayHitInSeconds = mayHitInSeconds
            self.why = why
        }
    }
}
