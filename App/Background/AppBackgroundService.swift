import AppKit
import Foundation
import SwiftData
import PacerCore
import PacerUI

/// In-process background data collector. Runs `ScanCoordinator`
/// (FSEvents-driven JSONL scan + OAuth polling + SwiftData
/// persistence) inside the app process.
///
/// Why this lives in `App/` and not `PacerCore/`: it's the
/// orchestration glue that wires `ScanCoordinator` into the AppKit
/// lifecycle. `PacerCore` stays host-agnostic so tests can drive it
/// without AppKit.
///
/// Idempotent — `start()` after a successful start is a no-op.
/// Termination goes through `stop()` from `applicationShouldTerminate`
/// so the watcher and OAuth poller wind down cleanly before the
/// process exits.
@MainActor
final class AppBackgroundService {

    private let container: ModelContainer
    private var coordinator: ScanCoordinator?
    private var coordinatorTask: Task<Void, Error>?
    /// Whether the last `stop()` saw the scan pass in flight finish within
    /// `ScanCoordinator.stopDrainBound`, so nothing of the scan's saves after
    /// it; the quit's last log line says which (#475).
    private(set) var scanStopDrained = true
    /// NotificationCenter observer for `.pacerRequestImmediateScan`.
    /// UI surfaces (e.g. the bulk-merge sheet) post this when they
    /// commit changes the user expects to see reflected immediately;
    /// we relay to `ScanCoordinator.runOnce()` so the user doesn't
    /// have to wait up to a backstop interval for the next cycle.
    private var immediateScanObserver: NSObjectProtocol?
    /// Observer for `.pacerScanCycleDidComplete`. When a cycle reports
    /// fresh rate-limit rows, we run `GlobalRateLimitReset.detect` over
    /// the recent OAuth history and dispatch an early-reset banner if it
    /// fires. Lives here — in the process-lived background service —
    /// rather than in a view (which only exists while the dashboard
    /// window is open) so this notification works headless, like
    /// `AlertMonitor`:
    /// the whole point is to tell the user limits reset early while they
    /// weren't looking.
    private var globalResetObserver: NSObjectProtocol?
    /// Every threshold alert: rate-limit windows, daily cost, project budgets,
    /// custom rules, the daily summary. Here rather than in the window so they
    /// run in a menu-bar-only session too (#143).
    private lazy var alertMonitor = AlertMonitor(container: container)
    /// The on-device usage-intelligence engine. Owns its own `ModelContext`,
    /// rebuilds the per-user feature representation and refits its models on
    /// each scan tick, and answers the typed `EngineQuestion` → `Estimate`
    /// contract views call. Created in `init` (not `start`) so it's non-nil by
    /// the time the SwiftUI scene captures it for the environment, and warmed
    /// headless so a view that opens later gets an already-fitted engine. It
    /// shares the one container the rest of the process uses.
    let engine: UsageIntelligenceEngine
    /// Observer for `.pacerScanCycleDidComplete` that drives `engine.recompute`.
    private var engineRecomputeObserver: NSObjectProtocol?
    /// A model-palette read is running off the main thread, and another is
    /// wanted after it (`refreshModelPalette`).
    private var paletteReadRunning = false
    private var paletteReadPending = false
    /// Coalesce engine recomputes — the JSONL scan path posts `samplesChanged`
    /// many times a minute, and refitting is cheap but not free, so we refit at
    /// most this often. The next scan after the interval picks up everything
    /// missed in between (the engine reads the whole store, not a delta).
    /// Floor between refits when RATE-LIMIT data changed — the input the
    /// forecast is actually about.
    ///
    /// Set against what the refit COSTS, not against how often the data moves:
    /// ~4.5 s of heavy statistical work, so a 60 s floor is still a 7% duty
    /// cycle forever. Adaptive OAuth polling lands new rate-limit rows far more
    /// often than the five minutes originally assumed, so the floor has to do
    /// the limiting. The forecast is hourly-granularity — a fit up to five
    /// minutes old says the same thing as a fresh one.
    private static let engineRecomputeMinInterval: TimeInterval = 300

    /// Floor between refits driven only by new TOKEN samples.
    ///
    /// A refit costs ~4.5 s of heavy statistical work — diurnal fit, regime
    /// profiles, conformal calibrators, self-eval — and token samples arrive
    /// continuously while Claude Code is in use. At the old 20 s floor that is
    /// a **23% duty cycle, forever**, to recompute answers that change on the
    /// scale of hours. The forecast is hourly-granularity; refitting it three
    /// times a minute produced the same numbers at the cost of a core.
    private static let engineRecomputeIdleInterval: TimeInterval = 600
    private var engineRefitCount = 0
    private var engineRefitTotalMs = 0
    private var lastEngineRecomputeAt: Date?
    /// What the last refit paged in; a heavy one lengthens the next floor while
    /// the Mac is short of memory (`EngineRefitPolicy.floor(…lastPageinBytes:)`).
    private var lastRefitPageinBytes: UInt64 = 0
    /// A refit is running. A Mac in dark wake polls, passes the floor and starts
    /// another while the last is still parked on the engines, and one production
    /// Mac woke to six stacked refits finishing together (#389).
    private var engineRefitRunning = false
    /// A forced refit arrived while one was running: run it right after.
    private var engineRefitQueued = false
    /// The once-per-launch full-history record pass; see `startRecordBackfill`.
    private var recordBackfillTask: Task<Void, Never>?
    /// The ported arena forecasters (`ArenaRuntime`): scored over every
    /// account's history in the background and competing for each window's
    /// forecast through the engine's own record. Made on the first refit,
    /// scoring once launch's own work has ended (`arenaGate`), stopped at
    /// quit. See `startArena`.
    private var arena: ArenaRuntime?
    private var arenaStarted = false
    /// What the grader waits for on a launch. Made in `start`, which runs once
    /// the store is ready (`StoreLoader`).
    private var arenaGate: ArenaStartGate?
    /// Bridges `pacerScanCycleDidComplete` notifications to per-kind
    /// `WidgetCenter.reloadTimelines` calls so the WidgetKit extension
    /// — which can't observe SwiftData — refreshes when new data
    /// lands. Without this, Notification Center widgets only refresh
    /// on their own internal timeline policy, gated by WidgetKit's
    /// budget, which can leave them tens of minutes stale.
    private let widgetRefreshCoordinator = WidgetRefreshCoordinator()
    /// Background task that periodically refreshes the price list (and,
    /// only when it falls short, the catalogs directly: `PriceSources`).
    /// Independent of the scan loop because its cadence (24h, hourly while a
    /// new Claude model has no price) is far longer than scan cycles (5–60s)
    /// and entangling them would make the scan path responsible for
    /// network/CDN fallibility.
    private var pricingRefreshTask: Task<Void, Never>?
    /// Gentle backstop that trims unused SwiftData persistent history so
    /// the `ATRANSACTION`/`ACHANGE` log can't grow unbounded over years.
    /// Deliberately infrequent (weekly) with a generous 30-day retention
    /// — the data is small, so this is housekeeping, not management.
    private var historyPruneTask: Task<Void, Never>?
    /// The once-a-day spend → meter fit (#317). See `startSpendMeterFitTask`.
    private var spendMeterFitTask: Task<Void, Never>?
    /// Claude Code's own session totals against Pacer's, daily (#353).
    private lazy var dataCanary = DataCanaryScheduler(container: container)
    /// Opt-in local HTTP server (JSON snapshot + Prometheus + SSE) for
    /// third-party integrations. Created here, owned for the process lifetime;
    /// `applyAPIServerConfig()` starts/stops it per the user's preference.
    private let httpServer = PacerHTTPServer()
    /// Observer for `.pacerAPIServerSettingsChanged` — re-applies the server
    /// config when the Settings UI toggles it or edits port/host/token.
    private var apiSettingsObserver: NSObjectProtocol?
    private var apiScopeObserver: NSObjectProtocol?

    /// One engine per scope. `engine` stays as the all-accounts instance for
    /// everything that must not follow the window (alerts, the menu bar's
    /// gauges, the HTTP API); scope-aware views resolve their own through the
    /// host.
    let engines: EngineHost

    init(container: ModelContainer) {
        self.container = container
        self.engines = EngineHost(container: container)
        self.engine = engines.global
    }

    func start() {
        guard coordinator == nil else { return }
        let gate = ArenaStartGate(start: { [weak self] in
            Task { @MainActor [weak self] in self?.startArena() }
        })
        arenaGate = gate
        gate.armSafetyNet()
        gate.mark(.store)
        RateLimitWriteSignal.shared.seedInBackground(from: container)
        // The live meter every surface reads (#318), rebuilt on each reading
        // and each scan cycle that wrote turns.
        LiveMeterBoard.shared.start(container: container)
        // The window's title and account menu (#413), read before the window
        // asks for them so neither draws empty for a frame.
        AccountList.shared.start(container: container)
        // The welcome banner's "anything yet?" (#428), answered off the main
        // thread until the first data lands, then never again.
        FirstDataProbe.shared.start(container: container)

        let costMode = PacerPreferences.costMode()
        Log.write("AppBackground", "starting; cost mode: \(costMode)")
        // An hourly `[Memory]` line (#337): the 1.3 GB footprint that
        // stalled the main thread under pressure left no trace in this log.
        MemoryHygiene.report("launch · allocator \(MemoryHygiene.allocatorMode)")
        MemoryHygiene.startHourlyReports()

        // No Keychain prompt on first poll: `KeychainOAuth` shells to
        // `/usr/bin/security` (an Apple-signed binary already trusted
        // by `apple-tool:` partition membership), so reads complete
        // silently from the very first launch. See the type doc in
        // `KeychainOAuth.swift` for the partition-list rationale.
        // Persist the resolved token in Pacer's own keychain item so we read
        // Claude's stores only ~once per token lifetime and keep working if
        // the user logs out of Claude Code / removes Desktop. Tests and
        // Settings probes use the default in-memory store (no real keychain).
        let oauthClient = OAuthClient(
            heldStore: KeychainCredentialStore(),
            desktopKeyStore: KeychainDesktopKeyStore()
        )
        let scanCoordinator = ScanCoordinator(
            container: container,
            configuration: ScanCoordinator.Configuration(
                costMode: costMode,
                // DuckDB-backed bulk parse, used on FULL scans only — a first
                // launch, or a `currentScanVersion` bump re-deriving history.
                // Injected rather than imported by PacerCore so the widget
                // extension never links the engine. Incremental cycles are
                // untouched. See `BulkTranscriptImporter`.
                bulkImporter: ArchiveImporter(metadataStaging: Self.archiveStagingURL()),
                // Any turn the raw archive holds and the store lacks comes
                // back on launch (#526): read-only, and only for days the
                // check finds short. See `ArchiveRestore`.
                archiveRestore: ArchiveRestoreReader(url: Self.archiveURL()),
                onFirstCycleEnded: { gate.mark(.firstScan) },
                // What each stored turn's line said that the store doesn't
                // keep, handed to `ArchiveSync` for the raw archive (#543).
                observationLedger: .shared,
                // And what the transcripts say about how sessions ran: turn
                // starts, tool calls, subagents (#275). Local only. Read only
                // when there is an archive to take it.
                metadataQueue: Self.archiveStagingURL() == nil ? nil : .shared,
                // How long transcript changes wait to be ingested, for the
                // local API's `pacer_ingest_lag_seconds` (#608).
                ingestBacklog: .shared),
            oauthClient: oauthClient,
            oauthPoolStore: KeychainTokenPoolStore()
        )
        coordinator = scanCoordinator

        // ScanCoordinator.runForever blocks; run it in a child task
        // so the AppKit run loop stays responsive. Errors are logged
        // and the coordinator is cleared so a future start() can
        // retry. At `loopPriority`, not the main thread's inherited one:
        // an upgrade's first cycle is minutes of CPU (#326).
        coordinatorTask = Task(priority: ScanCoordinator.loopPriority) { [weak self] in
            do {
                try await scanCoordinator.runForever()
                Log.write("AppBackground", "scan loop exited")
            } catch {
                Log.write("AppBackground", "scan loop failed: \(error)")
                gate.mark(.firstScan)
                await MainActor.run { self?.coordinator = nil }
                throw error
            }
        }

        installImmediateScanObserver()
        installGlobalResetObserver()
        alertMonitor.start()
        installArchiveObserver()
        startEngine()
        widgetRefreshCoordinator.start()
        startPricingRefreshTask()
        startHistoryPruneTask()
        startSpendMeterFitTask()
        dataCanary.start()
        installAPISettingsObserver()
        installAPIScopeObserver()
        refreshClaudeSkillIfInstalled()
        applyAPIServerConfig()
    }

    func stop() async {
        guard coordinator != nil else { return }
        Log.write("AppBackground", "stopping")
        arenaGate?.cancel()
        // The arena scorer's workers stop at their next check, raised out of
        // background QoS so a busy Mac runs them; the outcomes back so far are
        // saved, and the next launch resumes after them. Never more than
        // `ArenaRuntime.stopBound`: the scan's own flush below matters more
        // than a worker the Mac is not running (#446).
        await arena?.stop()
        // Before the scan's stop: the last cycle's completion must not start
        // an archive sync, which saves to the store too (#475). The next
        // launch's sync picks up whatever this one did not archive.
        if let observer = archiveObserver {
            NotificationCenter.default.removeObserver(observer)
            archiveObserver = nil
        }
        if let coord = coordinator {
            // Raise the scan loop to the quit's priority while its pass is
            // waited for: it runs at `loopPriority` (utility), which a starved
            // Mac barely schedules, and its incremental cycles at default
            // (#608). Awaiting a task's result escalates that task, the cycle
            // in flight with it (the loop's trigger reader too, which the loop
            // awaits). The waiting task ends when the loop does, right after.
            if let loop = coordinatorTask {
                Task(priority: .userInitiated) { _ = await loop.result }
            }
            // Waits for the scan pass in flight to finish, bounded; nothing
            // starts after it (`ScanCoordinator.stop`).
            scanStopDrained = await coord.stop()
        }
        // And for a sync already running or queued on the archive actor: it
        // is synchronous there, so this hop runs after it, and any queued
        // after this sees the flag. Bounded: a sync's 30-day reconcile is
        // seconds of work, minutes on a starved Mac. Past the bound the quit
        // goes on, and the sync may still be writing when the process ends. That costs
        // nothing lasting: DuckDB replays its WAL on the next open and drops
        // what had not committed, and the next sync starts from the archive's
        // own watermark, so it appends whatever this one did not.
        let closedInTime = await BoundedWait.atMost(Self.archiveCloseBound) { [self] in
            await self.closeArchive()
        }
        if !closedInTime {
            Log.write("AppBackground", "archive sync still running after \(Self.archiveCloseBound); not waiting for it")
        }
        coordinatorTask?.cancel()
        coordinatorTask = nil
        coordinator = nil
        if let observer = immediateScanObserver {
            NotificationCenter.default.removeObserver(observer)
            immediateScanObserver = nil
        }
        if let observer = globalResetObserver {
            NotificationCenter.default.removeObserver(observer)
            globalResetObserver = nil
        }
        alertMonitor.stop()
        if let observer = engineRecomputeObserver {
            NotificationCenter.default.removeObserver(observer)
            engineRecomputeObserver = nil
        }
        lastEngineRecomputeAt = nil
        widgetRefreshCoordinator.stop()
        pricingRefreshTask?.cancel()
        pricingRefreshTask = nil
        historyPruneTask?.cancel()
        historyPruneTask = nil
        spendMeterFitTask?.cancel()
        spendMeterFitTask = nil
        dataCanary.stop()
        httpServer.stop()
        if let observer = apiSettingsObserver {
            NotificationCenter.default.removeObserver(observer)
            apiSettingsObserver = nil
        }
        if let observer = apiScopeObserver {
            NotificationCenter.default.removeObserver(observer)
            apiScopeObserver = nil
        }
    }

    // MARK: - Local API server

    /// Start or stop the HTTP server to match the current preference. Called on
    /// launch and whenever `.pacerAPIServerSettingsChanged` fires. The server
    /// itself is idempotent — `start` tears down any prior listener first.
    private func applyAPIServerConfig() {
        let cfg = PacerPreferences.apiServerConfig()
        guard cfg.enabled, let port = UInt16(exactly: cfg.port) else {
            httpServer.stop()
            return
        }
        httpServer.start(config: .init(host: cfg.bindHost, port: port, token: cfg.token))
    }

    private func installAPISettingsObserver() {
        apiSettingsObserver = NotificationCenter.default.addObserver(
            forName: .pacerAPIServerSettingsChanged, object: nil, queue: .main
        ) { [weak self] _ in
            Task { @MainActor [weak self] in self?.applyAPIServerConfig() }
        }
    }

    /// Keep the installed Claude Code skill in step with the app.
    ///
    /// This is the whole of "it updates when Pacer updates": a Sparkle update
    /// replaces the copy inside the bundle, and the next launch copies it out
    /// again. Deliberately does nothing unless the skill is already installed
    /// and untouched — installing is a click the user makes once, and a file
    /// they have edited is theirs (see `ClaudeSkillInstaller`).
    private func refreshClaudeSkillIfInstalled() {
        // `pacer` on the PATH (#257): the root-owned link never changes, the
        // user-owned one it points through follows this app wherever it is.
        Task.detached(priority: .utility) {
            do {
                let commandLine = CommandLineToolInstaller.bundled()
                if try commandLine.refreshIfInstalled() {
                    Log.write("Skill", "re-pointed the pacer command line at this app")
                } else if ClaudePlugin.forUser().state().isInstalled, try commandLine.refreshUserLink() {
                    // The plugin's `pacer` (#132) finds the app through this
                    // link first, so a Pacer.app outside /Applications works.
                    // The link is in Pacer's own Application Support folder.
                    Log.write("Skill", "pointed the plugin's pacer at this app")
                }
            } catch {
                Log.write("Skill", "pacer command line refresh failed: \(error)")
            }
        }
        guard let installer = ClaudeSkillInstaller.bundled() else { return }
        Task.detached(priority: .utility) {
            do {
                if try installer.refreshIfInstalled() {
                    Log.write("Skill", "re-synced \(installer.destination.lastPathComponent) to \(installer.version)")
                    // Settings may already be showing the old version.
                    await MainActor.run {
                        NotificationCenter.default.post(name: .pacerClaudeSkillDidSync, object: nil)
                    }
                }
            } catch {
                Log.write("Skill", "skill refresh failed: \(error)")
            }
        }
    }

    /// Keep an account's engine scope warm while the API is being asked about
    /// it, so `/v1/snapshot?account=` carries projections and not just live
    /// percentages.
    ///
    /// `engine(for:)` is the same call the dashboard's scope switcher makes: it
    /// creates the scope's engine if it is new and stamps it as asked-for, which
    /// is what puts it back in `EngineHost.live`. The cost is one refit per
    /// cycle for as long as something keeps asking, and the fifteen-minute idle
    /// grace reclaims it after the consumer stops — the same bargain a human
    /// scoping the window makes.
    private func installAPIScopeObserver() {
        apiScopeObserver = NotificationCenter.default.addObserver(
            forName: .pacerAPIDidRequestAccountScope, object: nil, queue: nil
        ) { [weak self] note in
            guard let accountId = note.userInfo?["accountId"] as? String else { return }
            Task { @MainActor [weak self] in
                guard let self else { return }
                _ = self.engines.engine(forAccount: accountId)
            }
        }
    }

    // MARK: - Pricing refresh

    /// Refresh the price list (the curated history plus the catalog prices
    /// `bin/price-catalog-sync.py` merged on our side, #469): daily, or hourly
    /// while a newly used Claude model has no price (`PricingRefreshSchedule`,
    /// which holds the intervals and why). The catalogs themselves are fetched
    /// in the same pass only when the list falls short, at most daily
    /// (`PriceSources`). Each turn is `PricingRefreshLoop.tick` and a sleep.
    ///
    /// The loop wakes at least hourly to look at the cache's age and the
    /// unpriced models, so a model that turns up unpriced during a daily wait
    /// moves it to the hourly cadence within the hour. A pass that installs
    /// new prices asks the scan for a cycle, which syncs them into the ledger
    /// and reprices the history they reach, rather than waiting for the next
    /// transcript change.
    private func startPricingRefreshTask() {
        guard pricingRefreshTask == nil else { return }
        pricingRefreshTask = Task {
            // The cache age is re-read every turn, so a launch soon after a
            // refresh does not fetch again.
            while !Task.isCancelled {
                let tick = await PricingRefreshLoop.tick(.init(
                    cacheAge: { PriceSources.listCheckAge() },
                    hourly: { UnpricedModels.wantsHourlyChecks() },
                    alsoDue: { PriceSources.catalogsDue() },
                    refresh: { hourly in await self.refreshPricing(hourly: hourly) }))
                do {
                    // A non-finite delay would otherwise sleep 0 ns and spin; fall back to an hour.
                    try await Task.sleep(nanoseconds: UInt64(max(0, SafeInt.value(tick.delay * 1_000_000_000, orElse: 3_600_000_000_000))))
                } catch {
                    return
                }
            }
        }
    }

    /// One refresh pass, and what follows from it.
    private func refreshPricing(hourly: Bool) async -> PricingRefreshPass.Outcome {
        let count = await PricingTable.shared.modelCount()
        let outcome = await PriceSources.pass(hourly: hourly)
        if let seconds = outcome.catalogSeconds {
            // The direct catalog fetch, only when the list fell short: daily
            // at most, or hourly after a failure.
            Telemetry.distribution(
                "pricing.refresh_ms", seconds * 1000, unit: .millisecond,
                attributes: ["outcome": .string(outcome.catalogRefreshed ? "ok" : "failed")])
        }
        let why = (hourly ? " (hourly: a new model has no price)" : "")
            + (outcome.direct.map { " [catalogs wanted: \($0.rawValue)]" } ?? "")
        if outcome.catalogRefreshed {
            let after = await PricingTable.shared.modelCount()
            Log.write("AppBackground", "pricing refresh ok: catalogs \(count) → \(after) model(s), price list "
                      + (outcome.curatedRefreshed ? "updated" : "unchanged") + why)
        } else if outcome.curatedRefreshed {
            Log.write("AppBackground", "pricing refresh ok: price list updated"
                      + (outcome.catalogSeconds != nil ? ", catalog fetch failed" : "") + why)
        }
        if outcome.reloaded {
            // Views bound to the pricing snapshot re-render with the new
            // prices. Hop to main because most observers register on `.main`
            // and posting off-main would deliver on the poster's queue.
            await MainActor.run {
                NotificationCenter.default.post(name: .pacerPricingDidRefresh, object: nil)
            }
        }
        if outcome.pricesChanged, let coordinator {
            await coordinator.requestScan()
        }
        return outcome
    }

    // MARK: - History prune

    /// Weekly cadence. With a 30-day retention window, pruning weekly
    /// means the log never holds more than ~37 days of history — plenty
    /// of headroom, and idle enough to read as housekeeping.
    private static let historyPruneInterval: TimeInterval = 7 * 24 * 3600

    /// Prune unused persistent history at launch, then weekly, off the main
    /// thread. `deleteHistory` is not a metadata operation: it deletes every
    /// change row past the horizon in one statement, and a launch finds a
    /// day or more of them. On a copy of a real store it held the main actor
    /// 1.2 s for the ~200k rows a next-day launch prunes and 5.0 s for 2.1M
    /// (its busiest days wrote ~500k each), at every launch, beside the menu
    /// bar's first reads.
    private func startHistoryPruneTask() {
        guard historyPruneTask == nil else { return }
        let container = self.container
        let interval = Self.historyPruneInterval
        // Before the prune, in the same task: building an index takes the
        // store's write lock for as long as it takes, and it only ever has
        // work to do on the first launch after a schema change.
        historyPruneTask = Task.detached(priority: .utility) {
            if let url = try? PacerStore.storeURL() { StoreIndexRepair.run(storeURL: url) }
            while !Task.isCancelled {
                StoreMaintenance.pruneHistory(container: container)
                do {
                    try await Task.sleep(nanoseconds: UInt64(interval * 1_000_000_000))
                } catch {
                    return
                }
            }
        }
    }

    // MARK: - Spend → meter fit

    /// After launch, long enough for the first scan cycle to land the hours
    /// Pacer missed while it was not running.
    private static let spendMeterFitLaunchDelay: Duration = .seconds(120)
    /// How often to look for a new local day. Short sleeps rather than one
    /// until midnight, so a Mac that slept through midnight fits within a
    /// quarter hour of waking instead of whenever a long sleep ends.
    private static let spendMeterFitCheckInterval: Duration = .seconds(900)

    /// Fit meter points per API dollar once per local day (#317), and at
    /// launch when today's fit is missing. The fit reads 14 days of readings
    /// and hourly spend and runs in about a second, so it is a daily job
    /// rather than part of any scan cycle; the live meter (#318) reads the
    /// stored rows.
    ///
    /// Skipped while the scan is rebuilding history: the hourly rollup it
    /// reads is half-rebuilt then, and a fit made from it would stand for the
    /// whole day. The next check after the rebuild picks it up.
    ///
    /// Once the day's fit has run it arms the early fit (#613,
    /// `SpendMeterEarlyFit`), which fits a login too new for this job as soon
    /// as its readings support it.
    private func startSpendMeterFitTask() {
        guard spendMeterFitTask == nil else { return }
        let container = self.container
        spendMeterFitTask = Task { @MainActor in
            do { try await Task.sleep(for: Self.spendMeterFitLaunchDelay) } catch { return }
            var fittedDay: String?
            while !Task.isCancelled {
                let today = TokenSample.formatDate(Date())
                if today != fittedDay, HistoryRebuildStatus.shared.step == nil {
                    // Built and run off the main actor: a model actor
                    // created on the main thread executes there.
                    let done = await Task.detached(priority: .utility) { () -> Bool in
                        do {
                            _ = try await SpendMeterFitWorker(modelContainer: container).runIfDue()
                        } catch {
                            Log.write("SpendMeterFit", "failed: \(error)")
                            return false
                        }
                        // The silent allowance detector (#227): log lines and
                        // banded "Usage data" events, nothing shown. It keeps
                        // its own last day, so this is once a day too.
                        do {
                            _ = try await AllowanceDetectorWorker(modelContainer: container).runIfDue()
                        } catch {
                            Log.write("Allowance", "failed: \(error)")
                        }
                        return true
                    }.value
                    if done {
                        fittedDay = today
                        // Early fits (#613) write today's row, so they wait
                        // for today's daily fit; the poller starts them.
                        SpendMeterEarlyFit.shared.arm(day: today)
                    }
                }
                do { try await Task.sleep(for: Self.spendMeterFitCheckInterval) } catch { return }
            }
        }
    }

    // MARK: - Immediate-scan trigger

    /// Observe `.pacerRequestImmediateScan` and run the alias-only
    /// fast-path migration. The notification is posted by UI
    /// actions (bulk-merge sheet, quick-merge dialog) where the
    /// user expects the change to land NOW but doesn't need a
    /// fresh JSONL parse — that costs seconds on a busy DB and
    /// would block the main thread.
    ///
    /// Multiple concurrent posts are safe: the fingerprint check
    /// inside `runAliasMigrationOnly` no-ops when nothing changed
    /// between posts.
    private func installImmediateScanObserver() {
        immediateScanObserver = NotificationCenter.default.addObserver(
            forName: .pacerRequestImmediateScan,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            Task { @MainActor [weak self] in
                guard let self, let coordinator = self.coordinator else { return }
                do {
                    Log.write("AppBackground", "alias migration requested")
                    _ = try await coordinator.runAliasMigrationOnly()
                } catch {
                    Log.write("AppBackground", "alias migration failed: \(error)")
                }
            }
        }
    }

    // MARK: - Global rate-limit reset detection

    /// How far back to fetch samples when checking for an early reset on
    /// a given window. We look across the *whole current cycle* (one
    /// window-duration + 1h slack) rather than a fixed short window: an
    /// early reset leaves the anchor unchanged, so the pre-reset high we
    /// compare against necessarily sits within one window-duration of
    /// now — and a reset that happened while the Mac was asleep/closed
    /// must still find that high on next launch. Bounded to the
    /// authoritative OAuth source (~12 rows/hour), so even the 7-day
    /// window is ~2k rows scanned once per ~5-min poll — trivial.
    /// Set while `checkForGlobalReset` runs. See there.
    private var globalResetCheckRunning = false

    private func globalResetLookback(forWindow window: String) -> TimeInterval {
        (PaceMath.windowDuration(for: window) ?? (72 * 3600)) + 3600
    }

    /// Observe scan-cycle completions and, when one carries fresh
    /// rate-limit rows, check whether Anthropic just reset limits early.
    /// Gated on `rateLimitsChanged` so the chatty JSONL scan path (which
    /// posts `samplesChanged` many times a minute) never triggers it.
    /// Mirrors new turns into the raw archive. Created lazily on the first
    /// cycle that reports samples, so an install with nothing to archive never
    /// pays for opening DuckDB.
    @ArchiveActor private var archiveSync: ArchiveSync?
    /// Set by `stop()`: no archive sync runs after it (#475).
    @ArchiveActor private var archiveClosed = false
    /// The longest `stop()` waits for an archive sync already running (#475).
    static let archiveCloseBound: Duration = .seconds(10)

    @ArchiveActor
    private func closeArchive() {
        archiveClosed = true
    }
    private var archiveObserver: NSObjectProtocol?

    /// Append new turns to the raw archive after any cycle that wrote samples.
    ///
    /// Deliberately its own observer rather than a step inside the scan, on
    /// an actor of its own: the archive is additive, nothing user-visible
    /// reads it, and a problem with it must never be able to slow or break
    /// the scan that feeds everything else. On the scan actor its reconcile
    /// held cycles for up to 23 minutes on a starved Mac (#527). See
    /// `ArchiveSync`.
    /// One definition of where the archive lives, so a diagnostic can't end up
    /// pointed at a different file than the writer uses.
    nonisolated static func archiveURL() -> URL {
        (try? PacerStore.sharedContainerURL())?
            .appendingPathComponent("raw-archive.duckdb")
            ?? URL(fileURLWithPath: "/dev/null")
    }

    /// Where a full scan stages the transcript metadata for the archive
    /// (#275), beside it; nil with no container.
    nonisolated static func archiveStagingURL() -> URL? {
        let archive = archiveURL()
        guard archive.path != "/dev/null" else { return nil }
        return archive.deletingLastPathComponent().appendingPathComponent("raw-archive-staging", isDirectory: true)
    }

    private func installArchiveObserver() {
        guard (try? PacerStore.sharedContainerURL()) != nil else { return }
        let archiveURL = Self.archiveURL()
        archiveObserver = NotificationCenter.default.addObserver(
            forName: .pacerScanCycleDidComplete,
            object: nil,
            queue: .main
        ) { [weak self] note in
            let samplesChanged = (note.object as? ScanCycleSummary)?.samplesChanged ?? false
            guard samplesChanged else { return }
            // At the scan loop's priority, not the main queue's: after an
            // upgrade its reconcile is minutes of work, which should not
            // outrank the scan it runs beside.
            Task(priority: ScanCoordinator.loopPriority) { @ArchiveActor [weak self] in
                guard let self else { return }
                self.syncArchive(archiveURL: archiveURL)
            }
        }
    }

    /// Created and used entirely on `ArchiveActor` — `ArchiveSync` owns a
    /// DuckDB connection, which is a C handle that must not cross actors.
    @ArchiveActor
    private func syncArchive(archiveURL: URL) {
        guard !archiveClosed else { return }
        if archiveSync == nil {
            archiveSync = ArchiveSync(
                container: container, archiveURL: archiveURL,
                // A store duplicate the hourly check finds goes to the scan,
                // the only thing that can repair the store (#487). Looked up
                // when asked: a scan loop started again has a new coordinator.
                // Handed on, never awaited: the scan may be mid-cycle.
                requestDuplicateRepair: { [weak self] in
                    Task { @MainActor [weak self] in await self?.coordinator?.requestDuplicateRepair() }
                },
                observationLedger: .shared,
                metadataQueue: .shared,
                metadataStaging: Self.archiveStagingURL())
        }
        archiveSync?.syncNewTurns()
    }

    private func installGlobalResetObserver() {
        globalResetObserver = NotificationCenter.default.addObserver(
            forName: .pacerScanCycleDidComplete,
            object: nil,
            queue: .main
        ) { [weak self] note in
            // Extract the Sendable summary outside the Task — capturing
            // the whole Notification would carry its non-Sendable
            // userInfo across the actor hop.
            let summary = note.object as? ScanCycleSummary
            guard summary?.rateLimitsChanged == true else { return }
            // Every account's poll posts now (#142), but the reset detector
            // reads the active login's series, so another account's write has
            // nothing new for it.
            let writer = summary?.rateLimitAccountId
            let activeWrote = writer == nil || writer == UsageScope.storedActiveAccountId
            Task { @MainActor [weak self] in
                guard let self else { return }
                if activeWrote { await self.checkForGlobalReset() }
                // The burn check runs only when the engine ACTUALLY refit —
                // `recomputeEngineIfDue` returns whether it did.
                //
                // The warning reads `burnOutlook`, which re-runs a
                // `DiurnalBurnModel.fit` per window on every call. But its
                // inputs (`features`, `fit`) only move when the engine
                // recomputes, so calling it between refits re-derives an
                // identical answer. Profiled as the single largest consumer
                // once the refit itself was throttled: `checkBurnRateWarning`
                // → `burnOutlook` → `DiurnalBurnModel.fit`.
                if await self.recomputeEngineIfDue() {
                    await self.checkBurnRateWarning()
                }
            }
        }
    }

    // MARK: - Intelligence engine

    /// Create the engine on the shared container and warm it once, then keep it
    /// fresh by recomputing (throttled) whenever a scan cycle reports new cost
    /// or rate-limit data. The initial recompute matters because a quiet launch
    /// (no new samples) posts no `samplesChanged`, so without it a freshly
    /// opened view would see an unwarmed engine until the next real change.
    private func startEngine() {
        guard engineRecomputeObserver == nil else { return }
        Task { @MainActor [weak self] in
            self?.refreshModelPalette()
            await self?.recomputeEngineIfDue(force: true)
        }
        installEngineRecomputeObserver()
    }

    private func installEngineRecomputeObserver() {
        engineRecomputeObserver = NotificationCenter.default.addObserver(
            forName: .pacerScanCycleDidComplete,
            object: nil,
            queue: .main
        ) { [weak self] note in
            // Recompute on either cost (`samplesChanged`) or rate-limit data,
            // since the engine answers both cost and rate-limit questions.
            let summary = note.object as? ScanCycleSummary
            let samplesChanged = summary?.samplesChanged ?? false
            let rateLimitsChanged = summary?.rateLimitsChanged ?? false
            guard samplesChanged || rateLimitsChanged else { return }
            Task { @MainActor [weak self] in
                // Only turns bring a model; a poll cannot (#428).
                if samplesChanged { self?.refreshModelPalette() }
                _ = await self?.recomputeEngineIfDue(rateLimitsChanged: rateLimitsChanged)
            }
        }
    }

    /// Rebuild the model-color palette from the distinct models seen in the
    /// store, so a model the bundled catalog doesn't know about still gets a
    /// proper in-band color (and reflows its family) instead of the fallback.
    /// Runs at startup and on each scan cycle that carried new samples.
    ///
    /// Off the main thread (#428). It ran on main on every poll as well as
    /// every scan: a context made on main (`ModelContext.init` and its
    /// teardown showed up in hang reports with every display asleep) and the
    /// whole daily rollup materialised there, since `propertiesToFetch` may
    /// not narrow the columns (AGENTS.md). The palette is a locked global, so
    /// nothing about it needs the main actor.
    ///
    /// One read at a time, and at most one more after it however many scans
    /// asked meanwhile: a burst of scan cycles would otherwise queue a
    /// whole-table read each. One read at a time also keeps an older read
    /// from landing after a newer one and dropping a model it saw.
    /// `pacerRefreshModelPalette` tells the views that baked colours when one
    /// changed (`PacerModelPaletteSignal`).
    private func refreshModelPalette() {
        guard !paletteReadRunning else {
            paletteReadPending = true
            return
        }
        paletteReadRunning = true
        let container = self.container
        Task { @MainActor [weak self] in
            repeat {
                self?.paletteReadPending = false
                await Self.readModelPalette(from: container)
            } while self?.paletteReadPending == true
            self?.paletteReadRunning = false
        }
    }

    /// The palette read itself, on a context of its own off the main actor.
    private nonisolated static func readModelPalette(from container: ModelContainer) async {
        await Task.detached(priority: .utility) {
            let context = ModelContext(container)
            var desc = FetchDescriptor<DailyAggregate>()
            desc.propertiesToFetch = [\.model]
            guard let rows = try? context.fetch(desc) else { return }
            pacerRefreshModelPalette(observed: Array(Set(rows.map(\.model))))
        }.value
    }

    /// Throttled engine refit. Posts `.pacerEngineDidRecompute` after a real
    /// recompute so every engine-consuming card refreshes exactly when fresh
    /// answers exist — not speculatively on raw scan ticks. Also exports the
    /// compact outlook snapshot the widgets read (they run out-of-process and
    /// can't reach the engine actor).
    /// - Parameter rateLimitsChanged: whether this was prompted by fresh
    ///   rate-limit data (the forecast's real input) rather than by token
    ///   samples alone. Token-only prompts get a much longer floor.
    /// - Returns: whether a refit actually ran, so callers whose work is only
    ///   meaningful against a fresh fit can skip themselves when it didn't.
    @discardableResult
    /// After the first fit is on screen, give each engine its full-history
    /// record pass (`UsageIntelligenceEngine.backfillRateLimitRecordIfNeeded`):
    /// at background priority, never awaited by a refit, one engine after
    /// another, a few cycles at a time. An engine whose record already covers
    /// its history skips it on a single meta read, which after the first launch
    /// of a build is every engine. When a pass did add outcomes, one more refit
    /// puts them to use (bands, cycle facts, selection) without waiting for
    /// the next poll.
    private func startRecordBackfill(_ engines: [UsageIntelligenceEngine]) {
        guard recordBackfillTask == nil,
              EngineRefitPolicy.recordBackfillAllowed(pressure: MemoryPressure.shared.level) else { return }
        let gate = arenaGate
        recordBackfillTask = Task.detached(priority: .background) { [weak self] in
            var added = 0
            for engine in engines { added += await engine.backfillRateLimitRecordIfNeeded() }
            gate?.mark(.recordBackfill)
            if added > 0 { _ = await self?.recomputeEngineIfDue(force: true) }
        }
    }

    /// The arena runtime, made once. Its scorer hands each saved batch to the
    /// account's engine (so the next refit selects with it, without a
    /// re-read), and when live projections land the engines whose pick was
    /// waiting on one redraw and every card asks again.
    private func arenaRuntime() -> ArenaRuntime {
        if let arena { return arena }
        let engines = self.engines
        // The models' measured costs persist, so a relaunch scores the cheap
        // ones first from its first pass (`ArenaModelCosts`).
        // The poller's writes, so a pass reads nothing of an account with
        // nothing new (`ArenaRecordScorer.quietCheck`).
        var config = ArenaRecordScorer.Config()
        config.limitWrites = .shared
        let runtime = ArenaRuntime(
            container: container,
            config: config,
            costs: .persisted(),
            onRecordLanded: { account, news in
                let engine = await MainActor.run {
                    engines.all.first { $0.scope == .account(account) }?.engine
                }
                _ = await engine?.ingestArenaOutcomes(news)
            },
            onLiveLanded: { accounts in
                let targets = await MainActor.run {
                    engines.all.filter { $0.scope.accountId.map { accounts.contains($0) } ?? false }.map(\.engine)
                }
                var changed = false
                for engine in targets {
                    if await engine.refreshArenaResolution() { changed = true }
                }
                guard changed else { return }
                await MainActor.run {
                    NotificationCenter.default.post(name: .pacerEngineDidRecompute, object: nil)
                }
            })
        arena = runtime
        return runtime
    }

    /// Start back-computing the arena models over every account's history,
    /// once per launch, when `arenaGate` opens: the first pass reads months of
    /// limits and turns, and launch has its own work to finish first. At
    /// background priority and a fifth of one core in CPU time, live
    /// projections included (`ArenaCPUBudget`), one full core while the Mac
    /// is plugged in and idle, more if the user speeds it up
    /// (`ArenaBudgetGovernor`); the cheap models first over the whole history,
    /// newest cycles first, resuming after whatever an earlier launch saved.
    /// A Mac with nothing to catch up pays for that first reading and nothing
    /// else: on a 1.3 GB store with four accounts, 3 CPU-seconds, 1 GB read and
    /// 270 MB of transient heap, and about a second for each pass after it.
    private func startArena() {
        guard !arenaStarted else { return }
        arenaStarted = true
        let container = self.container
        // The active login first: its windows are the ones on screen.
        arenaRuntime().start(accounts: {
            ((try? ModelContext(container).fetch(FetchDescriptor<Account>())) ?? [])
                .sorted { $0.isActive && !$1.isActive }.map(\.id)
        })
    }

    private func recomputeEngineIfDue(force: Bool = false,
                                      rateLimitsChanged: Bool = true) async -> Bool {
        let now = Date()
        let base = rateLimitsChanged
            ? Self.engineRecomputeMinInterval
            : Self.engineRecomputeIdleInterval
        let floor = EngineRefitPolicy.floor(base: base, pressure: MemoryPressure.shared.level,
                                            lastPageinBytes: lastRefitPageinBytes)
        if !force, let last = lastEngineRecomputeAt, now.timeIntervalSince(last) < floor {
            if now.timeIntervalSince(last) >= base { TelemetryCounters.add("engine.refit.deferred_pressure") }
            return false
        }
        guard !engineRefitRunning else {
            TelemetryCounters.add("engine.refit.skipped_running")
            if force { engineRefitQueued = true }
            return false
        }
        engineRefitRunning = true
        defer {
            engineRefitRunning = false
            if engineRefitQueued {
                engineRefitQueued = false
                Task { @MainActor [weak self] in await self?.recomputeEngineIfDue(force: true) }
            }
        }
        lastEngineRecomputeAt = now
        // For the refit and the export of its answers into the store, which
        // is what the API, the CLI and the widgets read (#598): napped behind
        // a locked screen, one waited 206 s for a core. Not for any card's
        // own questions (`askEngine`): those are drawn, and wait as they did.
        let hold = DataPathActivity.shared.begin(.engine)
        defer { DataPathActivity.shared.end(hold) }
        // Recompute OFF the main actor. `recomputeEngineIfDue` runs on
        // `@MainActor`, so `await engine.recompute(...)` would resume the
        // heavy forecast fit INLINE on the main thread (uncontended-actor
        // optimization — confirmed on Main via sample(1) during a scroll).
        // A detached task forces it onto the engine's executor.
        // Every account's forecast, whatever is on screen: the account list
        // goes to the host before each refit. Only scopes something had asked
        // for in the last fifteen minutes used to be refitted, so an account
        // nobody was looking at kept a stale forecast. See `EngineHost`.
        var accountIds = FetchDescriptor<Account>()
        accountIds.propertiesToFetch = [\.id, \.isActive]
        let accounts = (try? container.mainContext.fetch(accountIds)) ?? []
        engines.keepFitted(accounts: accounts.map(\.id),
                           active: accounts.first(where: \.isActive)?.id)
        // Every engine competes the arena models it can draw. Adopting is a
        // property set; an engine made between refits adopts on the next one.
        // Set from the detached task below, not from here: an engine is a
        // `@ModelActor`, and hopping onto its executor blocks the calling
        // thread until the engine is free (SwiftData enqueues with
        // `performBlockAndWait`), so an adopt sent from the main actor while
        // a card's ask or an arena batch held the engine stalled the main
        // thread for as long.
        let arenaLink = arenaRuntime().link
        let adopting = engines.all.map(\.engine)
        let meter = WorkMeter()
        //
        // Still concurrent, and deliberately so after trying the alternative.
        // Serialising them looked right — 83% of the pace card's multi-second
        // loads land inside a refit — until the two numbers were measured
        // against each other: one engine fits in ~13.2 s and three concurrent
        // in ~15.9 s, so engines two and three add under three seconds of wall
        // time. They overlap almost perfectly. Running them one at a time
        // would stretch the window the rest of the app has to get through from
        // ~16 s to ~40 s for exactly the same work, which is the wrong
        // direction. Fewer scopes was the lever; ordering is not. Refitting
        // every account is the deliberate exception, and it got affordable
        // when the scoreboard stopped being re-read each refit (#155).
        //
        // Detached for the reason above: an `await` from `@MainActor` resumes
        // the fit inline on the main thread.
        let live = engines.live
        await Task.detached(priority: .utility) {
            for engine in adopting { await engine.adopt(arena: arenaLink) }
            await withTaskGroup(of: Void.self) { group in
                for entry in live {
                    group.addTask { await entry.engine.recompute(now: now) }
                }
            }
        }.value
        let reading = meter.finish()
        lastRefitPageinBytes = reading.activity.pageinBytes
        // Awake time: a refit the Mac slept through took no time at all. Wall
        // time made this metric's p95 39 minutes on one production Mac (#389).
        let refitMs = reading.awakeMilliseconds
        await exportEngineSnapshots(live)
        NotificationCenter.default.post(name: .pacerEngineDidRecompute, object: nil)
        arenaGate?.mark(.firstRefit)
        startRecordBackfill(live.map { $0.engine })

        // The refit is the most expensive recurring thing Pacer does and it
        // had never been timed — which is how it went unnoticed that it runs
        // as often as every 20 s. Cost alone says little; cost against the
        // interval is the duty cycle, and that's the number that decides
        // whether this is a background app or a busy one.
        engineRefitCount += 1
        engineRefitTotalMs += refitMs
        if refitMs >= 1_000 || engineRefitCount % 20 == 0 {
            // Sampled on the same gate as the log (slow ones and every 20th),
            // not every refit: a refit can run every 20 s.
            var attributes = reading.attributes()
            attributes["slow"] = .bool(refitMs >= 1_000)
            attributes["window"] = .string(NSApp?.activationPolicy() == .regular ? "open" : "closed")
            Telemetry.distribution("engine.refit_ms", Double(refitMs), unit: .millisecond,
                                   attributes: attributes)
            let duty = Double(engineRefitTotalMs) / max(1, Double(engineRefitCount))
                / floor / 10.0
            Log.write("Engine",
                      "refit \(engineRefitCount): \(refitMs) ms \(reading.summary) "
                      + String(format: "(avg %d ms, ~%.0f%% duty at %.0fs interval)",
                               engineRefitTotalMs / max(1, engineRefitCount),
                               duty, floor))
        }
        return true
    }

    /// Upsert the engine's outlook snapshot into `ClaudeCodeMeta` so the
    /// widget process can draw the same trajectory + outlook the dashboard
    /// shows.
    private func exportEngineSnapshots(
        _ live: [(scope: EngineScope, engine: UsageIntelligenceEngine)]
    ) async {
        for entry in live {
            await exportEngineSnapshot(entry.engine, scope: entry.scope)
        }
    }

    private func exportEngineSnapshot(
        _ engine: UsageIntelligenceEngine, scope: EngineScope
    ) async {
        // `engine.snapshot()` fits the forecast models; run it off the main
        // actor (same inline-on-main hazard as recomputeEngineIfDue) so it
        // can't block the UI. The small SwiftData write stays on main.
        let snapshotJSON = await Task.detached(priority: .utility) { [engine] in
            await engine.snapshot().encodedJSON()
        }.value
        guard let json = snapshotJSON else { return }
        let context = ModelContext(container)
        let key = EngineSnapshot.metaKey(for: scope)
        let descriptor = FetchDescriptor<ClaudeCodeMeta>(
            predicate: #Predicate<ClaudeCodeMeta> { $0.key == key })
        if let existing = try? context.fetch(descriptor).first {
            guard existing.value != json else { return }
            existing.value = json
        } else {
            context.insert(ClaudeCodeMeta(key: key, value: json))
        }
        try? context.save()
    }

    /// Run `GlobalRateLimitReset.detect` over recent OAuth samples for
    /// each window and dispatch an early-reset banner on a hit. The
    /// detector is the gatekeeper for "is this real / not a blip"; the
    /// coordinator handles the settings gate and per-cycle dedup.
    ///
    /// The reads run off the main actor. This runs on every poll of the
    /// active login (about every 30 s), and reading on the main thread froze
    /// the dashboard for a third of a ~230 ms stall each time.
    private func checkForGlobalReset() async {
        // Polls land 30 s apart and the coordinator awaits between its dedup
        // check and its mark, so two overlapping checks could both pass the
        // check and post the same banner twice.
        guard !globalResetCheckRunning else { return }
        globalResetCheckRunning = true
        defer { globalResetCheckRunning = false }

        let checks = [RateLimitWindowName.fiveHour, RateLimitWindowName.sevenDay].map { window in
            // Window-aware gates. The 5-hour window rolls over constantly and
            // naturally touches 0%, so keep its high bar (25%) and a short
            // cut-short lead. The 7-day window hitting 0% is rare and almost
            // always a real reset, so a lower bar (15%) catches a modest-but-
            // genuine early reset (Anthropic's 2026-06-20 reset dropped 7-day
            // from ~17% and nulled the anchor), and a larger lead (10% of the
            // window) keeps a sleep-gap rollover from masquerading as one.
            let windowDuration = PaceMath.windowDuration(for: window) ?? (7 * 24 * 3600)
            return GlobalResetCheck(
                window: window,
                lookback: globalResetLookback(forWindow: window),
                highWatermark: window == RateLimitWindowName.sevenDay ? 15 : 25,
                minAnchorLead: max(GlobalRateLimitReset.defaultMinAnchorLead, windowDuration * 0.1))
        }
        let container = self.container
        let detections: [GlobalResetFinding] = await Task.detached(priority: .utility) {
            let context = ModelContext(container)
            // The **active** login's, like every other decision surface: a
            // global reset is something to be told about, not a view.
            let account = Account.activeId(in: context)
            var found: [GlobalResetFinding] = []
            for check in checks {
                guard let detection = GlobalRateLimitReset.detectRecent(
                    in: context, account: account, window: check.window,
                    lookback: check.lookback, highWatermark: check.highWatermark,
                    minAnchorLead: check.minAnchorLead
                ) else { continue }
                // Anthropic's reset of everyone, a limit reset this account's
                // owner spent (#594), or a fall nobody can attribute.
                let cause = GlobalRateLimitReset.cause(
                    of: detection, account: account, window: check.window, in: context)
                found.append(GlobalResetFinding(
                    window: check.window, account: account, detection: detection, cause: cause,
                    accountLabel: Self.alertLabel(account: account, in: context)))
            }
            return found
        }.value
        guard !detections.isEmpty else { return }

        let context = ModelContext(container)
        for found in detections {
            await NotificationCoordinator.shared.handleGlobalRateLimitReset(
                window: found.window,
                account: found.account,
                accountLabel: found.accountLabel,
                detection: found.detection,
                cause: found.cause,
                context: context
            )
        }
    }

    /// What a banner calls `account`: nil while only one account exists, so
    /// a single-account machine's wording is unchanged; otherwise its short
    /// label with the client it is used from, as `AlertMonitor` names it.
    private nonisolated static func alertLabel(account: String?, in context: ModelContext) -> String? {
        let accounts = (try? context.fetch(FetchDescriptor<Account>())) ?? []
        guard accounts.count > 1, let row = accounts.first(where: { $0.id == account }) else { return nil }
        return AccountClientsStore.current.alertLabel(row.shortLabel, account: row.id, at: Date())
    }

    private struct GlobalResetFinding: Sendable {
        let window: String
        let account: String?
        let detection: GlobalRateLimitReset.Detection
        let cause: GlobalRateLimitReset.Cause
        let accountLabel: String?
    }

    private struct GlobalResetCheck: Sendable {
        let window: String
        let lookback: TimeInterval
        let highWatermark: Double
        let minAnchorLead: TimeInterval
    }

    // MARK: - Burn-rate (slope) warning

    /// Warn when the *rate* you're burning a window will blow the cap before
    /// it resets. The crossing now comes from the intelligence engine's
    /// selected model per window — for the 7-day window that's typically the
    /// diurnal shape, which knows an overnight/weekend lull is coming and so
    /// stops projecting "limit tonight" off one busy afternoon (the validated
    /// improvement over the old linear/recency-weighted slopes). The
    /// coordinator still owns the warning decision (`BurnRate.warrantsWarning`),
    /// the per-cycle dedup, and the opt-in gate.
    private func checkBurnRateWarning() async {
        let context = ModelContext(container)
        // The active login's engine: a burn alert is about the account Claude
        // Code is spending, and the all-accounts engine fits no rate limits of
        // its own (#303). Captured once, so a switch mid-check can't mix two.
        let engine = engines.rateLimitEngine
        // Which account's window slot the warning lands in, and which mute it
        // honours: the active login's, the one the engine fits.
        let account = Account.activeId(in: context)
        // The engine's claim: the latest-plausible crossing, at or above the
        // level floor, confirmed across two consecutive refits (#304), the
        // same claim the chip and the menu bar make. The two-refit debounce
        // used to live here alone, so the chip went red on a single refit's
        // point crossing. The per-cycle dedup stays in the coordinator.
        //
        // Asked off the main actor (`askEngine`). An engine is a `@ModelActor`,
        // and awaiting a busy one from here holds the main thread for as long
        // as it stays busy — the whole wait, measured
        // (`ModelActorCallerBlockProbe`) — which after a poll is another
        // refit, the record backfill or an arena batch: a minute on a loaded
        // Mac. An idle one runs `DiurnalBurnModel.fit` inline on it instead.
        let outlooks = await askEngine {
            var out: [(window: RateLimitWindowKind, outlook: UsageIntelligenceEngine.BurnOutlook)] = []
            for window in RateLimitWindowKind.allCases {
                if let outlook = await engine.burnOutlook(window: window) { out.append((window, outlook)) }
            }
            return out
        }
        for (window, outlook) in outlooks {
            guard outlook.willHitLimitBeforeReset else { continue }
            let projection = BurnRate.Projection(
                slopePercentPerHour: outlook.slopePercentPerHour,
                projectedFullAt: outlook.projectedFullAt,
                etaSeconds: outlook.etaSeconds)
            let duration = PaceMath.windowDuration(for: window.rawValue) ?? 1
            await NotificationCoordinator.shared.handleBurnRateWarning(
                window: window.rawValue,
                account: account,
                projection: projection,
                resetsAt: outlook.resetsAt,
                usedPct: outlook.usedPct,
                hitRangeEarliest: outlook.projectedFullAtEarliest,
                hitRangeLatest: outlook.projectedFullAtLatest,
                capPaceRatio: outlook.slopePercentPerHour.map { $0 / (100.0 / (duration / 3600)) },
                context: context
            )
        }
        await checkScopedBurnRateWarnings(context: context, account: account)
    }

    /// Burn-rate warnings for **scoped per-model windows** (a "Fable · weekly"
    /// cap, etc.), driven by the SAME engine projection surface as the fixed
    /// 5h/7d path — `engine.scopedWindows()` for the live account-scoped windows
    /// and `engine.burnOutlook(windowKey:)` for each one's crossing. It reuses
    /// the engine's confirmed claim (`BurnOutlook.willHitLimitBeforeReset`, namespaced
    /// by identity) and fires the identical banner via `handleBurnRateWarning`,
    /// labelled with the window's `displayName`.
    ///
    /// Two guards make scoped windows behave correctly and honestly:
    ///   - **Opt-in** — scoped windows default to no alert, so a burn-rate
    ///     warning fires only for a window the user configured a scoped
    ///     threshold alert for (`ScopedRateLimitAlerts.shouldWarnBurnRate`,
    ///     which also re-applies the ≥50% used floor). Nothing fires by default,
    ///     and no new per-window toggle is needed.
    ///   - **Cold-start** — the same helper suppresses a warning until the engine
    ///     has watched the window complete enough cycles to leave its low-
    ///     confidence band, so a freshly discovered scoped window can't page the
    ///     user off one thin cycle.
    /// Dormancy falls out for free: `scopedWindows()` only lists identities
    /// present in the latest poll, so a vanished window is never evaluated (its
    /// alert rules are kept, untouched) and resumes when it reappears.
    private func checkScopedBurnRateWarnings(context: ModelContext, account: String?) async {
        let engine = engines.rateLimitEngine   // see checkBurnRateWarning
        // Off the main actor, as in `checkBurnRateWarning`.
        let scoped = await askEngine {
            var out: [(spec: WindowSpec, outlook: UsageIntelligenceEngine.BurnOutlook)] = []
            for spec in await engine.scopedWindows() {
                if let outlook = await engine.burnOutlook(windowKey: spec.key) { out.append((spec, outlook)) }
            }
            return out
        }
        guard !scoped.isEmpty else { return }
        let rules = (try? context.fetch(FetchDescriptor<AlertRule>())) ?? []

        for (spec, outlook) in scoped {
            let identity = spec.key
            // The engine's confirmed claim, as on the fixed path (#304).
            guard outlook.willHitLimitBeforeReset else { continue }
            // Opt-in + cold-start + used-floor gate (pure, unit-tested). A window
            // with no configured scoped alert, too few completed cycles, or below
            // the floor is not warned.
            guard ScopedRateLimitAlerts.shouldWarnBurnRate(
                identity: identity,
                willHitLimitBeforeReset: outlook.willHitLimitBeforeReset,
                usedPct: outlook.usedPct,
                cyclesObserved: outlook.cyclesObserved,
                in: rules
            ) else { continue }

            let projection = BurnRate.Projection(
                slopePercentPerHour: outlook.slopePercentPerHour,
                projectedFullAt: outlook.projectedFullAt,
                etaSeconds: outlook.etaSeconds)
            let durationHours = spec.duration / 3600
            await NotificationCoordinator.shared.handleBurnRateWarning(
                window: identity,
                account: account,
                projection: projection,
                resetsAt: outlook.resetsAt,
                usedPct: outlook.usedPct,
                hitRangeEarliest: outlook.projectedFullAtEarliest,
                hitRangeLatest: outlook.projectedFullAtLatest,
                capPaceRatio: durationHours > 0
                    ? outlook.slopePercentPerHour.map { $0 / (100.0 / durationHours) } : nil,
                labelOverride: spec.displayName,
                windowDurationHours: durationHours,
                context: context
            )
        }
    }
}
