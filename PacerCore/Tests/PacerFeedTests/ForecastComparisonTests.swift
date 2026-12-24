import Foundation
import PacerClient
import PacerCore
@testable import PacerFeed
import PacerTestSandbox
import PacerUI
import Testing

/// The forecast chip's sheet, 0.9's "Compare models": every way of saying where a limit ends,
/// over its line as the card draws it, and which of them are drawn.
@Suite struct ForecastComparisonTests {
    private static let now = Say.at("15 20:00")
    private static let week = ForecastComparison.Question(account: "acme", window: "seven_day")

    // MARK: - What the daemon says

    private static func rule(_ name: String, _ more: String = "") -> String {
        #"{"rule":"\#(name)"\#(more.isEmpty ? "" : ",\(more)")}"#
    }

    private static func compare(
        _ rules: [String], resets: String = "19 14:59", window: String = "seven_day", more: String = ""
    ) -> String {
        """
        {"account":"acme","window":"\(window)","resetsAt":"\(Say.iso(resets))","usedPercent":62,
         "ownWindows":6,"otherWindows":12,"rules":[\(rules.joined(separator: ","))]\(more)}
        """
    }

    /// The four that a list of 0.9's sort would have: the best two with records, one shown, one
    /// without a record, one without a number.
    private static let four = [
        rule("past-moments", #""atResetPercent":80.4,"lowPercent":74,"highPercent":90.2,"typicalMissPercent":3.2,"beatsPace":true"#),
        rule("past-recent-pace", #""atResetPercent":85.2,"lowPercent":80.1,"highPercent":93,"typicalMissPercent":4.1,"beatsPace":true,"shown":true"#),
        rule("average-pace", #""atResetPercent":71,"typicalMissPercent":9.6,"beatsPace":false"#),
        rule("stays", #""atResetPercent":62"#),
    ]

    /// The sheet of Acme's week, 62% used, with `compare` as the daemon's answer (nil: a 404).
    private func sheet(_ compare: String?, question: ForecastComparison.Question = Self.week)
        async throws -> Asked<ForecastComparison> {
        let window = """
            {"identity":"seven_day","label":"7-day","group":"weekly","usedPercent":62,
            "sampledAt":"\(Say.iso("15 19:55"))","resetsAt":"\(Say.iso("19 15:00"))","lengthSeconds":604800}
            """
        let all = #"{"generatedAt":"2026-10-15T20:00:00Z","accounts":[{"account":"acme","limits":{"sevenDay":\#(window),"scoped":[]}}]}"#
        let readings = ["12 18:00": 10.0, "14 12:00": 40, "15 19:55": 62].map { at, used in
            #"{"window":"seven_day","at":"\#(Say.iso(at))","usedPercent":\#(used),"resetsAt":"\#(Say.iso("19 15:00"))"}"#
        }
        let read = #"{"generatedAt":"2026-10-15T20:00:00Z","readings":[\#(readings.joined(separator: ","))],"windows":[]}"#
        let accounts = Say.accounts(["Acme"])
        return try await Asked({ request in
            let path = request.path
            if path.hasPrefix("/v1/limits/forecast/compare") {
                if let compare { request.answer(body: compare) } else { request.answer("404 Not Found", body: "{}") }
            } else if path == "/v1/accounts" {
                request.answer(body: accounts)
            } else if path == "/v1/limits/forecast" {
                request.answer(body: #"{"generatedAt":"2026-10-15T20:00:00Z","forecasts":[]}"#)
            } else {
                request.answer(body: path == "/v1/limits" ? all : read)
            }
        }) { try await ForecastComparison($0, question, now: Self.now) }
    }

    // MARK: - The list

    @Test func theListIsTheDaemonsBestFirst() async throws {
        let asked = try await sheet(Self.compare(Self.four))
        let said = asked.value
        #expect(asked.questions.first == "/v1/limits/forecast/compare?account=acme&window=seven_day")
        #expect(said.rules.map(\.id) == ["past-moments", "past-recent-pace", "average-pace", "stays"])
        #expect(said.rules.map(\.isShown) == [false, true, false, false])
        #expect(said.shown?.name == "Past and recent pace")
        #expect(said.title == "7-day projection")
        #expect(said.subtitle?.hasPrefix("62% used · resets ") == true)
        #expect(said.missTitle == "TYPICAL MISS, 18 CYCLES")
        #expect(said.missHelp.hasSuffix("From 6 finished cycles of this limit and 12 of the same limit on other accounts, its own counting most."))
        #expect(said.whyNoneShown == nil)
        #expect(said.legend.contains("the highlighted model drives the dashboard"))
        #expect(said.legend.contains("grey dashed — even pace to the reset"))
    }

    /// However the daemon says them, those without a record come last, each in its order.
    @Test func thoseWithoutARecordComeLast() async throws {
        let said = try await sheet(Self.compare([
            Self.rule("stays", #""atResetPercent":62"#),
            Self.rule("past-moments", #""atResetPercent":80,"typicalMissPercent":3"#),
            Self.rule("last-eight"),
            Self.rule("average-pace", #""atResetPercent":71,"typicalMissPercent":9"#),
        ])).value
        #expect(said.rules.map(\.id) == ["past-moments", "average-pace", "stays", "last-eight"])
    }

    /// The dashboard shows one, should the daemon ever name two.
    @Test func oneIsShownAtMost() async throws {
        let said = try await sheet(Self.compare([
            Self.rule("past-moments", #""atResetPercent":80,"typicalMissPercent":3,"shown":true"#),
            Self.rule("past-recent-pace", #""atResetPercent":85,"typicalMissPercent":4,"shown":true"#),
        ])).value
        #expect(said.rules.map(\.isShown) == [true, false])
    }

    /// The chooser is one of the others with the same numbers: its row would print them twice, so
    /// the one it took carries "on the dashboard" and the chooser has no row.
    @Test func theChooserIsTheRuleItTook() async throws {
        let rules = [
            Self.rule("chosen-by-record", #""atResetPercent":85,"typicalMissPercent":4,"beatsPace":true,"shown":true"#),
            Self.rule("past-recent-pace", #""atResetPercent":85,"typicalMissPercent":4.1,"beatsPace":true"#),
            Self.rule("average-pace", #""atResetPercent":71,"typicalMissPercent":9.6"#),
        ]
        let took = try await sheet(Self.compare(rules, more: #","chosen":"past-recent-pace""#)).value
        #expect(took.rules.map(\.id) == ["past-recent-pace", "average-pace"])
        #expect(took.rules.map(\.isShown) == [true, false])
        // Withheld, the chooser shows nothing, and neither does the rule it took.
        let withheld = rules.map { $0.replacingOccurrences(of: #","shown":true"#, with: "") }
        let none = try await sheet(Self.compare(withheld, more: #","chosen":"past-recent-pace""#)).value
        #expect(none.rules.map(\.isShown) == [false, false])
        // Where the daemon does not say which it took, its row stays as it is.
        let unsaid = try await sheet(Self.compare(rules)).value
        #expect(unsaid.rules.map(\.id) == ["chosen-by-record", "past-recent-pace", "average-pace"])
    }

    // MARK: - Nothing to compare

    @Test func withoutTheRouteOrAnswerThereIsNothingToCompare() async throws {
        let none = try await sheet(nil).value
        #expect(none.rules.isEmpty && none.whyNothing == "Not enough data to compare models yet.")
        // The limit and its line are there all the same.
        #expect(none.limit?.used == 62 && none.subtitle?.hasPrefix("62% used") == true)
        let building = try await sheet(Self.compare([], more: #","why":"building""#)).value
        #expect(building.rules.isEmpty && building.whyNothing == "Still working out the forecast.")
        let early = try await sheet(Self.compare([], more: #","why":"early""#)).value
        #expect(early.whyNothing == "Too early in this window to compare models.")
        let new = try await sheet(Self.compare([], more: #","why":"solarFlare""#)).value
        #expect(new.whyNothing == "Not enough data to compare models yet.")
    }

    /// Of another cycle, or of another limit, the answer is nothing to compare: the reset is said
    /// anew with each answer and jitters, so a second or so either way is the same one.
    @Test func anAnswerOfAnotherCycleOrLimitIsNothing() async throws {
        #expect(try await sheet(Self.compare(Self.four, resets: "19 15:00")).value.rules.count == 4)
        #expect(try await sheet(Self.compare(Self.four, resets: "12 15:00")).value.rules.isEmpty)
        #expect(try await sheet(Self.compare(Self.four, window: "five_hour")).value.rules.isEmpty)
    }

    /// Withheld from the dashboard, the models are still there to compare, and the sheet says why
    /// none of them is on it.
    @Test func withheldTheModelsStayAndSayWhy() async throws {
        let rules = [
            Self.rule("past-moments", #""atResetPercent":80,"typicalMissPercent":9.9"#),
            Self.rule("average-pace", #""atResetPercent":71,"typicalMissPercent":9.6"#),
        ]
        let said = try await sheet(Self.compare(rules, more: #","why":"noBetterThanPace""#)).value
        #expect(said.shown == nil && said.rules.count == 2)
        #expect(said.whyNoneShown == "None is on the dashboard: none has missed less than the average pace at this point of a window.")
        #expect(!said.legend.contains("highlighted"))
        let unsure = try await sheet(Self.compare(rules, more: #","why":"unsure""#)).value
        #expect(unsure.whyNoneShown?.hasPrefix("None is on the dashboard: it would say the limit is reached") == true)
    }

    // MARK: - The chart

    /// The card's line, going on along each drawn model to its number at the reset, from where the
    /// line is now; the shown one is the highlighted one.
    @Test func theChartIsTheCardsLineWithTheDrawnModels() async throws {
        let said = try await sheet(Self.compare(Self.four)).value
        let card = try #require(said.limit?.line(at: Self.now))
        let chart = try #require(said.chart(at: Self.now, drawing: ["past-recent-pace", "stays", "average-pace"]))
        #expect(chart.data == card)
        #expect(chart.lines.map(\.id) == ["past-recent-pace", "average-pace", "stays"])
        #expect(chart.lines.map(\.end.value) == [85.2, 71, 62])
        #expect(chart.lines.allSatisfy { $0.end.time == Say.at("19 15:00") })
        #expect(chart.lines.map(\.isHighlighted) == [true, false, false])
        #expect(said.chart(at: Self.now, drawing: [])?.lines.isEmpty == true)
    }

    /// 0.9's zoom, worked out by hand: a quarter of the stretch ahead before now, to the reset; up
    /// to the highest value with room, down from a little under the lowest once all is above 30.
    @Test func theChartIsZoomedAs09DidIt() {
        let points: [PaceChartView.Data.Point] = [
            .init(time: Say.at("12 18:00"), value: 10), .init(time: Say.at("14 12:00"), value: 40),
            .init(time: Say.at("15 19:55"), value: 62), .init(time: Self.now, value: 62),
        ]
        let data = PaceChartView.Data(
            cycleStart: Say.at("12 15:00"), resetsAt: Say.at("19 15:00"), durationSeconds: 7 * 86_400,
            points: points, usedPct: 62)
        let ends = [("past-recent-pace", 85.2, true), ("stays", 62.0, false)].map { id, value, shown in
            ProjectionChart.Line(id: id, end: .init(time: Say.at("19 15:00"), value: value), color: .green,
                                 isHighlighted: shown)
        }
        let frame = ProjectionChart.Frame(.init(data: data, lines: ends))
        // 91 hours from now to the reset: the 8% of room is past the reset, so it ends there.
        #expect(frame.now == Self.now && frame.end == Say.at("19 15:00"))
        #expect(frame.start == Self.now.addingTimeInterval(-91 * 3600 / 4))
        // The reading before the start comes in from the left edge.
        #expect(frame.actual.map(\.value) == [40, 62, 62])
        // Up: 85.2 + 12. Down: 40 less a tenth of 45.2, to the 5 under it.
        #expect(abs(frame.high - 97.2) < 1e-9 && frame.low == 35)
        // The one on the dashboard is drawn last.
        #expect(frame.lines.map(\.id) == ["stays", "past-recent-pace"])
        // Without lines, the whole window.
        let bare = ProjectionChart.Frame(.init(data: data, lines: []))
        #expect(bare.now == nil && bare.start == Say.at("12 15:00") && bare.end == Say.at("19 15:00"))
    }

    /// Each way the engine has its own colour, as 0.9 gave its models: no two alike.
    @Test func eachWayHasAColourOfItsOwn() {
        let ways = ["past-moments", "past-recent-pace", "picked-by-likeness", "past-self-scaled", "average-pace",
                    "last-eight", "stays", "linear-recent", "recent-rate", "recency-weighted", "saturating",
                    "diurnal-rate", "damped-acceleration", "kalman-trend"]
        #expect(Set(ways.compactMap { ForecastComparison.Rule.palette[$0] }).count == ways.count)
        #expect(ForecastComparison.Rule.palette["a-new-way"] == nil)
        // 0.9's fits are drawn in 0.9's colours.
        #expect(ForecastComparison.Rule.palette["linear-recent"] == .blue)
        #expect(ForecastComparison.Rule.palette["recent-rate"] == .indigo)
    }

    // MARK: - The words of a row

    @Test func eachModelHasPlainWords() {
        let names = ["stays", "average-pace", "last-eight", "past-moments", "past-recent-pace",
                     "past-self-scaled", "picked-by-likeness", "chosen-by-record"]
            .map { ForecastComparison.Rule(id: $0, atReset: nil) }
        #expect(names.map(\.name) == ["Stays", "Average pace", "Last eight", "Past moments", "Past and recent pace",
                                      "Past, self-scaled", "Picked by likeness", "Chosen by record"])
        #expect(names.allSatisfy { $0.summary?.isEmpty == false })
        // 0.9's curve fits, by 0.9's names.
        let fits = ["linear-recent", "recent-rate", "recency-weighted", "saturating", "diurnal-rate",
                    "damped-acceleration", "kalman-trend"]
            .map { ForecastComparison.Rule(id: $0, atReset: nil) }
        #expect(fits.map(\.name) == ["Straight line, recent stretch", "Latest pace, held", "Trend, weighted to recent",
                                     "Slowing toward a ceiling", "Your daily rhythm", "Trend with a fading speed-up",
                                     "Smoothed trend (Kalman filter)"])
        #expect(fits.allSatisfy { $0.summary?.isEmpty == false })
        // One nobody here knows yet: by its own name, and nothing more.
        let new = ForecastComparison.Rule(id: "tide-tables", atReset: 50)
        #expect(new.name == "Tide tables" && new.summary == nil && new.note == nil)
    }

    @Test func whereItHasTheLimitAtTheReset() {
        let rule = ForecastComparison.Rule(id: "past-moments", atReset: 85.2, low: 80.1, high: 93)
        #expect(rule.atResetText(used: 62) == "≈85%" && rule.rangeText == "80–93%")
        // As the chip says it, where it rounds to the number already used.
        #expect(ForecastComparison.Rule(id: "stays", atReset: 62.3).atResetText(used: 61.8) == "holds")
        #expect(ForecastComparison.Rule(id: "stays", atReset: nil).atResetText(used: 62) == "—")
        #expect(ForecastComparison.Rule(id: "stays", atReset: 62, low: 62, high: 62.4).rangeText == nil)
        #expect(ForecastComparison.Rule(id: "stays", atReset: 62).rangeText == nil)
    }

    @Test func howFarItWasOff() {
        func miss(_ value: Double?) -> String { ForecastComparison.Rule(id: "stays", atReset: 1, typicalMiss: value).missText }
        #expect(miss(4.1) == "about 4 points")
        #expect(miss(0.96) == "about 1 point")
        #expect(miss(1.4) == "about 1 point")
        #expect(miss(0.44) == "about 0.4 points")
        #expect(miss(0.01) == "under 0.1 points" && miss(0) == "under 0.1 points" && miss(-0.0) == "under 0.1 points")
        #expect(miss(nil) == "no record yet" && miss(.nan) == "no record yet")
    }

    @Test func underItsNameWhatItDoesAndThatItBeatsThePace() {
        let beats = ForecastComparison.Rule(id: "last-eight", atReset: 70, beatsPace: true)
        #expect(beats.note == "Where the last eight windows of this limit ended, the middle of them · beats the average pace")
        #expect(ForecastComparison.Rule(id: "average-pace", atReset: 70).note == "The pace of this window so far, carried on to the reset")
    }

    @Test func theColumnNamesItsCyclesOnce() {
        func title(_ own: Int, _ other: Int) -> String {
            ForecastComparison(
                question: Self.week, limit: nil,
                compared: .init(account: "acme", window: "seven_day", resetsAt: nil, usedPercent: nil,
                                ownWindows: own, otherWindows: other, rules: [])).missTitle
        }
        #expect(title(0, 0) == "TYPICAL MISS")
        #expect(title(1, 0) == "TYPICAL MISS, LAST CYCLE")
        #expect(title(6, 0) == "TYPICAL MISS, LAST 6 CYCLES")
        #expect(title(0, 4) == "TYPICAL MISS, 4 CYCLES")
        #expect(title(6, 12) == "TYPICAL MISS, 18 CYCLES")
    }

    // MARK: - Which lines are drawn

    private typealias Lines = ForecastComparison.Lines

    private static func rules(_ count: Int, shown: Int? = nil) -> [ForecastComparison.Rule] {
        (0..<count).map { ForecastComparison.Rule(id: "r\($0)", atReset: 50, typicalMiss: Double($0), isShown: $0 == shown) }
    }

    /// The one on the dashboard, and the best three beside it, in the list's order; one without a
    /// number has no line to draw, one without a record is not among the best.
    @Test func theSheetOpensWithTheShownAndTheBestFew() {
        #expect(Lines.defaults(Self.rules(8, shown: 5)) == ["r0", "r1", "r2", "r5"])
        #expect(Lines.defaults(Self.rules(8, shown: 1)) == ["r0", "r1", "r2", "r3"])
        #expect(Lines.defaults(Self.rules(8)) == ["r0", "r1", "r2"])
        let some = [
            ForecastComparison.Rule(id: "none", atReset: nil, typicalMiss: 1),
            ForecastComparison.Rule(id: "a", atReset: 70, typicalMiss: 2),
            ForecastComparison.Rule(id: "unrecorded", atReset: 70),
            ForecastComparison.Rule(id: "shown", atReset: 80, isShown: true),
        ]
        #expect(Lines.defaults(some) == ["a", "shown"])
    }

    @Test func aClickDrawsOrHidesALine() {
        var lines = Lines.Selection()
        lines.follow(Self.rules(8, shown: 5), key: "acme|seven_day")
        #expect(lines.ids == ["r0", "r1", "r2", "r5"] && !lines.touched)
        #expect(lines.toggle("r1") == .hidden && lines.toggle("r7") == .drawn)
        #expect(lines.ids == ["r0", "r2", "r5", "r7"] && lines.touched)
        // A new list keeps the clicks, less a model that has no line any more.
        var next = Self.rules(8, shown: 5)
        next[7] = ForecastComparison.Rule(id: "r7", atReset: nil)
        lines.follow(next, key: "acme|seven_day")
        #expect(lines.ids == ["r0", "r2", "r5"])
        // Another limit starts again.
        lines.follow(Self.rules(8, shown: 2), key: "acme|five_hour")
        #expect(lines.ids == ["r0", "r1", "r2", "r3"] && !lines.touched && lines.key == "acme|five_hour")
    }

    /// Until a click, the lines follow the list as it changes.
    @Test func untouchedTheyFollowTheList() {
        var lines = Lines.Selection(key: "k")
        lines.follow(Self.rules(8, shown: 5), key: "k")
        lines.follow(Self.rules(8, shown: 6), key: "k")
        #expect(lines.ids == ["r0", "r1", "r2", "r6"])
    }

    @Test func tenLinesAtMost() {
        var lines = Lines.Selection(key: "k")
        lines.follow(Self.rules(12), key: "k")
        for id in (3..<10).map({ "r\($0)" }) { lines.toggle(id) }
        #expect(lines.ids.count == Lines.cap && lines.isFull)
        #expect(lines.toggle("r11") == .refused && !lines.contains("r11"))
        #expect(Lines.rowHelp(isDrawn: false, isFull: true) == "10 lines at most: hide one to draw another")
        #expect(Lines.rowHelp(isDrawn: true, isFull: true) == "Remove from the chart")
        #expect(Lines.rowHelp(isDrawn: false, isFull: false) == "Draw on the chart")
        #expect(lines.toggle("r0") == .hidden && lines.toggle("r11") == .drawn)
    }

    /// However far down the list it is.
    @Test func theShownOneIsAlwaysDrawnAtFirst() {
        let many = (0..<12).map { ForecastComparison.Rule(id: "r\($0)", atReset: 50, typicalMiss: 1, isShown: $0 == 11) }
        #expect(Lines.defaults(many) == ["r0", "r1", "r2", "r11"])
    }
}
