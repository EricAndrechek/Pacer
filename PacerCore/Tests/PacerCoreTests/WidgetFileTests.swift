import Foundation
import Testing
@testable import PacerCore
@testable import PacerUI

/// A whole file as the daemon writes it, of the history that its own tests have.
enum RecordedWidgetFile {
    static let one = "aaaaaaaa-1111-4111-8111-0000000000a1"
    static let other = "bbbbbbbb-2222-4222-8222-0000000000b2"

    static let text: Data = {
        let path = URL(filePath: #filePath)
            .appending(path: "../../../../core/crates/pacer/tests/screens/widgets.json").standardizedFileURL
        return (try? Data(contentsOf: path)) ?? Data()
    }()

    static func read() throws -> WidgetFile { try #require(WidgetFile(text)) }

    /// The same with something else in it.
    static func changed(_ change: (inout [String: Any]) -> Void) throws -> WidgetFile? {
        var all = try #require(JSONSerialization.jsonObject(with: text) as? [String: Any])
        change(&all)
        return WidgetFile(try JSONSerialization.data(withJSONObject: all))
    }

    static let calendar: Calendar = {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = .gmt
        return calendar
    }()
}

func moment(_ text: String) -> Date {
    (try? Date(text, strategy: .iso8601)) ?? .distantPast
}

@Suite("The widgets' file")
struct WidgetFileTests {
    private let now = moment("2026-10-15T20:00:00Z")
    private let calendar = RecordedWidgetFile.calendar

    private func limits(_ account: String? = nil, at text: String = "2026-10-15T20:00:00Z") throws -> WidgetLimits {
        WidgetLimits(try RecordedWidgetFile.read(), account: account, at: moment(text))
    }

    private func usage(_ account: String? = nil, at text: String = "2026-10-15T20:00:00Z") throws -> WidgetUsage {
        WidgetUsage(try RecordedWidgetFile.read(), account: account, at: moment(text), calendar: calendar)
    }

    // MARK: - Reading it

    @Test func whatCannotBeReadIsNoFile() throws {
        #expect(WidgetFile(Data()) == nil)
        #expect(WidgetFile(Data("{\"version\":1".utf8)) == nil)
        #expect(try RecordedWidgetFile.changed { $0["version"] = 2 } == nil)
        // What a later daemon of the same form adds.
        #expect(try RecordedWidgetFile.changed { $0["weather"] = ["sun": true] } == RecordedWidgetFile.read())
    }

    @Test func withoutAFileEveryWidgetIsEmpty() {
        let limits = WidgetLimits(nil, account: nil, at: now)
        #expect(limits.all.map(\.label) == ["5-hour", "7-day"])
        #expect(limits.all.allSatisfy { $0.state == .unread && $0.percent == nil })
        let usage = WidgetUsage(nil, account: nil, at: now, calendar: calendar)
        #expect(!usage.isKnown)
        #expect(usage.session == nil)
        #expect(usage.today == nil)
        #expect(usage.days(14).days.isEmpty)
        #expect(usage.projects(inLast: 7).isEmpty)
    }

    /// One that the app was set to and the daemon does not know, as while it reads everything anew.
    @Test func ofAnAccountThatIsNotInItNothingIsKnown() throws {
        let usage = try usage("cccccccc-3333-4333-8333-0000000000c3")
        #expect(!usage.isKnown)
        #expect(usage.today == nil)
        // Before the daemon has read anything.
        let early = try RecordedWidgetFile.changed { $0["accounts"] = [] }
        #expect(WidgetUsage(early, account: nil, at: now, calendar: calendar).today == nil)
    }

    /// No render and no test may read the one of this Mac.
    @Test func aTestHasNone() {
        #expect(WidgetFile.place == nil)
    }

    // MARK: - Limits

    @Test func thoseOfWhoIsLoggedIn() throws {
        let all = try limits().all
        #expect(all.map(\.id) == ["five_hour", "seven_day", "weekly_scoped|Fable|"])
        #expect(all.map(\.percent) == [37, 44, 16])
        #expect(all.map(\.isScoped) == [false, false, true])
        // One of five hours is left.
        #expect(abs(all[0].evenPercent - 80) < 1e-9)
        #expect(try limits(RecordedWidgetFile.other).all.map(\.percent) == [2, 5.5])
        // Nobody reads the limits of an account that nobody knows.
        #expect(try limits("unattributed").all.allSatisfy { $0.state == .unread })
    }

    @Test func aLimitIsEmptyFromTheMomentOfItsReset() throws {
        #expect(try limits(at: "2026-10-15T20:59:59Z").all[0].percent == 37)
        let later = try limits(at: "2026-10-15T21:00:00Z")
        #expect(later.all[0].state == .over)
        #expect(later.all[0].percent == 0)
        #expect(later.all[0].evenPercent == 0)
        #expect(later.all[1].percent == 44)
        #expect(try limits().resets.contains(moment("2026-10-15T21:00:00Z")))
        #expect(later.resets == [moment("2026-10-19T15:00:00Z"), moment("2026-10-19T15:00:00Z")])
    }

    @Test func oneThatNobodyUsesHasNoReset() throws {
        let file = try RecordedWidgetFile.changed { file in
            Self.change(&file, window: 0) {
                $0["resetsAt"] = nil
                $0["usedPercent"] = 0
            }
        }
        let limit = WidgetLimits(file, account: nil, at: now).all[0]
        #expect(limit.state == .idle(percent: 0))
        #expect(PaceChartView.Data(limit) == nil)
    }

    @Test func ofThoseOfOneModelTheOneInEffectIsFirst() throws {
        let file = try RecordedWidgetFile.changed { file in
            Self.change(&file) { windows in
                let model = windows[2]
                for (name, percent, isActive) in [("Opus", 60.0, false), ("Haiku", 5, true)] {
                    var more = model
                    more["identity"] = "weekly_scoped|\(name)|"
                    more["label"] = name
                    more["usedPercent"] = percent
                    more["isActive"] = isActive
                    windows.append(more)
                }
            }
        }
        let all = WidgetLimits(file, account: nil, at: now).all
        #expect(all.map(\.label) == ["5-hour", "7-day", "Haiku", "Opus", "Fable"])
    }

    @Test func aLimitOfOneModelHasTheNameThatPeopleKnow() throws {
        let file = try RecordedWidgetFile.changed { file in
            Self.change(&file, window: 2) {
                $0["label"] = "claude-fable-5"
                $0["identity"] = "weekly_scoped|claude-fable-5|"
            }
        }
        let limits = WidgetLimits(file, account: nil, at: now)
        #expect(limits.all.map(\.label) == ["5-hour", "7-day", "Fable 5"])
        // Also where a widget was set to it, and the account shown now has none.
        let elsewhere = WidgetLimits(file, account: RecordedWidgetFile.other, at: now)
        #expect(elsewhere.choice(for: "weekly_scoped|claude-fable-5|").name == "Fable 5")
    }

    @Test func aLineIsDrawnToNowAndNotOverAGap() throws {
        let line = try #require(PaceChartView.Data(limits().all[0]))
        #expect(line.cycleStart == moment("2026-10-15T16:00:00Z"))
        #expect(line.usedPct == 37)
        #expect(line.points.last == .init(time: now, value: 37))
        // Half an hour after the last reading nobody knows how it went on.
        let later = try #require(PaceChartView.Data(limits(at: "2026-10-15T20:26:00Z").all[0]))
        #expect(later.points.last?.gapBefore == true)
        // The points of a week are hours apart, and only the file knows where a gap was.
        let file = try RecordedWidgetFile.changed { file in
            Self.change(&file, window: 1) {
                $0["points"] = [["at": "2026-10-14T21:00:00Z", "usedPercent": 40],
                                ["at": "2026-10-15T19:55:00Z", "usedPercent": 44]]
            }
        }
        let week = try #require(PaceChartView.Data(WidgetLimits(file, account: nil, at: now).all[1]))
        #expect(week.runs.count == 1)
    }

    // MARK: - Usage

    @Test func todayEndsAtMidnight() throws {
        let today = try #require(try usage().today)
        #expect(abs(today.costUSD - (0.404489 + 0.034344)) < 1e-9)
        #expect(today.tokens == 691_066 + 107_522)
        #expect(today.models == 4)
        #expect(try usage().dayChanges == [moment("2026-10-16T00:00:00Z")])
        #expect(try usage(at: "2026-10-16T00:00:00Z").today == .init(costUSD: 0, tokens: 0, models: 0))
        #expect(try usage(RecordedWidgetFile.other).today?.models == 1)
    }

    @Test func theDaysOnWhichSomethingWasUsed() throws {
        let week = try usage().days(7)
        #expect(week.days.map(\.date).first == "2026-10-09")
        #expect(week.days.map(\.isToday) == Array(repeating: false, count: week.days.count - 1) + [true])
        #expect(abs(week.todayUSD - (0.404489 + 0.034344)) < 1e-9)
        #expect(abs(week.averageUSD * Double(week.days.count) - week.totalUSD) < 1e-9)
        #expect(week.dearestUSD == week.days.map(\.costUSD).max())
        // The day before the seven.
        #expect(try usage(at: "2026-10-16T12:00:00Z").days(7).days.first?.date != "2026-10-09")
        #expect(try usage().days(30).days.first?.date == "2026-09-28")
        #expect(try usage(at: "2026-10-16T12:00:00Z").days(7).todayUSD == 0)
    }

    @Test func theDearestProjectsOfSomeDays() throws {
        let projects = try usage().projects(inLast: 7)
        #expect(projects.map(\.name) == ["site", "api"])
        #expect(abs(projects[1].costUSD - (0.038 + 0.034344)) < 1e-9)
        #expect(try usage(RecordedWidgetFile.other).projects(inLast: 7).map(\.name) == ["api"])
        let days = try usage().days(7, of: "id-of-api")
        #expect(days.days.map(\.date) == ["2026-10-09", "2026-10-15"])
    }

    @Test func theLastSessionIsAtWorkAndThenRecentAndThenIdle() throws {
        let usage = try usage()
        #expect(usage.session?.project == "site")
        #expect(try self.usage(RecordedWidgetFile.other).session?.project == "api")
        let last = moment("2026-10-15T19:58:00Z")
        #expect(usage.sessionChanges == [last + 301, last + 3601])
        let drawn = ([now] + usage.sessionChanges).map { LiveSessionActivity.from(lastSeen: last, now: $0) }
        #expect(drawn == [.active, .recent, .idle])
    }

    // MARK: -

    // MARK: - The estimate between two readings

    /// "38%" with "read 37%" beside it, until the moment that the file says it stops: no file is
    /// written then, so the timeline has an entry for it. Whole, where the app has "37.6%": the
    /// daemon writes the file again when a whole percent moves, and a tenth would stand still
    /// until then.
    @Test func anEstimateIsDrawnUntilItStops() throws {
        func estimated(_ estimate: Double, at moment: Date? = nil) throws -> WidgetLimits {
            let file = try RecordedWidgetFile.changed { file in
                Self.change(&file, window: 0) {
                    $0["livePercentage"] = estimate
                    $0["liveIsEstimate"] = true
                    $0["liveUntil"] = "2026-10-15T20:40:00Z"
                }
            }
            return WidgetLimits(file, account: nil, at: moment ?? now)
        }
        let drawn = try estimated(37.6)
        let session = drawn.all[0]
        #expect(session.percent == 37)
        #expect(session.estimate == 38)
        #expect(session.shown == 38)
        #expect(session.readBeside == "read 37%")
        #expect(drawn.estimateEnds == [moment("2026-10-15T20:40:00Z")])
        // Rounded as the daemon compares what it wrote, and as a reading is shown. One that is the
        // number that was read is no other number: the reading, with nothing beside it, and no
        // moment at which anything would change.
        #expect(try estimated(38.4).all[0].shown == 38 && estimated(38.5).all[0].shown == 39)
        let same = try estimated(37.4)
        #expect(same.all[0].estimate == nil && same.all[0].shown == 37 && same.all[0].readBeside == nil)
        #expect(same.estimateEnds.isEmpty)
        // The others are as they were.
        #expect(drawn.all[1].estimate == nil && drawn.all[1].shown == 44 && drawn.all[1].readBeside == nil)
        let later = try estimated(37.6, at: moment("2026-10-15T20:40:00Z")).all[0]
        #expect(later.estimate == nil && later.shown == 37)
        // An older daemon's file has none of it.
        #expect(try limits().estimateEnds.isEmpty)
        #expect(try limits().all.allSatisfy { $0.estimate == nil })
    }

    @Test func theInventedFileHasEstimatesOnlyWhereAsked() {
        #expect(WidgetLimits(.invented(at: now), account: nil, at: now).all.allSatisfy { $0.estimate == nil })
        let shown = WidgetLimits(.invented(at: now, estimates: true), account: nil, at: now).all
        #expect(shown.map(\.estimate) == [33, 63, nil])
        #expect(shown.map(\.readBeside) == ["read 32%", "read 62%", nil])
    }

    private static func change(_ file: inout [String: Any], _ change: (inout [[String: Any]]) -> Void) {
        var accounts = file["accounts"] as? [[String: Any]] ?? []
        var windows = accounts[0]["windows"] as? [[String: Any]] ?? []
        change(&windows)
        accounts[0]["windows"] = windows
        file["accounts"] = accounts
    }

    private static func change(
        _ file: inout [String: Any], window: Int, _ change: (inout [String: Any]) -> Void
    ) {
        Self.change(&file) { change(&$0[window]) }
    }
}
