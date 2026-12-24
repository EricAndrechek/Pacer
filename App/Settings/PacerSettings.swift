import Foundation
import SwiftUI
import PacerCore

/// This Mac's own preferences, as `PacerPreferenceKeys` names them.
///
/// Never rename a key: what somebody chose would be gone. One that changes its meaning gets a new
/// name.
public enum PacerSettings {
    public static var store: UserDefaults { PacerPreferences.store }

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
    public typealias MenuBarIconStyle = PacerCore.MenuBarIconStyle
    public typealias MenuBarChipItem = PacerCore.MenuBarChipItem

    public typealias Key = PacerPreferenceKeys

    // MARK: - Defaults

    /// Of what a window looks like now. What the menu bar shows is the engine's (`menubar`), and
    /// holds without anything registered here: `MenuBarLabelSettings.Values.unsaid`.
    nonisolated(unsafe) public static let defaults: [String: Any] = [
        Key.timeRange:             "90d",
        Key.projectsSort:          "cost",
    ]

    public static func registerDefaults() {
        store.register(defaults: defaults)
    }
}
