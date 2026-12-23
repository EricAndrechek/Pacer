import AppIntents
import PacerCore
import SwiftUI
import WidgetKit

/// Of both widgets that show limits: the pace chart and the gauges.
struct LimitsEntry: TimelineEntry {
    let date: Date
    /// The large ones show all of them.
    let limits: WidgetLimits
    /// What the small one shows, and the medium one first.
    let left: WidgetLimit
    /// Nil for an account with a single limit: one card then, not the same one twice.
    let right: WidgetLimit?

    init(_ limits: WidgetLimits, left: String? = nil, right: String? = nil, at date: Date) {
        self.date = date
        self.limits = limits
        (self.left, self.right) = limits.pair(left, right)
    }
}

/// What a person sets in either of them.
protocol LimitsConfiguration {
    var primaryWindow: PaceWindowEntity? { get }
    var secondaryWindow: PaceWindowEntity? { get }
}

extension PaceChartConfigurationIntent: LimitsConfiguration {}
extension PaceGaugesConfigurationIntent: LimitsConfiguration {}

struct LimitsProvider<Configuration: WidgetConfigurationIntent & LimitsConfiguration>: AppIntentTimelineProvider {
    let kind: String

    func placeholder(in context: Context) -> LimitsEntry {
        let now = PacerClock.now
        return LimitsEntry(WidgetLimits(.invented(at: now), account: nil, at: now), at: now)
    }

    func snapshot(for configuration: Configuration, in context: Context) async -> LimitsEntry {
        let drawing = WidgetDrawing()
        return drawing.snapshot(of: kind, context) { entry(drawing, configuration, $0) }
    }

    func timeline(for configuration: Configuration, in context: Context) async -> Timeline<LimitsEntry> {
        let drawing = WidgetDrawing()
        // As often as limits are read, and anew where a limit resets or an estimate stops of itself.
        let limits = drawing.limits(at: drawing.now)
        return drawing.timeline(of: kind, context, again: 300, changes: limits.resets + limits.estimateEnds) {
            entry(drawing, configuration, $0)
        }
    }

    private func entry(_ drawing: WidgetDrawing, _ configuration: Configuration, _ date: Date) -> LimitsEntry {
        LimitsEntry(
            drawing.limits(at: date), left: configuration.primaryWindow?.id,
            right: configuration.secondaryWindow?.id, at: date)
    }
}
