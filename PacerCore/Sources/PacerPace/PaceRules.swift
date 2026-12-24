import Foundation
import PacerCore

/// One rate-limit window of one account, as `pace.sh` held it in its row
/// format: the parsed percentage, and the other fields as Pacer wrote them
/// (nil where `pace.sh` wrote `null`).
struct PaceRow: Equatable, Sendable {
    let account: String
    let identity: String
    let label: String
    /// The model a per-model cap names; empty for an account-wide window.
    let model: String
    let percent: Double
    let resetsIn: String?
    let hitEta: String?
    let burn: String?
    /// `1` when the forecast says this window fills before it resets.
    let willHit: String
    let recentBurn: String?
    let sampleAge: String?
    /// The last reading, when `percent` is Pacer's live value instead
    /// (#318): the reading plus the points the API spend since it adds.
    /// Nil when `percent` is the reading itself.
    var reading: Double? = nil
    /// How old the live value was when served, in seconds, as Pacer wrote it.
    var liveAge: String? = nil
    /// The live value as Pacer shows it (#318), when it is an estimate: to
    /// one decimal, whole part `percent`. Nil when it is the reading.
    var estimate: Double? = nil
    /// How long the window has been read without a gap, in seconds, as Pacer
    /// wrote it (#427). Nil from a Pacer that does not serve it.
    var coverage: String? = nil
    /// The climb over the last 10 minutes of readings, in points per hour
    /// (#614), as Pacer wrote it. Nil when they did not resolve one, and from
    /// a Pacer that does not serve it.
    var shortBurn: String? = nil
    /// What the live value's rates rest on (#613): `own`, `young`, `early` or
    /// `tier`, as Pacer wrote it. Nil when `percent` is the reading, and from
    /// a Pacer that does not serve it.
    var liveBasis: String? = nil

    /// The number is Pacer's estimate, not Anthropic's reading.
    var isEstimate: Bool { estimate != nil }

    /// `percent` is the live value, not the reading.
    var isLive: Bool { reading != nil }
    /// The last reading, live or not.
    var readingPercent: Double { reading ?? percent }

    /// The percentage as awk printed it: `95`, `41.5`, `33.3333`.
    var percentText: String { PaceFormat.awkNumber(percent) }
    var resetSeconds: Int? { resetsIn.flatMap(PaceFormat.integer) }
}

/// The rules `pace.sh` applied to those rows, one function each, so the
/// report's marker, the gate's verdict and `json`'s `binds` cannot disagree.
enum PaceRules {

    /// `five_hour` → `5h`; `weekly_scoped|Fable|` → `Fable`; a surface, or the
    /// kind, when no model is named.
    static func label(forIdentity id: String) -> String {
        if id == "five_hour" { return "5h" }
        if id == "seven_day" { return "7d" }
        let model = model(forIdentity: id)
        if !model.isEmpty { return model }
        let parts = id.split(separator: "|", omittingEmptySubsequences: false).map(String.init)
        if parts.count >= 3, !parts[2].isEmpty { return parts[2] }
        return parts.first ?? id
    }

    static func model(forIdentity id: String) -> String {
        if id == "five_hour" || id == "seven_day" { return "" }
        let parts = id.split(separator: "|", omittingEmptySubsequences: false)
        return parts.count >= 2 ? String(parts[1]) : ""
    }

    /// `--window`: a case-insensitive substring of the label or the identity.
    static func selected(_ rows: [PaceRow], window: String) -> [PaceRow] {
        rows.filter { watches(label: $0.label, identity: $0.identity, window: window) }
    }

    static func watches(label: String, identity: String, window: String) -> Bool {
        let sel = window.lowercased()
        if sel.isEmpty || sel == "all" { return true }
        return label.lowercased().contains(sel) || identity.lowercased().contains(sel)
    }

    /// Stands for "which model I am is not knowable here". Only windows that
    /// name no model bind it.
    static let ambiguousModel = "__ambiguous__"

    static func normalized(_ v: String) -> String {
        String(v.lowercased().unicodeScalars.filter {
            ("a"..."z").contains($0) || ("0"..."9").contains($0)
        }.map(Character.init))
    }

    /// Whether a window naming `windowModel` constrains work run as `wanted`.
    /// Account-wide windows bind everything; names match loosely, because the
    /// server says "Fable" where a caller says `claude-fable-5-1`.
    static func binds(windowModel: String, wanted: String) -> Bool {
        let m = normalized(windowModel)
        if wanted == ambiguousModel { return m.isEmpty }
        let want = normalized(wanted)
        if want.isEmpty || want == "all" || m.isEmpty { return true }
        return m.contains(want) || want.contains(m)
    }

    static func binding(_ rows: [PaceRow], window: String, model: String) -> [PaceRow] {
        selected(rows, window: window).filter { binds(windowModel: $0.model, wanted: model) }
    }

    /// The longest a reading can go unrefreshed: Pacer polls each token at most
    /// every 5 minutes.
    static let pollWorst = 300.0

    /// The climb a window is making, in points per hour: the measured
    /// half-hour rate, else the engine's smoothed slope, or the climb over the
    /// last 10 minutes of readings when that is faster (#614). Nil when Pacer
    /// reported none of them. The safe limit, a GO's expiry and a resume's
    /// headroom all read it, so they cannot disagree about how fast a window
    /// fills.
    ///
    /// The half hour lags a surge. On 2026-12-09 a dozen sessions on one
    /// login took its 5-hour window from 73% to 100% in 16 minutes: at 88% the
    /// half hour read about 76%/h and the last seven minutes 134%/h, so the
    /// gate padded for the slower rate, said GO at 88 and 91, and the sessions
    /// ran into the hard limit mid-step. The faster of the two pulls the stop
    /// point down within a reading or two of a surge starting, and since a
    /// lull only lowers the short rate, it never lifts the stop point above
    /// what the half hour allows.
    static func burnRate(_ row: PaceRow) -> Double? {
        func number(_ text: String?) -> Double? {
            guard let text, !text.isEmpty else { return nil }
            return PaceFormat.number(text)
        }
        let measured = number(row.recentBurn) ?? number(row.burn)
        guard let short = number(row.shortBurn) else { return measured }
        return max(measured ?? short, short)
    }

    /// The safe limit for one window. 98 with no burn measured.
    ///
    /// On a reading: 100% minus how far usage can climb before a fresher
    /// reading arrives — the burn (`burnRate`, which follows a surge) times
    /// (the reading's age plus one worst-case poll), at least 1 point.
    ///
    /// On a live value (#318): 100% minus how far the live value can sit
    /// under the real meter — its own error at this burn (`livePadding`,
    /// which from `unprovenBurn` grows with the burn), plus the burn over
    /// however much older than `liveAgeCovered` the live value is, at least 1
    /// point. The live value already counts the climb since the reading, so
    /// padding for that too would count it twice.
    static func safeLimit(_ row: PaceRow) -> Int {
        guard let b = burnRate(row) else { return 98 }
        var m: Double
        if row.isLive {
            let age = row.liveAge.flatMap { $0.isEmpty ? nil : PaceFormat.number($0) } ?? 0
            m = Double(livePadding(burn: b) + basisPadding(row.liveBasis))
                + max(0, b) * max(0, age - liveAgeCovered) / 3600
            // From `unprovenBurn`, a value not resting on a mature own fit is
            // never trusted further than the reading alone would be: the gate
            // stops at the lower of the two. Before #613 these windows showed
            // no live value and padded by the reading rule, so this is never
            // looser than that. Kept beside #631's burn-proportional padding:
            // in #633's replay a tier rate borrowed by a login whose meter also
            // climbs on use elsewhere (readings ×2–3) still let through 11–12
            // more wrong GOs than the reading rule, and the early-fit veto
            // recovered at most 3 of them.
            if basisPadding(row.liveBasis) > 0, b >= unprovenBurn {
                m = max(m, readingMargin(row, burn: b))
            }
        } else {
            m = readingMargin(row, burn: b)
        }
        if m < 1 { m = 1 }
        let points = m == m.rounded(.towardZero) ? Int(m) : Int(m) + 1
        // Never under 50: a big jump between two readings made the burn so
        // high that the limit went below zero and an empty window paused.
        // `--cap` and `--margin` can still go lower.
        return max(50, 100 - points)
    }

    /// How far usage can climb before a fresher reading arrives: the burn
    /// times (the reading's age plus one worst-case poll).
    static func readingMargin(_ row: PaceRow, burn b: Double) -> Double {
        let age = row.sampleAge.flatMap { $0.isEmpty ? nil : PaceFormat.number($0) } ?? pollWorst
        return max(0, b) * (age + pollWorst) / 3600
    }

    /// The burn from which the live padding grows with the burn
    /// (`livePadding`, #631), and a live value not resting on a mature own fit
    /// is held to the reading rule as well (`safeLimit`): the band where every
    /// basis's replayed error outran a fixed padding (`basisPadding`).
    static let unprovenBurn = 60.0

    /// Minutes of burn the live padding covers from `unprovenBurn` (#631):
    /// above 80%/h even a mature own fit's p95 shortfall was about four
    /// minutes of burn (`livePadding`).
    static let surgeMinutes = 4.0

    /// The oldest reading a live value is judged on. Past it the gate goes
    /// back to the reading and the old padding: the replay below measured the
    /// live value's error on readings up to 15 minutes apart (one login polls
    /// every 5 minutes while active, 10 idle), and at 30 minutes apart its
    /// p95 had doubled. A reading that old means the poller is failing, and
    /// the old rule pads for exactly that.
    static let liveMaxReadingAge = 900.0

    /// How old a live value the padding already allows for. The API rebuilds
    /// it on every scan cycle and at least every 15 s; replayed with the live
    /// value built 15 s and 60 s before the moment it was scored at, every
    /// band's p95 stayed inside its padding. A snapshot older than that (a
    /// stalled refresher, #191) pads for the climb beyond it.
    static let liveAgeCovered = 60.0

    /// Points the live value may sit under the real meter, by burn: the p95
    /// of (real reading − live value) in a one-login replay of the owner's
    /// store (`LiveMeterProbe`, 09-18 → 10-23, 5-hour window, readings
    /// thinned to one per 5, 10 and 15 minutes and scored against the ones
    /// thinned away), taking each band's worst cadence. Burn is what the
    /// gate sees: the half-hour climb of the kept readings.
    ///
    ///     burn          5 min   10 min   15 min   → padding
    ///     under 20/h      1       0        1          1
    ///     20–40/h         1       2        2          2
    ///     40–60/h         2       2        2          2
    ///     60+/h           2       2        3          3
    ///
    /// Built 15 s or 60 s before the moment it was scored at, as a snapshot
    /// that old shows it, every 5-minute band's p95 stayed at 0–2.
    ///
    /// Re-measured with the shipped estimator (`LiveMeter.estimate`: the
    /// carry, the lag guard, the weak-fit rule; whole points, as the gate
    /// judges) on a copy of the store through 10-23, every reading Pacer
    /// holds, against the bare floor on the same copy (p95, then p99):
    ///
    ///     burn          5 min      10 min     15 min     floor's p95 (5/10/15)
    ///     under 20/h    0 (1)      0 (1)      0 (1)      0 / 0 / 1
    ///     20–40/h       1 (2)      2 (2)      2 (3)      1 / 2 / 2
    ///     40–60/h       1 (2)      1 (2)      2 (3)      2 / 2 / 2
    ///     60+/h         1 (1.4)    1 (2)      2 (4.0)    1 / 2 / 3     n 66 / 49 / 104
    ///
    /// No band is worse, so the padding stands. The 60+ band's worst p95
    /// fell from 3 to 2, but it rests on 49–104 moments, its 15-minute p99
    /// is 4, and 60 s of snapshot age took its 5-minute p95 to 2: it keeps 3.
    /// The estimate now runs above the reading more often (20+/h: 5.2% of
    /// 5-minute moments against 2.2% floored), which errs toward pausing.
    ///
    /// The reading alone, at 5 minutes, was 4 points behind at p95 above
    /// 40/h; the old rule padded 5 points for a 2½-minute-old reading at
    /// 40/h, and stopped there at 95%. This stops at 98%.
    ///
    /// **From `unprovenBurn`, `surgeMinutes` of burn (#631).** The 60+ band
    /// above held 49–104 moments, most of them just over 60/h. Replayed with
    /// more of them (`LiveMeterGateBandProbe`: five-hour window, six logins,
    /// readings since 2026-05-25 thinned to one per 5 minutes; the burn the
    /// gate sees, the faster of the half-hour and 10-minute climb), the
    /// shortfall's p95 grows with the burn whatever the rates rest on, at
    /// about four minutes of burn:
    ///
    ///     burn          own mature   early fit   young fit   → padding: was   now
    ///     60–80/h           3            3           5                  3     4–6
    ///     80–120/h          6            5           8                  3     6–8
    ///     120+/h            9           11           9                  3     8 and up
    ///                   n 113 / 73 / 27 own-fit moments
    ///
    /// A fixed 3 points let 3–44% of busy moments in those bands come in over
    /// the padding; four minutes of burn held it to 0–4%. #614's gate replay
    /// (a verdict every minute between readings, a GO counted wrong when the
    /// next reading was 100, a STOP extra when no reading reached 100 within
    /// 10 minutes), every login on its own fit, about 400,000 minutes:
    ///
    ///     rule                                          wrong-GO minutes   extra STOP minutes
    ///     0.9.18: 3 points from 60/h                    40 (8 events)      —
    ///     from 60/h, max(3, 4 min of burn), +1 not own  30 (8 events)      +38
    ///     the same with 5 minutes                       24                 +67
    ///     the reading rule throughout                   15                 +302
    ///
    /// Four minutes: a quarter of the wrong-GO minutes for 38 more minutes
    /// stopped; five bought six minutes more for another 29. The basis point
    /// (`basisPadding`) and the reading-rule hold for any basis but `own`
    /// (`safeLimit`) stay on top. At 60/h four minutes is already 4 points, so
    /// the 3 never binds; it is the floor the band was measured to, kept so a
    /// shorter `surgeMinutes` cannot take the padding under it. Below
    /// `unprovenBurn` nothing changed.
    ///
    /// **3 points from 20/h (2026-12-23).** The core's estimate, replayed on
    /// the owner's store through 2026-12-23 (`core/docs/live-estimate.md`,
    /// "The replay"), was a point over this padding from 40 to 60%/h: the
    /// next reading was 3 points over it 95 times in 100, on 439 moments of
    /// October's short window. The estimate that ships was a point over it
    /// from 20 to 40%/h too (2,565 moments), so 3 from 20/h until it is as
    /// near as the replayed prototype. The owner took both points.
    static func livePadding(burn: Double) -> Int {
        if burn >= unprovenBurn { return max(3, Int((burn * surgeMinutes / 60).rounded(.up))) }
        if burn >= 20 { return 3 }
        return 1
    }

    /// One more point for a live value whose rates are not the account's own
    /// mature fit (#613): a young or early fit of its own, or its plan tier's
    /// rate. `livePadding` was calibrated on mature fits, and these bases'
    /// error by burn band was never measured to the same standard. None for
    /// `own`, and none when Pacer did not say (a Pacer from before the basis,
    /// whose live values rested on fits of 24 observed hours or more); any
    /// word this build does not know counts as not `own`.
    ///
    /// Measured since on a copy of the owner's store (`LiveMeterEarlyFitProbe`,
    /// five-hour window, every login replayed as if new, live moments only):
    /// the shortfall (reading − live value) p95 by the gate's burn band, beside
    /// the account's own 14-day fit on the same moments, padding in brackets:
    ///
    ///     burn          early fit    first-day fit   tier rate   own fit   (pad)
    ///     under 20/h    1            1               1           1         (1)
    ///     20–40/h       2            2               2           2         (2)
    ///     40–60/h       3            3               2           2         (2)
    ///     60+/h         6            8               2           2–8       (3)
    ///                   n 344 / 109 above 40/h for the early fit, 119 / 45 for the first day's
    ///
    /// An early or first-day fit runs a point past the padding at 40–60/h,
    /// where the own fit does not, so that point is needed there. The tier
    /// rate matched the own fit in every band and would not need it; it keeps
    /// it, as nothing measured it on a login that really was new. Above 60/h
    /// a new login's surges outrun the padding whatever the rates rest on
    /// (the own fit's p95 is 8 on the early fit's moments), so there a value
    /// on any basis but `own` is also held to the reading rule
    /// (`unprovenBurn`, in `safeLimit`), and the padding itself grows with
    /// the burn for every basis (`livePadding`, #631).
    static func basisPadding(_ basis: String?) -> Int {
        guard let basis, basis != "own" else { return 0 }
        return 1
    }

    enum Cap: Equatable, Sendable {
        case safe
        /// As typed, because messages and the state file echo it verbatim.
        case value(String)

        var number: Double? {
            if case .value(let text) = self { return PaceFormat.number(text) }
            return nil
        }
    }

    /// The limit one window trips at (#263): its safe limit less `margin`;
    /// a `--cap` alone replaces the safe limit, as it always has; with both,
    /// whichever is lower. A fixed cap cannot say "the safe limit plus a
    /// buffer": at a heavy burn the safe limit falls below it, and the cap
    /// lets a session run past where the default would have stopped it.
    static func limit(_ row: PaceRow, cap: Cap, margin: Int) -> Double {
        let safe = Double(safeLimit(row) - margin)
        guard let capped = cap.number else { return safe }
        return margin > 0 ? min(capped, safe) : capped
    }

    struct Trip: Equatable, Sendable {
        let label: String
        let percentText: String
        let resetsIn: String?
        /// "cap", "eta", or "room": a `wait` holding after a login switch
        /// because the new login is under its limit but too close to it to
        /// resume onto (#313).
        let why: String
        let hitEta: String?
        /// The level it holds at. For "room", the window's limit less the
        /// headroom a resume needs, so usage falling below it is room.
        let limit: Double
        /// Which window, on which account, so a `wait` can follow this one
        /// window rather than whatever trips next.
        var identity = ""
        var account = ""
        /// The window's safe limit when judged, and whether `limit` came from
        /// it (less any margin) rather than from `--cap`.
        var safe = 0
        var fromSafe = true
        /// For "room": the points below its limit a resume needs.
        var room = 0
        /// Another window at its limit has no known reset: this one is named
        /// for its time, but the pause does not end then.
        var othersUnknownReset = false

        /// Seconds until its reset; later than any known one when unknown.
        var resetSeconds: Double { resetsIn.map(PaceFormat.number) ?? .infinity }
    }

    // MARK: - How long a GO holds (#313)

    /// What ends a GO verdict first: one binding window reaching its limit
    /// at its burn, or, with a horizon, its projected fill coming inside it.
    struct Expiry: Equatable, Sendable {
        /// From the reading.
        let seconds: Double
        let label: String
        /// "limit" or "eta".
        let why: String
        let limit: Double
        let burn: Double
    }

    /// The shortest life a GO is given, however near the limit. Pacer's
    /// readings change about once a minute, so re-gating sooner mostly reads
    /// the same one again; the safe limit already allows for a reading that
    /// old plus a whole poll.
    static let minimumGoLife = 60.0

    /// When the soonest binding window stops matching a GO verdict: its
    /// headroom to its limit at its burn, `(limit − used) / burn`, or with a
    /// horizon, its forecast fill minus the horizon. Nil when no window is
    /// climbing, so the verdict's shelf life alone decides.
    ///
    /// A `status` used to take a GO for its whole `--max-age`. At 45%/h, a GO
    /// gated at 88% against a 95% limit is wrong after about 9 minutes, and
    /// lanes kept obeying it for 15: that is how sessions ran into the wall.
    static func goExpiry(_ rows: [PaceRow], cap: Cap, margin: Int = 0, horizon: Int) -> Expiry? {
        var best: Expiry?
        for row in rows {
            let reset = row.resetsIn.map(PaceFormat.number)
            // A reset already due: the next reading is a fresh cycle.
            if let reset, reset <= 0 { continue }
            let limit = limit(row, cap: cap, margin: margin)
            let burn = burnRate(row) ?? 0
            var candidates: [Expiry] = []
            if burn > 0 {
                candidates.append(Expiry(seconds: max(0, limit - row.percent) / burn * 3_600,
                                         label: row.label, why: "limit", limit: limit, burn: burn))
            }
            if horizon > 0, PaceFormat.number(row.willHit) == 1, let eta = row.hitEta.map(PaceFormat.number) {
                candidates.append(Expiry(seconds: max(0, eta - Double(horizon)),
                                         label: row.label, why: "eta", limit: limit, burn: burn))
            }
            // A window that resets first never gets there this cycle, and a
            // GO stays right through a reset.
            for c in candidates where reset.map({ c.seconds <= $0 }) ?? true {
                if best.map({ c.seconds < $0.seconds }) ?? true { best = c }
            }
        }
        return best
    }

    /// How long a GO verdict holds: its expiry, no less than
    /// `minimumGoLife` and no more than `maxAge`. Without an expiry, `maxAge`,
    /// as before.
    static func goLife(_ expiry: Expiry?, maxAge: Int) -> TimeInterval {
        let cap = Double(max(0, maxAge))
        guard let expiry else { return cap }
        return min(cap, max(minimumGoLife, expiry.seconds))
    }

    // MARK: - Room to resume onto after a switch (#313)

    /// The fewest points a resume onto another login needs.
    static let resumeFloor = 5
    /// How much of the burn a resume needs room for.
    static let resumeRunway = 20.0 * 60

    /// What a resume onto a switched-to login needs, and why.
    struct Room: Equatable, Sendable {
        let points: Int
        /// The burn that set `points`; nil when the floor or a fixed
        /// `--resume-headroom` did.
        var burn: Double?
        /// That burn was the old login's.
        var fromOldLogin = false
    }

    /// The headroom a `wait` needs below `row`'s limit to resume onto its
    /// login after a switch: `fixed` points when given (`--resume-headroom`),
    /// else 20 minutes at the higher of the window's burn on the new login
    /// and on the old one (`oldBurn`), at least 5 points, in whole points.
    ///
    /// The old login's burn counts because the workload moves with the
    /// sessions: the ones waiting were burning the old login, and they all
    /// resume onto the new one. An idle new login reports about 0%/h, which
    /// judged alone let every waiting session resume onto a login at 97%.
    static func resumeHeadroom(_ row: PaceRow, fixed: Int?, oldBurn: Double?) -> Room {
        if let fixed { return Room(points: fixed) }
        let new = max(0, burnRate(row) ?? 0), old = max(0, oldBurn ?? 0)
        let burn = max(new, old)
        let needed = Int((burn * resumeRunway / 3_600).rounded(.up))
        guard needed > resumeFloor else { return Room(points: resumeFloor) }
        return Room(points: needed, burn: burn, fromOldLogin: old > new)
    }

    /// What a paused `wait` is waiting out (#267): the window that tripped,
    /// on which account, when its cycle resets, and the limit it tripped at.
    /// Held for the whole wait because the safe limit is not: it rises as
    /// paused sessions cut the burn, so re-judging every poll let the 97%
    /// that paused at a safe limit of 97 "reset" a few polls later at 98,
    /// with nothing reset.
    struct Anchor: Equatable, Sendable {
        var trip: Trip
        let resetsAt: Date?
    }

    /// Why an anchored window no longer holds a wait.
    enum Release: Equatable, Sendable {
        /// Its cycle rolled over.
        case reset
        /// Its usage fell below the limit it paused at.
        case drop
        /// A forecast pause (`--eta`): it is no longer projected to fill.
        case forecast
    }

    /// How long a window's cycle is, to tell "the next cycle" from jitter in
    /// one cycle's reset instant. Unknown kinds take the shortest window
    /// there is: a later cycle is at least that far off, and one cycle's
    /// reset never drifts by half of it.
    static func cycleLength(identity: String) -> TimeInterval {
        if let fixed = PaceMath.windowDuration(for: identity) { return fixed }
        let kind = identity.split(separator: "|", omittingEmptySubsequences: false).first.map(String.init) ?? ""
        if kind.contains("week") || kind.contains("seven") { return 7 * 86_400 }
        if kind.contains("day") || kind.contains("daily") { return 86_400 }
        return 5 * 3_600
    }

    /// Whether the anchored window has cleared in `rows`: its reset is due
    /// or past, a reading belongs to a later cycle (never `resetsAt ==`: the
    /// instant jitters, AGENTS.md rule 9), or its usage fell below the
    /// anchored limit (for a forecast pause, under it and no longer projected
    /// within `horizon`). Nil while it holds. A window missing from the
    /// reading holds until its reset: absent is not empty.
    static func release(_ anchor: Anchor, rows: [PaceRow], now: Date, horizon: Int) -> Release? {
        if let resetsAt = anchor.resetsAt, now >= resetsAt { return .reset }
        guard let row = rows.first(where: {
            $0.identity == anchor.trip.identity && $0.account == anchor.trip.account
        }) else { return nil }
        if let secs = row.resetsIn.map(PaceFormat.number) {
            // A reset already due: the reading describes the window that ended.
            if secs <= 0 { return .reset }
            if let resetsAt = anchor.resetsAt,
               !RateLimitCycle.contains(sampleReset: now.addingTimeInterval(secs), resets: resetsAt,
                                        duration: cycleLength(identity: row.identity)) {
                return .reset
            }
        }
        // A "room" hold's limit is the level that is exactly enough, as at
        // the switch: sitting on it is room. Any other pause is at or over its
        // limit, so sitting on it holds.
        guard row.percent < anchor.trip.limit || (anchor.trip.why == "room" && row.percent <= anchor.trip.limit) else { return nil }
        // A "room" hold's limit is already the level with room enough.
        guard anchor.trip.why == "eta" else { return .drop }
        let projected = horizon > 0 && PaceFormat.number(row.willHit) == 1
            && row.hitEta.map { PaceFormat.number($0) <= Double(horizon) } == true
        return projected ? nil : .forecast
    }

    /// The window a pause names, of those at or over their limit: the one that
    /// resets last, because that is when work can resume. A window with no
    /// known reset is named only when none of them has one; beside one that
    /// has, it is flagged. Nil means headroom.
    static func evaluate(_ rows: [PaceRow], cap: Cap, margin: Int = 0, horizon: Int) -> Trip? {
        named(full(rows, cap: cap, margin: margin, horizon: horizon))
    }

    /// `evaluate`'s choice among `full`'s windows; of two that reset together,
    /// the first listed.
    static func named(_ full: [Trip]) -> Trip? {
        let dated = full.filter { $0.resetsIn != nil }
        guard var last = dated.first else { return full.first }
        for trip in dated.dropFirst() where trip.resetSeconds > last.resetSeconds { last = trip }
        last.othersUnknownReset = dated.count < full.count
        return last
    }

    /// Every binding window that is at or over its limit, or, with a horizon,
    /// projected to fill inside it, in the order listed.
    static func full(_ rows: [PaceRow], cap: Cap, margin: Int = 0, horizon: Int) -> [Trip] {
        rows.compactMap { row in
            let limit = limit(row, cap: cap, margin: margin)
            // A reset already due describes the window that just ended: Pacer
            // polls every few minutes, so for a while its last reading still
            // says "85%, resets in 0m".
            if let secs = row.resetsIn, PaceFormat.number(secs) <= 0 { return nil }
            let why: String
            if row.percent >= limit {
                why = "cap"
            } else if horizon > 0, PaceFormat.number(row.willHit) == 1,
                      let eta = row.hitEta, PaceFormat.number(eta) <= Double(horizon) {
                why = "eta"
            } else {
                return nil
            }
            return Trip(label: row.label, percentText: row.percentText, resetsIn: row.resetsIn,
                        why: why, hitEta: row.hitEta, limit: limit,
                        identity: row.identity, account: row.account, safe: safeLimit(row),
                        fromSafe: cap.number.map { limit < $0 } ?? true)
        }
    }
}

/// `pace.sh`'s number and time formatting, reproduced exactly: its output is
/// read by people and by other scripts, and a rounding change is a change of
/// answer.
enum PaceFormat {

    /// awk's numeric-to-string rule: integral values as integers, others with
    /// `%.6g`.
    static func awkNumber(_ value: Double) -> String {
        if value == value.rounded(), abs(value) < 1e15 { return String(Int64(value)) }
        return String(format: "%.6g", value)
    }

    /// awk's `x + 0`: the leading number in a string, 0 when there is none.
    static func number(_ text: String) -> Double {
        if let d = Double(text) { return d }
        let scanner = Scanner(string: text)
        return scanner.scanDouble() ?? 0
    }

    /// Bash arithmetic on a field: whole seconds.
    static func integer(_ text: String) -> Int? {
        if let i = Int(text) { return i }
        return Double(text).map { Int($0) }
    }

    /// Seconds → `3d 9h` / `1h 12m` / `7m`; `?` for no value.
    static func human(_ seconds: String?) -> String {
        guard let seconds, seconds != "null", let s = integer(seconds) else { return "?" }
        let d = s / 86_400, h = (s % 86_400) / 3_600, m = (s % 3_600) / 60
        if d > 0 { return "\(d)d \(h)h" }
        if h > 0 { return "\(h)h \(m)m" }
        return "\(m)m"
    }

    static func human(_ seconds: Int) -> String { human(String(seconds)) }

    /// `read for 4 min` while the readings since the last gap span less than
    /// `ReadingCoverage.minRateSpan`, when no rate is measured yet (#427);
    /// empty once they span that or when Pacer did not say.
    static func coverageNote(_ seconds: String?) -> String {
        guard let seconds, let s = integer(seconds), s >= 0,
              TimeInterval(s) < ReadingCoverage.minRateSpan else { return "" }
        return s < 60 ? " · read for under 1 min" : " · read for \(s / 60) min"
    }

    nonisolated(unsafe) private static let clockFormatter: DateFormatter = {
        let f = DateFormatter()
        f.locale = Locale(identifier: "en_US_POSIX")
        f.dateFormat = "EEE h:mm a"
        return f
    }()

    /// Seconds from now → local `Sun 5:00 PM`.
    static func clock(_ seconds: String?, now: Date) -> String {
        guard let seconds, seconds != "null", let s = integer(seconds) else { return "?" }
        let whole = Date(timeIntervalSince1970: floor(now.timeIntervalSince1970) + Double(s))
        return clockFormatter.string(from: whole)
    }

    nonisolated(unsafe) private static let datedClockFormatter: DateFormatter = {
        let f = DateFormatter()
        f.locale = Locale(identifier: "en_US_POSIX")
        f.dateFormat = "EEE MMM d h:mm a"
        return f
    }()

    /// An instant as `clock` writes a reset, `Tue 5:00 AM`, with its date
    /// (`Tue Dec 22 5:00 AM`) once the weekday alone could be next week's or
    /// last week's.
    static func clock(at date: Date, now: Date) -> String {
        let whole = Date(timeIntervalSince1970: floor(date.timeIntervalSince1970))
        let ahead = date.timeIntervalSince(now)
        return (ahead > -86_400 && ahead < 6 * 86_400 ? clockFormatter : datedClockFormatter).string(from: whole)
    }

    /// An instant as UTC `22:41Z`: when a GO verdict runs out (#313). UTC,
    /// like the state file's stamps, so a lane and its orchestrator on
    /// different clocks read the same time. Unix time has no leap seconds or
    /// offsets, so the time of day is arithmetic.
    static func utcClock(_ date: Date) -> String {
        let day = 86_400
        let second = (Int(floor(date.timeIntervalSince1970)) % day + day) % day
        return String(format: "%02d:%02dZ", second / 3_600, second % 3_600 / 60)
    }

    nonisolated(unsafe) private static let dayFormatter: DateFormatter = {
        let f = DateFormatter()
        f.locale = Locale(identifier: "en_US_POSIX")
        f.dateFormat = "EEE"
        return f
    }()

    nonisolated(unsafe) private static let timeFormatter: DateFormatter = {
        let f = DateFormatter()
        f.locale = Locale(identifier: "en_US_POSIX")
        f.dateFormat = "h:mm a"
        return f
    }()

    /// When something frees up, as `Sat` or, within a day, `5:00 PM`.
    static func until(_ seconds: Int, now: Date) -> String {
        let at = Date(timeIntervalSince1970: floor(now.timeIntervalSince1970) + Double(seconds))
        return seconds < 86_400 ? timeFormatter.string(from: at) : dayFormatter.string(from: at)
    }

    /// `61.99999` → `62`; `4.5` → `4.5`.
    static func percent(_ text: String?) -> String {
        guard let text, !text.isEmpty, text != "null" else { return "?" }
        var r = String(format: "%.1f", number(text))
        if r.hasSuffix(".0") { r.removeLast(2) }
        return r
    }

    /// `%+.0f`.
    static func signed(_ text: String) -> String { String(format: "%+.0f", number(text)) }

    nonisolated(unsafe) static let isoFormatter: ISO8601DateFormatter = {
        let f = ISO8601DateFormatter()
        f.formatOptions = [.withInternetDateTime]
        return f
    }()

    /// `date -u +%Y-%m-%dT%H:%M:%SZ`.
    static func utcStamp(_ date: Date) -> String { isoFormatter.string(from: date) }
}

/// The logins other than the one a report is about, in three kinds (#293):
/// spent when any account-wide window is at or over its safe limit; near its
/// limit when one is under it by less than a resume needs; with room
/// otherwise.
///
/// **"With room" is the bar a resume onto that login needs**, not merely
/// "under the safe limit": `PaceRules.resumeHeadroom`, 20 minutes at the
/// higher of its own burn and the burn of the login being left (the sessions
/// move with the work), at least 5 points. Under the old rule a login at 98%
/// of a 99% limit counted as room, so `report` said "2 with room" when a
/// rotation controller (and `wait` itself) would accept one. That is the
/// number an agent read as "capacity", so it has to be the real one.
///
/// Only account-wide windows decide. A per-model cap (Ultra's, or Fable's) is
/// not the login's capacity, and an Ultra login has no 5-hour window at all,
/// so it is judged on its weekly one alone.
///
/// **With a running account switcher, room to move to is room among its
/// targets.** `report` once printed `other logins: 1 with room (5h 0%)` beside
/// `rotation: on, holding — no login has room to move to`: the login with room
/// was one the switcher never targets. A fresh heartbeat (`PaceRotation`) is
/// how any controller says which logins it would move sessions to, by its own
/// bar, so while one is fresh the line counts "with room" among those, and
/// names the others with room as `with room outside the rotation`. This is
/// the heartbeat's general contract, believed as `switchOutlook` believes it,
/// not a policy of Pacer's about which logins may be used. Without a fresh
/// heartbeat nothing changes.
struct PaceOtherLogins: Equatable, Sendable {
    struct Window: Equatable, Sendable {
        let label: String
        let percentText: String
        let resetsIn: Int?
    }

    struct Login: Equatable, Sendable {
        let account: String
        let windows: [Window]
        /// The windows over their limit, which is what the login waits on.
        let spent: [Window]
        /// The windows under their limit by less than a resume needs.
        var near: [Window] = []
        var hasRoom: Bool { spent.isEmpty && near.isEmpty }
        var isNear: Bool { spent.isEmpty && !near.isEmpty }
        var isSpent: Bool { !spent.isEmpty }
        /// When it is usable again: the last of its spent windows to reset.
        var freeIn: Int? { spent.compactMap(\.resetsIn).max() }
        var peak: Double { windows.map { PaceFormat.number($0.percentText) }.max() ?? 0 }
        var state: String { hasRoom ? "room" : (isNear ? "near" : "spent") }
    }

    let logins: [Login]
    /// A running switcher's fresh heartbeat; nil when none is running.
    let rotation: PaceRotation?

    /// Nil when `rows` holds no login with an account-wide window. `leaving`
    /// is the burn of each window (by identity) on the login being left, so
    /// a target needs room for the work that would move onto it;
    /// `resumeHeadroom` is `--resume-headroom` (nil: auto); `rotation` a fresh
    /// heartbeat, which decides which logins with room are room to move to.
    init?(rows: [PaceRow], leaving: [String: Double] = [:], resumeHeadroom: Int? = nil,
          rotation: PaceRotation? = nil) {
        self.rotation = rotation
        var order: [String] = []
        for row in rows where row.model.isEmpty && !order.contains(row.account) { order.append(row.account) }
        logins = order.map { account in
            let own = rows.filter { $0.account == account && $0.model.isEmpty }
            var windows: [Window] = []
            var spent: [Window] = []
            var near: [Window] = []
            for row in own {
                let window = Window(label: row.label, percentText: row.percentText, resetsIn: row.resetSeconds)
                windows.append(window)
                // A reset already due describes the window that just ended,
                // as in `PaceRules.evaluate`.
                if let secs = row.resetsIn, PaceFormat.number(secs) <= 0 { continue }
                let limit = PaceRules.limit(row, cap: .safe, margin: 0)
                if row.percent >= limit {
                    spent.append(window)
                } else {
                    let needed = PaceRules.resumeHeadroom(row, fixed: resumeHeadroom,
                                                          oldBurn: leaving[row.identity])
                    if limit - row.percent < Double(needed.points) { near.append(window) }
                }
            }
            return Login(account: account, windows: windows, spent: spent, near: near)
        }
        if logins.isEmpty { return nil }
    }

    /// Every login with room, in the rotation or not: what `json`'s
    /// `withRoom` has always counted.
    var withRoom: [Login] { logins.filter(\.hasRoom) }
    var nearLimit: [Login] { logins.filter(\.isNear) }
    var spent: [Login] { logins.filter(\.isSpent) }

    /// Whether a running switcher would have sessions on `account`: one of
    /// its targets, matched as it names them (an id or its first 8), or the
    /// login it is on, which `PaceRotation.read` drops from the targets and
    /// Pacer's data can still show as another login for a moment after a
    /// switch (#531). Every login is, with no switcher running.
    func inRotation(_ account: String) -> Bool {
        guard let rotation else { return true }
        return PaceRotation.same(account, rotation.active)
            || rotation.targets.contains { PaceRotation.same(account, $0) }
    }

    /// Logins with room to move to: with a running switcher, those it would
    /// move to; otherwise every login with room.
    var withRoomInRotation: [Login] { withRoom.filter { inRotation($0.account) } }
    /// Logins with room the running switcher would not move to. Empty with
    /// no switcher running.
    var withRoomOutsideRotation: [Login] { withRoom.filter { !inRotation($0.account) } }

    /// The login with the most room: the lowest peak.
    static func best(_ logins: [Login]) -> Login? { logins.min { $0.peak < $1.peak } }

    /// When the first spent login is usable again.
    var spentUntil: Int? { spent.compactMap(\.freeIn).min() }

    private static func text(_ windows: [Window]) -> String {
        windows.map { "\($0.label) \(PaceFormat.percent($0.percentText))%" }.joined(separator: ", ")
    }

    /// `other logins: 1 with room (7d 4%), 1 near its limit, 2 spent until Sat`;
    /// with a running switcher, `1 with room outside the rotation (5h 0%)` for
    /// the logins with room it would not move to.
    func line(now: Date) -> String {
        var parts: [String] = []
        let moving = withRoomInRotation
        if let best = Self.best(moving) {
            parts.append("\(moving.count) with room (\(Self.text(best.windows)))")
        }
        let outside = withRoomOutsideRotation
        if let best = Self.best(outside) {
            parts.append("\(outside.count) with room outside the rotation (\(Self.text(best.windows)))")
        }
        if !nearLimit.isEmpty {
            parts.append("\(nearLimit.count) near \(nearLimit.count == 1 ? "its" : "their") limit")
        }
        if !spent.isEmpty {
            let when = spentUntil.map { " until " + PaceFormat.until($0, now: now) } ?? ""
            parts.append("\(spent.count) spent" + when)
        }
        return "other logins: " + parts.joined(separator: ", ")
    }

    private static func json(_ windows: [Window]) -> String {
        "[" + windows.map {
            "{\"label\": \"\($0.label)\", \"usedPercent\": \(PaceFormat.awkNumber(PaceFormat.number($0.percentText))), "
            + "\"resetsInSeconds\": \($0.resetsIn.map(String.init) ?? "null")}"
        }.joined(separator: ", ") + "]"
    }

    /// For `pacer json`: each login with its account-wide windows, and for a
    /// spent one when it is usable again. `withRoom` counts only logins with
    /// room to resume onto (the bar above); `nearLimit` the ones short of it.
    ///
    /// With a running switcher, two additive fields mirror the line:
    /// `withRoomOutsideRotation`, how many of `withRoom` it would not move to,
    /// and on each login `inRotation`. `withRoom` keeps counting all of them,
    /// so a controller that reads it to choose targets is not shown only its
    /// own last choice back. Absent with no switcher running.
    var json: String {
        let items = logins.map { login in
            "{\"account\": \"\(login.account)\", \"state\": \"\(login.state)\", "
            + "\"freeInSeconds\": \(login.isSpent ? login.freeIn.map(String.init) ?? "null" : "null"), "
            + (rotation == nil ? "" : "\"inRotation\": \(inRotation(login.account)), ")
            + "\"windows\": \(Self.json(login.windows))}"
        }
        return "{\"withRoom\": \(withRoom.count), "
            + (rotation == nil ? "" : "\"withRoomOutsideRotation\": \(withRoomOutsideRotation.count), ")
            + "\"nearLimit\": \(nearLimit.count), \"spent\": \(spent.count), "
            + "\"spentUntilSeconds\": \(spentUntil.map(String.init) ?? "null"), "
            + "\"logins\": [" + items.joined(separator: ", ") + "]}"
    }
}
