import Foundation
import PacerCore

// Made-up limits with the daemon's estimate between two readings, for `make render-live PAGES=live`:
// what the menu bar, its menu and the pace card look like with one, before an engine on the Mac
// gives any. Acme and Globex are nobody.

/// The cases there are, each as of `now`.
public enum LiveSamples {
    /// 42% read three minutes ago, 42.6% now, the next reading likely 42–44%.
    static func session(_ now: Date) -> MenuBarWindowItem {
        item(RateLimitWindowName.fiveHour, "5-hour", 42, readAgo: 180, resetsIn: 2 * 3600, now: now,
             live: LiveEstimate(percent: 42.6, isEstimate: true, until: now.addingTimeInterval(57 * 60), low: 42, high: 44))
    }

    /// An estimate on a whole number keeps its decimal: 61.0%.
    static func week(_ now: Date) -> MenuBarWindowItem {
        item(RateLimitWindowName.sevenDay, "7-day", 61, readAgo: 180, resetsIn: 3 * 86_400, now: now,
             live: LiveEstimate(percent: 61.0, isEstimate: true, until: now.addingTimeInterval(57 * 60)))
    }

    /// Nothing was spent of it since: the reading alone.
    static func fable(_ now: Date) -> MenuBarWindowItem {
        item("weekly_scoped|Fable|", "Fable", 16, readAgo: 180, resetsIn: 3 * 86_400, now: now, group: "weekly",
             isScoped: true, live: LiveEstimate(percent: 16, isEstimate: false, until: nil))
    }

    /// Read at 97% before its reset, and started anew from nothing after it.
    static func restarted(_ now: Date) -> MenuBarWindowItem {
        item(RateLimitWindowName.fiveHour, "5-hour", 97, readAgo: 50 * 60, resetsIn: -10 * 60, now: now,
             live: LiveEstimate(percent: 1.3, isEstimate: true, until: now.addingTimeInterval(10 * 60)))
    }

    /// At the limit nothing spent adds anything: the reading.
    static func full(_ now: Date) -> MenuBarWindowItem {
        item(RateLimitWindowName.sevenDay, "7-day", 100, readAgo: 120, resetsIn: 86_400, now: now,
             live: LiveEstimate(percent: 100, isEstimate: true, until: now.addingTimeInterval(58 * 60)))
    }

    /// An estimate whose hour is over, and nothing new was said: the reading again.
    static func ended(_ now: Date) -> MenuBarWindowItem {
        item("weekly_scoped|Fable|", "Fable", 30, readAgo: 65 * 60, resetsIn: 86_400, now: now, group: "weekly",
             isScoped: true, live: LiveEstimate(percent: 31.4, isEstimate: true, until: now.addingTimeInterval(-5 * 60)))
    }

    private static func item(
        _ key: String, _ name: String, _ read: Double, readAgo: TimeInterval, resetsIn: TimeInterval, now: Date,
        group: String = "", isScoped: Bool = false, live: LiveEstimate?
    ) -> MenuBarWindowItem {
        MenuBarWindowItem(
            key: key, displayName: name, usedPercentage: read, sampledAt: now.addingTimeInterval(-readAgo),
            resetsAt: now.addingTimeInterval(resetsIn),
            duration: key == RateLimitWindowName.fiveHour ? MenuBarWindows.fiveHourDuration : MenuBarWindows.sevenDayDuration,
            group: group, isScoped: isScoped, isActive: isScoped, live: live)
    }

    /// What the menu bar shows of one account.
    public static func label(at now: Date) -> ShownLimits {
        ShownLimits(windows: [session(now), week(now), fable(now)])
    }

    /// Two accounts: one at work, and one whose session reset since its reading.
    public static func menu(at now: Date) -> [MenuBlock] {
        [MenuBlock(id: "acme", name: "Acme", signedIn: true, clients: [], windows: [session(now), week(now), fable(now)]),
         MenuBlock(id: "globex", name: "Globex", signedIn: nil, clients: [],
                   windows: [restarted(now), full(now), ended(now)])]
    }

    /// The pace card's columns, one of each case.
    public static func columns(at now: Date) -> [PaceCard.Limit] {
        [session(now), week(now), fable(now), restarted(now), full(now), ended(now)].enumerated().map { index, item in
            PaceCard.Limit(
                id: "\(index)|\(item.key)", account: nil, window: item.key, name: item.displayName,
                duration: item.duration, isScoped: item.isScoped,
                used: item.usedPercentage, readAt: item.sampledAt, resetsAt: item.resetsAt, isActive: item.isActive,
                severity: nil, whyStale: nil, resetEarlyAt: nil, burnPerHour: nil, line: nil, earlyReset: nil,
                live: item.live)
        }
    }
}
