import AppKit
import SwiftUI

/// SwiftUI shim that installs a window-scoped NSEvent monitor while
/// the modal is on-screen and the navigation stack is non-empty. When
/// the user does a clearly horizontal two-finger trackpad swipe, the
/// monitor pops one level — same motion Safari / Finder column view /
/// Mail use for "go back."
struct SwipeBackGestureHost: NSViewRepresentable {
    var canGoBack: Bool
    var onBack: () -> Void

    func makeNSView(context: Context) -> NSView {
        let view = WindowReportingView(frame: .zero)
        view.onWindowChange = { [weak coordinator = context.coordinator] window in
            coordinator?.window = window
        }
        context.coordinator.attach()
        return view
    }

    /// Tells the coordinator which window the modal is in, whenever that
    /// changes. `viewDidMoveToWindow` runs on the main thread, so the event
    /// handler can compare windows without touching main-actor API itself.
    private final class WindowReportingView: NSView {
        var onWindowChange: ((NSWindow?) -> Void)?
        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            onWindowChange?(window)
        }
    }

    func updateNSView(_ nsView: NSView, context: Context) {
        context.coordinator.canGoBack = canGoBack
        context.coordinator.onBack = onBack
    }

    static func dismantleNSView(_ nsView: NSView, coordinator: Coordinator) {
        coordinator.detach()
    }

    func makeCoordinator() -> Coordinator {
        Coordinator(canGoBack: canGoBack, onBack: onBack)
    }

    /// Coordinator state. `nonisolated(unsafe)` is correct here:
    /// NSEvent local monitor callbacks fire on the main thread
    /// (Cocoa guarantee) and `updateNSView` is `@MainActor`, so
    /// every mutation happens serialized on main — the compiler just
    /// can't prove that across the `(NSEvent) -> NSEvent?` callback
    /// boundary. The `unsafe` opts us out of Swift 6's strict-
    /// concurrency check without forcing us to introduce a
    /// MainActor hop that the AppKit runtime would have served
    /// synchronously anyway.
    final class Coordinator {
        nonisolated(unsafe) var canGoBack: Bool
        nonisolated(unsafe) var onBack: () -> Void
        nonisolated(unsafe) private var monitor: Any?
        /// The modal's window. A local monitor sees every window's events, so
        /// this is what keeps the monitor scoped to the modal's own.
        nonisolated(unsafe) weak var window: NSWindow?
        /// Accumulated horizontal delta inside the active gesture
        /// phase. Reset on `.began`, sampled on `.changed`, cleared on
        /// `.ended` / `.cancelled` so two consecutive swipes register
        /// independently.
        nonisolated(unsafe) private var accumulatedX: CGFloat = 0
        /// Whether the current gesture has already triggered. Avoids
        /// repeated pops if the user keeps swiping after the threshold
        /// is crossed.
        nonisolated(unsafe) private var firedInGesture = false

        init(canGoBack: Bool, onBack: @escaping () -> Void) {
            self.canGoBack = canGoBack
            self.onBack = onBack
        }

        func attach() {
            // .scrollWheel covers two-finger trackpad swipes (which
            // surface as precise-delta scroll events) without needing
            // System Settings → Trackpad → "Swipe between pages" set
            // to three-finger.
            monitor = NSEvent.addLocalMonitorForEvents(matching: .scrollWheel) { [weak self] event in
                self?.handle(event: event)
                return event
            }
        }

        func detach() {
            if let monitor {
                NSEvent.removeMonitor(monitor)
            }
            monitor = nil
        }

        deinit { detach() }

        private func handle(event: NSEvent) {
            guard canGoBack else { return }
            // `addLocalMonitorForEvents` sees every window in the app. Only a
            // swipe over this modal's own window may pop it: a horizontal swipe
            // in the menu-bar popover or another Pacer window used to pop the
            // dashboard's open modal too (#163).
            guard let window, event.window === window else { return }
            // Precise deltas are emitted by trackpads and Magic Mouse.
            // A regular wheel mouse (line-by-line scrolling) shouldn't
            // pop the modal on a stray horizontal nudge.
            guard event.hasPreciseScrollingDeltas else { return }

            switch event.phase {
            case .began:
                accumulatedX = 0
                firedInGesture = false
            case .changed:
                if firedInGesture { return }
                accumulatedX += event.scrollingDeltaX
                // Only fire when the gesture is dominantly horizontal —
                // a vertical-leaning swipe inside the content scroll
                // shouldn't accidentally pop the modal. ~50pt
                // accumulated rightward delta matches the "deliberate
                // swipe" feel Safari uses.
                let horizontalDominant =
                    abs(accumulatedX) > abs(event.scrollingDeltaY) * 1.5
                if horizontalDominant && accumulatedX > 50 {
                    firedInGesture = true
                    onBack()
                }
            case .ended, .cancelled:
                accumulatedX = 0
                firedInGesture = false
            default:
                break
            }
        }
    }
}
