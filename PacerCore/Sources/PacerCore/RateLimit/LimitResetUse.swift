import Foundation
import SwiftData

/// A limit reset being used, found in a window's stored readings (#594).
///
/// What it looks like in the readings: the meter falls from a real level to
/// about zero from one reading to the next, in the middle of a cycle, and the
/// window's reset time does not move. Nothing else does that. Use only ever
/// climbs inside a cycle; an ordinary rollover lands on the reset time and
/// moves it on by a whole window; and Anthropic zeroing everyone at once
/// looks the same on one account, which is why `isShared` exists: when
/// another account fell within the hour, nobody used a reset.
///
/// Found from readings Pacer already stores, so it needs no read of its own.
/// It cannot say how many resets an account has left: the usage endpoint
/// answers that only for Anthropic's own clients
/// (`docs/oauth-usage-endpoint.md`, "Limit resets").
/// `GlobalRateLimitReset` is the older, narrower look at the same fall: only
/// the newest readings, for the early-reset alert, which asks this type
/// whether the fall was the account's own (`GlobalRateLimitReset.cause`).
public struct LimitResetUse: Sendable, Equatable {
    /// The first reading at about zero: when the reset was seen used.
    public let at: Date
    /// The reading before it: the top of the fall.
    public let topAt: Date
    public let droppedFrom: Double
    /// Another account fell within `sharedWithin` of this: Anthropic reset
    /// everyone, and this account used nothing.
    public var isShared: Bool

    public init(at: Date, topAt: Date, droppedFrom: Double, isShared: Bool = false) {
        self.at = at
        self.topAt = topAt
        self.droppedFrom = droppedFrom
        self.isShared = isShared
    }

    /// One reading of one window.
    public struct Reading: Sendable, Equatable {
        public let at: Date
        public let percent: Double
        public let resetsAt: Date?

        public init(at: Date, percent: Double, resetsAt: Date?) {
            self.at = at
            self.percent = percent
            self.resetsAt = resetsAt
        }
    }

    // MARK: - Tunables

    /// The meter must have stood at least this high. Below it a fall to zero
    /// is no event: nobody spends a reset on a tenth of a window.
    public static let minimumDrop: Double = 10
    /// "About zero": the reading after a reset, which can already carry the
    /// first of the new use. The server reports whole percents.
    ///
    /// Kept this tight on purpose. A plan upgrade divides the meter without
    /// moving the reset time, and the common one is made at the limit: 100%
    /// on Pro is 5% on Max 20×. Anything looser than 1% would call that a
    /// reset used. The cost is a use that is missed when the first reading
    /// after it is already at 2% or more, which takes a poll landing minutes
    /// late in heavy use; the fall is still there on the chart, unmarked.
    public static let lowWatermark: Double = 1
    /// How far ahead the reset time must still be at the low reading. A
    /// rollover whose new reset time has not arrived yet reads as zero with
    /// the old one, now past; a used reset has its window still ahead of it.
    public static let minimumLead: TimeInterval = 5 * 60
    /// Falls of one window this close together are one use. A reading from a
    /// client that is behind can put the old level back for a poll.
    public static let mergeWithin: TimeInterval = 3600
    /// Falls on two accounts this close together are Anthropic's doing.
    public static let sharedWithin: TimeInterval = 3600

    // MARK: - Detection

    /// Every use in `readings`: one window's, oldest first.
    ///
    /// A pair of neighbouring readings is a use when the first is at least
    /// `minimumDrop`, the second at most `lowWatermark`, both carry a reset
    /// time and it is the same cycle's (`RateLimitCycle.contains`, never
    /// `==`: the server's reset time jitters between polls), that time is
    /// still `minimumLead` ahead, and the reading after them stays down. The
    /// last is why the newest reading alone is never a use: one bad reading
    /// that the next one corrects must not draw a mark.
    public static func detect(in readings: [Reading], duration: TimeInterval) -> [LimitResetUse] {
        guard readings.count >= 3 else { return [] }
        var uses: [LimitResetUse] = []
        for index in 1..<(readings.count - 1) {
            let before = readings[index - 1]
            let low = readings[index]
            guard low.percent <= lowWatermark, before.percent >= minimumDrop,
                  low.at > before.at,
                  let beforeReset = before.resetsAt, let lowReset = low.resetsAt,
                  RateLimitCycle.contains(sampleReset: lowReset, resets: beforeReset, duration: duration),
                  lowReset.timeIntervalSince(low.at) >= minimumLead
            else { continue }
            // Still down at the next reading: a real fall, not one reading
            // out of step.
            guard readings[index + 1].percent < before.percent / 2 else { continue }
            if let last = uses.last, low.at.timeIntervalSince(last.at) < mergeWithin { continue }
            uses.append(LimitResetUse(at: low.at, topAt: before.at, droppedFrom: before.percent))
        }
        return uses
    }

    /// `uses` with `isShared` set on each that has one of `elsewhere` (falls
    /// on other accounts) within `sharedWithin`.
    public static func marking(_ uses: [LimitResetUse], sharedWith elsewhere: [Date]) -> [LimitResetUse] {
        uses.map { use in
            var marked = use
            marked.isShared = elsewhere.contains { abs($0.timeIntervalSince(use.at)) <= sharedWithin }
            return marked
        }
    }

    /// For each of one account's windows (`windows[i]` its uses), when it
    /// says "reset early", or nil.
    ///
    /// One reset can empty several windows at once: a weekly one takes the
    /// 7-day meter and a model's weekly meter down together. Each chart gets
    /// its ring, and one window says it in words: the one that fell
    /// furthest, the earlier in column order on a tie, so the time is not
    /// written twice. A window speaks for its newest such use. A shared use
    /// is said too: the chip does not claim whose reset it was.
    public static func chipTimes(_ windows: [[LimitResetUse]]) -> [Date?] {
        var own: [(window: Int, use: LimitResetUse)] = []
        for (index, uses) in windows.enumerated() {
            for use in uses { own.append((index, use)) }
        }
        own.sort { $0.use.at != $1.use.at ? $0.use.at < $1.use.at : $0.window < $1.window }
        var times = [Date?](repeating: nil, count: windows.count)
        var start = 0
        while start < own.count {
            // One use: everything within `mergeWithin` of its first fall.
            var end = start
            while end + 1 < own.count,
                  own[end + 1].use.at.timeIntervalSince(own[start].use.at) < mergeWithin {
                end += 1
            }
            var speaker = own[start]
            for candidate in own[start...end] {
                let further = candidate.use.droppedFrom > speaker.use.droppedFrom
                let tie = candidate.use.droppedFrom == speaker.use.droppedFrom
                    && candidate.window < speaker.window
                if further || tie { speaker = candidate }
            }
            let previous = times[speaker.window] ?? .distantPast
            times[speaker.window] = max(previous, speaker.use.at)
            start = end + 1
        }
        return times
    }
}

// MARK: - Other accounts

public extension LimitResetUse {

    /// When each of `accounts` had a fall in a fixed window near one of
    /// `times`: what tells a use of this account's reset from Anthropic
    /// resetting everyone, for a view that has only this account loaded.
    ///
    /// A few hundred rows per account and time, on the
    /// `(accountId, window, sampledAt)` index, and only asked when a use was
    /// found, which is rare. Reads only, on the caller's context, off the
    /// main actor.
    static func fallsElsewhere(
        in context: ModelContext, accounts: [String], near times: [Date]
    ) -> [Date] {
        guard !accounts.isEmpty, !times.isEmpty else { return [] }
        let windows: [(name: String, duration: TimeInterval)] = [
            (RateLimitWindowName.sevenDay, 7 * 86400),
            (RateLimitWindowName.fiveHour, 5 * 3600),
        ]
        // Wide enough to hold the reading before a fall and the one after.
        let margin = sharedWithin + 1800
        var found: [Date] = []
        for account in accounts {
            for time in times {
                let from = time.addingTimeInterval(-margin)
                let to = time.addingTimeInterval(margin)
                for window in windows {
                    let name = window.name
                    let predicate = #Predicate<RateLimitSample> {
                        $0.accountId == account && $0.window == name
                            && $0.sampledAt >= from && $0.sampledAt <= to
                    }
                    var descriptor = FetchDescriptor<RateLimitSample>(
                        predicate: predicate, sortBy: [SortDescriptor(\.sampledAt, order: .forward)])
                    descriptor.fetchLimit = 2_000
                    guard let rows = try? context.fetch(descriptor) else { continue }
                    let readings = rows.map {
                        Reading(at: $0.sampledAt, percent: $0.usedPercentage, resetsAt: $0.resetsAt)
                    }
                    for use in detect(in: readings, duration: window.duration)
                    where abs(use.at.timeIntervalSince(time)) <= sharedWithin {
                        found.append(use.at)
                    }
                }
            }
        }
        return found
    }
}
