import Foundation
import Observation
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
/// **A switch is as the engine says,** also where nobody turned it: on, as decided. But the engine
/// says both are off until the app has carried its own into it (`core/docs/reports.md`, "In the
/// Mac app"), and sends nothing of its own until then either: somebody may have said no to an app
/// before this one.
///
/// **A switch turned off here is off at once,** in the copy, before the engine has heard it, and
/// stays off whatever an engine says until a read has what was stored: also while the engine is
/// not answering, and across a quit. One turned on waits for the engine's word.
///
/// **Once, what an app before this one had is carried to the engine,** where the engine has
/// nothing said of it yet: the four keys of the menu bar, and each of the two toggles that somebody
/// turned. One that nobody turned is not written as if somebody had. The old keys are not read
/// after that.
@MainActor
@Observable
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

    /// The two of Privacy.
    public static let switches: [SettingName] = [.telemetryCrashes, .telemetryUsage]

    @ObservationIgnored private let feed: CoreFeed
    @ObservationIgnored private let label: MenuBarLabelSettings
    @ObservationIgnored private let stores: Stores
    /// False beside the person's Pacer, as in a render: that reads and draws, and writes nothing.
    @ObservationIgnored private let mayWrite: Bool
    /// False where somebody else chooses what the label draws, as the README's pictures do.
    @ObservationIgnored private let drawsLook: Bool
    /// The switches' copy changed. `crashesTurnedOn`: crash reports were off and are on now.
    @ObservationIgnored private let switchesChanged: @MainActor (_ crashesTurnedOn: Bool) -> Void
    /// The menu bar's copy changed.
    @ObservationIgnored private let lookChanged: @MainActor () -> Void
    @ObservationIgnored private var following: Task<Void, Never>?
    /// What the label is to draw once somebody can see it.
    @ObservationIgnored private var look: MenuBarLabelSettings.Values?
    @ObservationIgnored private var drawing: Task<Void, Never>?
    /// The switches turned here, until a read of the engine has them.
    private var turned: [SettingName: Turned] = [:]
    /// Why the last turn of one did not reach the engine, in a sentence.
    private var troubles: [SettingName: String] = [:]
    @ObservationIgnored private var sending: Set<SettingName> = []
    /// Whether this run told the engine that the switches were carried.
    @ObservationIgnored private var hasToldCarried = false

    private struct Turned: Equatable {
        var on: Bool
        /// Of the store, once the engine has it: a read from then on has it too.
        var revision: Int?
    }

    public init(feed: CoreFeed, label: MenuBarLabelSettings, stores: Stores, mayWrite: Bool,
                drawsLook: Bool = true,
                switchesChanged: @escaping @MainActor (_ crashesTurnedOn: Bool) -> Void = { _ in },
                lookChanged: @escaping @MainActor () -> Void = {}) {
        self.feed = feed
        self.label = label
        self.stores = stores
        self.mayWrite = mayWrite
        self.drawsLook = drawsLook
        self.switchesChanged = switchesChanged
        self.lookChanged = lookChanged
        // Turned off before a quit, and not heard by the engine then.
        let unsent = stores.mine.stringArray(forKey: PacerPreferenceKeys.telemetryOffUnsent) ?? []
        for name in Self.switches where unsent.contains(name.word) {
            turned[name] = Turned(on: false)
        }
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

    // MARK: - The switches, for Settings → Privacy

    /// What a switch of Privacy shows: as it was turned here until a read has that, else as
    /// `settings` say, and before they were read, the copy that sends read.
    public func shows(_ name: SettingName, in settings: Settings?) -> Bool {
        if let mine = turned[name], !Self.has(settings, mine) { return mine.on }
        guard let settings else { return copy(of: name) ?? false }
        return Self.isOn(settings[name])
    }

    /// Why the last turn of either did not reach the engine.
    public var trouble: String? {
        Self.switches.lazy.compactMap { self.troubles[$0] }.first
    }

    /// Somebody turned a switch of Privacy. Off holds here at once, engine or not.
    public func turn(_ name: SettingName, _ on: Bool) {
        guard Self.switches.contains(name) else { return }
        troubles[name] = nil
        turned[name] = Turned(on: on)
        if !on {
            unsent(name, true)
            if mayWrite {
                let crashes = name != .telemetryCrashes && copy(of: .telemetryCrashes) == true
                let usage = name != .telemetryUsage && copy(of: .telemetryUsage) == true
                if TelemetryConsent.follow(crashes: crashes, usage: usage, store: stores.shared) {
                    switchesChanged(false)
                }
            }
        }
        Task { await send(name) }
    }

    // MARK: - Reading

    /// One read of the engine's settings, and what follows from it.
    func read() async {
        guard let settings = try? await feed.client.settings() else { return }
        heard(settings)
        // What was turned off here and has not reached it, before anything else.
        for name in Self.switches where turned[name].map({ $0.revision == nil }) == true {
            await send(name)
        }
        if mayWrite { await carry(settings) }
    }

    func heard(_ settings: Settings) {
        for name in Self.switches {
            if let mine = turned[name], Self.has(settings, mine) { turned[name] = nil }
        }
        if mayWrite {
            let crashes = holds(.telemetryCrashes, settings)
            let usage = holds(.telemetryUsage, settings)
            let crashesWere = copy(of: .telemetryCrashes)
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
        guard drawsLook else { return }
        look = values
        guard drawing == nil else { return }
        drawing = Task { [weak self] in
            await self?.feed.untilSeen()
            guard let self else { return }
            if let look { label.apply(look) }
            drawing = nil
        }
    }

    /// A switch is on where the engine says so, also where nobody said anything: that holds on,
    /// once the app has carried its own (until then the engine says off). One it cannot use is off.
    static func isOn(_ setting: Setting?) -> Bool {
        guard let setting, setting.problem == nil else { return false }
        return setting.value?.bool == true
    }

    /// What the copy is to say: what the engine says, but never on while what was turned here is
    /// not in what was read. An "off" holds; an "on" waits for the engine's word.
    private func holds(_ name: SettingName, _ settings: Settings) -> Bool {
        let engine = Self.isOn(settings[name])
        guard let mine = turned[name] else { return engine }
        return mine.on && engine
    }

    /// Whether a read has what was turned here: one of a store from at least when it was stored.
    private static func has(_ settings: Settings?, _ mine: Turned) -> Bool {
        guard let stored = mine.revision, let settings else { return false }
        // An engine that says no revision says the latest.
        return (settings.revision ?? stored) >= stored
    }

    private func copy(of name: SettingName) -> Bool? {
        name == .telemetryCrashes ? PacerPreferences.telemetryCrashes(from: stores.shared)
            : PacerPreferences.telemetryUsage(from: stores.shared)
    }

    // MARK: - Writing

    /// Sends the last turn of `name` until the engine has it, one after the other.
    private func send(_ name: SettingName) async {
        guard !sending.contains(name) else { return }
        sending.insert(name)
        defer { sending.remove(name) }
        while let next = turned[name], next.revision == nil {
            do {
                let stored = try await feed.client.set(name, to: .bool(next.on))
                // Else it was turned again meanwhile, and that is sent next.
                guard turned[name] == next else { continue }
                turned[name] = Turned(on: next.on, revision: stored.revision ?? 0)
                unsent(name, false)
            } catch {
                guard turned[name] == next else { continue }
                troubles[name] = next.on ? SetupTrouble(error).sentence : Self.heldHere
                // An "on" is the engine's to say; an "off" holds here and goes at the next read.
                if next.on { turned[name] = nil }
                return
            }
        }
    }

    static let heldHere = "Off in the app now. Pacer's engine is not answering, and is told when it does."

    /// Kept for the next launch: an "off" that the engine has not stored yet.
    private func unsent(_ name: SettingName, _ isUnsent: Bool) {
        guard mayWrite else { return }
        var words = Set(stores.mine.stringArray(forKey: PacerPreferenceKeys.telemetryOffUnsent) ?? [])
        guard words.contains(name.word) != isUnsent else { return }
        if isUnsent { words.insert(name.word) } else { words.remove(name.word) }
        stores.mine.set(words.sorted(), forKey: PacerPreferenceKeys.telemetryOffUnsent)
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
            let switches: [(SettingName, Bool?)] = [(.telemetryCrashes, had.crashes), (.telemetryUsage, had.usage)]
            for (name, was) in switches where settings[name]?.saidAt == nil {
                // Where nobody turned it, nothing is said for them.
                isDone = await set(name, to: was.map(JSON.bool)) && isDone
            }
            if isDone { mine.set(true, forKey: PacerPreferenceKeys.carriedTelemetry) }
        }
        // At each read, as the engine's data may be new: it sends nothing until it has heard this.
        guard mine.bool(forKey: PacerPreferenceKeys.carriedTelemetry),
              (try? await feed.client.reportsCarried()) == true, !hasToldCarried else { return }
        hasToldCarried = true
        // What it says of the switches changes with that, and no setting did.
        if let settings = try? await feed.client.settings() { heard(settings) }
    }

    /// Whether it is in the engine now. Nothing to set is done.
    private func set(_ name: SettingName, to value: JSON?) async -> Bool {
        guard let value else { return true }
        return (try? await feed.client.set(name, to: value)) != nil
    }
}
