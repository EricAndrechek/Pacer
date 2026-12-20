import PacerCore
import SwiftUI
import WidgetKit

/// What each of the widgets is drawn from: the daemon's file as it is when macOS asks, and the
/// account that is chosen in the app. Nothing else is opened.
///
/// macOS draws all that a timeline has ahead of time. So what a widget shows is worked out for
/// the date of its entry, and no view in here asks what time it is.
struct WidgetDrawing {
    let file: WidgetFile?
    let account: String?
    let now: Date
    /// No wall clock, which can be set back in the middle of it.
    private let began = ContinuousClock.now

    init(file: WidgetFile? = .read(), account: String? = UsageScope.storedAccountId, now: Date = PacerClock.now) {
        self.file = file
        self.account = account
        self.now = now
    }

    func limits(at moment: Date) -> WidgetLimits { WidgetLimits(file, account: account, at: moment) }

    func usage(at moment: Date) -> WidgetUsage { WidgetUsage(file, account: account, at: moment) }

    /// As it is now, and as it will be at each of `changes` if nobody asks again by then. After
    /// `interval` macOS is to ask again, as the daemon goes on when the app is closed and then
    /// nobody says that there is news.
    func timeline<Entry: TimelineEntry>(
        of kind: String, _ context: TimelineProviderContext, again interval: TimeInterval,
        changes: [Date], _ entry: (Date) -> Entry
    ) -> Timeline<Entry> {
        let next = now.addingTimeInterval(interval)
        let entries = [entry(now)] + Set(changes).filter { $0 > now }.sorted().map(entry)
        record(.timeline, kind, context, next: next)
        return Timeline(entries: entries, policy: .after(next))
    }

    func snapshot<Entry: TimelineEntry>(
        of kind: String, _ context: TimelineProviderContext, _ entry: (Date) -> Entry
    ) -> Entry {
        let drawn = entry(now)
        record(.snapshot, kind, context, next: nil)
        return drawn
    }

    /// For the app, which says each hour how many of the widgets that it asked for were drawn.
    private func record(
        _ event: WidgetRefreshLog.Event, _ kind: String, _ context: TimelineProviderContext, next: Date?
    ) {
        // Not those of the README's pictures.
        guard PacerClock.pinned == nil else { return }
        let took = began.duration(to: .now) / .milliseconds(1)
        WidgetRefreshLog.record(event, kind: kind, family: "\(context.family)", next: next, ms: Int(took))
    }
}
