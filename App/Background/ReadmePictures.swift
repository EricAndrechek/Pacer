import AppKit
import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// `make screenshots`: the pictures of the README, on a runner of GitHub's (`docs/screenshots.md`).
///
/// They are of the app's real window and its real menu, with what an engine knows of an invented
/// history. This puts them where `bin/pacer-screenshot-capture.swift` can photograph them. That is
/// another process, so that Pacer itself never needs the permission to record a screen.
///
/// The wall clock stands still while this runs (`ScreenshotClock`), so nothing here waits by it.
@MainActor
enum ReadmePictures {
    /// The window, as somebody could have it.
    private struct Picture {
        var name: String
        var height: CGFloat
        var isDark = false
        var tab: ContentView.Destination
        /// Some are without it, or nobody would see in the README that it can be closed.
        var hasSidebar = false
        /// The collection that the projects are looked through.
        var collection = ""
        var sheet: CollectionsManager?
        /// Only this part of it, by the name that `layoutShiftProbe` gave it.
        var part: String?
    }

    private static var pictures: [Picture] {
        [
            Picture(name: "dashboard", height: 912, tab: .dashboard, hasSidebar: true),
            Picture(name: "dashboard-dark", height: 912, isDark: true, tab: .dashboard, hasSidebar: true),
            Picture(name: "history", height: 892, tab: .history),
            Picture(name: "models", height: 952, tab: .models),
            Picture(name: "projects-collections", height: 952, tab: .projects, hasSidebar: true),
            // One that is made of others, as it says what each of them is of it.
            Picture(name: "projects-collections-scoped", height: 992, tab: .projects, collection: "customers"),
            Picture(name: "scoped-firstclass-dashboard", height: 1100, tab: .dashboard, part: "pace"),
            Picture(name: "scoped-firstclass-dashboard-dark", height: 1100, isDark: true, tab: .dashboard, part: "pace"),
            Picture(name: "collections-manager", height: 952, tab: .projects, hasSidebar: true,
                    sheet: CollectionsManager()),
            Picture(name: "collections-editor", height: 952, tab: .projects, hasSidebar: true,
                    sheet: CollectionsManager(editCollectionID: "writing")),
        ]
    }

    private struct Trouble: Error, CustomStringConvertible {
        let description: String
        init(_ description: String) { self.description = description }
    }

    /// False when one of them is missing: the others are no picture of this Pacer either then.
    static func run(_ statusItem: StatusItem) async -> Bool {
        var isWhole = true
        func take(_ name: String, _ picture: () async throws -> Void) async {
            do {
                try? FileManager.default.removeItem(at: file(name))
                try await picture()
                log("✓ \(name).png")
            } catch {
                isWhole = false
                log("✗ \(name): \(error)")
            }
        }
        do {
            let window = try await begin()
            for picture in pictures { await take(picture.name) { try await photograph(picture, window) } }
            for isDark in [false, true] {
                let name = isDark ? "share-card-dark" : "share-card"
                await take(name) { try await drawShared(isDark: isDark, as: name) }
            }
            // At the end, as the dark one has all of macOS dark.
            try await chooseChips()
            try await withClockOfMenuBar {
                await take("menubar") { try await photographMenu(statusItem, isDark: false, as: "menubar") }
                await take("menubar-dark") { try await photographMenu(statusItem, isDark: true, as: "menubar-dark") }
            }
        } catch {
            isWhole = false
            log("✗ \(error)")
        }
        return isWhole
    }

    private static func begin() async throws -> NSWindow {
        if let problem = ScreenshotClock.problem() { throw Trouble(problem) }
        guard ScreenshotMode.showsWindow else { throw Trouble("only on a runner of GitHub's, by bin/dev-screenshots.sh") }
        while CoreFeed.shared.engine == .unknown { await settle(0.05) }
        guard case .answering = CoreFeed.shared.engine else { throw Trouble("no engine answers at \(CoreFeed.socket)") }
        guard let window = NSApp.windows.first(where: MainWindowPlacement.isDashboard) else {
            throw Trouble("SwiftUI made no window")
        }
        try FileManager.default.createDirectory(at: ScreenshotMode.outputDirectory, withIntermediateDirectories: true)
        window.orderOut(nil)
        return window
    }

    // MARK: - The window

    private static func photograph(_ picture: Picture, _ window: NSWindow) async throws {
        // Of the whole app: what SwiftUI draws in the window follows that, and not the window.
        let appearance = NSAppearance(named: picture.isDark ? .darkAqua : .aqua)
        NSApp.appearance = appearance
        window.appearance = appearance
        let size = CGSize(width: 1280, height: picture.height)
        defer { window.orderOut(nil) }
        try await show(window, size)

        ProjectsPageState.shared.collectionFilter = picture.collection
        // To another tab and back, or it would stand as the last picture left it.
        DashboardWindow.request.tab = picture.tab == .settings ? .dashboard : .settings
        await settle(0.3)
        DashboardWindow.request.tab = picture.tab
        NotificationCenter.default.post(name: .pacerScreenshotSidebar, object: !picture.hasSidebar)
        // SwiftUI gives the window its toolbar and its title as it comes on the screen, but not the
        // first time after a launch. Away and back again it does.
        if window.toolbar == nil {
            window.orderOut(nil)
            await settle(0.3)
            try await show(window, size)
        }
        try await wait(5, "the window got no toolbar") { window.toolbar != nil && window.title != "Pacer" }
        await settle(2)
        await OffscreenRenderer.awaitLoads(picture.name)
        await settle(1)

        let sheet = picture.sheet.map { attach($0, to: window) }
        defer {
            if let sheet {
                window.endSheet(sheet)
                sheet.orderOut(nil)
            }
        }
        if sheet != nil {
            await settle(1.5)  // it slides in
            await OffscreenRenderer.awaitLoads(picture.name)
            await settle(0.5)
        }
        // The window with its sheet. Asked for the sheet, macOS gives the same, squeezed.
        var order = Order(kind: "window", png: file(picture.name))
        order.windowID = window.windowNumber
        order.scale = window.backingScaleFactor
        order.crop = try picture.part.map { part in
            guard let frame = ScreenshotMode.viewFrames[part] else { throw Trouble("no \"\(part)\" in the window") }
            let around = frame.insetBy(dx: -16, dy: -16).intersection(CGRect(origin: .zero, size: window.frame.size)).integral
            return [around.minX, around.minY, around.width, around.height]
        }
        try await carryOut(order, within: 30)
    }

    /// On the display that the helper added, which has two pixels to a point, and in front.
    private static func show(_ window: NSWindow, _ size: CGSize) async throws {
        let number = try String(contentsOf: try captureDirectory.appending(path: "display"), encoding: .utf8)
        let key = NSDeviceDescriptionKey("NSScreenNumber")
        guard let screen = NSScreen.screens.first(where: { ($0.deviceDescription[key] as? Int) == Int(number) }) else {
            throw Trouble("display \(number) is not there")
        }
        window.setFrame(NSRect(x: screen.frame.minX + 60, y: screen.frame.maxY - size.height - 60,
                               width: size.width, height: size.height), display: true)
        NSApp.activate(ignoringOtherApps: true)
        // Both: right after the launch the second alone left it off the screen.
        window.orderFrontRegardless()
        window.makeKeyAndOrderFront(nil)
        await settle(0.3)
        if !window.isKeyWindow {
            NSApp.activate(ignoringOtherApps: true)
            window.makeKeyAndOrderFront(nil)
        }
        guard window.isVisible else { throw Trouble("the window did not come up") }
    }

    /// As SwiftUI's `.sheet` does it, which did not present one here: the window goes away and
    /// comes back without SwiftUI being told.
    private static func attach(_ view: some View, to window: NSWindow) -> NSWindow {
        let sheet = NSWindow(contentViewController: NSHostingController(rootView: view))
        window.beginSheet(sheet)
        return sheet
    }

    // MARK: - The picture that can be shared

    /// Of the week of the first account, with the margin and the shadow that a window has.
    private static func drawShared(isDark: Bool, as name: String) async throws {
        let card = try await PaceCard(CoreFeed.shared.client, scope: nil)
        let week = card.accounts.first?.limits.first { !$0.isScoped && $0.duration == 7 * 86_400 }
        guard let payload = week.flatMap({ PaceSharePayload($0, at: PacerClock.now) }) else {
            throw Trouble("the first account has no week")
        }
        let view = PaceShareCard(payload: payload, scheme: isDark ? .dark : .light)
            .shadow(color: .black.opacity(isDark ? 0.45 : 0.18), radius: 22, x: 0, y: 12)
            .padding(40)
        guard let png = ChartImageRenderer.pngData(for: view, scale: 2) else { throw Trouble("it was not drawn") }
        try png.write(to: file(name))
    }

    // MARK: - The menu

    /// The session, the week and the model with a limit of its own, as the dropdown lists them too.
    private static func chooseChips() async throws {
        let limits = try await ShownLimits(CoreFeed.shared.client, .init(account: nil, pinned: []))
        let fixed = [RateLimitWindowName.fiveHour, RateLimitWindowName.sevenDay]
        let others = limits.windows.map(\.key).filter { !fixed.contains($0) }
        // Drawn, and kept nowhere: the menu bar's settings are the engine's.
        var look = MenuBarLabelSettings.shared.values
        look.chips = MenuBarChipItem.serializeList([.fixed(.icon), .fixed(.fiveHourPct), .fixed(.sevenDayPct)]
            + others.map { .scoped(identity: $0) })
        MenuBarLabelSettings.shared.apply(look)
    }

    /// The clock in the menu bar is macOS's and shows 9:41 for these. Before there is an item in the
    /// bar, and until both are taken: the bar is laid out anew around another time, and an item
    /// that moved was beside its menu (#238).
    private static func withClockOfMenuBar(_ body: () async -> Void) async throws {
        try await carryOut(Order(kind: "clock", pin: true), within: 20)
        await settle(1)
        await body()
        try await carryOut(Order(kind: "clock", pin: false), within: 20)
    }

    private static func photographMenu(_ statusItem: StatusItem, isDark: Bool, as name: String) async throws {
        // The menu bar is as dark as macOS is, whatever the app is.
        if isDark { try await carryOut(Order(kind: "appearance", dark: true), within: 20) }
        NSApp.appearance = NSAppearance(named: isDark ? .darkAqua : .aqua)
        let isFirst = statusItem.item == nil
        statusItem.show()
        guard let item = statusItem.item, let button = item.button, let menu = item.menu else {
            throw Trouble("there is no status item")
        }
        await settle(2)
        await OffscreenRenderer.awaitLoads(name)
        await settle(1)
        if isFirst {
            // It takes the size that it has as it opens, so once without a picture.
            try await whileOpen(menu, of: item) { await OffscreenRenderer.awaitLoads(name) }
            await settle(2)
        }

        // What is in the picture is worked out here, as macOS 26 does not say whose a status item
        // is: the item, the menu that drops from its left edge, and some of the desktop around them.
        guard let bar = button.window, let screen = bar.screen, let first = NSScreen.screens.first else {
            throw Trouble("the status item is on no screen")
        }
        let margin: CGFloat = 20
        let left = max(screen.frame.minX, bar.frame.minX - margin)
        let right = min(screen.frame.maxX, max(bar.frame.maxX, bar.frame.minX + menu.size.width) + margin)
        let height = (screen.frame.maxY - bar.frame.minY) + 12 + menu.size.height + margin
        var order = Order(kind: "menubar", png: file(name))
        order.rect = [left, first.frame.maxY - screen.frame.maxY, right - left, height]
        try await whileOpen(menu, of: item) {
            // What the day has cost is asked for at each opening.
            await OffscreenRenderer.awaitLoads(name)
            try await carryOut(order, within: 25)
        }
    }

    /// The run loop opens it, not this function: a menu keeps its caller until it closes, and this
    /// one is on the main queue. While that was kept, no answer arrived, and the menu had no number
    /// beside "Today".
    private static func whileOpen(_ menu: NSMenu, of item: NSStatusItem, _ body: () async throws -> Void) async throws {
        var isClosed = false
        CFRunLoopPerformBlock(CFRunLoopGetMain(), CFRunLoopMode.defaultMode.rawValue) {
            open(menu, of: item)
            isClosed = true
        }
        CFRunLoopWakeUp(CFRunLoopGetMain())
        do {
            try await wait(10, "the menu did not open") { StatusMenuOpening.shared.isOpen }
            try await body()
        } catch {
            menu.cancelTracking()
            throw error
        }
        menu.cancelTracking()
        try await wait(10, "the menu did not close") { isClosed }
    }

    /// As a click does it: lit, and with the gap that macOS leaves beneath the bar. A click by
    /// program (`performClick`) opened nothing on the runner, and nothing could be opened after it.
    private static func open(_ menu: NSMenu, of item: NSStatusItem) {
        let asIfClicked = NSSelectorFromString("popUpStatusItemMenu:")
        if item.responds(to: asIfClicked) {
            _ = item.perform(asIfClicked, with: menu)
        } else if let button = item.button {
            menu.popUp(positioning: nil, at: NSPoint(x: 0, y: button.bounds.height + 4), in: button)
        }
    }

    // MARK: - The helper

    /// What `bin/pacer-screenshot-capture.swift` reads.
    private struct Order: Encodable {
        var kind: String
        var png: String?
        var windowID: Int?
        var scale: Double?
        /// Points from the top left: of the window, and of the main display.
        var crop: [Double]?
        var rect: [Double]?
        var dark: Bool?
        var pin: Bool?
        var done: String?

        init(kind: String, png: URL? = nil, dark: Bool? = nil, pin: Bool? = nil) {
            (self.kind, self.png, self.dark, self.pin) = (kind, png?.path, dark, pin)
        }
    }

    private struct Outcome {
        let done: URL, failed: URL
        var isThere: Bool { [done, failed].contains { FileManager.default.fileExists(atPath: $0.path) } }

        func check() throws {
            if FileManager.default.fileExists(atPath: done.path) { return }
            throw Trouble((try? String(contentsOf: failed, encoding: .utf8)) ?? "the helper did not answer")
        }
    }

    private static var captureDirectory: URL {
        get throws {
            guard let folder = ScreenshotMode.captureDirectory else { throw Trouble("there is no helper") }
            return folder
        }
    }

    private static func send(_ order: Order) throws -> Outcome {
        let folder = try captureDirectory
        let name = "\(order.kind)-\(UUID().uuidString.prefix(8))"
        let outcome = Outcome(done: folder.appending(path: "\(name).done"), failed: folder.appending(path: "\(name).failed"))
        var order = order
        order.done = outcome.done.path
        // Whole or not at all: the helper looks ten times a second, and read half of one.
        try JSONEncoder().encode(order).write(to: folder.appending(path: "\(name).request"), options: .atomic)
        return outcome
    }

    private static func carryOut(_ order: Order, within seconds: Double) async throws {
        let outcome = try send(order)
        try? await wait(seconds, "") { outcome.isThere }
        try outcome.check()
    }

    // MARK: -

    private static func file(_ name: String) -> URL { ScreenshotMode.outputDirectory.appending(path: "\(name).png") }

    private static func settle(_ seconds: Double) async { await OffscreenRenderer.settle(seconds: seconds) }

    private static func wait(_ seconds: Double, _ trouble: String, until isDone: () -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(seconds)
        while !isDone() {
            guard ContinuousClock.now < deadline else { throw Trouble(trouble) }
            await settle(0.1)
        }
    }

    private static func log(_ message: String) {
        // lint:allow stderr-write diagnostic mode only (never the user's app): its output is the terminal that started the run
        FileHandle.standardError.write(Data("[Pacer pictures] \(message)\n".utf8))
    }
}
