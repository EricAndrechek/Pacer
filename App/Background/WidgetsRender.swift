import PacerCore
import PacerUI
import SwiftUI
import WidgetKit

/// Every widget in every size, for `LiveRenderMode`: of the file at `PACER_WIDGET_FILE`, or as
/// good as none. `bin/dev-invented.py` has its daemon write one.
enum WidgetsRender {
    /// Three of the medium ones side by side.
    static let width: CGFloat = 3 * 344 + 4 * 20

    @MainActor
    static func sheet(account: String?) -> some View {
        Sheet(drawing: WidgetDrawing(account: account))
    }

    /// With the daemon's estimate between two readings, on the made-up history.
    @MainActor
    static var estimates: some View {
        let now = PacerClock.now
        return Sheet(drawing: WidgetDrawing(file: .invented(at: now, estimates: true), account: nil, now: now))
    }

    /// What is seldom so, or needs a widget that somebody set up.
    @MainActor
    static var states: [(name: String, view: AnyView)] {
        let now = PacerClock.now
        let file = WidgetFile.read()
        let drawing = WidgetDrawing(file: file, account: nil, now: now)
        let week = drawing.limits(at: now)
        let dearest = drawing.usage(at: now).projects(inLast: 7).first
        return [
            ("nothing", AnyView(Sheet(drawing: WidgetDrawing(file: nil, account: nil, now: now)))),
            // In eight days every limit was reset, and nobody has used anything.
            ("later", AnyView(Sheet(drawing: WidgetDrawing(
                file: file, account: nil, now: now.addingTimeInterval(8 * 86_400))))),
            ("set", AnyView(HStack(spacing: 20) {
                Tile(.systemMedium) {
                    PaceChartWidgetView(
                        entry: LimitsEntry(week, left: "seven_day", right: week.all.last?.id, at: now),
                        forcedFamily: .systemMedium)
                }
                ForEach([WidgetFamily.systemMedium, .systemLarge], id: \.self) { family in
                    Tile(family) {
                        TopProjectsWidgetView(
                            entry: TopProjectsEntry(drawing, range: .days30, project: dearest?.id, at: now),
                            forcedFamily: family)
                    }
                }
            }.padding(20))),
        ]
    }

    private struct Sheet: View {
        let drawing: WidgetDrawing

        var body: some View {
            let now = drawing.now
            let limits = LimitsEntry(drawing.limits(at: now), at: now)
            let usage = drawing.usage(at: now)
            let session = LiveSessionEntry(date: now, session: usage.session)
            let daily = DailyChartEntry(usage, range: .days14, at: now)
            let projects = TopProjectsEntry(drawing, range: .days7, project: nil, at: now)
            VStack(alignment: .leading, spacing: 20) {
                HStack(spacing: 20) {
                    Tile(.systemSmall) { TodayCostWidgetView(entry: TodayCostEntry(usage, at: now)) }
                    Tile(.systemSmall) { PaceGaugesWidgetView(entry: limits, forcedFamily: .systemSmall) }
                    Tile(.systemSmall) { PaceChartWidgetView(entry: limits, forcedFamily: .systemSmall) }
                    Tile(.systemSmall) { LiveSessionWidgetView(entry: session, forcedFamily: .systemSmall) }
                }
                HStack(spacing: 20) {
                    Tile(.systemMedium) { PaceGaugesWidgetView(entry: limits, forcedFamily: .systemMedium) }
                    Tile(.systemMedium) { PaceChartWidgetView(entry: limits, forcedFamily: .systemMedium) }
                    Tile(.systemMedium) { LiveSessionWidgetView(entry: session, forcedFamily: .systemMedium) }
                }
                HStack(spacing: 20) {
                    Tile(.systemMedium) { DailyChartWidgetView(entry: daily, forcedFamily: .systemMedium) }
                    Tile(.systemMedium) { TopProjectsWidgetView(entry: projects, forcedFamily: .systemMedium) }
                }
                HStack(spacing: 20) {
                    Tile(.systemLarge) { PaceGaugesWidgetView(entry: limits, forcedFamily: .systemLarge) }
                    Tile(.systemLarge) { PaceChartWidgetView(entry: limits, forcedFamily: .systemLarge) }
                    Tile(.systemLarge) { DailyChartWidgetView(entry: daily, forcedFamily: .systemLarge) }
                }
                Tile(.systemLarge) { TopProjectsWidgetView(entry: projects, forcedFamily: .systemLarge) }
            }
            .padding(20)
        }
    }

    /// As large as macOS draws it, and with the background that only macOS draws.
    private struct Tile<Content: View>: View {
        private let size: CGSize
        private let content: Content

        init(_ family: WidgetFamily, @ViewBuilder content: () -> Content) {
            size = switch family {
            case .systemSmall: CGSize(width: 164, height: 164)
            case .systemLarge: CGSize(width: 344, height: 344)
            default: CGSize(width: 344, height: 164)
            }
            self.content = content()
        }

        var body: some View {
            content
                .frame(width: size.width, height: size.height)
                .background(PacerDesign.cardBackground)
                .clipShape(.rect(cornerRadius: 22, style: .continuous))
        }
    }
}
