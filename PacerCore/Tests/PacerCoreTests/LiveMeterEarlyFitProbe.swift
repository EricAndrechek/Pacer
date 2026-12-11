import Foundation
import SwiftData
import Testing
@testable import PacerCore

/// A new login's first two days of live meter (#613), replayed on a COPY of a
/// real store. Opt-in:
///
///     mkdir -p /tmp/earlyfit && cp -c ~/Library/Group\ Containers/…/pacer.sqlite* /tmp/earlyfit/
///     PACER_EARLY_FIT_PROBE=/tmp/earlyfit/pacer.sqlite make test FILTER=LiveMeterEarlyFitProbe
///
/// Every account's fixed windows, from the archive and the live table, thinned
/// to one reading per 5 minutes (what one login's poll reads), each scored as
/// `LiveMeterOutcome` scores it: the live value built on the reading before,
/// at the instant the next one lands, in whole points, against that reading.
/// Only busy moments (spend since the reading before) are scored: at the rest
/// every rule shows the reading.
///
/// 1. **As if new.** For each account and window, the login's real first
///    reading, and then every day a start at the first busy hour, with
///    everything before it forgotten. Over the 48 hours after each start:
///    - the reading alone (what a new login shows today),
///    - an early fit (`SpendMeterFitter`, relaxed to one active hour, then
///      gated) every 15 minutes (`SpendMeterEarlyFit.minInterval`), on the
///      span up to that tick (`now`) or up to the start of its hour (`hour`),
///      under each `minActiveHours`, holding the first accepted fit
///      (`first`) or the latest (`latest`, a refit every tick: what ships,
///      `SpendMeterFitWorker.fitEarly` refits its own early row every 15
///      minutes until the daily fit lands),
///    - the fit of the first 24 hours (scored on hours 24–48),
///    - the tier rate (`LiveMeterTierRates`) from the other logins on the
///      same tier, their own daily fits of that day, the account left out,
///    - the account's own daily 14-day fit from its whole history: what it
///      would show if it were not new.
///    And when each rule's first value came, today's daily-only rule (24
///    observed hours, fitted at midnight) included.
/// 2. **Tier rate against the account's own fit**, every day of every
///    account with siblings: leave-one-out, by the siblings' spread, and by
///    the gate's burn bands (`PaceRules.livePadding`).
///
/// What it decided (2026-12-11, `SpendMeterFitter.minActiveHours`,
/// `LiveMeterTierRates.maxSpread`, `SpendMeterFitWorker.fitEarly` and
/// `earlySpanEnd` carry the numbers): a tier rate first, as good as the
/// account's own fit; where there is none, an early fit from four active
/// hours on the span up to now, refitted every 15 minutes until the daily
/// fit lands.
///
/// Reads only; the store is opened read-write by SwiftData, so point it at a
/// copy (the live store is refused).
@Suite("Live meter early-fit probe", .enabled(if: ProcessInfo.processInfo.environment["PACER_EARLY_FIT_PROBE"] != nil))
struct LiveMeterEarlyFitProbe {

    static let env = ProcessInfo.processInfo.environment
    static let since: Date = ISO8601DateFormatter().date(from: env["PACER_EARLY_FIT_SINCE"] ?? "2026-09-01T00:00:00Z")!
    static let thin: TimeInterval = 300
    static let horizon: TimeInterval = 48 * 3600
    static let tick = SpendMeterEarlyFit.minInterval
    static let gates = [1, 2, 3, 4, 6, 8, 12]
    static let relaxed = SpendMeterFitter.Sufficiency(
        minActiveHours: 1, minRise: SpendMeterFitter.minRise, minSpendUSD: SpendMeterFitter.minSpendUSD)
    static let windowKeys = [RateLimitWindowName.fiveHour, RateLimitWindowName.sevenDay]
    static let tz = TimeZone.current
    static let calendar: Calendar = {
        var c = Calendar(identifier: .gregorian)
        c.timeZone = tz
        return c
    }()

    final class Acct {
        let id: String
        let tier: String?
        var readings: [String: [MeterReading]] = [:]
        var times: [String: [Date]] = [:]
        var spend: [LiveSpend] = []
        var spendTimes: [Date] = []
        var hours: [(key: LocalHour, start: Date, byModel: [String: Double])] = []
        var hourStarts: [Date] = []
        var daily: [String: LiveMeterRates?] = [:]
        init(id: String, tier: String?) {
            self.id = id
            self.tier = tier
        }
        var tag: String { String(id.suffix(4)) }
    }

    struct Fit {
        let rates: LiveMeterRates
        let active: Int
        let hours: Int
        let rise: Double
        let spend: Double
    }

    /// Whole-point error samples for one rule.
    struct Errs {
        var abs: [Double] = []
        var short: [Double] = []
        var live = 0

        mutating func add(truth: Double, shown: Double, isLive: Bool) {
            abs.append(Swift.abs(truth - shown))
            short.append(truth - shown)
            if isLive { live += 1 }
        }
    }

    @Test func replaysNewLogins() async throws {
        let url = URL(fileURLWithPath: Self.env["PACER_EARLY_FIT_PROBE"]!)
        try #require(!url.standardizedFileURL.path.contains("/Group Containers/"),
                     "point PACER_EARLY_FIT_PROBE at a copy, not the live store")
        let container = try ModelContainer(for: Schema(PacerStore.allModelTypes),
                                           configurations: ModelConfiguration(url: url))
        try await Task.detached {
            let started = Date()
            let context = ModelContext(container)
            let pricing = PricingTable.Snapshot(pricingByModel: [:],
                                                ledger: try PriceLedgerStore.load(context: context))
            let mode = try LiveMeterProbe.costBasis(container: container, pricing: pricing)
            let accounts = try Self.load(container: container, url: url, mode: mode, pricing: pricing)
            print(String(format: "loaded %d accounts in %.0f s", accounts.count, Date().timeIntervalSince(started)))
            for a in accounts {
                let counts = Self.windowKeys.map { "\($0) \(a.readings[$0]?.count ?? 0)" }.joined(separator: ", ")
                print("    \(a.tag) tier \(a.tier ?? "?"): \(counts) kept readings, \(a.spend.count) turns")
            }
            for w in Self.windowKeys { Self.asIfNew(window: w, accounts: accounts) }
            for w in Self.windowKeys { Self.tierAgainstOwn(window: w, accounts: accounts) }
            // What the shipped early pass costs per account on this store, as
            // the poll would start it now (it may write a fit into the copy).
            // The live board's build, as the app runs it on every scan cycle
            // with turns, the tier reads included (#613).
            print("\n=== the live board's build (LiveMeterBoard.build), every account, on the copy")
            let newest = accounts.compactMap { a in Self.windowKeys.compactMap { a.readings[$0]?.last?.at }.max() }.max()
            let at = (newest ?? Date()).addingTimeInterval(60)
            var took: [Double] = []
            var board: [String: [String: LiveMeterValue]] = [:]
            for _ in 0..<5 {
                let t = Date()
                board = LiveMeterBoard.build(container: container, now: at)
                took.append(Date().timeIntervalSince(t) * 1000)
            }
            let bases = board.values.flatMap(\.values).map(\.basis.rawValue)
            let byBasis = Dictionary(grouping: bases, by: { $0 }).map { "\($0.key) \($0.value.count)" }.sorted()
            print(String(format: "    %.1f ms median of 5 builds (first %.1f ms) · %d live values: %@",
                         Self.quantile(took, 0.5), took[0], bases.count, byBasis.joined(separator: ", ")))
            print("\n=== the early pass per account (SpendMeterFitWorker.fitEarly), on the copy")
            let worker = SpendMeterFitWorker(modelContainer: container)
            for a in accounts {
                let t = Date()
                let entries = try await worker.fitEarly(account: a.id, windows: Self.windowKeys)
                let what = entries.map { e -> String in
                    if case .skipped(let reason) = e.outcome { return "\(e.window) skipped (\(reason))" }
                    return "\(e.window) \(e.wrote ? "stored" : "weak, refused")"
                }
                print(String(format: "    %@: %.1f ms · %@", a.tag, Date().timeIntervalSince(t) * 1000,
                             what.isEmpty ? "nothing to fit" : what.joined(separator: "; ")))
            }
            print(String(format: "\ndone in %.0f s", Date().timeIntervalSince(started)))
        }.value
    }

    // MARK: - Load

    static func load(container: ModelContainer, url: URL, mode: CostMode,
                     pricing: PricingTable.Snapshot) throws -> [Acct] {
        let context = ModelContext(container)
        let from = since.addingTimeInterval(-16 * 86_400)
        var out: [Acct] = []
        for row in try context.fetch(FetchDescriptor<Account>()) where row.id != AccountDailyAggregate.unattributedKey {
            let a = Acct(id: row.id, tier: row.rateLimitTier)
            var all: [String: [MeterReading]] = [:]
            let rows = (RawLimitReader.archivedRateRows(storeURL: url, account: a.id) ?? [])
                + (RawLimitReader.rateRows(storeURL: url, account: a.id, since: from) ?? [])
            for r in rows where r.at >= from {
                all[r.window, default: []].append(MeterReading(at: r.at, percent: r.usedPercentage, resetsAt: r.resetsAt))
            }
            for (w, rs) in all where windowKeys.contains(w) {
                let sorted = rs.sorted { ($0.at, $0.percent) < ($1.at, $1.percent) }
                var kept: [MeterReading] = []
                for r in sorted where kept.last.map({ r.at.timeIntervalSince($0.at) >= thin }) ?? true {
                    kept.append(r)
                }
                a.readings[w] = kept
                a.times[w] = kept.map(\.at)
            }
            let account = a.id
            var mapper = LocalHourMapper(timeZone: tz)
            var byHour: [LocalHour: (start: Date, byModel: [String: Double])] = [:]
            try ModelWalk.forEach(FetchDescriptor<TokenSample>(
                predicate: #Predicate { $0.accountId == account && $0.sampledAt >= from }),
                orderedBy: \.sampledAt, in: container) { s in
                let cost = CostCalculator.cost(s, mode: mode, snapshot: pricing)
                a.spend.append(LiveSpend(at: s.sampledAt, model: s.model, costUSD: cost))
                guard cost > 0, s.model != LiveMeter.syntheticModel else { return }
                let h = mapper(s.sampledAt)
                var entry = byHour[h.key] ?? (start: h.start, byModel: [:])
                entry.byModel[s.model, default: 0] += cost
                byHour[h.key] = entry
            }
            a.spendTimes = a.spend.map(\.at)
            a.hours = byHour.map { (key: $0.key, start: $0.value.start, byModel: $0.value.byModel) }
                .sorted { $0.start < $1.start }
            a.hourStarts = a.hours.map(\.start)
            out.append(a)
        }
        return out.sorted { $0.id < $1.id }
    }

    // MARK: - Fits

    /// Hourly spend for the hours from the one before `from` up to `end`;
    /// the hour `end` falls in only up to `end`, as the rollup held it then.
    static func hourlySpend(_ a: Acct, from: Date, to end: Date) -> [HourlySpend] {
        var out: [HourlySpend] = []
        let lo = lowerBound(a.hourStarts, from.addingTimeInterval(-3600))
        let hi = lowerBound(a.hourStarts, end)
        for i in lo..<hi {
            let h = a.hours[i]
            var byModel = h.byModel
            if h.start.addingTimeInterval(3600) > end {
                byModel = [:]
                for s in a.spend[lowerBound(a.spendTimes, h.start)..<upperBound(a.spendTimes, end)]
                where s.costUSD > 0 && s.model != LiveMeter.syntheticModel {
                    byModel[s.model, default: 0] += s.costUSD
                }
            }
            for (m, c) in byModel {
                out.append(HourlySpend(date: h.key.date, hour: h.key.hour, model: m, costUSD: c))
            }
        }
        return out
    }

    /// A fit on the span ending at `end`, from the readings in `[from, asOf]`.
    static func fit(_ a: Acct, window: String, from: Date, end: Date, asOf: Date,
                    day: String = "") -> Fit? {
        let all = a.readings[window] ?? []
        let times = a.times[window] ?? []
        let rs = Array(all[lowerBound(times, from)..<upperBound(times, asOf)])
        guard rs.count >= 2 else { return nil }
        guard case .fitted(let r) = SpendMeterFitter.fit(
            accountId: a.id, window: window, duration: PaceMath.windowDuration(for: window)!,
            readings: rs, spend: hourlySpend(a, from: max(from, end.addingTimeInterval(-14 * 86_400)), to: end),
            span: SpendMeterFitter.span(endingAt: end), timeZone: tz, sufficiency: relaxed)
        else { return nil }
        return Fit(rates: LiveMeterRates(modelRates: r.modelRates, pooledRate: r.pooledRate, fittedDay: day,
                                         r2: r.r2, totalRise: r.totalRise, activeHours: r.activeHours),
                   active: r.activeHours, hours: r.hours, rise: r.totalRise, spend: r.totalSpendUSD)
    }

    /// The account's own daily fit for `day`, from its whole history: the 14
    /// whole days before it.
    static func daily(_ a: Acct, window: String, day: Date) -> LiveMeterRates? {
        let key = "\(window)|\(TokenSample.formatDate(day, timeZone: tz))"
        if let hit = a.daily[key] { return hit }
        let start = calendar.startOfDay(for: day)
        let made = fit(a, window: window, from: start.addingTimeInterval(-15 * 86_400), end: start,
                       asOf: start.addingTimeInterval(300), day: TokenSample.formatDate(day, timeZone: tz))?.rates
        a.daily[key] = made
        return made
    }

    /// The tier rate for `a` on `day`: its siblings' own daily fits, `a` left
    /// out. With the siblings' spread (largest pooled over smallest).
    static func tier(_ a: Acct, window: String, day: Date, accounts: [Acct],
                     maxSpread: Double = LiveMeterTierRates.maxSpread) -> (rates: LiveMeterRates?, spread: Double?) {
        guard let t = a.tier, !t.isEmpty else { return (nil, nil) }
        let fits = accounts.filter { $0.id != a.id && $0.tier == t }
            .compactMap { daily($0, window: window, day: day) }
            .filter(\.isStrong)
        let pooled = fits.map(\.pooledRate).filter { $0 > 0 }
        let spread = pooled.count >= 2 ? pooled.max()! / pooled.min()! : nil
        return (LiveMeterTierRates.combine(fits, maxSpread: maxSpread), spread)
    }

    // MARK: - Moments

    /// The live value at `m`, built on the readings before it since `from`,
    /// in whole points; the reading before when there is none.
    static func shown(_ a: Acct, window: String, readings k: [MeterReading], times: [Date], index i: Int,
                      from: Date, rates: LiveMeterRates?) -> (Double, Bool) {
        let prev = k[i - 1], m = k[i]
        guard let rates else { return (prev.percent, false) }
        let first = max(lowerBound(times, prev.at.addingTimeInterval(-LiveMeter.carryLookback)),
                        lowerBound(times, from))
        let history = Array(k[first...(i - 1)])
        let slice = Array(a.spend[upperBound(a.spendTimes, history[0].at)..<upperBound(a.spendTimes, m.at)])
        guard let v = LiveMeter.estimate(history: history, duration: PaceMath.windowDuration(for: window)!,
                                         rates: rates, spend: slice, now: m.at)
        else { return (prev.percent, false) }
        return (v.percent, true)
    }

    /// Whether reading `i` is a moment to score: its reading before is under
    /// an hour old and not before `from`, the pair is a state the meter can
    /// be in, and there was spend between them.
    static func scorable(_ a: Acct, window: String, readings k: [MeterReading], index i: Int, from: Date) -> Bool {
        guard i >= 1 else { return false }
        let prev = k[i - 1], m = k[i]
        guard prev.at >= from, m.at.timeIntervalSince(prev.at) <= LiveMeter.maxReadingAge else { return false }
        if let r = m.resetsAt, let kr = prev.resetsAt, m.at < kr,
           !RateLimitCycle.contains(sampleReset: r, resets: kr, duration: PaceMath.windowDuration(for: window)!) {
            return false
        }
        let lo = upperBound(a.spendTimes, prev.at), hi = upperBound(a.spendTimes, m.at)
        return a.spend[lo..<hi].contains { $0.costUSD > 0 && $0.model != LiveMeter.syntheticModel }
    }

    // MARK: - 1. As if new

    static func asIfNew(window w: String, accounts: [Acct]) {
        let started = Date()
        var rows: [String: Errs] = [:]
        var buckets: [String: Errs] = [:]
        // Live values only, by the gate's burn band (`PaceRules.livePadding`),
        // each beside the account's own 14-day fit on the same moments.
        var bands: [String: Errs] = [:]
        var firstHours: [String: [Double]] = [:]
        var firstData: [String: [(active: Double, rise: Double, spend: Double)]] = [:]
        var sims = 0
        var realStarts: [String] = []

        for a in accounts {
            guard let k = a.readings[w], k.count > 2 else { continue }
            let times = k.map(\.at)
            // The real first reading, when it is in range, then a start a day.
            var starts: [(Date, Bool)] = []
            if k[0].at >= since { starts.append((k[0].at, true)) }
            var day = calendar.startOfDay(for: max(since, k[0].at.addingTimeInterval(2 * 86_400)))
            while day < k.last!.at {
                let next = calendar.date(byAdding: .day, value: 1, to: day)!
                let lo = lowerBound(a.hourStarts, day), hi = lowerBound(a.hourStarts, next)
                for i in lo..<hi where a.hours[i].byModel.values.reduce(0, +) >= 1 {
                    let h = a.hours[i].start
                    let j = lowerBound(times, h)
                    if j < k.count, k[j].at < h.addingTimeInterval(3600) {
                        starts.append((k[j].at, false))
                        break
                    }
                }
                day = next
            }

            for (t0, real) in starts {
                sims += 1
                let ticks = Int(horizon / tick)
                // Fits at every tick, on the span to the tick or to its hour.
                var fits: [String: [Fit?]] = ["now": [nil], "hour": [nil]]
                for n in 1...ticks {
                    let t = t0.addingTimeInterval(Double(n) * tick)
                    fits["now"]!.append(fit(a, window: w, from: t0, end: t, asOf: t))
                    let hourStart = calendar.dateInterval(of: .hour, for: t)!.start
                    fits["hour"]!.append(fit(a, window: w, from: t0, end: hourStart, asOf: t))
                }
                // Which tick's fit is in force under each gate: the first
                // accepted, or the latest.
                var first: [String: Int] = [:]
                var latest: [String: [Int?]] = [:]
                for (align, list) in fits {
                    for g in gates {
                        let key = "\(align) \(g)"
                        var last: Int?
                        var trail: [Int?] = []
                        for (n, f) in list.enumerated() {
                            if let f, f.rates.isStrong, f.active >= g {
                                last = n
                                if first[key] == nil {
                                    first[key] = n
                                    firstHours[key, default: []].append(Double(n) * tick / 3600)
                                    firstData[key, default: []].append((active: Double(f.active), rise: f.rise, spend: f.spend))
                                }
                            }
                            trail.append(last)
                        }
                        latest[key] = trail
                    }
                }
                // Today's rule: the daily fit at each midnight, 24 observed hours.
                var oldFirst: Date?
                var midnight = calendar.date(byAdding: .day, value: 1, to: calendar.startOfDay(for: t0))!
                while midnight < t0.addingTimeInterval(horizon), oldFirst == nil {
                    if let f = fit(a, window: w, from: t0, end: midnight, asOf: midnight.addingTimeInterval(300)),
                       f.hours >= 24, f.rates.isStrong { oldFirst = midnight }
                    midnight = calendar.date(byAdding: .day, value: 1, to: midnight)!
                }
                firstHours["today's rule", default: []].append(
                    oldFirst.map { $0.timeIntervalSince(t0) / 3600 } ?? horizon / 3600)
                let day1 = fit(a, window: w, from: t0, end: t0.addingTimeInterval(86_400),
                               asOf: t0.addingTimeInterval(86_400))
                if real {
                    let tierNow = tier(a, window: w, day: t0, accounts: accounts).rates
                    realStarts.append(String(
                        format: "%@ from %@: tier rate %@; first early fit (now, 4 active h) after %@ h; today's rule after %@ h",
                        a.tag, TokenSample.formatDate(t0, timeZone: tz),
                        tierNow.map { String(format: "%.4f pts/$ from %d siblings", $0.pooledRate, $0.siblings) } ?? "none",
                        first["now 4"].map { String(format: "%.2f", Double($0) * tick / 3600) } ?? "–",
                        oldFirst.map { String(format: "%.1f", $0.timeIntervalSince(t0) / 3600) } ?? "–"))
                }

                for i in 1..<k.count where k[i].at > t0 && k[i].at <= t0.addingTimeInterval(horizon) {
                    guard scorable(a, window: w, readings: k, index: i, from: t0) else { continue }
                    let m = k[i]
                    let phase = m.at.timeIntervalSince(t0) < 86_400 ? "0–24h" : "24–48h"
                    let n = min(ticks, Int(m.at.timeIntervalSince(t0) / tick))
                    var cache: [String: (Double, Bool)] = [:]
                    @discardableResult
                    func score(_ label: String, _ rates: LiveMeterRates?, cacheKey: String? = nil) -> (Double, Bool) {
                        let s: (Double, Bool)
                        if let cacheKey, let hit = cache[cacheKey] { s = hit } else {
                            s = shown(a, window: w, readings: k, times: times, index: i, from: t0, rates: rates)
                            if let cacheKey { cache[cacheKey] = s }
                        }
                        rows["\(phase)|\(label)", default: Errs()].add(truth: m.percent, shown: s.0, isLive: s.1)
                        return s
                    }
                    var shipped: (Double, Bool) = (0, false)
                    score("reading alone", nil, cacheKey: "none")
                    for align in ["now", "hour"] {
                        for g in gates {
                            let key = "\(align) \(g)"
                            let f1 = first[key].flatMap { $0 <= n ? fits[align]![$0] : nil }
                            score("early first \(key)", f1?.rates, cacheKey: f1 == nil ? "none" : "\(align)#\(first[key]!)")
                            let ln = latest[key]![n]
                            let s = score("early latest \(key)", ln.flatMap { fits[align]![$0] }?.rates,
                                          cacheKey: ln.map { "\(align)#\($0)" } ?? "none")
                            if align == "now", g == SpendMeterFitter.minActiveHours { shipped = s }
                        }
                    }
                    if let ln = latest["now 1"]![n], let f = fits["now"]![ln] {
                        let s = cache["now#\(ln)"]!
                        buckets[activeBucket(f.active), default: Errs()].add(truth: m.percent, shown: s.0, isLive: s.1)
                    }
                    var young: (Double, Bool) = (0, false)
                    if phase == "24–48h" {
                        young = score("first 24 h's fit", day1.flatMap { $0.rates.isStrong ? $0.rates : nil })
                    }
                    let tierShown = score("tier rate (others' daily)", tier(a, window: w, day: m.at, accounts: accounts).rates)
                    let own = score("own daily 14-day fit", daily(a, window: w, day: m.at))
                    let lo = max(lowerBound(times, m.at.addingTimeInterval(-1800)), lowerBound(times, t0))
                    let recent = lo <= i - 1 ? Array(k[lo...(i - 1)]) : []
                    let band = burnBand(RecentBurn.percentPerHour(
                        readings: recent.map { RecentBurn.Reading(at: $0.at, percent: $0.percent, resetsAt: $0.resetsAt) },
                        now: m.at, duration: PaceMath.windowDuration(for: w)!))
                    for (label, s) in [("early fit (shipped)", shipped), ("first 24 h's fit", young),
                                       ("tier rate", tierShown)] where s.1 && own.1 {
                        bands["\(label)|\(band)", default: Errs()].add(truth: m.percent, shown: s.0, isLive: true)
                        bands["\(label) · own fit|\(band)", default: Errs()].add(truth: m.percent, shown: own.0, isLive: true)
                    }
                }
            }
        }

        print(String(format: "\n=== %@ · as if new: %d starts (busy moments only, whole points; error = |live − next reading|) · %.0f s",
                     w, sims, Date().timeIntervalSince(started)))
        for r in realStarts { print("    real start: \(r)") }
        print("    hours from the start to the first value (median / p90), and the fit's data then (median active h, rise, $):")
        for key in ["today's rule"] + ["now", "hour"].flatMap({ al in gates.map { "\(al) \($0)" } }) {
            let h = firstHours[key] ?? []
            let d = firstData[key] ?? []
            var text = String(format: "      %-14@ %3d of %3d starts  %5.1f / %5.1f h", key as NSString, key == "today's rule"
                              ? h.filter { $0 < horizon / 3600 }.count : h.count, sims, quantile(h, 0.5), quantile(h, 0.9))
            if !d.isEmpty {
                text += String(format: "   at %.0f active h, %.0f pts, $%.0f",
                               quantile(d.map(\.active), 0.5), quantile(d.map(\.rise), 0.5), quantile(d.map(\.spend), 0.5))
            }
            print(text)
        }
        for phase in ["0–24h", "24–48h"] {
            print("    \(phase) after the start:")
            let labels = ["reading alone", "first 24 h's fit", "tier rate (others' daily)", "own daily 14-day fit"]
                + ["now", "hour"].flatMap { al in gates.flatMap { ["early first \(al) \($0)", "early latest \(al) \($0)"] } }
            for label in labels { line(label, rows["\(phase)|\(label)"]) }
        }
        print("    early latest (now, any strong fit), by the fit's active hours:")
        for b in ["1", "2", "3", "4–5", "6–8", "9–12", "13–24", "25+"] { line("\(b) active h", buckets[b]) }
        print("    shortfall (reading − live) by the gate's burn band, live moments only, beside the own 14-day fit on the same moments:")
        for label in ["early fit (shipped)", "first 24 h's fit", "tier rate"] {
            for band in ["under 20/h", "20–40/h", "40–60/h", "60+/h"] {
                guard let e = bands["\(label)|\(band)"], let o = bands["\(label) · own fit|\(band)"], e.short.count >= 20
                else { print("      \(label), \(band): \(bands["\(label)|\(band)"]?.short.count ?? 0) moments (too few)"); continue }
                print(String(format: "      %-20@ %-10@ n=%5d  shortfall p95 %.0f p99 %.0f max %.0f  |  own fit p95 %.0f p99 %.0f max %.0f  (padding %d)",
                             label as NSString, band as NSString, e.short.count,
                             quantile(e.short, 0.95), quantile(e.short, 0.99), e.short.max() ?? 0,
                             quantile(o.short, 0.95), quantile(o.short, 0.99), o.short.max() ?? 0,
                             band == "60+/h" ? 3 : band == "under 20/h" ? 1 : 2))
            }
        }
    }

    // MARK: - 2. Tier rate against the account's own fit

    static func tierAgainstOwn(window w: String, accounts: [Acct]) {
        let started = Date()
        var rows: [String: Errs] = [:]
        var spreads: [Double] = []
        var days = 0, tierDays = 0
        for a in accounts {
            guard let k = a.readings[w], k.count > 2, a.tier != nil else { continue }
            let times = k.map(\.at)
            let siblings = accounts.filter { $0.id != a.id && $0.tier == a.tier }
            guard siblings.count >= LiveMeterTierRates.minSiblings else { continue }
            var day = calendar.startOfDay(for: max(since, k[0].at))
            while day < k.last!.at {
                let next = calendar.date(byAdding: .day, value: 1, to: day)!
                defer { day = next }
                days += 1
                let own = daily(a, window: w, day: day)
                let open = tier(a, window: w, day: day, accounts: accounts, maxSpread: .infinity)
                if let s = open.spread { spreads.append(s) }
                guard open.rates != nil else { continue }
                tierDays += 1
                var variants: [(String, LiveMeterRates?)] = [("own daily fit", own.flatMap { $0.isStrong ? $0 : nil })]
                for x in [1.1, 1.25, 1.5] {
                    let t = (open.spread ?? .infinity) <= x ? tier(a, window: w, day: day, accounts: accounts, maxSpread: x).rates : nil
                    variants.append((String(format: "tier, spread ≤ %.2f", x), t))
                }
                variants.append(("tier, any spread", open.rates))
                if let t = tier(a, window: w, day: day, accounts: accounts).rates {
                    variants.append(("tier pooled only", LiveMeterRates(
                        modelRates: [:], pooledRate: t.pooledRate, fittedDay: t.fittedDay,
                        r2: t.r2, totalRise: t.totalRise, siblings: t.siblings)))
                }
                let lo = lowerBound(times, day), hi = lowerBound(times, next)
                for i in lo..<hi where scorable(a, window: w, readings: k, index: i, from: .distantPast) {
                    let m = k[i]
                    // Rows only where both the own fit and the tier rate have
                    // a value, so the two are scored on the same moments.
                    guard own?.isStrong == true else { continue }
                    let j = i - 1
                    let gateReadings = k[min(j, lowerBound(times, m.at.addingTimeInterval(-1800)))...j]
                        .map { RecentBurn.Reading(at: $0.at, percent: $0.percent, resetsAt: $0.resetsAt) }
                    let burn = RecentBurn.percentPerHour(readings: Array(gateReadings), now: m.at,
                                                         duration: PaceMath.windowDuration(for: w)!)
                    let band = burnBand(burn)
                    let hold = k[i - 1].percent
                    rows["all|reading alone", default: Errs()].add(truth: m.percent, shown: hold, isLive: false)
                    rows["\(band)|reading alone", default: Errs()].add(truth: m.percent, shown: hold, isLive: false)
                    for (label, rates) in variants {
                        let s = shown(a, window: w, readings: k, times: times, index: i, from: .distantPast, rates: rates)
                        rows["all|\(label)", default: Errs()].add(truth: m.percent, shown: s.0, isLive: s.1)
                        rows["\(band)|\(label)", default: Errs()].add(truth: m.percent, shown: s.0, isLive: s.1)
                        rows["\(a.tag)|\(label)", default: Errs()].add(truth: m.percent, shown: s.0, isLive: s.1)
                    }
                }
            }
        }
        print(String(format: "\n=== %@ · tier rate against the account's own daily fit, leave-one-out · %d account-days, %d with a tier rate · %.0f s",
                     w, days, tierDays, Date().timeIntervalSince(started)))
        if !spreads.isEmpty {
            print(String(format: "    siblings' spread (largest pooled ÷ smallest): median %.2f, p90 %.2f, max %.2f; ≤1.10 %.0f%%, ≤1.25 %.0f%%, ≤1.50 %.0f%%",
                         quantile(spreads, 0.5), quantile(spreads, 0.9), spreads.max()!,
                         100 * Double(spreads.filter { $0 <= 1.1 }.count) / Double(spreads.count),
                         100 * Double(spreads.filter { $0 <= 1.25 }.count) / Double(spreads.count),
                         100 * Double(spreads.filter { $0 <= 1.5 }.count) / Double(spreads.count)))
        }
        let labels = ["reading alone", "own daily fit", "tier, spread ≤ 1.10", "tier, spread ≤ 1.25",
                      "tier, spread ≤ 1.50", "tier, any spread", "tier pooled only"]
        let groups = ["all"] + ["under 20/h", "20–40/h", "40–60/h", "60+/h"]
            + accounts.map(\.tag).filter { tag in rows.keys.contains { $0.hasPrefix("\(tag)|") } }
        for g in groups {
            print("    \(g) (moments where the own fit is strong):")
            for label in labels { line(label, rows["\(g)|\(label)"]) }
        }
    }

    static func burnBand(_ burn: Double?) -> String {
        guard let burn else { return "no burn" }
        if burn >= 60 { return "60+/h" }
        if burn >= 40 { return "40–60/h" }
        if burn >= 20 { return "20–40/h" }
        return "under 20/h"
    }

    static func activeBucket(_ active: Int) -> String {
        switch active {
        case 25...: return "25+"
        case 13...: return "13–24"
        case 9...: return "9–12"
        case 6...: return "6–8"
        case 4...: return "4–5"
        default: return "\(active)"
        }
    }

    // MARK: - Output

    static func line(_ name: String, _ e: Errs?) {
        guard let e, e.abs.count >= 20 else {
            print("      \(name): \(e?.abs.count ?? 0) moments (too few)")
            return
        }
        let n = Double(e.abs.count)
        print(String(format: "      %-28@ n=%6d  live %5.1f%%  |err| p50 %.0f p95 %.0f mean %.2f  2+ off %4.1f%%  shortfall p95 %.0f p99 %.0f",
                     name as NSString, e.abs.count, 100 * Double(e.live) / n,
                     quantile(e.abs, 0.5), quantile(e.abs, 0.95), e.abs.reduce(0, +) / n,
                     100 * Double(e.abs.filter { $0 >= 2 }.count) / n,
                     quantile(e.short, 0.95), quantile(e.short, 0.99)))
    }

    // MARK: - Helpers

    /// First index with time > `t`.
    static func upperBound(_ times: [Date], _ t: Date) -> Int {
        var lo = 0, hi = times.count
        while lo < hi {
            let mid = (lo + hi) / 2
            if times[mid] <= t { lo = mid + 1 } else { hi = mid }
        }
        return lo
    }

    /// First index with time ≥ `t`.
    static func lowerBound(_ times: [Date], _ t: Date) -> Int {
        var lo = 0, hi = times.count
        while lo < hi {
            let mid = (lo + hi) / 2
            if times[mid] < t { lo = mid + 1 } else { hi = mid }
        }
        return lo
    }

    /// numpy's default (linear) quantile.
    static func quantile(_ xs: [Double], _ q: Double) -> Double {
        guard !xs.isEmpty else { return .nan }
        let s = xs.sorted()
        let pos = q * Double(s.count - 1)
        let lo = Int(pos.rounded(.down)), hi = min(s.count - 1, lo + 1)
        return s[lo] + (s[hi] - s[lo]) * (pos - Double(lo))
    }
}
