import Foundation

/// `plan_rate_day` (#624, part 1): each account's fitted live-meter rate, once
/// a day per window that has a fit, so a per-plan baseline can be computed
/// from many Macs later. Sent under the "Usage data" toggle through the same
/// door, caps and cleaning as the allowance events; accounts only as the
/// check-in's local `account_index`, never an id, email or org.
/// docs/telemetry-plan.md, "Plan rate".
extension AnalyticsEvent {

    public static func planRateDay(_ fit: PlanRateTelemetry.Fit, label: AllowanceTelemetry.Label,
                                   tier: String?, day: String, at: Date) -> AnalyticsEvent {
        var p = label.properties(day: day)
        p["rate_limit_tier"] = .string(PlanRateTelemetry.tierWord(tier))
        p["window"] = .string(AnalyticsVocabulary.token(fit.window))
        p["pooled_rate"] = .double(fit.pooledRate)
        p["r2"] = .double(fit.r2)
        p["hours"] = .int(fit.hours)
        p["active_hours"] = .int(fit.activeHours)
        p["total_spend_usd"] = .double(fit.totalSpendUSD)
        p["total_rise"] = .double(fit.totalRise)
        p["unfitted_spend_share"] = .double(
            fit.totalSpendUSD > 0 ? fit.unfittedSpendUSD / fit.totalSpendUSD : 0)
        p["method"] = .string(AnalyticsVocabulary.token(fit.method))
        p["model_rates"] = .object(PlanRateTelemetry.modelRates(fit).mapValues { .double($0) })
        return AnalyticsEvent(.planRateDay, properties: p, timestamp: at)
    }
}

public enum PlanRateTelemetry {

    /// At most this many models' rates leave, the highest-spend ones.
    public static let maxModels = 5

    /// One stored fit as telemetry reads it: the window already in its
    /// telemetry name (`five_hour`, `seven_day`, `weekly_<family>`), and the
    /// spend per model over the fit's span, for ranking the models.
    public struct Fit: Sendable, Equatable {
        public let window: String
        public let pooledRate: Double
        public let r2: Double
        public let hours: Int
        public let activeHours: Int
        public let totalSpendUSD: Double
        public let totalRise: Double
        public let unfittedSpendUSD: Double
        public let method: String
        public let modelRates: [String: Double]
        public let modelSpend: [String: Double]

        public init(window: String, pooledRate: Double, r2: Double, hours: Int, activeHours: Int,
                    totalSpendUSD: Double, totalRise: Double, unfittedSpendUSD: Double, method: String,
                    modelRates: [String: Double], modelSpend: [String: Double]) {
            self.window = window; self.pooledRate = pooledRate; self.r2 = r2; self.hours = hours
            self.activeHours = activeHours; self.totalSpendUSD = totalSpendUSD; self.totalRise = totalRise
            self.unfittedSpendUSD = unfittedSpendUSD; self.method = method
            self.modelRates = modelRates; self.modelSpend = modelSpend
        }

        public init(_ row: SpendMeterFit, window: String, modelSpend: [String: Double]) {
            self.init(window: window, pooledRate: row.pooledRate, r2: row.r2, hours: row.hours,
                      activeHours: row.activeHours, totalSpendUSD: row.totalSpendUSD,
                      totalRise: row.totalRise, unfittedSpendUSD: row.unfittedSpendUSD, method: row.method,
                      modelRates: row.modelRates, modelSpend: modelSpend)
        }
    }

    /// The raw rate-limit tier as telemetry may name it: `default_claude_`,
    /// one word, and optionally `_<n>x` (`default_claude_max_20x`), else
    /// `other`. The tier string is the server's, so an unknown shape is not
    /// passed on.
    public static func tierWord(_ raw: String?) -> String {
        guard let raw else { return "other" }
        let lower = raw.lowercased()
        return lower.wholeMatch(of: /default_claude_[a-z]+(_[0-9]{1,3}x)?/) != nil ? lower : "other"
    }

    /// Canonical Claude model id → rate, for the `maxModels` fitted models
    /// with the most spend (ties by name). A model that is not a versioned
    /// Claude id is `other`; two that name the same word keep the one with
    /// more spend.
    static func modelRates(_ fit: Fit) -> [String: Double] {
        let ranked = fit.modelRates.keys.sorted {
            let a = fit.modelSpend[$0] ?? 0, b = fit.modelSpend[$1] ?? 0
            return a != b ? a > b : $0 < $1
        }
        var out: [String: Double] = [:]
        for model in ranked.prefix(maxModels) {
            let word = AllowanceTelemetry.modelWord(model)
            guard word != "none", out[word] == nil, let rate = fit.modelRates[model] else { continue }
            out[word] = rate
        }
        return out
    }

    /// The events for the fits made on one day, in a stable order. `names`
    /// maps (account, window key) to the telemetry window name; a fit whose
    /// window has no name, and a second window sharing a name, are left out.
    public static func events(
        fits: [SpendMeterFit], names: [String: [String: String]], spend: [String: [HourlySpend]],
        labels: [String: AllowanceTelemetry.Label], tiers: [String: String?],
        day: String, at: Date, timeZone: TimeZone
    ) -> [AnalyticsEvent] {
        var out: [AnalyticsEvent] = []
        var seen = Set<String>()
        for row in fits.sorted(by: { ($0.accountId, $0.window) < ($1.accountId, $1.window) }) {
            guard let label = labels[row.accountId], let name = names[row.accountId]?[row.window],
                  seen.insert("\(row.accountId)|\(name)").inserted else { continue }
            let from = TokenSample.formatDate(row.spanStart, timeZone: timeZone)
            let to = TokenSample.formatDate(row.spanEnd, timeZone: timeZone)
            var perModel: [String: Double] = [:]
            for s in spend[row.accountId] ?? [] where s.date >= from && s.date < to {
                perModel[s.model, default: 0] += s.costUSD
            }
            out.append(.planRateDay(Fit(row, window: name, modelSpend: perModel), label: label,
                                    tier: tiers[row.accountId] ?? nil, day: day, at: at))
        }
        return out
    }
}
