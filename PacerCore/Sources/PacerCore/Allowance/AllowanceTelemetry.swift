import Foundation

/// The allowance detector's PostHog events (#227, #332), under the "Usage
/// data" toggle and the daily caps like every `Analytics.capture`. Bands and
/// our own words, plus each band's raw relative change (`drift_pct`, #624);
/// accounts only as the check-in's local index. docs/telemetry-plan.md,
/// "Allowance detector".
extension AnalyticsEvent {

    public static func allowanceDay(_ label: AllowanceTelemetry.Label, day: String, window: String,
                                    drift: AllowanceDriftBand, driftPct: Double, volume: AllowanceVolumeBand,
                                    topModel: String?, mix: AllowanceDetector.Mix, at: Date) -> AnalyticsEvent {
        AnalyticsEvent(.allowanceDay, properties: label.properties(day: day).merging([
            "window": .string(AnalyticsVocabulary.token(window)),
            "drift_band": .string(drift.rawValue),
            "drift_pct": .double(driftPct),
            "volume_band": .string(volume.rawValue),
            "top_model": .string(AllowanceTelemetry.modelWord(topModel)),
            "mix": .string(mix.rawValue),
        ]) { _, new in new }, timestamp: at)
    }

    public static func allowanceRatioDay(_ label: AllowanceTelemetry.Label, day: String, pair: String,
                                         drift: AllowanceDriftBand, driftPct: Double, volume: AllowanceVolumeBand,
                                         at: Date) -> AnalyticsEvent {
        AnalyticsEvent(.allowanceRatioDay, properties: label.properties(day: day).merging([
            "pair": .string(AnalyticsVocabulary.token(pair)),
            "drift_band": .string(drift.rawValue),
            "drift_pct": .double(driftPct),
            "volume_band": .string(volume.rawValue),
        ]) { _, new in new }, timestamp: at)
    }

    /// `window` for a single meter's alarm, `pair` for a ratio's.
    public static func allowanceAlarm(_ label: AllowanceTelemetry.Label, day: String,
                                      window: String?, pair: String?,
                                      direction: AllowancePerPoint, size: AllowanceSizeBand,
                                      cause: AllowanceDetector.Cause, at: Date) -> AnalyticsEvent {
        var p = label.properties(day: day)
        p["series"] = .string(pair == nil ? "meter" : "ratio")
        if let window { p["window"] = .string(AnalyticsVocabulary.token(window)) }
        if let pair { p["pair"] = .string(AnalyticsVocabulary.token(pair)) }
        p["direction"] = .string(direction.rawValue)
        p["size_band"] = .string(size.rawValue)
        p["cause"] = .string(cause.rawValue)
        return AnalyticsEvent(.allowanceAlarm, properties: p, timestamp: at)
    }

    /// `fromPercent` is sent as its 10-point band (`TelemetryBands.percentBand`).
    public static func allowanceEarlyReset(_ label: AllowanceTelemetry.Label, day: String, window: String,
                                           fromPercent: Double, at: Date) -> AnalyticsEvent {
        AnalyticsEvent(.allowanceEarlyReset, properties: label.properties(day: day).merging([
            "window": .string(AnalyticsVocabulary.token(window)),
            "from_band": .int(TelemetryBands.percentBand(fromPercent)),
        ]) { _, new in new }, timestamp: at)
    }

    /// The change in effective $ per million tokens against the account's own
    /// 14 days before (#332). Never the rate, never a cost.
    public static func costRateDay(_ label: AllowanceTelemetry.Label, day: String,
                                   drift: AllowanceDriftBand, driftPct: Double,
                                   topModel: String?, at: Date) -> AnalyticsEvent {
        AnalyticsEvent(.costRateDay, properties: label.properties(day: day).merging([
            "drift_band": .string(drift.rawValue),
            "drift_pct": .double(driftPct),
            "top_model": .string(AllowanceTelemetry.modelWord(topModel)),
        ]) { _, new in new }, timestamp: at)
    }
}

public enum AllowanceTelemetry {

    /// How the check-in labels an account: its 1-based index by first-seen
    /// order on this Mac and its plan tier (`CheckInFields.planTier`). The
    /// id itself never leaves.
    public struct Label: Sendable, Equatable {
        public let index: Int
        public let plan: String

        public init(index: Int, plan: String) {
            self.index = index
            self.plan = plan
        }

        func properties(day: String) -> Analytics.Properties {
            ["plan": .string(AnalyticsVocabulary.token(plan)),
             "account_index": .int(index),
             "day": .string(AllowanceTelemetry.dayWord(day))]
        }
    }

    /// The labels for accounts in first-seen order, as `DailyCheckIn` makes
    /// them, so an index means the same account in both.
    public static func labels(_ accounts: [(id: String, tier: String?)]) -> [String: Label] {
        var out: [String: Label] = [:]
        for (i, a) in accounts.enumerated() {
            out[a.id] = Label(index: i + 1, plan: CheckInFields.planTier(a.tier))
        }
        return out
    }

    /// A model as telemetry may name it: the canonical id of a versioned
    /// Claude model (`claude-opus-5-5`, whatever cloud or suffix it came
    /// with), the rule unpriced-model reports use. Anything else is `other`:
    /// a gateway's alias or another backend's model can be a private
    /// deployment's name.
    public static func modelWord(_ raw: String?) -> String {
        guard let raw, !raw.isEmpty else { return "none" }
        let key = CanonicalModelID.parse(raw)
        guard key.provider != .other, UnpricedModelReport.isVersionedClaudeID(key.model),
              FormatDrift.isReportable(key.model) else { return "other" }
        return key.model
    }

    /// `yyyy-MM-dd`, else `other`. The local day an event describes: a run
    /// can catch up on days after the app was closed, and a fleet-wide
    /// change is read as every account moving on the same local day.
    static func dayWord(_ day: String) -> String {
        let parts = day.split(separator: "-", omittingEmptySubsequences: false)
        guard parts.count == 3, parts[0].count == 4, parts[1].count == 2, parts[2].count == 2,
              parts.allSatisfy({ $0.allSatisfy { $0.isASCII && $0.isNumber } }) else { return "other" }
        return day
    }

    /// The events one account's day sends. Skipped days and days without a
    /// reference send nothing; alarms and early resets always go.
    ///
    /// `dayEvents: false` is a day caught up on behind the newest: the
    /// detector has measured it (its state must be right) but only its alarms
    /// and early resets are sent. A seven-day catch-up across four accounts
    /// would otherwise send ~112 `allowance_day` events, over that name's
    /// daily cap, so the newest days were the ones dropped, and spend ~200 of
    /// the 500 shared daily events in one burst.
    public static func events(_ o: AllowanceDetector.DayOutcome, label: Label, at: Date,
                              dayEvents: Bool = true) -> [AnalyticsEvent] {
        let d = o.account
        var out: [AnalyticsEvent] = []
        for m in d.meters where dayEvents && m.skip == nil {
            guard let fraction = m.drift, let drift = AllowanceDriftBand(fraction: fraction) else { continue }
            out.append(.allowanceDay(label, day: d.day, window: m.name, drift: drift, driftPct: fraction * 100,
                                     volume: AllowanceVolumeBand(points: m.rise),
                                     topModel: m.topModel, mix: m.mix, at: at))
        }
        for r in d.ratios where dayEvents && r.skip == nil {
            guard let fraction = r.drift, let drift = AllowanceDriftBand(fraction: fraction) else { continue }
            out.append(.allowanceRatioDay(label, day: d.day, pair: r.name, drift: drift, driftPct: fraction * 100,
                                          volume: AllowanceVolumeBand(points: r.volume), at: at))
        }
        for a in o.alarms {
            guard let size = AllowanceSizeBand(fraction: a.size) else { continue }
            out.append(.allowanceAlarm(label, day: d.day, window: a.window, pair: a.pair,
                                       direction: a.perPoint, size: size, cause: a.cause, at: at))
        }
        for e in d.resets {
            out.append(.allowanceEarlyReset(label, day: d.day, window: e.name, fromPercent: e.from, at: at))
        }
        if dayEvents, let c = d.costRate, let fraction = c.drift,
           let drift = AllowanceDriftBand(fraction: fraction) {
            out.append(.costRateDay(label, day: d.day, drift: drift, driftPct: fraction * 100, topModel: c.topModel, at: at))
        }
        return out
    }

    /// What a run sends across the days it measured: the newest day's events
    /// in full, an earlier (caught-up) day's alarms and early resets only, and
    /// at most one alarm per account and series over the whole run (alarms are
    /// rare; a repeat in one catch-up is the same shift read twice).
    public struct CatchUpSelector {
        private var alarmed = Set<String>()

        public init() {}

        public mutating func events(_ o: AllowanceDetector.DayOutcome, accountId: String, label: Label,
                                    at: Date, newest: Bool) -> [AnalyticsEvent] {
            var out: [AnalyticsEvent] = []
            for e in AllowanceTelemetry.events(o, label: label, at: at, dayEvents: newest) {
                if e.name == AnalyticsEventName.allowanceAlarm.rawValue {
                    let series = [e.properties["window"], e.properties["pair"]].compactMap { $0 }
                        .map { "\($0)" }.joined(separator: "|")
                    guard alarmed.insert("\(accountId)|\(series)").inserted else { continue }
                }
                out.append(e)
            }
            return out
        }
    }

    /// Sends `events` only while "Usage data" is on, read once for the batch
    /// (the sink reads it again per event). Returns how many were handed on.
    @discardableResult
    public static func send(_ events: [AnalyticsEvent], usageAllowed: () -> Bool,
                            emit: (AnalyticsEvent) -> Void) -> Int {
        guard !events.isEmpty, usageAllowed() else { return 0 }
        for e in events { emit(e) }
        return events.count
    }

    /// The "Usage data" toggle as a send reads it (`TelemetryConsent.current`).
    @Sendable public static func usageAllowed() -> Bool {
        TelemetryConsent.current(store: PacerPreferences.store).usage
    }
}
