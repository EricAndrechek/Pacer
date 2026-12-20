import Foundation
import PacerClient
import PacerCore
import PacerUI

// The first card of a period (History's range, a day, a project), from what `/v1/usage` answers by
// day or by hour. The same on every screen, so that their strips say the same thing.

public extension PacerSummaryModel {
    /// - Parameters:
    ///   - rows: of `grain: .day`, by whatever there is.
    ///   - first: the period's first day. Nil for all there ever was, which begins with the first
    ///     day that something was used on.
    /// - Returns: nil when nothing was used.
    static func days(_ rows: [Usage.Row], from first: String?, stats: [PacerSummaryFact], now: Date) -> Self? {
        var whole = CostBreakdown.zero
        var costs: [String: Double] = [:]
        for row in rows {
            guard let day = row.date else { continue }
            whole += row.breakdown
            costs[day, default: 0] += row.costUSD ?? 0
        }
        guard let earliest = costs.keys.min(), let latest = costs.keys.max() else { return nil }
        let today = DayKey.of(now)
        let year = Calendar.current.component(.year, from: now)
        let activity = PeriodActivity.days(active: Set(costs.keys), cost: costs,
                                           from: first ?? earliest, through: max(today, latest))
        return PacerSummaryModel(
            breakdown: whole, pricePendingModels: rows.pendingModels, stats: stats, activity: activity,
            span: pacerActivitySpan(activity) { pacerFactDay($0, currentYear: year) },
            axis: pacerDayAxis(activity, today: today, currentYear: year),
            cellHelp: pacerActivityCellHelp(activity, currentYear: year))
    }

    /// One day, of `grain: .hour`. Also one that nothing was used on.
    static func hours(_ rows: [Usage.Row], stats: [PacerSummaryFact], now: Date) -> Self {
        var whole = CostBreakdown.zero
        var costs: [Int: Double] = [:]
        for row in rows {
            guard let at = row.at else { continue }
            whole += row.breakdown
            // On the day that the clocks go back, two hours are one here.
            costs[Calendar.current.component(.hour, from: at), default: 0] += row.costUSD ?? 0
        }
        let activity = PeriodActivity.hours(active: Set(costs.keys), cost: costs)
        return PacerSummaryModel(
            breakdown: whole, pricePendingModels: rows.pendingModels, stats: stats, activity: activity,
            span: pacerActivitySpan(activity) { pacerHourLabel(Int($0) ?? 0) },
            axis: pacerHourAxis(),
            cellHelp: pacerActivityCellHelp(activity, currentYear: Calendar.current.component(.year, from: now)))
    }
}
