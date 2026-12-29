import Foundation
@testable import PacerUI
import Testing

/// The dashboard and a widget say the same of one reset at the same moment (#893): with 6.4 days
/// left the one said "in 6 days" and the other "in 7d".
@Suite struct WidgetCountdownTests {
    private let now = Date(timeIntervalSince1970: 1_798_510_000)
    private static let hour: TimeInterval = 3600
    /// In seconds: days, hours, minutes, and around each change of the unit.
    private static let distances: [TimeInterval] = [
        554_400, 522_000, 514_800, 216_000, 169_200, 108_000, 90_000, 86_400, 86_040,
        17_999, 9_360, 5_760, 3_600, 3_599, 2_431, 119, 61, 60, 59, 20
    ]

    /// "in 6d" as a widget says it.
    private func inWidget(_ left: TimeInterval, compact: Bool) -> String {
        let resetsAt = now.addingTimeInterval(left)
        return "in " + PacerCountdownUnit(from: now, to: resetsAt).style(compact: compact).format(now..<resetsAt)
    }

    @Test(arguments: distances)
    func aWidgetSaysWhatTheDashboardSays(_ left: TimeInterval) {
        let resetsAt = now.addingTimeInterval(left)
        #expect(inWidget(left, compact: true) == pacerRelative(resetsAt, style: .abbreviated, now: now))
        // Of the longer form the dashboard's has a point after some units: "in 2 hr.".
        #expect(inWidget(left, compact: false)
            == pacerRelative(resetsAt, style: .short, now: now).trimmingCharacters(in: ["."]))
    }

    /// The text in a widget goes on in the unit that it was drawn with, so it is drawn again in time.
    @Test func itGoesOnInTheNextUnitAsTheLastOneIsUp() {
        let end = now.addingTimeInterval(100 * Self.hour)
        let said = PacerCountdownUnit.steps(to: end).map { step in
            [step.addingTimeInterval(-1), step].map { moment in
                PacerCountdownUnit(from: moment, to: end).style(compact: true).format(moment..<end)
            }
        }
        #expect(said == [["1d", "23h"], ["1h", "59m"], ["1m", "59s"]])
    }

    /// A day on which the clocks change has 23 or 25 hours, and both count by the calendar.
    @Test func aDayIsOneOfTheCalendar() {
        for month in [3, 11] {
            for day in 5...16 {
                let end = Calendar.current.date(from: DateComponents(year: 2026, month: month, day: day, hour: 9))!
                for hours in [23.0, 24, 25, 47, 48, 49] {
                    let moment = end.addingTimeInterval(-hours * Self.hour)
                    let widget = PacerCountdownUnit(from: moment, to: end).style(compact: true).format(moment..<end)
                    #expect("in " + widget == pacerRelative(end, style: .abbreviated, now: moment), "\(moment) to \(end)")
                }
            }
        }
    }
}
