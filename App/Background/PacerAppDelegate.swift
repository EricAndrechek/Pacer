import AppKit
import SwiftUI
import SwiftData
import PacerCore

/// `NSApplicationDelegate` that owns the SwiftData container, the
/// in-process background service (`AppBackgroundService`), and drives
/// Dock-icon visibility based on whether any window is open.
///
/// Why the delegate owns the container instead of `PacerApp.init`:
/// SwiftUI's `@NSApplicationDelegateAdaptor` constructs the delegate
/// during the App's body evaluation, but the exact ordering relative
/// to `App.init` is non-deterministic. Putting both container creation
/// and background-service start under one owner removes the timing
/// concern.
///
/// Lifecycle:
/// - `init()` — register defaults, start telemetry, open the SwiftData
///   container and construct the background service. No scan starts
///   here; that waits for `applicationDidFinishLaunching`. If the store
///   needs migrating (the first launch after an update that changed the
///   schema), the open moves off the main thread instead
///   (`prepareStoreOffMain`, #376) and `storeLoader` starts `.opening`.
/// - `applicationDidFinishLaunching` — start the background service and
///   everything else that needs the store (`startStoreServicesIfReady`),
///   or leave that to `storeDidPrepare` while a migration is running.
///   The service starts whether the user opened the app interactively
///   or it was auto-launched at login (so the LSUIElement-hidden
///   "agent" mode still does data collection).
/// - `applicationShouldTerminate` — block briefly while the service
///   shuts down cleanly, then post a UNUserNotification telling the
///   user collection has stopped.
/// - Window-visibility observers — when a main window becomes visible,
///   switch activation policy to `.regular` so a Dock icon appears.
///   When the last main window closes, switch back to `.accessory` so
///   the app continues to run headless without cluttering the Dock.
///
/// `LSUIElement=true` in `Info.plist` makes the *initial* launch
/// `.accessory`, so a login-at-startup launch shows nothing in the
/// Dock until the user explicitly opens a window.
@MainActor
final class PacerAppDelegate: NSObject, NSApplicationDelegate, NSMenuDelegate {

    /// One-shot destination hint set by status-menu actions before
    /// opening the main window. `ContentView.onAppear` consumes (and
    /// clears) this on first mount, so a "Settings…" click from the
    /// status menu lands on the Settings tab even when no window was
    /// previously open. Avoids the synchronous-NotificationCenter-vs-
    /// SwiftUI-mount race that the prior `asyncAfter` workaround was
    /// papering over.
    @MainActor static var pendingDestination: ContentView.Destination?

    /// The store, once it is open. Everything that needs the container reads
    /// it here, or waits for `.ready`: see `StoreLoader`.
    let storeLoader: StoreLoader
    /// Built in the same turn the store becomes ready, so it is non-nil
    /// whenever `storeLoader` is `.ready`.
    private(set) var backgroundService: AppBackgroundService?
    /// `applicationDidFinishLaunching` has run. The store can become ready
    /// before or after it, and the services that need both start once.
    private var launchFinished = false
    private var storeServicesStarted = false
    /// The off-main open, while one runs; termination waits for it to settle
    /// rather than quitting in the middle of a migration.
    private var storeOpenTask: Task<Void, Never>?

    /// Observer lifecycle note: every `NSObjectProtocol` we stash on
    /// this delegate (`windowObservers`) is added
    /// once in `applicationDidFinishLaunching` / `installMenuBar`. The
    /// delegate itself is process-lived (created by SwiftUI at app
    /// launch, destroyed only when the process exits), so explicit
    /// `removeObserver` would never fire under normal use — process
    /// teardown unregisters every observer automatically.
    /// If this class ever becomes non-process-lived (a test harness
    /// instantiating multiple delegates, a hypothetical "restart in
    /// place" feature), add an `isolated deinit` that calls
    /// `NotificationCenter.default.removeObserver(_:)` on each entry.
    private var windowObservers: [NSObjectProtocol] = []

    // Menu-bar status item state. We own the NSStatusItem directly
    // (rather than using SwiftUI's MenuBarExtra) because MenuBarExtra
    // doesn't expose the NSStatusItem.button needed for right-click
    // context menus. The popover content and label are still SwiftUI
    // — we host them in NSHostingView/NSHostingController.
    private var statusItem: NSStatusItem?
    private var statusMenu: NSMenu?
    /// Held strong so the SwiftUI content inside the menu keeps its
    /// @Query subscriptions alive between menu opens — without this,
    /// the host would deallocate and SwiftData would re-fetch every
    /// time the user clicked the status item.
    private var statusMenuContentController: NSViewController?
    /// The status menu's version line and its "Update to … — Restart" item,
    /// retitled and shown or hidden each time the menu opens (`menuWillOpen`).
    private var statusMenuVersionItem: NSMenuItem?
    private var statusMenuUpdateItem: NSMenuItem?
    private var menuBarHostingView: SizingHostingView?
    // Tracked at class scope so the observer block doesn't capture a
    // local `var` — Swift 6.3 strict-concurrency rejects the local-var
    // form because the @Sendable observer closure makes the capture
    // task-isolated, conflicting with the inner @MainActor Task that
    // mutates it. As an instance property on this @MainActor class it
    // is main-actor isolated, matching the inner Task.
    private var menuBarLastChipsEmpty: Bool = false

    /// Diagnostic runs only (nil for the user's Pacer): hands an open that
    /// Launch Services routed to this process on to the user's Pacer, because
    /// a diagnostic has no window to show (`LaunchHandoff`).
    private lazy var launchHandoff: LaunchHandoffCoordinator? = DiagnosticLaunchHandoff.makeCoordinator()

    override init() {
        // A diagnostic run's side of the single-instance gate, before any of
        // them opens a store: the ones that need Pacer closed (the archive
        // modes, account assignment) hold the instance lock for the run, so a
        // real launch meanwhile exits instead of becoming a second writer.
        // The others return without touching it (`DiagnosticInstanceGate`).
        if LaunchMode.isDiagnosticRun { Self.enterDiagnosticGate() }

        // Screenshot/demo mode: never touch the user's real store, logs,
        // or the single-instance gate (we may be running alongside a live
        // Pacer). Use an in-memory container and let
        // `applicationDidFinishLaunching` drive the capture run instead of
        // the normal scan/menu-bar bring-up.
        if ScreenshotMode.isActive {
            // Tag every line this process writes. It shares the user's log
            // file with the app it is running beside, and an untagged
            // multi-second `[MainThread] stalled` from a renderer that loads
            // every page of every scope back to back reads exactly like a
            // beachball in the app.
            Log.processTag = LiveRenderMode.isActive ? "render" : "shot"
            PacerSettings.registerDefaults()
            let container: ModelContainer
            do {
                // The live renderer is the same off-screen path pointed at the
                // real store, read-only — see `LiveRenderMode`. Everything else
                // about screenshot mode applies: no scan, no menu bar, no
                // single-instance gate, exit when done.
                container = LiveRenderMode.isActive
                    ? try LiveRenderMode.container()
                    : try PacerStore.makeInMemoryContainer()
            } catch {
                // Never a modal here. This runs headless, beside the app the
                // user is working in, and a diagnostic that puts up a dialog
                // saying "Pacer can't open its data store" is indistinguishable
                // from the real app failing — which is exactly how it read when
                // it happened.
                //
                // It happens for a specific, expected reason: the render opens
                // the store READ-ONLY, and a schema change needs a write to
                // migrate. So the first render after a model change fails until
                // the app itself has launched once. Say that, and exit.
                // lint:allow stderr-write live-render failure, the line before exit(2), to the terminal that ran it
                FileHandle.standardError.write(Data("""
                    [Pacer live-render] could not open the store: \(error)
                    [Pacer live-render] if a model changed, launch Pacer once to migrate, then re-run.
                    """.utf8))
                exit(2)
            }
            // Diagnostic runs open their store synchronously, as they always
            // have: nobody is waiting on their main thread, and their work
            // starts from `applicationDidFinishLaunching` with the store in hand.
            let service = AppBackgroundService(container: container)
            backgroundService = service
            storeLoader = StoreLoader(ready: .init(container: container, service: service))
            super.init()
            return
        }

        // Cold-start probe: measures a first launch against an in-memory
        // store. Takes the same early exit as screenshot mode because it
        // must not hit the single-instance gate — it is nearly always run
        // while the real Pacer is going, and would otherwise just exit. It
        // also skips the stderr redirect so its report lands on the
        // terminal instead of the log file.
        if ColdStartProbe.isActive || ArchiveBackfill.isActive || ArchiveRoundTrip.isActive
            || AccountAssignMode.isActive {
            PacerSettings.registerDefaults()
            let container: ModelContainer
            do {
                // Which store a mode gets is part of its contract, so
                // spell it out: the archive modes READ the real store,
                // account assignment READS AND WRITES it, and the
                // cold-start probe wants an empty one. A mode omitted
                // here silently gets an in-memory store and reports
                // confidently on no data — which looks like a clean
                // result rather than a mistake.
                let needsRealStore = ArchiveBackfill.isActive
                    || ArchiveRoundTrip.isActive
                    || AccountAssignMode.isActive
                container = needsRealStore
                    ? try PacerStore.makeModelContainer()
                    : try PacerStore.makeInMemoryContainer()
            } catch {
                Self.showFatalContainerError(error)
            }
            let service = AppBackgroundService(container: container)
            backgroundService = service
            storeLoader = StoreLoader(ready: .init(container: container, service: service))
            super.init()
            return
        }

        // Redirect stderr to a log file before anything else so the
        // ScanCoordinator/OAuthPoller log lines (via PacerCore.Log)
        // land somewhere readable. The retired daemon got its
        // stderr→file redirect from launchd's StandardErrorPath plist
        // key; the in-process app has to do the equivalent itself
        // because SMAppService.mainApp launches don't have a way to
        // configure stderr redirection. `make logs` and `make
        // logs-tail` read this same file.
        Self.redirectStderrToLogFile()

        // Single-instance gate. Runs before the SwiftData container
        // opens — a second instance opening the same `pacer.sqlite`
        // would race the existing process's writes. If another Pacer
        // holds the instance lock we activate it and exit immediately,
        // skipping container creation and scan-loop bring-up. Diagnostic
        // runs returned above; the ones that run beside us never take the
        // lock, so they do not stop this launch, and the ones that need us
        // closed hold it, so they do (`DiagnosticInstanceGate`).
        Self.exitIfAnotherInstanceIsRunning()

        // Start the relauncher that brings Pacer back if it exits without
        // quitting (#412). After the gate, so a second instance arms nothing,
        // and after the stderr redirect, which the relauncher inherits for its
        // own log lines; before the store opens, so a crash opening or
        // migrating it is covered too.
        CrashRelauncher.armAtLaunch()

        // Register defaults before any @AppStorage reads can happen,
        // same reason PacerApp.init used to: `@AppStorage`'s default-
        // value parameter only kicks in when the key is totally
        // absent from the suite, so a first-run user would otherwise
        // see different defaults from a returning user.
        PacerSettings.registerDefaults()
        // Before the store opens, so a crash opening or migrating it is
        // reported. The diagnostic modes returned above, and the controller
        // checks `LaunchMode.isNormalLaunch` itself as well.
        TelemetryController.shared.startIfAllowed()
        // PostHog usage events (the "Usage data" toggle), beside Sentry.
        AnalyticsController.shared.startIfAllowed()
        // The id header on the price-history fetch (Sparkle's is set per check).
        FeedRequestIdentity.installPriceHistoryHeaders()

        // Open the store here, synchronously, when that is an ordinary open —
        // every launch but the first after a schema change, which keeps
        // everything below exactly as it always was. When the store needs
        // migrating, SwiftData does it inside the open, for as long as the
        // store is big, and that hung the main thread before anything was on
        // screen (Sentry PACER-J, #376). Then the open goes off the main
        // thread and everything that needs the store waits for it.
        let storeURL: URL
        do {
            storeURL = try PacerStore.storeURL()
        } catch {
            Self.showFatalContainerError(error)
        }
        let began = Date()
        let schema = PacerStore.schemaState(at: storeURL)
        // `.unknown` goes off the main thread too: metadata that can't be read
        // may be a store that needs migrating, or one that fails to open, and
        // either is better found out there.
        guard schema == .current || schema == .absent else {
            storeLoader = StoreLoader()
            super.init()
            storeOpenTask = prepareStoreOffMain(at: storeURL, schema: schema)
            return
        }
        let container: ModelContainer
        do {
            container = try PacerStore.makeModelContainer(at: storeURL)
        } catch {
            Self.showFatalContainerError(error)
        }
        Log.write("Store", "opened in \(Self.milliseconds(since: began)) ms on main (\(schema.rawValue))")
        let service = AppBackgroundService(container: container)
        backgroundService = service
        storeLoader = StoreLoader(ready: .init(container: container, service: service))
        super.init()
    }

    /// Open (and migrate) the store on a background thread, then hand it to
    /// the main actor. The task settles once the store is ready or the open
    /// has failed.
    ///
    /// Sentry is already running (started above), so a crash inside the
    /// migration is still reported, and the breadcrumb says what it was doing.
    private func prepareStoreOffMain(at url: URL, schema: StoreSchemaState) -> Task<Void, Never> {
        Log.write("Store", "schema \(schema.rawValue): preparing off the main thread")
        Telemetry.breadcrumb("store", "preparing store (\(schema.rawValue))")
        let began = Date()
        return Task { @MainActor in
            // `.userInitiated`: the dashboard and the menu bar are waiting on it.
            let result = await Task.detached(priority: .userInitiated) {
                Result { try PacerStore.prepareStore(at: url) }
            }.value
            switch result {
            case .success(let prepared):
                self.storeDidPrepare(prepared, began: began)
            case .failure(let error):
                let elapsed = Date().timeIntervalSince(began)
                Log.write("Store", "prepare failed after \(Int(elapsed * 1000)) ms: \(error)")
                // Before the alert, which ends the app (#380): the error's
                // domain and code, never its description, which carries the
                // store's path. Flushed, briefly, because the app exits next.
                Telemetry.problem(StorePrepareTelemetry.failedMessage,
                                  attributes: StorePrepareTelemetry.failure(error, before: schema, elapsed: elapsed))
                TelemetryController.shared.flush(timeout: 1)
                self.storeLoader.markFailed(error)
                // The same alert an open that fails in `init` puts up.
                Self.showFatalContainerError(error)
            }
        }
    }

    /// The off-main open finished: build what the store feeds, mark it ready
    /// (which swaps the dashboard's placeholder for the dashboard), and start
    /// the services if launch has already got that far.
    private func storeDidPrepare(_ prepared: StorePreparation, began: Date) {
        // `prepared.seconds` is the open itself; "ready" adds the hops to the
        // background thread and back, which is what the dashboard waited.
        Log.write("Store", "prepared in \(Int(prepared.seconds * 1000)) ms "
                  + (prepared.onMainThread ? "ON main" : "off main")
                  + " (migrated: \(prepared.migrated ? "yes" : "no"); "
                  + "\(prepared.before.rawValue) → \(prepared.after.rawValue); "
                  + "ready after \(Self.milliseconds(since: began)) ms)")
        // Once per update that changed the schema: what the migration really
        // costs, which the hang report (PACER-J) could only bound from below.
        Telemetry.span(Telemetry.Span(
            op: "store.prepare", name: "Store prepare", start: began, end: Date(),
            attributes: ["migrated": .bool(prepared.migrated),
                         "before": .string(prepared.before.rawValue),
                         "after": .string(prepared.after.rawValue)]))
        let service = AppBackgroundService(container: prepared.container)
        backgroundService = service
        storeLoader.markReady(.init(container: prepared.container, service: service))
        startStoreServicesIfReady()
    }

    /// Everything launch starts that reads or writes the store. Runs once,
    /// when both the store is ready and `applicationDidFinishLaunching` has
    /// run, in whichever order those happen.
    private func startStoreServicesIfReady() {
        guard launchFinished, !storeServicesStarted,
              let store = storeLoader.ready, let backgroundService else { return }
        storeServicesStarted = true
        // An update may relaunch Pacer from here on, not in a migration.
        UpdateInstallScheduler.shared.noteStoreReady()
        // If the bundle was just replaced under us (Sparkle auto-update
        // or `make install`), the old widget extension is still running
        // its now-stale binary and chronod won't relaunch it on its own.
        // Bounce it here so widgets pick up the new build's code + data.
        // After the store is ready, not before: the new extension opens the
        // store as soon as it starts, and would only find it mid-migration.
        WidgetExtensionRelauncher.bounceIfBundleReplaced()
        backgroundService.start()
        // Telemetry services; each is a no-op unless TelemetryController is running.
        DailyCheckIn.shared.start(container: store.container, engines: backgroundService.engines)
        installMenuBar()
    }

    private static func milliseconds(since start: Date) -> Int {
        Int(Date().timeIntervalSince(start) * 1000)
    }

    /// Container open failed — likely a corrupted store or permission
    /// issue. Show the user where to look (logs, the App Group
    /// container) instead of crashing silently into a fatalError.
    /// Returns Never so the compiler knows control doesn't escape.
    private static func showFatalContainerError(_ error: Error) -> Never {
        let alert = NSAlert()
        alert.messageText = "Pacer can't open its data store"
        alert.informativeText = """
        \(error.localizedDescription)

        This usually means the SwiftData store is corrupted or in an unexpected state. \
        Show in Finder to inspect the App Group container; View Logs for the most recent stderr output. \
        After moving or deleting the store, relaunch Pacer to start fresh.
        """
        alert.alertStyle = .critical
        alert.addButton(withTitle: "Show in Finder")
        alert.addButton(withTitle: "View Logs")
        alert.addButton(withTitle: "Quit")
        let response = alert.runModal()
        switch response {
        case .alertFirstButtonReturn:
            if let url = try? PacerStore.storeURL() {
                NSWorkspace.shared.activateFileViewerSelecting([url])
            }
        case .alertSecondButtonReturn:
            let logsDir = FileManager.default.homeDirectoryForCurrentUser
                .appendingPathComponent("Library/Logs/Pacer")
            NSWorkspace.shared.open(logsDir)
        default:
            break
        }
        // Not a crash: relaunching would only put this alert up again.
        CrashRelauncher.standDown()
        exit(1)
    }

    /// The instance lock, held for the life of the process and never
    /// released by hand: the kernel releases it when the process ends,
    /// however it ends (`InstanceLock`).
    private static var instanceLock: InstanceLock?

    /// Take the instance lock, or bring the Pacer that holds it forward and
    /// exit. Called from `init()` so the check runs before any SwiftData /
    /// scan-loop work, and only on a normal launch: the diagnostic modes
    /// return before it.
    ///
    /// A lock, not a look at what Launch Services has running: every process
    /// of the bundle is listed there, a `make render-live` or a probe
    /// included, and while one ran the old check made every real launch exit
    /// (the crash relauncher's `open -n -g`, Sparkle's relaunch, `make
    /// install`'s reopen). `open -n` bypasses Launch Services' own "is it
    /// running" routing, which is why the gate exists at all.
    private static func exitIfAnotherInstanceIsRunning() {
        let url: URL
        do {
            url = try InstanceLock.defaultURL()
        } catch {
            Log.write("Instance", "no App Group container for the instance lock (\(error)); launching ungated")
            return
        }
        let attempt = InstanceLock.acquire(at: url)
        switch InstanceGate.decide(attempt, relaunched: CrashRelauncher.isRelaunch) {
        case .run:
            if case .acquired(let lock) = attempt { instanceLock = lock }
        case .runUngated(let code):
            Log.write("Instance", "could not take the instance lock (errno \(code)); launching ungated")
        case .exit(let holder):
            // Bring the existing one forward so the user gets the same
            // "Pacer popped open" feeling they expected from the second
            // launch — then exit. Not for the crash relauncher's launch
            // (#412), which lost a race with someone reopening Pacer:
            // activating it would take the front from whatever they are doing
            // (`InstanceGate` leaves `holder` nil then). The pid is the one the
            // holder recorded; only a running Pacer other than this one is
            // brought forward.
            let mine = ProcessInfo.processInfo.processIdentifier
            if let holder, holder != mine,
               let other = NSRunningApplication(processIdentifier: holder), !other.isTerminated,
               other.bundleIdentifier == Bundle.main.bundleIdentifier {
                other.activate(options: [.activateAllWindows])
            }
            // No pid: a run that needs Pacer closed holds the lock
            // (`DiagnosticInstanceGate`), or the holder's write failed.
            let named = holder.map { "pid \($0)" } ?? "pid not recorded"
            // lint:allow stderr-write the line before exit(0), from a process that is leaving; Log's queue would not flush first
            FileHandle.standardError.write(Data(
                "[Pacer] another instance is running (\(named)); exiting this one\n".utf8
            ))
            exit(0)
        }
    }

    /// The instance lock a diagnostic run that needs Pacer closed holds for
    /// the run (`DiagnosticInstanceGate`).
    private static var diagnosticLock: InstanceLock?

    /// Take the instance lock for a run that needs Pacer closed, or refuse
    /// the run if the user's Pacer holds it. A run beside the app returns
    /// without touching it. Called from `init()`, before any store opens.
    private static func enterDiagnosticGate() {
        guard DiagnosticInstanceGate.takesLock(LaunchMode.current) else { return }
        let url: URL
        do {
            url = try InstanceLock.defaultURL()
        } catch {
            Log.write("Instance", "no App Group container for the instance lock (\(error)); running ungated")
            return
        }
        let (lock, decision) = DiagnosticInstanceGate.enter(LaunchMode.current, at: url)
        switch decision {
        case .runLockFree:
            break
        case .runHoldingLock:
            diagnosticLock = lock
        case .runUngated(let code):
            Log.write("Instance", "could not take the instance lock (errno \(code)); running ungated")
        case .refuse(let holder):
            // Pacer is still running (it did not quit in time, or was opened
            // again since): writing the store or the archive beside it is the
            // thing this lock exists to stop. The Make targets print `[Pacer]`
            // lines and reopen Pacer after the run either way.
            let named = holder.map { "pid \($0)" } ?? "pid not recorded"
            // lint:allow stderr-write the line before exit(5), to the terminal that ran this mode; Log's queue would not flush first
            FileHandle.standardError.write(Data(
                "[Pacer] Pacer is running (\(named)) and this run needs it closed; quit Pacer and run it again\n".utf8
            ))
            exit(5)
        }
    }

    /// Give the lock up before starting the Pacer an open asked for during
    /// the run (`LaunchHandoffCoordinator.finishBeforeExit`), which would
    /// otherwise find it held and exit.
    private static func releaseDiagnosticLock() {
        diagnosticLock?.release()
        diagnosticLock = nil
    }

    /// Append future stderr writes (including PacerCore.Log output) to
    /// `~/Library/Logs/Pacer/Pacer.err.log`. Best-effort: if directory
    /// creation or opening the file fails, stderr stays exactly where it was
    /// (the file is opened first and only then dup2'd onto fd 2, so a failure
    /// never closes fd 2) (typically
    /// /dev/null when launched by Finder/launchd, or the controlling
    /// terminal when launched from `open -a` in a shell). We don't
    /// surface failures because logging is supportive infrastructure
    /// — the app shouldn't fail to launch because of a log redirect
    /// problem.
    ///
    /// Rotation: before opening for append, if the log is over the
    /// rotation threshold (5 MB), rename it to `Pacer.err.log.1`
    /// (overwriting any prior .1) and start fresh. Only one prior
    /// generation is kept — the per-line ScanCoordinator/OAuthPoller
    /// output is voluminous and the previous file already covered
    /// "the previous run", so a single rotation slot is enough for
    /// most debugging without growing the disk forever.
    private static func redirectStderrToLogFile() {
        let logsDir = FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent("Library/Logs/Pacer", isDirectory: true)
        try? FileManager.default.createDirectory(
            at: logsDir,
            withIntermediateDirectories: true
        )
        let logURL = logsDir.appendingPathComponent("Pacer.err.log")
        rotateIfLarge(at: logURL, threshold: 5 * 1024 * 1024)
        // Opening the file and dup2'ing it onto stderr's fd replaces the
        // underlying fd without changing FILE* identity, so `Log` (write(2) on
        // fd 2) and anything that prints to `stderr` through stdio (system
        // frameworks: Core Data's checkpoint lines) both end up in the
        // file. Line-buffered, so the stdio lines land when they happen
        // rather than 4 KiB at a time (#174; `Log.redirect`).
        Log.redirect(stderr, appendingTo: logURL.path)
    }

    /// Rename `Pacer.err.log` → `Pacer.err.log.1` when the live log
    /// exceeds the threshold. Best-effort; failures leave the existing
    /// file intact and we just keep appending. The launch-time check
    /// is good enough for a long-running app — the daemon doesn't run
    /// long enough between launches to cross the threshold within a
    /// single session.
    private static func rotateIfLarge(at url: URL, threshold: Int) {
        guard let attrs = try? FileManager.default.attributesOfItem(atPath: url.path),
              let size = attrs[.size] as? Int,
              size > threshold else {
            return
        }
        let rotated = url.deletingLastPathComponent()
            .appendingPathComponent(url.lastPathComponent + ".1")
        try? FileManager.default.removeItem(at: rotated)
        try? FileManager.default.moveItem(at: url, to: rotated)
    }

    /// Disable AppKit's automatic window tabbing globally. Pacer is a
    /// single-window app, so the macOS-default behavior of grouping
    /// "Show Tab Bar" windows into one chrome with multiple tabs (which
    /// the prior `WindowGroup` setup tripped on every Cmd+,) is
    /// unwanted noise.
    func applicationWillFinishLaunching(_ notification: Notification) {
        NSWindow.allowsAutomaticWindowTabbing = false
        // The launch Apple event is only current this early; the check-in
        // tallies login vs by-hand launches from it (once telemetry starts).
        DailyCheckIn.captureLaunchOrigin()
        // Widget taps arrive as a `pacer://` get-URL Apple event. Taking that
        // event ourselves, here, keeps it away from SwiftUI's scene routing:
        // see `handleGetURLEvent`. Installed this early so it is in place for
        // the event that launched us, if a tap is what did.
        NSAppleEventManager.shared().setEventHandler(
            self,
            andSelector: #selector(handleGetURLEvent(_:withReplyEvent:)),
            forEventClass: AEEventClass(kInternetEventClass),
            andEventID: AEEventID(kAEGetURL))
        // A diagnostic run: Launch Services makes it active when it routes a
        // user's open to it (see `LaunchHandoffBatch` for when an activation
        // counts as one). The notification rather than the delegate method,
        // which SwiftUI's own app delegate sits in front of.
        if launchHandoff != nil {
            NotificationCenter.default.addObserver(
                forName: NSApplication.didBecomeActiveNotification, object: nil, queue: nil
            ) { [weak self] _ in
                Task { @MainActor in self?.launchHandoff?.handle(.activated) }
            }
        }
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        Log.write("Lifecycle", "launched")
        // Screenshot/demo mode: skip scan, menu bar, hotkey, and Dock
        // policy. Seed synthetic data, capture the views off-screen, exit.
        if ScreenshotMode.isActive {
            // `.prohibited` for the live renderer, not `.accessory`.
            //
            // It runs as a *second process of the same bundle* beside the app
            // the user is working in, and `.accessory` still lets macOS treat
            // it as an activatable instance: launching it pulled the real
            // Pacer's window to the active Space and left it out of place when
            // the render exited. `.prohibited` means "not a UI app" — it cannot
            // activate, cannot own the menu bar, and cannot take a Space with
            // it. Off-screen `NSWindow` rendering still works, because that is
            // drawing rather than presentation.
            //
            // The README screenshot run is `.prohibited` too on a person's Mac
            // (`make screenshots APPROVED=1` runs beside their live Pacer), and
            // `.regular` + activated only on a CI runner, where there is nobody
            // to take focus from and a key window is what colours the traffic
            // lights. Activated *here*, at launch: macOS 14+ refuses an
            // activation a background app asks for later.
            if ScreenshotMode.activatesForCapture {
                NSApp.setActivationPolicy(.regular)
                NSApp.activate(ignoringOtherApps: true)
            } else {
                NSApp.setActivationPolicy(.prohibited)
            }
            // Suppress any window macOS restores for the bundle — the same
            // guard the other diagnostic modes carry.
            Self.suppressWindowsWhileDiagnosticRuns()
            // Opened synchronously in `init` for every diagnostic mode.
            guard let container = storeLoader.container, let backgroundService else { exit(2) }
            Task { @MainActor in
                await SampleCostCache.reload()
                // The one mode that is *allowed* to touch the screen, and only
                // with the owner's go-ahead for that run — read
                // `MenuBarTooltipSelfTest` and the AGENTS.md rule it points at
                // before invoking it. It rides the screenshot-mode bypasses
                // (in-memory store, no scan, no single-instance gate) but needs
                // `.accessory` rather than `.prohibited`, because it has to own
                // a real status item.
                if MenuBarTooltipSelfTest.isActive {
                    ScreenshotMode.seed(into: container)
                    await MenuBarTooltipSelfTest.run(container: container)
                }
                if LiveRenderMode.isActive {
                    await LiveRenderMode.run(container: container)
                } else {
                    ScreenshotMode.seed(into: container)
                    // Gate the render on the fixture satisfying what the app
                    // assumes. A broken fixture does not produce a broken
                    // image — it produces a plausible one, which is worse,
                    // because it gets committed. Exit non-zero so
                    // `make screenshots` stops instead.
                    guard ScreenshotMode.validateFixture(container) else { exit(3) }
                    await ScreenshotMode.captureAll(container: container,
                                                    sceneEngines: backgroundService.engines,
                                                    installStatusItem: { self.installStatusItemForScreenshots() })
                    // Again afterwards: scenes that build their own series
                    // report through `ScreenshotMode.note` while rendering, and
                    // those problems only exist once the render has run.
                    guard ScreenshotMode.validateFixture(container) else { exit(3) }
                }
                // An open the user made while this ran, still on its way to
                // their Pacer, must get there before the process ends.
                Self.releaseDiagnosticLock()
                await self.launchHandoff?.finishBeforeExit()
                exit(0)
            }
            return
        }

        // Cold-start measurement harness — see `ColdStartProbe`.
        //
        // Every mode below must be listed here as well as in the early-exit
        // gate above. Missing one doesn't fail loudly — it falls through to
        // `backgroundService.start()` and the mode's work then queues behind
        // the scan pipeline on `@ScanActor`, where it can wait out a whole
        // multi-second cycle before running.
        if ColdStartProbe.isActive || ArchiveBackfill.isActive || ArchiveRoundTrip.isActive
            || AccountAssignMode.isActive {
            // The probe has no UI at all, so it takes `.prohibited`, which
            // cannot activate: like the live render (`LiveRenderMode`), it
            // runs beside the user's own Pacer, and `.accessory` still counts
            // as an activatable instance of the same bundle.
            NSApp.setActivationPolicy(ColdStartProbe.isActive ? .prohibited : .accessory)
            // `.accessory` keeps the diagnostic out of the Dock but does NOT
            // stop macOS restoring a window for the bundle — these modes run
            // as a *second* instance of an app the user already has open, and
            // a restored window from the probe landed on the wrong display in
            // front of them. Close anything that appears for as long as the
            // mode runs; every one of these exits in seconds.
            Self.suppressWindowsWhileDiagnosticRuns()
            guard let container = storeLoader.container else { exit(2) }
            Task { @MainActor in
                if AccountAssignMode.isActive {
                    await AccountAssignMode.run(container: container)
                } else if ArchiveBackfill.isActive {
                    await ArchiveBackfill.run(container: container)
                } else if ArchiveRoundTrip.isActive {
                    await ArchiveRoundTrip.run(
                        container: container,
                        archiveURL: AppBackgroundService.archiveURL())
                } else {
                    await ColdStartProbe.run()
                }
                // The archive modes and account assignment need Pacer closed,
                // so an open made while they ran starts it only now, once the
                // lock they held is free for it.
                Self.releaseDiagnosticLock()
                await self.launchHandoff?.finishBeforeExit()
                exit(0)
            }
            return
        }

        // Clear any "Pacer paused" banner left over from a previous
        // quit. We're alive again, the user is here — the "reopen
        // Pacer" prompt is moot. Also preempts a pending request that
        // the prior process scheduled but couldn't fully deliver
        // before SIGKILL during a dev-cycle quit→relaunch.
        MainWindowPlacement.noteLaunch()
        // Bring the dashboard back if it was open when we were quit. A dev
        // install runs many times an hour and `LSUIElement` means nothing
        // reopens it on its own, so without this the window the maintainer
        // keeps on a second monitor simply disappears.
        MainWindowPlacement.reopenIfPreviouslyOpen()

        // Catch a window AppKit restored before the observers above were
        // installed — the ordering is not guaranteed, and a missed window
        // keeps SwiftUI's per-instance autosave name for the whole session.
        Task { @MainActor in
            for window in NSApp.windows where MainWindowPlacement.isDashboard(window) {
                Self.placeDashboardWindow(window)
            }
        }

        // A display waking after the Mac did, or a dock being unplugged,
        // makes AppKit shove every window onto whatever screens exist right
        // now. Those moves are not the user's, and recording one as the
        // dashboard's home is permanent — every later launch restores it.
        Self.observeDisplayChanges()
        observeExternalWindowRequests()

        NotificationCoordinator.shared.clearCollectionPausedNotification()
        // Here, in the normal launch path and before this method returns: the
        // delegate has to be in place by then to receive the click that
        // launched us, and the diagnostic modes above never get here, so a
        // second process of the bundle never claims the user's alert clicks.
        NotificationCoordinator.shared.installAlertHandling()
        NotificationCoordinator.shared.sweepStaleWindowAlerts()
        NotificationCenter.default.addObserver(
            forName: .pacerOpenMainWindow, object: nil, queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated {
                AnalyticsUsage.shared.nextDashboardTrigger = .notification
                _ = self?.ensureMainWindowVisible()
            }
        }
        MainThreadStallWatchdog.shared.start()
        ClickLatencyProbe.shared.start()
        // Before the scan and the poller start: from here the data path holds
        // an activity while it works, so App Nap behind a locked screen does
        // not stop it recording (#598). Normal launches only (the diagnostic
        // modes returned above); `dataPathActivity.disabled` turns it off.
        DataPathActivity.enableForApp()
        // The scan, the poller, the check-in, the menu bar item and the widget
        // bounce all need the store. On an ordinary launch it opened in `init`
        // and they start right here, as they always did; while the first
        // launch after a schema change is still migrating it, they start from
        // `storeDidPrepare` instead. Until then the dashboard window, if it
        // opens, shows `StoreOpeningView`.
        launchFinished = true
        startStoreServicesIfReady()
        // Telemetry services; each is a no-op unless TelemetryController is running.
        CrashReportForwardingService.shared.start()
        // The launch origin can depend on the login-item status, which is
        // resolved off the main thread; the event waits for it.
        Task { @MainActor in
            AnalyticsUsage.shared.appLaunched(loginOrigin: await DailyCheckIn.launchOrigin)
        }
        // Logs the login-item status every launch and restores a registration
        // macOS dropped against the user's recorded choice. Detached: the
        // status read is an XPC call to smd that can block for seconds, and
        // this is the main thread at launch (Sentry PACER-N).
        Task.detached(priority: .utility) { LoginItemController.reconcileAtLaunch() }
        installWindowObservers()
        // After the window observers, which feed it (#598).
        AppPresenceTracker.shared.start()
        installGlobalHotkey()
        // Warm the shared sample-cost cache so views (LiveActivity,
        // DayDetail, TodayTimeline) can compute per-sample cost
        // synchronously without each having to async-load its own
        // PricingTable snapshot.
        Task { await SampleCostCache.reload() }
        // Reflect whatever state SwiftUI has put us in by the time
        // we get here — typically zero windows on a login launch,
        // one window on an interactive launch.
        applyActivationPolicyForCurrentWindows()
    }

    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        // Run shutdown asynchronously and tell AppKit to wait. Without
        // this the watcher and OAuth poller would be SIGKILLed in
        // place; the cooperative shutdown lets pending SwiftData
        // saves flush. Also fires the "you stopped tracking" banner
        // before exit so a user who quits unintentionally has a
        // visible reminder.
        //
        // Logged because a relaunch otherwise has no "old process went away"
        // instant, and that is the anchor `make record-relaunch` lines the
        // video up against.
        Log.write("Lifecycle", "terminating")
        // An unsent feedback message is written before anything can hang.
        FeedbackWindow.shared.flushDraft()
        // Before anything that can hang: from here on, an end that is not
        // clean (stuck shutdown killed by `make install` or logout) is still
        // a quit, never a crash to relaunch from (#412).
        CrashRelauncher.standDown()
        // View work stops here (#475): the dashboard's refresh signals are
        // held for good and the menu-bar label draws its last pass again, so
        // nothing redraws for the rest of the quit. The window stays open,
        // drawn as it was, so the next launch restores it.
        TerminationGate.shared.begin()
        let began = ContinuousClock.now
        // The whole shutdown before the reply gets 90 s (#475): each step has
        // a bound or is short, but nothing bounded them together. Armed here,
        // not in the task below, which a starved main thread may not start for
        // a while. Not across a migration, which the quit waits for on purpose
        // and which can take minutes: then it is armed once that is done.
        if storeOpenTask == nil { QuitExitGuard.shared.armShutdownBackstop() }
        Task { @MainActor in
            // A quit during a migration waits for it: SQLite would roll an
            // interrupted transaction back, but there is no reason to find out
            // whether every step of SwiftData's migration is one.
            if let storeOpenTask {
                await storeOpenTask.value
                QuitExitGuard.shared.armShutdownBackstop()
            }
            await backgroundService?.stop()
            // Sparkle relaunches Pacer straight after an update, which can now
            // happen with nobody watching (`UpdateInstallScheduler`): "Pacer
            // paused, reopen it" would be wrong.
            if !UpdateInstallScheduler.shared.isRelaunchingForUpdate {
                await NotificationCoordinator.shared.notifyCollectionPaused()
            }
            AnalyticsUsage.shared.appQuit()
            await TelemetryController.shared.prepareForTermination()
            await AnalyticsController.shared.prepareForTermination()
            DailyCheckIn.markCleanExit()
            // How long the quit's own work took: what a quit on a loaded Mac
            // is checked by (#446).
            Log.write("Lifecycle", "shut down in \(Int((ContinuousClock.now - began) / .milliseconds(1))) ms")
            // The instant the quit is handed back to AppKit: what a process
            // outliving its quit is measured from. And whether the scan's last
            // pass finished inside `stop()`'s bound; if not, it may still save
            // until the exit guard ends the process (#475).
            let scan = backgroundService?.scanStopDrained == false ? "still running" : "finished"
            Log.write("Lifecycle", "replying to terminate · scan pass \(scan)")
            // Log lines are written on a background queue (`Log`); make sure
            // the last ones (this shutdown's) are on disk before the process ends.
            await Task.detached { Log.flush() }.value
            // AppKit ends the process after the reply, on this run loop. A
            // starved one can take far longer than the shutdown did, with a
            // new Pacer already launched beside it; the guard bounds that.
            QuitExitGuard.shared.armAfterReply()
            NSApp.reply(toApplicationShouldTerminate: true)
        }
        return .terminateLater
    }

    /// The `pacer://` get-URL Apple event, installed in
    /// `applicationWillFinishLaunching` in place of AppKit's own handler.
    ///
    /// Why not `application(_:open:)`: AppKit's handler hands the URL to
    /// SwiftUI's app delegate first, and SwiftUI routes it to a scene as an
    /// external event, which for a scene means "open an instance for this
    /// event". The dashboard is a singleton `Window`, so the only instance it
    /// can open is a new one in place of the one on screen: a widget tap made
    /// the dashboard visibly close and reopen before the delegate's handler
    /// brought it forward. Taking the event here means SwiftUI never sees it,
    /// and a tap does exactly what the menu's "Open Pacer" does
    /// (`ensureMainWindowVisible`: order the existing window front, or open
    /// it once if it is closed). Preferred over
    /// `.handlesExternalEvents(matching: [])` on the scenes, because what
    /// SwiftUI does with an event no scene claims is not documented, and a
    /// fallback to the first scene would be this same bug.
    @objc private func handleGetURLEvent(
        _ event: NSAppleEventDescriptor, withReplyEvent reply: NSAppleEventDescriptor
    ) {
        guard let string = event.paramDescriptor(forKeyword: AEKeyword(keyDirectObject))?.stringValue,
              let url = URL(string: string) else { return }
        Log.write("Widget", "tap URL via Apple event")
        handleOpenedURLs([url])
    }

    /// Fallback only: with `handleGetURLEvent` installed, AppKit no longer
    /// calls this for `pacer://` URLs. Kept so a URL that reaches the
    /// delegate by another route still does the right thing; the log line
    /// says which route a tap took.
    func application(_ application: NSApplication, open urls: [URL]) {
        Log.write("Widget", "tap URL via application(_:open:)")
        handleOpenedURLs(urls)
    }

    /// A tapped widget (`WidgetTapURL`): count it, then do what a tap did
    /// before widgets carried a URL, open the dashboard.
    private func handleOpenedURLs(_ urls: [URL]) {
        // A diagnostic run has no dashboard to open: the tap was meant for
        // the user's Pacer.
        if let launchHandoff {
            launchHandoff.handle(.open(urls))
            return
        }
        for url in urls {
            guard let tap = WidgetTapURL.parse(url) else { continue }
            Analytics.capture(.widgetTapped(kind: tap.kind, family: tap.family))
            AnalyticsUsage.shared.nextDashboardTrigger = .widget
            ensureMainWindowVisible()
        }
    }

    /// macOS sends this when the user clicks the Dock icon (only
    /// possible if we're in `.regular`) on a running app with no
    /// visible window. Returning true asks AppKit to handle it via
    /// the standard "reopen the app's main window" path; combined
    /// with a SwiftUI `WindowGroup`, the main window reappears.
    ///
    /// In a diagnostic run, Launch Services sends it here because this is a
    /// running process of the bundle, and the user meant their own Pacer: the
    /// open is handed on, and `false` keeps SwiftUI from opening this
    /// process's dashboard window (which `suppressWindowsWhileDiagnosticRuns`
    /// would then close: a flash, and nothing shown).
    func applicationShouldHandleReopen(
        _ sender: NSApplication,
        hasVisibleWindows: Bool
    ) -> Bool {
        if let launchHandoff {
            launchHandoff.handle(.reopen)
            return false
        }
        Self.noteDockOpen(hasVisibleWindows: hasVisibleWindows)
        return true
    }

    /// The dashboard trigger for a reopen (the Dock, Raycast, Finder), unless
    /// a more specific one is already waiting for the open it describes.
    private static func noteDockOpen(hasVisibleWindows: Bool) {
        if !hasVisibleWindows, [.other, .launch].contains(AnalyticsUsage.shared.nextDashboardTrigger) {
            AnalyticsUsage.shared.nextDashboardTrigger = .dock
        }
    }

    /// Close or reopen the dashboard on request from outside the process —
    /// `make record SCENARIO=window` uses it to exercise window creation (the
    /// menu-bar "Open Pacer" path) under a recording.
    ///
    /// The app acting on its own window, like the tab-switch request in
    /// `ContentView`: no input events, and reopening goes through
    /// `reopenInBackground`, which never activates, so whatever the owner is
    /// typing into keeps focus. Object: "close" or "reopen".
    ///
    /// Also "handoff": a user's open that Launch Services delivered to a
    /// diagnostic run, passed on here (`DiagnosticLaunchHandoff`). That one
    /// may activate, and only when the user's own open asked to.
    private func observeExternalWindowRequests() {
        // lint:allow main-queue-observer posted by another process; its post never waits on this one
        DistributedNotificationCenter.default().addObserver(
            forName: DiagnosticLaunchHandoff.requestName,
            object: nil, queue: .main
        ) { [weak self] note in
            let request = note.object as? String
            let activate = note.userInfo?[DiagnosticLaunchHandoff.activateKey] as? Bool ?? false
            let urls = (note.userInfo?[DiagnosticLaunchHandoff.urlsKey] as? [String] ?? [])
                .compactMap { URL(string: $0) }
            MainActor.assumeIsolated {
                switch request {
                case "close":
                    Log.write("Placement", "closing the dashboard (external request)")
                    NSApp.windows.first { MainWindowPlacement.isDashboard($0) && $0.isVisible }?.close()
                case "reopen":
                    Log.write("Placement", "reopening the dashboard (external request)")
                    MainWindowPlacement.reopenInBackground()
                case DiagnosticLaunchHandoff.handoffRequest:
                    self?.takeHandoff(activate: activate, urls: urls)
                default:
                    break
                }
            }
        }
    }

    /// Do what an open would have done had Launch Services delivered it here
    /// rather than to the diagnostic run that passed it on: count a widget
    /// tap, show the dashboard, and come forward if the open asked to.
    ///
    /// With no dashboard window, it is opened by a reopen event addressed to
    /// this process (`MainWindowPlacement.reopenThroughOwnEvent`), not by
    /// opening the bundle as the menu's cold open does: Launch Services
    /// routes that to a running process of the bundle, which can be the very
    /// diagnostic run the request came from.
    private func takeHandoff(activate: Bool, urls: [URL]) {
        Log.write("Handoff", "an open that reached a diagnostic run, passed on"
                  + (activate ? "" : " (background)"))
        let taps = urls.compactMap(WidgetTapURL.parse)
        for tap in taps {
            Analytics.capture(.widgetTapped(kind: tap.kind, family: tap.family))
        }
        let window = NSApp.windows.first { MainWindowPlacement.isDashboard($0) }
        if !taps.isEmpty {
            AnalyticsUsage.shared.nextDashboardTrigger = .widget
        } else {
            Self.noteDockOpen(hasVisibleWindows: window?.isVisible == true)
        }
        if let window {
            if activate {
                ensureMainWindowVisible()
            } else if !window.isVisible {
                window.orderFront(nil)
            }
            return
        }
        // The diagnostic yielded activation to this process before posting.
        if activate { NSApp.activate() }
        MainWindowPlacement.reopenThroughOwnEvent()
    }

    /// Don't terminate when the last window closes — the whole point
    /// of the agent shape is that we keep collecting data after the
    /// user dismisses the dashboard. Quit happens via Cmd+Q or the
    /// menu-bar Quit button.
    func applicationShouldTerminateAfterLastWindowClosed(
        _ sender: NSApplication
    ) -> Bool {
        false
    }

    /// Close any window that appears while a headless diagnostic mode runs.
    ///
    /// Observing rather than closing once, because window restoration is
    /// asynchronous — a single sweep at launch runs before the window exists.
    /// The observer dies with the process, which these modes end explicitly.
    private static func suppressWindowsWhileDiagnosticRuns() {
        NotificationCenter.default.addObserver(
            forName: NSWindow.didChangeOcclusionStateNotification,
            object: nil, queue: .main
        ) { note in
            // Extract the window outside the @MainActor Task, for the same
            // reason the observers below do — capturing the whole `note` would
            // carry a non-Sendable userInfo dict across the boundary. The hop
            // itself is required because the block is nonisolated even though
            // `queue: .main` delivers it on the main thread.
            let window = note.object as? NSWindow
            Task { @MainActor in
                guard let window else { return }
                // The README run photographs the real dashboard window, so that
                // one is kept rather than closed (closing it as it came on
                // screen left CI capturing a window with no toolbar) — but
                // kept *hidden* on a person's Mac. Left visible, it sat at
                // SwiftUI's default spot on the owner's screen for seconds at
                // every local launch. On CI there is nobody to see it; locally
                // it is only ever allowed beneath the desktop picture.
                // Its sheets too (the Collections manager and editor are
                // photographed as sheets), under the same rule: on a person's
                // Mac a sheet not beneath the desktop picture is hidden.
                var root = window
                while let parent = root.sheetParent { root = parent }
                // `isSheet` as well: a sheet's first occlusion change can come
                // before it is attached, while `sheetParent` is still nil.
                if ScreenshotMode.capturesRealWindow,
                   MainWindowPlacement.isDashboard(root) || window.isSheet {
                    if !ScreenshotMode.activatesForCapture, !ScreenshotMode.isBeneathWallpaper(window) {
                        window.orderOut(nil)
                    }
                    return
                }
                if ScreenshotMode.isActive {
                    Log.write("Screenshots", "closing \(type(of: window)) \"\(window.title)\" sheet=\(window.isSheet) \(window.frame)")
                }
                window.close()
            }
        }
        DispatchQueue.main.async {
            for window in NSApp.windows {
                if ScreenshotMode.capturesRealWindow, MainWindowPlacement.isDashboard(window) {
                    if !ScreenshotMode.activatesForCapture { window.orderOut(nil) }
                } else {
                    window.close()
                }
            }
        }
    }

    // MARK: - Activation policy management

    private func installWindowObservers() {
        let center = NotificationCenter.default
        // A window that is merely *restored* never becomes key. Relaunching
        // in the background (`open -g`, which is what a dev install now
        // does) brings the dashboard back without activating Pacer, so
        // hanging window setup off `didBecomeKey` alone meant the frame
        // adoption below simply never ran on exactly the relaunch it was
        // written for.
        //
        // Occlusion state is AppKit's "this window became visible" signal
        // (there is no `didBecomeVisible` here — that is UIKit) and it fires
        // whether or not we are frontmost. It is also rare, unlike
        // `didUpdateNotification`, which fires per event loop per window.
        let didBecomeVisible = center.addObserver(
            forName: NSWindow.didChangeOcclusionStateNotification,
            object: nil,
            queue: .main
        ) { note in
            let window = note.object as? NSWindow
            Task { @MainActor in
                guard let window else { return }
                // Deliberately does NOT touch the activation policy.
                // Occlusion fires while a window is still materializing, and
                // `applyActivationPolicyForCurrentWindows` counts *visible*
                // windows — so calling it here flipped the app to
                // `.accessory` mid-creation and the dashboard never
                // appeared at all. Policy stays owned by the key/close
                // observers, which fire once the window's state is settled.
                Self.placeDashboardWindow(window)
                if MainWindowPlacement.isDashboard(window), window.isVisible {
                    MainWindowPlacement.wasOpen = true
                    AnalyticsUsage.shared.dashboardShown()
                }
                // Covered, uncovered, minimized, another Space, behind the
                // lock screen: whether anyone can see the dashboard, for
                // the hang and stall lines (#598). Reads state only;
                // touches no window.
                AppPresenceTracker.shared.refresh()
            }
        }
        windowObservers.append(didBecomeVisible)
        let didBecomeKey = center.addObserver(
            forName: NSWindow.didBecomeKeyNotification,
            object: nil,
            queue: .main
        ) { [weak self] note in
            // Extract the window pointer outside the @MainActor Task —
            // capturing the whole `note` would carry a non-Sendable
            // userInfo dict across the boundary, which Swift 6
            // diagnoses as a data-race risk.
            let window = note.object as? NSWindow
            Task { @MainActor in
                guard let self else { return }
                self.applyActivationPolicyForCurrentWindows()
                if let window {
                    Self.placeDashboardWindow(window)
                }
            }
        }
        for name in [NSWindow.didMoveNotification, NSWindow.didResizeNotification] {
            // lint:allow main-queue-observer NSWindow posts these on main
            let observer = center.addObserver(forName: name, object: nil, queue: .main) { note in
                let window = note.object as? NSWindow
                Task { @MainActor in
                    guard let window else { return }
                    MainWindowPlacement.record(window)
                }
            }
            windowObservers.append(observer)
        }
        let willClose = center.addObserver(
            forName: NSWindow.willCloseNotification,
            object: nil,
            queue: .main
        ) { [weak self] note in
            let window = note.object as? NSWindow
            // willClose fires before the window leaves NSApp.windows,
            // so dispatching on the main queue lets the count reflect
            // post-close state.
            Task { @MainActor in
                self?.applyActivationPolicyForCurrentWindows()
                // A dashboard the user closed should stay closed across a
                // relaunch — only one they left open comes back.
                if let window, MainWindowPlacement.isDashboard(window) {
                    MainWindowPlacement.wasOpen = false
                    MainWindowPlacement.noteHidden(window)
                    AnalyticsUsage.shared.endDashboard()
                }
            }
        }
        // Append, never assign: the visibility and move/resize observers
        // registered above are in this array too, and overwriting it
        // silently dropped them.
        windowObservers.append(contentsOf: [didBecomeKey, willClose])
    }

    /// Put the dashboard where the user left it, and keep it there while
    /// SwiftUI finishes placing it.
    ///
    /// Placement is owned by `MainWindowPlacement`, not AppKit autosave —
    /// see that type for why sharing the mechanism with SwiftUI could not
    /// be made to work, and why the hold is bounded.
    ///
    /// Safe to call for any window: everything below is a no-op unless the
    /// window is actually the dashboard.
    ///
    /// Every observer that can see the dashboard come on screen calls this,
    /// and `noteVisibility` comes first: a window going from not visible to
    /// visible begins a showing, and each showing is placed once (#586). The
    /// occlusion observer is the one that matters for that: it is the only
    /// AppKit signal that fires for a window shown in the background (`open
    /// -g`, `reopenInBackground`, SwiftUI showing it on its own), where no
    /// window becomes key. A swizzled `orderFront` would see the same thing
    /// and break with the next AppKit or SwiftUI change, and `isVisible` is
    /// not documented as key-value observable.
    private static func placeDashboardWindow(_ window: NSWindow) {
        MainWindowPlacement.noteVisibility(
            of: window, trigger: AnalyticsUsage.shared.nextDashboardTrigger)
        MainWindowPlacement.adopt(window)
        MainWindowPlacement.holdPlacement(for: window)
        MainWindowPlacement.rescueIfOffscreen(window)
    }

    /// Watch for displays coming and going.
    ///
    /// Two things go wrong without this. AppKit relocates windows onto the
    /// screens that exist at that instant, and the move observer recorded
    /// the result as the user's parked frame. And a dashboard parked on a
    /// monitor that is asleep at launch has nowhere to be restored to — it
    /// needs putting back once that monitor returns.
    private static func observeDisplayChanges() {
        NotificationCenter.default.addObserver(
            forName: NSApplication.didChangeScreenParametersNotification,
            object: nil,
            queue: .main
        ) { _ in
            // `Task { @MainActor }` rather than `assumeIsolated`, matching the
            // other observers here: the two toolchains in play disagree about
            // the isolation of a notification-observer closure, and this shape
            // compiles the same under both.
            Task { @MainActor in
                MainWindowPlacement.noteDisplayConfigurationChanged()
            }
        }
    }

    /// Summoning the dashboard takes you to it. It does not come to you.
    ///
    /// The window belongs where the user put it — on a display, on a Space.
    /// Both mechanisms that used to override that are gone:
    /// `reposition(_:onto:)` moved it to whichever display the cursor was
    /// on, and `.moveToActiveSpace` moved it to whichever Space you were
    /// looking at. Each was a deliberate choice (#37 and the menu-bar
    /// rework) made before Pacer remembered a parked frame at all;
    /// together they meant a window kept on a second monitor could not
    /// stay there.
    ///
    /// Without `.moveToActiveSpace`, AppKit's documented default is the
    /// behaviour we now want — ordering the window front switches you to
    /// the Space it is on — so the primary path asks for nothing special.
    ///
    /// **The safety net.** That switch is also subject to a system
    /// preference: Desktop & Dock → Mission Control → "When switching to
    /// an application, switch to a Space with open windows for the
    /// application" (`AppleSpacesSwitchOnActivate`, off on at least one
    /// machine that runs this). With it off macOS may decline to follow
    /// the window, and the failure mode is the worst one available — you
    /// click the menu bar and nothing appears to happen. So check, and if
    /// the window is still somewhere you cannot see, bring it over rather
    /// than leave you staring at nothing.
    ///
    /// A window on a display with only one Space is always on the active
    /// Space, so none of this fires for that case.
    private static func revealAcrossSpaces(_ window: NSWindow) {
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.4) {
            MainActor.assumeIsolated {
                guard window.isVisible, !window.isOnActiveSpace else { return }
                Log.write(
                    "Placement",
                    "summon: macOS did not follow the window to its Space — bringing it over")
                // `.insert` rather than assign, preserving the defaults
                // AppKit/SwiftUI already set — most importantly `.managed`,
                // which is what lets the window take part in Mission Control
                // and Stage Manager normally.
                window.collectionBehavior.insert(.moveToActiveSpace)
                window.makeKeyAndOrderFront(nil)
                // Scoped to this gesture. `.moveToActiveSpace` is a property
                // of the *window*, not of the gesture, so leaving it on means
                // the window follows you every time it is shown — including
                // on the relaunch after an install, which is nobody's intent.
                // Deferred a turn so removal lands after AppKit has finished
                // the move it was meant to cause.
                DispatchQueue.main.async {
                    window.collectionBehavior.remove(.moveToActiveSpace)
                }
            }
        }
    }


    /// `.regular` when at least one user-visible window is open
    /// (Dock icon shows so user can Cmd+Q, Cmd+Tab back, etc.);
    /// `.accessory` otherwise (Dock icon hides, app keeps running
    /// in the background). Filters out NSPanel and the menu-bar
    /// extra's hosting window so they don't keep the Dock icon
    /// alive.
    func applyActivationPolicyForCurrentWindows() {
        let visibleMainWindows = NSApp.windows.filter { window in
            guard window.isVisible else { return false }
            // Exclude utility/system windows. NSPanel covers most
            // (Settings is hosted in one). The menu-bar extra's
            // window is also non-main and shouldn't keep the Dock
            // icon alive.
            if window is NSPanel { return false }
            if !window.canBecomeMain { return false }
            return true
        }
        let hasVisibleMain = !visibleMainWindows.isEmpty
        let target: NSApplication.ActivationPolicy =
            hasVisibleMain ? .regular : .accessory
        if NSApp.activationPolicy() != target {
            // Promoting `.accessory` → `.regular` **activates us**: AppKit
            // brings an app that has just become regular to the front. That is
            // right when the user asked for a window, and wrong at launch,
            // where the only thing that happened is that we restored the
            // dashboard they had left open. Pacer is a background agent; it
            // must never take the front from what someone is working in.
            //
            // `NSApp.isActive` is the discriminator, and it is reliable because
            // every legitimate path activates *first*: the status-item click
            // and the menu commands call `NSApp.activate()` before a window
            // becomes visible, so by the time this runs we are already
            // frontmost and there is nothing to give back. At launch we are not
            // frontmost — `dev-install.sh` and the reopen path both open us
            // with activation off — so we hand the front back to whoever had
            // it. Captured before the promotion, which changes the answer.
            let weWereActive = NSApp.isActive
            let previousFront = weWereActive
                ? nil : NSWorkspace.shared.frontmostApplication
            NSApp.setActivationPolicy(target)
            if target == .regular, !weWereActive, let previousFront,
               previousFront.processIdentifier != ProcessInfo.processInfo.processIdentifier {
                previousFront.activate()
                Log.write("Placement",
                          "promoted to .regular without taking the front from "
                          + (previousFront.localizedName ?? "the frontmost app"))
            }
        }
        // Publish to the shared visibility monitor too. ScanCoordinator
        // widens its watcher cadence when hidden, and `FreshnessPulse`
        // stops its TimelineView — both keep the always-running app
        // from burning CPU on UI nobody can see.
        PacerWindowVisibility.shared.setMainWindowVisible(hasVisibleMain)
        // A window opened or closed: re-read what the hang reporter's
        // mirror knows (#598).
        AppPresenceTracker.shared.refresh()
    }

    // MARK: - Menu bar (custom NSStatusItem)

    /// Bring up the status item if the user has any chips configured.
    /// Follows the chip list (`MenuBarLabelSettings`) so toggling every
    /// chip off (or back on) adds/removes the icon without a relaunch.
    /// Per-chip reordering and content changes are handled reactively
    /// inside `MenuBarLabel` via `MenuBarLabelSettings` — no rebuild needed.
    private func installMenuBar() {
        rebuildMenuBarForCurrentChips()
        // Only rebuild when the "is the item present at all" answer
        // changes (empty chip list ↔ at least one chip). Every other
        // chip-list change is handled by the SwiftUI label re-render.
        menuBarLastChipsEmpty = currentChipsAreEmpty()
        // Follows the label's own settings (`MenuBarLabelSettings`), which
        // Settings updates directly when it writes them: an off-main read of
        // the store after its notification could, on macOS 15, still find
        // the chips as they were, and the item would have stayed (or stayed
        // gone) until the next write (#505).
        followMenuBarChips()
    }

    private func followMenuBarChips() {
        withObservationTracking {
            _ = MenuBarLabelSettings.shared.values.chips
        } onChange: {
            Task { @MainActor [weak self] in
                guard let self else { return }
                let nowEmpty = Self.chipsAreEmpty(MenuBarLabelSettings.shared.values.chips)
                if nowEmpty != self.menuBarLastChipsEmpty {
                    self.menuBarLastChipsEmpty = nowEmpty
                    self.rebuildMenuBarForCurrentChips()
                }
                self.followMenuBarChips()
            }
        }
    }

    /// True when the user has zero chips configured — the status item
    /// should be torn down. `string(forKey:)` returns the registered
    /// default ("icon,five_hour_pct") for a never-set key, so a fresh
    /// install shows the item by default.
    private func currentChipsAreEmpty() -> Bool {
        Self.chipsAreEmpty(MenuBarLabelSettings.shared.values.chips)
    }

    private nonisolated static func chipsAreEmpty(_ raw: String) -> Bool {
        raw.split(separator: ",").isEmpty
    }

    private func rebuildMenuBarForCurrentChips() {
        if currentChipsAreEmpty() {
            teardownMenuBar()
        } else if statusItem == nil {
            buildStatusItem()
        }
    }

    private func buildStatusItem() {
        // Installed only once the store is open (`startStoreServicesIfReady`),
        // so this holds; the hosted views below need the container.
        guard let store = storeLoader.ready else { return }
        // Start with a placeholder width; the host's fittingSize feeds
        // back into NSStatusItem.length once the SwiftUI body has had a
        // chance to lay out. `variableLength` alone *doesn't* size off a
        // custom subview — it measures the button's native image+title,
        // which we never set — so without an explicit length the button
        // collapses to the system-default ~38pt and clips any chips
        // beyond a single icon.
        let item = NSStatusBar.system.statusItem(withLength: 30)
        // A stable autosave name so macOS remembers where the user dragged
        // the item in the menu bar. Without one, macOS 26 (Tahoe) clears the
        // item's saved "Preferred Position" — and Pacer tears the item down
        // and rebuilds it (a fresh NSStatusItem, no autosave identity)
        // whenever the chip list toggles empty/non-empty, which is exactly
        // the kind of churn that loses an unnamed item's position.
        item.autosaveName = "com.ericandrechek.pacer.status"
        guard let button = item.button else {
            return
        }

        // Host MenuBarLabel as a SwiftUI view inside the button, so it
        // redraws on the observable signals it reads. The host is a
        // `SizingHostingView` — a tiny subclass
        // that reports SwiftUI body size changes back via a closure
        // so we can resize the NSStatusItem to fit.
        // The tooltip is set on the button in AppKit, not left to SwiftUI's
        // `.help()` inside the hosted view. On macOS 26+ `.help()` in content
        // hosted in a menu-bar surface produces no tooltip window at all —
        // confirmed by `make verify-tooltip`, which hovered the row and saw
        // nothing appear. `NSView.toolTip` works on every OS Pacer supports,
        // so this is the reliable half and `.help()` is left in place as the
        // declarative statement of intent.
        // Built here, not inline in the view closure below. Written inline the
        // `[weak item]` capture would sit inside a closure that captures `item`
        // strongly anyway, which is exactly the mixed ownership Swift 6.4's
        // ImplicitStrongCapture diagnostic flags. Hoisted, the view closure
        // captures this closure value and never sees `item` at all.
        //
        // Weak because the closure outlives this function: the item owns the
        // button, which owns the hosted view, which retains this. A strong
        // capture would be a cycle.
        let applyToolTip: (String) -> Void = { [weak item] text in
            item?.button?.toolTip = text
        }
        // Not inside `MenuBarKeyedContent`, unlike the dropdown: the label
        // captures nothing at `init` (its reads are keyed on the day and the
        // scope in `body`, PACER-19), so rebuilding it on either would only
        // throw away the values it shows until the new read lands.
        let host = SizingHostingView(
            rootView: AnyView(
                MenuBarLabel(onTooltipChange: applyToolTip)
                    .modelContainer(store.container)
            )
        )
        host.translatesAutoresizingMaskIntoConstraints = false
        button.addSubview(host)
        // Pin host on all four edges so it tracks button bounds — and
        // separately drive the button (via `item.length`) off the
        // host's fittingSize. The two coordinate through the resize
        // callback below, not through AutoLayout.
        NSLayoutConstraint.activate([
            host.leadingAnchor.constraint(equalTo: button.leadingAnchor),
            host.trailingAnchor.constraint(equalTo: button.trailingAnchor),
            host.topAnchor.constraint(equalTo: button.topAnchor),
            host.bottomAnchor.constraint(equalTo: button.bottomAnchor)
        ])
        // Match `item.length` to the SwiftUI content width whenever the
        // hosted body re-lays out (chip-list change, percent text grow,
        // active-model name change). Without this the button stays at
        // its initial length and the second/third/fourth chip clip off
        // the right edge invisibly.
        host.onContentSizeChange = { [weak item] size in
            // Guard against weird zero sizes during early layout; AppKit
            // throws assertion failures when length goes negative.
            let width = max(20, ceil(size.width))
            item?.length = width
        }
        menuBarHostingView = host

        // Attach an NSMenu (not an NSPopover). NSStatusItem handles
        // the click → open and click-elsewhere → close flow itself,
        // gives the button a native "selected" highlight while the
        // menu is open, and participates in menu-bar handoff (clicking
        // another menu-bar item closes ours and opens that one in one
        // motion). The popover variant we used to have did none of
        // these without manual button-highlight management and was a
        // tracking discontinuity vs the rest of the menu bar.
        let menu = buildStatusMenu(store)
        item.menu = menu

        statusItem = item
        statusMenu = menu
    }

    /// The README screenshot run's status item — the app's own, built the
    /// way the running app builds it, over the fixture container. CI only:
    /// see `ScreenshotMode.captureRealMenuBar`.
    func installStatusItemForScreenshots() -> NSStatusItem? {
        if statusItem == nil { buildStatusItem() }
        return statusItem
    }

    private func teardownMenuBar() {
        if let item = statusItem {
            NSStatusBar.system.removeStatusItem(item)
        }
        statusItem = nil
        menuBarHostingView = nil
        statusMenu = nil
        statusMenuContentController = nil
        statusMenuVersionItem = nil
        statusMenuUpdateItem = nil
    }

    /// Build the dropdown menu attached to the status item via
    /// `item.menu`. One custom-view item up top with the SwiftUI pace
    /// + today content, then native NSMenuItems for the standard
    /// actions (Open / Settings / Quit). The action items get real
    /// keyboard shortcuts and the macOS-default menu chrome — the
    /// previous popover footer was a row of SwiftUI buttons that
    /// looked like custom UI in the middle of an otherwise-native
    /// menu-bar interaction.
    private func buildStatusMenu(_ store: StoreLoader.Ready) -> NSMenu {
        let menu = NSMenu()
        // Re-measure the custom content view's height each time the menu opens
        // (see `menuWillOpen`) so dynamically-discovered scoped rows never clip.
        menu.delegate = self
        // Don't validate menu items via responder chain — we hard-wire
        // their `target` so they're always enabled. Without this the
        // pace/today custom-view item disables itself (no action) and
        // looks dim.
        menu.autoenablesItems = false

        // Custom-view item: pace rows + today's totals. NSHostingController
        // is retained on the delegate, so the view stays mounted between
        // opens and follows its read keys while the menu is closed: when the
        // user opens the menu, the numbers are already current. The keys are
        // the gated signals (#428): while every display sleeps they hold, and
        // the wake delivers them before the menu can be opened. It reads
        // nothing on the main thread (#408): its feed reads off it.
        //
        // The feed is made here, outside `MenuBarKeyedContent`, so a rebuild
        // of the view keeps its values, and read once now. The view's own
        // reads are `.task`s, which start when SwiftUI first updates it, and
        // a host that is in no window may not be updated until something its
        // body read changes (a probe of a bare `NSHostingController` ran no
        // `.task` until then). Read here, the first opening after launch
        // finds the values in place rather than "—" for a moment.
        let dropdownFeed = MenuDropdownFeed()
        let contentController = NSHostingController(
            rootView: AnyView(
                MenuBarKeyedContent {
                    MenuStatusContent(feed: dropdownFeed, drawsOnlyWhileOpen: true)
                        .modelContainer(store.container)
                        .environment(\.usageEngine, store.engine)
                        .environment(\.usageEngines, store.engines)
                }
            )
        )
        let container = store.container
        Task { @MainActor in
            await MenuStatusContent.load(dropdownFeed, scope: .shared, from: container)
        }
        // NSMenuItem.view doesn't auto-size — the menu reads the
        // view's frame at attach time. Use the host's fittingSize so
        // the SwiftUI body's intrinsic dimensions drive the layout.
        let fittingSize = contentController.view.fittingSize
        contentController.view.frame = NSRect(
            x: 0, y: 0,
            width: max(280, fittingSize.width),
            height: max(120, fittingSize.height)
        )
        let contentItem = NSMenuItem()
        contentItem.view = contentController.view
        // We don't want this item to highlight on hover — it's
        // informational, not actionable. Leaving `target`/`action`
        // nil makes NSMenu skip it during keyboard navigation as
        // well, which is the right semantics.
        menu.addItem(contentItem)
        statusMenuContentController = contentController

        menu.addItem(NSMenuItem.separator())

        let openItem = NSMenuItem(
            title: "Open Pacer",
            action: #selector(menuOpenMainWindow),
            keyEquivalent: ""
        )
        openItem.target = self
        menu.addItem(openItem)

        let settingsItem = NSMenuItem(
            title: "Settings…",
            action: #selector(menuOpenSettings),
            keyEquivalent: ","
        )
        settingsItem.target = self
        menu.addItem(settingsItem)

        // Where people are when something goes wrong, or have an idea: the
        // menu bar, not the Help menu of a window that may not be open
        // (PACER-A).
        let feedbackItem = NSMenuItem(
            title: FeedbackCopy.menuItem,
            action: #selector(menuSendFeedback),
            keyEquivalent: ""
        )
        feedbackItem.target = self
        menu.addItem(feedbackItem)

        menu.addItem(NSMenuItem.separator())

        // Which Pacer this is, in plain sight: a disabled line, the way menu
        // items that state a fact are drawn. Titles are set in `menuWillOpen`.
        let versionItem = NSMenuItem(title: UpdateStatus.shared.version.title, action: nil, keyEquivalent: "")
        versionItem.isEnabled = false
        menu.addItem(versionItem)
        statusMenuVersionItem = versionItem

        // Only while a downloaded update waits to be installed.
        let updateItem = NSMenuItem(title: "", action: #selector(menuInstallUpdate), keyEquivalent: "")
        updateItem.target = self
        updateItem.isHidden = true
        menu.addItem(updateItem)
        statusMenuUpdateItem = updateItem
        refreshStatusMenuUpdateItems()

        let quitItem = NSMenuItem(
            title: "Quit Pacer",
            action: #selector(menuQuit),
            keyEquivalent: "q"
        )
        quitItem.target = self
        menu.addItem(quitItem)

        // No icons on these three, in principle: a deliberate, consistent
        // choice rather than whatever each OS defaults to, matching macOS
        // 27's own default (and this machine). macOS 27 adds
        // `NSMenuItem.preferredImageVisibility` to say that explicitly, but
        // it isn't in the AppKit headers of the SDK CI's `macos-26` runner
        // builds against — confirmed by a compile failure there
        // ("value of type 'NSMenuItem' has no member 'preferredImageVisibility'",
        // 2026-09-24) even though it exists in a newer local Xcode. Skipped
        // rather than worked around, per the SDK check this was gated on.
        // Revisit once CI's default Xcode carries the macOS 27 SDK — until
        // then macOS 26 also has no opt-out and adds its own SF Symbol to
        // `terminate:` (Quit) regardless.

        return menu
    }

    /// The dropdown stops drawing its values until the next opening
    /// (`MenuDropdownDrawing`, #505); its reads keep following the data
    /// meanwhile, and a change of its size is still drawn.
    func menuDidClose(_ menu: NSMenu) {
        StatusMenuOpening.shared.didClose()
        AppPresenceTracker.shared.menu(open: false)
    }

    /// NSMenuDelegate — just before the status menu drops, re-measure the
    /// SwiftUI content item's height. `NSMenuItem.view` is sized once at attach
    /// time (`buildStatusMenu`), so a scoped per-model window discovered *after*
    /// the menu was built would otherwise render into a too-short frame and clip
    /// its lower rows. Re-reading `fittingSize` here keeps the drop-down tall
    /// enough for however many windows are in play: its reads follow every
    /// write while the menu is closed (and the wake's delivery of what every
    /// display slept through, #428), and a closed pass that changes its size
    /// is drawn even though one that only moves a number is not
    /// (`MenuDropdownDrawing`, #505), so the layout measured here has the
    /// current shape whether or not SwiftUI has applied the opening yet.
    func menuWillOpen(_ menu: NSMenu) {
        MainThreadTrail.mark("menu open")
        // A display is on if the menu is opening. Should the wake have been
        // missed, this delivers what every display slept through now, before
        // the opening below re-reads both halves of the dropdown (#428).
        ViewRefreshGate.shared.someoneIsLooking()
        StatusMenuOpening.shared.willOpen()
        // For the hang and stall lines: someone is looking (#598).
        AppPresenceTracker.shared.menu(open: true)
        TelemetryCounters.add("ui.menu.open")
        Analytics.capture(.menubarOpened())
        // The menu is built once; the update can arrive at any time. Read at
        // the open, which is when anyone can see these items.
        refreshStatusMenuUpdateItems()
        guard let view = statusMenuContentController?.view else { return }
        view.layoutSubtreeIfNeeded()
        let fitting = view.fittingSize
        let width = max(280, fitting.width)
        let height = max(120, fitting.height)
        if abs(view.frame.width - width) > 0.5 || abs(view.frame.height - height) > 0.5 {
            view.frame = NSRect(x: 0, y: 0, width: width, height: height)
        }
    }

    /// Ensure the main `Window("Pacer", id: "main")` scene is on
    /// screen and frontmost. Returns `true` if a main window already
    /// existed (and was just brought forward); `false` if the call
    /// had to ask AppKit to materialize it via the reopen flow.
    ///
    /// Callers that want to additionally signal a destination
    /// (status menu's "Settings…") branch on the return value:
    /// when true, post the destination notification directly because
    /// `ContentView` is already subscribed; when false, stash the
    /// destination on `pendingDestination` so the freshly-mounting
    /// `ContentView.onAppear` consumes it.
    @discardableResult
    private func ensureMainWindowVisible() -> Bool {
        TelemetryCounters.add("ui.window.open")
        // `NSApp.activate(ignoringOtherApps:)` was effectively neutered
        // in macOS 14 — third-party apps can no longer pull focus
        // from the foreground app unless the activation was triggered
        // by an explicit user gesture (status-item click, registered
        // global shortcut). The no-arg form is the one Apple says to
        // use now; it respects the "yielded focus" rules and reliably
        // brings us forward when called from one of those gestures.
        // The deprecated form would silently leave the window behind
        // whatever app was previously frontmost.
        NSApp.activate()
        if let window = NSApp.windows.first(where: { MainWindowPlacement.isDashboard($0) }) {
            // The window keeps the display and the Space the user left it
            // on. All this gesture does is put it in front of them — which,
            // for a window on another Space, means taking them to it. See
            // `revealAcrossSpaces`.
            MainWindowPlacement.apply(to: window, reason: "menu-bar open")
            window.deminiaturize(nil)
            window.makeKeyAndOrderFront(nil)
            // Re-assert after ordering front: AppKit can nudge a window as it
            // comes forward, and this is the gesture where being a few points
            // off is most visible.
            MainWindowPlacement.apply(to: window, reason: "menu-bar open")
            Self.revealAcrossSpaces(window)
            return true
        }
        // Cold open: the window doesn't exist yet and materializes
        // asynchronously via the reopen flow below.
        //
        // There is no Space to switch to — a window that does not exist has
        // not been anywhere. macOS creates it on the Space you are on, and
        // `MainWindowPlacement` puts it at the frame you parked, so it opens
        // where you keep it, on the Space you asked from. With no parked
        // frame (a first ever open) the scene's `.defaultPosition(.center)`
        // centres it on the main display, and the first time you move it
        // that becomes home.
        // No window exists. With `LSUIElement=true` and a SwiftUI
        // `Window("Pacer", id: "main")` scene, closing the dashboard
        // tears the window down — the scene is still in memory but no
        // visible NSWindow. Re-opening our own bundle URL triggers
        // AppKit's "this app is already running → call
        // `applicationShouldHandleReopen`" flow, which causes the
        // SwiftUI Window scene to materialize its singleton window
        // again. There's no other AppDelegate-accessible API for this
        // — `openWindow(id:)` only works from inside a SwiftUI view.
        //
        // Not while quitting (#475): opening our own bundle then can start a
        // second Pacer beside this one instead of reopening this one's window.
        guard !TerminationGate.shared.isTerminating else {
            Log.write("Placement", "not reopening the dashboard: quitting")
            return false
        }
        NSWorkspace.shared.open(Bundle.main.bundleURL)
        return false
    }

    @objc private func menuOpenMainWindow() {
        TelemetryCounters.add("ui.menu.item.open_pacer")
        Analytics.capture(.menubarItemClicked(.openPacer))
        AnalyticsUsage.shared.nextDashboardTrigger = .menu
        ensureMainWindowVisible()
    }

    @objc private func menuQuit() {
        Analytics.capture(.menubarItemClicked(.quit))
        // lint:allow terminate-call an NSMenu action, called from event handling
        NSApp.terminate(nil)
    }

    /// Register the global hotkey (⌥⌘P by default) and observe its
    /// press notification. Called once from
    /// `applicationDidFinishLaunching`. Registration is best-effort —
    /// a chord collision with another app leaves Pacer reachable via
    /// the menu bar / Dock but skips the hotkey.
    private func installGlobalHotkey() {
        HotkeyManager.shared.registerDefaultHotkey()
        NotificationCenter.default.addObserver(
            forName: .pacerHotkeyToggleWindow,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            Task { @MainActor in
                self?.toggleMainWindow()
            }
        }
    }

    /// Hotkey behavior: if the main window is already key + frontmost,
    /// hide it. Otherwise bring it forward. Matches the user
    /// expectation for menu-bar app shortcuts (1Password, Raycast,
    /// Bartender all do this).
    private func toggleMainWindow() {
        let mainWindow = NSApp.windows.first { MainWindowPlacement.isDashboard($0) }
        if let window = mainWindow,
           window.isKeyWindow,
           window.isVisible,
           NSApp.isActive {
            window.orderOut(nil)
            MainWindowPlacement.noteHidden(window)
            AnalyticsUsage.shared.endDashboard()
            // Closing the last window flips us back to .accessory
            // via the willCloseNotification observer; nothing else
            // to do here.
            return
        }
        AnalyticsUsage.shared.nextDashboardTrigger = .hotkey
        ensureMainWindowVisible()
    }

    @objc private func menuSendFeedback() {
        TelemetryCounters.add("ui.menu.item.report_problem")
        Analytics.capture(.menubarItemClicked(.reportProblem))
        FeedbackWindow.shared.show(from: .statusMenu)
    }

    /// The version line and the update item, from `UpdateStatus`.
    private func refreshStatusMenuUpdateItems() {
        let status = UpdateStatus.shared
        statusMenuVersionItem?.title = status.version.title
        guard let updateItem = statusMenuUpdateItem else { return }
        let state = status.state
        if let title = UpdateCopy.menuInstallTitle(for: state) {
            updateItem.title = title
            updateItem.isHidden = false
            // Greyed out once the install has started: a second click would
            // call a block that is already running.
            updateItem.isEnabled = !state.isInstalling
        } else {
            updateItem.isHidden = true
        }
    }

    /// "Update to 0.9.5 — Restart": install the held update and relaunch into
    /// it. An NSMenu action, so the relaunch's terminate runs from event
    /// handling (AGENTS.md, real-run bug 6).
    @objc private func menuInstallUpdate() {
        TelemetryCounters.add("ui.menu.item.install_update")
        Analytics.capture(.menubarItemClicked(.installUpdate))
        UpdateStatus.shared.installNow()
    }

    @objc private func menuOpenSettings() {
        TelemetryCounters.add("ui.menu.item.settings")
        Analytics.capture(.menubarItemClicked(.settings))
        AnalyticsUsage.shared.nextDashboardTrigger = .settings
        let wasAlreadyOpen = ensureMainWindowVisible()
        if wasAlreadyOpen {
            // ContentView is already mounted and subscribed via
            // `.onReceive(...pacerOpenSettings)`. Post-and-go.
            NotificationCenter.default.post(name: .pacerOpenSettings, object: nil)
        } else {
            // ContentView is about to mount. Stash the destination
            // so its `.onAppear` lands us on Settings instead of the
            // default Dashboard. Deterministic; no timer required.
            Self.pendingDestination = .settings
        }
    }
}

/// `NSHostingView<AnyView>` subclass that calls a closure when its
/// intrinsic content size changes. Used by the status-item host so
/// `NSStatusItem.length` can track the SwiftUI body's natural width
/// — `variableLength` alone only measures `button.image` + `title`,
/// neither of which we set, so without a manual length the button
/// collapses to a system default and clips chips off the right.
///
/// `intrinsicContentSize` is overridden to fire the callback whenever
/// AppKit asks AutoLayout to re-measure us. That covers the bulk of
/// real changes: chip-list edits, percent text growing from "6%" to
/// "100%", active-model name updates. A few SwiftUI redraws that
/// don't change layout will trigger spurious callbacks too, but
/// `NSStatusItem.length = x` is idempotent, so the over-fire is
/// harmless.
final class SizingHostingView: NSHostingView<AnyView> {
    var onContentSizeChange: ((NSSize) -> Void)?

    private var lastReportedSize: NSSize = .zero

    override var intrinsicContentSize: NSSize {
        // AppKit asks for this as it lays the status item out again after
        // the label changed, the main thread's biggest cost on a sleeping
        // Mac before #428; marked so a stall line can say so.
        MainThreadTrail.mark("status item layout")
        let size = super.intrinsicContentSize
        // SwiftUI sometimes returns `noIntrinsicMetric` (-1) during
        // early layout; skip those — there's nothing useful to size to.
        guard size.width > 0 else { return size }
        if abs(size.width - lastReportedSize.width) > 0.5
            || abs(size.height - lastReportedSize.height) > 0.5 {
            lastReportedSize = size
            // Defer the callback so we don't reenter layout while
            // `intrinsicContentSize` is being computed; AppKit warns
            // loudly when constraints change mid-layout pass.
            let report = onContentSizeChange
            DispatchQueue.main.async { report?(size) }
        }
        return size
    }
}
