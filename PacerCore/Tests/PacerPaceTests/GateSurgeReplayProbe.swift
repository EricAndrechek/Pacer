import Foundation
import Testing
import PacerCore
@testable import PacerPace

/// The gate's stop margin replayed on a copy of a real store's readings
/// (#614): the half-hour burn alone (the rule before) against the faster of
/// it and the last 10 minutes (`RecentBurn.shortTermPercentPerHour`). Opt-in,
/// and reads a CSV export, never the store:
///
///     cp -c <App Group>/pacer.sqlite{,-wal,-shm} /tmp/surge/
///     sqlite3 -csv -noheader /tmp/surge/pacer.sqlite "SELECT ZACCOUNTID, ZWINDOW,
///         ZSAMPLEDAT + 978307200, ZUSEDPERCENTAGE,
///         COALESCE(ZRESETSAT + 978307200, '') FROM ZRATELIMITSAMPLE" > /tmp/surge/readings.csv
///     PACER_SURGE_REPLAY=/tmp/surge/readings.csv make test FILTER=GateSurgeReplay
///
/// A gate is replayed at every reading and then every minute until the next
/// one (`sampleAge` growing, as a gate between polls sees it), on the reading
/// path (`safeLimit` of a reading, no live value: the replay has no spend
/// fits). Each moment is a GO or a PAUSE under each rule, scored by what the
/// readings did next, inside the moment's cycle:
///
/// - **next reading**: a GO whose next reading is 100%, so the hard limit
///   came before Pacer could see it;
/// - **its own life**: a GO followed by 100% within the life the gate gave it
///   (`goLife`: its expiry, at least a minute, at most 15);
/// - **one step**: a GO followed by 100% within 5 or 10 minutes, the length
///   of one agent step that runs past its GO;
/// - **extra pauses**: moments the new rule pauses and the old did not, and
///   how many of those were followed by 100% within 10 minutes anyway.
///
/// Weekly windows are scored too, one moment every 10 minutes, for the
/// pauses the short rate adds where the half hour already reads the climb.
@Suite("Gate surge replay probe", .enabled(if: ProcessInfo.processInfo.environment["PACER_SURGE_REPLAY"] != nil))
struct GateSurgeReplayProbe {

    struct Series {
        let window: String
        let duration: TimeInterval
        var readings: [RecentBurn.Reading]
    }

    static func load(_ path: String) throws -> [Series] {
        let text = try String(contentsOfFile: path, encoding: .utf8)
        var byKey: [String: Series] = [:]
        for line in text.split(whereSeparator: \.isNewline) {
            let f = line.split(separator: ",", omittingEmptySubsequences: false).map(String.init)
            guard f.count >= 5, let at = Double(f[2]), let percent = Double(f[3]) else { continue }
            let duration: TimeInterval
            switch f[1] {
            case RateLimitWindowName.fiveHour: duration = 5 * 3600
            case RateLimitWindowName.sevenDay: duration = 7 * 86400
            default: continue
            }
            let reading = RecentBurn.Reading(at: Date(timeIntervalSince1970: at), percent: percent,
                                             resetsAt: Double(f[4]).map(Date.init(timeIntervalSince1970:)))
            byKey["\(f[0])|\(f[1])", default: Series(window: f[1], duration: duration, readings: [])]
                .readings.append(reading)
        }
        return byKey.keys.sorted().compactMap { key in
            guard var s = byKey[key] else { return nil }
            s.readings.sort { ($0.at, $0.percent) < ($1.at, $1.percent) }
            return s
        }
    }

    /// First index whose reading is at or after `t`.
    static func lowerBound(_ times: [Date], _ t: Date) -> Int {
        var lo = 0, hi = times.count
        while lo < hi { let mid = (lo + hi) / 2; if times[mid] < t { lo = mid + 1 } else { hi = mid } }
        return lo
    }

    struct Verdict {
        let go: Bool
        let life: TimeInterval
        let limit: Int
    }

    static func judge(_ newest: RecentBurn.Reading, window: String, at t: Date,
                      recent: Double?, short: Double?) -> Verdict {
        let row = PaceRow(
            account: "acct-0001", identity: window, label: PaceRules.label(forIdentity: window), model: "",
            percent: newest.percent,
            resetsIn: newest.resetsAt.map { String(Int($0.timeIntervalSince(t).rounded(.down))) },
            hitEta: nil, burn: nil, willHit: "0",
            recentBurn: recent.map { String($0) },
            sampleAge: String(Int(t.timeIntervalSince(newest.at).rounded(.down))),
            shortBurn: short.map { String($0) })
        let trip = PaceRules.evaluate([row], cap: .safe, horizon: 0)
        let life = PaceRules.goLife(PaceRules.goExpiry([row], cap: .safe, horizon: 0), maxAge: 900)
        return Verdict(go: trip == nil, life: life, limit: PaceRules.safeLimit(row))
    }

    struct Score {
        var moments = 0, goes = 0, missNext = 0, missLife = 0, miss5 = 0, miss10 = 0

        mutating func add(_ v: Verdict, nextFull: Bool, fullWithin: (TimeInterval) -> Bool) {
            moments += 1
            guard v.go else { return }
            goes += 1
            if nextFull { missNext += 1 }
            if fullWithin(v.life) { missLife += 1 }
            if fullWithin(300) { miss5 += 1 }
            if fullWithin(600) { miss10 += 1 }
        }

        var line: String {
            "moments \(moments) · GO \(goes) · GO then 100%: before the next reading \(missNext), "
                + "within its own life \(missLife), within 5 min \(miss5), within 10 min \(miss10)"
        }
    }

    @Test func replaysTheStopMargin() throws {
        let series = try Self.load(ProcessInfo.processInfo.environment["PACER_SURGE_REPLAY"]!)
        try #require(!series.isEmpty)
        for window in [RateLimitWindowName.fiveHour, RateLimitWindowName.sevenDay] {
            var old = Score(), new = Score()
            var extra = 0, extraJustified = 0, fewer = 0, shortFaster = 0, shortSeen = 0
            var stops: [String] = []
            // A gate every minute between readings on the 5-hour window; one
            // every 10 minutes on a weekly one, whose rate reads 16.8 hours.
            let weekly = window == RateLimitWindowName.sevenDay
            for s in series where s.window == window {
                let times = s.readings.map(\.at)
                let reach = RecentBurn.lookbackLimit(duration: s.duration)
                var moments: [(Date, Int)] = []
                if weekly {
                    guard let first = times.first, let last = times.last else { continue }
                    var t = first
                    while t <= last {
                        let i = Self.lowerBound(times, t.addingTimeInterval(0.001)) - 1
                        if i >= 0, t.timeIntervalSince(times[i]) < 900 { moments.append((t, i)) }
                        t = t.addingTimeInterval(600)
                    }
                } else {
                    for i in times.indices {
                        let end = i + 1 < times.count ? times[i + 1] : times[i].addingTimeInterval(60)
                        var t = times[i]
                        while t < end, t.timeIntervalSince(times[i]) < 900 {
                            moments.append((t, i))
                            t = t.addingTimeInterval(60)
                        }
                    }
                }
                // Per cycle: the first reading the new and the old rule pause
                // at below 100%, and the minutes from it to the first 100%.
                var cycleReset: Date?
                var oldStop: (Double, Date)?, newStop: (Double, Date)?
                func closeCycle(fullAt: Date?) {
                    guard let fullAt, cycleReset != nil else { return }
                    func text(_ stop: (Double, Date)?) -> String {
                        guard let stop else { return "never" }
                        return String(format: "%.0f%% (%.1f min before 100%%)", stop.0,
                                      fullAt.timeIntervalSince(stop.1) / 60)
                    }
                    stops.append("old stops at \(text(oldStop)), new at \(text(newStop))")
                }
                var fullAt: Date?
                for (t, i) in moments {
                    let newest = s.readings[i]
                    if !weekly, cycleReset.map({ r in newest.resetsAt.map {
                        !RateLimitCycle.contains(sampleReset: $0, resets: r, duration: s.duration)
                    } ?? false }) ?? true {
                        closeCycle(fullAt: fullAt)
                        cycleReset = newest.resetsAt
                        oldStop = nil; newStop = nil; fullAt = nil
                    }
                    if fullAt == nil, newest.percent >= 100 { fullAt = newest.at }
                    let lo = Self.lowerBound(times, t.addingTimeInterval(-reach))
                    let known = Array(s.readings[lo...i])
                    let recent = RecentBurn.percentPerHour(readings: known, now: t, duration: s.duration)
                    let short = RecentBurn.shortTermPercentPerHour(readings: known, now: t, duration: s.duration)
                    if short != nil { shortSeen += 1 }
                    if let short, short > (recent ?? 0) { shortFaster += 1 }
                    let vOld = Self.judge(newest, window: window, at: t, recent: recent, short: nil)
                    let vNew = Self.judge(newest, window: window, at: t, recent: recent, short: short)
                    // What the readings did next, inside this cycle.
                    let cycleEnd = newest.resetsAt ?? .distantFuture
                    let nextFull = i + 1 < s.readings.count && s.readings[i + 1].percent >= 100
                        && s.readings[i + 1].at < cycleEnd
                    func fullWithin(_ span: TimeInterval) -> Bool {
                        var j = i + 1
                        while j < s.readings.count, s.readings[j].at <= t.addingTimeInterval(span),
                              s.readings[j].at < cycleEnd {
                            if s.readings[j].percent >= 100 { return true }
                            j += 1
                        }
                        return false
                    }
                    old.add(vOld, nextFull: nextFull, fullWithin: fullWithin)
                    new.add(vNew, nextFull: nextFull, fullWithin: fullWithin)
                    if vOld.go, !vNew.go {
                        extra += 1
                        if fullWithin(600) { extraJustified += 1 }
                    }
                    if !vOld.go, vNew.go { fewer += 1 }
                    if t == newest.at, newest.percent < 100 {
                        if !vOld.go, oldStop == nil { oldStop = (newest.percent, t) }
                        if !vNew.go, newStop == nil { newStop = (newest.percent, t) }
                    }
                }
                closeCycle(fullAt: fullAt)
            }
            print("[surge replay] \(window)")
            print("  old (half hour):        \(old.line)")
            print("  new (faster of the two): \(new.line)")
            print("  extra pauses \(extra) (\(extraJustified) followed by 100% within 10 min), fewer pauses \(fewer); short rate resolved at \(shortSeen) moments, faster than the half hour at \(shortFaster)")
            for (n, stop) in stops.enumerated() { print("  cycle \(n + 1): \(stop)") }
            #expect(fewer == 0, "the faster rate never pads less")
            #expect(new.missNext <= old.missNext)
        }
    }
}
