import Foundation
import SwiftUI
import PacerCore

/// This Mac's own preferences, as `PacerPreferenceKeys` names them.
///
/// Never rename a key: what somebody chose would be gone. One that changes its meaning gets a new
/// name.
public enum PacerSettings {
    public static var store: UserDefaults { PacerPreferences.store }

    public enum MenuBarIconStyle: String, CaseIterable, Identifiable, Sendable {
        case gaugeNeedle  = "gauge_needle"
        case ringFill     = "ring_fill"
        case dot          = "dot"
        case activityRings = "activity_rings"

        public var id: String { rawValue }

        public var label: String {
            switch self {
            case .gaugeNeedle:    return "Gauge needle"
            case .ringFill:       return "Ring fill"
            case .dot:            return "Status dot"
            case .activityRings:  return "Activity rings"
            }
        }
    }

    /// The menu-bar chip model lives in PacerCore so its pure parse/serialize
    /// round trip (including scoped-window chips) is unit-testable. Re-exported
    /// here so the long-standing `PacerSettings.MenuBarChip` /
    /// `PacerSettings.MenuBarChipItem` spellings keep resolving unchanged.
    ///
    /// - `MenuBarChip`      — a built-in chip (icon / 5h% / 7d% / cost /
    ///                        tokens / active model).
    /// - `MenuBarChipItem`  — one entry in the ordered list: `.fixed(chip)` or
    ///                        `.scoped(identity:)` for a per-model window chip.
    public typealias MenuBarChip = PacerCore.MenuBarChip
    public typealias MenuBarChipItem = PacerCore.MenuBarChipItem

    public typealias Key = PacerPreferenceKeys

    // MARK: - Defaults

    nonisolated(unsafe) public static let defaults: [String: Any] = [
        // Activity rings: one ring per window reads at a glance what the gauge
        // needle could only show for one. A default, so it applies to new
        // installs; anyone who picked a style keeps it.
        Key.menuBarIconStyle:      MenuBarIconStyle.activityRings.rawValue,
        // Explicit default: the 5-hour window paints the icon. (A legacy stored
        // "" — the old "Auto" — still resolves to 5-hour via resolveDriver.)
        Key.menuBarIconDriver:     MenuBarWindows.defaultDriverKey,
        // Activity-rings icon: the fixed 2-ring set (outer 5-hour, inner 7-day)
        // so an existing user's rings icon is unchanged. Configurable up to 3.
        Key.menuBarRingWindows:    MenuBarWindows.defaultRingWindowKeys.joined(separator: ","),
        Key.menuBarChips:          "icon,five_hour_pct",
        Key.timeRange:             "90d",
        Key.projectsSort:          "cost",
    ]

    public static func registerDefaults() {
        store.register(defaults: defaults)
    }

    /// Read the ordered chip list as `MenuBarChipItem`s — the full vocabulary,
    /// including scoped per-model window chips (`.scoped(identity:)`). Unknown /
    /// empty tokens are skipped and duplicates collapsed, order preserved.
    public static func menuBarChipItems() -> [MenuBarChipItem] {
        MenuBarChipItem.parseList(store.string(forKey: Key.menuBarChips) ?? "")
    }

    /// Persist the full chip list (fixed + scoped). De-dupes by identity while
    /// preserving order. Empty array stores `""` (tear the status item down).
    public static func setMenuBarChipItems(_ items: [MenuBarChipItem]) {
        var seen = Set<String>()
        let unique = items.filter { seen.insert($0.id).inserted }
        store.set(MenuBarChipItem.serializeList(unique), forKey: Key.menuBarChips)
        // The label hears it from here, not only from the store (#505).
        MenuBarLabelSettings.settingsWritten()
    }

    /// The ordered activity-ring window keys (outer → inner), deduped and capped
    /// at `MenuBarWindows.maxRingWindows` (3). An empty/absent value yields the
    /// default 2-ring set (5-hour + 7-day) so the rings icon is never blank.
    /// Resolution against the live window set — skipping vanished windows — is
    /// `MenuBarWindows.resolveRingWindows`.
    public static func menuBarRingWindowKeys() -> [String] {
        let raw = store.string(forKey: Key.menuBarRingWindows) ?? ""
        let keys = normalizedRingKeys(
            raw.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) })
        return keys.isEmpty ? MenuBarWindows.defaultRingWindowKeys : keys
    }

    /// Persist the activity-ring window keys — deduped, empties dropped, capped
    /// at 3. Order is meaningful (outer → inner).
    public static func setMenuBarRingWindowKeys(_ keys: [String]) {
        store.set(normalizedRingKeys(keys).joined(separator: ","), forKey: Key.menuBarRingWindows)
        MenuBarLabelSettings.settingsWritten()
    }

    /// Dedupe (preserving order), drop empties, cap at `maxRingWindows`.
    private static func normalizedRingKeys(_ keys: [String]) -> [String] {
        var seen = Set<String>()
        var out: [String] = []
        for key in keys where !key.isEmpty && seen.insert(key).inserted {
            out.append(key)
            if out.count == MenuBarWindows.maxRingWindows { break }
        }
        return out
    }
}
