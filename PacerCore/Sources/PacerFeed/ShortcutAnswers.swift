import Foundation
import PacerClient
import PacerCore
import PacerUI

/// What an action of Pacer's gives a shortcut: a value to go on with, and the sentence that is
/// shown or said.
public struct ShortcutAnswer<Value: Equatable & Sendable>: Equatable, Sendable {
    public let value: Value
    public let sentence: String
}

/// What the actions in Shortcuts answer, all out of one snapshot: what was used by all accounts
/// together, and the limits of the one that is logged in, whatever the window shows. A shortcut
/// must not change its mind because somebody clicked on another account.
public struct ShortcutAnswers: Sendable {
    /// There is nothing to give. Better said than a number that looks like one.
    public enum Missing: Error, Equatable, Sendable {
        case reading
        case fiveHourLimit
        /// The last one ended, and the next begins with the next use.
        case runningWindow

        public var sentence: String {
            switch self {
            case .reading: "Pacer has not read your limits yet."
            case .fiveHourLimit: "This account has no 5-hour limit."
            case .runningWindow: "No 5-hour window is running. The next one starts when you use Claude."
            }
        }
    }

    private let snapshot: Snapshot
    /// All of it, also what this app does not know.
    private let whole: JSON
    private let now: Date

    public init(_ whole: Whole<Snapshot>, now: Date = PacerClock.now) {
        snapshot = whole.answer
        self.whole = whole.json
        self.now = now
    }

    /// Where Pacer is closed, the shortcut opens it, and Pacer its engine: until that one listens
    /// nobody answers, so `patience` goes by before the caller hears of it.
    public init(_ daemon: PacerClient, patience: Duration = .seconds(8)) async throws {
        self.init(try await Self.patiently(patience) { try await daemon.wholeSnapshot() })
    }

    /// Has the engine take in what agents wrote since, for a shortcut that asks next.
    public static func catchUp(_ daemon: PacerClient, patience: Duration = .seconds(8)) async throws {
        _ = try await patiently(patience) { try await daemon.catchUp() }
    }

    private static func patiently<Value>(_ patience: Duration,
                                         _ ask: () async throws -> Value) async throws -> Value {
        let end = ContinuousClock.now + patience
        while true {
            do {
                return try await ask()
            } catch PacerClientError.away where ContinuousClock.now < end {
                try await Task.sleep(for: .milliseconds(250))
            }
        }
    }

    // MARK: - Limits

    /// 0 to 100. An account without this limit has all of it left.
    public func fiveHourUsage() throws -> ShortcutAnswer<Double> {
        do {
            return try usage(of: RateLimitWindowName.fiveHour)
        } catch Missing.fiveHourLimit {
            return ShortcutAnswer(value: 0, sentence: Missing.fiveHourLimit.sentence)
        }
    }

    public func sevenDayUsage() throws -> ShortcutAnswer<Double> {
        try usage(of: RateLimitWindowName.sevenDay)
    }

    public func fiveHourReset() throws -> ShortcutAnswer<Date> {
        guard let resetsAt = try window(RateLimitWindowName.fiveHour).fuelRow(now: now).resetsAt else {
            throw Missing.runningWindow
        }
        return ShortcutAnswer(value: resetsAt,
                              sentence: "Your 5-hour limit resets \(pacerRelative(resetsAt, now: now)).")
    }

    private func usage(of key: String) throws -> ShortcutAnswer<Double> {
        // As in the menu bar: past its reset, what was read is of the window before.
        guard let used = try window(key).fuelRow(now: now).used else { throw Missing.reading }
        return ShortcutAnswer(value: used,
                              sentence: "\(MenuBarWindows.name(of: key)) usage is \(pacerWholePercent(used)).")
    }

    private func window(_ key: String) throws -> MenuBarWindowItem {
        guard let window = snapshot.limits.items.first(where: { $0.key == key }) else { throw Missing.fiveHourLimit }
        guard window.usedPercentage != nil else { throw Missing.reading }
        return window
    }

    // MARK: - What was used

    public var todayCost: ShortcutAnswer<Double> {
        let cost = snapshot.cost.todayUSD
        return ShortcutAnswer(value: cost, sentence: "Today's Claude Code cost is \(pacerCostExact(cost)).")
    }

    public var weekCost: ShortcutAnswer<Double> {
        let cost = snapshot.cost.weekUSD
        return ShortcutAnswer(value: cost, sentence: "This week's Claude Code cost is \(pacerCostExact(cost)).")
    }

    public var monthCost: ShortcutAnswer<Double> {
        let cost = snapshot.cost.monthUSD
        return ShortcutAnswer(value: cost, sentence: "This month's Claude Code cost is \(pacerCostExact(cost)).")
    }

    /// Input and output, without the cache.
    public var todayTokens: ShortcutAnswer<Int> {
        let tokens = snapshot.tokens.todayTotal
        return ShortcutAnswer(value: tokens, sentence: "You've used \(tokens.formatted()) tokens today.")
    }

    // MARK: - All of it

    /// The answer of `/v1/snapshot`, laid out to be read (`core/docs/api.md`).
    public func json() throws -> ShortcutAnswer<String> {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes]
        let text = String(decoding: try encoder.encode(whole), as: UTF8.self)
        func used(_ short: String, _ key: String) -> String? {
            // Without this limit there is nothing to say of it.
            guard let window = snapshot.limits.items.first(where: { $0.key == key }) else { return nil }
            return "\(short) " + (window.fuelRow(now: now).used.map(pacerWholePercent) ?? "—")
        }
        let facts = [used("5h", RateLimitWindowName.fiveHour), used("7d", RateLimitWindowName.sevenDay),
                     "\(pacerCostExact(snapshot.cost.todayUSD)) today"]
        return ShortcutAnswer(value: text, sentence: facts.compactMap { $0 }.joined(separator: ", ") + ".")
    }
}
