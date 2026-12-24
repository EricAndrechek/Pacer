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
/// not answering, and across a quit. It is asked again every `pause` until the engine has stored
/// it, and while the engine does not answer at all, `pacerd telemetry … off` stores it; one of those
/// that has not ended in 30 s is stopped, and asked again as any other. Only a later word of the
/// engine's for that switch, as one typed at a terminal after the click, takes it back. One turned
/// on waits for the engine's word.
///
/// **What an app before this one had is carried to the engine:** the four keys of the menu bar
/// once, where the engine has nothing said of them yet, and each "no" of its two toggles whatever
/// the engine says, as nobody can tell which came first, and a no wins then. A "yes" is never
/// carried, and nor is a switch that somebody turned in this app. A toggle that says no again
/// after that app was started once more is carried again.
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

    /// Runs the program in the app with these words, as `PacerProgram.run` does: whether it ended
    /// well. It returns in a while whatever the program does, as reads wait for it (`running`).
    public typealias Program = @Sendable (_ words: [String]) async -> Bool

    /// `program` as `Program`: one that has not ended `within` is stopped, and that is a turn that
    /// did not reach the engine, which stays said and is asked again in a `pause` as any other. One
    /// stuck, as on a store that another process holds, would else keep every read waiting.
    public static func running(_ program: PacerProgram, within limit: Duration = .seconds(30)) -> Program {
        { words in (try? await program.run(words, within: limit))?.code == 0 }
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
    /// How long an "off" that the engine did not take waits before it is sent again.
    @ObservationIgnored private let pause: Duration
    /// Stores an "off" while the engine does not answer. Nil where there is no program.
    @ObservationIgnored private let program: Program?
    /// The switches' copy changed. `crashesTurnedOn`: crash reports were off and are on now.
    @ObservationIgnored private let switchesChanged: @MainActor (_ crashesTurnedOn: Bool) -> Void
    /// The menu bar's copy changed.
    @ObservationIgnored private let lookChanged: @MainActor () -> Void
    @ObservationIgnored private var following: Task<Void, Never>?
    @ObservationIgnored private var retrying: Task<Void, Never>?
    /// One read at a time, as the carry must see what the last one did.
    @ObservationIgnored private var isReading = false
    @ObservationIgnored private var isAskedAgain = false
    /// What the label is to draw once somebody can see it.
    @ObservationIgnored private var look: MenuBarLabelSettings.Values?
    @ObservationIgnored private var drawing: Task<Void, Never>?
    /// The switches turned here, until a read of the engine has them.
    private var turned: [SettingName: Turned] = [:]
    /// Why the last turn of one did not reach the engine, in a sentence.
    private var troubles: [SettingName: String] = [:]
    @ObservationIgnored private var sending: Set<SettingName> = []
    /// Those that somebody turned in this app, in this run or in one whose "off" the engine had not
    /// stored: theirs is a later word than any of an app before this one, so nothing is carried
    /// over it.
    @ObservationIgnored private var clicked: Set<SettingName> = []
    /// Whether this run looked at what an app before this one had of the switches, and carried it.
    @ObservationIgnored private var hasCarriedSwitches = false
    /// Whether this run told the engine that the switches were carried.
    @ObservationIgnored private var hasToldCarried = false

    private struct Turned: Equatable {
        var on: Bool
        /// When. An "off" that a build before this one kept has no time, and is as late as can be:
        /// no word of the engine's is known to be later, so it holds until it is stored.
        var at: Date
        /// Of the store, once the engine has it: a read from then on has it too.
        var revision: Int?
    }

    public init(feed: CoreFeed, label: MenuBarLabelSettings, stores: Stores, mayWrite: Bool,
                drawsLook: Bool = true, pause: Duration = .seconds(45), program: Program? = nil,
                switchesChanged: @escaping @MainActor (_ crashesTurnedOn: Bool) -> Void = { _ in },
                lookChanged: @escaping @MainActor () -> Void = {}) {
        self.feed = feed
        self.label = label
        self.stores = stores
        self.mayWrite = mayWrite
        self.drawsLook = drawsLook
        self.pause = pause
        self.program = program
        self.switchesChanged = switchesChanged
        self.lookChanged = lookChanged
        // Turned off before a quit, and not stored by the engine then.
        for (name, at) in Self.unsentOffs(in: stores.mine) {
            turned[name] = Turned(on: false, at: at)
            clicked.insert(name)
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
        retrying?.cancel()
        retrying = nil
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
        clicked.insert(name)
        let now = Date()
        turned[name] = Turned(on: on, at: now)
        // The last click is what holds: an "on" takes back an "off" that was not stored yet.
        unsent(name, on ? nil : now)
        if !on, mayWrite {
            let crashes = name != .telemetryCrashes && copy(of: .telemetryCrashes) == true
            let usage = name != .telemetryUsage && copy(of: .telemetryUsage) == true
            if TelemetryConsent.follow(crashes: crashes, usage: usage, store: stores.shared) {
                switchesChanged(false)
            }
        }
        Task { await send(name) }
    }

    // MARK: - Reading

    /// One read of the engine's settings, and what follows from it. One at a time: one asked for
    /// meanwhile follows the one that runs.
    func read() async {
        guard !isReading else {
            isAskedAgain = true
            return
        }
        isReading = true
        defer { isReading = false }
        repeat {
            isAskedAgain = false
            await readNow()
        } while isAskedAgain
    }

    private func readNow() async {
        let settings = try? await feed.client.settings()
        if let settings { heard(settings) }
        // What was turned off here and has not reached it, before anything else: also while the
        // engine does not answer, when the program stores it.
        for name in Self.switches where turned[name].map({ $0.revision == nil }) == true {
            await send(name)
        }
        guard let settings, mayWrite else { return }
        await carry(settings)
    }

    func heard(_ settings: Settings) {
        for name in Self.switches {
            guard let mine = turned[name] else { continue }
            if Self.has(settings, mine) {
                turned[name] = nil
            } else if mine.revision == nil, let said = settings[name]?.saidAt, said > mine.at {
                // Somebody said something of it after the click and before the engine stored that,
                // at a terminal or in their settings file: that holds.
                turned[name] = nil
                troubles[name] = nil
                unsent(name, nil)
            }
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
        // An engine with no such setting (an older one) never will have it: this look stays.
        let isCarrying = said == nil
            || (mayWrite && said?.saidAt == nil && !stores.mine.bool(forKey: PacerPreferenceKeys.carriedMenuBar))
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
                if turned[name] == next { landed(name, next, revision: stored.revision ?? 0) }
            } catch {
                guard turned[name] == next else { continue }
                if next.on {
                    // An "on" is the engine's to say.
                    troubles[name] = SetupTrouble(error).sentence
                    turned[name] = nil
                    return
                }
                let isAnswering = !Self.isNotAnswering(error)
                // Said while the program runs too, which can be for as long as it is given.
                if !isAnswering { troubles[name] = Self.heldHere }
                if !isAnswering, await byTheProgram(name) {
                    // Stored, so the engine has it when it answers again: any read from then on.
                    if turned[name] == next { landed(name, next, revision: 0) }
                    continue
                }
                guard turned[name] == next else { continue }
                // It holds here all the same, and is sent again.
                troubles[name] = isAnswering ? Self.notStored : Self.heldHere
                tryAgain()
                return
            }
        }
    }

    static let heldHere = "Off in the app now. Pacer's engine is not answering, and is told when it does."
    static let notStored = "Off in the app now. Pacer's engine could not store it yet, and is asked again in a minute."

    /// Not an answer at all, unlike a refusal: then the program stores it.
    private static func isNotAnswering(_ error: any Error) -> Bool {
        switch error as? PacerClientError {
        case .away, .noAnswer, .brokenOff: true
        default: false
        }
    }

    private func landed(_ name: SettingName, _ turn: Turned, revision: Int) {
        turned[name] = Turned(on: turn.on, at: turn.at, revision: revision)
        troubles[name] = nil
        unsent(name, nil)
    }

    /// `pacerd telemetry crashes off`, as at a terminal: it turns the copy beside the store off and
    /// stores it where the engine does not hold the store.
    private func byTheProgram(_ name: SettingName) async -> Bool {
        guard let program else { return false }
        let word = name == .telemetryCrashes ? "crashes" : "usage"
        return await program(["telemetry", word, "off"])
    }

    /// Reads again after `pause`, which sends what was not stored and carries what was not carried.
    private func tryAgain() {
        guard following != nil, retrying == nil else { return }
        retrying = Task { [weak self, pause] in
            try? await Task.sleep(for: pause)
            guard !Task.isCancelled, let self else { return }
            retrying = nil
            await read()
        }
    }

    /// Kept for the next launch: an "off" that the engine has not stored yet, with when it was
    /// turned. Nil takes it out.
    private func unsent(_ name: SettingName, _ at: Date?) {
        guard mayWrite else { return }
        var offs: [String: Date] = [:]
        for (other, when) in Self.unsentOffs(in: stores.mine) where other != name { offs[other.word] = when }
        if let at { offs[name.word] = at }
        if offs.isEmpty {
            stores.mine.removeObject(forKey: PacerPreferenceKeys.telemetryOffUnsent)
        } else {
            stores.mine.set(offs, forKey: PacerPreferenceKeys.telemetryOffUnsent)
        }
    }

    private static func unsentOffs(in store: UserDefaults) -> [(SettingName, Date)] {
        let key = PacerPreferenceKeys.telemetryOffUnsent
        // A build before this one kept only their names.
        let offs = store.dictionary(forKey: key)
            ?? Dictionary((store.stringArray(forKey: key) ?? []).map { ($0, true) }) { first, _ in first }
        return switches.compactMap { name in
            offs[name.word].map { (name, $0 as? Date ?? .distantFuture) }
        }
    }

    /// What an app before this one had, into the engine.
    private func carry(_ settings: Settings) async {
        let mine = stores.mine
        if !mine.bool(forKey: PacerPreferenceKeys.carriedMenuBar) {
            await carryMenuBar(settings)
        }
        if !hasCarriedSwitches {
            hasCarriedSwitches = await carrySwitches()
            if hasCarriedSwitches {
                mine.set(true, forKey: PacerPreferenceKeys.carriedTelemetry)
            } else {
                tryAgain()
            }
        }
        // At each read, as the engine's data may be new: it sends nothing until it has heard this.
        guard mine.bool(forKey: PacerPreferenceKeys.carriedTelemetry),
              (try? await feed.client.reportsCarried()) == true, !hasToldCarried else { return }
        hasToldCarried = true
        // What it says of the switches changes with that, and no setting did.
        if let settings = try? await feed.client.settings() { heard(settings) }
    }

    /// The look of an app before this one, into the engine, and then the label follows the engine.
    /// An engine that refuses it (a chip names an account it does not know) is given it again without
    /// the chips of one account each; one that fails otherwise is asked again in a `pause`. One with
    /// no `menubar` setting at all is never asked: the label keeps this look (`heard`).
    private func carryMenuBar(_ settings: Settings) async {
        guard let said = settings[.menuBar] else { return }
        let mine = stores.mine
        var isCarried = true
        if said.saidAt == nil {
            let had = MenuBarLabelSettings.Values.read(stores.shared)
            guard let value = MenuBarSetting.carried(had) else {
                mine.set(true, forKey: PacerPreferenceKeys.carriedMenuBar)
                return
            }
            do {
                _ = try await feed.client.set(.menuBar, to: value)
            } catch PacerClientError.notFound {
                return
            } catch let error as PacerClientError where error.isRefusal {
                if let without = MenuBarSetting.carried(had, withAccounts: false), without != value {
                    isCarried = (try? await feed.client.set(.menuBar, to: without)) != nil
                } else {
                    isCarried = false
                }
            } catch {
                isCarried = false
            }
        }
        guard isCarried else { return tryAgain() }
        mine.set(true, forKey: PacerPreferenceKeys.carriedMenuBar)
        // What the engine has now is what is drawn.
        if let now = try? await feed.client.settings() { heard(now) }
    }

    /// Each "no" of the toggles of an app before this one, once for each time it was said there:
    /// whatever the engine says of that switch, as nobody can tell which came first, and a no wins
    /// then. A "yes" is never carried: where nobody here turned it, it is the engine's to say.
    /// Whether all were carried.
    private func carrySwitches() async -> Bool {
        let had = PacerPreferences.telemetryBefore(from: stores.shared)
        var isDone = true
        for (name, was) in [(SettingName.telemetryCrashes, had.crashes), (.telemetryUsage, had.usage)] {
            guard carriedFrom(name) != was else { continue }
            // Asked again for each, as somebody may turn one while the other is carried.
            if was == false, !clicked.contains(name) {
                sending.insert(name)
                let isCarried = (try? await feed.client.set(name, to: .bool(false))) != nil
                sending.remove(name)
                // Turned while it was on its way: the click goes after it, and holds.
                if turned[name].map({ $0.revision == nil }) == true { await send(name) }
                guard isCarried || clicked.contains(name) else {
                    isDone = false
                    continue
                }
            }
            var from = stores.mine.dictionary(forKey: PacerPreferenceKeys.telemetryCarriedFrom) ?? [:]
            if let was { from[name.word] = was } else { from.removeValue(forKey: name.word) }
            stores.mine.set(from, forKey: PacerPreferenceKeys.telemetryCarriedFrom)
        }
        return isDone
    }

    /// The older app's toggle as it was when it was last carried. Nil where it had none, or where
    /// nothing was carried since this was kept.
    private func carriedFrom(_ name: SettingName) -> Bool? {
        stores.mine.dictionary(forKey: PacerPreferenceKeys.telemetryCarriedFrom)?[name.word] as? Bool
    }
}
