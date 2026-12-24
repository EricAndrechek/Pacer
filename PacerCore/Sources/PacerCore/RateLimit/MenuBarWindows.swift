import Foundation

/// The names that every plan's two windows have always had.
public enum RateLimitWindowName {
    public static let fiveHour = "five_hour"
    public static let sevenDay = "seven_day"
}

/// One limit as the menu bar shows it. A plain value, so that the order of them, and which one
/// paints the icon, are tested without a view or a daemon.
public struct MenuBarWindowItem: Equatable, Sendable, Identifiable {
    /// The daemon's `identity`: `five_hour`, `seven_day`, or of one model, as
    /// `weekly_scoped|Fable|`. It is also what the settings of the icon hold.
    public let key: String
    /// "5-hour", "7-day", or the model's name.
    public let displayName: String
    /// 0 to 100 as it was last read; nil when it never was, and the row says so.
    public let usedPercentage: Double?
    public let sampledAt: Date?
    /// Nil while nothing is used, when no window is running.
    public let resetsAt: Date?
    /// In seconds.
    public let duration: TimeInterval
    /// `session` or `weekly`; empty for the two that every plan has.
    public let group: String
    /// Of one model, not of the account.
    public let isScoped: Bool
    /// Of those of one model, the one that binds now, as the server last said it. Never one of the
    /// account's two: what the server says of those is not what the dot means.
    public let isActive: Bool
    /// The daemon's estimate between two readings, as it said it. Whether it still holds is a
    /// question of the moment shown (`fuelRow(now:)`).
    public let live: LiveEstimate?

    public var id: String { key }

    /// As it was read, without the estimate: for what is of readings alone, and is not to be asked
    /// for again each time an estimate moves.
    public var asRead: MenuBarWindowItem {
        MenuBarWindowItem(
            key: key, displayName: displayName, usedPercentage: usedPercentage, sampledAt: sampledAt,
            resetsAt: resetsAt, duration: duration, group: group, isScoped: isScoped, isActive: isActive)
    }

    public init(
        key: String, displayName: String, usedPercentage: Double?, sampledAt: Date? = nil,
        resetsAt: Date?, duration: TimeInterval, group: String, isScoped: Bool, isActive: Bool = false,
        live: LiveEstimate? = nil
    ) {
        self.key = key
        self.displayName = displayName
        self.usedPercentage = usedPercentage
        self.sampledAt = sampledAt
        self.resetsAt = resetsAt
        self.duration = duration
        self.group = group
        self.isScoped = isScoped
        self.isActive = isScoped && isActive
        self.live = live
    }

    /// Where this window sits in the sorted run — reusing the dashboard's
    /// glued-heroes ordering so the menu bar and the pace card agree. Fixed
    /// windows anchor `.fiveHour` / `.sevenDay`; scoped windows snap to a side
    /// by their `group`, so a scoped cap never lands *between* the two heroes.
    public var orderingSide: PaceColumnLayout.Side {
        if !isScoped {
            switch key {
            case RateLimitWindowName.fiveHour: return .fiveHour
            case RateLimitWindowName.sevenDay: return .sevenDay
            default: break
            }
        }
        return PaceColumnLayout.scopedSide(
            group: group, duration: duration,
            fiveHourDuration: MenuBarWindows.fiveHourDuration,
            sevenDayDuration: MenuBarWindows.sevenDayDuration)
    }
}

/// Pure logic backing the menu bar's dynamic window handling: the ordered
/// window set (dropdown listing) and the icon-driver resolution (which
/// window's % paints the status-item glyph).
public enum MenuBarWindows {
    /// Fixed-window durations — the anchors the ordering shares with the
    /// dashboard's pace card.
    public static let fiveHourDuration: TimeInterval = 5 * 3600
    public static let sevenDayDuration: TimeInterval = 7 * 86_400

    /// How long a window of the daemon's `group` is that nobody said the length of.
    public static func duration(group: String) -> TimeInterval {
        group == "session" ? fiveHourDuration : sevenDayDuration
    }

    /// The two that every plan has, before anything was read of them.
    public static let unread = [RateLimitWindowName.fiveHour, RateLimitWindowName.sevenDay].map { key in
        MenuBarWindowItem(
            key: key, displayName: name(of: key), usedPercentage: nil, resetsAt: nil,
            duration: key == RateLimitWindowName.fiveHour ? fiveHourDuration : sevenDayDuration,
            group: "", isScoped: false)
    }

    /// Of one of those two.
    public static func name(of key: String) -> String {
        key == RateLimitWindowName.fiveHour ? "5-hour" : "7-day"
    }

    /// Of any that a setting names and that nobody reports now, as the 5-hour one is on a plan that
    /// has none.
    public static func name(ofMissing key: String) -> String {
        unread.contains { $0.key == key } ? name(of: key) : MenuBarChipItem.scopedDisplayName(fromIdentity: key)
    }

    /// Legacy stored icon-driver value (empty string) that historically meant
    /// "auto / the window in effect", resolving to the 5-hour window. The driver
    /// is now chosen **explicitly** (the picker offers no "Auto" row; the default
    /// is the 5-hour window's key), but this legacy value must keep resolving to
    /// the 5-hour window so existing installs don't break — see `resolveDriver`.
    public static let autoDriverKey = ""

    /// The explicit default icon-driver: the 5-hour window. New installs store
    /// this; a legacy `autoDriverKey` ("") resolves to the same window.
    public static let defaultDriverKey = RateLimitWindowName.fiveHour

    /// Hard cap on the number of concentric activity rings the menu-bar icon
    /// draws (Apple-Watch style). Three is the most that stays legible at
    /// menu-bar size.
    public static let maxRingWindows = 3

    /// Default activity-ring window set: outer 5-hour, inner 7-day — the two
    /// rings the `.activityRings` icon drew before the set became configurable,
    /// so existing users' 2-ring icon is unchanged.
    public static let defaultRingWindowKeys = [RateLimitWindowName.fiveHour, RateLimitWindowName.sevenDay]

    /// Order like the dashboard: scoped **session**-side windows, then **5h**,
    /// then **7d**, then scoped **weekly**-side windows, then any longer/other
    /// scoped window — sorting on `(side, duration, displayName, key)`. With
    /// only the two fixed windows this yields exactly `[5h, 7d]`.
    public static func ordered(_ items: [MenuBarWindowItem]) -> [MenuBarWindowItem] {
        items.sorted { lhs, rhs in
            if lhs.orderingSide != rhs.orderingSide {
                return lhs.orderingSide < rhs.orderingSide
            }
            if lhs.duration != rhs.duration { return lhs.duration < rhs.duration }
            if lhs.displayName != rhs.displayName {
                return lhs.displayName.localizedCaseInsensitiveCompare(rhs.displayName) == .orderedAscending
            }
            return lhs.key < rhs.key
        }
    }

    /// The window whose utilization should drive the status-item icon.
    ///
    /// - A specific `key` that is present in the current window set wins.
    /// - A legacy `autoDriverKey` ("") — or a specific key whose window has
    ///   *disappeared* since it was chosen — both fall back to the default
    ///   anchor: the 5-hour block, else the 7-day block, else the first window.
    ///
    /// Returns `nil` only when there are no windows at all — the icon then keeps
    /// its neutral no-data appearance, exactly as before this feature.
    public static func resolveDriver(key: String, windows: [MenuBarWindowItem]) -> MenuBarWindowItem? {
        if !key.isEmpty, let match = windows.first(where: { $0.key == key }) {
            return match
        }
        return windows.first(where: { $0.key == RateLimitWindowName.fiveHour })
            ?? windows.first(where: { $0.key == RateLimitWindowName.sevenDay })
            ?? windows.first
    }

    /// Whether a stored driver `key` names a real, currently-available window
    /// (i.e. the user's explicit pick is live, not silently falling back). The
    /// settings picker uses this to flag a chosen-but-vanished window.
    public static func driverIsResolvable(key: String, windows: [MenuBarWindowItem]) -> Bool {
        key.isEmpty || windows.contains { $0.key == key }
    }

    /// The ordered set of windows the `.activityRings` icon draws — one ring per
    /// key, **outer → inner** in the stored order.
    ///
    /// - Each key maps to its live window; a key whose window has **disappeared**
    ///   from the latest poll is skipped (that ring drops out), and duplicate
    ///   keys are collapsed.
    /// - The result is capped at `maxRingWindows` (3); extra keys are ignored.
    /// - If nothing resolves (every configured window vanished, or the list was
    ///   empty), it falls back to the single default anchor — the 5-hour block,
    ///   else 7-day, else the first window — so the icon is never empty.
    ///
    /// Returns `[]` only when there are no windows at all (the genuine cold
    /// start, before any sample or fixed block exists).
    public static func resolveRingWindows(keys: [String], windows: [MenuBarWindowItem]) -> [MenuBarWindowItem] {
        var seen = Set<String>()
        var resolved: [MenuBarWindowItem] = []
        for key in keys where !key.isEmpty {
            guard seen.insert(key).inserted,
                  let match = windows.first(where: { $0.key == key }) else { continue }
            resolved.append(match)
            if resolved.count == maxRingWindows { break }
        }
        if resolved.isEmpty,
           let anchor = windows.first(where: { $0.key == RateLimitWindowName.fiveHour })
               ?? windows.first(where: { $0.key == RateLimitWindowName.sevenDay })
               ?? windows.first {
            resolved.append(anchor)
        }
        return resolved
    }

    // MARK: - The caption under an account's bars

    /// "5-hour resets in 2 hr · weekly resets in 3 days": the windows at their limit, the one that
    /// ends first before the others, then the most used of the rest, since that is the one that
    /// stops its owner next. Two facts at most, and none said twice: the line is one row of a
    /// narrow menu. A window that is idle or that nothing was used of says nothing.
    public static func caption(_ items: [MenuBarWindowItem], now: Date) -> String {
        captionFacts(items, now: now).map(\.words).joined(separator: " · ")
    }

    /// The facts of `caption`, each with the limit that it is of, so that what is said of a limit
    /// beside it goes with the right one.
    public static func captionFacts(_ items: [MenuBarWindowItem], now: Date) -> [(item: MenuBarWindowItem, words: String)] {
        let running = items.compactMap { item -> (item: MenuBarWindowItem, used: Double, resetsAt: Date)? in
            let row = item.fuelRow(now: now)
            guard let used = row.filled, used > 0, let resetsAt = row.resetsAt else { return nil }
            return (item, used, resetsAt)
        }
        let full = running.filter { $0.used >= 100 }.sorted { $0.resetsAt < $1.resetsAt }
        let rest = running.filter { $0.used < 100 }
            .sorted { $0.used != $1.used ? $0.used > $1.used : $0.resetsAt < $1.resetsAt }
        var facts: [(item: MenuBarWindowItem, words: String)] = []
        var said: Set<String> = []
        for window in full + rest.prefix(1) where facts.count < 2 {
            let when = roughly(window.resetsAt.timeIntervalSince(now))
            guard said.insert(when).inserted else { continue }
            facts.append((window.item, "\(window.item.captionName) resets in \(when)"))
        }
        return facts
    }

    /// "25 min", "28 hr", "4 days". Whole hours and days that are left, as the dashboard's caption
    /// has them (`pacerResetCaption`): rounded up, the menu said "6 days" beside its "5 days".
    public static func roughly(_ seconds: TimeInterval) -> String {
        if seconds < 2 * 3600 { return "\(max(5, Int((seconds / 300).rounded()) * 5)) min" }
        if seconds < 48 * 3600 { return "\(Int(seconds / 3600)) hr" }
        return "\(Int(seconds / 86400)) days"
    }
}

// MARK: - The dropdown's bars (#318)

/// What one window's row in the dropdown draws: a bar, a tick at even pace, and a value or
/// "idle". Decided here, from the item and the instant the menu opened, so the rule is tested
/// rather than buried in a view.
public struct MenuBarFuelRow: Sendable, Equatable {

    public enum Value: Sendable, Equatable {
        /// Never read: "—", not a confident 0%.
        case noReading
        /// No window is running (none was started, or the last one is past its reset and nothing
        /// was read since): "idle" and an empty bar.
        case idle
        case percent(Double)
    }

    /// Of the reading: `.percent` is what was read, and the solid part of the bar.
    public let value: Value
    /// Where even pace would have the window by now, 0–1; nil when none is running.
    public let pace: Double?
    /// The running window's reset, for the caption.
    public let resetsAt: Date?
    /// The number as it is shown, with the daemon's estimate while that holds. Nil where nothing
    /// was read.
    public var readout: LiveReadout? = nil

    /// How far the solid bar goes, the reading; nil draws the empty track.
    public var filled: Double? {
        if case .percent(let percent) = value { percent } else { nil }
    }

    /// How far the lighter tail goes past it: the estimate, when the number is one.
    public var estimate: Double? { readout?.estimate }
}

public extension MenuBarWindowItem {
    /// "5H", "7D", "FABLE": the row's label.
    var barLabel: String {
        switch key {
        case RateLimitWindowName.fiveHour: "5H"
        case RateLimitWindowName.sevenDay: "7D"
        default: displayName.uppercased()
        }
    }

    /// "5-hour", "weekly", "Fable": how the caption names it.
    public var captionName: String {
        switch key {
        case RateLimitWindowName.fiveHour: "5-hour"
        case RateLimitWindowName.sevenDay: "weekly"
        default: displayName
        }
    }

    /// The row at `now`. Past its reset, what was read is of the window before: then only an
    /// estimate that the daemon started anew after that reset fills it, as a tail from nothing.
    func fuelRow(now: Date) -> MenuBarFuelRow {
        guard let used = usedPercentage else {
            return MenuBarFuelRow(value: .noReading, pace: nil, resetsAt: nil)
        }
        let readout = LiveReadout(reading: used, readAt: sampledAt, resetsAt: resetsAt, live: live, now: now)
        guard let resetsAt else {
            let value: MenuBarFuelRow.Value = used > 0 || readout.isEstimate ? .percent(used) : .idle
            return MenuBarFuelRow(value: value, pace: nil, resetsAt: nil, readout: readout)
        }
        let cycle = DisplayCycle.resolve(resetsAt: resetsAt, duration: duration, now: now)
        guard !cycle.isAwaiting else {
            guard readout.isEstimate else { return MenuBarFuelRow(value: .idle, pace: nil, resetsAt: nil) }
            // Nothing is read of the new window yet, and nobody said when it resets.
            return MenuBarFuelRow(value: .percent(0), pace: nil, resetsAt: nil, readout: readout)
        }
        return MenuBarFuelRow(value: .percent(used), pace: cycle.paceFraction, resetsAt: resetsAt, readout: readout)
    }
}
