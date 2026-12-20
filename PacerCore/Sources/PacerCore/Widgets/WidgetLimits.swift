import Foundation

/// One limit as a widget draws it at one moment.
public struct WidgetLimit: Equatable, Identifiable, Sendable {
    public enum State: Equatable, Sendable {
        /// Nobody ever read it, which is not 0%.
        case unread
        /// Nobody has used it since its last reset, so there is no next one yet.
        case idle(percent: Double)
        /// It was reset, and nothing was read since.
        case over
        case running(percent: Double, resetsAt: Date, points: [WidgetFile.Point])
    }

    /// The daemon's `identity`, which a widget that was set to this one keeps.
    public let id: String
    public let label: String
    /// `session` or `weekly`.
    public let group: String
    /// Of one model, not of the account.
    public let isScoped: Bool
    /// Of all of them the one that holds the account back now.
    public let isActive: Bool
    public let duration: TimeInterval
    /// What it is drawn for, which can be a while after it was worked out.
    public let moment: Date
    public let state: State

    init(_ window: WidgetFile.Window, at moment: Date) {
        id = window.identity
        label = window.label
        group = window.group
        isScoped = window.scoped ?? false
        isActive = window.isActive ?? false
        duration = window.lengthSeconds
        self.moment = moment
        state = switch window.resetsAt {
        case nil: .idle(percent: window.usedPercent)
        case let reset? where reset <= moment: .over
        case let reset?: .running(percent: window.usedPercent, resetsAt: reset, points: window.points)
        }
    }

    private init(unread item: MenuBarWindowItem, at moment: Date) {
        id = item.key
        label = item.displayName
        group = item.key == RateLimitWindowName.fiveHour ? "session" : "weekly"
        isScoped = false
        isActive = false
        duration = item.duration
        self.moment = moment
        state = .unread
    }

    /// Those that every plan has, before anything is known.
    static func unread(at moment: Date) -> [WidgetLimit] {
        MenuBarWindows.unread.map { WidgetLimit(unread: $0, at: moment) }
    }

    public var percent: Double? {
        switch state {
        case .unread: nil
        case .over: 0
        case .idle(let percent), .running(let percent, _, _): percent
        }
    }

    public var resetsAt: Date? {
        if case .running(_, let reset, _) = state { reset } else { nil }
    }

    /// How full it would be now if it filled evenly until it resets.
    public var evenPercent: Double {
        resetsAt.map { PaceMath.paceFraction(now: moment, resetsAt: $0, windowDuration: duration) * 100 } ?? 0
    }

    /// What it counts, in the list to choose from. No numbers: that list is open for a while.
    public var about: String {
        switch (isScoped, group) {
        case (true, "session"): "Per-model · session"
        case (true, "weekly"): "Per-model · weekly"
        case (true, _): "Per-model window"
        case (false, "session"): "Session limit · all models"
        case (false, _): "Weekly limit · all models"
        }
    }
}

/// The limits that the widgets show at one moment: of the account that was chosen in the app, or
/// of the one that is logged in, as two accounts' limits do not add up.
public struct WidgetLimits: Equatable, Sendable {
    /// Those of the whole account first, then those of one model: the one that holds the account
    /// back, then the fullest.
    public let all: [WidgetLimit]
    /// What other accounts call theirs.
    private let labels: [String: String]

    public init(_ file: WidgetFile?, account: String?, at moment: Date) {
        let whose = account ?? file?.activeAccountId ?? WidgetFile.unattributed
        let windows = file?.accounts.first { $0.id == whose }?.windows ?? []
        let limits = windows.map { WidgetLimit($0, at: moment) }
        let scoped = limits.filter(\.isScoped).sorted { one, other in
            one.isActive == other.isActive ? one.percent ?? 0 > other.percent ?? 0 : one.isActive
        }
        all = limits.isEmpty ? WidgetLimit.unread(at: moment) : limits.filter { !$0.isScoped } + scoped
        labels = Dictionary((file?.accounts ?? []).flatMap(\.windows).map { ($0.identity, $0.label) }) { one, _ in one }
    }

    /// The two that a widget was set to. One that the account does not have is replaced by the
    /// next one, and neither is shown twice: with a single limit there is no second.
    public func pair(_ left: String?, _ right: String?) -> (left: WidgetLimit, right: WidgetLimit?) {
        let first = all.first { $0.id == left } ?? all[0]
        let others = all.filter { $0.id != first.id }
        if right == first.id { return (first, others.first(where: \.isScoped) ?? others.first) }
        return (first, others.first { $0.id == right } ?? others.first)
    }

    /// When one of them is reset, and so empty.
    public var resets: [Date] { all.compactMap(\.resetsAt) }
}

/// One that a widget can be set to.
public struct WidgetLimitChoice: Equatable, Sendable {
    public let id: String
    public let name: String
    public let about: String?
}

extension WidgetLimits {
    public var choices: [WidgetLimitChoice] { all.map(Self.choice) }

    /// The one that a widget was set to, with a name even when it is gone for now: without one
    /// macOS would forget what was set.
    public func choice(for id: String) -> WidgetLimitChoice {
        if let limit = all.first(where: { $0.id == id }) { return Self.choice(limit) }
        // Every plan has these two but this one, so what is drawn in its place.
        if [RateLimitWindowName.fiveHour, RateLimitWindowName.sevenDay].contains(id) { return Self.choice(all[0]) }
        return WidgetLimitChoice(id: id, name: labels[id] ?? id, about: nil)
    }

    private static func choice(_ limit: WidgetLimit) -> WidgetLimitChoice {
        WidgetLimitChoice(id: limit.id, name: limit.label, about: limit.about)
    }
}
