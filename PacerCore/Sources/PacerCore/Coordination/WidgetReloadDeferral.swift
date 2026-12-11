import Foundation

/// Widget timeline reload requests, held while every display is asleep or the
/// screen is locked, and sent once per widget kind when that ends (#428, #616).
/// A widget is drawn on the desktop or in Notification Center, and neither
/// shows through the lock screen.
///
/// A reload request only tells WidgetKit "draw this widget again": the
/// extension then reads the shared store in its own process. With every
/// display asleep nothing it draws can be seen, so the request is pure work:
/// one on the main thread here, and a timeline build in the extension that
/// competes for the cores a sleeping Mac already starves (the asleep stall
/// lines' verdicts were mostly "starved"). LiveSession alone asked every 15 s
/// all night.
///
/// **The data never waits, only the "draw again".** Scans and polls keep
/// writing the store on time; on wake each kind that asked while asleep is
/// asked once, through `ViewRefreshGate`'s wake (or unlock) delivery, so the
/// first time anyone can see a widget it is redrawn from current data. While a
/// display is awake with the screen unlocked, or before anyone has said, a
/// request goes straight through,
/// synchronously, exactly as before. A quit while every display sleeps sends
/// what was held (`ViewRefreshGate.deliveredAtQuit`), and requests after it
/// go straight through: the gate delivers nothing else then, and a widget
/// outlives the app, so the last scans' widgets should still be asked for.
@MainActor
public final class WidgetReloadDeferral {
    private let gate: ViewRefreshGate
    private let send: @MainActor (String) -> Void
    /// Kinds asked for and not yet sent, in the order first asked.
    private var pending: [String] = []

    /// `send` is what a request does when it goes through: the app's per-kind
    /// throttle. `gate` is the app's unless a test passes its own.
    public init(gate: ViewRefreshGate? = nil, send: @escaping @MainActor (String) -> Void) {
        self.gate = gate ?? .shared
        self.send = send
    }

    /// Kinds waiting for a display to wake.
    public var held: [String] { pending }

    /// Ask for `kind` to be reloaded: now while anyone could see it, or once
    /// when the gate's hold ends (every display asleep, or the screen locked).
    public func request(_ kind: String) {
        if gate.isTerminating {
            send(kind)
            return
        }
        if !pending.contains(kind) { pending.append(kind) }
        // Every delivery sends everything pending, so the gate keeping only
        // the latest one loses nothing.
        gate.offer(.widgetReload) { [weak self] _ in self?.flush() }
    }

    private func flush() {
        let kinds = pending
        pending = []
        for kind in kinds { send(kind) }
    }
}
