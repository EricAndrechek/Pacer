import Foundation
import Synchronization

/// One answer for each question while nothing it is about changed, however many views ask it.
///
/// Each `.reads` asks for itself, so one `limits` event had `/v1/accounts` asked six times and
/// `/v1/snapshot` four: about 390 questions a minute with the dashboard open, and the daemon a sixth
/// of a core busier while the app drew (measured 2026-12-24). Now the same address is put to the
/// daemon once: who asks while it is on its way waits for that answer, and who asks after it gets
/// its bytes, each decoding them as its own type. `AMinuteOfChangesTests` counts what that saves.
///
/// An answer is kept until
/// - the client's change stream tells of any change, and that before anybody is told of it
///   (`Changes.swift`), so that whoever asks again because of it is answered anew. A question that
///   was on its way then is answered, and not kept;
/// - that stream ends, whatever ended it: the daemon is away or replaced. Without one nothing is
///   kept at all, as nothing would tell of a change, so a client that nobody listens with (a
///   test's) asks every time, as it always did. A shortcut's is `CoreFeed.shared.client`, which the
///   app listens with while it runs: it is answered from the memo like any view, and `catchUp()`
///   empties it, as the daemon answers `/?fresh` before its change stream wakes;
/// - this client changes something (`PUT`, `DELETE`): its own write is in the next answer;
/// - 3 s passed, or the day ended: the clock changes answers too ("how long ago", "today", sessions,
///   burn rates), and no event tells of it. The daemon itself keeps limits for 1 s. What is saved is
///   the burst of readers right after one event, which 3 s still covers. `.reads` asks again when a
///   day ends, and must not be handed yesterday.
///
/// Only answers that `/v1/changes` tells of are kept (`core/docs/api.md`). Not `/`, whose
/// `upToDate`, `port` and `telemetry` move by themselves and whose `?fresh` waits for the daemon to
/// take in what it was told of; not `/v1/store`, which is looked at when asked and asked again each
/// second while a history is read; not `/v1/api-token`.
///
/// It holds bytes, at most `Bounds`: an answer over 256 KB is shared while it is on its way and
/// asked for again after (a week of readings is 0.5 to 1 MB, and two would be all of the room).
final class AnswerMemo: Sendable {
    struct Bounds: Sendable {
        var entries = 32
        var bytes = 2 << 20
        var oneAnswer = 256 << 10
        var keepsFor: Duration = .seconds(3)
    }

    /// What it goes by, set by a test.
    struct Clocks: Sendable {
        /// Goes on while the Mac sleeps, as answers grow old then too.
        var uptime: @Sendable () -> ContinuousClock.Instant = { .now }
        /// For the day of this computer's time zone, which the daemon's days are of.
        var wall: @Sendable () -> Date = { Date() }
        /// Runs as an `empty()` begins: a test takes its time there, to tell an emptying that came
        /// before somebody was told of the change from one that comes after.
        var emptying: @Sendable () -> Void = {}
    }

    /// An answer as it came, to be kept once it was read whole: one that broke off is no JSON, and
    /// would be handed to everybody for as long as it is kept. Of when it was asked for, as it is at least as
    /// new as that: one asked before midnight and answered after is of yesterday, and not kept today.
    struct Landed: Sendable {
        fileprivate let address: String
        fileprivate let body: Data
        fileprivate let generation: UInt64
        fileprivate let at: ContinuousClock.Instant
        fileprivate let day: Date
    }

    /// What is in it now, for a test.
    var count: Int { state.withLock { $0.kept.count } }
    var bytes: Int { state.withLock { $0.bytes } }
    /// Who waits for the answer to `address` that is on its way.
    func waiting(at address: String) -> Int { state.withLock { $0.flights[address]?.members.count ?? 0 } }

    let bounds: Bounds
    private let clocks: Clocks
    private let state = Mutex(State())

    init(bounds: Bounds = Bounds(), clocks: Clocks = Clocks()) {
        self.bounds = bounds
        self.clocks = clocks
    }

    /// The body of the answer to `address`: one kept, one on its way for somebody else, or `ask`'s.
    /// With what to keep once it was read, or nil.
    func body(of address: String,
              _ ask: @escaping @Sendable () async throws -> Data) async throws -> (Data, Landed?) {
        guard Self.isTold(address) else { return (try await ask(), nil) }
        let now = clocks.uptime()
        let day = Self.day(of: clocks.wall())
        let plan = state.withLock { state -> Plan in
            guard state.listening > 0 else { return .ask }
            if let kept = state.kept[address] {
                if now - kept.at <= bounds.keepsFor, kept.day == day {
                    state.tick += 1
                    state.kept[address]?.used = state.tick
                    return .kept(kept.body)
                }
                state.forget(address)
            }
            state.tick += 1
            if let flight = state.flights[address], flight.generation == state.generation, flight.day == day {
                flight.members.insert(state.tick)
                return .wait(flight, member: state.tick)
            }
            let flight = Flight(generation: state.generation, day: day)
            flight.members.insert(state.tick)
            state.flights[address] = flight
            // Not the caller's task: whoever waits for it may go, and the others still want it.
            flight.task = Task { [self] in
                let result: Result<Landed, any Error>
                do {
                    let body = try await ask()
                    result = .success(Landed(address: address, body: body, generation: flight.generation,
                                             at: now, day: day))
                } catch {
                    result = .failure(error)
                }
                land(flight, at: address, result)
            }
            return .wait(flight, member: state.tick)
        }
        switch plan {
        case .ask: return (try await ask(), nil)
        case .kept(let body): return (body, nil)
        case .wait(let flight, let member): return try await wait(for: flight, as: member, at: address)
        }
    }

    /// Kept, if nothing changed since it was asked for.
    func keep(_ landed: Landed) {
        guard landed.body.count <= bounds.oneAnswer else { return }
        state.withLock { state in
            guard state.listening > 0, landed.generation == state.generation, state.kept[landed.address] == nil
            else { return }
            state.tick += 1
            state.kept[landed.address] = Kept(body: landed.body, at: landed.at, day: landed.day, used: state.tick)
            state.bytes += landed.body.count
            while state.kept.count > bounds.entries || state.bytes > bounds.bytes,
                  let least = state.kept.min(by: { $0.value.used < $1.value.used })?.key {
                state.forget(least)
            }
        }
    }

    /// Something changed, or can have: nothing that was asked before is kept, and nothing on its way
    /// is shared with whoever asks from now on.
    func empty() {
        clocks.emptying()
        state.withLock { $0.empty() }
    }

    /// A change stream of this client listens from now on.
    func connected() {
        state.withLock { state in
            state.listening += 1
            state.empty()
        }
    }

    /// And has ended.
    func disconnected() {
        state.withLock { state in
            state.listening = max(state.listening - 1, 0)
            state.empty()
        }
    }

    // MARK: - Inside

    private enum Plan: Sendable {
        case ask
        case kept(Data)
        case wait(Flight, member: UInt64)
    }

    private struct Kept {
        let body: Data
        let at: ContinuousClock.Instant
        let day: Date
        var used: UInt64
    }

    /// One question on its way. Only ever changed under `state`'s lock.
    private final class Flight: @unchecked Sendable {
        let generation: UInt64
        /// Asked for before midnight is not the answer to a reader after it.
        let day: Date
        var task: Task<Void, Never>?
        /// Who waits for it, also those that did not hand in `waiting` yet.
        var members: Set<UInt64> = []
        var waiting: [UInt64: Waiting] = [:]
        var result: Result<Landed, any Error>?

        init(generation: UInt64, day: Date) { (self.generation, self.day) = (generation, day) }
    }

    private struct State {
        /// How many change streams of this client listen.
        var listening = 0
        /// One more with each change: what was asked before one is not kept after it.
        var generation: UInt64 = 0
        var kept: [String: Kept] = [:]
        var bytes = 0
        var flights: [String: Flight] = [:]
        /// For which was used last, and to tell who waits apart.
        var tick: UInt64 = 0

        mutating func forget(_ address: String) {
            if let gone = kept.removeValue(forKey: address) { bytes -= gone.body.count }
        }

        mutating func empty() {
            generation += 1
            kept = [:]
            bytes = 0
            flights = [:]
        }
    }

    private typealias Waiting = CheckedContinuation<Landed, any Error>

    private func wait(for flight: Flight, as member: UInt64, at address: String) async throws -> (Data, Landed?) {
        let landed = try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { (continuation: Waiting) in
                let now = state.withLock { _ -> Result<Landed, any Error>? in
                    // Gone already: cancelled before it got here.
                    guard flight.members.contains(member) else { return .failure(CancellationError()) }
                    if let result = flight.result { return result }
                    flight.waiting[member] = continuation
                    return nil
                }
                if let now { continuation.resume(with: now) }
            }
        } onCancel: {
            let (continuation, unwanted) = state.withLock { state -> (Waiting?, Task<Void, Never>?) in
                guard flight.members.remove(member) != nil else { return (nil, nil) }
                var unwanted: Task<Void, Never>?
                if flight.members.isEmpty, flight.result == nil {
                    // Nobody wants it any more: its connection is ended, and the next one asks anew.
                    unwanted = flight.task
                    if state.flights[address] === flight { state.flights[address] = nil }
                }
                return (flight.waiting.removeValue(forKey: member), unwanted)
            }
            // Outside the lock, as a cancellation runs the handlers of that task on this thread.
            unwanted?.cancel()
            continuation?.resume(throwing: CancellationError())
        }
        return (landed.body, landed)
    }

    private func land(_ flight: Flight, at address: String, _ result: Result<Landed, any Error>) {
        let waiting = state.withLock { state in
            flight.result = result
            if state.flights[address] === flight { state.flights[address] = nil }
            let waiting = Array(flight.waiting.values)
            flight.waiting = [:]
            return waiting
        }
        for continuation in waiting { continuation.resume(with: result) }
    }

    private static func day(of moment: Date) -> Date { Calendar.autoupdatingCurrent.startOfDay(for: moment) }

    /// What `/v1/changes` tells of.
    private static let told: Set<String> = [
        "/v1/snapshot", "/v1/accounts", "/v1/sessions", "/v1/session",
        "/v1/usage", "/v1/usage/compared", "/v1/usage/daily", "/v1/usage/models",
        "/v1/limits", "/v1/limits/forecast", "/v1/limits/forecast/compare", "/v1/limits/cycles",
        "/v1/limits/readings", "/v1/limits/history",
        "/v1/settings", "/v1/projects", "/v1/collections",
    ]

    static func isTold(_ address: String) -> Bool {
        let path = address.prefix { $0 != "?" }
        return told.contains(String(path)) || path.hasPrefix("/v1/settings/")
    }
}
