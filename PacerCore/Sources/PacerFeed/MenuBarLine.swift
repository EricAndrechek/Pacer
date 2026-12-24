import Foundation
import PacerCore
import PacerUI

/// What stands in the menu bar, from left to right, and what hovering it says.
///
/// Equal until something that is drawn changes: every change makes macOS draw the status item again
/// for each menu bar of each display.
public struct MenuBarLine: Equatable, Sendable {
    public enum Item: Equatable, Sendable {
        /// Nil where the limit was never read, which must not pass for 0%.
        case symbol(name: String, band: UsageBand?)
        /// One to three, from the outside in.
        case rings([Double?])
        /// With `isEstimate`, the daemon's estimate between two readings, drawn with its decimal.
        case percent(prefix: String?, Double?, isEstimate: Bool = false)
        case text(String)
    }

    public let items: [Item]
    public let tooltip: String
    /// When an estimate that is drawn stops on its own, and the reading is drawn again: the one
    /// moment the label has to be drawn anew with nothing new said. Nil while none is drawn.
    public let estimateEnds: Date?

    /// `limits` and `today` are nil until they were read.
    public init(settings: MenuBarLabelSettings.Values, limits: ShownLimits?, today: TodaysUse?, now: Date) {
        let windows = limits?.windows ?? MenuBarWindows.unread
        let chips = MenuBarChipItem.parseList(settings.chips)

        // The number shown, also for its colour: the estimate while that holds.
        func used(_ window: MenuBarWindowItem) -> Double? { window.fuelRow(now: now).shown }
        func isEstimate(_ window: MenuBarWindowItem?) -> Bool { window?.fuelRow(now: now).estimate != nil }
        func window(_ key: String) -> MenuBarWindowItem? { windows.first { $0.key == key } }
        // Beside another percentage the one of the session has to say whose it is.
        let isAlone = !chips.contains { chip in
            switch chip {
            case .fixed(.sevenDayPct), .scoped, .account: true
            case .fixed: false
            }
        }

        func item(_ chip: MenuBarChipItem) -> Item? {
            switch chip {
            case .fixed(.icon):
                let style = MenuBarIconStyle(rawValue: settings.iconStyle) ?? .gaugeNeedle
                guard style == .activityRings else {
                    let driver = MenuBarWindows.resolveDriver(key: settings.iconDriver, windows: windows)
                    let band = driver.flatMap(used).map(UsageBand.init(percentage:))
                    return .symbol(name: style.symbol(band), band: band)
                }
                let keys = settings.ringWindows.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }
                return .rings(MenuBarWindows.resolveRingWindows(keys: keys, windows: windows).map(used))
            case .fixed(.fiveHourPct):
                if let session = window(RateLimitWindowName.fiveHour) {
                    return .percent(prefix: isAlone ? nil : "5h ", used(session), isEstimate: isEstimate(session))
                }
                // A plan without a limit for a session: its week, unless that has a chip already.
                return chips.contains(.fixed(.sevenDayPct)) ? nil : item(.fixed(.sevenDayPct))
            case .fixed(.sevenDayPct):
                let week = window(RateLimitWindowName.sevenDay)
                return .percent(prefix: "7d ", week.flatMap(used), isEstimate: isEstimate(week))
            case .fixed(.todayCost):
                return .text(today.map { pacerCost($0.costUSD) } ?? "—")
            case .fixed(.todayTokens):
                return .text(today.map { pacerTokens(Int64($0.tokens)) } ?? "—")
            case .fixed(.activeModel):
                return .text(today?.latestModel.map(pacerModelDisplayName) ?? "—")
            case .scoped(let key):
                // One that the account does not have right now is left out, not drawn as 0%.
                guard let window = window(key), let used = used(window) else { return nil }
                return .percent(prefix: window.displayName + " ", used, isEstimate: isEstimate(window))
            case .account(let account, let key):
                guard let pinned = limits?.pinned[account], let window = pinned.windows.first(where: { $0.key == key }),
                      let used = used(window) else { return nil }
                return .percent(prefix: pinned.name + " ", used, isEstimate: isEstimate(window))
            }
        }
        items = chips.compactMap(item)
        tooltip = Self.tooltip(windows, now: now)
        let drawn = windows + (limits?.pinned.values.flatMap(\.windows) ?? [])
        estimateEnds = drawn.compactMap { window in
            window.fuelRow(now: now).estimate == nil ? nil : window.live?.until
        }.min()
    }

    /// "5h: 42% • 7d: 41% • Fable: 16% • read 3m ago • 5h resets in 2 hr." An estimate says the
    /// reading under it, always: "5h: 42.6% (read 42% 3m ago)", so that hovering answers what the
    /// provider last said. The age at the end is then of the readings that no estimate said.
    private static func tooltip(_ windows: [MenuBarWindowItem], now: Date) -> String {
        var facts: [String] = []
        var unsaid: [Date] = []
        for window in windows {
            let row = window.fuelRow(now: now)
            guard let shown = row.shown else { continue }
            if let readout = row.readout, readout.isEstimate {
                let read = readout.readAt.map { readout.readText(age: PacerReadAge.string($0, now: now)) }
                    ?? readout.readPercentText
                facts.append("\(window.shortName): \(readout.text) (\(read))")
            } else {
                facts.append("\(window.shortName): \(pacerWholePercent(shown))")
                unsaid += [window.sampledAt].compactMap { $0 }
            }
        }
        guard !facts.isEmpty, windows.contains(where: { $0.sampledAt != nil }) else { return "Pacer — collecting…" }
        if let readAt = unsaid.max() { facts.append("read \(PacerReadAge.string(readAt, now: now))") }
        let session = windows.first { $0.key == RateLimitWindowName.fiveHour }
        if let resetsAt = session?.fuelRow(now: now).resetsAt {
            facts.append("5h resets \(pacerRelative(resetsAt, now: now))")
        }
        return facts.joined(separator: " • ")
    }
}

extension MenuBarFuelRow {
    /// As one number. Of a window that is not running, nothing is used.
    var used: Double? {
        switch value {
        case .noReading: nil
        case .idle: 0
        case .percent(let percent): percent
        }
    }

    /// The number shown: the estimate while that holds, else `used`.
    var shown: Double? { estimate ?? used }
}

extension MenuBarWindowItem {
    var shortName: String {
        switch key {
        case RateLimitWindowName.fiveHour: "5h"
        case RateLimitWindowName.sevenDay: "7d"
        default: displayName
        }
    }
}

private extension MenuBarIconStyle {
    func symbol(_ band: UsageBand?) -> String {
        switch (self, band) {
        case (.gaugeNeedle, .green), (.gaugeNeedle, nil): "gauge.with.dots.needle.0percent"
        case (.gaugeNeedle, .yellow): "gauge.with.dots.needle.33percent"
        case (.gaugeNeedle, .orange): "gauge.with.dots.needle.67percent"
        case (.gaugeNeedle, .red): "gauge.with.dots.needle.100percent"
        case (.ringFill, .green), (.ringFill, nil): "circle.dotted"
        case (.ringFill, .yellow): "circle.lefthalf.filled"
        case (.ringFill, .orange): "circle.righthalf.filled"
        case (.ringFill, .red), (.dot, _), (.activityRings, _): "circle.fill"
        }
    }
}
