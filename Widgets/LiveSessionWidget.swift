import WidgetKit
import SwiftUI
import PacerCore
import PacerUI

/// "What am I burning right now" widget. Takes the session that was used last
/// and surfaces project name, cumulative tokens/cost, and top model. The other widgets are
/// aggregate views; this one is the real-time pulse you'd want on a
/// glanceable surface while actively coding.
///
/// Activity bands (for the colored leading dot + label):
///   - active : last sample ≤ 5 min ago    (green)
///   - recent : last sample ≤ 60 min ago   (yellow)
///   - idle   : older                      (secondary)

struct LiveSessionEntry: TimelineEntry {
    let date: Date
    let session: WidgetFile.Session?
}

struct LiveSessionProvider: TimelineProvider {
    func placeholder(in context: Context) -> LiveSessionEntry {
        let now = PacerClock.now
        return LiveSessionEntry(date: now, session: WidgetUsage(.invented(at: now), account: nil, at: now).session)
    }

    func getSnapshot(in context: Context, completion: @escaping (LiveSessionEntry) -> Void) {
        let drawing = WidgetDrawing()
        let session = drawing.usage(at: drawing.now).session
        completion(drawing.snapshot(of: WidgetKinds.liveSession, context) {
            LiveSessionEntry(date: $0, session: session)
        })
    }

    func getTimeline(in context: Context, completion: @escaping (Timeline<LiveSessionEntry>) -> Void) {
        let drawing = WidgetDrawing()
        let usage = drawing.usage(at: drawing.now)
        // It is recent and then idle some time later, without any news.
        let widget = PlacedWidget(kind: WidgetKinds.liveSession, size: WidgetSize(context.family))
        completion(drawing.timeline(of: widget, context, again: 300) {
            LiveSessionEntry(date: $0, session: usage.session)
        })
    }
}

// MARK: - Views

struct LiveSessionWidgetView: View {
    let entry: LiveSessionEntry
    /// For a render off-screen, where the environment has none.
    var forcedFamily: WidgetFamily? = nil
    @Environment(\.widgetFamily) private var family

    var body: some View {
        switch forcedFamily ?? family {
        case .systemSmall: small
        default:           medium
        }
    }

    @ViewBuilder
    private var small: some View {
        VStack(alignment: .leading, spacing: 0) {
            titleBar
            if let s = entry.session {
                Spacer(minLength: 6)
                // Project name as the second-tier hero — distinctive
                // info even when totals are quiet.
                Text(s.project ?? "(unknown)")
                    .font(.system(size: 17, weight: .semibold, design: .rounded))
                    .lineLimit(1)
                    .truncationMode(.middle)
                Text(pacerCost(s.costUSD))
                    .font(.system(size: 28, weight: .semibold, design: .rounded))
                    .monospacedDigit()
                    .foregroundStyle(.primary)
                Text("\(pacerTokens(s.totalTokens)) tokens")
                    .font(.caption)
                    .monospacedDigit()
                    .foregroundStyle(.secondary)
                Spacer(minLength: 0)
                smallFooter(for: s)
            } else {
                Spacer(minLength: 6)
                WidgetEmptyState(message: "No Claude Code activity yet.")
            }
        }
        .padding(WidgetStyle.smallPad)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .containerBackground(widgetCardBackground, for: .widget)
        .pacerWidgetTapURL(WidgetKinds.liveSession)
    }

    @ViewBuilder
    private var medium: some View {
        VStack(alignment: .leading, spacing: 6) {
            titleBar
            if let s = entry.session {
                Text(s.project ?? "(unknown)")
                    .font(.system(size: 16, weight: .semibold, design: .rounded))
                    .lineLimit(1)
                    .truncationMode(.middle)
                HStack(alignment: .firstTextBaseline, spacing: 14) {
                    statColumn(
                        value: pacerCost(s.costUSD),
                        label: s.model.map(pacerModelDisplayName) ?? "session"
                    )
                    Divider().frame(height: 30)
                    statColumn(
                        value: pacerTokens(s.totalTokens),
                        label: "tokens"
                    )
                }
                Spacer(minLength: 0)
                mediumFooter(for: s)
            } else {
                WidgetEmptyState(message: "No Claude Code activity yet.")
            }
        }
        .padding(WidgetStyle.mediumPad)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .containerBackground(widgetCardBackground, for: .widget)
        .pacerWidgetTapURL(WidgetKinds.liveSession)
    }

    private func statColumn(value: String, label: String) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(value)
                .font(.system(size: 26, weight: .semibold, design: .rounded))
                .monospacedDigit()
                .lineLimit(1)
                .minimumScaleFactor(0.7)
            Text(label)
                .font(.caption)
                .foregroundStyle(.tertiary)
                .lineLimit(1)
        }
    }

    @ViewBuilder
    private var titleBar: some View {
        let activity = entry.session.map { LiveSessionActivity.from(lastSeen: $0.lastActiveAt, now: entry.date) }
        WidgetTitleBar(
            title: "SESSION",
            dotColor: activity?.color
        ) {
            if let activity {
                Text(activity.label)
                    .font(.caption2)
                    .foregroundStyle(.tertiary)
            }
        }
    }

    @ViewBuilder
    private func smallFooter(for s: WidgetFile.Session) -> some View {
        let activity = LiveSessionActivity.from(lastSeen: s.lastActiveAt, now: entry.date)
        switch activity {
        case .active:
            Text("\(pacerShortDuration(s.lastActiveAt.timeIntervalSince(s.firstActiveAt))) elapsed")
                .font(.caption2)
                .foregroundStyle(.tertiary)
                .lineLimit(1)
        case .recent, .idle:
            // Keeps itself current between timeline refreshes (#318).
            Text("seen \(PacerReadAge.widgetText(s.lastActiveAt))")
                .font(.caption2)
                .foregroundStyle(.tertiary)
                .lineLimit(1)
        }
    }

    @ViewBuilder
    private func mediumFooter(for s: WidgetFile.Session) -> some View {
        let activity = LiveSessionActivity.from(lastSeen: s.lastActiveAt, now: entry.date)
        HStack(spacing: 8) {
            switch activity {
            case .active:
                Text("\(pacerShortDuration(s.lastActiveAt.timeIntervalSince(s.firstActiveAt))) elapsed")
            case .recent, .idle:
                Text("last seen \(PacerReadAge.widgetText(s.lastActiveAt))")
            }
            Spacer()
            // Show the started-at clock time on medium so the user
            // can place the session in their day.
            Text(s.firstActiveAt, style: .time)
                .foregroundStyle(.tertiary)
        }
        .font(.caption2)
        .foregroundStyle(.secondary)
    }
}

// MARK: - Configuration

struct LiveSessionWidget: Widget {
    let kind: String = WidgetKinds.liveSession

    var body: some WidgetConfiguration {
        StaticConfiguration(kind: kind, provider: LiveSessionProvider()) { entry in
            LiveSessionWidgetView(entry: entry)
        }
        .configurationDisplayName("Current session")
        .description("Project, tokens, cost, and freshness for the most-recent Claude Code session.")
        .supportedFamilies([.systemSmall, .systemMedium])
        .contentMarginsDisabled()
    }
}
