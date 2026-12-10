import Foundation

/// Detects an *off-schedule global reset* of a rate-limit window — the
/// event where Anthropic resets everyone's usage ahead of the normal
/// cycle boundary (they've done this a few times, usually before they
/// announce it). The fingerprint that distinguishes it from an ordinary
/// rollover: utilization collapses from a meaningful level to near-zero
/// while the cycle was **not** due to end — the pre-reset `resetsAt`
/// anchor sat comfortably in the future at the drop, and across the
/// collapse that anchor either stays put OR is **cleared to null**.
/// (Anthropic's 2026-06-20 reset nulled the anchor and dropped the 7-day
/// window from a modest ~17%; an earlier reset left the anchor in place
/// at a higher level — this detector handles both.) A normal rollover, by
/// contrast, lands *at* the anchor and advances it; that's the separate
/// rollover path in `NotificationCoordinator`.
///
/// Contrast with the normal-rollover path in `NotificationCoordinator`
/// (`handleRateLimitReset`), which fires only when `resetsAt` advances.
/// The two are mutually exclusive by construction: a rollover advances
/// the anchor; an early global reset leaves it where it was. That
/// "anchor didn't move" check is the whole reason this needs its own
/// detector rather than reusing the rollover logic.
///
/// Pure and source-agnostic so it's unit-testable without a
/// `ModelContext`. Callers map their persisted samples — filtered to a
/// single window and ideally to the authoritative OAuth source — into
/// `Observation` values and hand them over in any order; `detect` sorts
/// internally. The function reads only the observations' own
/// timestamps, never the wall clock, so it's deterministic.
///
/// Detection deliberately does NOT require the high→low transition to be
/// recent: a reset that landed while the Mac was asleep or the app was
/// closed is still worth surfacing the moment Pacer sees a sustained low
/// on the unchanged anchor (the headroom persists until the real reset
/// day). The caller's only obligation is to feed observations spanning
/// the current cycle so the pre-reset high is present to compare against
/// — which, since the anchor hasn't rolled, is always within one
/// window-duration of now.
public enum GlobalRateLimitReset {

    /// One window observation, source-agnostic. Maps from a
    /// `RateLimitSample` at the call site.
    public struct Observation: Equatable, Sendable {
        public let sampledAt: Date
        public let usedPercentage: Double
        public let resetsAt: Date?

        public init(sampledAt: Date, usedPercentage: Double, resetsAt: Date?) {
            self.sampledAt = sampledAt
            self.usedPercentage = usedPercentage
            self.resetsAt = resetsAt
        }
    }

    /// A confirmed early-reset event.
    public struct Detection: Equatable, Sendable {
        /// Utilization at the drop edge — the last reading before the
        /// collapse. The "from" in "dropped from X% to Y%".
        public let droppedFrom: Double
        /// Utilization now (the sustained low). The "to".
        public let droppedTo: Double
        /// The cycle anchor that stayed put across the drop — the proof
        /// this was an early reset and not a rollover. Used as the
        /// dedup key so we alert at most once per cycle.
        public let resetsAt: Date?
        /// `sampledAt` of the most recent confirming low sample.
        public let confirmedAt: Date
        /// `sampledAt` of the first low sample: when the fall was seen.
        public let droppedAt: Date
        /// A reading after the fall carried no reset time. A limit reset the
        /// account's owner spends leaves a weekly reset time where it was, so a
        /// cleared one is Anthropic's doing for the 7-day windows (`cause`).
        public let anchorCleared: Bool

        public init(droppedFrom: Double, droppedTo: Double, resetsAt: Date?, confirmedAt: Date,
                    droppedAt: Date? = nil, anchorCleared: Bool = false) {
            self.droppedFrom = droppedFrom
            self.droppedTo = droppedTo
            self.resetsAt = resetsAt
            self.confirmedAt = confirmedAt
            self.droppedAt = droppedAt ?? confirmedAt
            self.anchorCleared = anchorCleared
        }
    }

    /// Whose doing an early fall was.
    public enum Cause: Equatable, Sendable {
        /// Anthropic reset limits ahead of schedule: news, and worth the
        /// "reset early" banner.
        case anthropic
        /// The account's owner spent a limit reset (#594). They did it
        /// themselves a moment ago; a banner saying Anthropic "appears to
        /// have reset limits" would be wrong as well as unwanted.
        case usedReset
        /// Nothing to compare with: no other account was read on both sides
        /// of the fall at a level a reset would have cleared (a Mac with a
        /// single account, or accounts sitting near zero). Worth a banner
        /// that states the fact and names no cause.
        case unclear
        /// Not yet: another account that can tell has not been read since
        /// the fall. No banner now; a later poll decides, or after
        /// `witnessWait` the fall is `unclear`.
        case undecided
    }

    /// What the other accounts' readings say about a fall
    /// (`elsewhere(in:accounts:window:at:)`).
    public struct Elsewhere: Equatable, Sendable {
        /// When other accounts fell (`LimitResetUse.fallsElsewhere`).
        public var falls: [Date]
        /// Other accounts that stood high enough before the fall for a reset
        /// to show, and were read again after it without falling.
        public var witnesses: Int
        /// Other accounts that stood high enough before the fall and have not
        /// been read since.
        public var awaiting: Int

        public init(falls: [Date] = [], witnesses: Int = 0, awaiting: Int = 0) {
            self.falls = falls
            self.witnesses = witnesses
            self.awaiting = awaiting
        }
    }

    /// What one other account's readings of the fall's window say: it can
    /// vouch that nothing reset it, it may yet, or it cannot.
    public enum Testimony: Equatable, Sendable {
        case witness, awaiting, nothing
    }

    /// How long a fall waits for an account that may yet testify. Other
    /// accounts are read at least every five minutes per token, and a client
    /// that shares a token can hold it for up to fifteen.
    public static let witnessWait: TimeInterval = 20 * 60

    /// One other account's `readings` of the window that fell, around `at`
    /// (the fall's first low reading), in any order.
    ///
    /// It testifies only with a reading in the hour before `at` that stood
    /// at `LimitResetUse.minimumDrop` or more, which a reset of everyone
    /// would have cleared. Read again within the hour after `at`, at half
    /// that level or more, it was not reset: a witness. Not read again yet:
    /// awaiting. Anything else (lower after, or nothing high enough before)
    /// says nothing either way.
    public static func testimony(of readings: [LimitResetUse.Reading], at: Date) -> Testimony {
        let window = LimitResetUse.sharedWithin
        let before = readings
            .filter { $0.at < at && at.timeIntervalSince($0.at) <= window }
            .max { $0.at < $1.at }
        guard let before, before.percent >= LimitResetUse.minimumDrop else { return .nothing }
        let after = readings
            .filter { $0.at >= at && $0.at.timeIntervalSince(at) <= window }
            .min { $0.at < $1.at }
        guard let after else { return .awaiting }
        return after.percent >= before.percent / 2 ? .witness : .nothing
    }

    /// Whose doing `detection` was, given the other accounts' readings, at
    /// `now`.
    ///
    /// On one account the two look the same: the meter at about zero, the
    /// reset time unmoved. What tells them apart is everyone else. Anthropic
    /// resets every account at once, so a fall with another account's within
    /// `LimitResetUse.sharedWithin` is Anthropic's; so is a 7-day one that cleared
    /// the reset time, which a spent weekly reset never does. One that another
    /// account was read across without falling is the owner's. With no such
    /// account, nobody can say (`unclear`), and the banner says only what
    /// happened.
    ///
    /// A cleared reset time proves Anthropic's doing for the 7-day windows
    /// only: a used weekly reset keeps its reset time (seen 2026-12-08). An
    /// empty 5-hour window reports no reset time at all, so the owner's own
    /// used 5-hour reset can clear it too; there it proves nothing, and the
    /// other accounts decide.
    public static func cause(of detection: Detection, elsewhere: Elsewhere, window: String,
                             now: Date) -> Cause {
        if detection.anchorCleared, clearedAnchorProvesAnthropic(window: window) { return .anthropic }
        let shared = elsewhere.falls.contains {
            abs($0.timeIntervalSince(detection.droppedAt)) <= LimitResetUse.sharedWithin
        }
        if shared { return .anthropic }
        if elsewhere.witnesses > 0 { return .usedReset }
        if elsewhere.awaiting > 0, now.timeIntervalSince(detection.droppedAt) < witnessWait {
            return .undecided
        }
        return .unclear
    }

    /// Whether a reset time gone missing after a fall says Anthropic did it
    /// (`cause`): backed for the 7-day windows only.
    public static func clearedAnchorProvesAnthropic(window: String) -> Bool {
        window.hasPrefix(RateLimitWindowName.sevenDay)
    }

    /// A banner's words.
    public struct Banner: Equatable, Sendable {
        public let title: String
        public let body: String
    }

    /// The banner for `cause`, nil for one that posts none. `windowLabel` is
    /// the window's name ("7-day"); `label` the same with the account
    /// caption the other banners carry ("7-day · Work" when there are
    /// several accounts).
    ///
    /// The `unclear` banner states only the fact, in the words of the
    /// ordinary reset banner. Neither "Anthropic" nor "used": either could
    /// be untrue.
    public static func banner(for cause: Cause, windowLabel: String, label: String,
                              detection: Detection) -> Banner? {
        let from = SafeInt.value(detection.droppedFrom, rounding: .toNearestOrAwayFromZero)
        let to = SafeInt.value(detection.droppedTo, rounding: .toNearestOrAwayFromZero)
        switch cause {
        case .anthropic:
            return Banner(
                title: "Pacer: \(windowLabel) limit reset early",
                body: "Anthropic appears to have reset limits ahead of schedule — \(windowLabel) usage "
                    + "dropped from \(from)% to \(to)% without your reset day moving. "
                    + "You've got headroom again.")
        case .unclear:
            return Banner(
                title: "Pacer \(label) limit reset",
                body: "Usage went from \(from)% to \(to)% before the scheduled reset, which hasn't moved.")
        case .usedReset, .undecided:
            return nil
        }
    }

    // MARK: - Tunables

    /// Default floor on how high the drop edge must have been for the
    /// collapse to be worth reporting. A window sitting at 8% ticking to
    /// 0% isn't a meaningful "you got headroom back" event. The caller
    /// overrides this per window — the 7-day window hitting 0% is rare
    /// and significant, so it uses a lower bar than the chatty 5-hour one.
    public static let highWatermark: Double = 25
    /// Default lower bound on how far in the future the pre-reset anchor
    /// must sit at the drop edge for the collapse to count as an *early*
    /// reset and not a normal rollover. A rollover lands *at* its anchor
    /// (lead ≈ one poll), so any real lead cleanly separates the two; this
    /// is also what stops the brief 0%/null window right after an ordinary
    /// rollover from reading as an early reset. Overridable per window.
    public static let defaultMinAnchorLead: TimeInterval = 30 * 60
    /// Post-reset utilization must be at or below this to count as a
    /// collapse to (near) zero.
    public static let lowWatermark: Double = 5
    /// `resetsAt` readings within this tolerance are treated as
    /// unchanged. Absorbs sub-minute server clock jitter in the anchor
    /// without admitting a real forward rollover (those jump by hours).
    public static let anchorTolerance: TimeInterval = 5 * 60
    /// The low state must hold across at least this many observations…
    public static let minConfirmingSamples: Int = 2
    /// …spanning at least this much wall-clock time. Together these two
    /// reject a single bad reading (fails the count) and a burst of
    /// rapid same-second pushes (fails the duration), so only a low that
    /// genuinely persists fires the alert — the user's "confirm it's not
    /// just a blip" requirement.
    public static let minConfirmDuration: TimeInterval = 4 * 60

    /// Returns a `Detection` if the most recent observations show a
    /// sustained collapse to near-zero preceded by a meaningfully high
    /// reading whose cycle anchor was still in the future — and the anchor
    /// did not roll forward across the collapse (it stayed put or was
    /// cleared to null). Otherwise nil.
    public static func detect(
        _ observations: [Observation],
        highWatermark: Double = GlobalRateLimitReset.highWatermark,
        minAnchorLead: TimeInterval = GlobalRateLimitReset.defaultMinAnchorLead
    ) -> Detection? {
        let series = observations.sorted { $0.sampledAt < $1.sampledAt }
        // Need at least the confirming low run plus one drop-edge sample.
        guard series.count >= minConfirmingSamples + 1 else { return nil }

        // The newest sample must currently be low. Unlike the original
        // detector we do NOT require it to carry an anchor: a global reset
        // can clear `resets_at` to null, and that's exactly the case we
        // most need to catch. We prove "the cycle didn't roll" off the
        // drop-edge anchor instead (below).
        guard let newest = series.last,
              newest.usedPercentage <= lowWatermark else { return nil }

        // Walk back from the newest sample collecting the maximal suffix
        // of low readings — the confirming low run. Anchors are checked
        // against the drop edge afterward, so a cleared (null) anchor
        // doesn't truncate the run here.
        var startIdx = series.count - 1
        var i = series.count - 1
        while i >= 0, series[i].usedPercentage <= lowWatermark {
            startIdx = i
            i -= 1
        }
        let lowRun = series[startIdx...]

        // Sustained: enough samples AND enough elapsed time.
        guard lowRun.count >= minConfirmingSamples else { return nil }
        guard newest.sampledAt.timeIntervalSince(lowRun.first!.sampledAt) >= minConfirmDuration else {
            return nil
        }

        // There must be a sample immediately before the low run to act
        // as the drop edge, and it must itself be meaningfully high.
        guard startIdx > 0 else { return nil }
        let before = series[startIdx - 1]
        guard before.usedPercentage >= highWatermark else { return nil }

        // The drop edge must carry a cycle anchor (the pre-reset reset
        // day) — without it we can't tell an early reset from a rollover.
        guard let beforeAnchor = before.resetsAt else { return nil }

        // Cut short: the cycle was NOT due to end at the drop — its anchor
        // sat comfortably in the future. A normal rollover lands *at* its
        // anchor (lead ≈ one poll), so this is what rejects the brief
        // 0%/null window that follows an ordinary rollover.
        guard beforeAnchor.timeIntervalSince(before.sampledAt) >= minAnchorLead else {
            return nil
        }

        // The anchor did NOT roll forward across the low run: every
        // confirming sample's anchor is either cleared (null) or still the
        // pre-reset anchor within jitter tolerance. A forward jump means a
        // real rollover began → not an early reset. (This also keeps a long
        // gap honest: a drop edge from before a rollover carries the old
        // anchor while the low run carries the advanced one, and is
        // rejected here no matter how far back we look.)
        for s in lowRun {
            if let r = s.resetsAt,
               abs(r.timeIntervalSince(beforeAnchor)) > anchorTolerance {
                return nil
            }
        }

        return Detection(
            droppedFrom: before.usedPercentage,
            droppedTo: newest.usedPercentage,
            // Report the stable pre-reset anchor — non-null even when the
            // live one was cleared — so the caller's per-cycle dedup key
            // doesn't churn across the null-anchor window.
            resetsAt: beforeAnchor,
            confirmedAt: newest.sampledAt,
            droppedAt: lowRun.first?.sampledAt,
            anchorCleared: lowRun.contains { $0.resetsAt == nil }
        )
    }
}
