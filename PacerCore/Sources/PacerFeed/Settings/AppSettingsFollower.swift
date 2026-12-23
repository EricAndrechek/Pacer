import Foundation
import PacerClient
import PacerCore

/// The settings that the app draws or checks itself, followed from the engine that keeps them with
/// every other one: `menubar`, which the menu bar label draws, and `telemetry.crashes` and
/// `telemetry.usage`, which every send checks. They can be changed anywhere, in the app, with
/// `pacer telemetry off` at a terminal or in the person's settings file, and hold here too.
///
/// **A copy of each is kept here,** written only when it changes: the label's in
/// `PacerPreferences.privateStore`, so that it draws the last look at the next launch before the
/// engine answers; the switches' in the App Group store, which `TelemetryConsent` reads on every
/// send. Until the switches were read once, nothing is sent.
///
/// **Once, what an app before this one had is carried to the engine,** where the engine has
/// nothing said of it yet: the four keys of the menu bar, and the two toggles. The old keys are not
/// read after that.
@MainActor
public final class AppSettingsFollower {
    public struct Stores {
        /// The copy of the menu bar's look, and what was carried: a store that nothing watches.
        public let mine: UserDefaults
        /// The App Group store: the switches' copy, and what an app before this one had.
        public let shared: UserDefaults

        public init(mine: UserDefaults, shared: UserDefaults) {
            self.mine = mine
            self.shared = shared
        }
    }

    private let feed: CoreFeed
    private let label: MenuBarLabelSettings
    private let stores: Stores
    /// False beside the person's Pacer, as in a render: that reads and draws, and writes nothing.
    private let mayWrite: Bool
    /// The switches' copy changed. `crashesTurnedOn`: crash reports were off and are on now.
    private let switchesChanged: @MainActor (_ crashesTurnedOn: Bool) -> Void
    /// The menu bar's copy changed.
    private let lookChanged: @MainActor () -> Void
    private var following: Task<Void, Never>?
    /// What the label is to draw once somebody can see it.
    private var look: MenuBarLabelSettings.Values?
    private var drawing: Task<Void, Never>?

    public init(feed: CoreFeed, label: MenuBarLabelSettings, stores: Stores, mayWrite: Bool,
                switchesChanged: @escaping @MainActor (_ crashesTurnedOn: Bool) -> Void = { _ in },
                lookChanged: @escaping @MainActor () -> Void = {}) {
        self.feed = feed
        self.label = label
        self.stores = stores
        self.mayWrite = mayWrite
        self.switchesChanged = switchesChanged
        self.lookChanged = lookChanged
    }

    /// Reads them now, and again whenever a setting may have changed, for as long as the app runs.
    /// Nothing holds it while every display sleeps or the screen is locked: a no to a switch holds
    /// before the next send. What the label draws waits for somebody to see it.
    public func start() {
        guard following == nil else { return }
        following = Task { [weak self, feed] in
            for await _ in feed.changesNow(of: [.settings]) {
                guard let self else { return }
                await self.read()
            }
        }
    }

    public func stop() {
        following?.cancel()
        following = nil
    }

    /// One read of the engine's settings, and what follows from it.
    func read() async {
        guard let settings = try? await feed.client.settings() else { return }
        heard(settings)
        if mayWrite { await carry(settings) }
    }

    func heard(_ settings: Settings) {
        if mayWrite {
            let crashes = Self.isOn(settings[.telemetryCrashes])
            let usage = Self.isOn(settings[.telemetryUsage])
            let crashesWere = PacerPreferences.telemetryCrashes(from: stores.shared)
            if TelemetryConsent.follow(crashes: crashes, usage: usage, store: stores.shared) {
                switchesChanged(crashesWere == false && crashes)
            }
        }
        let said = settings[.menuBar]
        // Until what this Mac had is in the engine, the label keeps drawing that, and not what
        // holds without it for a moment.
        let isCarrying = mayWrite && said?.saidAt == nil && !stores.mine.bool(forKey: PacerPreferenceKeys.carriedMenuBar)
        let values = isCarrying ? MenuBarLabelSettings.Values.read(stores.shared) : MenuBarSetting.values(said?.value)
        if mayWrite, MenuBarLabelSettings.Values.saved(in: stores.mine) != values {
            values.save(in: stores.mine)
            lookChanged()
        }
        look = values
        guard drawing == nil else { return }
        drawing = Task { [weak self] in
            await self?.feed.untilSeen()
            guard let self else { return }
            if let look { label.apply(look) }
            drawing = nil
        }
    }

    /// A switch is on where somebody said so. Where nobody did, it is off in the app, as in its
    /// engine (`core/docs/reports.md`): the app says what its own were first.
    static func isOn(_ setting: Setting?) -> Bool {
        guard let setting, setting.saidAt != nil, setting.problem == nil else { return false }
        return setting.value?.bool == true
    }

    /// What an app before this one had, into the engine where it has nothing said of it yet.
    private func carry(_ settings: Settings) async {
        let mine = stores.mine
        if !mine.bool(forKey: PacerPreferenceKeys.carriedMenuBar) {
            let had = MenuBarLabelSettings.Values.read(stores.shared)
            let value = settings[.menuBar]?.saidAt == nil ? MenuBarSetting.carried(had) : nil
            if await set(.menuBar, to: value) {
                mine.set(true, forKey: PacerPreferenceKeys.carriedMenuBar)
            }
        }
        if !mine.bool(forKey: PacerPreferenceKeys.carriedTelemetry) {
            let had = PacerPreferences.telemetryBefore(from: stores.shared)
            var isDone = true
            let switches: [(SettingName, Bool)] = [(.telemetryCrashes, had.crashes), (.telemetryUsage, had.usage)]
            for (name, on) in switches where settings[name]?.saidAt == nil {
                isDone = await set(name, to: .bool(on)) && isDone
            }
            if isDone { mine.set(true, forKey: PacerPreferenceKeys.carriedTelemetry) }
        }
    }

    /// Whether it is in the engine now. Nothing to set is done.
    private func set(_ name: SettingName, to value: JSON?) async -> Bool {
        guard let value else { return true }
        return (try? await feed.client.set(name, to: value)) != nil
    }
}
