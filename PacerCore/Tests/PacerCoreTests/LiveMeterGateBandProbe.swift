import Foundation
import SwiftData
import Testing
@testable import PacerCore

/// The `pacer` gate's live padding by burn band (#631), the cold-cache
/// hypothesis, and a new login whose meter climbs on usage this Mac cannot see
/// (#633), replayed on a COPY of a real store. Opt-in:
///
///     mkdir -p /tmp/gateband && cp -c <App Group>/pacer.sqlite{,-wal,-shm} /tmp/gateband/
///     PACER_GATE_BAND_PROBE=/tmp/gateband/pacer.sqlite make test FILTER=LiveMeterGateBandProbe
///
/// `PACER_GATE_BAND_WINDOWS=five_hour,seven_day` adds the weekly window;
/// `PACER_GATE_BAND_SINCE` moves the start (default 2026-09-01);
/// `PACER_GATE_BAND_CSV=<path>` writes every scored moment for slicing.
///
/// Built on `LiveMeterEarlyFitProbe`'s replay: readings thinned to one per 5
/// minutes, its fits, its tier rate (the other logins on the tier, the account
/// left out), and its score: the live value built on the reading before, at
/// the instant the next reading lands, in whole points, against that reading.
/// "Shortfall" is reading − live value: what the gate's padding covers.
///
/// 1. **Shortfall by burn band, per basis** (#631). Every busy moment of every
///    login on its own mature fit and on the tier rate; early and young fits
///    from as-if-new starts every 6 hours (48 hours each). Bands by the burn
///    the gate sees (`PaceRules.burnRate`: the faster of the half-hour and the
///    10-minute climb of the kept readings).
/// 2. **Candidate paddings**, each scored two ways: on the busy moments, the
///    share whose shortfall exceeds the padding (a GO at the stop point that
///    the next reading would have taken to 100) against the padding's mean
///    (headroom given up); and #614's replay (`GateSurgeReplayProbe`): a gate
///    every minute between readings, a GO counted bad when the next reading
///    was 100, a STOP counted false when no reading reached 100 within 10
///    minutes.
/// 3. **Cold cache.** Each busy moment tagged by the minutes since its login
///    became the active one (`AccountActivation`) and by the cache-write share
///    of the last 10 minutes' spend; and an own fit with cache-write dollars as
///    columns of their own.
/// 4. **Used elsewhere** (#633). Logins replayed as new from a random busy
///    reading each day, their readings scaled ×1.3, ×2 and ×3 (meter rise the
///    Mac's spend does not explain) with the siblings' tier rate unchanged,
///    under 0.9.18's rate choice (`LiveMeterSource.rates`, `fitEarly`), and two
///    alternatives: (1) the early fit runs under a tier rate too, and a weak one
///    with enough rise vetoes it; (2) a live value that came in low by
///    `lowBy` points on `consecutive` readings in a row is dropped until the
///    rates' day moves (the runaway guard's mirror). ×1 is the false-drop
///    check, with the two real new logins in the store.
///
/// What it found (2026-12-11, five-hour window, six logins, readings from
/// 2026-05-25; `PACER_GATE_BAND_SINCE=2026-05-25T00:00:00Z`):
/// - From 60%/h the shortfall grows with the burn whatever the rates rest on
///   (p95 at 60–80 / 80–120 / 120+%/h: own mature 3 / 6 / 9 on 113 / 73 / 27
///   moments, early fit 3 / 5 / 11, young fit 5 / 8 / 9), about four minutes
///   of burn. `max(3, 4 min of burn)` from 60%/h holds the share over the
///   padding to 0–4% in those bands, where 3 points let 3–44% through.
/// - Moments within 15 minutes of a switch onto the login miss no more than
///   others at the same burn. Moments whose last 10 minutes were mostly cache
///   writes miss far more at the same burn (2+ points short at 20–40%/h:
///   0.9% / 3.8% / 10.5% by tertile), and a fitted rate of their own for
///   cache-write dollars does not change that.
/// - With the readings scaled ×2 or ×3, 0.9.18 keeps a new login on the tier
///   rate for a median 41 or 27 hours of the 72 replayed; the early fit run
///   under the tier rate (option 1) ends it in 9 or 6, at no cost ×1; at ×1.3
///   neither option 1 nor 0.9.18 leaves it.
///
/// Reads only; SwiftData opens the store read-write, so point it at a copy
/// (the live store is refused). The gate's arithmetic is restated (`Gate`):
/// PacerPace is not visible from this target.
@Suite("Live meter gate-band probe", .enabled(if: ProcessInfo.processInfo.environment["PACER_GATE_BAND_PROBE"] != nil))
struct LiveMeterGateBandProbe {
    typealias P = LiveMeterEarlyFitProbe
    typealias Acct = LiveMeterEarlyFitProbe.Acct

    static let env = ProcessInfo.processInfo.environment
    static let since: Date = ISO8601DateFormatter().date(from: env["PACER_GATE_BAND_SINCE"] ?? "2026-09-01T00:00:00Z")!
    static let windows: [String] = (env["PACER_GATE_BAND_WINDOWS"] ?? RateLimitWindowName.fiveHour)
        .split(separator: ",").map(String.init)
    static let tick = SpendMeterEarlyFit.minInterval
    static let newHorizon: TimeInterval = 48 * 3600
    static let simHorizon: TimeInterval = 72 * 3600
    static let scales: [Double] = [1, 1.3, 2, 3]
    static let switchSpan: TimeInterval = 15 * 60
    static let shareSpan: TimeInterval = 10 * 60
    static let tz = TimeZone.current

    static func tag(_ a: Acct) -> String { String(a.id.prefix(4)) }

    // MARK: - The gate, as 0.9.18 ships it

    /// `PaceRules`' arithmetic, restated: `safeLimit`'s two paths,
    /// `livePadding`, `basisPadding`, `unprovenBurn`, `readingMargin`, and a
    /// GO's life (`goExpiry`, `goLife` at a 15-minute max age, as #614's
    /// replay ran it). Each candidate replaces only the live path's margin.
    enum Gate {
        static let pollWorst = 300.0
        static let unprovenBurn = 60.0
        static let minGoLife = 60.0
        static let maxGoLife = 900.0

        static func livePadding(_ b: Double) -> Int { b >= 60 ? 3 : (b >= 20 ? 2 : 1) }
        static func basisPadding(_ basis: LiveMeterBasis) -> Int { basis == .own ? 0 : 1 }
        static func readingMargin(_ b: Double, age: Double) -> Double { max(0, b) * (age + pollWorst) / 3600 }
        static func hold(_ m: Double, _ b: Double, _ basis: LiveMeterBasis, _ age: Double) -> Double {
            basisPadding(basis) > 0 && b >= unprovenBurn ? max(m, readingMargin(b, age: age)) : m
        }

        struct Rule: Sendable {
            let name: String
            /// Judges the reading even when a live value is served.
            var ignoresLive = false
            /// The margin in points, from the burn, the basis, the reading's
            /// age and the cache-write share of the last 10 minutes' spend.
            let margin: @Sendable (_ burn: Double, _ basis: LiveMeterBasis, _ age: Double, _ cw: Double?) -> Double
        }

        static let shipped = Rule(name: "0.9.18") { b, basis, age, _ in
            hold(Double(livePadding(b) + basisPadding(basis)), b, basis, age)
        }
        static let noHold = Rule(name: "0.9.18 without the hold") { b, basis, _, _ in
            Double(livePadding(b) + basisPadding(basis))
        }
        static let readingOnly = Rule(name: "reading rule (no live value)", ignoresLive: true) { b, _, age, _ in
            readingMargin(b, age: age)
        }
        /// The fixed padding, or `k` minutes of burn when that is more, at
        /// every burn.
        static func maxK(_ k: Double) -> Rule {
            Rule(name: String(format: "max(pad, %.0f min)", k)) { b, basis, _, _ in
                max(Double(livePadding(b)), b * k / 60) + Double(basisPadding(basis))
            }
        }
        /// The fixed padding below `unprovenBurn`; from there `k` minutes of
        /// burn, at least 3 points; the basis point on top. With `hold`, a
        /// value not on a mature own fit is still held to the reading rule
        /// from `unprovenBurn`, as 0.9.18 holds it.
        static func above60(_ k: Double, hold withHold: Bool = false, coldCache: Bool = false) -> Rule {
            Rule(name: String(format: "≥60/h: %.0f min%@%@", k, withHold ? " + hold" : "", coldCache ? ", +1 cold" : "")) { b, basis, age, cw in
                var m = b >= unprovenBurn ? max(3, b * k / 60) : Double(livePadding(b))
                m += Double(basisPadding(basis))
                if coldCache { m += Gate.coldCache(b, cw) }
                return withHold ? hold(m, b, basis, age) : m
            }
        }
        /// One point more from 20 to 60%/h while cache writes are at least a
        /// quarter of the last 10 minutes' spend: where the misses gather at
        /// the same burn (`printColdCache`).
        static let coldShare = 0.25
        static func coldCache(_ b: Double, _ cw: Double?) -> Double {
            guard let cw, cw >= coldShare, b >= 20, b < unprovenBurn else { return 0 }
            return 1
        }
        static let coldPad = Rule(name: "0.9.18, +1 cold (20–60)") { b, basis, age, cw in
            hold(Double(livePadding(b) + basisPadding(basis)) + coldCache(b, cw), b, basis, age)
        }

        static let candidates: [Rule] = [
            shipped, noHold, above60(3), above60(4), above60(5), above60(4, hold: true), maxK(4),
            coldPad, above60(4, coldCache: true), readingOnly,
        ]

        /// `PaceRules.safeLimit`: the live path when `basis` is set, else the
        /// reading's. 98 with no burn.
        static func safe(_ rule: Rule, basis: LiveMeterBasis?, burn: Double?, age: Double, cw: Double?) -> Int {
            guard let b = burn else { return 98 }
            var m: Double
            if let basis, !rule.ignoresLive { m = rule.margin(b, basis, age, cw) } else { m = readingMargin(b, age: age) }
            if m < 1 { m = 1 }
            return 100 - Int(m.rounded(.up))
        }

        /// `PaceRules.goLife(goExpiry(…), maxAge: 900)` for one window.
        static func life(limit: Double, percent: Double, burn: Double?, resetIn: Double?) -> Double {
            guard let b = burn, b > 0 else { return maxGoLife }
            if let r = resetIn, r <= 0 { return maxGoLife }
            let s = max(0, limit - percent) / b * 3600
            if let r = resetIn, s > r { return maxGoLife }
            return min(maxGoLife, max(minGoLife, s))
        }
    }

    /// The gate's burn (`PaceRules.burnRate`): the faster of the half-hour
    /// rate and the last 10 minutes', over the kept readings up to `j`.
    static func gateBurn(_ k: [MeterReading], _ times: [Date], upTo j: Int, now t: Date,
                         duration: TimeInterval, from: Date) -> Double? {
        let reach = RecentBurn.lookbackLimit(duration: duration)
        let lo = max(P.lowerBound(times, t.addingTimeInterval(-reach)), P.lowerBound(times, from))
        guard j >= 0, lo <= j else { return nil }
        var rs: [RecentBurn.Reading] = []
        rs.reserveCapacity(j - lo + 1)
        for x in k[lo...j] { rs.append(RecentBurn.Reading(at: x.at, percent: x.percent, resetsAt: x.resetsAt)) }
        let half = RecentBurn.percentPerHour(readings: rs, now: t, duration: duration)
        guard let short = RecentBurn.shortTermPercentPerHour(readings: rs, now: t, duration: duration) else { return half }
        return max(half ?? short, short)
    }

    static let bandNames = ["no burn", "<20", "20–40", "40–60", "60–80", "80–120", "120+"]
    static func band(_ b: Double?) -> String {
        guard let b else { return "no burn" }
        switch b {
        case 120...: return "120+"
        case 80...: return "80–120"
        case 60...: return "60–80"
        case 40...: return "40–60"
        case 20...: return "20–40"
        default: return "<20"
        }
    }

    // MARK: - Data

    /// What `LiveMeterEarlyFitProbe.Acct` does not carry: the cache-write cost
    /// beside each turn, as prefix sums, and when the login became active.
    final class Side {
        var cumCost: [Double] = [0]
        var cumCW: [Double] = [0]
        var switches: [Date] = []
    }

    /// One scored busy moment.
    struct Sample {
        let key: String
        let at: Date
        let short: Double
        let burn: Double?
        let age: Double
        let basis: LiveMeterBasis
        var ownShort: Double?
        let cw: Double?
        let sinceSwitch: Double?
    }

    @Test func replaysGateBands() async throws {
        let url = URL(fileURLWithPath: Self.env["PACER_GATE_BAND_PROBE"]!)
        try #require(!url.standardizedFileURL.path.contains("/Group Containers/"),
                     "point PACER_GATE_BAND_PROBE at a copy, not the live store")
        let container = try ModelContainer(for: Schema(PacerStore.allModelTypes),
                                           configurations: ModelConfiguration(url: url))
        try await Task.detached {
            let started = Date()
            let context = ModelContext(container)
            let pricing = PricingTable.Snapshot(pricingByModel: [:],
                                                ledger: try PriceLedgerStore.load(context: context))
            let (accounts, side, split) = try Self.load(container: container, url: url, mode: .auto, pricing: pricing)
            print(String(format: "loaded %d accounts in %.0f s (cost mode auto)", accounts.count, Date().timeIntervalSince(started)))
            for a in accounts {
                let counts = Self.windows.map { "\($0) \(a.readings[$0]?.count ?? 0)" }.joined(separator: ", ")
                print("    \(Self.tag(a)) tier \(a.tier ?? "?"): \(counts) kept readings, \(a.spend.count) turns, \(side[a.id]?.switches.count ?? 0) switches onto it")
            }
            var csv: [String] = ["section,window,login,at,label,basis,burn,short,own_short,cw_share,since_switch_s,age_s"]
            for w in Self.windows {
                let samples = Self.shortfalls(window: w, accounts: accounts, side: side, split: split)
                Self.printShortfalls(window: w, samples)
                Self.printCandidates(window: w, samples)
                Self.printColdCache(window: w, samples)
                Self.establishedGate(window: w, accounts: accounts, side: side)
                let sim = Self.usedElsewhere(window: w, accounts: accounts, side: side)
                for (label, list) in samples.merging(sim, uniquingKeysWith: { $0 + $1 }) {
                    for s in list {
                        csv.append(String(format: "%@,%@,%@,%.0f,%@,%@,%@,%.0f,%@,%@,%@,%.0f",
                                          label.hasPrefix("sim") ? "sim" : "bands", w, s.key, s.at.timeIntervalSince1970,
                                          label.replacingOccurrences(of: ",", with: ";"), s.basis.rawValue,
                                          s.burn.map { String(format: "%.1f", $0) } ?? "", s.short,
                                          s.ownShort.map { String(format: "%.0f", $0) } ?? "",
                                          s.cw.map { String(format: "%.3f", $0) } ?? "",
                                          s.sinceSwitch.map { String(format: "%.0f", $0) } ?? "", s.age))
                    }
                }
            }
            if let path = Self.env["PACER_GATE_BAND_CSV"] {
                try csv.joined(separator: "\n").write(toFile: path, atomically: true, encoding: .utf8)
                print("wrote \(csv.count - 1) moments to the CSV")
            }
            print(String(format: "\ndone in %.0f s", Date().timeIntervalSince(started)))
        }.value
    }

    // MARK: - Load

    static func load(container: ModelContainer, url: URL, mode: CostMode,
                     pricing: PricingTable.Snapshot) throws -> ([Acct], [String: Side], [String: Acct]) {
        let context = ModelContext(container)
        let from = since.addingTimeInterval(-16 * 86_400)
        var out: [Acct] = []
        var sides: [String: Side] = [:]
        var splits: [String: Acct] = [:]
        for row in try context.fetch(FetchDescriptor<Account>()) where row.id != AccountDailyAggregate.unattributedKey {
            let a = Acct(id: row.id, tier: row.rateLimitTier)
            let side = Side()
            var all: [String: [MeterReading]] = [:]
            let rows = (RawLimitReader.archivedRateRows(storeURL: url, account: a.id) ?? [])
                + (RawLimitReader.rateRows(storeURL: url, account: a.id, since: from) ?? [])
            for r in rows where r.at >= from {
                all[r.window, default: []].append(MeterReading(at: r.at, percent: r.usedPercentage, resetsAt: r.resetsAt))
            }
            for (w, rs) in all where windows.contains(w) {
                let sorted = rs.sorted { ($0.at, $0.percent) < ($1.at, $1.percent) }
                var kept: [MeterReading] = []
                for r in sorted where kept.last.map({ r.at.timeIntervalSince($0.at) >= P.thin }) ?? true {
                    kept.append(r)
                }
                a.readings[w] = kept
                a.times[w] = kept.map(\.at)
            }
            let account = a.id
            var mapper = LocalHourMapper(timeZone: tz)
            var byHour: [LocalHour: (start: Date, byModel: [String: Double], cw: [String: Double])] = [:]
            var cwPerTurn: [Double] = []
            try ModelWalk.forEach(FetchDescriptor<TokenSample>(
                predicate: #Predicate { $0.accountId == account && $0.sampledAt >= from }),
                orderedBy: \.sampledAt, in: container) { s in
                let priced = CostCalculator.sampleCost(s, mode: mode, snapshot: pricing)
                let cost = priced.total
                let cw = max(0, min(cost, priced.components.cacheWrite5m + priced.components.cacheWrite1h))
                a.spend.append(LiveSpend(at: s.sampledAt, model: s.model, costUSD: cost))
                cwPerTurn.append(cw)
                side.cumCost.append(side.cumCost.last! + max(0, cost))
                side.cumCW.append(side.cumCW.last! + cw)
                guard cost > 0, s.model != LiveMeter.syntheticModel else { return }
                let h = mapper(s.sampledAt)
                var entry = byHour[h.key] ?? (start: h.start, byModel: [:], cw: [:])
                entry.byModel[s.model, default: 0] += cost
                entry.cw[s.model, default: 0] += cw
                byHour[h.key] = entry
            }
            a.spendTimes = a.spend.map(\.at)
            let hours = byHour.sorted { $0.value.start < $1.value.start }
            a.hours = hours.map { (key: $0.key, start: $0.value.start, byModel: $0.value.byModel) }
            a.hourStarts = a.hours.map(\.start)

            // The same login with each turn's cache writes as a model of their
            // own (`<model>#cw`), so the shipped fitter gives them their own
            // rate and the live value prices them at it.
            let sp = Acct(id: a.id, tier: a.tier)
            sp.readings = a.readings
            sp.times = a.times
            for (i, s) in a.spend.enumerated() {
                let cw = cwPerTurn[i]
                sp.spend.append(LiveSpend(at: s.at, model: s.model, costUSD: s.costUSD - cw))
                if cw > 0 { sp.spend.append(LiveSpend(at: s.at, model: s.model + "#cw", costUSD: cw)) }
            }
            sp.spendTimes = sp.spend.map(\.at)
            sp.hours = hours.map { h -> (key: LocalHour, start: Date, byModel: [String: Double]) in
                var m: [String: Double] = [:]
                for (model, c) in h.value.byModel {
                    let cw = h.value.cw[model] ?? 0
                    m[model] = c - cw
                    if cw > 0 { m[model + "#cw"] = cw }
                }
                return (key: h.key, start: h.value.start, byModel: m)
            }
            sp.hourStarts = sp.hours.map(\.start)
            out.append(a)
            sides[a.id] = side
            splits[a.id] = sp
        }
        // When each login became the default one: an activation whose account
        // differs from the one before it.
        var last: String?
        let floor = Date(timeIntervalSince1970: 1_600_000_000)
        for act in try context.fetch(FetchDescriptor<AccountActivation>(sortBy: [SortDescriptor(\.startedAt)]))
        where act.rootPath == nil {
            if let last, last != act.accountId, act.startedAt > floor { sides[act.accountId]?.switches.append(act.startedAt) }
            last = act.accountId
        }
        return (out.sorted { $0.id < $1.id }, sides, splits)
    }

    /// The cache-write share of the last 10 minutes' spend, and the seconds
    /// since the login last became the active one.
    static func context(_ a: Acct, _ side: Side, at t: Date) -> (cw: Double?, sinceSwitch: Double?) {
        let lo = P.lowerBound(a.spendTimes, t.addingTimeInterval(-shareSpan))
        let hi = P.upperBound(a.spendTimes, t)
        let total = side.cumCost[hi] - side.cumCost[lo]
        let cw = side.cumCW[hi] - side.cumCW[lo]
        let i = P.upperBound(side.switches, t)
        return (total > 0.01 ? cw / total : nil, i > 0 ? t.timeIntervalSince(side.switches[i - 1]) : nil)
    }

    /// The live value at `t`, built on kept reading `j` and the turns since,
    /// as the app builds it. Nil when the rates give none.
    static func liveAt(_ a: Acct, window w: String, index j: Int, at t: Date, from: Date,
                       rates: LiveMeterRates?) -> Double? {
        guard let rates, let k = a.readings[w], let times = a.times[w] else { return nil }
        let first = max(P.lowerBound(times, k[j].at.addingTimeInterval(-LiveMeter.carryLookback)),
                        P.lowerBound(times, from))
        guard first <= j else { return nil }
        let history = Array(k[first...j])
        let slice = Array(a.spend[P.upperBound(a.spendTimes, history[0].at)..<P.upperBound(a.spendTimes, t)])
        return LiveMeter.estimate(history: history, duration: PaceMath.windowDuration(for: w)!,
                                  rates: rates, spend: slice, now: t)?.percent
    }

    /// The account's own daily fit when mature (strong, 24 active hours or more).
    static func ownMature(_ a: Acct, window w: String, day: Date) -> LiveMeterRates? {
        guard let own = P.daily(a, window: w, day: day), LiveMeterTierRates.ownFitEarned(own) else { return nil }
        return own
    }

    final class TierCache: @unchecked Sendable {
        var byKey: [String: LiveMeterRates?] = [:]
    }
    static let tierCache = TierCache()

    /// The tier rate for `a` on `t`'s day, cached.
    static func tierRate(_ a: Acct, window w: String, at t: Date, accounts: [Acct]) -> LiveMeterRates? {
        let key = "\(a.id)|\(w)|\(TokenSample.formatDate(t, timeZone: tz))"
        if let hit = tierCache.byKey[key] { return hit }
        let r = P.tier(a, window: w, day: t, accounts: accounts).rates
        tierCache.byKey[key] = r
        return r
    }

    // MARK: - 1. Shortfall by burn band

    static func shortfalls(window w: String, accounts: [Acct], side: [String: Side],
                           split: [String: Acct]) -> [String: [Sample]] {
        let started = Date()
        let duration = PaceMath.windowDuration(for: w)!
        var out: [String: [Sample]] = [:]
        for a in accounts {
            guard let k = a.readings[w], k.count > 2, let times = a.times[w], let sd = side[a.id],
                  let sp = split[a.id] else { continue }
            var ownShortAt: [Int: Double] = [:]
            // Every busy moment: the own mature fit, the same with cache writes
            // apart, and the tier rate.
            for i in 1..<k.count where k[i].at >= since {
                guard P.scorable(a, window: w, readings: k, index: i, from: .distantPast) else { continue }
                let m = k[i]
                let burn = gateBurn(k, times, upTo: i - 1, now: m.at, duration: duration, from: .distantPast)
                let c = context(a, sd, at: m.at)
                func add(_ label: String, _ live: Double, _ basis: LiveMeterBasis, own: Double?) {
                    out[label, default: []].append(Sample(
                        key: tag(a), at: m.at, short: m.percent - live, burn: burn,
                        age: m.at.timeIntervalSince(k[i - 1].at), basis: basis, ownShort: own,
                        cw: c.cw, sinceSwitch: c.sinceSwitch))
                }
                if let own = ownMature(a, window: w, day: m.at) {
                    let s = P.shown(a, window: w, readings: k, times: times, index: i, from: .distantPast, rates: own)
                    if s.1 {
                        ownShortAt[i] = m.percent - s.0
                        add("own mature", s.0, .own, own: m.percent - s.0)
                        if let o2 = P.daily(sp, window: w, day: m.at), o2.isStrong {
                            let s2 = P.shown(sp, window: w, readings: k, times: times, index: i,
                                             from: .distantPast, rates: o2)
                            if s2.1 { add("own, cache writes apart", s2.0, o2.basis, own: m.percent - s.0) }
                        }
                    }
                }
                if let tier = tierRate(a, window: w, at: m.at, accounts: accounts) {
                    let s = P.shown(a, window: w, readings: k, times: times, index: i, from: .distantPast, rates: tier)
                    if s.1 { add("tier", s.0, .tier, own: ownShortAt[i]) }
                }
            }
            // As if new, from a start every 6 hours: the early fit (shipped:
            // the latest strong one, 4 active hours, span up to the tick) and
            // the young daily fit (strong, made at a midnight on the data since
            // the start, under 24 active hours).
            for t0 in starts(a, window: w, every: 6 * 3600, random: false) {
                let ticks = Int(newHorizon / tick)
                var latest: [LiveMeterRates?] = [nil]
                for n in 1...ticks {
                    let t = t0.addingTimeInterval(Double(n) * tick)
                    let f = P.fit(a, window: w, from: t0, end: t, asOf: t)
                    if let f, f.active >= SpendMeterFitter.minActiveHours, f.rates.isStrong {
                        latest.append(f.rates)
                    } else {
                        latest.append(latest.last!)
                    }
                }
                var mids: [(at: Date, rates: LiveMeterRates)] = []
                var mid = P.calendar.date(byAdding: .day, value: 1, to: P.calendar.startOfDay(for: t0))!
                while mid <= t0.addingTimeInterval(newHorizon) {
                    if let f = P.fit(a, window: w, from: t0, end: mid, asOf: mid.addingTimeInterval(300)),
                       f.active >= SpendMeterFitter.minActiveHours, f.rates.isStrong,
                       f.active < LiveMeterTierRates.minOwnActiveHours {
                        mids.append((mid, f.rates))
                    }
                    mid = P.calendar.date(byAdding: .day, value: 1, to: mid)!
                }
                let lo = P.upperBound(times, t0), hi = P.upperBound(times, t0.addingTimeInterval(newHorizon))
                for i in lo..<hi where P.scorable(a, window: w, readings: k, index: i, from: t0) {
                    let m = k[i]
                    let n = min(ticks, Int(m.at.timeIntervalSince(t0) / tick))
                    let burn = gateBurn(k, times, upTo: i - 1, now: m.at, duration: duration, from: t0)
                    let c = context(a, sd, at: m.at)
                    func add(_ label: String, _ rates: LiveMeterRates) {
                        let s = P.shown(a, window: w, readings: k, times: times, index: i, from: t0, rates: rates)
                        guard s.1 else { return }
                        out[label, default: []].append(Sample(
                            key: tag(a), at: m.at, short: m.percent - s.0, burn: burn,
                            age: m.at.timeIntervalSince(k[i - 1].at), basis: label.hasPrefix("early") ? .early : .young,
                            ownShort: ownShortAt[i], cw: c.cw, sinceSwitch: c.sinceSwitch))
                    }
                    if let r = latest[n] { add("early (as new)", r) }
                    if let y = mids.last(where: { $0.at <= m.at }) { add("young (as new)", y.rates) }
                }
            }
        }
        print(String(format: "\n=== %@ · shortfall moments scored in %.0f s", w, Date().timeIntervalSince(started)))
        return out
    }

    /// Start instants for as-if-new replays: in each block of `every` from two
    /// days after the first reading, the first reading in a busy hour (spend of
    /// $1 or more), or with `random` a seeded random busy hour of the block.
    static func starts(_ a: Acct, window w: String, every: TimeInterval, random: Bool) -> [Date] {
        guard let times = a.times[w], let first = times.first, let last = times.last else { return [] }
        // Seeded from the id's bytes: `hashValue` changes from run to run.
        var rng = SplitMix(seed: a.id.utf8.reduce(UInt64(random ? 7 : 3)) { $0 &* 31 &+ UInt64($1) })
        var out: [Date] = []
        var block = P.calendar.startOfDay(for: max(since, first.addingTimeInterval(2 * 86_400)))
        while block < last {
            let next = block.addingTimeInterval(every)
            let lo = P.lowerBound(a.hourStarts, block), hi = P.lowerBound(a.hourStarts, next)
            var busy: [Date] = []
            for i in lo..<hi where a.hours[i].byModel.values.reduce(0, +) >= 1 {
                let h = a.hours[i].start
                let j = P.lowerBound(times, h)
                if j < times.count, times[j] < h.addingTimeInterval(3600) { busy.append(times[j]) }
            }
            if !busy.isEmpty {
                out.append(random ? busy[Int(rng.next() % UInt64(busy.count))] : busy[0])
            }
            block = next
        }
        return out
    }

    struct SplitMix {
        var state: UInt64
        init(seed: UInt64) { state = seed }
        mutating func next() -> UInt64 {
            state &+= 0x9E37_79B9_7F4A_7C15
            var z = state
            z = (z ^ (z >> 30)) &* 0xBF58_476D_1CE4_E5B9
            z = (z ^ (z >> 27)) &* 0x94D0_49BB_1331_11EB
            return z ^ (z >> 31)
        }
    }

    // MARK: - Tables

    static func q(_ xs: [Double], _ p: Double) -> Double { P.quantile(xs, p) }
    static func mean(_ xs: [Double]) -> Double { xs.isEmpty ? .nan : xs.reduce(0, +) / Double(xs.count) }

    static let labels = ["own mature", "tier", "early (as new)", "young (as new)", "own, cache writes apart"]

    static func printShortfalls(window w: String, _ samples: [String: [Sample]]) {
        print("    shortfall (reading − live) p95 by the gate's burn band, n in brackets; beside it the own mature fit's p95 on the same moments")
        print("      " + "basis".padding(toLength: 26, withPad: " ", startingAt: 0)
              + bandNames.map { $0.padding(toLength: 19, withPad: " ", startingAt: 0) }.joined())
        for label in labels {
            guard let list = samples[label] else { continue }
            var row = "      " + label.padding(toLength: 26, withPad: " ", startingAt: 0)
            for b in bandNames {
                let cell = list.filter { band($0.burn) == b }
                let own = cell.compactMap(\.ownShort)
                let text = cell.count < 20 ? "(\(cell.count))"
                    : String(format: "%.0f (%d) own %@", q(cell.map(\.short), 0.95), cell.count,
                             own.count >= 20 ? String(format: "%.0f", q(own, 0.95)) : "–")
                row += text.padding(toLength: 19, withPad: " ", startingAt: 0)
            }
            let distinct = Set(list.map { "\($0.key)|\($0.at.timeIntervalSince1970)" }).count
            print(row + "  [\(distinct) distinct moments]")
        }
        print("    the same, p99 / mean / share 3+ points short:")
        for label in labels {
            guard let list = samples[label] else { continue }
            var row = "      " + label.padding(toLength: 26, withPad: " ", startingAt: 0)
            for b in bandNames {
                let cell = list.filter { band($0.burn) == b }.map(\.short)
                let text = cell.count < 20 ? "–"
                    : String(format: "%.0f/%.2f/%.1f%%", q(cell, 0.99), mean(cell),
                             100 * Double(cell.filter { $0 >= 3 }.count) / Double(cell.count))
                row += text.padding(toLength: 19, withPad: " ", startingAt: 0)
            }
            print(row)
        }
    }

    /// Each candidate on the busy moments: the share a GO at the stop point
    /// would have been bad (shortfall over the whole-point padding), and the
    /// mean padding.
    static func printCandidates(window w: String, _ samples: [String: [Sample]]) {
        print("    candidates on the busy moments, by band: % whose shortfall exceeds the padding / mean padding (points)")
        for label in ["own mature", "tier", "early (as new)", "young (as new)"] {
            guard let list = samples[label] else { continue }
            print("      \(label):")
            for rule in Gate.candidates where !rule.ignoresLive {
                var row = "        " + rule.name.padding(toLength: 26, withPad: " ", startingAt: 0)
                var all: (n: Int, over: Int, pad: Double) = (0, 0, 0)
                for b in bandNames.dropFirst() {
                    let cell = list.filter { band($0.burn) == b }
                    guard cell.count >= 20 else { row += "–".padding(toLength: 14, withPad: " ", startingAt: 0); continue }
                    var over = 0
                    var pad = 0.0
                    for s in cell {
                        let p = Double(100 - Gate.safe(rule, basis: s.basis, burn: s.burn, age: s.age, cw: s.cw))
                        pad += p
                        if s.short > p { over += 1 }
                    }
                    all = (all.n + cell.count, all.over + over, all.pad + pad)
                    row += String(format: "%.1f%%/%.1f", 100 * Double(over) / Double(cell.count), pad / Double(cell.count))
                        .padding(toLength: 14, withPad: " ", startingAt: 0)
                }
                if all.n > 0 {
                    row += String(format: "all ≥20/h: %.2f%%/%.2f", 100 * Double(all.over) / Double(all.n), all.pad / Double(all.n))
                }
                print(row)
            }
        }
    }

    static func printColdCache(window w: String, _ samples: [String: [Sample]]) {
        print("    cold cache: shortfall inside vs outside (n · mean · p95 · share 2+ short)")
        func stats(_ xs: [Double]) -> String {
            guard xs.count >= 20 else { return "n \(xs.count)" }
            return String(format: "n %5d · %.2f · %.0f · %.1f%%", xs.count, mean(xs), q(xs, 0.95),
                          100 * Double(xs.filter { $0 >= 2 }.count) / Double(xs.count))
        }
        for label in ["own mature", "tier", "own, cache writes apart"] {
            guard let list = samples[label] else { continue }
            print("      \(label):")
            let inside = list.filter { ($0.sinceSwitch ?? .infinity) <= switchSpan }
            let outside = list.filter { ($0.sinceSwitch ?? .infinity) > switchSpan }
            print("        within 15 min of a switch onto the login: \(stats(inside.map(\.short)))  |  otherwise: \(stats(outside.map(\.short)))")
            for (name, lo, hi) in [("burn ≥ 20/h", 20.0, Double.infinity), ("burn ≥ 60/h", 60.0, Double.infinity)] {
                let i2 = inside.filter { ($0.burn ?? 0) >= lo && ($0.burn ?? 0) < hi }
                let o2 = outside.filter { ($0.burn ?? 0) >= lo && ($0.burn ?? 0) < hi }
                print("          \(name): switch \(stats(i2.map(\.short)))  |  otherwise \(stats(o2.map(\.short)))")
            }
            let shares = list.compactMap(\.cw).sorted()
            guard shares.count >= 60 else { continue }
            let t1 = q(shares, 1.0 / 3), t2 = q(shares, 2.0 / 3)
            print(String(format: "        cache-write share of the last 10 min's spend: tertiles at %.2f / %.2f (median %.2f)", t1, t2, q(shares, 0.5)))
            for (name, lo, hi) in [("low", -1.0, t1), ("middle", t1, t2), ("high", t2, 2.0)] {
                let cell = list.filter { ($0.cw ?? -2) > lo && ($0.cw ?? -2) <= hi }
                let fast = cell.filter { ($0.burn ?? 0) >= 20 }
                print("          \(name.padding(toLength: 7, withPad: " ", startingAt: 0)) \(stats(cell.map(\.short)))  |  burn ≥ 20/h: \(stats(fast.map(\.short)))")
            }
        }
    }

    // MARK: - 2. The gate replay on established logins

    struct GateScore {
        var moments = 0, go = 0, badNext = 0, badLife = 0, bad5 = 0, bad10 = 0
        var stops = 0, falseStops = 0, extra = 0, extraJustified = 0, fewer = 0, fewerBad = 0
        /// The readings at 100 a bad GO ran into: one per event, however many
        /// minutes were gated GO before it.
        var nextEvents: Set<String> = []
        var lifeEvents: Set<String> = []

        mutating func add(go isGo: Bool, baseGo: Bool, _ m: Minute, life: Double) {
            moments += 1
            if isGo {
                go += 1
                if m.nextFull { badNext += 1; nextEvents.insert("\(m.series)|\(m.j + 1)") }
                if m.fullWithin(life) { badLife += 1; lifeEvents.insert("\(m.series)|\(m.j)") }
                if m.fullWithin(300) { bad5 += 1 }
                if m.fullWithin(600) { bad10 += 1 }
                if !baseGo {
                    fewer += 1
                    if m.nextFull { fewerBad += 1 }
                }
            } else {
                stops += 1
                if !m.fullWithin(600) { falseStops += 1 }
                if baseGo {
                    extra += 1
                    if m.fullWithin(600) { extraJustified += 1 }
                }
            }
        }

        var line: String {
            String(format: "GO %6d · bad GO min (events): next reading %3d (%d), own life %3d (%d), 10 min %3d · STOP %5d (false %5d) · vs 0.9.18: +%d STOP (%d hit 100 in 10 min), −%d STOP (%d then bad)",
                   go, badNext, nextEvents.count, badLife, lifeEvents.count, bad10, stops, falseStops,
                   extra, extraJustified, fewer, fewerBad)
        }
    }

    /// One gate moment: a minute after kept reading `j` (before the next one),
    /// with what the readings did next inside the reading's cycle.
    struct Minute {
        let series: String
        let j: Int
        let t: Date
        let age: Double
        let reading: Double
        let burn: Double?
        let resetIn: Double?
        let nextFull: Bool
        let near: Bool
        let cw: Double?
        let fullAt: [Date]
        func fullWithin(_ span: Double) -> Bool { fullAt.contains { $0 <= t.addingTimeInterval(span) } }
    }

    /// The gate moments after kept reading `j`: every minute until the next
    /// reading (at most 15) on the five-hour window, as #614 gated; one at 4
    /// minutes on a weekly one. A reading at 100 already, or a reset due, is
    /// left out. `near` is false when nothing near the limit could happen
    /// (under 50% and no 100 in the next 10 minutes): every rule says GO.
    static func minutes(_ a: Acct, _ side: Side?, j: Int, window w: String, from: Date,
                        until: Date) -> [Minute] {
        guard let k = a.readings[w], let times = a.times[w] else { return [] }
        let r = k[j]
        guard r.percent < 100 else { return [] }
        let duration = PaceMath.windowDuration(for: w)!
        let nextAt = j + 1 < k.count ? k[j + 1].at : r.at.addingTimeInterval(60)
        let cycleEnd = r.resetsAt ?? .distantFuture
        var fullAt: [Date] = []
        var x = j + 1
        while x < k.count, k[x].at <= r.at.addingTimeInterval(1800), k[x].at < cycleEnd {
            if k[x].percent >= 100 { fullAt.append(k[x].at) }
            x += 1
        }
        let nextFull = j + 1 < k.count && k[j + 1].percent >= 100 && k[j + 1].at < cycleEnd
        let offsets: [Double] = w == RateLimitWindowName.fiveHour ? Array(stride(from: 0.0, to: 900, by: 60)) : [240]
        var out: [Minute] = []
        for off in offsets {
            let t = r.at.addingTimeInterval(off)
            guard t < nextAt, t >= from, t <= until else { continue }
            if let reset = r.resetsAt, reset <= t { continue }
            let near = r.percent >= 50 || nextFull || fullAt.contains { $0 <= t.addingTimeInterval(600) }
            out.append(Minute(series: "\(a.id)|\(w)", j: j, t: t, age: off, reading: r.percent,
                              burn: near ? gateBurn(k, times, upTo: j, now: t, duration: duration, from: from) : nil,
                              resetIn: r.resetsAt?.timeIntervalSince(t), nextFull: nextFull, near: near,
                              cw: near ? side.flatMap { context(a, $0, at: t).cw } : nil, fullAt: fullAt))
        }
        return out
    }

    /// The verdict under `rule` with `live` (its value and basis) or the
    /// reading, and the GO's life.
    static func verdict(_ rule: Gate.Rule, live: (Double, LiveMeterBasis)?, _ m: Minute) -> (go: Bool, life: Double) {
        guard m.near else { return (true, Gate.maxGoLife) }
        let useLive = live != nil && !rule.ignoresLive
        let pct = useLive ? live!.0 : m.reading
        let safe = Gate.safe(rule, basis: useLive ? live!.1 : nil, burn: m.burn, age: m.age, cw: m.cw)
        return (pct < Double(safe), Gate.life(limit: Double(safe), percent: pct, burn: m.burn, resetIn: m.resetIn))
    }

    /// Every login as it is: its own daily fit each day, mature or young
    /// (the basis follows its active hours), under every candidate.
    static func establishedGate(window w: String, accounts: [Acct], side: [String: Side]) {
        let started = Date()
        let rules = Gate.candidates
        var scores = [GateScore](repeating: GateScore(), count: rules.count)
        var byBand: [String: [GateScore]] = [:]
        for a in accounts {
            guard let times = a.times[w], times.count > 2 else { continue }
            for j in P.lowerBound(times, since)..<times.count {
                for m in minutes(a, side[a.id], j: j, window: w, from: .distantPast, until: .distantFuture) {
                    var live: (Double, LiveMeterBasis)?
                    if m.near, let own = P.daily(a, window: w, day: m.t), own.isStrong,
                       let v = liveAt(a, window: w, index: j, at: m.t, from: .distantPast, rates: own) {
                        live = (v, own.basis)
                    }
                    let base = verdict(rules[0], live: live, m).go
                    let b = band(m.burn)
                    for (n, rule) in rules.enumerated() {
                        let v = verdict(rule, live: live, m)
                        scores[n].add(go: v.go, baseGo: base, m, life: v.life)
                        if m.near { byBand[b, default: [GateScore](repeating: GateScore(), count: rules.count)][n].add(go: v.go, baseGo: base, m, life: v.life) }
                    }
                }
            }
        }
        print(String(format: "\n=== %@ · gate replay, every login on its own daily fit (%.0f s): %d moments, %d near the limit",
                     w, Date().timeIntervalSince(started), scores[0].moments, byBand.values.map { $0[0].moments }.reduce(0, +)))
        for (n, rule) in rules.enumerated() {
            print("      \(rule.name.padding(toLength: 30, withPad: " ", startingAt: 0)) \(scores[n].line)")
        }
        print("    near the limit, by band (GO then 100 at the next reading / STOP false / extra STOP vs 0.9.18):")
        for b in bandNames {
            guard let s = byBand[b] else { continue }
            let cells = rules.indices.map { n in "\(s[n].badNext)/\(s[n].falseStops)/+\(s[n].extra)" }
            print("      \(b.padding(toLength: 8, withPad: " ", startingAt: 0)) n \(s[0].moments): " + cells.joined(separator: "  "))
        }
    }

    // MARK: - 4. Used elsewhere (#633)

    static func scaled(_ a: Acct, by f: Double) -> Acct {
        guard f != 1 else { return a }
        let s = Acct(id: a.id, tier: a.tier)
        for (w, rs) in a.readings {
            s.readings[w] = rs.map {
                MeterReading(at: $0.at, percent: min(100, ($0.percent * f + 1e-9).rounded(.down)), resetsAt: $0.resetsAt)
            }
        }
        s.times = a.times
        s.spend = a.spend
        s.spendTimes = a.spendTimes
        s.hours = a.hours
        s.hourStarts = a.hourStarts
        return s
    }

    enum Policy: Int, CaseIterable { case shipped, option1 }

    /// One stored fit row as `LiveMeterSource.latestRates` would read it.
    struct Row {
        let rates: LiveMeterRates
        let early: Bool
    }

    /// The account's newest own fit over time under `policy`, from its
    /// midnight daily fits and its 15-minute early fits (`fitEarly`):
    /// - shipped: the early fit runs only when the newest row is not a strong
    ///   daily fit and no tier rate covers the window; a strong one is upserted
    ///   as today's row;
    /// - option 1: it runs under a tier rate too, and a weak one with
    ///   `LiveMeter.minFitRise` of rise is upserted when a tier rate is there
    ///   to veto.
    static func ownTimeline(_ s: Acct, window w: String, t0: Date, horizon: TimeInterval, policy: Policy,
                            early: [P.Fit?], tierAt: (Date) -> LiveMeterRates?) -> [(at: Date, own: LiveMeterRates?)] {
        var events: [(at: Date, tick: Int?)] = []
        var mid = P.calendar.date(byAdding: .day, value: 1, to: P.calendar.startOfDay(for: t0))!
        while mid <= t0.addingTimeInterval(horizon) {
            events.append((mid, nil))
            mid = P.calendar.date(byAdding: .day, value: 1, to: mid)!
        }
        for n in 1..<early.count { events.append((t0.addingTimeInterval(Double(n) * tick), n)) }
        events.sort { $0.at < $1.at }
        var rows: [String: Row] = [:]
        var out: [(at: Date, own: LiveMeterRates?)] = [(t0, nil)]
        func newest() -> Row? { rows.keys.max().flatMap { rows[$0] } }
        for e in events {
            let day = TokenSample.formatDate(e.at, timeZone: tz)
            if let n = e.tick {
                if let nw = newest(), !nw.early, nw.rates.isStrong { continue }
                let tier = tierAt(e.at)
                if policy == .shipped, tier != nil { continue }
                guard let f = early[n] else { continue }
                let r = LiveMeterRates(modelRates: f.rates.modelRates, pooledRate: f.rates.pooledRate, fittedDay: day,
                                       r2: f.rates.r2, totalRise: f.rates.totalRise, activeHours: f.rates.activeHours,
                                       isEarly: true)
                if r.isStrong {
                    rows[day] = Row(rates: r, early: true)
                } else if policy == .option1, tier != nil, r.totalRise >= LiveMeter.minFitRise {
                    rows[day] = Row(rates: r, early: true)
                } else {
                    continue
                }
            } else {
                guard let f = P.fit(s, window: w, from: t0, end: e.at, asOf: e.at.addingTimeInterval(300), day: day),
                      f.active >= SpendMeterFitter.minActiveHours else { continue }
                rows[day] = Row(rates: f.rates, early: false)
            }
            out.append((e.at, newest()?.rates))
        }
        return out
    }

    static func ownAt(_ tl: [(at: Date, own: LiveMeterRates?)], _ t: Date) -> LiveMeterRates? {
        var lo = 0, hi = tl.count
        while lo < hi {
            let mid = (lo + hi) / 2
            if tl[mid].at <= t { lo = mid + 1 } else { hi = mid }
        }
        return lo > 0 ? tl[lo - 1].own : nil
    }

    /// `LiveMeterSource.rates`, for a young window.
    static func select(own: LiveMeterRates?, tier: LiveMeterRates?) -> LiveMeterRates? {
        if LiveMeterTierRates.ownFitEarned(own) { return own }
        guard LiveMeterTierRates.ownFitDefers(own, young: { true }), let tier else { return own }
        return LiveMeterTierRates.ownFitDisagrees(own, with: tier) ? own : tier
    }

    /// Option 2: the runaway guard's mirror. A live value that came in
    /// `lowBy` or more points under the next reading on `consecutive`
    /// readings in a row is dropped until its rates' day moves. Only for a
    /// value not on a mature own fit.
    struct LowGuard {
        let lowBy: Double
        let consecutive: Int
        var count = 0
        var day = ""
        var suspended: String?
        var trips = 0
        var firstTrip: Date?

        var name: String { String(format: "option 2: %.0f+ low ×%d", lowBy, consecutive) }

        func drops(_ rates: LiveMeterRates?) -> Bool {
            guard let rates, let suspended else { return false }
            return rates.fittedDay == suspended
        }

        mutating func judge(shown: Double?, rates: LiveMeterRates?, reading: Double, at: Date) {
            guard let rates, let shown, rates.basis != .own, !drops(rates) else { return }
            if rates.fittedDay != day { day = rates.fittedDay; count = 0 }
            if reading >= shown + lowBy {
                count += 1
                if count >= consecutive {
                    suspended = rates.fittedDay
                    count = 0
                    trips += 1
                    if firstTrip == nil { firstTrip = at }
                }
            } else {
                count = 0
            }
        }
    }

    static let guardSettings: [(Double, Int)] = [(2, 3), (2, 2), (3, 2), (3, 3)]

    /// Per scale, per policy: the busy moments' shortfall and the gate.
    final class SimTally {
        var starts = 0, tierStarts = 0
        var censored: [String: Int] = [:]
        var offTier: [String: [Double]] = [:]
        var tierDays: [Double] = []
        var tierDaysCensored = 0
        var tierShort: [Double] = []
        var shorts: [String: [Double]] = [:]
        var busy: [String: Int] = [:]
        var liveBusy: [String: Int] = [:]
        var tripped: [String: Int] = [:]
        var hoursToTrip: [String: [Double]] = [:]
        var lostBusy: [String: Int] = [:]
        var gate: [String: GateScore] = [:]
    }

    static let simRules: [Gate.Rule] = [Gate.shipped, Gate.above60(4), Gate.above60(4, hold: true), Gate.readingOnly]
    static let referenceName = "own 14-day fit (ref.)"

    /// How long 0.9.18 keeps a young window on the tier rate when no early
    /// fit runs under it: until a midnight's fit is earned (24 active
    /// hours), is weak with enough rise, or strong and out of the tier's
    /// spread. In days, at most 14.
    static func tierDays(_ s: Acct, window w: String, t0: Date, tier: LiveMeterRates) -> Double? {
        var mid = P.calendar.date(byAdding: .day, value: 1, to: P.calendar.startOfDay(for: t0))!
        while mid <= t0.addingTimeInterval(14 * 86_400) {
            let day = TokenSample.formatDate(mid, timeZone: tz)
            if let f = P.fit(s, window: w, from: t0, end: mid, asOf: mid.addingTimeInterval(300), day: day),
               f.active >= SpendMeterFitter.minActiveHours {
                if select(own: f.rates, tier: tier) != tier { return mid.timeIntervalSince(t0) / 86_400 }
            }
            mid = P.calendar.date(byAdding: .day, value: 1, to: mid)!
        }
        return nil
    }

    /// Replays one start under every policy at one scale.
    static func simulate(_ s: Acct, window w: String, t0: Date, horizon: TimeInterval, accounts: [Acct],
                         side: Side?, tally: SimTally, samples: inout [Sample], keyPrefix: String) {
        guard let k = s.readings[w], let times = s.times[w] else { return }
        let ticks = Int(horizon / tick)
        var early: [P.Fit?] = [nil]
        for n in 1...ticks {
            let t = t0.addingTimeInterval(Double(n) * tick)
            let f = P.fit(s, window: w, from: t0, end: t, asOf: t)
            early.append(f.flatMap { $0.active >= SpendMeterFitter.minActiveHours ? $0 : nil })
        }
        let tierAt: (Date) -> LiveMeterRates? = { tierRate(s, window: w, at: $0, accounts: accounts) }
        let tl = Policy.allCases.map { ownTimeline(s, window: w, t0: t0, horizon: horizon, policy: $0, early: early, tierAt: tierAt) }
        func rates(_ p: Policy, _ t: Date) -> LiveMeterRates? { select(own: ownAt(tl[p.rawValue], t), tier: tierAt(t)) }
        // What the account's own 14-day fit, on the same readings, would show:
        // the reference for what the meter can be known to do.
        func reference(_ t: Date) -> LiveMeterRates? { ownMature(s, window: w, day: t) }

        tally.starts += 1
        let onTierAtStart = rates(.shipped, t0)?.isTierRate == true
        if onTierAtStart {
            tally.tierStarts += 1
            if let tier = tierAt(t0) {
                if let d = tierDays(s, window: w, t0: t0, tier: tier) { tally.tierDays.append(d) } else {
                    tally.tierDays.append(14)
                    tally.tierDaysCensored += 1
                }
            }
        }
        var guards = guardSettings.map { LowGuard(lowBy: $0.0, consecutive: $0.1) }
        let names = ["0.9.18", "option 1", referenceName] + guards.map(\.name)
        var leftTier: [String: Date] = [:]
        let lo = P.lowerBound(times, t0), hi = P.upperBound(times, t0.addingTimeInterval(horizon))
        guard lo < hi else { return }
        for i in lo..<hi {
            let m = k[i]
            let rShip = rates(.shipped, m.at), rOpt = rates(.option1, m.at), rRef = reference(m.at)
            // The values shown just before this reading.
            var vShip: Double?, vOpt: Double?, vRef: Double?
            if i > lo {
                vShip = liveAt(s, window: w, index: i - 1, at: m.at, from: t0, rates: rShip)
                vOpt = rOpt == rShip ? vShip : liveAt(s, window: w, index: i - 1, at: m.at, from: t0, rates: rOpt)
                vRef = liveAt(s, window: w, index: i - 1, at: m.at, from: .distantPast, rates: rRef)
            }
            // When each policy stops showing a value on the tier rate.
            if onTierAtStart {
                var onTier: [Bool] = [rShip?.isTierRate == true, rOpt?.isTierRate == true, false]
                for g in guards { onTier.append(rShip?.isTierRate == true && !g.drops(rShip)) }
                for (n, name) in names.enumerated() where leftTier[name] == nil && !onTier[n] { leftTier[name] = m.at }
            }
            if i > lo, P.scorable(s, window: w, readings: k, index: i, from: t0) {
                let burn = gateBurn(k, times, upTo: i - 1, now: m.at, duration: PaceMath.windowDuration(for: w)!, from: t0)
                var vals: [Double?] = [vShip, vOpt, vRef]
                for g in guards { vals.append(g.drops(rShip) ? nil : vShip) }
                for (n, v) in vals.enumerated() {
                    tally.busy[names[n], default: 0] += 1
                    guard let v else {
                        if n >= 3, vShip != nil { tally.lostBusy[names[n], default: 0] += 1 }
                        continue
                    }
                    tally.liveBusy[names[n], default: 0] += 1
                    tally.shorts[names[n], default: []].append(m.percent - v)
                }
                if let v = vShip, rShip?.isTierRate == true { tally.tierShort.append(m.percent - v) }
                if let v = vShip, let r = rShip {
                    let c = side.map { context(s, $0, at: m.at) }
                    samples.append(Sample(key: keyPrefix, at: m.at, short: m.percent - v, burn: burn,
                                          age: m.at.timeIntervalSince(k[i - 1].at), basis: r.basis,
                                          ownShort: vRef.map { m.percent - $0 }, cw: c?.cw, sinceSwitch: c?.sinceSwitch))
                }
            }
            // Option 2 judges the reading against the value shown before it.
            for g in guards.indices { guards[g].judge(shown: vShip, rates: rShip, reading: m.percent, at: m.at) }
            // The gate until the next reading.
            for mm in minutes(s, side, j: i, window: w, from: t0, until: t0.addingTimeInterval(horizon)) {
                var live: [(Double, LiveMeterBasis)?] = []
                if mm.near {
                    let rs = rates(.shipped, mm.t), ro = rates(.option1, mm.t), rr = reference(mm.t)
                    var a: (Double, LiveMeterBasis)?
                    if let rs, let v = liveAt(s, window: w, index: i, at: mm.t, from: t0, rates: rs) { a = (v, rs.basis) }
                    var b: (Double, LiveMeterBasis)? = a
                    if ro != rs {
                        b = nil
                        if let ro, let v = liveAt(s, window: w, index: i, at: mm.t, from: t0, rates: ro) { b = (v, ro.basis) }
                    }
                    var c: (Double, LiveMeterBasis)?
                    if let rr, let v = liveAt(s, window: w, index: i, at: mm.t, from: .distantPast, rates: rr) { c = (v, rr.basis) }
                    live = [a, b, c]
                    for g in guards { live.append(g.drops(rs) ? nil : a) }
                } else {
                    live = [(Double, LiveMeterBasis)?](repeating: nil, count: names.count)
                }
                let base = verdict(simRules[0], live: live[0], mm).go
                for (n, name) in names.enumerated() {
                    for rule in simRules where !(rule.ignoresLive && n > 0) {
                        let v = verdict(rule, live: live[n], mm)
                        tally.gate["\(name) · \(rule.name)", default: GateScore()].add(go: v.go, baseGo: base, mm, life: v.life)
                    }
                }
            }
        }
        if onTierAtStart {
            for name in names where name != referenceName {
                if let t = leftTier[name] { tally.offTier[name, default: []].append(t.timeIntervalSince(t0) / 3600) } else {
                    tally.offTier[name, default: []].append(horizon / 3600)
                    tally.censored[name, default: 0] += 1
                }
            }
        }
        for (n, g) in guards.enumerated() where g.trips > 0 {
            tally.tripped[names[n + 3], default: 0] += 1
            if let t = g.firstTrip { tally.hoursToTrip[names[n + 3], default: []].append(t.timeIntervalSince(t0) / 3600) }
        }
    }

    static func usedElsewhere(window w: String, accounts: [Acct], side: [String: Side]) -> [String: [Sample]] {
        let started = Date()
        var out: [String: [Sample]] = [:]
        let names = ["0.9.18", "option 1", referenceName] + guardSettings.map { LowGuard(lowBy: $0.0, consecutive: $0.1).name }
        let newest = accounts.compactMap { $0.times[w]?.last }.max() ?? Date()
        // A random busy reading a day, on every login with a history.
        for f in scales {
            let tally = SimTally()
            var samples: [Sample] = []
            for a in accounts {
                guard let k = a.readings[w], k.count > 2 else { continue }
                // Not the logins new to this store: they are replayed as they were, below.
                if k[0].at > newest.addingTimeInterval(-7 * 86_400) { continue }
                let s = scaled(a, by: f)
                for t0 in starts(a, window: w, every: 86_400, random: true) {
                    simulate(s, window: w, t0: t0, horizon: simHorizon, accounts: accounts, side: side[a.id],
                             tally: tally, samples: &samples, keyPrefix: tag(a))
                }
            }
            out[String(format: "sim ×%.1f", f)] = samples
            printSim(window: w, title: String(format: "readings ×%.1f, as new from a random busy reading a day", f),
                     tally: tally, names: names)
        }
        // The logins that really are new to this store, from their first reading.
        let tally = SimTally()
        var samples: [Sample] = []
        for a in accounts {
            guard let k = a.readings[w], k.count > 2, k[0].at > newest.addingTimeInterval(-7 * 86_400) else { continue }
            let horizon = min(14 * 86_400, k.last!.at.timeIntervalSince(k[0].at) + 60)
            simulate(a, window: w, t0: k[0].at, horizon: horizon, accounts: accounts, side: side[a.id],
                     tally: tally, samples: &samples, keyPrefix: tag(a))
            let bases = Dictionary(grouping: samples.filter { $0.key == tag(a) }, by: \.basis.rawValue)
                .map { String(format: "%@ n %d mean %.2f", $0.key, $0.value.count, mean($0.value.map(\.short))) }
                .sorted().joined(separator: "; ")
            print(String(format: "    real new login %@: %.1f days of readings · busy moments by basis: %@", tag(a),
                         horizon / 86_400, bases))
        }
        out["sim real new"] = samples
        printSim(window: w, title: "the logins new to this store, as they were", tally: tally, names: names)
        print(String(format: "    (%.0f s)", Date().timeIntervalSince(started)))
        return out
    }

    static func printSim(window w: String, title: String, tally: SimTally, names: [String]) {
        print("\n=== \(w) · \(title): \(tally.starts) starts, \(tally.tierStarts) on a tier rate at the start")
        if !tally.tierDays.isEmpty {
            print(String(format: "    days 0.9.18 keeps the tier rate (no early fit under it; midnight fits to 14 days): median %.1f, p90 %.1f, past 14 days %d of %d",
                         q(tally.tierDays, 0.5), q(tally.tierDays, 0.9), tally.tierDaysCensored, tally.tierDays.count))
        }
        for name in names {
            guard let h = tally.offTier[name], !h.isEmpty else { continue }
            print(String(format: "    hours until %@ stops showing a tier value: median %.1f, p90 %.1f, still at %.0f h in %d of %d",
                         name, q(h, 0.5), q(h, 0.9), simHorizon / 3600, tally.censored[name] ?? 0, h.count))
        }
        if tally.tierShort.count >= 20 {
            let x = tally.tierShort
            print(String(format: "    busy moments on the tier rate: n %d · shortfall mean %.2f, p50 %.0f, p95 %.0f, p99 %.0f, 3+ short %.1f%%",
                         x.count, mean(x), q(x, 0.5), q(x, 0.95), q(x, 0.99), 100 * Double(x.filter { $0 >= 3 }.count) / Double(x.count)))
        }
        for name in names {
            let busy = tally.busy[name] ?? 0
            let live = tally.liveBusy[name] ?? 0
            let x = tally.shorts[name] ?? []
            var line = "      " + name.padding(toLength: 22, withPad: " ", startingAt: 0)
            line += String(format: " live at %5.1f%% of %d busy moments", busy > 0 ? 100 * Double(live) / Double(busy) : 0, busy)
            if x.count >= 20 {
                line += String(format: " · shortfall mean %.2f p95 %.0f p99 %.0f, 3+ short %.1f%%", mean(x), q(x, 0.95), q(x, 0.99),
                               100 * Double(x.filter { $0 >= 3 }.count) / Double(x.count))
            }
            if let t = tally.tripped[name] {
                let h = tally.hoursToTrip[name] ?? []
                line += String(format: " · tripped in %d of %d starts (first after a median %.1f h), %d live busy moments dropped",
                               t, tally.starts, h.isEmpty ? .nan : q(h, 0.5), tally.lostBusy[name] ?? 0)
            }
            print(line)
        }
        print("    gate:")
        for name in names {
            for rule in simRules {
                guard let g = tally.gate["\(name) · \(rule.name)"] else { continue }
                print("      \((name + " · " + rule.name).padding(toLength: 52, withPad: " ", startingAt: 0)) \(g.line)")
            }
        }
    }
}
