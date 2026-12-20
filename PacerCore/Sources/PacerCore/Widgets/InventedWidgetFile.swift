import Foundation

extension WidgetFile {
    /// Of somebody who works a lot, as of `moment`: for a widget that macOS has nothing to draw
    /// of yet, and for the pictures in the README.
    public static func invented(at moment: Date, calendar: Calendar = .current) -> WidgetFile {
        let projects = [
            ("atlas-api", 1284.0), ("ml-pipeline", 892), ("payments-svc", 613), ("web-dashboard", 421),
            ("docs-site", 90), ("search-index", 70), ("mobile-app", 55), ("infra", 45),
            ("billing", 30), ("design-tokens", 22), ("cli-tools", 16), ("notebooks", 12),
        ]
        let days = (0..<14).map { index -> Day in
            let date = calendar.date(byAdding: .day, value: index - 13, to: moment) ?? moment
            // Less at the weekend, and one day on which much was done.
            var cost = calendar.isDateInWeekend(date) ? 34.0 : 120
            cost *= 0.7 + 0.7 * Double((index * 7 + 3) % 11) / 11
            if index == 9 { cost *= 2.6 }
            return Day(
                date: DayKey.of(date, in: calendar), costUSD: index == 13 ? 124 : cost, totalTokens: 540_000,
                models: ["claude-opus-4-7": 90, "claude-sonnet-4-6": 30, "claude-haiku-4-5": 4],
                projects: index == 10 ? Dictionary(uniqueKeysWithValues: projects) : [:])
        }
        let session = Session(
            project: "atlas-api", model: "claude-opus-4-7", costUSD: 142, totalTokens: 9_400_000,
            firstActiveAt: moment.addingTimeInterval(-6.5 * 3600), lastActiveAt: moment.addingTimeInterval(-30))
        let week: TimeInterval = 7 * 86_400
        let account = Account(
            id: "invented",
            windows: [
                window("five_hour", "5-hour", "session", lasting: 5 * 3600, at: 32, moment),
                window("seven_day", "7-day", "weekly", lasting: week, at: 62, moment),
                // One and no more, as that is what people have.
                window("weekly_scoped|Fable|", "Fable", "weekly", lasting: week, at: 49, moment, isScoped: true),
            ],
            session: session, days: days)
        return WidgetFile(
            version: version, activeAccountId: account.id, accounts: [account],
            projects: projects.map { Project(id: $0.0, name: $0.0) })
    }

    /// With about two thirds of its time gone.
    private static func window(
        _ identity: String, _ label: String, _ group: String, lasting length: TimeInterval, at percent: Double,
        _ moment: Date, isScoped: Bool = false
    ) -> Window {
        let reset = moment.addingTimeInterval(length * 0.38)
        let points = (0..<12).map { index -> Point in
            let part = Double(index) / 11
            return Point(
                at: moment.addingTimeInterval(-length * 0.62 * (1 - part)),
                usedPercent: percent * part * (1.06 - 0.06 * part))
        }
        return Window(
            identity: identity, label: label, group: group, scoped: isScoped, isActive: isScoped,
            lengthSeconds: length, usedPercent: percent, resetsAt: reset, points: points)
    }
}
