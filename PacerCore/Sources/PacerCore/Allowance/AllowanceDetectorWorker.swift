import Foundation
import SwiftData

/// Where the allowance detector keeps its CUSUMs and the last day it
/// measured: a small JSON value in the app's private defaults
/// (`PacerPreferences.privateStore`, which nothing displays or watches), not
/// a `@Model`. A schema change is the owner's call, and this is a few
/// kilobytes that can be lost at no cost but relearning.
///
/// `@unchecked Sendable`: `UserDefaults` is documented thread-safe and is the
/// only stored reference.
public struct AllowanceStateStore: @unchecked Sendable {
    let defaults: UserDefaults
    let key: String

    public init(defaults: UserDefaults, key: String = "pacer.allowance.detector") {
        self.defaults = defaults
        self.key = key
    }

    public static var app: AllowanceStateStore { AllowanceStateStore(defaults: PacerPreferences.privateStore) }

    /// A fresh state when there is none, it does not parse, or it is from
    /// another version.
    public func load() -> AllowanceDetector.State {
        guard let data = defaults.data(forKey: key),
              let state = try? JSONDecoder().decode(AllowanceDetector.State.self, from: data),
              state.version == AllowanceDetector.State.currentVersion
        else { return AllowanceDetector.State() }
        return state
    }

    public func save(_ state: AllowanceDetector.State) {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        guard let data = try? encoder.encode(state) else { return }
        defaults.set(data, forKey: key)
    }
}

/// Runs the allowance detector (`AllowanceDetector`) once per local day,
/// after the spend → meter fit, and sends its banded events.
///
/// A `@ModelActor`, built and run off the main actor like
/// `SpendMeterFitWorker`. **Read-only**: it never saves the store, so no view
/// and no `@Query` hears of it. The days it has measured are kept in its own
/// state, so a relaunch the same day does nothing and a run after days away
/// catches up on up to `AllowanceDetector.maxCatchUpDays` of them.
///
/// **Reads, all bounded by time**, once per run: every account's limit
/// readings from four weeks before the first day measured (the ratio's
/// reference, through `RawLimitReader` on a file store, as the fit reads
/// them), the hourly spend over the same days, the stored fits from 14 to 28
/// days back, and 15 days of the daily rollup.
@ModelActor
public actor AllowanceDetectorWorker {

    public struct Report: Sendable {
        public let days: [String]
        public let outcomes: [AllowanceDetector.DayOutcome]
        public let events: [AnalyticsEvent]
        /// Events handed to the sink: 0 with "Usage data" off.
        public let sent: Int
        public let elapsed: TimeInterval
    }

    /// Measure the days since the last run (yesterday on a first one), save
    /// the state, log, then send. Nil when there is nothing to measure.
    public func runIfDue(
        now: Date = Date(), timeZone: TimeZone = .current,
        stateStore: AllowanceStateStore = .app,
        usageAllowed: @Sendable () -> Bool = AllowanceTelemetry.usageAllowed,
        emit: @Sendable (AnalyticsEvent) -> Void = { Analytics.capture($0) }
    ) throws -> Report? {
        let started = Date()
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = timeZone
        var state = stateStore.load()
        let days = Self.dueDays(today: calendar.startOfDay(for: now), lastDay: state.lastDay, calendar: calendar)
        guard let first = days.first else { return nil }
        let contexts = days.map { AllowanceDetector.DayContext(dayStart: $0, calendar: calendar) }
        let firstContext = contexts[0], lastContext = contexts[contexts.count - 1]

        // Everything any measured day reads: from its ratio reference's
        // start to the end of the last day.
        let rangeStart = calendar.date(byAdding: .day,
                                       value: 1 - AllowanceDetector.referenceLagDays - SpendMeterFitter.spanDays,
                                       to: first) ?? first
        let range = DateInterval(start: rangeStart, end: lastContext.interval.end)
        let since = range.start.addingTimeInterval(-AllowanceDetector.earlyResetMaxGap)
        let until = range.end.addingTimeInterval(SpendMeterFitter.maxPairGap)

        let accounts = try modelContext.fetch(FetchDescriptor<Account>(sortBy: [SortDescriptor(\.firstSeenAt)]))
        let labels = AllowanceTelemetry.labels(accounts.map { ($0.id, $0.rateLimitTier) })
        let ids = accounts.map(\.id).filter { $0 != AccountDailyAggregate.unattributedKey }

        let spendFrom = firstContext.referenceFrom
        let spendTo = lastContext.day
        var spend: [String: [HourlySpend]] = [:]
        for row in try modelContext.fetch(FetchDescriptor<AccountHourlyAggregate>(
            predicate: #Predicate { $0.date >= spendFrom && $0.date <= spendTo })) {
            spend[row.accountId, default: []].append(
                HourlySpend(date: row.date, hour: row.hour, model: row.model, costUSD: row.totalCostUSD))
        }
        let fitFrom = firstContext.oldestFitDay
        let fitTo = lastContext.newestFitDay
        var fits: [String: [String: [AllowanceDetector.Reference]]] = [:]
        // Mature fits only (#613): never an early fit, nor a young login's
        // daily fit on fewer than 24 active hours. A few hours of a new login
        // are not the settled rate a day is measured against.
        for row in try modelContext.fetch(FetchDescriptor<SpendMeterFit>(
            predicate: #Predicate { $0.fittedDay >= fitFrom && $0.fittedDay <= fitTo })) where row.isReference {
            fits[row.accountId, default: [:]][row.window, default: []].append(AllowanceDetector.Reference(
                fittedDay: row.fittedDay,
                spanStartDay: TokenSample.formatDate(row.spanStart, timeZone: timeZone),
                modelRates: row.modelRates, pooledRate: row.pooledRate,
                interceptPerHour: row.interceptPerHour))
        }
        let dailyFrom = firstContext.costBaselineFrom
        var daily: [String: [AllowanceDetector.DailyUse]] = [:]
        for row in try modelContext.fetch(FetchDescriptor<AccountDailyAggregate>(
            predicate: #Predicate { $0.date >= dailyFrom && $0.date <= spendTo })) {
            let tokens = row.inputTokens + row.outputTokens + row.cacheReadTokens
                + row.cacheCreation5mTokens + row.cacheCreation1hTokens
            daily[row.accountId, default: []].append(AllowanceDetector.DailyUse(
                date: row.date, model: row.model, costUSD: row.totalCostUSD, tokens: tokens))
        }

        let rawURL = SpendMeterFitWorker.rawStoreURL(of: modelContext)
        var outcomes: [AllowanceDetector.DayOutcome] = []
        var events: [AnalyticsEvent] = []
        // Day by day, then account by account, so a series sees its days in
        // order whatever the account order.
        var prepared: [AllowanceDetector.Prepared] = []
        for account in ids {
            let windows = SpendMeterFitWorker.readings(in: modelContext, rawStoreURL: rawURL, account: account,
                                                       since: since, until: until).map(Self.window)
            guard !windows.isEmpty || daily[account] != nil else { continue }
            prepared.append(AllowanceDetector.Prepared(
                accountId: account, windows: windows, spend: spend[account] ?? [],
                fits: fits[account] ?? [:], daily: daily[account] ?? [],
                range: range, timeZone: timeZone))
        }
        // Every day is measured, so the detector's state stays right, but only
        // the newest (yesterday) sends its day events; an earlier day of a
        // catch-up sends only alarms, at most one per account and series, so a
        // week away is not a burst past the daily caps.
        var selector = AllowanceTelemetry.CatchUpSelector()
        for ctx in contexts {
            let noon = ctx.interval.start.addingTimeInterval(12 * 3600)
            let newest = ctx.day == lastContext.day
            for p in prepared {
                let outcome = AllowanceDetector.advance(&state, AllowanceDetector.accountDay(p, ctx))
                outcomes.append(outcome)
                guard let label = labels[p.accountId] else { continue }
                events += selector.events(outcome, accountId: p.accountId, label: label, at: noon, newest: newest)
            }
        }

        // The plan rate (#624): the fits the daily job made today, one event
        // per account and window, on the newest day only. This run is the
        // day's once-only (the detector's `lastDay`), so it needs no state of
        // its own.
        let todayKey = TokenSample.formatDate(now, timeZone: timeZone)
        var names: [String: [String: String]] = [:]
        for p in prepared { names[p.accountId] = Dictionary(
            p.windows.sorted { $0.key < $1.key }.map { ($0.key, $0.name) }, uniquingKeysWith: { a, _ in a }) }
        // Daily fits only: an early fit (#613) covers part of a day and is
        // refitted every 15 minutes, so it is not a plan's rate to report.
        let todaysFits = try modelContext.fetch(FetchDescriptor<SpendMeterFit>(
            predicate: #Predicate { $0.fittedDay == todayKey })).filter { !$0.isEarly }
        events += PlanRateTelemetry.events(
            fits: todaysFits, names: names, spend: spend, labels: labels,
            tiers: Dictionary(accounts.map { ($0.id, $0.rateLimitTier) }, uniquingKeysWith: { a, _ in a }),
            day: lastContext.day, at: lastContext.interval.start.addingTimeInterval(12 * 3600),
            timeZone: timeZone)

        // Saved before anything is sent: a crash after a send must not send
        // the same day again.
        state.lastDay = lastContext.day
        stateStore.save(state)
        for o in outcomes { for line in o.lines { Log.write("Allowance", line) } }
        let sent = AllowanceTelemetry.send(events, usageAllowed: usageAllowed, emit: emit)
        let elapsed = Date().timeIntervalSince(started)
        Log.write("Allowance", String(
            format: "%@…%@: %d accounts, %d alarms, %d events %@ in %.0f ms",
            firstContext.day, lastContext.day, prepared.count, outcomes.reduce(0) { $0 + $1.alarms.count },
            events.count, sent > 0 ? "sent" : "not sent (usage data off or none)", elapsed * 1000))
        return Report(days: contexts.map(\.day), outcomes: outcomes, events: events, sent: sent, elapsed: elapsed)
    }

    /// The local days to measure: the ones after `lastDay` up to yesterday,
    /// at most `maxCatchUpDays` (the newest), or yesterday alone on a first
    /// run. Each as the start of that day.
    static func dueDays(today: Date, lastDay: String?, calendar: Calendar) -> [Date] {
        var out: [Date] = []
        for back in 1...AllowanceDetector.maxCatchUpDays {
            guard let d = calendar.date(byAdding: .day, value: -back, to: today) else { break }
            if let lastDay, TokenSample.formatDate(d, timeZone: calendar.timeZone) <= lastDay { break }
            out.append(d)
            if lastDay == nil { break }
        }
        return out.reversed()
    }

    static func window(_ w: SpendMeterFitWorker.WindowReadings) -> AllowanceDetector.Window {
        let name: String
        if RateLimitWindowKind(rawValue: w.key) != nil {
            name = w.key
        } else {
            name = WindowSpec.scoped(identity: w.key, group: w.group ?? "", label: "",
                                     modelId: w.capModelId, modelDisplayName: w.capModelName,
                                     surface: w.surface).telemetryKind ?? "scoped"
        }
        return AllowanceDetector.Window(
            key: w.key, name: name, duration: w.duration,
            counts: SpendMeterFitter.capCounts(modelId: w.capModelId, displayName: w.capModelName),
            readings: w.readings)
    }
}
