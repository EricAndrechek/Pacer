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
/// `values` is assigned only when the four keys differ from it, so a read
/// that finds none of them changed publishes nothing and redraws nothing.
///
/// **Two ways a change gets here.** The writer says so: Settings' Menu bar
/// card, the only writer of these keys, calls `settingsWritten()` once its
/// write has returned, and that reads the keys at once, on the main thread,
/// from the same `UserDefaults` instance the write went through. And, as a
/// fallback for any other writer, the store's `didChangeNotification`, which
/// reads them off the main thread (`CoalescedRead`): it fires on every write
/// to the store, the busy ones included, and nearly all of those change none
/// of these keys. On macOS 15 that off-main read could still find the old
/// value after the write had returned (CI's macos-15 runner, repeatedly; never
/// macOS 26), which is why a writer must not leave it to the fallback.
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
    /// The store writers write through: the direct path reads it on main.
    @ObservationIgnored private var store: UserDefaults?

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

    /// A writer of these keys says it has written: read them now, on the main
    /// thread, from the store it wrote through, and publish if they changed.
    /// Four keys, only when someone changes a setting. Call it after the
    /// write has returned.
    public func noteChanged() {
        guard let store else { return }
        apply(Values.read(store))
    }

    /// `noteChanged()` on the app's, from any thread.
    public nonisolated static func settingsWritten() {
        if Thread.isMainThread {
            MainActor.assumeIsolated { shared.noteChanged() }
        } else {
            Task { @MainActor in shared.noteChanged() }
        }
    }

    /// Read `store` now, on the calling thread: for a render that has just
    /// written the settings it draws and cannot wait for the watch.
    public func reloadNow(from store: UserDefaults = PacerPreferences.store) {
        apply(Values.read(store))
    }

    /// Follow every write to `store`, reading the keys off the main thread.
    /// `offMainRead` stands in for that read in a test.
    func watch(_ store: UserDefaults, offMainRead: (@Sendable () -> Values)? = nil) {
        guard observer == nil else { return }
        self.store = store
        // UserDefaults is documented thread-safe; it just isn't marked Sendable.
        nonisolated(unsafe) let readStore = store
        let read = CoalescedRead(read: offMainRead ?? { Values.read(readStore) },
                                 apply: { [weak self] new in self?.apply(new) })
        self.read = read
        // No queue, and a hop (#456): defaults post this on the writer's
        // thread, and `queue: .main` would make each writer wait for main.
        // Always a hop, even from the main thread: the read then starts after
        // a main-thread write has returned, not from inside it (see above).
        observer = NotificationCenter.default.addObserver(
            forName: UserDefaults.didChangeNotification, object: store, queue: nil
        ) { _ in
            Task { @MainActor in Self.storeDidChange(read) }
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
