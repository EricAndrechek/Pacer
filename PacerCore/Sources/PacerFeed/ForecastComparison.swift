import Foundation
import PacerClient
import PacerCore
import PacerUI
import SwiftUI

/// 0.9's "Compare models", opened from a limit's forecast chip: every way the daemon has of saying
/// where the limit ends at its reset, each with how far it was off before, over the limit's line
/// as the pace card draws it (`/v1/limits/forecast/compare`).
///
/// The sheet's whole job is how sure each one is, so it shows the ranges the dashboard keeps one
/// step in (AGENTS.md, "Forecasts and estimates"). The daemon says every number; what is here is
/// the words for them, and which lines are drawn.
public struct ForecastComparison: Equatable, Sendable {
    public struct Question: Equatable, Sendable {
        /// Nil where nobody knows whose the limit is.
        public var account: String?
        /// The limit's `identity`.
        public var window: String

        public init(account: String?, window: String) {
            self.account = account
            self.window = window
        }

        /// What the lines drawn belong to: those of another limit start again.
        public var key: String { PaceCard.Limit.id(account: account, window: window) }
    }

    public let question: Question
    /// The limit as the pace card has it, so that its line is the card's. Nil where the daemon
    /// knows no such limit any more.
    public let limit: PaceCard.Limit?
    /// The best first, those without a record last, as the daemon says them.
    public let rules: [Rule]
    /// The finished cycles the records are made of: of this limit, and of the same limit of other
    /// accounts.
    public let ownCycles: Int
    public let otherCycles: Int
    /// The daemon's word for why none is shown, as `/v1/limits/forecast` has it.
    let why: String?
    let usedPercent: Double?

    /// One way of saying it: a row of the list and, drawn, a line on the chart.
    public struct Rule: Equatable, Sendable, Identifiable {
        /// The daemon's name: `past-recent-pace`.
        public let id: String
        public let name: String
        /// What it does, in a few words. Nil for one that nobody here knows yet.
        public let summary: String?
        public let atReset: Double?
        public let low: Double?
        public let high: Double?
        /// Points it has typically been off at this point of a window; nil without a record.
        public let typicalMiss: Double?
        public let beatsPace: Bool
        /// The one the dashboard shows.
        public let isShown: Bool

        public init(
            id: String, atReset: Double?, low: Double? = nil, high: Double? = nil, typicalMiss: Double? = nil,
            beatsPace: Bool = false, isShown: Bool = false
        ) {
            self.id = id
            let words = Self.words(id)
            name = words.name
            summary = words.summary
            self.atReset = atReset
            self.low = low
            self.high = high
            self.typicalMiss = typicalMiss
            self.beatsPace = beatsPace
            self.isShown = isShown
        }

        /// It has a line to draw.
        public var canDraw: Bool { atReset?.isFinite == true }
        public var hasRecord: Bool { typicalMiss?.isFinite == true }

        /// The colour of its line and its swatch: one of its own for each way the engine has, as
        /// 0.9 gave each of its models, so that no two drawn lines look alike (hashed, two of the
        /// seven came out the same green); a new way takes the identity colour its name has.
        public var color: Color { Self.palette[id] ?? pacerGeneratedColor(id) }

        /// 0.9's seven curve fits keep the colours 0.9 drew them in, so that a line looks as it
        /// did there. The engine's own ways take the hues 0.9 kept for its other models, and one
        /// slate for staying where it is.
        static let palette: [String: Color] = [
            "linear-recent": .blue,
            "recency-weighted": .green,
            "damped-acceleration": .purple,
            "saturating": .orange,
            "kalman-trend": .pink,
            "diurnal-rate": .teal,
            "recent-rate": .indigo,
            "past-moments": .cyan,
            "past-recent-pace": .mint,
            "picked-by-likeness": .yellow,
            "past-self-scaled": Color(red: 0.55, green: 0.45, blue: 0.85),
            "average-pace": .red,
            "last-eight": .brown,
            "stays": Color(red: 0.45, green: 0.52, blue: 0.6),
        ]

        /// In the rule's own words (`core/crates/forecast/src/rules.rs`). Unknown ones are named
        /// by their daemon name and say nothing more: there can be new ones.
        static func words(_ rule: String) -> (name: String, summary: String?) {
            switch rule {
            case "stays":
                ("Stays", "Adds nothing more before the reset")
            case "average-pace":
                ("Average pace", "The pace of this window so far, carried on to the reset")
            case "last-eight":
                ("Last eight", "Where the last eight windows of this limit ended, the middle of them")
            case "past-moments":
                ("Past moments", "What was added after past moments like this one: as far into a window, as full, rising as fast")
            case "past-recent-pace":
                ("Past and recent pace", "Past moments, with more of the last tenth's pace the nearer the reset")
            case "past-self-scaled":
                ("Past, self-scaled", "Past moments, scaled by how far they were off in this limit's last window")
            case "picked-by-likeness":
                ("Picked by likeness", "Of five of these, the one that missed least at past moments most like this one")
            case "chosen-by-record":
                ("Chosen by record", "Picked by likeness where that did better at this point of a window, else past and recent pace")
            // 0.9's curve fits, in 0.9's words.
            case "linear-recent":
                ("Straight line, recent stretch", "A straight line through the most recent readings, extended to the reset")
            case "recent-rate":
                ("Latest pace, held", "Your most recent rise, held at the same pace until the reset")
            case "recency-weighted":
                ("Trend, weighted to recent", "One straight line through the whole window, recent readings weighted most")
            case "saturating":
                ("Slowing toward a ceiling", "A curve that rises and flattens toward a ceiling it fits")
            case "diurnal-rate":
                ("Your daily rhythm", "Your usual pace at each hour of each weekday, added up to the reset")
            case "damped-acceleration":
                ("Trend with a fading speed-up", "The weighted trend, plus a speed-up term that fades before the reset")
            case "kalman-trend":
                ("Smoothed trend (Kalman filter)", "A filter that tracks your level and pace through noisy readings")
            default:
                (rule.prefix(1).uppercased() + rule.dropFirst().replacingOccurrences(of: "-", with: " "), nil)
            }
        }

        /// "≈85%"; "holds" where it rounds to the number already used, as the chip says; "—"
        /// without a number.
        public func atResetText(used: Double?) -> String {
            guard let atReset, atReset.isFinite else { return "—" }
            let shown = Self.whole(atReset)
            if let used, used.isFinite, Self.whole(used) == shown { return "holds" }
            return "≈\(shown)%"
        }

        /// "80–93%", the range four in five of its earlier ones held. Nil without one, and where
        /// both ends are the same whole number.
        public var rangeText: String? {
            guard let low, let high, low.isFinite, high.isFinite, Self.whole(low) != Self.whole(high) else {
                return nil
            }
            return "\(Self.whole(low))–\(Self.whole(high))%"
        }

        /// The right column: "about 4 points", "about 0.4 points" under one, "no record yet".
        public var missText: String {
            guard let typicalMiss, typicalMiss.isFinite else { return "no record yet" }
            let miss = typicalMiss > 0 ? typicalMiss : 0
            // Judged on the number as printed, so 0.96 is "about 1 point" and never "1.0".
            if (miss * 10).rounded() < 10 {
                let tenths = String(format: "%.1f", miss)
                return tenths == "0.0" ? "under 0.1 points" : "about \(tenths) points"
            }
            let points = Self.whole(miss)
            return points == 1 ? "about 1 point" : "about \(points) points"
        }

        /// Under its name: what it does, and that it did better than the average pace.
        public var note: String? {
            let parts = [summary, beatsPace ? "beats the average pace" : nil].compactMap { $0 }
            return parts.isEmpty ? nil : parts.joined(separator: " · ")
        }

        static func whole(_ value: Double) -> Int { SafeInt.value(value, rounding: .toNearestOrAwayFromZero) }
    }

    // MARK: - Asking

    /// With the same `lines` each time, the limit's line is asked for again only once it was read
    /// again, as the card's.
    public init(
        _ daemon: PacerClient, _ question: Question, lines: PaceLines = PaceLines(), now: Date = PacerClock.now
    ) async throws {
        let compared: LimitsForecastCompare?
        do {
            compared = try await daemon.limitsForecastCompare(account: question.account, window: question.window)
        } catch PacerClientError.notFound {
            // Nothing to compare yet, or a daemon from before the route.
            compared = nil
        }
        let card = try await PaceCard(daemon, scope: question.account, lines: lines, now: now)
        let limit = card.accounts.flatMap(\.limits).first { $0.id == question.key }
        self.init(question: question, limit: limit, compared: compared)
    }

    /// Of what was answered. One of another limit, or of another cycle of it, is nothing to
    /// compare: the reset is written anew with each answer and jitters, so the same cycle is one
    /// whose reset is within half a window (AGENTS.md, "Correctness").
    init(question: Question, limit: PaceCard.Limit?, compared: LimitsForecastCompare?) {
        self.question = question
        self.limit = limit
        let isOfIt = compared.map { said in
            (said.window ?? question.window) == question.window
                && (said.account == nil || said.account == question.account)
                && Self.sameCycle(said.resetsAt, limit?.resetsAt, lasting: limit?.duration)
        } ?? false
        let said = isOfIt ? compared : nil
        // "Chosen by record" is one of the others at any moment, with the same numbers: a row of
        // its own would print them twice. So where the daemon says which it took, that one is the
        // row on the dashboard and the chooser has none (the owner's rule: no number twice).
        let picked = said?.chosen.flatMap { name in
            said?.rules.contains { $0.rule == name } == true && name != Self.chooser ? name : nil
        }
        let chooserShown = said?.rules.contains { $0.rule == Self.chooser && $0.shown == true } ?? false
        let listed = (said?.rules ?? []).filter { picked == nil || $0.rule != Self.chooser }
        var seenShown = false
        let rules = listed.map { rule in
            // One shown at most, should the daemon ever name two.
            let says = picked == nil ? rule.shown == true : (chooserShown && rule.rule == picked)
            let isShown = says && !seenShown
            if isShown { seenShown = true }
            return Rule(
                id: rule.rule, atReset: rule.atResetPercent, low: rule.lowPercent, high: rule.highPercent,
                typicalMiss: rule.typicalMissPercent, beatsPace: rule.beatsPace == true, isShown: isShown)
        }
        // In the daemon's order, those without a record last however it says them.
        self.rules = rules.filter(\.hasRecord) + rules.filter { !$0.hasRecord }
        ownCycles = max(0, said?.ownWindows ?? 0)
        otherCycles = max(0, said?.otherWindows ?? 0)
        why = said?.why
        usedPercent = said?.usedPercent
    }

    /// The rule that takes another's numbers by their record (`core/docs/api.md`).
    static let chooser = "chosen-by-record"

    private static func sameCycle(_ said: Date?, _ known: Date?, lasting duration: TimeInterval?) -> Bool {
        guard let said, let known, let duration else { return true }
        return abs(said.timeIntervalSince(known)) < duration / 2
    }

    // MARK: - Words

    /// "5-hour projection", as 0.9 named it.
    public static func title(_ limit: String?) -> String { "\(limit ?? "Limit") projection" }

    public var title: String { Self.title(limit?.name) }

    /// How full it is now: as the card has it, else as the comparison was made.
    public var used: Double? { limit?.used ?? usedPercent }

    /// "62% used · resets Mon 6 AM": what the chart is read in.
    public var subtitle: String? {
        guard let used, used.isFinite else { return nil }
        let percent = "\(Rule.whole(used))% used"
        guard let limit, let resetsAt = limit.resetsAt else { return percent }
        return "\(percent) · resets \(pacerResetClock(resetsAt, durationSeconds: limit.duration, compact: false))"
    }

    /// The one the dashboard shows, when it shows one.
    public var shown: Rule? { rules.first(where: \.isShown) }

    /// Where there is nothing to compare: why, in 0.9's spirit.
    public var whyNothing: String {
        switch why {
        case "building": "Still working out the forecast."
        case "notRead": "Nothing was read of this window yet."
        case "early": "Too early in this window to compare models."
        case "noReset": "This limit has no reset to forecast."
        case "failed": "Working out the forecast went wrong. Pacer tries again with the next reading."
        default: "Not enough data to compare models yet."
        }
    }

    /// Where there are models and the dashboard shows none of them: why. Nil where it shows one.
    public var whyNoneShown: String? {
        guard shown == nil, !rules.isEmpty else { return nil }
        switch why {
        case "noBetterThanPace":
            return "None is on the dashboard: none has missed less than the average pace at this point of a window."
        case "unsure":
            return "None is on the dashboard: it would say the limit is reached, and such calls were not right often enough yet."
        case "early":
            return "None is on the dashboard this early in a window."
        default:
            return "None is on the dashboard yet."
        }
    }

    /// The line above the list: every mark on the chart, as 0.9's said it. The even pace is solid
    /// and blue, as the card has always drawn it.
    public var legend: String {
        let highlighted = shown == nil ? "" : " · the highlighted model drives the dashboard"
        // 0.9's words, as its chart is drawn again (`ProjectionChart`).
        return "Solid — actual · dashed — projections from now · grey dashed — even pace to the reset"
            + highlighted + ". Click a model to draw or hide its line."
    }

    /// The right column's heading, naming once the cycles every number under it is made of.
    public var missTitle: String {
        let all = ownCycles + otherCycles
        switch (ownCycles, all) {
        case (_, 0): return "TYPICAL MISS"
        case (1, 1): return "TYPICAL MISS, LAST CYCLE"
        case (_, _) where otherCycles == 0: return "TYPICAL MISS, LAST \(ownCycles) CYCLES"
        default: return "TYPICAL MISS, \(all) CYCLES"
        }
    }

    public var missHelp: String {
        let what = "How far each model's call of the reset has typically been off at this point of a window, "
            + "in points of the limit; lower is better."
        func cycles(_ n: Int) -> String { n == 1 ? "1 finished cycle" : "\(n) finished cycles" }
        switch (ownCycles, otherCycles) {
        case (0, 0): return what
        case (_, 0): return "\(what) From \(cycles(ownCycles)) of this limit."
        case (0, _): return "\(what) From \(cycles(otherCycles)) of the same limit on other accounts."
        default:
            return "\(what) From \(cycles(ownCycles)) of this limit and \(otherCycles) of the same limit on other "
                + "accounts, its own counting most."
        }
    }

    public static let atResetTitle = "AT RESET"
    public static let atResetHelp = "Where each model has the limit at the reset, and the range four in five of "
        + "its earlier ones held."

    // MARK: - The chart

    /// The limit's line up to `now`, as the card draws it, and the lines of `drawn` going on from
    /// it, the shown one on top. Nil where the card has no line.
    public func chart(at now: Date, drawing drawn: [String]) -> ProjectionChart.Model? {
        guard let line = limit?.line(at: now) else { return nil }
        let wanted = Set(drawn)
        let lines = rules.filter { wanted.contains($0.id) && $0.canDraw }.map { rule in
            ProjectionChart.Line(
                id: rule.id,
                end: .init(time: line.resetsAt, value: min(100, max(line.usedPct, rule.atReset ?? line.usedPct))),
                color: rule.color, isHighlighted: rule.isShown)
        }
        return ProjectionChart.Model(data: line, lines: lines)
    }

    // MARK: - Which lines are drawn

    /// The lines the sheet draws, for as long as it is open: never kept. Which model is best moves
    /// with every reading, and a kept set would draw yesterday's choice over today's list.
    public enum Lines {
        /// Lines on the chart at once, at most. Past ten, the dashed lines stop being told apart.
        public static let cap = 10
        /// Beside the one on the dashboard, the best this many are drawn when the sheet opens.
        public static let bestFew = 3

        /// The shown one and the best few with a record, in the list's order.
        public static func defaults(_ rules: [Rule]) -> [String] {
            let best = Set(rules.filter { $0.canDraw && $0.hasRecord && !$0.isShown }.prefix(bestFew).map(\.id))
            let wanted = rules.filter { $0.canDraw && ($0.isShown || best.contains($0.id)) }
            guard wanted.count > cap else { return wanted.map(\.id) }
            var others = cap - (wanted.contains(where: \.isShown) ? 1 : 0)
            return wanted.compactMap { rule in
                if rule.isShown { return rule.id }
                guard others > 0 else { return nil }
                others -= 1
                return rule.id
            }
        }

        public enum Toggle: Equatable, Sendable {
            case drawn, hidden
            /// Already `cap` lines: nothing changed.
            case refused
        }

        public struct Selection: Equatable, Sendable {
            /// The limit the lines belong to.
            public private(set) var key: String
            /// The drawn models, in the order they were turned on.
            public private(set) var ids: [String] = []
            /// Whether a click changed them.
            public private(set) var touched = false

            public init(key: String = "") { self.key = key }

            public var isFull: Bool { ids.count >= cap }
            public func contains(_ id: String) -> Bool { ids.contains(id) }

            /// Take in a new list. Another limit starts again from its defaults; an untouched
            /// selection follows them; a touched one keeps its clicks, less any model that has no
            /// line any more.
            public mutating func follow(_ rules: [Rule], key: String) {
                if key != self.key { self = Selection(key: key) }
                guard touched else {
                    ids = defaults(rules)
                    return
                }
                let drawable = Set(rules.filter(\.canDraw).map(\.id))
                ids.removeAll { !drawable.contains($0) }
            }

            /// Draw a model or stop drawing it.
            @discardableResult
            public mutating func toggle(_ id: String) -> Toggle {
                if let index = ids.firstIndex(of: id) {
                    ids.remove(at: index)
                    touched = true
                    return .hidden
                }
                guard !isFull else { return .refused }
                ids.append(id)
                touched = true
                return .drawn
            }
        }

        /// Said once the chart has `cap` lines.
        public static var capNote: String { "\(cap) lines at most: hide one to draw another" }

        /// A row's tooltip: what a click does.
        public static func rowHelp(isDrawn: Bool, isFull: Bool) -> String {
            isDrawn ? "Remove from the chart" : isFull ? capNote : "Draw on the chart"
        }
    }
}
