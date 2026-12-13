import Foundation

/// Lets `chart_share_shown` through once per chart per calendar day. The share
/// control is redrawn constantly, so the caller asks on a hover and this
/// answers yes only the first time that day. The last day sent lives in the
/// private store (nothing displays it, only the app writes it).
public enum ChartShareShownGate {
    static func key(_ chart: AnalyticsEvent.ShareChart) -> String { "analytics.chartShareShown.\(chart.rawValue)" }

    /// True, and remembers `now`'s day, if this chart has not been reported today.
    public static func take(_ chart: AnalyticsEvent.ShareChart, now: Date = Date(),
                            calendar: Calendar = .pacerGregorian,
                            store: UserDefaults = PacerPreferences.privateStore) -> Bool {
        let day = CheckInFields.format(now, calendar: calendar)
        if store.string(forKey: key(chart)) == day { return false }
        store.set(day, forKey: key(chart))
        return true
    }

    /// Sends `chart_share_shown` if today's is still owed.
    public static func report(_ chart: AnalyticsEvent.ShareChart) {
        if take(chart) { Analytics.capture(.chartShareShown(chart: chart)) }
    }
}
