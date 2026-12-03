import Foundation
import Observation

/// The four settings the menu-bar label draws from (its chips, icon style,
/// icon driver and rings), published only when one of them changes.
///
/// The label used to read them with `@AppStorage` on the App Group store.
/// SwiftUI re-ran its body on every write to that store, not only to these
/// keys, and the store is written all night: the telemetry send budget every
/// ten seconds or so while sending, the poller's scope mirror, update and
/// price checks, other processes. On a night with every display asleep that
/// was 62 label passes in the stall log (`defaults change, menu bar label`),
/// and each one that found a clock-driven number moved laid the status item
/// out again (`status item layout`), the cost #428 gated everywhere else.
///
/// Here the keys are read off the main thread after each write to the store
/// (`CoalescedRead`), and `values` is assigned only when they differ, so a
/// write that changes none of them publishes nothing and redraws nothing. A
/// real change (Settings' Menu bar card, the only writer of these keys)
/// reaches the label within one read.
@MainActor
@Observable
public final class MenuBarLabelSettings {

    public struct Values: Equatable, Sendable {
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

        /// What the label shows with nothing stored and nothing registered:
        /// the same fallbacks its `@AppStorage` declarations had.
        public static let fallback = Values(
            chips: "icon,five_hour_pct", iconStyle: "gauge_needle",
            iconDriver: MenuBarWindows.defaultDriverKey,
            ringWindows: MenuBarWindows.defaultRingWindowKeys.joined(separator: ","))

        /// Read from `store`, registered defaults included, as `@AppStorage`
        /// read them. Safe off the main thread.
        public nonisolated static func read(_ store: UserDefaults) -> Values {
            Values(
                chips: store.string(forKey: PacerPreferenceKeys.menuBarChips) ?? fallback.chips,
                iconStyle: store.string(forKey: PacerPreferenceKeys.menuBarIconStyle) ?? fallback.iconStyle,
                iconDriver: store.string(forKey: PacerPreferenceKeys.menuBarIconDriver) ?? fallback.iconDriver,
                ringWindows: store.string(forKey: PacerPreferenceKeys.menuBarRingWindows) ?? fallback.ringWindows)
        }
    }

    /// The app's, on the App Group store; it starts watching on first use.
    public static let shared: MenuBarLabelSettings = {
        let settings = MenuBarLabelSettings(values: Values.read(PacerPreferences.store))
        settings.watch(PacerPreferences.store)
        return settings
    }()

    /// What the label draws. Assigned only when it differs.
    public private(set) var values: Values

    /// How many times `values` has been published, for tests.
    @ObservationIgnored public private(set) var publishes = 0

    @ObservationIgnored private var read: CoalescedRead<Values>?
    @ObservationIgnored private var observer: NSObjectProtocol?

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

    /// Read `store` now, on the calling thread: for a render that has just
    /// written the settings it draws and cannot wait for the watch.
    public func reloadNow(from store: UserDefaults = PacerPreferences.store) {
        apply(Values.read(store))
    }

    /// Follow every write to `store`, reading the keys off the main thread.
    func watch(_ store: UserDefaults) {
        guard observer == nil else { return }
        // UserDefaults is documented thread-safe; it just isn't marked Sendable.
        nonisolated(unsafe) let readStore = store
        let read = CoalescedRead(read: { Values.read(readStore) },
                                 apply: { [weak self] new in self?.apply(new) })
        self.read = read
        // No queue, and a hop (#456): defaults post this on the writer's
        // thread, and `queue: .main` would make each writer wait for main.
        // A write made on the main thread is handled there at once (its read
        // still runs off main), which is also what lets a test know exactly
        // when the read it caused has landed (`settled()`).
        observer = NotificationCenter.default.addObserver(
            forName: UserDefaults.didChangeNotification, object: store, queue: nil
        ) { _ in
            if Thread.isMainThread {
                MainActor.assumeIsolated { Self.storeDidChange(read) }
            } else {
                Task { @MainActor in Self.storeDidChange(read) }
            }
        }
    }

    private static func storeDidChange(_ read: CoalescedRead<Values>) {
        MainThreadTrail.mark("defaults change")
        read.request()
    }

    /// Returns once every read asked for so far has landed.
    func settled() async {
        await read?.idle()
    }
}
