import Foundation
import SwiftData

/// One `UsageIntelligenceEngine` per scope, created on demand.
///
/// The engine fits a single series, so "what will this account spend by
/// tonight" and "what will every account spend by tonight" are two different
/// fits — not one fit filtered. This owns them.
///
/// **Every account's forecast is kept current**, plus `.allAccounts`, whatever
/// the window is showing: `AppBackgroundService` hands the account list to
/// `keepFitted(accounts:)` before each refit. Until 2026-09-25 only scopes a
/// view or the API had asked for in the last fifteen minutes were refitted, so
/// an account nobody was looking at had a forecast frozen at the last time
/// someone did. That was a cost decision (see below). The per-scope refit got
/// much cheaper when the scoreboard stopped being re-read every refit (#155),
/// and a forecast should not depend on what happens to be on screen.
///
/// **What a refit actually costs.** This used to say "~1.1 s per scope per
/// five-minute cycle; two scopes is well under 1% duty". Measured on a
/// two-account store it was 97 refits in a day at a median of 15.9 s, worst
/// 41 s — half an hour of work, and 83% of the pace card's multi-second loads
/// landed inside one. The estimate was out by more than ten times, in the
/// direction that matters.
///
/// The lever that works is fitting fewer scopes: `live` rather than `all`.
/// Serialising the refits was tried and rejected — one engine fits in ~13.2 s
/// and three concurrent in ~15.9 s, so they overlap almost perfectly and going
/// serial would stretch the window the rest of the app waits on from ~16 s to
/// ~40 s for identical work. `AppBackgroundService` carries that measurement
/// next to the code that keeps the task group.
@MainActor
public final class EngineHost {
    private let container: ModelContainer
    private var engines: [EngineScope: UsageIntelligenceEngine] = [:]
    /// The warm-up fit `engine(for:)` starts for each engine it creates, kept
    /// so a caller that must not race one can wait for it (`settleForRender`).
    /// Finished tasks stay: one per scope, and scopes are few.
    private var warmUps: [EngineScope: Task<Void, Never>] = [:]
    /// Test seam: awaited at the start of each warm-up `engine(for:)` starts
    /// from now on, so a test can hold one back and put a refit ahead of it
    /// (`EngineWarmUpOrderTests`). Nil in the app.
    var warmUpGate: (@Sendable () async -> Void)?
    /// When each scope was last asked for. Keeps a scope outside
    /// `keptAccounts` live for a while after its last ask — see `live`.
    private var lastAsked: [EngineScope: Date] = [:]
    /// Every account Pacer knows about, refitted every cycle. See
    /// `keepFitted(accounts:)`.
    private var keptAccounts: Set<String> = []

    /// How long a scope outside `keptAccounts` keeps being refitted after the
    /// last view asked for it. Every known account is refitted anyway, so this
    /// only matters for an account the store doesn't list yet.
    ///
    /// Generous on purpose: flicking between accounts must not pay a cold fit
    /// each time, and a fit that is one cycle stale is still a fit. What this
    /// stops is the *permanent* cost — before it, asking for a scope once kept
    /// it refitting for the life of the process.
    public static let idleScopeGrace: TimeInterval = 15 * 60

    /// The login Claude Code is using, as last heard: from each refit's account
    /// list (`keepFitted(accounts:active:)`) and, between refits, from
    /// `PacerAccountChange.didActivate`, which the poller posts the moment it
    /// activates a different account. Refits have a 300 s floor and take
    /// seconds to minutes, so a switch must not wait for one to be heard.
    public private(set) var activeAccountId: String?

    /// The engine that answers RATE-LIMIT questions when no account is picked:
    /// the active login's own (#303).
    ///
    /// A rate-limit window belongs to one account, so "all accounts" has no
    /// rate-limit fit of its own: the all-accounts engine only ever read the
    /// active login's limits, and it now leaves them to that login's engine
    /// (`UsageIntelligenceEngine.fitsRateLimits`). Routing by identity is what
    /// makes the menu bar, the alerts, the API and the widget agree with the
    /// dashboard's column for the same account: they ask the same engine.
    /// With no account known yet, the all-accounts engine fits them itself.
    ///
    /// Until a refit or an activation has said which login is active, the
    /// store's own flag answers, the same one the all-accounts engine reads
    /// to decide it should not fit rate limits, so the two can't disagree.
    /// It is read once, at launch, off the main thread
    /// (`seedActiveAccountFromStore`), not here: this getter runs on main
    /// for every card and alert that asks, and it used to fetch the flag on
    /// the main context, which at launch waits behind the scan's saves (the
    /// PACER-19 class, #413). Until that read lands, which is milliseconds,
    /// asks go to the all-accounts engine, as they do on a store with no
    /// account; the seed then re-routes them.
    public var rateLimitEngine: UsageIntelligenceEngine {
        activeAccountId.map { engine(for: .account($0)) } ?? global
    }

    /// The launch read of the store's active flag, kept so a test can wait
    /// for it.
    private(set) var activeSeed: Task<Void, Never>?

    nonisolated(unsafe) private var activationObserver: NSObjectProtocol?
    private let pressure: MemoryPressure
    nonisolated(unsafe) private var pressureListener: UUID?

    public init(container: ModelContainer, pressure: MemoryPressure = .shared) {
        self.container = container
        self.pressure = pressure
        _ = engine(for: .allAccounts)
        observeActivations()
        listenForPressure()
        seedActiveAccountFromStore()
    }

    /// Read which account the store marks active, off the main thread, and
    /// route rate-limit asks to it unless a refit or an activation has
    /// already said (theirs is newer than this read can be).
    @discardableResult
    func seedActiveAccountFromStore() -> Task<Void, Never> {
        let container = container
        let task = Task.detached(priority: .userInitiated) { [weak self] in
            guard let id = Account.activeId(in: ModelContext(container)) else { return }
            await self?.adoptStoredActiveAccount(id)
        }
        activeSeed = task
        return task
    }

    private func adoptStoredActiveAccount(_ id: String) {
        guard activeAccountId == nil else { return }
        activeAccountId = id
        // Anything that asked before this landed got the all-accounts
        // engine's answer: ask again.
        NotificationCenter.default.post(name: .pacerEngineDidRecompute, object: nil)
    }

    private func listenForPressure() {
        pressureListener = pressure.listen { [weak self] level in
            guard level == .critical else { return }
            Task { @MainActor [weak self] in self?.shedCaches() }
        }
    }

    deinit {
        if let activationObserver { NotificationCenter.default.removeObserver(activationObserver) }
        if let pressureListener { pressure.unlisten(pressureListener) }
    }

    /// At `.critical` only: every engine lets go of its scoreboard, and the next
    /// refit reads it back. Off the main actor, because a hop onto a busy engine
    /// blocks the calling thread until the engine is free.
    private func shedCaches() {
        let engines = all.map(\.engine)
        Task.detached(priority: .utility) {
            for engine in engines { await engine.shedRebuildableCaches() }
            MemoryHygiene.relieve()
            Log.write("Engine", "memory pressure (critical): \(engines.count) engine(s) shed their scoreboards")
        }
    }

    /// Observed with no queue, and hopped to the main actor, never with
    /// `queue: .main` (#456): the poller posts `didActivate` on its own queue,
    /// and `post` waits until a main-queue observer has run, so a switch, the
    /// moment main is busiest, held the poller and every lane behind it.
    private func observeActivations() {
        activationObserver = NotificationCenter.default.addObserver(
            forName: PacerAccountChange.didActivate, object: nil, queue: nil
        ) { [weak self] note in
            guard let id = PacerAccountChange(note)?.activeAccountId else { return }
            Task { @MainActor in self?.activeAccountDidChange(to: id) }
        }
    }

    /// Re-route rate-limit asks to the new login and have every card ask again.
    /// Its engine is normally already fitted: every known account is refitted
    /// each cycle.
    func activeAccountDidChange(to id: String) {
        guard id != activeAccountId else { return }
        activeAccountId = id
        _ = engine(for: .account(id))
        NotificationCenter.default.post(name: .pacerEngineDidRecompute, object: nil)
    }

    /// Build a host around engines that already exist and are already fitted.
    ///
    /// For headless rendering. The normal init warms `.allAccounts` on a
    /// detached task, which is right in the app and a race against a capture
    /// that happens at a fixed settle: the screenshot scenes fit their engine
    /// synchronously against a synthetic fixture and then have nothing to wait
    /// for. Without this they got no host at all — the environment carried only
    /// the older single-engine key, so every view that moved to a per-scope
    /// engine silently rendered no forecast at all, and the README's headline
    /// screenshot lost its projections, its at-reset chips and its
    /// pace-vs-normal chip.
    ///
    /// `activeAccountId` is the caller's word for it. The store's flag is not
    /// read in the background as the app's host does: a render must not race
    /// that read, so a caller whose fixture has an active account passes it.
    public init(container: ModelContainer, preseeded: [EngineScope: UsageIntelligenceEngine],
                activeAccountId: String? = nil, pressure: MemoryPressure = .shared) {
        self.container = container
        self.pressure = pressure
        self.engines = preseeded
        self.activeAccountId = activeAccountId
        if engines[.allAccounts] == nil { _ = engine(for: .allAccounts) }
        listenForPressure()
    }

    /// The all-accounts engine — what anything that must not follow the
    /// window's scope reads: alerts, the menu bar's gauges, the HTTP API.
    public var global: UsageIntelligenceEngine { engine(for: .allAccounts) }

    /// The engine for a scope, creating and warming it on first ask.
    ///
    /// A newly created engine has no fit yet, so it answers `.insufficient`
    /// until its first recompute lands. That is why the first one is kicked off
    /// here rather than waiting for the next scan tick — a scope switch should
    /// fill in within a second, not within five minutes.
    ///
    /// The engine is built in its scope (`init(modelContainer:scope:)`), not
    /// told it by the warm-up (#404). A refit cycle that finds the engine
    /// already made skips it in `keepFitted` and fits it alongside the
    /// warm-up, in either order; when the scope arrived with the warm-up's
    /// first message, a refit that got there first fitted the engine as all
    /// accounts, and a hit claim waited a cycle longer for its second refit.
    @discardableResult
    public func engine(for scope: EngineScope) -> UsageIntelligenceEngine {
        lastAsked[scope] = Date()
        if let existing = engines[scope] { return existing }
        let engine = UsageIntelligenceEngine(modelContainer: container, scope: scope)
        engines[scope] = engine
        let gate = warmUpGate
        // `Task.detached`, emphatically. This type is `@MainActor`, and a plain
        // `Task` inherits that — so `await engine.recompute()` resumes the fit
        // *inline on the main thread* under the uncontended-actor optimisation.
        // Measured: a 10.2 second main-thread stall the first time a scope was
        // asked for. `AppBackgroundService` carries the same warning on its own
        // recompute; I walked straight into it anyway.
        warmUps[scope] = Task.detached(priority: .userInitiated) {
            await gate?()
            await engine.recompute()
            await MainActor.run {
                NotificationCenter.default.post(name: .pacerEngineDidRecompute, object: nil)
            }
        }
        return engine
    }

    /// Wait for every warm-up fit `engine(for:)` has started, including one a
    /// view starts while this waits.
    func warmUpsFinished() async {
        var waited = Set<EngineScope>()
        while let (scope, task) = warmUps.first(where: { !waited.contains($0.key) }) {
            waited.insert(scope)
            await task.value
        }
    }

    /// Bring every engine a headless render reads to the state the running
    /// app reaches on the same data, and return with nothing left in flight.
    /// For `ScreenshotMode` (#396); the app's own refits never call this.
    ///
    /// What it fixes: the README run fitted each account's engine with one
    /// direct `recompute` straight after `engine(for:)` had created it, and
    /// that call raced the warm-up `engine(for:)` starts on a detached task.
    /// When the warm-up's `adopt(scope:)` landed first, both fits were the
    /// account's, the weekly hit claim held on two refits and was confirmed:
    /// "limit in 3 days". When the direct call overtook the adopt, it fitted
    /// the engine as all-accounts, which fits no rate limits while an account
    /// is active (`fitsRateLimits`), so only the warm-up's fit counted, the
    /// claim streak stood at one, and the chip hedged: "may hit limit in 3
    /// days". Six README images flipped between those from run to run.
    /// (`engine(for:)` now builds an engine in its scope, so that race is gone
    /// everywhere, #404; the steps below still pin how many fits each engine
    /// has had when the capture is drawn.)
    ///
    /// So, in order: every account gets an engine, scoped before anything fits
    /// it (`keepFitted`); every warm-up already started finishes; every engine
    /// re-adopts its own scope, so a preseeded one fitted outside it is put
    /// back; then `UsageIntelligenceEngine.claimConfirmRefits` refits of
    /// every engine, one at a time in scope order. A claim the data supports is
    /// then confirmed, as it is in the app two refits after the data arrived,
    /// whichever way anything before this interleaved.
    public func settleForRender(accounts ids: [String], active: String?, now: Date = Date()) async {
        keepFitted(accounts: ids, active: active)
        await warmUpsFinished()
        let engines = live.sorted { $0.scope.key < $1.scope.key }
        // Detached, as everywhere else an engine is fitted: an `await` from
        // the main actor runs the fit inline on the main thread.
        await Task.detached(priority: .userInitiated) {
            for (scope, engine) in engines { await engine.adopt(scope: scope) }
            for _ in 0..<UsageIntelligenceEngine.claimConfirmRefits {
                for (_, engine) in engines { await engine.recompute(now: now) }
            }
        }.value
        await warmUpsFinished()
    }

    /// Keep every one of these accounts' forecasts current, asked for or not.
    ///
    /// Called before each refit with the store's account list. An account
    /// without an engine gets one here, *without* the warm-up fit
    /// `engine(for:)` starts: the refit this call precedes fits it anyway, and
    /// a second fit racing the first would do the work twice.
    ///
    /// Each new engine is built in its scope (`init(modelContainer:scope:)`):
    /// a recompute reaching an engine before its scope was set would fit every
    /// account's data under one account's name. Built that way there is no
    /// hop to wait for, so this no longer sends `adopt(scope:)` to each new
    /// engine from the main actor (AGENTS.md: never await a `@ModelActor`
    /// from it).
    public func keepFitted(accounts ids: [String], active: String? = nil) {
        keptAccounts = Set(ids)
        if let active { activeAccountId = active }
        for id in ids where engines[.account(id)] == nil {
            let scope = EngineScope.account(id)
            engines[scope] = UsageIntelligenceEngine(modelContainer: container, scope: scope)
        }
    }

    /// The engine for a view's scope. `nil` account means every account.
    public func engine(forAccount accountId: String?) -> UsageIntelligenceEngine {
        engine(for: accountId.map(EngineScope.account) ?? .allAccounts)
    }

    public var scopes: [EngineScope] { Array(engines.keys) }

    /// Test seam: backdate a scope's last-asked stamp so the grace period can
    /// be exercised without waiting fifteen minutes.
    public func markAskedForTesting(_ scope: EngineScope, at date: Date) {
        lastAsked[scope] = date
    }

    /// Every scope's engine, whether or not anything is still reading it.
    public var all: [(scope: EngineScope, engine: UsageIntelligenceEngine)] {
        engines.map { ($0.key, $0.value) }
    }

    /// The scopes worth refitting: `.allAccounts`, every account passed to
    /// `keepFitted(accounts:)`, and any other scope something has asked for
    /// recently.
    ///
    /// **This is the expensive list, and it used to be `all`.** Measured on a
    /// two-account store: 97 refits in a day, median 15.9 s, worst 41 s, half
    /// an hour of work in total — against a doc comment on this type claiming
    /// "~1.1 s per scope" and "well under 1% duty". Three engines were being
    /// fitted every cycle because asking for a scope once kept it alive for the
    /// life of the process, so scoping the dashboard to an account in the
    /// morning bought a permanent third of that cost.
    ///
    /// `.allAccounts` is never dropped: alerts, the menu bar, the widgets and
    /// the HTTP API all read it regardless of what the window is showing.
    public var live: [(scope: EngineScope, engine: UsageIntelligenceEngine)] {
        let cutoff = Date().addingTimeInterval(-Self.idleScopeGrace)
        return engines.compactMap { scope, engine in
            guard scope != .allAccounts else { return (scope, engine) }
            if let id = scope.accountId, keptAccounts.contains(id) { return (scope, engine) }
            guard let asked = lastAsked[scope], asked >= cutoff else { return nil }
            return (scope, engine)
        }
    }
}
