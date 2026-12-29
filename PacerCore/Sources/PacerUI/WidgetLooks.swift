import Foundation
import PacerCore

/// What one widget shows at one moment: its words as they are written, and what it draws, each to
/// the pixel. Two moments with the same look need no new drawing between them.
///
/// macOS draws a widget when the app asks, and each time costs a start of the widgets' program.
/// What is used changes with every request, but "$3.8k" and a bar some hundred pixels long do
/// not. So the app asks when a look is another one, and not when the numbers behind it are.
///
/// **Keep it beside the views.** Each `look` below says what its view in `Widgets/` shows, with
/// the same formatters. A view that shows something new gets it here too, or it is drawn late:
/// with the next thing that does change.
public struct WidgetLook: Equatable, Sendable {
    public private(set) var words: [String] = []
    public private(set) var drawn: [Int] = []

    mutating func say(_ word: String?) { words.append(word ?? "") }

    /// A bar, a ring or a point on a chart: `fraction` of its full length, which is `pixels` long.
    mutating func draw(_ fraction: Double, of pixels: Int) {
        let part = fraction.isFinite ? max(0, min(1, fraction)) : 0
        drawn.append(Int((part * Double(pixels)).rounded()))
    }

    /// A moment that the widget counts from by itself ("resets in 2 hr", "seen 3 min ago"): to
    /// the minute, as it is said some seconds off each time.
    mutating func count(from moment: Date?) {
        drawn.append(moment.map { Int(($0.timeIntervalSince1970 / 60).rounded()) } ?? -1)
    }
}

/// The three sizes that Pacer's widgets come in.
public enum WidgetSize: String, Sendable, CaseIterable {
    case small, medium, large
}

/// How long what a widget draws is at its fullest, in pixels at two a point: from the frames in
/// `Widgets/`, in the largest that macOS makes a widget (170 points high, 364 wide, a large one
/// 382 high), and rather a pixel more than one less. Finer than this nobody can see.
enum WidgetPixels {
    /// Once around a gauge's ring: 96 points across in a small one, 78 in a medium one, 92 at
    /// most in a large one.
    static func ring(_ size: WidgetSize) -> Int {
        switch size {
        case .small: 604
        case .medium: 491
        case .large: 579
        }
    }

    /// The pace chart from 0 to 100%: what its header leaves of the widget, and in a large one of
    /// one of four rows.
    static func paceChart(_ size: WidgetSize) -> Int {
        switch size {
        case .small: 224
        case .medium: 212
        case .large: 128
        }
    }

    /// The pace chart from the window's start to its reset: a small widget, a column of a medium
    /// one, a row of a large one.
    static func paceChartWidth(_ size: WidgetSize) -> Int {
        switch size {
        case .small: 292
        case .medium: 324
        case .large: 664
        }
    }

    /// The highest bar of the daily chart, and of the days of one project.
    static func dayBars(_ size: WidgetSize) -> Int { size == .large ? 580 : 204 }

    /// The longest bar of the projects: the row without the name (92 points) and the cost (50).
    static let projectBar = 356
}

/// A widget as somebody placed it: its kind, its size, and what was set in it.
public struct PlacedWidget: Hashable, Sendable {
    public let kind: String
    public let size: WidgetSize
    /// How far back the daily chart and the projects look.
    public var days: Int?
    /// The project that the projects widget was set to.
    public var project: String?
    /// The limits that were chosen for the two places of the pace chart and the gauges.
    public var left: String?
    public var right: String?

    public init(
        kind: String, size: WidgetSize, days: Int? = nil, project: String? = nil, left: String? = nil,
        right: String? = nil
    ) {
        (self.kind, self.size, self.days, self.project, self.left, self.right) = (kind, size, days, project, left, right)
    }

    /// Every kind in every size it comes in, as it is set when nobody set anything: for when macOS
    /// will not say which are placed.
    public static let all: [PlacedWidget] = [
        (WidgetKinds.todayCost, [WidgetSize.small]), (WidgetKinds.liveSession, [.small, .medium]),
        (WidgetKinds.dailyChart, [.medium, .large]), (WidgetKinds.topProjects, [.medium, .large]),
        (WidgetKinds.paceChart, WidgetSize.allCases), (WidgetKinds.paceGauges, WidgetSize.allCases),
    ].flatMap { kind, sizes in sizes.map { PlacedWidget(kind: kind, size: $0) } }

    /// As `LookbackRangeOption` has them when nothing was chosen.
    private var range: Int { days ?? (kind == WidgetKinds.dailyChart ? 14 : 7) }

    // MARK: - What it shows

    public func look(_ file: WidgetFile?, account: String?, at moment: Date) -> WidgetLook {
        var look = WidgetLook()
        let usage = WidgetUsage(file, account: account, at: moment)
        switch kind {
        case WidgetKinds.todayCost: today(usage, moment, &look)
        case WidgetKinds.dailyChart: dailyChart(usage, &look)
        case WidgetKinds.topProjects: topProjects(usage, file, &look)
        case WidgetKinds.liveSession: liveSession(usage, moment, &look)
        default: limits(WidgetLimits(file, account: account, at: moment), &look)
        }
        return look
    }

    /// `TodayCostWidgetView`.
    private func today(_ usage: WidgetUsage, _ moment: Date, _ look: inout WidgetLook) {
        look.say(pacerWeekdayShort(moment))
        guard let today = usage.today else { return look.say("—") }
        look.say(pacerCost(today.costUSD))
        look.say(pacerTokens(today.tokens))
        look.say("\(today.models)")
    }

    /// `DailyChartWidgetView`: the sum, a bar for each day, and under a large one three numbers.
    private func dailyChart(_ usage: WidgetUsage, _ look: inout WidgetLook) {
        let cost = usage.days(range)
        look.say(usage.isKnown ? pacerCost(cost.totalUSD) : "—")
        bars(cost, &look)
        guard size == .large, !cost.days.isEmpty else { return }
        look.say(pacerCost(cost.todayUSD))
        look.say(pacerCost(cost.averageUSD))
        look.say(pacerCost(cost.dearestUSD))
    }

    private func bars(_ cost: WidgetUsage.Days, _ look: inout WidgetLook) {
        // The chart's scale ends at a round number above its dearest day, and which one is the
        // chart's own choice. This one is at or below it, so that no pixel of a bar is missed: the
        // dearest day, up to its second digit.
        let top = Self.roundAbove(cost.dearestUSD)
        for day in cost.days {
            look.say(day.date + (day.isToday ? " today" : ""))
            look.draw(day.costUSD / top, of: WidgetPixels.dayBars(size))
        }
        // What is written along its side follows that scale.
        look.say(pacerCost(top))
    }

    /// 6130 → 6200, 0.404 → 0.41: the next number above with two digits.
    static func roundAbove(_ amount: Double) -> Double {
        guard amount.isFinite, amount > 0 else { return 1 }
        let step = pow(10, (log10(amount)).rounded(.down) - 1)
        return (amount / step).rounded(.up) * step
    }

    /// `TopProjectsWidgetView`: the dearest projects, or the days of the one it was set to.
    private func topProjects(_ usage: WidgetUsage, _ file: WidgetFile?, _ look: inout WidgetLook) {
        switch project.map({ WidgetProjectChoice($0, in: file) }) {
        case .one(let project):
            let cost = usage.days(range, of: project.id)
            look.say(project.name)
            look.say(pacerCost(cost.totalUSD))
            look.say("\(cost.days.count { $0.costUSD > 0 })")
            bars(cost, &look)
        case .several(let name):
            look.say(name)
        case .gone, nil:
            let projects = usage.projects(inLast: range)
            let shown = projects.prefix(size == .large ? 6 : 4)
            look.say(usage.isKnown ? pacerCost(projects.reduce(0) { $0 + $1.costUSD }) : "—")
            for project in shown {
                look.say(project.name)
                look.say(pacerCost(project.costUSD))
                // As the view has it: a share of the dearest one's.
                look.draw(project.costUSD / max(shown[shown.startIndex].costUSD, 1), of: WidgetPixels.projectBar)
            }
            if size == .large { look.say("\(projects.count)") }
        }
    }

    /// `LiveSessionWidgetView`.
    private func liveSession(_ usage: WidgetUsage, _ moment: Date, _ look: inout WidgetLook) {
        guard let session = usage.session else { return look.say("none") }
        let activity = LiveSessionActivity.from(lastSeen: session.lastActiveAt, now: moment)
        look.say(activity.label)
        look.say(session.project)
        look.say(pacerCost(session.costUSD))
        look.say(pacerTokens(session.totalTokens))
        if size == .medium {
            look.say(session.model.map(pacerModelDisplayName))
            look.count(from: session.firstActiveAt)
        }
        if activity == .active {
            look.say(pacerShortDuration(session.lastActiveAt.timeIntervalSince(session.firstActiveAt)))
        } else {
            look.count(from: session.lastActiveAt)
        }
    }

    /// The limits that it shows: one in a small one, two in a medium one, the first ones in a
    /// large one.
    func shown(of limits: WidgetLimits) -> [WidgetLimit] {
        switch size {
        case .small: return [limits.pair(left, right).left]
        case .medium:
            let pair = limits.pair(left, right)
            return [pair.left] + (pair.right.map { [$0] } ?? [])
        case .large: return Array(limits.all.prefix(kind == WidgetKinds.paceChart ? 4 : 6))
        }
    }

    /// `PaceChartWidgetView` and `PaceGaugesWidgetView`.
    private func limits(_ limits: WidgetLimits, _ look: inout WidgetLook) {
        let isChart = kind == WidgetKinds.paceChart
        for limit in shown(of: limits) {
            look.say(limit.label)
            look.say(limit.isScoped && limit.isActive ? "in effect" : nil)
            switch limit.state {
            case .unread: look.say("unread")
            case .over: look.say("over")
            case .idle(let percent): look.say("idle " + pacerWholePercent(percent))
            case .running(let percent, let resetsAt, _):
                let shown = limit.shown ?? percent
                // Whole, the estimate too (`WidgetLimit.estimate`).
                look.say(PacerMeterFormat.number(shown, isEstimate: false))
                look.say(limit.readBeside)
                // The countdown counts by itself, from here.
                look.count(from: resetsAt)
                look.say(PacerCountdownUnit(from: limit.moment, to: resetsAt).rawValue)
                if isChart {
                    // Beside the number, how full it would be at an even pace, and the colour of both.
                    look.say(pacerWholePercent(limit.evenPercent))
                    look.say("\(PaceBand(usedPct: shown, paceEndPct: limit.evenPercent))")
                    line(of: limit, &look)
                } else {
                    look.say("\(UsageBand(percentage: shown))")
                    // The ring: the reading, and the estimate as its tail.
                    look.draw(percent / 100, of: WidgetPixels.ring(size))
                    look.draw(shown / 100, of: WidgetPixels.ring(size))
                }
            }
        }
        if isChart, size == .large { look.say("\(limits.all.count)") }
    }

    /// The line of the pace chart (`PaceChartView.Data.init(_: WidgetLimit)`): where it turns, and
    /// where nobody read. A reading as high as the one before it is on the line already.
    ///
    /// The line ends at the moment the chart is drawn for, so its end moves with the clock, a
    /// pixel a minute in a session's five hours. That is not followed pixel by pixel: the chart is
    /// drawn again when the even pace beside it is a percent further (`evenSteps`), a hundredth
    /// of its width.
    private func line(of limit: WidgetLimit, _ look: inout WidgetLook) {
        guard case .running(let percent, let resetsAt, let points) = limit.state, limit.duration > 0 else { return }
        // The reset to the minute, as it is said some seconds off each time: or every point of
        // the line would be a pixel further now and then.
        let reset = Date(timeIntervalSince1970: (resetsAt.timeIntervalSince1970 / 60).rounded() * 60)
        let start = reset.addingTimeInterval(-limit.duration)
        var before: Int?
        for point in points {
            var here = WidgetLook()
            here.draw(point.usedPercent / 100, of: WidgetPixels.paceChart(size))
            guard here.drawn[0] != before || point.isAfterGap else { continue }
            before = here.drawn[0]
            look.draw(point.at.timeIntervalSince(start) / limit.duration, of: WidgetPixels.paceChartWidth(size))
            look.draw(point.usedPercent / 100, of: WidgetPixels.paceChart(size))
            look.say(point.isAfterGap ? "gap" : nil)
        }
        look.draw(percent / 100, of: WidgetPixels.paceChart(size))
        // Up to now, unless nobody knows how it went on.
        let isGap = points.last.map { ReadingCoverage.isGap(from: $0.at, to: limit.moment) } ?? false
        look.say(isGap ? "gap" : nil)
    }

    // MARK: - When it shows something else by the clock alone

    /// How many moments of an even pace a timeline holds. Each is a drawing that macOS keeps ahead
    /// of time, so not a week of them: when they are used up it asks for more.
    public static let paceSteps = 24

    /// When the widget shows something else with nothing new from the daemon: the entries of its
    /// timeline after the first. `more` is the last of those that a timeline holds, where there
    /// are more: the app asks for the next ones then (`WidgetsHanded.usedUp`), and with no app
    /// the widget does.
    public func moments(_ file: WidgetFile?, account: String?, after moment: Date) -> (all: [Date], more: Date?) {
        let usage = WidgetUsage(file, account: account, at: moment)
        var all: [Date]
        var more: Date?
        switch kind {
        case WidgetKinds.liveSession: all = usage.sessionChanges
        case WidgetKinds.paceChart, WidgetKinds.paceGauges:
            let limits = WidgetLimits(file, account: account, at: moment)
            all = limits.resets + limits.estimateEnds
                + shown(of: limits).compactMap(\.resetsAt).flatMap(PacerCountdownUnit.steps)
            if kind == WidgetKinds.paceChart {
                // The pace beside the number is by the clock: a step for each whole percent of it.
                // And its colour, which is of the number against that pace.
                // Two limits of one week step together.
                let steps = Set(shown(of: limits).flatMap { $0.evenSteps + $0.bandChanges + $0.gapBegins }).sorted()
                all += steps.prefix(Self.paceSteps)
                if steps.count > Self.paceSteps { more = steps[Self.paceSteps - 1] }
            }
        default: all = usage.dayChanges
        }
        return (Set(all).filter { $0 > moment }.sorted(), more)
    }
}

extension WidgetLimit {
    /// When the even pace is written as another whole percent, from `moment` to the reset.
    var evenSteps: [Date] {
        guard let resetsAt, duration > 0 else { return [] }
        let start = resetsAt.addingTimeInterval(-duration)
        let now = Int(evenPercent.rounded())
        // "62%" is written from 61.5 on. A second later, so that no rounding has it a moment early.
        return (now + 1...max(now + 1, 100)).map { start.addingTimeInterval(duration * (Double($0) - 0.5) / 100 + 1) }
            .filter { $0 > moment && $0 < resetsAt }
    }

    /// When the line of the pace chart stops short of now: nobody has read for too long to say
    /// how it went on.
    var gapBegins: [Date] {
        guard case .running(_, let resetsAt, let points) = state, let last = points.last else { return [] }
        let begins = last.at.addingTimeInterval(ReadingCoverage.maxGap + 1)
        return begins > moment && begins < resetsAt ? [begins] : []
    }

    /// When the number's colour is another one with nothing new read: the even pace has come to
    /// where `PaceBand` draws its lines around what is used.
    var bandChanges: [Date] {
        guard let resetsAt, duration > 0, let shown else { return [] }
        let start = resetsAt.addingTimeInterval(-duration)
        return [shown - 15, shown - 5, shown + 5].map { start.addingTimeInterval(duration * $0 / 100 + 1) }
            .filter { $0 > moment && $0 < resetsAt }
    }
}

/// `0.6h` → `36m`, `6500s` → `1h 48m`: how long a session went on, where a widget has room for
/// no more.
public func pacerShortDuration(_ seconds: TimeInterval) -> String {
    let total = max(0, SafeInt.value(seconds, rounding: .toNearestOrAwayFromZero))
    let h = total / 3600
    let m = (total % 3600) / 60
    // "1063h 12m" is not how a session of weeks is said.
    if h >= 48 { return "\(h / 24)d" }
    if h > 0 { return "\(h)h \(m)m" }
    if m > 0 { return "\(m)m" }
    return "\(total)s"
}

/// What the placed widgets were last handed, to tell which of them would look different now.
///
/// A widget shows its timeline: what it was handed for the moment of the reload, and for each
/// moment after it at which it changes by the clock alone (a day ends, a session goes idle, an
/// estimate stops holding, the even pace is a percent further). So what counts is not whether the
/// daemon's file is another one, but whether a reload now would hand it another timeline than
/// the one it has: something else now, or something else later, or at another time. The daemon
/// writes the file for a later `liveUntil` alone, and nothing looks different then until the
/// old one passes: a timeline that still ended the estimate there would drop one that stands.
public struct WidgetsHanded: Sendable {
    struct Timeline: Sendable {
        var entries: [(from: Date, look: WidgetLook)]
        /// When its moments are used up, where there were more than a timeline holds.
        var usedUp: Date?

        /// As the widgets' program makes it of the file at `now` (`WidgetDrawing.timeline`).
        init(of widget: PlacedWidget, _ file: WidgetFile?, account: String?, at now: Date) {
            let moments = widget.moments(file, account: account, after: now)
            let shown = [now] + moments.all.filter { $0 <= moments.more ?? .distantFuture }
            entries = shown.map { ($0, widget.look(file, account: account, at: $0)) }
            usedUp = moments.more
        }

        /// Whether a widget that has this one shows from `now` on what `fresh`, made at `now`,
        /// would: the same now, and the same at each moment after, as far as this one goes. What
        /// a later one has beyond that (the midnight after next) is no difference yet: a timeline
        /// asks for itself again within half a day (`WidgetNews.promised`), which is before then.
        func showsWhat(_ fresh: Timeline, shows now: Date) -> Bool {
            guard entries.last(where: { $0.from <= now })?.look == fresh.entries.first?.look else { return false }
            let end = (entries.last?.from ?? now).addingTimeInterval(Self.sameMoment)
            let later = entries.filter { $0.from > now }
            let freshLater = fresh.entries.dropFirst().filter { $0.from <= end }
            return later.count == freshLater.count && zip(later, freshLater).allSatisfy {
                $0.look == $1.look && abs($0.from.timeIntervalSince($1.from)) <= Self.sameMoment
            }
        }

        /// The server says the same reset some seconds off each time, and the moments that hang on
        /// it move with it. Nobody sees a widget change a minute early or late.
        static let sameMoment: TimeInterval = 90
    }

    private var timelines: [PlacedWidget: Timeline] = [:]

    public init() {}

    public var isEmpty: Bool { timelines.isEmpty }

    /// The kinds of which a placed widget would be handed another timeline by a reload, was never
    /// handed any, or has used up the moments it was handed.
    public func kinds(
        toReloadOf placed: [PlacedWidget], _ file: WidgetFile?, account: String?, at now: Date
    ) -> Set<String> {
        Set(placed.filter { widget in
            guard let timeline = timelines[widget] else { return true }
            if let usedUp = timeline.usedUp, usedUp <= now { return true }
            return !timeline.showsWhat(Timeline(of: widget, file, account: account, at: now), shows: now)
        }.map(\.kind))
    }

    /// When the first of them has used up its moments, and is to be handed the next ones.
    public func usedUp(of placed: [PlacedWidget]) -> Date? {
        placed.compactMap { timelines[$0]?.usedUp }.min()
    }

    /// A reload of `kind` was asked for: what its widgets show from now on, as the widgets'
    /// program works it out from the same file.
    public mutating func hand(
        _ kind: String, to placed: [PlacedWidget], _ file: WidgetFile?, account: String?, at now: Date
    ) {
        for widget in placed where widget.kind == kind {
            timelines[widget] = Timeline(of: widget, file, account: account, at: now)
        }
        // One that was taken away is handed nothing any more.
        let still = Set(placed)
        timelines = timelines.filter { $0.key.kind != kind || still.contains($0.key) }
    }
}
