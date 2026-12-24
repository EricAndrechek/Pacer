import Foundation

/// `/v1/usage/forecast`: where today's cost will likely stand at midnight. Said only where the
/// engine's record near this hour beats carrying the pace so far on to midnight; elsewhere `why`
/// says why not, and there is nothing to show.
public struct SpendForecast: Decodable, Sendable, Equatable {
    /// As `2026-12-20`.
    public let date: String
    /// Midnight, where the forecast ends.
    public let endsAt: Date
    /// What today has cost so far, of the requests with a known price.
    public let costUSD: Double
    /// Never under `costUSD`.
    public let atMidnightUSD: Double?
    /// Four in five of the earlier forecasts near this hour ended within them. For a detail view.
    public let lowUSD: Double?
    public let highUSD: Double?
    /// Which way of saying it was chosen, as `past-same-kind-of-day`.
    public let rule: String?
    /// How far those forecasts were from where their days ended, on average, in percent.
    public let typicalMissPercent: Double?
    /// How many earlier days that record is of.
    public let days: Int?
    /// Why there is no `atMidnightUSD`, in one word of `core/docs/api.md`: `building`, `unpriced`,
    /// `early`, `firstDays`, `noBetterThanPace`, `failed`. There can be new ones.
    public let why: String?

    private enum CodingKeys: String, CodingKey {
        case date, endsAt, costUSD, atMidnightUSD, lowUSD, highUSD, rule, typicalMissPercent, days, why
    }

    public init(date: String, endsAt: Date, costUSD: Double, atMidnightUSD: Double? = nil,
                lowUSD: Double? = nil, highUSD: Double? = nil, rule: String? = nil,
                typicalMissPercent: Double? = nil, days: Int? = nil, why: String? = nil) {
        self.date = date
        self.endsAt = endsAt
        self.costUSD = costUSD
        self.atMidnightUSD = atMidnightUSD
        self.lowUSD = lowUSD
        self.highUSD = highUSD
        self.rule = rule
        self.typicalMissPercent = typicalMissPercent
        self.days = days
        self.why = why
    }
}
