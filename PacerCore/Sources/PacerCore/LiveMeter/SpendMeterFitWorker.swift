import Foundation
import SwiftData

/// The daily spend → meter fit (#317): reads 14 days of meter readings and
/// hourly spend, fits every account × window with `SpendMeterFitter`, and
/// stores one `SpendMeterFit` row each.
///
/// A `@ModelActor`, so it runs on its own context off the main actor.
/// Create it off the main actor too: a model actor built on the main thread
/// executes there. `AppBackgroundService` builds it inside a detached task
/// once per local day.
///
/// **Reads, all bounded by the span.** One fetch of `AccountHourlyAggregate`
/// for every account (by `date`, indexed), and per account one read of each
/// limit table from 14 days back. The limit tables are read through
/// `RawLimitReader` when the store is a file: on the store this was written
/// against that is ~130,000 readings across four accounts, about 8 s of
/// SwiftData materialisation at the ~65 µs a row `RawLimitReader` measured,
/// and a fraction of that through sqlite3. In-memory stores (tests) read
/// through SwiftData with the same bounds. Nothing is fetched per row, and
/// everything is written with one save.
@ModelActor
public actor SpendMeterFitWorker {

    public struct Entry: Sendable, Equatable {
        public let accountId: String
        public let window: String
        public let outcome: SpendMeterFitter.Outcome
    }

    public struct Report: Sendable {
        /// Local `yyyy-MM-dd` the fits were made for.
        public let fittedDay: String
        public let span: DateInterval
        public let entries: [Entry]
        /// Readings across both limit tables, and spend rows, read.
        public let readingRows: Int
        public let spendRows: Int
        public let elapsed: TimeInterval

        public var fitted: [SpendMeterFitResult] {
            entries.compactMap { if case .fitted(let r) = $0.outcome { return r } else { return nil } }
        }
    }

    /// Fit today unless today's fits already exist — a relaunch the same day
    /// keeps the morning's rows. Nil when there was nothing to do.
    public func runIfDue(now: Date = Date(), timeZone: TimeZone = .current) throws -> Report? {
        let day = TokenSample.formatDate(now, timeZone: timeZone)
        var probe = FetchDescriptor<SpendMeterFit>(predicate: #Predicate { $0.fittedDay == day })
        probe.fetchLimit = 1
        guard try modelContext.fetch(probe).isEmpty else { return nil }
        return try refit(now: now, timeZone: timeZone)
    }

    /// Fit every account and window for the local day containing `now`, and
    /// upsert the results.
    ///
    /// `span` overrides the trailing 14 whole days; `persist: false` fits
    /// without writing. Both are for the real-store probe, which compares a
    /// longer span with the research harness.
    public func refit(
        now: Date = Date(), timeZone: TimeZone = .current,
        span override: DateInterval? = nil, persist: Bool = true
    ) throws -> Report {
        let started = Date()
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = timeZone
        let day = TokenSample.formatDate(now, timeZone: timeZone)
        let span = override ?? SpendMeterFitter.span(endingAtStartOf: now, calendar: calendar)
        // One pair-gap either side: a pair that crosses the span's edge
        // still credits the hour inside it.
        let since = span.start.addingTimeInterval(-SpendMeterFitter.maxPairGap)
        let until = span.end.addingTimeInterval(SpendMeterFitter.maxPairGap)

        let accounts = try modelContext.fetch(FetchDescriptor<Account>())
            .map(\.id)
            .filter { $0 != AccountDailyAggregate.unattributedKey }
            .sorted()

        // Spend: one bounded fetch for every account. The end day is
        // included and trimmed by the fitter, which only keeps observed
        // hours inside the span — so an override span need not fall on
        // midnight.
        let startKey = TokenSample.formatDate(span.start, timeZone: timeZone)
        let endKey = TokenSample.formatDate(span.end, timeZone: timeZone)
        let spendRows = try modelContext.fetch(FetchDescriptor<AccountHourlyAggregate>(
            predicate: #Predicate { $0.date >= startKey && $0.date <= endKey }))
        var spendByAccount: [String: [HourlySpend]] = [:]
        for row in spendRows {
            spendByAccount[row.accountId, default: []].append(
                HourlySpend(date: row.date, hour: row.hour, model: row.model, costUSD: row.totalCostUSD))
        }

        var entries: [Entry] = []
        var readingCount = 0
        for account in accounts {
            let spend = spendByAccount[account] ?? []
            let windows = readings(account: account, since: since, until: until)
            readingCount += windows.reduce(0) { $0 + $1.readings.count }
            for w in windows {
                let outcome = SpendMeterFitter.fit(
                    accountId: account, window: w.key, duration: w.duration,
                    readings: w.readings, spend: spend, span: span, timeZone: timeZone,
                    counts: SpendMeterFitter.capCounts(modelId: w.capModelId, displayName: w.capModelName))
                entries.append(Entry(accountId: account, window: w.key, outcome: outcome))
            }
        }

        if persist {
            let existing = try modelContext.fetch(FetchDescriptor<SpendMeterFit>(
                predicate: #Predicate { $0.fittedDay == day }))
            var byKey: [String: SpendMeterFit] = [:]
            for row in existing { byKey[row.fitKey] = row }
            for entry in entries {
                guard case .fitted(let result) = entry.outcome else { continue }
                let key = SpendMeterFit.makeKey(accountId: result.accountId, window: result.window, fittedDay: day)
                if let row = byKey[key] {
                    row.apply(result, fittedAt: now)
                } else {
                    let row = SpendMeterFit(result: result, fittedDay: day, fittedAt: now)
                    modelContext.insert(row)
                    byKey[key] = row
                }
            }
            if modelContext.hasChanges { try modelContext.save() }
        }

        let report = Report(fittedDay: day, span: span, entries: entries,
                            readingRows: readingCount, spendRows: spendRows.count,
                            elapsed: Date().timeIntervalSince(started))
        if persist { Self.log(report) }
        return report
    }

    // MARK: - Early fit (#613)

    /// One window's early fit, and whether it was stored.
    public struct EarlyEntry: Sendable, Equatable {
        public let window: String
        public let outcome: SpendMeterFitter.Outcome
        /// Upserted as today's row: a strong fit, or a weak one that refuses
        /// the tier rate covering its window (#633). Any other weak fit is
        /// never stored.
        public let wrote: Bool
    }

    /// Fit `account`'s windows as soon as their data supports it, rather than
    /// at the next daily job (#613): a login added today, or a new install,
    /// otherwise has no rate of its own until late the next day.
    ///
    /// Only windows that need it; an account with fits is untouched:
    /// - a window whose newest fit is the daily job's and strong is left
    ///   alone, at the cost of one fit probe;
    /// - so is one whose readings go back further than the fit's span
    ///   (`SpendMeterFitter.spanDays`): it is not new, and the daily job
    ///   fitted it on a full span. One more indexed probe. A quiet per-model
    ///   cap on an old account stays weak without a refit every 15 minutes.
    ///
    /// The rest, its own early fits included, are fitted on the `spanDays` up
    /// to now (`SpendMeterFitter.span(endingAt:)`) by the same fitter and gate
    /// as the daily job, and a strong fit is upserted as today's row, marked
    /// `SpendMeterFitter.earlyMethod`. The live meter reads the newest fit
    /// whatever day it was made, so it takes the new rate at once, and the
    /// next daily fit supersedes it with one on whole days. Refitting the
    /// early row every 15 minutes, rather than keeping the first strong one,
    /// is what the replay favoured: on the five-hour window p95 3 points
    /// against 4 in the first day, and 2 against 3 in the second.
    ///
    /// **Under a tier rate too (#633).** A window its plan tier's rate covers
    /// (`LiveMeterTierRates`) is fitted as well, on the same pass and
    /// throttle:
    /// - a strong fit is stored like any other, and the tier rate still wins
    ///   (`LiveMeterSource.rates`) until the own fit has earned its place (24
    ///   active hours, `LiveMeterTierRates.ownFitEarned`) unless the two
    ///   disagree by more than `LiveMeterTierRates.maxSpread`. In the replay
    ///   that rate scored as well as the account's own 14-day fit, and better
    ///   than a fit from a few hours (p95 1 point against 3 on the five-hour
    ///   window), so a young fit that agrees with it does not displace it;
    /// - a weak fit that saw enough rise (`LiveMeterTierRates.ownFitRefuses`)
    ///   is stored too, under the same method. As the window's newest fit it
    ///   makes the live meter refuse the tier rate (`ownFitDefers`), exactly
    ///   as a weak daily fit does, so the window shows its reading.
    ///
    /// That weak fit is a login whose meter climbs on use this Mac cannot see
    /// (claude.ai, a phone, another Mac). Without it the borrowed rate stood
    /// until the first daily fit said so: replayed with readings scaled ×2
    /// and ×3 (`LiveMeterGateBandProbe`, five-hour window), a median 1.8 and
    /// 1.1 days; with it, 9.4 and 5.9 hours. On the readings as they were
    /// (×1) every gate verdict was the same and live coverage moved under
    /// half a point (88.2% and 88.6%). A gap of 1.3–1.5×, inside the
    /// siblings' own spread, is caught by neither.
    ///
    /// The veto lasts while it is the newest row: the next pass refits it (an
    /// early row is refitted on every pass), and a strong fit then takes its
    /// place; the next daily fit supersedes it. Any other weak fit (short of
    /// rise, or on a window no tier rate covers) is refused, never stored: it
    /// would replace a usable rate with none. A fit the fitter skips (under
    /// $5 of spend here, say) stores nothing either: there is no fit to veto
    /// with.
    ///
    /// Today's row must not be written before today's daily fit has run, or
    /// `runIfDue` would take the day as done: `SpendMeterEarlyFit` only
    /// starts this once the app has said it has.
    public func fitEarly(account: String, windows keys: [String], now: Date = Date(),
                         timeZone: TimeZone = .current) throws -> [EarlyEntry] {
        // 1. Leave alone every window whose newest fit is a strong daily one.
        var lacking: [String] = []
        for key in Set(keys).sorted() {
            var d = FetchDescriptor<SpendMeterFit>(
                predicate: #Predicate { $0.accountId == account && $0.window == key },
                sortBy: [SortDescriptor(\.fittedDay, order: .reverse)])
            d.fetchLimit = 1
            if let row = try modelContext.fetch(d).first,
               !row.isEarly, LiveMeterRates(row).isStrong { continue }
            lacking.append(key)
        }
        // 2. Only windows whose history is younger than the span, whether or
        // not a tier rate covers them (#633): that is asked below, and only
        // of a weak fit that saw enough rise.
        let source = LiveMeterSource(context: modelContext, mode: .auto)
        let young = Set(lacking.filter { source.isYoung(account: account, window: $0, now: now) })
        guard !young.isEmpty else { return [] }

        // 3. Fit those on the span up to now.
        let span = SpendMeterFitter.span(endingAt: Self.earlySpanEnd(now: now, timeZone: timeZone))
        let day = TokenSample.formatDate(now, timeZone: timeZone)
        let since = span.start.addingTimeInterval(-SpendMeterFitter.maxPairGap)
        let windows = readings(account: account, since: since,
                               until: span.end.addingTimeInterval(SpendMeterFitter.maxPairGap))
            .filter { young.contains($0.key) }
        guard !windows.isEmpty else { return [] }
        let startKey = TokenSample.formatDate(span.start, timeZone: timeZone)
        let endKey = TokenSample.formatDate(span.end, timeZone: timeZone)
        let spend = try modelContext.fetch(FetchDescriptor<AccountHourlyAggregate>(
            predicate: #Predicate { $0.accountId == account && $0.date >= startKey && $0.date <= endKey }))
            .map { HourlySpend(date: $0.date, hour: $0.hour, model: $0.model, costUSD: $0.totalCostUSD) }

        var entries: [EarlyEntry] = []
        for w in windows {
            let outcome = SpendMeterFitter.fit(
                accountId: account, window: w.key, duration: w.duration,
                readings: w.readings, spend: spend, span: span, timeZone: timeZone,
                counts: SpendMeterFitter.capCounts(modelId: w.capModelId, displayName: w.capModelName))
            guard case .fitted(let result) = outcome else {
                entries.append(EarlyEntry(window: w.key, outcome: outcome, wrote: false))
                continue
            }
            let rates = LiveMeterRates(modelRates: result.modelRates, pooledRate: result.pooledRate,
                                       r2: result.r2, totalRise: result.totalRise)
            // A weak fit is kept only as a veto: when it saw enough rise to
            // refuse a tier rate, and there is one to refuse (#633).
            let vetoes = LiveMeterTierRates.ownFitRefuses(rates)
                && source.tierRates(account: account, window: w.key, now: now) != nil
            guard rates.isStrong || vetoes else {
                entries.append(EarlyEntry(window: w.key, outcome: outcome, wrote: false))
                continue
            }
            let key = SpendMeterFit.makeKey(accountId: account, window: w.key, fittedDay: day)
            var existing = FetchDescriptor<SpendMeterFit>(predicate: #Predicate { $0.fitKey == key })
            existing.fetchLimit = 1
            let row: SpendMeterFit
            if let found = try modelContext.fetch(existing).first {
                found.apply(result, fittedAt: now)
                row = found
            } else {
                row = SpendMeterFit(result: result, fittedDay: day, fittedAt: now)
                modelContext.insert(row)
            }
            row.method = SpendMeterFitter.earlyMethod
            entries.append(EarlyEntry(window: w.key, outcome: outcome, wrote: true))
            Log.write("SpendMeterFit", String(
                format: "%@ %@: early fit from %d active hours, %.0f pts on $%.0f · pooled %.3f pts/$ R² %.2f%@",
                String(account.suffix(4)), w.key, result.activeHours, result.totalRise,
                result.totalSpendUSD, result.pooledRate, result.r2,
                vetoes ? " · weak with enough rise: the tier rate is refused" : ""))
        }
        if modelContext.hasChanges { try modelContext.save() }
        return entries
    }

    /// Where an early fit's span ends: now, the hour under way included, its
    /// rise and its spend both as far as they have got. Ending at the start
    /// of the hour scored the same in the replay (five-hour p95 3, mean 0.90
    /// against 0.82) and came 0.5–1 hour later.
    static func earlySpanEnd(now: Date, timeZone: TimeZone) -> Date {
        now
    }

    // MARK: - Reads

    struct WindowReadings {
        let key: String
        let duration: TimeInterval
        /// The model a scoped cap names, if any: only its spend can move it.
        var capModelId: String? = nil
        var capModelName: String? = nil
        /// A scoped cap's cadence word and surface, for its telemetry name
        /// (`WindowSpec.telemetryKind`).
        var group: String? = nil
        var surface: String? = nil
        var readings: [MeterReading]
    }

    func readings(account: String, since: Date, until: Date) -> [WindowReadings] {
        Self.readings(in: modelContext, rawStoreURL: rawStoreURL, account: account, since: since, until: until)
    }

    /// One account's readings for every window it reports: the two fixed
    /// blocks, then each model-scoped `limits[]` cap. The account-wide
    /// `session` / `weekly_all` scoped rows duplicate the fixed blocks and
    /// are left out, as every other reader of them does. Static so the
    /// allowance detector (#227) reads windows exactly as the fit does.
    static func readings(in modelContext: ModelContext, rawStoreURL: URL?,
                         account: String, since: Date, until: Date) -> [WindowReadings] {
        var fixed: [String: [MeterReading]] = [:]
        var scoped: [String: WindowReadings] = [:]

        if let url = rawStoreURL,
           let rows = RawLimitReader.rateRows(storeURL: url, account: account, since: since) {
            for r in rows where r.at < until {
                fixed[r.window, default: []].append(
                    MeterReading(at: r.at, percent: r.usedPercentage, resetsAt: r.resetsAt))
            }
        } else {
            let rows = (try? modelContext.fetch(FetchDescriptor<RateLimitSample>(
                predicate: #Predicate { $0.accountId == account && $0.sampledAt >= since && $0.sampledAt < until },
                sortBy: [SortDescriptor(\.sampledAt)]
            ))) ?? []
            for r in rows {
                fixed[r.window, default: []].append(
                    MeterReading(at: r.sampledAt, percent: r.usedPercentage, resetsAt: r.resetsAt))
            }
        }

        func addScoped(identity: String, group: String, modelId: String?, modelName: String?,
                       surface: String?, reading: MeterReading) {
            let isModelScoped = (modelId?.isEmpty == false) || (modelName?.isEmpty == false)
                || (surface?.isEmpty == false)
            guard isModelScoped else { return }
            if scoped[identity] == nil {
                scoped[identity] = WindowReadings(
                    key: identity, duration: WindowSpec.scopedDuration(group: group), readings: [])
            }
            // Rows arrive oldest first, so the newest naming wins.
            if modelId?.isEmpty == false { scoped[identity]!.capModelId = modelId }
            if modelName?.isEmpty == false { scoped[identity]!.capModelName = modelName }
            if !group.isEmpty { scoped[identity]!.group = group }
            if surface?.isEmpty == false { scoped[identity]!.surface = surface }
            scoped[identity]!.readings.append(reading)
        }
        if let url = rawStoreURL,
           let rows = RawLimitReader.scopedRows(storeURL: url, account: account, since: since) {
            for r in rows where r.at < until {
                addScoped(identity: r.identity, group: r.group, modelId: r.modelId,
                          modelName: r.modelDisplayName, surface: r.surface,
                          reading: MeterReading(at: r.at, percent: r.usedPercentage, resetsAt: r.resetsAt))
            }
        } else {
            let rows = (try? modelContext.fetch(FetchDescriptor<UsageLimitSample>(
                predicate: #Predicate {
                    $0.accountId == account && $0.sampledAt >= since && $0.sampledAt < until
                        && ($0.modelId != nil || $0.modelDisplayName != nil || $0.surface != nil)
                },
                sortBy: [SortDescriptor(\.sampledAt)]
            ))) ?? []
            for r in rows {
                addScoped(identity: r.identity, group: r.group, modelId: r.modelId,
                          modelName: r.modelDisplayName, surface: r.surface,
                          reading: MeterReading(at: r.sampledAt, percent: r.percent, resetsAt: r.resetsAt))
            }
        }

        // The window set is the engine's rule (#381): a fixed window the latest
        // poll no longer reports (a verified Ultra account's 5-hour) is not
        // fitted from the history that stopped at the change.
        let present = Set(EngineFeatures.presentFixedWindows(
            fixed.flatMap { window, rows in
                rows.map { EngineFeatures.RateRow(window: window, at: $0.at,
                                                  usedPercentage: $0.percent, resetsAt: $0.resetsAt) }
            }).map(\.key))
        var out: [WindowReadings] = []
        for kind in RateLimitWindowKind.allCases where present.contains(kind.rawValue) {
            guard let rows = fixed[kind.rawValue], let duration = PaceMath.windowDuration(for: kind.rawValue)
            else { continue }
            out.append(WindowReadings(key: kind.rawValue, duration: duration, readings: rows))
        }
        out += scoped.values.sorted { $0.key < $1.key }
        return out
    }

    /// The file this worker's own container is backed by, or nil for an
    /// in-memory one. Never `PacerStore.storeURL()`: a test or the probe
    /// runs against a different store than the app's — see the engine's
    /// `rawStoreURL` for the time that went wrong.
    private var rawStoreURL: URL? { Self.rawStoreURL(of: modelContext) }

    static func rawStoreURL(of modelContext: ModelContext) -> URL? {
        guard let config = modelContext.container.configurations.first,
              !config.isStoredInMemoryOnly
        else { return nil }
        return config.url
    }

    // MARK: - Log

    static func log(_ report: Report) {
        for entry in report.entries {
            let who = "\(entry.accountId.suffix(4)) \(entry.window)"
            switch entry.outcome {
            case .fitted(let r):
                Log.write("SpendMeterFit", String(
                    format: "%@: pooled %.3f pts/$ R² %.2f · per-model R² %.2f rmse %.2f models=%d hours=%d · intercept %.1f%% vs no-spend %.1f%% of %.0f pts",
                    who, r.pooledRate, r.pooledR2, r.r2, r.rmse, r.modelRates.count, r.hours,
                    100 * r.interceptShare, 100 * r.noSpendRiseShare, r.totalRise))
            case .skipped(let reason):
                Log.write("SpendMeterFit", "\(who): not fitted, \(reason)")
            }
        }
        // Daily at most (`runIfDue`), and only from a persisting run.
        Telemetry.distribution("meter_fit.ms", report.elapsed * 1000, unit: .millisecond)
        Telemetry.count("meter_fit.fitted", report.fitted.count)
        Telemetry.count("meter_fit.skipped", report.entries.count - report.fitted.count)
        Log.write("SpendMeterFit", String(
            format: "%@: %d fitted, %d skipped in %.0f ms (%d readings, %d spend rows)",
            report.fittedDay, report.fitted.count, report.entries.count - report.fitted.count,
            report.elapsed * 1000, report.readingRows, report.spendRows))
    }
}
