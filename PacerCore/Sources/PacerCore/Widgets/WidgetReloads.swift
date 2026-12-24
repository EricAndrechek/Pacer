import Foundation

/// Passes a request for a widget on: the first one at once, so that it is fresh as soon as work
/// begins again, and those that come soon after it as one, when the interval is over.
///
/// Only for kinds that are placed. macOS grants a few dozen reloads an hour, all of them to kinds
/// somebody put on a screen, so a request for any other is an IPC and nothing more (it was 420 or
/// more an hour for six kinds, one of them placed). Which kinds are placed is asked of macOS by the
/// caller (`WidgetCenter.getCurrentConfigurations`) and told here with `setPlaced`. Until macOS has
/// answered, every kind is passed on, as before: an ask that fails must never leave a placed widget
/// without its reloads. A kind placed later draws itself once when macOS puts it up, and the
/// next ask finds it.
@MainActor
public final class WidgetReloads {
    private let interval: (String) -> Duration
    private let send: (String) -> Void
    private var sent: [String: ContinuousClock.Instant] = [:]
    private var waiting: [String: Task<Void, Never>] = [:]
    /// nil until macOS has answered once; while nil, every kind is passed on.
    public private(set) var placed: Set<String>?
    private var askedAt: Date?

    /// How long the placed kinds are trusted before macOS is asked again.
    public nonisolated static let askEvery: TimeInterval = 600

    public init(interval: @escaping (String) -> Duration = WidgetReloads.usual, send: @escaping (String) -> Void) {
        self.interval = interval
        self.send = send
    }

    /// A person who has the dashboard beside a widget expects them to agree within seconds. The
    /// session is what somebody looks at while it runs, and today's bar can lag for a minute.
    public nonisolated static func usual(_ kind: String) -> Duration {
        kind == WidgetKinds.liveSession ? .seconds(15) : .seconds(60)
    }

    /// Whether macOS should be asked which kinds are placed: never asked yet, ten minutes since, or
    /// the widgets' file changed while no kind is known to be placed (one may just have been).
    public func shouldAsk(at now: Date, widgetsChanged: Bool = false) -> Bool {
        guard let askedAt, let placed else { return true }
        if now.timeIntervalSince(askedAt) >= Self.askEvery || now < askedAt { return true }
        return widgetsChanged && placed.isEmpty
    }

    /// What macOS answered. Kinds no longer placed lose their pending request.
    public func setPlaced(_ kinds: some Sequence<String>, at now: Date) {
        let set = Set(kinds)
        placed = set
        askedAt = now
        for kind in waiting.keys where !set.contains(kind) {
            waiting[kind]?.cancel()
            waiting[kind] = nil
        }
    }

    /// Placed, or not known: a kind is dropped only once macOS has said it is not on a screen.
    private func isPlaced(_ kind: String) -> Bool { placed?.contains(kind) ?? true }

    public func request(_ kind: String) {
        guard isPlaced(kind) else { return }
        guard waiting[kind] == nil else { return }
        let left = sent[kind].map { interval(kind) - $0.duration(to: .now) } ?? .zero
        guard left > .zero else { return pass(kind) }
        waiting[kind] = Task { [weak self] in
            try? await Task.sleep(for: left)
            guard !Task.isCancelled, let self else { return }
            waiting[kind] = nil
            if isPlaced(kind) { pass(kind) }
        }
    }

    private func pass(_ kind: String) {
        sent[kind] = .now
        send(kind)
    }
}
