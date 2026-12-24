import Foundation
import PacerCore
import PacerFeed
import PacerUI
import WidgetKit

/// Has the widgets drawn again when they would look different.
///
/// macOS draws a widget when its timeline says so or when the app asks, and each time starts the
/// widgets' program. So the app asks for a kind only when one of its placed widgets would show
/// something else than it shows now: its words as they are written and what it draws, to the
/// pixel (`WidgetLook`), against the timeline it was last handed (`WidgetsHanded`). What changes
/// by the clock alone is in that timeline, and what counts by itself ("resets in 2 hr") needs
/// none. The daemon writes the widgets' file for any change in it; most of those change nothing
/// that a widget shows.
///
/// While the app runs it promises the widgets to say so (`WidgetNews`), and their timelines ask
/// for nothing by the clock: every five minutes before, seen or not.
///
/// Nothing is asked while every display sleeps or the screen is locked, when no widget can be
/// seen (#428), as `CoreFeed` tells nothing then. The daemon writes the widgets' file all the same.
///
/// **Only for widgets that are placed.** macOS is asked which are on a screen, in which size and
/// set to what (`getCurrentConfigurations`), at launch, every ten minutes, and when the widgets'
/// file changes while none is known (`WidgetReloads`).
///
/// **What is asked against what is granted (#318).** The extension records
/// every timeline macOS actually asks it for in the App Group's
/// `widget-refreshes.log` (`WidgetRefreshLog`). Requests are not logged one by
/// one (they were 90% of the log); once an hour the two meet in one line: `[Widgets] last hour: requested 41, granted 6 (PaceGauges 3 ·
/// PaceChart 2 · LiveSession 1); last 24 h granted 74`.
@MainActor
final class WidgetRefreshCoordinator {
    private lazy var reloads = WidgetReloads { [weak self] kind in self?.ask(for: kind) }
    private var handed = WidgetsHanded()
    /// As macOS said they are placed; every kind in every size until it has.
    private var placed = PlacedWidget.all
    /// The file as the last look found it, and whose account that look was for.
    private var seen: (file: WidgetFile?, account: String?) = (nil, nil)
    /// Waits for the moment at which a timeline is used up.
    private var refill: Task<Void, Never>?
    /// When each reload in the last hour was sent, for the hourly summary.
    private var recentRequests: [Date] = []
    /// Whether a failed ask of which kinds are placed was logged this run.
    private var askFailureLogged = false

    /// Until the app ends.
    func start() {
        // Before anything is handed: a timeline that finds no promise asks by the clock.
        promise()
        Task {
            await refreshPlaced(widgetsChanged: false)
            await look()
            for await _ in CoreFeed.shared.changes(of: [.widgets]) {
                await refreshPlaced(widgetsChanged: true)
                await look()
            }
        }
        Task {
            while true {
                try? await Task.sleep(for: .seconds(WidgetReloads.askEvery))
                await ViewRefreshGate.shared.untilAwake()
                await refreshPlaced(widgetsChanged: false)
            }
        }
        Task {
            while true {
                try? await Task.sleep(for: .seconds(3600))
                // Seen or not: a timeline that is made behind a lock goes by it too.
                promise()
                await logSummary()
            }
        }
        followScope()
    }

    /// The app ends, and the daemon goes on: the widgets ask by themselves from here on.
    func stop() {
        WidgetNews.takeBack()
        WidgetCenter.shared.reloadAllTimelines()
    }

    /// Says to the widgets that the app tells them what is new. When there was no promise (the
    /// Mac slept through the last one), the timelines that were made meanwhile ask by the clock,
    /// and are made again.
    private func promise() {
        let hadNone = WidgetNews.appTells(at: Date()) == nil
        guard WidgetNews.renewIfDue(at: Date()), hadNone, !handed.isEmpty else { return }
        handed = WidgetsHanded()
        Task { await look() }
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
        let (placed, handed) = (placed, handed)
        let (file, kinds) = await Task.detached(priority: .utility) {
            let file = WidgetFile.read()
            return (file, handed.kinds(toReloadOf: placed, file, account: account, at: PacerClock.now))
        }.value
        // Right after Pacer came, the daemon's file is not there or still empty. Asked for then, the
        // widgets would be drawn empty, and once more only a minute later.
        guard !handed.isEmpty || !(file?.isEmpty ?? true) else { return }
        // Another was chosen meanwhile, and that one is looked at by itself.
        guard account == UsageScope.shared.accountId else { return }
        seen = (file, account)
        for kind in WidgetKinds.all where kinds.contains(kind) { reloads.request(kind) }
    }

    /// `WidgetReloads` sends it: now, or as one when the kind's interval is over.
    private func ask(for kind: String) {
        WidgetCenter.shared.reloadTimelines(ofKind: kind)
        let now = Date()
        recentRequests.removeAll { now.timeIntervalSince($0) >= 3600 }
        recentRequests.append(now)
        // What the widgets' program makes of the file is what they show from here on. Each change
        // of the file is looked at, so the one that was seen last is the one it reads; should it
        // read a later one, that one's change is looked at in a moment, against this.
        handed.hand(kind, to: placed, seen.file, account: seen.account, at: PacerClock.now)
        handNextWhenUsedUp()
    }

    /// A pace chart's timeline holds some of the moments at which its pace is a percent further.
    /// When they are used up it is handed the next ones: once somebody can see it.
    private func handNextWhenUsedUp() {
        refill?.cancel()
        guard let usedUp = handed.usedUp(of: placed) else { return }
        refill = Task { [weak self] in
            try? await Task.sleep(for: .seconds(max(0, usedUp.timeIntervalSince(PacerClock.now)) + 1))
            guard !Task.isCancelled else { return }
            await ViewRefreshGate.shared.untilAwake()
            await self?.look()
        }
    }

    /// Asks macOS which widgets are placed, when `WidgetReloads` says it is time. A failed ask keeps
    /// what was known: at first nothing is, and then every kind is requested, as before.
    private func refreshPlaced(widgetsChanged: Bool) async {
        guard reloads.shouldAsk(at: Date(), widgetsChanged: widgetsChanged) else { return }
        let widgets: [PlacedWidget]? = await withCheckedContinuation { continuation in
            // Called on any thread: only plain values leave it.
            WidgetCenter.shared.getCurrentConfigurations { result in
                continuation.resume(returning: (try? result.get())?.map(PlacedWidget.init))
            }
        }
        guard let widgets else {
            // Once a run, so that a macOS that will not say is seen in the log without filling it.
            if !askFailureLogged {
                askFailureLogged = true
                Log.write("Widgets", "macOS did not say which widgets are placed; reloads go to every kind")
            }
            return
        }
        placed = Array(Set(widgets))
        reloads.setPlaced(widgets.map(\.kind), at: Date())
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

extension PlacedWidget {
    /// As macOS says it is placed, with what somebody set in it.
    init(_ info: WidgetInfo) {
        self.init(kind: info.kind, size: WidgetSize(info.family))
        if let chart = info.widgetConfigurationIntent(of: PaceChartConfigurationIntent.self) {
            (left, right) = (chart.primaryWindow?.id, chart.secondaryWindow?.id)
        } else if let gauges = info.widgetConfigurationIntent(of: PaceGaugesConfigurationIntent.self) {
            (left, right) = (gauges.primaryWindow?.id, gauges.secondaryWindow?.id)
        } else if let daily = info.widgetConfigurationIntent(of: DailyChartConfigurationIntent.self) {
            days = daily.range.days
        } else if let projects = info.widgetConfigurationIntent(of: TopProjectsConfigurationIntent.self) {
            (days, project) = (projects.range.days, projects.pinnedProject?.id)
        }
    }
}
