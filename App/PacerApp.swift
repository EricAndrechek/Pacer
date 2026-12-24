import PacerClient
import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

@main
struct PacerApp: App {
    @NSApplicationDelegateAdaptor(PacerAppDelegate.self) private var appDelegate

    /// Sparkle 2.x updater. `init()` starts the on-launch check + 6h
    /// recurrence using the SUFeedURL declared in Info.plist. Owned
    /// here so its lifetime matches the app's, and so the "Check for
    /// Updates…" menu item can bind to its KVO-observable
    /// `canCheckForUpdates` state.
    @StateObject private var updater = PacerUpdater()

    init() {
        // Force overlay-style scrollers process-wide. NSScroller reads
        // `AppleShowScrollBars` via CFPreferences, which gives the
        // app-domain value priority over NSGlobalDomain — so writing
        // it here, before any window/scene materializes, makes every
        // NSScrollView created in this process initialize with
        // `scrollerStyle = .overlay` from the start.
        //
        // Without this, the system pref ("Always" — auto-set when a
        // mouse is connected) made every fresh ScrollView reserve a
        // ~15px legacy gutter on its first layout pass and reflow
        // narrower one frame later, producing the horizontal jiggle
        // on tab switches. Doing it via .background(NSViewRepresentable)
        // was already too late: the NSScrollView had laid out once
        // before our updateNSView could land. Setting the pref pre-
        // scene runs *before* the first NSScrollView exists, so the
        // shift is impossible by construction. Process-local — does
        // not touch the user's global pref or other apps.
        UserDefaults.standard.set("WhenScrolling", forKey: "AppleShowScrollBars")
    }

    @Environment(\.openWindow) private var openWindow

    var body: some Scene {
        let _ = (DashboardWindow.make = { openWindow(id: "main") })
        // `Window` (vs `WindowGroup`) is the singleton-window scene
        // type. With a WindowGroup, every `openWindow(id: "main")`
        // call from the menu bar / Cmd+, / "Settings…" was creating a
        // *new* window that AppKit then merged into the existing
        // window's tab bar — visually ugly, breaks "is the dashboard
        // visible" tracking, and confuses Dock-icon visibility logic.
        // A singleton Window means `openWindow(id:)` reuses the one
        // we already have.
        Window("Pacer", id: "main") {
            ContentView()
                // Hands the placement code this scene's real NSWindow, so
                // it stops having to guess which window is the dashboard.
                .background(WindowRegistrar(wasMade: MainWindowPlacement.register))
        }
        // A diagnostic run is a second process beside the owner's Pacer, and SwiftUI opens this
        // window at launch, exactly over the owner's. Closing it then is a flash on his screen at
        // every render, so it is not opened.
        // The launch that begins with setting up has the other window (below) in its place.
        .defaultLaunchBehavior(MainWindowPlacement.isWantedAtLaunch ? .presented : .suppressed)
        .restorationBehavior(MainWindowPlacement.isWantedAtLaunch ? .automatic : .disabled)
        // First-launch placement. These apply only when AppKit has no
        // autosaved frame to restore (genuinely first ever open or a
        // wiped UserDefaults). Once the user moves or resizes the
        // window, AppKit's frameAutosaveName mechanism takes over and
        // these are ignored — so we're not fighting users who want
        // the window somewhere specific.
        .defaultPosition(.center)
        .defaultSize(width: 1080, height: 720)
        .commands {
            CommandGroup(after: .importExport) {
                Divider()
                ExportCommands()
            }
            // Replace the macOS-standard "Settings…" item that SwiftUI
            // would otherwise create (because there's no `Settings`
            // scene). Instead of opening a separate window, jump to
            // the Settings tab in the main window — the user wanted
            // everything in one place.
            CommandGroup(replacing: .appSettings) {
                Button("Settings…") {
                    DashboardWindow.request.tab = .settings
                    openWindow(id: "main")
                    // `NSApp.activate(ignoringOtherApps:)` was neutered
                    // in macOS 14; the no-arg form is what works for
                    // user-initiated activations like a menu command.
                    NSApp.activate()
                }
                .keyboardShortcut(",", modifiers: .command)
            }
            // Native About panel. SwiftUI's default uses the asset-
            // catalog AppIcon and the bundle's CFBundle*Version
            // strings, which is fine — but we want to inject the
            // PacerLogo image and a custom credits paragraph. Custom
            // options on `orderFrontStandardAboutPanel(options:)` is
            // the macOS-canonical way: a real NSPanel, draggable,
            // dismissable with Cmd-W, the same shape every Mac user
            // knows.
            CommandGroup(replacing: .appInfo) {
                Button("About Pacer") {
                    // Open the custom About window (singleton scene
                    // below). `activate()` brings it forward even from
                    // accessory mode, where no main window is open —
                    // the `ignoringOtherApps:` form was neutered in
                    // macOS 14, so the no-arg call is what works for a
                    // user-initiated menu command.
                    openWindow(id: "about")
                    NSApp.activate()
                }
                // Sparkle's standard "Check for Updates…" item. Lives
                // under the application menu, above "Settings…", which
                // is where every Mac app puts it. The view auto-disables
                // while a check is already in flight, and adds "Update to …
                // — Restart" above it while an update is offered. A build made
                // from source shows one line here instead (#679).
                CheckForUpdatesView(updater: updater, style: .menu)
            }
            // ⌘1..⌘4 jump between sidebar destinations. Live in
            // `.commands` so they're part of the menu-bar responder
            // chain and reliably fire even when sidebar items don't
            // have keyboard focus.
            CommandGroup(after: .windowArrangement) {
                Divider()
                Button("Dashboard") {
                    DashboardWindow.request.tab = .dashboard
                }
                .keyboardShortcut("1", modifiers: .command)
                Button("History") {
                    DashboardWindow.request.tab = .history
                }
                .keyboardShortcut("2", modifiers: .command)
                Button("Projects") {
                    DashboardWindow.request.tab = .projects
                }
                .keyboardShortcut("3", modifiers: .command)
                Button("Models") {
                    DashboardWindow.request.tab = .models
                }
                .keyboardShortcut("4", modifiers: .command)
                // Settings intentionally has no numbered shortcut here —
                // ⌘, (replaced via CommandGroup .appSettings above)
                // remains the single source of truth, and the sidebar's
                // pinned Settings row is the click target.
                Button("Settings") {
                    DashboardWindow.request.tab = .settings
                }
            }
            // Replace the default Help menu with one that points at
            // something useful. Apple-default "Pacer Help"
            // tries to open a help book that doesn't exist, which
            // shows an error sheet.
            CommandGroup(replacing: .help) {
                Button(FeedbackCopy.menuItem) {
                    FeedbackWindow.shared.show(from: .helpMenu)
                }
                #if DEBUG
                // Development builds only: the end-to-end check of crash and
                // freeze reporting (docs/telemetry-plan.md, "Verification").
                // A crash is sent on the next launch; a freeze of 2 s or more
                // is reported while it happens.
                Button("Crash Pacer (test)") {
                    fatalError("Test crash from Help menu (development build)")
                }
                Button("Freeze for 3 Seconds (test)") {
                    Thread.sleep(forTimeInterval: 3)
                }
                #endif
                Divider()
                Button("Show Database in Finder") {
                    // The engine keeps the store, and says where: no path is written here.
                    Task {
                        do {
                            guard let folder = try await CoreFeed.shared.client.store().folder else {
                                Log.write("Help", "the engine names no data folder")
                                NSSound.beep()
                                return
                            }
                            NSWorkspace.shared.activateFileViewerSelecting([URL(filePath: folder, directoryHint: .isDirectory)])
                        } catch {
                            Log.write("Help", "no data folder: \((error as? PacerClientError)?.whyNoAnswer ?? "no answer")")
                            NSSound.beep()
                        }
                    }
                }
                Button("Open Logs Folder") {
                    let url = FileManager.default.homeDirectoryForCurrentUser
                        .appendingPathComponent("Library/Logs/Pacer")
                    NSWorkspace.shared.open(url)
                }
            }
        }
        // Custom About window. A singleton `Window` (not WindowGroup)
        // so the "About Pacer" menu item reuses one window rather than
        // stacking panels. `.hiddenTitleBar` drops the chrome for a
        // clean centered card; `.contentSize` resizability pins the
        // window to AboutView's intrinsic size (no resize handles on a
        // fixed layout). Replaces the bare `orderFrontStandardAboutPanel`
        // — see AboutView for the rationale.
        Window("About Pacer", id: "about") {
            AboutView(updater: updater)
        }
        .windowStyle(.hiddenTitleBar)
        .windowResizability(.contentSize)
        .defaultPosition(.center)

        // The licence notices, opened by the link in About (#774) and by nothing else.
        Window("Licenses", id: LicensesWindow.id) { LicensesView() }
            .defaultSize(width: 640, height: 600)
            .defaultPosition(.center)
            .defaultLaunchBehavior(.suppressed)
            .restorationBehavior(.disabled)
            .commandsRemoved()

        // At the first launch, and from the banner after "Not Now". Never left open from the last time,
        // and nothing to open it again in the Window menu: it is not for a second time.
        Window("Set Up Pacer", id: SetupWindow.id) {
            SetupWindow().background(WindowRegistrar(wasMade: DashboardWindow.wasMade))
        }
            .windowStyle(.hiddenTitleBar)
            .windowResizability(.contentSize)
            .defaultPosition(.center)
            .defaultLaunchBehavior(SetupWindow.isAtLaunch ? .presented : .suppressed)
            .restorationBehavior(.disabled)
            .commandsRemoved()
    }
}
