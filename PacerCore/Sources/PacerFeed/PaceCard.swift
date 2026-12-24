import Foundation
import PacerClient
import PacerCore
import PacerUI

/// How full each limit is and how it came to that: the card "Rate-limit pace".
///
/// What depends on the clock is asked of it with the moment, as nothing tells that a minute went
/// by: where an even pace would be, that a limit ran out, how far the line goes.
public struct PaceCard: Equatable, Sendable {
    /// Nil for all accounts.
    public let scope: String?
    /// The one that is logged in first.
    public private(set) var accounts: [Account]

    public struct Account: Equatable, Sendable, Identifiable {
        /// Empty where nobody knows whose the limits are.
        public let id: String
        public let name: String
        public let plan: String?
        /// Claude Code uses it, and it is not signed out.
        public let isSignedIn: Bool
        /// The other programs that used it lately, beside its name.
        public let clients: AccountClients
        /// When its login ends, beside its name a few days ahead.
        public let login: AccountLogin?
        public internal(set) var limits: [Limit]

        let loginEnded: Bool
        /// Something was used on it after its limits were last read. Said so, and not as the
        /// moment it was last used: that one moves with every request, and the card would be
        /// another one each time for a line that says the same.
        let usedSinceRead: Bool

        public var readAt: Date? { limits.compactMap(\.readAt).max() }

        init(
            _ account: Accounts.Account?, limits: [Limit] = [], loginEnded: Bool = false, usedSinceRead: Bool = false
        ) {
            let login = account.flatMap(AccountLogin.init)
            id = account?.id ?? ""
            name = account?.label ?? "Account"
            plan = account?.plan
            isSignedIn = (account?.isActive ?? false) && login?.isSignedOut != true
            clients = account.map(AccountClients.init) ?? .none
            self.login = login
            self.limits = limits
            self.loginEnded = loginEnded
            self.usedSinceRead = usedSinceRead
        }

        /// Its name line alone, without limits: for pictures.
        public init(header account: Accounts.Account) { self.init(account) }

        /// The login ran out while nobody used the account. Whoever used it since the last reading
        /// is about to renew it, and between two readings there is nothing to say.
        public func isPaused(at now: Date) -> Bool {
            guard loginEnded, let readAt, now.timeIntervalSince(readAt) >= 10 * 60 else { return false }
            return !usedSinceRead
        }
    }

    /// A limit of an account, with what its column draws.
    public struct Limit: Equatable, Sendable, Identifiable {
        /// Of all columns, as two accounts have the same limits.
        public let id: String
        /// Whose it is, nil where nobody knows, and its `identity`: what the daemon is asked about
        /// it by.
        public let account: String?
        public let window: String
        public let name: String
        /// From one reset to the next, in seconds.
        public let duration: TimeInterval
        /// Of some models, and not of everything.
        public let isScoped: Bool
        /// Nil when nobody ever read it.
        public let used: Double?
        public let readAt: Date?
        /// Nil while nothing is used, when no window is running.
        public let resetsAt: Date?
        /// The one of those of some models that binds now.
        public let isActive: Bool
        public let severity: Severity?
        /// Others are read, and this one is not any more.
        public internal(set) var isStale = false
        /// Why, where that is known.
        public internal(set) var whyStale: String?
        /// When the meter was first read back low after it fell to about zero in the middle of
        /// this cycle. Nil where another limit of the account says it of the same fall.
        public internal(set) var resetEarlyAt: Date?

        let burnPerHour: Double?
        /// As far as it was read.
        let line: PaceChartView.Data?
        /// Where the meter fell from, ringed on the chart: the line's last point before it was
        /// read back low. Each limit that fell has one, also where another one says it in words.
        let earlyReset: PaceChartView.Data.Point?
        /// Where the daemon has it at the reset of this cycle, where it says that.
        var forecast: AtReset?
        /// What the daemon says of it between two readings.
        var live: LiveEstimate?

        static func id(account: String?, window: String) -> String { "\(account ?? "")|\(window)" }

        /// The number as it is shown at `now`: the daemon's estimate while that holds, else the
        /// reading. Nil where nothing was read.
        public func readout(at now: Date) -> LiveReadout? {
            used.map { LiveReadout(reading: $0, readAt: readAt, resetsAt: resetsAt, live: live, now: now) }
        }

        /// When an estimate that is shown stops on its own and the reading is shown again, with
        /// nothing new said: the one moment the column must be drawn anew of itself.
        public func estimateEnds(at now: Date) -> Date? {
            readout(at: now)?.isEstimate == true ? live?.until : nil
        }

        public func cycle(at now: Date) -> DisplayCycle? {
            resetsAt.map { DisplayCycle.resolve(resetsAt: $0, duration: duration, now: now) }
        }

        /// The line up to `now`. A limit that ran out has none.
        public func line(at now: Date) -> PaceChartView.Data? {
            cycle(at: now)?.isAwaiting == false ? line?.reaching(now, by: PaceLines.grain(of: duration)) : nil
        }

        /// The line as the card draws it: with a ring where the meter fell when it was reset
        /// early, and going on to where it will likely be at the reset. The picture to share has
        /// neither, as 0.9's had none.
        public func chart(at now: Date) -> PaceChartView.Data? {
            line(at: now).map { line in
                let ringed = earlyReset.map { line.withEarlyResets([$0]) } ?? line
                let ahead = atReset(at: now)
                return ringed.withProjection(ahead?.percent, reachesFullAt: ahead?.mayHitAt, reachesFull: ahead?.mayHit ?? false)
            }
        }

        /// What the daemon says of its reset, while this cycle runs and is still read: of one that
        /// is not read any more, or full already, there is nothing to say ahead.
        public func atReset(at now: Date) -> AtReset? {
            guard let forecast, !isStale, !isFull(at: now), cycle(at: now)?.isAwaiting == false else { return nil }
            return forecast
        }

        /// "reset early Tue 11 AM", while this cycle runs: also of a limit that is not read any
        /// more, as it is a reading, of the moment the meter fell.
        public func resetEarly(at now: Date) -> Date? {
            cycle(at: now)?.isAwaiting == false ? resetEarlyAt : nil
        }

        /// A rate as `burn(at:)` says it: whole from 10 on, else to a tenth. The engine works it
        /// out anew for every answer, and a rate of 32.6 that is 32.5 five seconds later is the
        /// same "+33%/hr": kept as it is said, the column is the same one too.
        static func burnAsSaid(_ rate: Double) -> Double {
            Double(burnDigits(rate)) ?? rate
        }

        private static func burnDigits(_ rate: Double) -> String {
            String(format: rate >= 9.95 ? "%.0f" : "%.1f", rate)
        }

        /// "+16%/hr", while it goes up and is still read.
        public func burn(at now: Date) -> String? {
            guard let burnPerHour, burnPerHour >= 0.05, !isStale, let readAt,
                  now.timeIntervalSince(readAt) <= 30 * 60, cycle(at: now)?.isAwaiting == false else { return nil }
            return "+\(Self.burnDigits(burnPerHour))%/hr"
        }

        /// Nothing is left of it until it resets, as far as it is still read.
        public func isFull(at now: Date) -> Bool {
            guard let used, !isStale else { return false }
            return used.rounded(.down) >= 100 && cycle(at: now)?.isAwaiting == false
        }
    }

    /// Where a limit will likely be when it resets (`/v1/limits/forecast`). A point, and the
    /// calibrated range one step in, in its tooltip (AGENTS.md, "Forecasts and estimates").
    public struct AtReset: Equatable, Sendable {
        public let percent: Double
        public let low: Double?
        public let high: Double?
        /// How it was said, in words: the daemon picks a way by its record (`core/crates/forecast`,
        /// `Rule`), and names it.
        public let how: String
        /// That the limit may be reached first, where such a claim was right often enough before.
        public let mayHit: Bool
        /// When, only of a limit shorter than a day, and only where the daemon says it.
        public let mayHitAt: Date?

        /// Nil where the daemon gives no number, or one at the limit that it does not back as a
        /// claim: that would be a warning that nothing stands behind.
        init?(_ said: LimitsForecast.Forecast, now: Date) {
            let mayHit = said.mayHit == true
            guard let percent = said.atResetPercent, percent.isFinite, mayHit || percent < 99.5 else { return nil }
            // As far as it is drawn: whole in the chip and the tooltip, and a point of the chart is
            // a percent high. Cut to a tenth, which rounds to the same whole number, so that a
            // forecast worked out again to the same end is the same value and draws nothing. The
            // moment it may be full is said as "in 45 min", and was `now` and some seconds: another
            // one at every question.
            self.percent = PacerMeterFormat.tenths(percent)
            low = said.lowPercent.map(PacerMeterFormat.tenths)
            high = said.highPercent.map(PacerMeterFormat.tenths)
            how = Self.how(said.rule)
            self.mayHit = mayHit
            mayHitAt = mayHit ? said.mayHitInSeconds.map { now.addingTimeInterval($0).toTheMinute } : nil
        }

        /// A rule nobody here knows yet is one of earlier windows too: every one of them is.
        static func how(_ rule: String?) -> String {
            switch rule {
            case "stays": "Little more was added from moments like this one before."
            case "average-pace": "At the pace of this window so far."
            case "last-eight": "Where the last windows of this limit ended."
            default: "By how your earlier windows went on from moments like this one."
            }
        }

        /// Whether it says anything beside `used`: not where it rounds to the number already shown,
        /// as one number is never written twice. The chip says "holds until reset" instead.
        public func isNews(beside used: Double?) -> Bool {
            guard !mayHit, let used else { return true }
            return SafeInt.value(percent, rounding: .toNearestOrAwayFromZero)
                != SafeInt.value(used, rounding: .toNearestOrAwayFromZero)
        }

        /// The chip, in 0.9's words and its one colour rule (`ForecastChip` there): the colour says
        /// where the limit ends up, by `UsageBand`; how sure it is goes in the words ("may", the
        /// tooltip's range), never in the colour.
        ///
        ///     ≈39% at reset            green     ends under 50%
        ///     ≈65% at reset            yellow    50–75%
        ///     ≈84% at reset            orange    75–90%
        ///     may hit limit in 9 hr    red       may be reached first, as claims like it were
        ///     holds until reset        grey      ends where it is: no number shown twice
        public struct Chip: Equatable, Sendable {
            public let text: String
            /// Nil for grey.
            public let band: UsageBand?
        }

        public func chip(at now: Date, used: Double?) -> Chip {
            if mayHit {
                guard let mayHitAt, mayHitAt > now else { return Chip(text: "may hit limit", band: .red) }
                return Chip(text: "may hit limit in \(MenuBarWindows.roughly(mayHitAt.timeIntervalSince(now)))", band: .red)
            }
            guard isNews(beside: used) else { return Chip(text: "holds until reset", band: nil) }
            let shown = SafeInt.value(percent, rounding: .toNearestOrAwayFromZero)
            return Chip(text: "≈\(shown)% at reset", band: UsageBand(percentage: Double(shown)))
        }

        /// The range and how it was said, one step in.
        public var help: String {
            func whole(_ value: Double) -> String { "\(SafeInt.value(value, rounding: .toNearestOrAwayFromZero))%" }
            guard let low, let high else { return "Where it will likely be when it resets. \(how)" }
            return "Likely \(whole(low))–\(whole(high)) at reset: four in five such ranges held so far. \(how)"
        }
    }

    /// That the server itself calls a limit close, and in which color that is said.
    public struct Severity: Equatable, Sendable {
        public let word: String
        public let band: UsageBand

        /// Nil for a word that says nothing is wrong, and for one that nobody here knows.
        init?(_ word: String?, used: Double) {
            switch word?.lowercased() {
            case "warning", "warn", "elevated", "approaching", "near_limit":
                band = UsageBand(percentage: max(used, 75))
            case "critical", "exceeded", "blocked", "hard", "over_limit", "throttled":
                band = .red
            default: return nil
            }
            self.word = word?.lowercased() ?? ""
        }
    }

    /// All that a column of the card is drawn from, and so all that it is compared by: one that
    /// is equal to the one before is not drawn again (`PaceColumn`, `.equatable()`).
    ///
    /// Its `==` is the one the compiler makes, of every field here and of every one of `Limit`,
    /// the estimate between two readings and when that ends among them. Keep it so: a field that
    /// is left out is a column that stops following it, with nothing to show for it. What a
    /// column draws beside this, it reads itself (the minute, the pointer over it).
    public struct Column: Equatable, Sendable {
        public let limit: Limit
        /// Whose it is, by name. Nil where that is said elsewhere, or there is only one.
        public let owner: String?
        public let ownerIsSignedIn: Bool
        /// "topped 90% in 3 of 73 cycles · hit the limit 1×".
        public let past: String?
        /// Whether a click on its forecast opens every model beside it.
        public let opensForecast: Bool

        /// Of the owner the name and the chip are drawn, and not the other limits of the account.
        public init(limit: Limit, owner: Account?, past: String?, opensForecast: Bool) {
            self.limit = limit
            self.owner = owner?.name
            self.ownerIsSignedIn = owner?.isSignedIn ?? false
            self.past = past
            self.opensForecast = opensForecast
        }
    }

    public var hasReading: Bool { accounts.contains { $0.limits.contains { $0.used != nil } } }
    public var hasScoped: Bool { accounts.contains { $0.limits.contains(where: \.isScoped) } }

    // MARK: - Asking

    /// Further behind than this of what was read last of anybody, an account is not read any more:
    /// each is asked about every ten minutes.
    private static let longestLag: TimeInterval = 15 * 60

    /// With the same `lines` each time, only the limits that were read since are asked for again.
    public init(
        _ daemon: PacerClient, scope: String?, lines: PaceLines = PaceLines(), now: Date = PacerClock.now
    ) async throws {
        self.scope = scope
        let known = try await daemon.accounts().accounts.filter { !$0.unattributed }
        let limits = try await daemon.limits().accounts
        // In the same read as the limits, so that the two agree. A daemon that does not answer it
        // yet, or not right now, leaves the card as it was without one.
        let forecasts = (try? await daemon.limitsForecast().forecasts) ?? []
        // Two accounts' limits do not add up, so all of them means each.
        let shown = known.filter { scope == nil || $0.id == scope }
        accounts = []
        for account in shown.isEmpty ? [nil] : shown.map(Optional.some) {
            let its = limits.first { $0.account == account?.id }
            let theirs = forecasts.filter { $0.account == account?.id }
            accounts.append(try await Self.read(daemon, account, its, theirs, lines, now: now))
        }
        if accounts.count > 1 { markStale() }
    }

    private static func read(
        _ daemon: PacerClient, _ account: Accounts.Account?, _ its: AllLimits.OfOne?,
        _ forecasts: [LimitsForecast.Forecast], _ lines: PaceLines, now: Date
    ) async throws -> Account {
        let items = its?.limits.items ?? MenuBarWindows.unread
        let lines = try await lines.of(items, daemon, account: account?.id, now: now)
        let windows = Dictionary((its?.limits.windows ?? []).map { ($0.identity, $0) }) { first, _ in first }
        let limits = items.map { item in
            let window = windows[item.key]
            let line = lines[item.key]
            let fell = window?.resetEarlyAt
            return Limit(
                id: Limit.id(account: account?.id, window: item.key), account: account?.id, window: item.key,
                name: item.displayName, duration: item.duration,
                isScoped: item.isScoped, used: item.usedPercentage, readAt: item.sampledAt,
                resetsAt: item.resetsAt, isActive: item.isScoped && window?.isActive == true,
                severity: item.isScoped ? Severity(window?.severity, used: item.usedPercentage ?? 0) : nil,
                whyStale: its?.trouble?.sentence, resetEarlyAt: fell,
                burnPerHour: window?.recentBurnPercentPerHour.map(Limit.burnAsSaid),
                line: line, earlyReset: fell.flatMap { at in line?.points.last { $0.time < at } },
                forecast: Self.forecast(of: item, in: forecasts, now: now), live: item.live)
        }
        // By the moments as they were read, to the second: the limits' own are kept to the minute.
        let lastUsedAt = account?.usage == nil ? nil : account?.lastSeenAt
        let readAt = (its?.limits.windows ?? []).map(\.sampledAt).max()
        let usedSinceRead = lastUsedAt.map { used in readAt.map { used > $0 } ?? false } ?? false
        return Account(
            account, limits: Self.sayingEachResetOnce(limits), loginEnded: its?.trouble?.why == "login-ended",
            usedSinceRead: usedSinceRead)
    }

    /// The forecast of this cycle of `item`. The reset is written anew with each answer and
    /// jitters, so the same cycle is one whose reset is within half a window (AGENTS.md,
    /// "Correctness").
    static func forecast(
        of item: MenuBarWindowItem, in forecasts: [LimitsForecast.Forecast], now: Date
    ) -> AtReset? {
        guard let resetsAt = item.resetsAt else { return nil }
        let said = forecasts.first { said in
            said.window == item.key
                && said.resetsAt.map { abs($0.timeIntervalSince(resetsAt)) < item.duration / 2 } == true
        }
        return said.flatMap { AtReset($0, now: now) }
    }

    /// One reset can empty several limits at once: a weekly one takes the week and a model's week
    /// down together. Each chart has its ring, and one limit says it in words, so that the time is
    /// not written twice: the one that fell furthest, the earlier column of two. Falls within an
    /// hour of each other are one, as a reading that is behind can put the old level back for a
    /// while. As 0.9 did.
    static func sayingEachResetOnce(_ limits: [Limit]) -> [Limit] {
        let fell = limits.indices
            .compactMap { index in limits[index].resetEarlyAt.map { (index: index, at: $0) } }
            .sorted { ($0.at, $0.index) < ($1.at, $1.index) }
        func height(_ index: Int) -> Double { limits[index].earlyReset?.value ?? 0 }
        var out = limits
        var start = 0
        while start < fell.count {
            var end = start
            while end + 1 < fell.count, fell[end + 1].at.timeIntervalSince(fell[start].at) < 3600 { end += 1 }
            let one = fell[start...end].map(\.index)
            let says = one.max { (height($0), -$0) < (height($1), -$1) }
            for index in one where index != says { out[index].resetEarlyAt = nil }
            start = end + 1
        }
        return out
    }

    private mutating func markStale() {
        guard let newest = accounts.compactMap(\.readAt).max() else { return }
        for account in accounts.indices {
            for limit in accounts[account].limits.indices {
                guard let readAt = accounts[account].limits[limit].readAt else { continue }
                accounts[account].limits[limit].isStale = newest.timeIntervalSince(readAt) > Self.longestLag
            }
        }
    }
}

/// How the windows that run filled. Each is up to a week of readings (160 kB and more), and of
/// several accounts mostly one is at work, so a line is asked for again only when its readings can
/// show what the last ones do not.
///
/// A limit that was read again, as one is every few seconds while agents work, has its line made
/// of the readings that are kept: they are asked for one to a stretch of time (`stretch(of:)`, a
/// pixel or so of the chart), and the line ends in what the limit says of itself now, so within a
/// stretch no question would add a point to it. Asked again it is when a stretch went by, when
/// the window is another one, when it says less than before (a reset: where the meter fell from
/// is a reading), and every ten minutes.
public actor PaceLines {
    private struct Asked: Hashable {
        let account: String?
        let duration: TimeInterval
    }
    private struct Told {
        var items: [MenuBarWindowItem]
        /// When the readings were asked for.
        let at: Date
        /// As they came, by window.
        let readings: [String: [PaceReading]]
        var lines: [String: PaceChartView.Data]
    }
    private var told: [Asked: Told] = [:]
    /// What is older can be learned later, as whose a reading was.
    private static let longest: TimeInterval = 10 * 60

    public init() {}

    /// By identity. Those of one length are asked together, as a week of readings of a window of
    /// five hours is a lot that nobody draws.
    func of(
        _ items: [MenuBarWindowItem], _ daemon: PacerClient, account: String?, now: Date
    ) async throws -> [String: PaceChartView.Data] {
        var all: [String: PaceChartView.Data] = [:]
        // An estimate moves every few seconds while somebody works, and a line is of readings only.
        let running = items.filter { ($0.resetsAt ?? .distantPast) > now }.map(\.asRead)
        for (duration, items) in Dictionary(grouping: running, by: \.duration).sorted(by: { $0.key < $1.key }) {
            let asked = Asked(account: account, duration: duration)
            if var kept = told[asked], (0..<Self.longest).contains(now.timeIntervalSince(kept.at)) {
                if kept.items != items, now.timeIntervalSince(kept.at) < Self.stretch(of: duration),
                   Self.goOn(kept.items, items, duration: duration) {
                    kept.items = items
                    kept.lines = Self.lines(of: items, from: kept.readings, duration: duration)
                    told[asked] = kept
                }
                if kept.items == items {
                    all.merge(kept.lines) { $1 }
                    continue
                }
            }
            let readings = try await Self.ask(of: items, daemon, account: account, duration: duration, now: now)
            let lines = Self.lines(of: items, from: readings, duration: duration)
            told[asked] = Told(items: items, at: now, readings: readings, lines: lines)
            all.merge(lines) { $1 }
        }
        return all
    }

    /// What the end of a line moves by, in seconds: a stretch, and never less than the minute that
    /// the clock of the views goes by. A week's line is about 300 points wide, so a point of it is
    /// half an hour: its end at the second of each reading, and then at each minute, was a chart
    /// laid out again 30 to 45 times a minute to move a dot by nothing that can be seen.
    static func grain(of duration: TimeInterval) -> TimeInterval { max(60, stretch(of: duration)) }

    /// One reading of it is enough of a line, in seconds: a four-hundredth of the window, and
    /// never so long that a gap is hidden in it.
    static func stretch(of duration: TimeInterval) -> TimeInterval {
        max(1, (min(duration / Double(PaceChartView.Data.plotPointCap), ReadingCoverage.maxGap * 0.8)).rounded(.down))
    }

    /// Whether `now` are the limits of `before` read again, each in the window it was in and none
    /// with less used: then their lines go on, and end where the limits are now.
    static func goOn(_ before: [MenuBarWindowItem], _ now: [MenuBarWindowItem], duration: TimeInterval) -> Bool {
        guard before.map(\.key) == now.map(\.key) else { return false }
        return zip(before, now).allSatisfy { before, now in
            // One that had no reading has no line to go on with.
            guard let was = before.usedPercentage, let used = now.usedPercentage,
                  let readBefore = before.sampledAt, let read = now.sampledAt,
                  let resetBefore = before.resetsAt, let resets = now.resetsAt else { return before == now }
            // The server writes the reset anew each time, some seconds apart (AGENTS.md, rule 9).
            return used >= was && read >= readBefore && abs(resets.timeIntervalSince(resetBefore)) < duration / 2
        }
    }

    private static func ask(
        of items: [MenuBarWindowItem], _ daemon: PacerClient, account: String?, duration: TimeInterval, now: Date
    ) async throws -> [String: [PaceReading]] {
        let from = items.compactMap(\.resetsAt).min().map { $0.addingTimeInterval(-duration) } ?? now
        let answer = try await daemon.readings(ReadingsQuestion(
            from: .at(from), account: account, windows: items.map(\.key), stretch: Int(stretch(of: duration))))
        return Dictionary(uniqueKeysWithValues: Set(items.map(\.key)).map { ($0, answer.line(of: $0)) })
    }

    private static func lines(
        of items: [MenuBarWindowItem], from readings: [String: [PaceReading]], duration: TimeInterval
    ) -> [String: PaceChartView.Data] {
        var lines: [String: PaceChartView.Data] = [:]
        for item in items {
            guard let used = item.usedPercentage, let resetsAt = item.resetsAt, let readAt = item.sampledAt
            else { continue }
            lines[item.key] = .cycle(
                // An item's moment is to the minute, so the reading it is of can be half a minute
                // after it: that one is of the line too.
                of: readings[item.key] ?? [], usedPct: used, resetsAt: resetsAt, duration: duration,
                now: readAt.addingTimeInterval(30), endsBy: grain(of: duration))
        }
        return lines
    }
}

extension Readings {
    /// Those of one window. One that a session drew again without saying of when it is can be older
    /// than it was heard, so it counts only where it says that more is used than was known.
    func line(of window: String) -> [PaceReading] {
        var line: [PaceReading] = []
        for reading in readings where reading.window == window {
            if reading.undated == true, let last = line.last, reading.usedPercent <= last.percent { continue }
            line.append(PaceReading(at: reading.at, percent: reading.usedPercent, resetsAt: reading.resetsAt))
        }
        return line
    }
}

/// How each limit ended up before, as the line under its chart: "topped 90% in 3 of 73 cycles ·
/// hit the limit 1×". By the id of a `PaceCard.Limit`.
///
/// Not in `PaceCard`: an engine that does not know the question yet has all the rest of the card, and
/// this changes only when a window ends.
public struct PastCycles: Equatable, Sendable {
    public let byLimit: [String: String]

    /// With fewer cycles than this a count says nothing.
    private static let fewest = 5

    public init(_ daemon: PacerClient, account: String?) async throws {
        let cycles = try await daemon.limitCycles(account: account).cycles
        let said = cycles.compactMap { of in
            Self.sentence(of).map { (PaceCard.Limit.id(account: of.account, window: of.window), $0) }
        }
        byLimit = Dictionary(said) { first, _ in first }
    }

    private static func sentence(_ of: LimitCycles.OfOne) -> String? {
        guard of.finished >= fewest else { return nil }
        let nearly = of.over90 == 0
            ? "never topped 90% in \(of.finished) cycles"
            : "topped 90% in \(of.over90) of \(of.finished) cycles"
        return "\(nearly) · \(of.full == 0 ? "never hit the limit" : "hit the limit \(of.full)×")"
    }
}

/// What each account was used for, ever: "12,431 turns · 3 Jun – 9 Sep". By id.
///
/// Not in `PaceCard`: this changes with every request, and the limits do not.
public struct AccountsUsed: Equatable, Sendable {
    public let byId: [String: String]

    public init(_ daemon: PacerClient, calendar: Calendar = .current) async throws {
        let rows = try await daemon.usage(UsageQuestion(by: [.account])).rows
        let said = rows.compactMap { row in row.account.map { ($0, Self.sentence(row, calendar)) } }
        byId = Dictionary(said) { first, _ in first }
    }

    private static func sentence(_ row: Usage.Row, _ calendar: Calendar) -> String {
        let turns = "\(row.requests.formatted()) turns"
        guard let first = row.firstAt, let last = row.lastAt else { return turns }
        let style = Date.FormatStyle(timeZone: calendar.timeZone).day().month(.abbreviated)
        let days = calendar.isDate(first, inSameDayAs: last)
            ? last.formatted(style) : "\(first.formatted(style)) – \(last.formatted(style))"
        return "\(turns) · \(days)"
    }
}
