import Foundation
import PacerClient
import PacerCore

/// The setting `menubar` (`core/docs/settings.md`, "The menu bar"): the engine's words on one side,
/// what the label draws (`MenuBarLabelSettings.Values`) on the other.
///
/// What this app does not know is kept: a field, an icon or a chip of a newer Pacer's stays in the
/// setting whatever else is changed here, and a field that nobody changed stays unsaid.
public enum MenuBarSetting {
    public typealias Values = MenuBarLabelSettings.Values

    /// The engine's words for the icon styles.
    static let styles: [(style: MenuBarIconStyle, word: String)] = [
        (.gaugeNeedle, "gauge"), (.ringFill, "ring"), (.dot, "dot"), (.activityRings, "rings"),
    ]

    private static let used = "used"

    /// What the label draws of `value`. A field that is not there, or that this app cannot draw,
    /// is what holds where nothing was said (`Values.unsaid`).
    public static func values(_ value: JSON?) -> Values {
        let unsaid = Values.unsaid
        let icon = value?["icon"]?.text.flatMap { word in styles.first { $0.word == word }?.style.rawValue }
        let limit = value?["icon_limit"]?.text.flatMap { $0.isEmpty ? nil : $0 }
        let rings = value?["rings"]?.list?.compactMap(\.text).filter { !$0.isEmpty }
        let chips = value?["chips"]?.list.map { $0.compactMap(item) }
        return Values(
            chips: chips.map(MenuBarChipItem.serializeList) ?? unsaid.chips,
            iconStyle: icon ?? unsaid.iconStyle,
            iconDriver: limit ?? unsaid.iconDriver,
            ringWindows: rings.flatMap { $0.isEmpty ? nil : $0.joined(separator: ",") } ?? unsaid.ringWindows)
    }

    /// The setting for `values`, with all else that `old` had. A field is written only where
    /// `values` has something else than `old` comes to.
    public static func value(_ values: Values, keeping old: JSON?) -> JSON {
        var fields = old?.object ?? [:]
        let was = Self.values(old)
        if values.iconStyle != was.iconStyle,
           let word = styles.first(where: { $0.style.rawValue == values.iconStyle })?.word {
            fields["icon"] = .text(word)
        }
        if values.iconDriver != was.iconDriver, !values.iconDriver.isEmpty {
            fields["icon_limit"] = .text(values.iconDriver)
        }
        if values.ringWindows != was.ringWindows {
            fields["rings"] = .texts(values.ringWindows.split(separator: ",").map(String.init))
        }
        if values.chips != was.chips {
            fields["chips"] = .list(chips(MenuBarChipItem.parseList(values.chips), keeping: old?["chips"]?.list ?? []))
        }
        return .object(fields)
    }

    /// What an app before this one had chosen, for the engine: only what is not what holds without.
    /// Nil where that is nothing. `withAccounts` false leaves out the chips of one account each: the
    /// engine refuses the whole setting when one names an account it does not know.
    public static func carried(_ before: Values, withAccounts: Bool = true) -> JSON? {
        var before = before
        if !withAccounts {
            let kept = MenuBarChipItem.parseList(before.chips).filter { if case .account = $0 { false } else { true } }
            before.chips = MenuBarChipItem.serializeList(kept)
        }
        let said = Self.value(before, keeping: nil)
        return said.object?.isEmpty == false ? said : nil
    }

    /// One chip of the setting, if this app draws it.
    static func item(_ chip: JSON) -> MenuBarChipItem? {
        switch chip["show"]?.text ?? "" {
        case "icon": return .fixed(.icon)
        case "cost_today": return .fixed(.todayCost)
        case "tokens_today": return .fixed(.todayTokens)
        case "model": return .fixed(.activeModel)
        case used:
            guard let limit = chip["limit"]?.text, !limit.isEmpty else { return nil }
            if let account = chip["account"]?.text, !account.isEmpty {
                return .account(accountId: account, window: limit)
            }
            switch limit {
            case RateLimitWindowName.fiveHour: return .fixed(.fiveHourPct)
            case RateLimitWindowName.sevenDay: return .fixed(.sevenDayPct)
            default: return .scoped(identity: limit)
            }
        default: return nil
        }
    }

    static func chip(_ item: MenuBarChipItem) -> JSON {
        func shows(_ word: String) -> JSON { .object(["show": .text(word)]) }
        func usedOf(_ limit: String) -> JSON { .object(["show": .text(used), "limit": .text(limit)]) }
        switch item {
        case .fixed(.icon): return shows("icon")
        case .fixed(.fiveHourPct): return usedOf(RateLimitWindowName.fiveHour)
        case .fixed(.sevenDayPct): return usedOf(RateLimitWindowName.sevenDay)
        case .fixed(.todayCost): return shows("cost_today")
        case .fixed(.todayTokens): return shows("tokens_today")
        case .fixed(.activeModel): return shows("model")
        case .scoped(let identity): return usedOf(identity)
        case .account(let account, let window):
            return .object(["show": .text(used), "limit": .text(window), "account": .text(account)])
        }
    }

    /// The chips of `items`, and among them those of `old` that this app does not draw: each after
    /// the one it came after, or first, or last where that one was taken out.
    static func chips(_ items: [MenuBarChipItem], keeping old: [JSON]) -> [JSON] {
        var unknown: [(after: MenuBarChipItem?, chip: JSON)] = []
        var after: MenuBarChipItem?
        for chip in old {
            if let known = Self.item(chip) { after = known } else { unknown.append((after, chip)) }
        }
        var placed = Set<Int>()
        var out: [JSON] = []
        func place(after item: MenuBarChipItem?) {
            for (n, it) in unknown.enumerated() where it.after == item && !placed.contains(n) {
                out.append(it.chip)
                placed.insert(n)
            }
        }
        place(after: nil)
        for item in items {
            out.append(Self.chip(item))
            place(after: item)
        }
        for (n, it) in unknown.enumerated() where !placed.contains(n) { out.append(it.chip) }
        return out
    }
}
