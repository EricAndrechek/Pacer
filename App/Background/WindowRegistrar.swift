import AppKit
import SwiftUI

/// Says which `NSWindow` a scene got, the moment the scene's content is put into one.
///
/// `MainWindowPlacement` is told of the dashboard's. Everything else in the app
/// identifies the dashboard by guessing —
/// "can become main and isn't a panel" — and that guess is wrong for
/// Settings, the About box, and Sparkle's update alert, each of which
/// then got treated as the window whose position we restore and record.
/// The scene knows the answer for free, so ask it.
///
/// `viewDidMoveToWindow` fires while the window is being built, before it
/// is ordered on screen, which is earlier than any AppKit visibility
/// notification — so the restore can happen before the user sees the
/// window in the wrong place rather than after.
struct WindowRegistrar: NSViewRepresentable {
    let wasMade: @MainActor (NSWindow) -> Void

    func makeNSView(context: Context) -> NSView { RegistrarView(wasMade) }

    func updateNSView(_ nsView: NSView, context: Context) {}

    private final class RegistrarView: NSView {
        private let wasMade: @MainActor (NSWindow) -> Void

        init(_ wasMade: @escaping @MainActor (NSWindow) -> Void) {
            self.wasMade = wasMade
            super.init(frame: .zero)
        }

        @available(*, unavailable)
        required init?(coder: NSCoder) { fatalError("not from a nib") }

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            if let window { wasMade(window) }
        }
    }
}
