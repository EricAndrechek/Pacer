import Foundation
import Testing
@testable import PacerCore
@testable import PacerUI

/// Which widgets are asked for, and how often.
@Suite("Widgets drawn again")
@MainActor
struct WidgetReloadTests {
    private let now = moment("2026-10-15T20:00:00Z")

    /// Every kind in every size, as nobody set them, was handed the recorded file at `now`. Which
    /// kinds would look different with `change` in it, at `later`?
    private func kinds(at later: Date? = nil, account: String? = nil, _ change: (inout [String: Any]) -> Void) throws -> Set<String> {
        var handed = WidgetsHanded()
        let before = try RecordedWidgetFile.read()
        for kind in WidgetKinds.all { handed.hand(kind, to: PlacedWidget.all, before, account: account, at: now) }
        return handed.kinds(
            toReloadOf: PlacedWidget.all, try RecordedWidgetFile.changed(change), account: account, at: later ?? now)
    }

    private func changeAccount(_ file: inout [String: Any], _ change: (inout [String: Any]) -> Void) {
        var accounts = file["accounts"] as? [[String: Any]] ?? []
        change(&accounts[0])
        file["accounts"] = accounts
    }

    private func changeWindow(_ file: inout [String: Any], _ change: (inout [String: Any]) -> Void) {
        changeAccount(&file) { account in
            var windows = account["windows"] as? [[String: Any]] ?? []
            change(&windows[0])
            account["windows"] = windows
        }
    }

    private func changeToday(_ file: inout [String: Any], _ change: (inout [String: Any]) -> Void) {
        changeAccount(&file) { account in
            var days = account["days"] as? [[String: Any]] ?? []
            let today = days.firstIndex { $0["date"] as? String == "2026-10-15" } ?? days.count - 1
            change(&days[today])
            account["days"] = days
        }
    }

    @Test func onlyThoseThatWouldLookDifferent() throws {
        #expect(try kinds { _ in }.isEmpty)
        let limits = try kinds { file in changeWindow(&file) { $0["usedPercent"] = 41 } }
        #expect(limits == [WidgetKinds.paceChart, WidgetKinds.paceGauges])
        let session = try kinds { file in
            changeAccount(&file) { account in
                var session = account["session"] as? [String: Any] ?? [:]
                session["costUSD"] = (session["costUSD"] as? Double ?? 0) + 100
                account["session"] = session
            }
        }
        #expect(session == [WidgetKinds.liveSession])
        let renamed = try kinds { $0["projects"] = [["id": "id-of-api", "name": "API"], ["id": "id-of-site", "name": "site"]] }
        #expect(renamed == [WidgetKinds.topProjects])
    }

    /// As the daemon's first one is, which no widget has to be drawn for.
    @Test func anEmptyFileIsAsGoodAsNone() throws {
        let empty = try #require(try RecordedWidgetFile.changed { file in
            (file["accounts"], file["projects"], file["activeAccountId"]) = ([Any](), [Any](), nil)
        })
        #expect(empty.isEmpty)
        #expect(try !RecordedWidgetFile.read().isEmpty)
        for widget in PlacedWidget.all {
            #expect(widget.look(empty, account: nil, at: now) == widget.look(nil, account: nil, at: now))
        }
    }

    /// The server says the same reset some seconds off each time, and less than a pixel of a ring
    /// or a line is nothing that a widget shows.
    @Test func notForWhatNobodySees() throws {
        let same = try kinds { file in
            changeWindow(&file) { window in
                let used = window["usedPercent"] as? Double ?? 0
                let reset = try? Date(window["resetsAt"] as? String ?? "", strategy: .iso8601)
                window["usedPercent"] = used.rounded() - 0.004
                window["resetsAt"] = reset.map { $0.addingTimeInterval(7).formatted(.iso8601) }
            }
        }
        #expect(same.isEmpty)
        // A pixel of the small ring is a sixth of a percent, and that one is drawn.
        let pixel = try kinds { file in changeWindow(&file) { $0["usedPercent"] = ($0["usedPercent"] as? Double ?? 0) + 0.2 } }
        #expect(pixel.contains(WidgetKinds.paceGauges))
    }

    /// What was used moves with every request. "$3.8k", "12M tokens" and a bar of some hundred
    /// pixels do not: nobody asks macOS for those.
    @Test func aRequestMoreChangesNoWidget() throws {
        var cost = 0.0
        let little = try kinds { file in
            changeToday(&file) { day in
                cost = day["costUSD"] as? Double ?? 0
                day["costUSD"] = cost + 0.0004
                day["totalTokens"] = (day["totalTokens"] as? Int ?? 0) + 3
            }
        }
        #expect(cost > 0)
        #expect(little.isEmpty)
        // Enough to be written as another amount is another drawing of all that show today.
        let much = try kinds { file in changeToday(&file) { $0["costUSD"] = cost * 3 + 50 } }
        #expect(much.isSuperset(of: [WidgetKinds.todayCost, WidgetKinds.dailyChart]))
        #expect(!much.contains(WidgetKinds.paceChart) && !much.contains(WidgetKinds.liveSession))
    }

    /// What changes by the clock alone was handed with the timeline: the day that ends, the
    /// session that goes idle, the even pace a percent further. When those moments come the
    /// widget shows what a reload would, and nobody asks.
    @Test func whatTheClockChangesWasHandedAlready() throws {
        let file = try RecordedWidgetFile.read()
        var handed = WidgetsHanded()
        for kind in WidgetKinds.all { handed.hand(kind, to: PlacedWidget.all, file, account: nil, at: now) }
        // As far as the pace chart's moments go.
        let usedUp = try #require(handed.usedUp(of: PlacedWidget.all))
        #expect(usedUp > now.addingTimeInterval(600))
        for after: TimeInterval in [61, 400, 3700, usedUp.timeIntervalSince(now) - 5] {
            let kinds = handed.kinds(toReloadOf: PlacedWidget.all, file, account: nil, at: now.addingTimeInterval(after))
            #expect(kinds.isEmpty, "\(after) s later: \(kinds)")
        }
        // Then it is handed the next ones, and no other kind is drawn for that.
        #expect(handed.kinds(toReloadOf: PlacedWidget.all, file, account: nil, at: usedUp) == [WidgetKinds.paceChart])
        handed.hand(WidgetKinds.paceChart, to: PlacedWidget.all, file, account: nil, at: usedUp)
        #expect(handed.kinds(toReloadOf: PlacedWidget.all, file, account: nil, at: usedUp.addingTimeInterval(30)).isEmpty)
        #expect(try #require(handed.usedUp(of: PlacedWidget.all)) > usedUp)
        // The session's limit has reset, and the day is another one: all of that was in the timelines.
        let kinds = handed.kinds(toReloadOf: PlacedWidget.all, file, account: nil, at: now.addingTimeInterval(9 * 3600))
        #expect(kinds.isEmpty)
    }

    @Test func allOfThemAtFirstAndForAnotherAccount() throws {
        let file = try RecordedWidgetFile.read()
        var handed = WidgetsHanded()
        #expect(handed.isEmpty)
        #expect(handed.kinds(toReloadOf: PlacedWidget.all, file, account: RecordedWidgetFile.one, at: now) == Set(WidgetKinds.all))
        for kind in WidgetKinds.all { handed.hand(kind, to: PlacedWidget.all, file, account: RecordedWidgetFile.one, at: now) }
        #expect(handed.kinds(toReloadOf: PlacedWidget.all, file, account: RecordedWidgetFile.one, at: now).isEmpty)
        #expect(handed.kinds(toReloadOf: PlacedWidget.all, file, account: RecordedWidgetFile.other, at: now) == Set(WidgetKinds.all))
    }

    /// Only the sizes and settings that are on a screen count: a kind is asked for when one of
    /// its placed widgets would look different.
    @Test func onlyWhatAPlacedWidgetShowsCounts() throws {
        let file = try RecordedWidgetFile.read()
        let small = [PlacedWidget(kind: WidgetKinds.paceGauges, size: .small, left: "five_hour")]
        var handed = WidgetsHanded()
        handed.hand(WidgetKinds.paceGauges, to: small, file, account: nil, at: now)
        // The week is in no small one that shows the session.
        let week = try RecordedWidgetFile.changed { file in
            changeAccount(&file) { account in
                var windows = account["windows"] as? [[String: Any]] ?? []
                let place = windows.firstIndex { $0["identity"] as? String == "seven_day" } ?? 0
                windows[place]["usedPercent"] = 99
                account["windows"] = windows
            }
        }
        #expect(handed.kinds(toReloadOf: small, week, account: nil, at: now).isEmpty)
        let both = small + [PlacedWidget(kind: WidgetKinds.paceGauges, size: .medium)]
        handed.hand(WidgetKinds.paceGauges, to: both, file, account: nil, at: now)
        #expect(handed.kinds(toReloadOf: both, week, account: nil, at: now) == [WidgetKinds.paceGauges])
    }

    /// The day bars are drawn against a scale that stands still while the dearest day grows a
    /// little, as the chart's own does: the other days' bars are not a pixel shorter with each request.
    @Test func theScaleOfTheDayBarsStandsStill() {
        #expect(PlacedWidget.roundAbove(6130) == 6200)
        #expect(PlacedWidget.roundAbove(6200) == 6200)
        #expect(abs(PlacedWidget.roundAbove(0.404) - 0.41) < 1e-9)
        #expect(PlacedWidget.roundAbove(0) == 1 && PlacedWidget.roundAbove(-.infinity) == 1)
    }

    /// The daemon writes the file for a later `liveUntil` alone, some minutes before the one in
    /// it passes. Nothing looks different at that moment, and the timeline still has to be made
    /// again: the one that was handed ends the estimate at the old moment.
    @Test func anEstimateThatHoldsLongerIsAnotherTimeline() throws {
        func file(until: TimeInterval, reset: TimeInterval = 0) throws -> WidgetFile? {
            try RecordedWidgetFile.changed { file in
                changeWindow(&file) { window in
                    (window["livePercentage"], window["liveIsEstimate"]) = (38.4, true)
                    window["liveUntil"] = now.addingTimeInterval(until).formatted(.iso8601)
                    window["resetsAt"] = moment("2026-10-15T21:00:00Z").addingTimeInterval(reset).formatted(.iso8601)
                }
            }
        }
        let limits = [PlacedWidget(kind: WidgetKinds.paceGauges, size: .small), PlacedWidget(kind: WidgetKinds.paceChart, size: .medium)]
        var handed = WidgetsHanded()
        for kind in WidgetKinds.all { handed.hand(kind, to: PlacedWidget.all, try file(until: 600), account: nil, at: now) }
        // Eight minutes on it is still the estimate, and the same file is the same timeline.
        let later = now.addingTimeInterval(480)
        #expect(handed.kinds(toReloadOf: PlacedWidget.all, try file(until: 600), account: nil, at: later).isEmpty)
        let both: Set = [WidgetKinds.paceGauges, WidgetKinds.paceChart]
        #expect(handed.kinds(toReloadOf: limits, try file(until: 1200), account: nil, at: later) == both)
        // An earlier end too, and at once.
        #expect(handed.kinds(toReloadOf: limits, try file(until: 500), account: nil, at: later) == both)
        // No other kind has anything of it.
        #expect(handed.kinds(toReloadOf: PlacedWidget.all, try file(until: 1200), account: nil, at: later) == both)
        // The reset said some seconds off moves the moments that hang on it, and no widget.
        #expect(handed.kinds(toReloadOf: PlacedWidget.all, try file(until: 600, reset: 7), account: nil, at: later).isEmpty)
    }

    // MARK: - Its timeline

    /// The pace beside the number is by the clock: the pace chart gets a moment for each whole
    /// percent of it, as many as a timeline holds, and is asked for more when they are used up.
    @Test func thePaceChartHasAMomentForEachPercentOfAnEvenPace() throws {
        let file = try RecordedWidgetFile.read()
        let chart = PlacedWidget(kind: WidgetKinds.paceChart, size: .medium)
        let (all, more) = chart.moments(file, account: nil, after: now)
        let limits = WidgetLimits(file, account: nil, at: now)
        let units = limits.all.compactMap(\.resetsAt).flatMap(PacerCountdownUnit.steps)
        let steps = all.filter { !(limits.resets + limits.estimateEnds + units).contains($0) }
        #expect(!steps.isEmpty && steps.count <= PlacedWidget.paceSteps)
        #expect(steps == steps.sorted() && steps.allSatisfy { $0 > now })
        if steps.count == PlacedWidget.paceSteps { #expect(more == steps.last) }
        // At each of them the pace of one of its limits is written as another percent, and
        // between two moments of the timeline nothing is.
        var before = chart.look(file, account: nil, at: now)
        // As far as its moments go: after `more` macOS has asked for the next ones.
        for moment in all where moment <= more ?? .distantFuture {
            let look = chart.look(file, account: nil, at: moment)
            if steps.contains(moment) { #expect(look != before) }
            #expect(chart.look(file, account: nil, at: moment.addingTimeInterval(-2)) == before, "before \(moment)")
            before = look
        }
        // The gauges show no pace.
        let gauges = PlacedWidget(kind: WidgetKinds.paceGauges, size: .medium).moments(file, account: nil, after: now)
        #expect(Set(gauges.all) == Set((limits.resets + limits.estimateEnds + units).filter { $0 > now }) && gauges.more == nil)
    }

    /// The countdown counts by itself, but in one unit: at a day, an hour and a minute before the
    /// reset the widget is drawn for the next smaller one.
    @Test func aWidgetIsDrawnAgainWhenItsCountdownIsInAnotherUnit() throws {
        let file = try RecordedWidgetFile.read()
        let gauge = PlacedWidget(kind: WidgetKinds.paceGauges, size: .small)
        let limit = try #require(gauge.shown(of: WidgetLimits(file, account: nil, at: now)).first)
        let resetsAt = try #require(limit.resetsAt)
        let coming = PacerCountdownUnit.steps(to: resetsAt).filter { $0 > now }
        #expect(!coming.isEmpty)
        let moments = gauge.moments(file, account: nil, after: now).all
        for step in coming {
            #expect(moments.contains(step))
            #expect(gauge.look(file, account: nil, at: step) != gauge.look(file, account: nil, at: step.addingTimeInterval(-2)))
        }
    }

    /// While the app runs it says when a widget would look different, and the timelines ask for
    /// nothing by the clock but their next moments; with the app closed, after their interval.
    @Test func aTimelineAsksAgainOnlyWhenNobodySays() throws {
        let held = TestDefaults(prefix: "widget-news")
        defer { held.cleanup() }
        let defaults = held.defaults
        #expect(WidgetNews.appTells(at: now, in: defaults) == nil)
        #expect(WidgetNews.next(at: now, more: nil, promisedUntil: nil, interval: 300) == now.addingTimeInterval(300))

        #expect(WidgetNews.renewIfDue(at: now, in: defaults))
        let until = try #require(WidgetNews.appTells(at: now, in: defaults))
        #expect(until == now.addingTimeInterval(WidgetNews.promised))
        #expect(WidgetNews.next(at: now, more: nil, promisedUntil: until, interval: 300) == until.addingTimeInterval(60))
        let step = now.addingTimeInterval(3 * 3600)
        // Its moments used up: the app asks then, and the timeline only should the app not have.
        #expect(WidgetNews.next(at: now, more: step, promisedUntil: until, interval: 300)
            == step.addingTimeInterval(WidgetNews.afterUsedUp))
        #expect(WidgetNews.next(at: now, more: now.addingTimeInterval(100), promisedUntil: nil, interval: 300)
            == now.addingTimeInterval(100))

        // Renewed once half of it is gone, and not before: a write to the shared settings.
        #expect(!WidgetNews.renewIfDue(at: now.addingTimeInterval(5 * 3600), in: defaults))
        #expect(WidgetNews.renewIfDue(at: now.addingTimeInterval(7 * 3600), in: defaults))
        // An app that was killed never took it back: it is over by itself.
        #expect(WidgetNews.appTells(at: now.addingTimeInterval(20 * 3600), in: defaults) == nil)
        // A clock that was set back is no promise for days.
        #expect(WidgetNews.appTells(at: now.addingTimeInterval(-24 * 3600), in: defaults) == nil)
        WidgetNews.takeBack(in: defaults)
        #expect(WidgetNews.appTells(at: now.addingTimeInterval(7 * 3600), in: defaults) == nil)
    }

    @Test func theFirstAtOnceAndTheRestAsOneAfterTheInterval() async throws {
        var sent: [String] = []
        let reloads = WidgetReloads(interval: { $0 == "slow" ? .seconds(600) : .milliseconds(150) }) { sent.append($0) }
        reloads.setPlaced(["a", "slow"], at: now)
        reloads.request("a")
        #expect(sent == ["a"])
        for _ in 0..<5 {
            reloads.request("a")
            reloads.request("slow")
        }
        #expect(sent == ["a", "slow"])
        let limit = ContinuousClock.now + .seconds(20)
        while sent.count < 3, ContinuousClock.now < limit { try await Task.sleep(for: .milliseconds(20)) }
        #expect(sent == ["a", "slow", "a"])
    }

    /// Until macOS has said which kinds are placed, every kind is asked for, as before: an ask that
    /// fails must not leave a placed widget without its reloads. Once it has said none, nothing is.
    @Test func everyKindIsAskedForUntilMacOSHasSaidWhatIsPlaced() {
        var sent: [String] = []
        let reloads = WidgetReloads { sent.append($0) }
        #expect(reloads.shouldAsk(at: now))
        for kind in WidgetKinds.all { reloads.request(kind) }
        #expect(Set(sent) == Set(WidgetKinds.all))
        sent.removeAll()
        reloads.setPlaced([], at: now)
        for kind in WidgetKinds.all { reloads.request(kind) }
        #expect(sent.isEmpty)
    }

    @Test func onlyThePlacedKindIsAskedFor() {
        var sent: [String] = []
        let reloads = WidgetReloads { sent.append($0) }
        reloads.setPlaced([WidgetKinds.paceGauges], at: now)
        for kind in WidgetKinds.all { reloads.request(kind) }
        #expect(sent == [WidgetKinds.paceGauges])
    }

    @Test func aKindPlacedLaterIsAskedForOnceKnown() {
        var sent: [String] = []
        let reloads = WidgetReloads { sent.append($0) }
        reloads.setPlaced([], at: now)
        reloads.request(WidgetKinds.liveSession)
        #expect(sent.isEmpty)
        // A change of the widgets' file while none is placed asks again at once.
        #expect(reloads.shouldAsk(at: now.addingTimeInterval(5), widgetsChanged: true))
        reloads.setPlaced([WidgetKinds.liveSession], at: now.addingTimeInterval(5))
        reloads.request(WidgetKinds.liveSession)
        #expect(sent == [WidgetKinds.liveSession])
        // With one known, a change of the file does not ask.
        #expect(!reloads.shouldAsk(at: now.addingTimeInterval(10), widgetsChanged: true))
    }

    @Test func macOSIsAskedAgainEveryTenMinutes() {
        let reloads = WidgetReloads { _ in }
        reloads.setPlaced([WidgetKinds.paceGauges], at: now)
        #expect(!reloads.shouldAsk(at: now.addingTimeInterval(599)))
        #expect(reloads.shouldAsk(at: now.addingTimeInterval(600)))
        reloads.setPlaced([], at: now.addingTimeInterval(600))
        #expect(!reloads.shouldAsk(at: now.addingTimeInterval(1199)))
        #expect(reloads.shouldAsk(at: now.addingTimeInterval(1200)))
    }
}
