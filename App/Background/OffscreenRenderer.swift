import AppKit
import SwiftUI
import PacerCore

/// Realize a SwiftUI view in an off-screen window, let its lifecycle run, and
/// write a PNG.
///
/// Not `ImageRenderer`, whose one pass is over before any view has its answer from
/// the daemon, so that cards come out empty. A real window and a run loop that
/// turns is what fills them.
@MainActor
enum OffscreenRenderer {

    /// Render `content` at `width` (height from its ideal size) and write
    /// `<name>.png` into `ScreenshotMode.outputDirectory`.
    static func render(
        name: String,
        width: CGFloat,
        scheme: ColorScheme,
        @ViewBuilder _ content: () -> some View
    ) async {
        let inner = content()
            .frame(width: width)
            .padding(28)
            // Not `windowBackgroundColor`, which from macOS 26 is what a card is
            // filled with: a card drawn on it has no edge.
            .background(Color(nsColor: .underPageBackgroundColor))
            .preferredColorScheme(scheme)

        let hosting = NSHostingView(rootView: AnyView(inner))
        // Before it is laid out for the first time, not with the window: the labels of a chart's axes
        // keep the colors they began with, and were white on white on a Mac in dark mode.
        hosting.appearance = NSAppearance(named: scheme == .dark ? .darkAqua : .aqua)
        hosting.frame = NSRect(x: 0, y: 0, width: 5000, height: 5000)
        hosting.layoutSubtreeIfNeeded()
        let fit = hosting.fittingSize
        await snapshot(hosting,
                       size: CGSize(width: ceil(fit.width), height: ceil(fit.height)),
                       name: name, scheme: scheme)
    }

    /// Off-screen, never-activated, non-opaque window (so transparency is
    /// preserved), the SwiftUI lifecycle given time to run, then a PNG.
    static func snapshot(
        _ hosting: NSHostingView<AnyView>, size: CGSize, name: String, scheme: ColorScheme
    ) async {
        let window = mount(hosting, size: size, scheme: scheme)

        // For SwiftUI to mount it and ask, and then for the answers. One that
        // waits too short does not fail, it lies: a card without its numbers
        // looks like a fault of the app.
        await settle(seconds: 1.0)
        await awaitLoads(name)
        // Measure again now the page has loaded. The size above was taken at
        // mount, before any card's state arrived; a card that grows when it
        // does (the skill card going from "Checking…" to its full layout)
        // pushed everything below it out of the frame, and the last card of
        // Settings rendered as missing rather than as cut off.
        hosting.layoutSubtreeIfNeeded()
        let loaded = hosting.fittingSize
        if abs(ceil(loaded.height) - size.height) >= 1 {
            let grown = NSSize(width: size.width, height: ceil(loaded.height))
            window.setContentSize(grown)
            hosting.frame = NSRect(origin: .zero, size: grown)
        }
        hosting.layoutSubtreeIfNeeded()
        hosting.displayIfNeeded()
        await settle(seconds: 1.0)

        // Closed, not just ordered out: for as long as the window lives its views
        // keep asking, and the wait for the next page would have to outlast that.
        defer { unmount(window) }
        guard let rep = hosting.bitmapImageRepForCachingDisplay(in: hosting.bounds) else {
            log("⚠️ could not allocate bitmap for \(name)"); return
        }
        hosting.cacheDisplay(in: hosting.bounds, to: rep)
        guard let png = rep.representation(using: .png, properties: [:]) else {
            log("⚠️ could not encode PNG for \(name)"); return
        }
        do {
            try FileManager.default.createDirectory(
                at: ScreenshotMode.outputDirectory, withIntermediateDirectories: true)
            try png.write(to: ScreenshotMode.outputDirectory.appendingPathComponent("\(name).png"))
            log("✓ \(name).png (\(rep.pixelsWide)×\(rep.pixelsHigh))")
        } catch {
            log("⚠️ write failed for \(name): \(error)")
        }
    }

    /// Keeps a view mounted and drawing for `seconds`, for what that costs to be measured.
    static func hold(_ view: some View, width: CGFloat, for seconds: Double) async {
        let hosting = NSHostingView(rootView: AnyView(view.frame(width: width)))
        let window = mount(hosting, size: hosting.fittingSize, scheme: .dark)
        // As large as it is once its cards have their answers, as in `snapshot`: at the size of
        // the page before them, most of what is drawn would be cut off and cost nothing.
        let loading = min(seconds / 4, 5)
        await settle(seconds: loading)
        hosting.layoutSubtreeIfNeeded()
        let loaded = NSSize(width: hosting.frame.width, height: ceil(hosting.fittingSize.height))
        window.setContentSize(loaded)
        hosting.frame = NSRect(origin: .zero, size: loaded)
        await settle(seconds: seconds - loading)
        unmount(window)
    }

    private static func mount(_ hosting: NSHostingView<AnyView>, size: CGSize, scheme: ColorScheme) -> NSWindow {
        hosting.frame = NSRect(origin: .zero, size: size)
        let window = NSWindow(
            contentRect: NSRect(x: -60_000, y: -60_000, width: size.width, height: size.height),
            styleMask: [.borderless], backing: .buffered, defer: false
        )
        window.isReleasedWhenClosed = false
        window.isOpaque = false
        window.backgroundColor = .clear
        window.appearance = NSAppearance(named: scheme == .dark ? .darkAqua : .aqua)
        window.contentView = hosting
        window.orderFrontRegardless()
        return window
    }

    private static func unmount(_ window: NSWindow) {
        window.orderOut(nil)
        window.contentView = nil
        window.close()
    }

    /// Waits for every answer the views asked for (`RenderReadiness`), and ends the
    /// run if one never came: a picture with a placeholder in it would be
    /// committed (#452).
    static func awaitLoads(_ name: String) async {
        let outcome = await RenderReadiness.shared.waitUntilIdle(timeout: .seconds(60), quiet: .milliseconds(500))
        guard case .timedOut(let pending) = outcome else { return }
        log("✗ \(name): still loading after 60 s: \(pending.joined(separator: ", ")). Not capturing a placeholder.")
        exit(4)
    }

    static func settle(seconds: Double) async {
        try? await Task.sleep(nanoseconds: UInt64(seconds * 1_000_000_000))
    }

    private static func log(_ message: String) {
        // lint:allow stderr-write diagnostic mode only (never the user's app): its output is the terminal that started the run
        FileHandle.standardError.write(Data("[Pacer render] \(message)\n".utf8))
    }
}
