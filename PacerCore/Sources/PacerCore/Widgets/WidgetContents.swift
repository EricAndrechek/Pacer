import Foundation

/// What the widgets show, to tell which of them have to be drawn again.
///
/// macOS draws a widget again some dozens of times a day and no more, so nobody asks for one that
/// would look the same. The daemon writes the file for any change in it.
public struct WidgetContents: Equatable, Sendable {
    private struct Limit: Equatable {
        let id: String
        let label: String
        let percent: Int
        let resetsAt: Double?
        let isActive: Bool

        init(_ limit: WidgetLimit) {
            id = limit.id
            label = limit.label
            percent = SafeInt.value(limit.percent ?? -1, rounding: .toNearestOrAwayFromZero)
            // To the nearest minute: the server says it anew each time, some seconds off.
            resetsAt = limit.resetsAt.map { ($0.timeIntervalSince1970 / 60).rounded() }
            isActive = limit.isActive
        }
    }

    private let limits: [Limit]
    private let session: WidgetFile.Session?
    private let isKnown: Bool
    private let today: WidgetUsage.Today?
    private let days: WidgetUsage.Days
    private let projects: [WidgetUsage.Project]

    public init(_ file: WidgetFile?, account: String?, at moment: Date) {
        let usage = WidgetUsage(file, account: account, at: moment)
        limits = WidgetLimits(file, account: account, at: moment).all.map(Limit.init)
        session = usage.session
        isKnown = usage.isKnown
        today = usage.today
        // As far as a widget can be set to look.
        days = usage.days(90)
        projects = usage.projects(inLast: 90)
    }

    /// The kinds (`WidgetKinds`) that look different from `before`; all of them without it.
    public func kinds(unlike before: WidgetContents?) -> [String] {
        guard let before else { return WidgetKinds.all }
        return WidgetKinds.all.filter { kind in
            switch kind {
            case WidgetKinds.paceChart, WidgetKinds.paceGauges: limits != before.limits
            case WidgetKinds.liveSession: session != before.session
            case WidgetKinds.todayCost: today != before.today
            case WidgetKinds.dailyChart: days != before.days || isKnown != before.isKnown
            case WidgetKinds.topProjects: projects != before.projects || isKnown != before.isKnown
            default: true
            }
        }
    }
}
