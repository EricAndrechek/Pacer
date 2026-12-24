import Foundation
import PacerClient
import PacerCore
import PacerUI

/// What the alerts can be about: the limits that any account has, and the accounts.
///
/// By itself, as it is asked for when limits are read and accounts change, and is then mostly what
/// it was: which limits there are, and not how full. The settings (`AlertSettings`) are asked for
/// when somebody changed one.
public struct AlertSubjects: Equatable, Sendable {
    /// A limit, as its row is headed.
    public struct Window: Equatable, Sendable {
        public let key: String
        public let title: String
    }

    /// The two that every plan has first, then those of one model.
    public let windows: [Window]
    public let accounts: [ScopeChoice]

    public init(_ daemon: PacerClient) async throws {
        async let accounts = daemon.accounts().accounts.filter { !$0.unattributed }
        async let everybodys = daemon.limits().accounts
        // Of every account, as alerts are about all of them: one can have a limit that the one that
        // is signed in has not.
        var windows: [MenuBarWindowItem] = []
        for window in try await everybodys.flatMap(\.limits.items) where !windows.contains(where: { $0.key == window.key }) {
            windows.append(window)
        }
        if windows.isEmpty { windows = MenuBarWindows.unread }
        let fixed = [RateLimitWindowName.fiveHour, RateLimitWindowName.sevenDay]
        let ordered = fixed.compactMap { key in windows.first { $0.key == key } } + MenuBarWindows.ordered(windows.filter(\.isScoped))
        self.windows = ordered.map { window in
            Window(key: window.key, title: window.isScoped ? window.displayName : window.displayName + " window")
        }
        self.accounts = try await accounts.map { ScopeChoice(id: $0.id, name: $0.label, isSignedIn: $0.isActive) }
    }
}

/// What Settings shows of the alerts: the daemon's settings, and the limits and accounts that they
/// can be about.
public struct AlertSettings: Equatable, Sendable {
    /// One limit, with the percentages at which it is told of.
    public struct Limit: Equatable, Sendable, Identifiable {
        /// Of the setting.
        public let name: SettingName
        public let title: String
        /// False for one that no account has now. Its alerts wait for it to come back.
        public let isPresent: Bool
        /// What holds.
        public let said: JSON?

        public var id: SettingName { name }
        public var isOfOneModel: Bool {
            ![RateLimitWindowName.fiveHour, RateLimitWindowName.sevenDay].contains(name.about.last ?? "")
        }
    }

    public let settings: Settings
    /// Whether macOS shows them, in the daemon's word. Nil where they are off.
    public let notices: String?
    public let limits: [Limit]
    public let accounts: [ScopeChoice]

    /// The one agent there is so far.
    static let agent = "claude-code"

    /// All of it in one go, for whoever asks once.
    public init(_ daemon: PacerClient) async throws {
        try await self.init(daemon, about: try await AlertSubjects(daemon))
    }

    /// The settings as they are, about `subjects` as they were last asked for.
    public init(_ daemon: PacerClient, about subjects: AlertSubjects) async throws {
        async let settings = daemon.settings()
        async let about = daemon.about()
        let said = try await settings
        var limits: [Limit] = []
        let fixed = [RateLimitWindowName.fiveHour, RateLimitWindowName.sevenDay]
        for window in subjects.windows {
            let name = SettingName.alertLimit(agent: Self.agent, limit: window.key)
            // Where nothing was said, the daemon knows what holds of this one.
            var holds = said[name]?.value
            if holds == nil { holds = try await daemon.setting(name).value }
            limits.append(Limit(name: name, title: window.title, isPresent: true, said: holds))
        }
        for setting in said.named("alert.limit") where !limits.contains(where: { $0.name == setting.name }) {
            guard let limit = setting.name.about.last, !fixed.contains(limit), setting.value?["at"]?.list?.isEmpty == false
            else { continue }
            let title = pacerModelDisplayName(MenuBarChipItem.scopedDisplayName(fromIdentity: limit))
            limits.append(Limit(name: setting.name, title: title, isPresent: false, said: setting.value))
        }
        self.settings = said
        self.limits = limits
        self.accounts = subjects.accounts
        notices = try await about.notices
    }
}

/// The percentages at which a limit is told of, as `alert.limit` has them.
public struct LimitLevels: Equatable, Sendable {
    /// From the lowest, each once.
    public private(set) var at: [Int]
    /// Switched off as a whole, with the levels kept.
    public private(set) var isOff: Bool
    /// With every field that the setting came with.
    private var value: [String: JSON]

    public init(_ said: JSON?) {
        value = said?.object ?? [:]
        at = (value["at"]?.list ?? []).compactMap { $0.number.flatMap { Int(safe: $0) } }
        at.sort()
        isOff = value["on"]?.bool == false
    }

    public var json: JSON {
        var value = value
        value["at"] = .list(at.map { .number(Double($0)) })
        value["on"] = .bool(!isOff)
        return .object(value)
    }

    public func turnedOn() -> Self {
        var copy = self
        copy.isOff = false
        return copy
    }

    /// Half way to the top from the highest, so that a second click adds something useful.
    public func withOneMore() -> Self { with(at + [at.last.map { min(99, ($0 + 99) / 2) } ?? 75]) }

    public func without(_ index: Int) -> Self { with(at.enumerated().filter { $0.offset != index }.map(\.element)) }

    public func with(_ level: Int, at index: Int) -> Self {
        guard at.indices.contains(index) else { return self }
        var at = at
        at[index] = min(99, max(1, level))
        return with(at)
    }

    private func with(_ at: [Int]) -> Self {
        var copy = self
        copy.at = Set(at).sorted()
        // With none kept, the first one is also the switch.
        copy.isOff = false
        return copy
    }
}

/// `alert.rule`: an alert of somebody's own.
public struct AlertRule: Equatable, Sendable, Identifiable {
    /// What it is about. A rule with one of a newer Pacer's is in no list here.
    public enum Measure: String, CaseIterable, Sendable, Identifiable {
        case dayCost = "day_cost", weekCost = "week_cost", dayTokens = "day_tokens"

        public var id: String { rawValue }
        public var isMoney: Bool { self != .dayTokens }
        public var label: String {
            switch self {
            case .dayCost: "Today's cost (USD)"
            case .weekCost: "Weekly cost (USD)"
            case .dayTokens: "Today's uncached tokens"
            }
        }
    }

    public let id: String
    public var name: String
    public var measure: Measure
    public var above: Double
    /// Nil for all of them together.
    public var account: String?
    public var on: Bool
    /// With fields that this app does not know.
    private var value: [String: JSON] = [:]

    public init(name: String, measure: Measure, above: Double, account: String?) {
        id = UUID().uuidString.lowercased()
        (self.name, self.measure, self.above, self.account) = (name, measure, above, account)
        on = true
    }

    public init?(_ name: SettingName, _ value: JSON?) {
        guard let id = name.about.first, let value = value?.object,
              let measure = value["metric"]?.text.flatMap(Measure.init), let above = value["above"]?.number else { return nil }
        self.id = id
        self.value = value
        self.measure = measure
        self.above = above
        self.name = value["name"]?.text ?? measure.label
        account = value["account"]?.text
        on = value["on"]?.bool ?? true
    }

    public var setting: SettingName { .alertRule(id) }

    public var json: JSON {
        var value = value
        value["name"] = .text(name)
        value["metric"] = .text(measure.rawValue)
        value["above"] = .number(above)
        value["account"] = account.map(JSON.text)
        value["on"] = .bool(on)
        return .object(value)
    }
}
