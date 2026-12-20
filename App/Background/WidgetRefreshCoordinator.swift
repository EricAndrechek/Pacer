import Foundation
import PacerCore
import PacerFeed
import WidgetKit

/// Has the widgets drawn again when the daemon has news for them.
///
/// macOS draws a widget when its last timeline says so or when the app asks,
/// and of both it grants some dozens a day: whoever asks for more is ignored,
/// and the widgets stand still for hours. So this asks for the kinds that
/// would look different from before, and for none more often than its interval.
///
/// Nothing is asked while every display sleeps or the screen is locked, when
/// no widget can be seen (#428), as `CoreFeed` tells nothing then. The daemon
/// writes the widgets' file all the same.
///
/// **What is asked against what is granted (#318).** Every reload this sends
/// is logged (`[Widgets] reload requested: PaceGauges`), and the extension
/// records every timeline macOS actually asks it for in the App Group's
/// `widget-refreshes.log` (`WidgetRefreshLog`). Once an hour the two meet in
/// one line: `[Widgets] last hour: requested 41, granted 6 (PaceGauges 3 ·
/// PaceChart 2 · LiveSession 1); last 24 h granted 74`.
@MainActor
final class WidgetRefreshCoordinator {
    private lazy var reloads = WidgetReloads { [weak self] kind in self?.ask(for: kind) }
    private var shown: WidgetContents?
    /// When each reload in the last hour was sent, for the hourly summary.
    private var recentRequests: [Date] = []

    /// Until the app ends.
    func start() {
        Task {
            for await _ in CoreFeed.shared.changes(of: [.widgets]) { await look() }
        }
        Task {
            while true {
                try? await Task.sleep(for: .seconds(3600))
                await logSummary()
            }
        }
        followScope()
    }

    /// The widgets show the account that is chosen in the app.
    private func followScope() {
        withObservationTracking {
            _ = UsageScope.shared.accountId
        } onChange: { [weak self] in
            Task { @MainActor in
                self?.followScope()
                await self?.look()
            }
        }
    }

    private func look() async {
        MainThreadTrail.mark("widget reload")
        let account = UsageScope.shared.accountId
        let (contents, nothing) = await Task.detached(priority: .utility) {
            let now = PacerClock.now
            return (WidgetContents(.read(), account: account, at: now), WidgetContents(nil, account: account, at: now))
        }.value
        // Right after Pacer came, the daemon's file is not there or still empty. Asked for then, the
        // widgets would be drawn empty, and once more only a minute later.
        guard shown != nil || contents != nothing else { return }
        // Another was chosen meanwhile, and that one is looked at by itself.
        guard account == UsageScope.shared.accountId else { return }
        for kind in contents.kinds(unlike: shown) { reloads.request(kind) }
        shown = contents
    }

    private func ask(for kind: String) {
        WidgetCenter.shared.reloadTimelines(ofKind: kind)
        let now = Date()
        recentRequests.removeAll { now.timeIntervalSince($0) >= 3600 }
        recentRequests.append(now)
        Log.write("Widgets", "reload requested: \(WidgetRefreshLog.shortName(kind))")
    }

    /// The hourly line: reloads sent in the last hour, against the timelines
    /// the extension built (`WidgetRefreshLog`). The file is read off the
    /// main actor; it is at most `WidgetRefreshLog.byteCap`.
    private func logSummary() async {
        let now = Date()
        recentRequests.removeAll { now.timeIntervalSince($0) >= 3600 }
        let requested = recentRequests.count
        let summary = await Task.detached(priority: .utility) {
            WidgetRefreshLog.summary(entries: WidgetRefreshLog.entries(), requested: requested, now: now)
        }.value
        Log.write("Widgets", summary.text)
    }
}
