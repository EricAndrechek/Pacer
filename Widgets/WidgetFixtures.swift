import Foundation
import SwiftUI
import WidgetKit
import PacerCore
import PacerUI

/// What the README's pictures of the widgets show: an invented file, through the same code as
/// a real one.
///
/// Two use it: the app's screenshot mode renders
/// the views directly (the widget-picker and scoped mockups), and
/// `ReadmeShotWidget` — compiled into the extension only for the CI screenshot
/// build — serves them to WidgetKit Simulator for `docs/screenshots/widgets.png`
/// and `scoped-firstclass-widget.png` (bin/widgetkit-sim-shots.sh).
enum WidgetFixtures {
    /// Every widget the README screenshots photograph, each in the one family
    /// it is shown at. `id` is the stand-in's kind suffix (`ReadmeShot.<id>`),
    /// which bin/widgetkit-sim-shots.sh names; keep the two in step.
    static let readmeShots: [(id: String, family: WidgetFamily)] = [
        ("today", .systemSmall),
        ("pace-gauges", .systemMedium),
        ("live-session", .systemMedium),
        ("daily-chart", .systemMedium),
        ("top-projects", .systemMedium),
        // scoped-firstclass-widget.png: per-model windows, first-class.
        ("pace-chart-scoped", .systemLarge),
        ("pace-gauges-scoped", .systemLarge),
    ]

    /// The README's pinned instant, not the runner's clock: the fixtures'
    /// reset times, session start and chart days are drawn from it, so a run
    /// at any hour draws the same widgets (#154). See `pinClock`.
    private static let now = ScreenshotClock.fixedNow

    /// Put this process on the README's clock and time zone.
    ///
    /// The widget extension is launched by WidgetKit, so the environment the
    /// app's screenshot run is pinned with never reaches it. The views read
    /// "now" through `PacerClock` and format in the default time zone, and
    /// this sets both, once, at launch. Fixture builds only.
    static func pinClock() {
        PacerClock.pinned = ScreenshotClock.fixedNow
        if let zone = TimeZone(identifier: ScreenshotClock.timeZoneID) {
            NSTimeZone.default = zone
        }
    }

    private static var drawing: WidgetDrawing { WidgetDrawing(file: .invented(at: now), account: nil, now: now) }

    static var todayCost: TodayCostEntry { TodayCostEntry(drawing.usage(at: now), at: now) }
    static var liveSession: LiveSessionEntry { LiveSessionEntry(date: now, session: drawing.usage(at: now).session) }
    static var dailyChart: DailyChartEntry { DailyChartEntry(drawing.usage(at: now), range: .days14, at: now) }
    static var topProjects: TopProjectsEntry { TopProjectsEntry(drawing, range: .days7, project: nil, at: now) }
    static var limits: LimitsEntry { LimitsEntry(drawing.limits(at: now), at: now) }

    /// The one per-model window of the widget-picker mockups.
    static let fableKey = "weekly_scoped|Fable|"

    /// With the windows that the Edit sheet of the mockups is set to. (Large ignores them and
    /// shows every one.)
    static func limits(left: String, right: String) -> LimitsEntry {
        LimitsEntry(drawing.limits(at: now), left: left, right: right, at: now)
    }
}

#if PACER_WIDGET_FIXTURES
// MARK: - README screenshot widget (CI screenshot builds only)

/// The README's widgets, as WidgetKit Simulator photographs them
/// (bin/widgetkit-sim-shots.sh).
///
/// Why stand-ins rather than the real widget types: each README shot needs one
/// widget in one family over fixture data, and the fixture build must not
/// contain the real widgets at all. What each renders is the
/// real widget view, in the real extension, laid out and drawn by WidgetKit;
/// only this wrapper is not the shipping `Widget`. It mirrors the one
/// configuration modifier that affects rendering — every Pacer widget opts out
/// of the system content margins — so keep it in step if that changes.
///
/// Compiled in only with `PACER_WIDGET_FIXTURES`, which only the README
/// screenshot workflow sets (an xcconfig over the whole build), so no build
/// that ships contains it — a stray setting on somebody's Mac can never put
/// fake numbers on their desktop.
protocol ReadmeShotWidget: Widget {
    /// Index into `WidgetFixtures.readmeShots`.
    static var index: Int { get }
}

extension ReadmeShotWidget {
    var body: some WidgetConfiguration {
        let (id, family) = WidgetFixtures.readmeShots[Self.index]
        // `ReadmeShot.<id>`: its own kind (a bundle's kinds must differ), a
        // stable one for `_XCWidgetKind` to name; the one family the README
        // shows it in. No display name: WidgetKit trapped (on the CI runner,
        // while listing the bundle) on an interpolated one, and nothing
        // shows it here.
        return StaticConfiguration(kind: "ReadmeShot.\(id)", provider: ReadmeShotProvider()) { _ in
            ReadmeShotView(id: id)
        }
        .supportedFamilies([family])
        .contentMarginsDisabled()
    }
}

struct ReadmeShot0: ReadmeShotWidget { static let index = 0 }
struct ReadmeShot1: ReadmeShotWidget { static let index = 1 }
struct ReadmeShot2: ReadmeShotWidget { static let index = 2 }
struct ReadmeShot3: ReadmeShotWidget { static let index = 3 }
struct ReadmeShot4: ReadmeShotWidget { static let index = 4 }
struct ReadmeShot5: ReadmeShotWidget { static let index = 5 }
struct ReadmeShot6: ReadmeShotWidget { static let index = 6 }

struct ReadmeShotEntry: TimelineEntry { let date: Date }

struct ReadmeShotProvider: TimelineProvider {
    func placeholder(in context: Context) -> ReadmeShotEntry { ReadmeShotEntry(date: ScreenshotClock.fixedNow) }
    func getSnapshot(in context: Context, completion: @escaping (ReadmeShotEntry) -> Void) {
        completion(ReadmeShotEntry(date: ScreenshotClock.fixedNow))
    }
    func getTimeline(in context: Context, completion: @escaping (Timeline<ReadmeShotEntry>) -> Void) {
        completion(Timeline(entries: [ReadmeShotEntry(date: ScreenshotClock.fixedNow)], policy: .never))
    }
}

/// The real widget view for shot `id`, over its fixture entry. The family is
/// the one WidgetKit renders it in, as on a desktop — never forced.
struct ReadmeShotView: View {
    let id: String
    var body: some View {
        shot
            // `Text(date, style: .time)` formats in SwiftUI's environment time
            // zone, which WidgetKit's host supplies. `pinClock` pins the
            // process default, which that never reads: the session widget's
            // start time came out in the runner's UTC (#154).
            .environment(\.timeZone, TimeZone(identifier: ScreenshotClock.timeZoneID) ?? .current)
    }

    @ViewBuilder private var shot: some View {
        switch id {
        case "today": TodayCostWidgetView(entry: WidgetFixtures.todayCost)
        case "pace-gauges": PaceGaugesWidgetView(entry: WidgetFixtures.limits)
        case "live-session": LiveSessionWidgetView(entry: WidgetFixtures.liveSession)
        case "daily-chart": DailyChartWidgetView(entry: WidgetFixtures.dailyChart)
        case "top-projects": TopProjectsWidgetView(entry: WidgetFixtures.topProjects)
        case "pace-chart-scoped": PaceChartWidgetView(entry: WidgetFixtures.limits)
        case "pace-gauges-scoped": PaceGaugesWidgetView(entry: WidgetFixtures.limits)
        default: Text(id)
        }
    }
}
#endif
