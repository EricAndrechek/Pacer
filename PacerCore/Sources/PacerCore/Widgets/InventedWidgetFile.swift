import Foundation

extension WidgetFile {
    /// Of somebody who works a lot, as of `moment`: for a widget that macOS has nothing to draw
    /// of yet, and for the pictures in the README. The numbers fit each other, as the widgets are
    /// seen side by side: the projects of a day cost what the day did, and a session less.
    ///
    /// With `estimates`, the daemon has its estimate between two readings for the session and the
    /// week, for a picture of how they look (`make render-live PAGES=widgets`).
    public static func invented(at moment: Date, estimates: Bool = false, calendar: Calendar = .current) -> WidgetFile {
        let shares: KeyValuePairs = [
            "storefront": 0.36, "billing-api": 0.18, "mobile-app": 0.14, "docs-site": 0.10,
            "infra": 0.08, "docs-next": 0.045, "search-index": 0.03, "design-tokens": 0.02,
            "cli-tools": 0.015, "notebooks": 0.01, "playground": 0.01, "dotfiles": 0.01,
        ]
        let tokensPerUSD = 710_000.0
        let days = (0..<14).map { index -> Day in
            let date = calendar.date(byAdding: .day, value: index - 13, to: moment) ?? moment
            // Less at the weekend, and one day on which much was done.
            var cost = calendar.isDateInWeekend(date) ? 34.0 : 120
            cost *= 0.7 + 0.7 * Double((index * 7 + 3) % 11) / 11
            if index == 9 { cost *= 2.6 }
            if index == 13 { cost = 124 }
            return Day(
                date: DayKey.of(date, in: calendar), costUSD: cost, totalTokens: Int64(cost * tokensPerUSD),
                models: ["claude-opus-4-8": cost * 0.73, "claude-sonnet-5": cost * 0.24, "claude-haiku-4-5": cost * 0.03],
                projects: Dictionary(uniqueKeysWithValues: shares.map { ($0.key, cost * $0.value) }))
        }
        let session = Session(
            project: "storefront", model: "claude-opus-4-8", costUSD: 71, totalTokens: Int64(71 * tokensPerUSD),
            firstActiveAt: moment.addingTimeInterval(-6.5 * 3600), lastActiveAt: moment.addingTimeInterval(-30))
        let week: TimeInterval = 7 * 86_400
        // As the daemon writes them: cut to a tenth, and for the hour after the reading.
        let until = moment.addingTimeInterval(40 * 60)
        let account = Account(
            id: "invented",
            windows: [
                window("five_hour", "5-hour", "session", lasting: 5 * 3600, at: 32, moment,
                       estimate: estimates ? 33.4 : nil, until: until),
                window("seven_day", "7-day", "weekly", lasting: week, at: 62, moment,
                       estimate: estimates ? 62.0 : nil, until: until),
                // One and no more, as that is what people have.
                window("weekly_scoped|Fable|", "Fable", "weekly", lasting: week, at: 49, moment, isScoped: true),
            ],
            session: session, days: days)
        return WidgetFile(
            version: version, activeAccountId: account.id, accounts: [account],
            projects: shares.map { Project(id: $0.key, name: $0.key) })
    }

    /// With about two thirds of its time gone.
    private static func window(
        _ identity: String, _ label: String, _ group: String, lasting length: TimeInterval, at percent: Double,
        _ moment: Date, isScoped: Bool = false, estimate: Double? = nil, until: Date? = nil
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
            lengthSeconds: length, usedPercent: percent, resetsAt: reset, points: points,
            livePercentage: estimate, liveIsEstimate: estimate == nil ? nil : true, liveUntil: estimate == nil ? nil : until)
    }
}
