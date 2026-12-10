import Foundation
import SwiftData

extension GlobalRateLimitReset {

    /// Reads one window's recent OAuth readings for `account` and runs
    /// `detect` over them.
    ///
    /// The newest reading is read on its own first, because `detect` can only
    /// fire when that reading is low, and on almost every poll it isn't. The
    /// whole lookback is read only when it can matter. For the 7-day window
    /// that lookback is a week of polls, ~16,000 rows on a busy account. The
    /// app used to read all of them on every poll of the active account, on
    /// the main thread, which made up about a third of a ~230 ms freeze
    /// every 30 s while the dashboard was open.
    ///
    /// Reads only, so it is safe on a context of the caller's own off the
    /// main actor.
    public static func detectRecent(
        in context: ModelContext,
        account: String?,
        window: String,
        lookback: TimeInterval,
        highWatermark: Double,
        minAnchorLead: TimeInterval,
        now: Date = Date()
    ) -> Detection? {
        let oauthSource = RateLimitSource.oauth
        let cutoff = now.addingTimeInterval(-lookback)
        // Scoped to one login: an unscoped series would interleave two
        // accounts' utilisation, and the collapse detector would read the gap
        // between them as a reset.
        let predicate = account == nil
            ? #Predicate<RateLimitSample> {
                $0.source == oauthSource && $0.window == window && $0.sampledAt >= cutoff
            }
            : #Predicate<RateLimitSample> {
                $0.source == oauthSource && $0.window == window
                    && $0.sampledAt >= cutoff && $0.accountId == account
            }

        var newest = FetchDescriptor<RateLimitSample>(
            predicate: predicate, sortBy: [SortDescriptor(\.sampledAt, order: .reverse)])
        newest.fetchLimit = 1
        guard let latest = try? context.fetch(newest).first,
              latest.usedPercentage <= lowWatermark else { return nil }

        let descriptor = FetchDescriptor<RateLimitSample>(
            predicate: predicate, sortBy: [SortDescriptor(\.sampledAt, order: .forward)])
        guard let rows = try? context.fetch(descriptor) else { return nil }
        let observations = rows.map {
            Observation(sampledAt: $0.sampledAt, usedPercentage: $0.usedPercentage,
                        resetsAt: $0.resetsAt)
        }
        return detect(observations, highWatermark: highWatermark, minAnchorLead: minAnchorLead)
    }

    /// `cause(of:elsewhere:now:)` with the other accounts read from the
    /// store: every account but `account`, in `window` (the window that
    /// fell). A few hundred rows per other account, and only once a fall has
    /// been detected. Reads only, off the main actor.
    ///
    /// With no `account` to leave out (rows from before accounts were
    /// stamped), the answer is `.anthropic`: the alert as it always was.
    public static func cause(
        of detection: Detection, account: String?, window: String,
        in context: ModelContext, now: Date = Date()
    ) -> Cause {
        if detection.anchorCleared, clearedAnchorProvesAnthropic(window: window) { return .anthropic }
        guard let account else { return .anthropic }
        let accounts = (try? context.fetch(FetchDescriptor<Account>())) ?? []
        let others = accounts.map(\.id).filter { $0 != account }
        let seen = elsewhere(in: context, accounts: others, window: window, at: detection.droppedAt)
        return cause(of: detection, elsewhere: seen, window: window, now: now)
    }

    /// What `accounts` say about a fall at `at` in `window`: which of them
    /// fell too, and which were read across it (`testimony`).
    public static func elsewhere(
        in context: ModelContext, accounts: [String], window: String, at: Date
    ) -> Elsewhere {
        var seen = Elsewhere(falls: LimitResetUse.fallsElsewhere(in: context, accounts: accounts, near: [at]))
        let from = at.addingTimeInterval(-LimitResetUse.sharedWithin)
        let to = at.addingTimeInterval(LimitResetUse.sharedWithin)
        for account in accounts {
            let predicate = #Predicate<RateLimitSample> {
                $0.accountId == account && $0.window == window
                    && $0.sampledAt >= from && $0.sampledAt <= to
            }
            var descriptor = FetchDescriptor<RateLimitSample>(predicate: predicate)
            descriptor.fetchLimit = 2_000
            guard let rows = try? context.fetch(descriptor) else { continue }
            let readings = rows.map {
                LimitResetUse.Reading(at: $0.sampledAt, percent: $0.usedPercentage, resetsAt: $0.resetsAt)
            }
            switch testimony(of: readings, at: at) {
            case .witness: seen.witnesses += 1
            case .awaiting: seen.awaiting += 1
            case .nothing: break
            }
        }
        return seen
    }
}
