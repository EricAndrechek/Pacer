import Foundation
import Observation
import PacerClient
import PacerCore

/// What the app hears from the daemon: that something changed, and whether it answers at all.
///
/// The one place that does. A view asks with `.reads`, which is told here when to ask again;
/// nothing else in the app listens, posts or counts.
///
/// All of it goes through `ViewRefreshGate`: while every display sleeps or the screen is locked
/// nothing is asked and nothing is drawn, and when somebody can see again each view asks once.
@MainActor
@Observable
public final class CoreFeed {
    public enum Engine: Equatable, Sendable {
        /// Not known yet, for a moment after the app opened.
        case unknown
        /// Nil for one that does not say which it is.
        case answering(EngineBuild?)
        case silent(since: Date)
    }

    /// The app's, at the socket that this computer's daemon has.
    public static let shared = CoreFeed(client: PacerClient(socket: socket))

    /// `PACER_SOCKET` is for a render: of another daemon's numbers, or of none.
    public nonisolated static var socket: String {
        ProcessInfo.processInfo.environment["PACER_SOCKET"] ?? BackgroundAgent.usualSocket.path
    }

    public nonisolated let client: PacerClient

    /// Changes only when it has to be drawn: a daemon that is replaced by an update is away for a
    /// second, and nobody hears of it.
    public private(set) var engine = Engine.unknown

    /// Told once each time a daemon has fallen silent, seen or not: who runs it looks after it then.
    @ObservationIgnored public var whenSilent: (@MainActor () -> Void)?

    @ObservationIgnored private let gate: ViewRefreshGate
    @ObservationIgnored private let patience: Duration
    /// The truth, whether or not anybody can see.
    @ObservationIgnored private var heard = Engine.unknown
    /// What nobody was told yet.
    @ObservationIgnored private(set) var pending: Set<Topic> = []
    @ObservationIgnored private var listeners: [UUID: (topics: Set<Topic>, wake: AsyncStream<Void>.Continuation)] = [:]
    /// Those of the data path, which nothing holds (`changesNow`).
    @ObservationIgnored private var heedless: [UUID: (topics: Set<Topic>, wake: AsyncStream<Void>.Continuation)] = [:]
    @ObservationIgnored private var listening: Task<Void, Never>?
    @ObservationIgnored private var silence: Task<Void, Never>?

    public init(client: PacerClient, gate: ViewRefreshGate = .shared, patience: Duration = .seconds(5)) {
        self.client = client
        self.gate = gate
        self.patience = patience
    }

    /// Listens until the app ends. Again, when it already does, to try a silent daemon at once.
    public func start() {
        listening?.cancel()
        listening = Task { [weak self, client] in
            for await change in client.changes() {
                guard !Task.isCancelled else { return }
                switch change {
                case .connected:
                    let about = try? await client.about()
                    self?.hear(.answering(about.map(EngineBuild.init)))
                case .changed(let topics):
                    self?.changed(topics)
                case .away:
                    self?.away()
                }
            }
        }
    }

    public func stop() {
        listening?.cancel()
        silence?.cancel()
    }

    /// Yields once right now, and whenever answers about `topics` can be others, until `wake` ends.
    func tell(_ wake: AsyncStream<Void>.Continuation, of topics: Set<Topic>) {
        let id = UUID()
        listeners[id] = (topics, wake)
        wake.onTermination = { [weak self] _ in
            Task { @MainActor in self?.listeners[id] = nil }
        }
        wake.yield()
    }

    /// The same for what draws nothing by itself. A view has `.reads`.
    public func changes(of topics: Set<Topic>) -> AsyncStream<Void> {
        let (wakes, wake) = AsyncStream.makeStream(of: Void.self, bufferingPolicy: .bufferingNewest(1))
        tell(wake, of: topics)
        return wakes
    }

    /// For the data path, which must not wait for somebody to see: yields once now, whenever answers
    /// about `topics` can be others, and each time a daemon answers again, also while every display
    /// sleeps or the screen is locked. What a switch of Privacy says is read through this.
    public func changesNow(of topics: Set<Topic>) -> AsyncStream<Void> {
        let (wakes, wake) = AsyncStream.makeStream(of: Void.self, bufferingPolicy: .bufferingNewest(1))
        let id = UUID()
        heedless[id] = (topics, wake)
        wake.onTermination = { [weak self] _ in
            Task { @MainActor in self?.heedless[id] = nil }
        }
        wake.yield()
        return wakes
    }

    /// Returns at once while somebody can see, else when somebody can again.
    func untilSeen() async { await gate.untilAwake() }

    private func changed(_ topics: Set<Topic>) {
        for listener in heedless.values where !listener.topics.isDisjoint(with: topics) {
            listener.wake.yield()
        }
        pending.formUnion(topics)
        publish()
    }

    private func hear(_ engine: Engine) {
        silence?.cancel()
        silence = nil
        // What changed while it was away nobody was told.
        if case .answering = engine { for listener in heedless.values { listener.wake.yield() } }
        heard = engine
        publish()
    }

    private func away() {
        guard silence == nil else { return }
        if case .silent = heard { return }
        let since = Date()
        silence = Task { [weak self, patience] in
            guard (try? await Task.sleep(for: patience)) != nil else { return }
            self?.hear(.silent(since: since))
            self?.whenSilent?()
        }
    }

    private func publish() {
        gate.offer(.changes) { [weak self] in
            guard let self else { return }
            if engine != heard { engine = heard }
            let due = pending
            pending = []
            for listener in listeners.values where !listener.topics.isDisjoint(with: due) {
                listener.wake.yield()
            }
        }
    }
}
