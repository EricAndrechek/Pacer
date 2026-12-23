import Foundation
import Observation

/// The four settings the menu-bar label draws from (its chips, icon style,
/// icon driver and rings), published only when one of them changes.
///
/// **They are the engine's** (`menubar`, `core/docs/settings.md`): what
/// somebody chose to see at a glance goes with them to their next computer,
/// and the Menu bar card changes it there. `AppSettingsFollower` reads it
/// from the engine and calls `apply`, and keeps a copy of it in
/// `PacerPreferences.privateStore`, so that the label draws the last look it
/// had at the next launch, before the engine answers, with no flash of the
/// default. Nothing watches that store, so saving the copy redraws nothing.
///
/// The label used to read them with `@AppStorage` on the App Group store.
/// SwiftUI re-ran its body on every write to that store, not only to these
/// keys, and the store is written all night: the telemetry send budget every
/// ten seconds or so while sending, the poller's scope mirror, update and
/// price checks, other processes. On a night with every display asleep that
/// was 62 label passes in the stall log (`defaults change, menu bar label`),
/// and each one that found a clock-driven number moved laid the status item
/// out again (`status item layout`), the cost #428 gated everywhere else.
/// `values` is assigned only when it differs, so a read that finds nothing
/// changed publishes nothing and redraws nothing.
@MainActor
@Observable
public final class MenuBarLabelSettings {

    public struct Values: Equatable, Sendable, Codable {
        public var chips: String
        public var iconStyle: String
        public var iconDriver: String
        public var ringWindows: String

        public init(chips: String, iconStyle: String, iconDriver: String, ringWindows: String) {
            self.chips = chips
            self.iconStyle = iconStyle
            self.iconDriver = iconDriver
            self.ringWindows = ringWindows
        }

        /// What holds where nobody said anything: activity rings, one ring
        /// per window, reads at a glance what the gauge needle could only
        /// show for one.
        public static let unsaid = Values(
            chips: "icon,five_hour_pct", iconStyle: MenuBarIconStyle.activityRings.rawValue,
            iconDriver: MenuBarWindows.defaultDriverKey,
            ringWindows: MenuBarWindows.defaultRingWindowKeys.joined(separator: ","))

        /// As an app before the engine kept them had them in the App Group
        /// store, where it wrote one: what is carried to the engine once
        /// (`AppSettingsFollower`), and drawn until then. A legacy "" driver
        /// (the old "Auto") and an empty ring list are what holds without.
        public nonisolated static func read(_ store: UserDefaults) -> Values {
            func said(_ key: String) -> String? { store.string(forKey: key) }
            let driver = said(PacerPreferenceKeys.menuBarIconDriver).flatMap { $0.isEmpty ? nil : $0 }
            let rings = said(PacerPreferenceKeys.menuBarRingWindows).flatMap { $0.isEmpty ? nil : $0 }
            return Values(
                chips: said(PacerPreferenceKeys.menuBarChips) ?? unsaid.chips,
                iconStyle: said(PacerPreferenceKeys.menuBarIconStyle) ?? unsaid.iconStyle,
                iconDriver: driver ?? unsaid.iconDriver,
                ringWindows: rings ?? unsaid.ringWindows)
        }

        /// The copy of what the engine said last. Nil until it has said once.
        public nonisolated static func saved(in store: UserDefaults) -> Values? {
            guard let data = store.data(forKey: PacerPreferenceKeys.menuBarCopy) else { return nil }
            return try? JSONDecoder().decode(Values.self, from: data)
        }

        public nonisolated func save(in store: UserDefaults) {
            guard let data = try? JSONEncoder().encode(self) else { return }
            store.set(data, forKey: PacerPreferenceKeys.menuBarCopy)
        }

        /// What to draw before the engine has answered in this process: the
        /// copy, or before there is one, what the app had itself.
        public nonisolated static func atLaunch(copy: UserDefaults, before: UserDefaults) -> Values {
            saved(in: copy) ?? read(before)
        }
    }

    /// The app's, from the copy of what the engine said last.
    public static let shared = MenuBarLabelSettings(
        values: Values.atLaunch(copy: PacerPreferences.privateStore, before: PacerPreferences.store))

    /// What the label draws. Assigned only when it differs.
    public private(set) var values: Values

    /// How many times `values` has been published, for tests.
    @ObservationIgnored public private(set) var publishes = 0

    public init(values: Values) {
        self.values = values
    }

    /// Publish `new` if it differs from what is shown. True when published.
    @discardableResult
    public func apply(_ new: Values) -> Bool {
        guard new != values else { return false }
        values = new
        publishes += 1
        return true
    }
}
