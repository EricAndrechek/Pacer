import Foundation
import SwiftData

// The arena models running for real: scored over every user's own history in
// the background, picked by the engine's self-evaluation where they beat its
// curve fits, and drawn live from projections made off the engine actor.
//
// Three parts, none of which runs on the engine actor (a refit already takes
// seconds, and every ask queues behind it):
//
// - `ArenaRecordScorer` back-computes each arena model over the account's
//   completed cycles, at the engine's cuts and graded by the value the app
//   shows (`displayedAtReset`), into the same `EngineEvalOutcome` rows the
//   engine's own methods are scored into. Cheap models first over the whole
//   depth, then the heavy ones (`ArenaModelCosts`); newest cycles first,
//   within a CPU budget (`ArenaCPUBudget`), on one worker thread or, sped up,
//   several (`ArenaScoringCrew`), resumable: it skips every key already
//   stored.
// - `ArenaLiveForecaster` makes the live projections the engine can draw
//   (the pick, and the few the compare sheet lists), into `ArenaLiveCache`.
// - `ArenaRuntime` holds both, the shared history, the CPU budget they share
//   and the engine's view of it all (`ArenaEngineLink`).
//
// Each runs on a serial dispatch queue of its own (a custom actor executor),
// not on Swift's shared cooperative pool: their work is long, synchronous and
// paced by sleeping the thread, which on a pool thread would take a thread
// the rest of the app's tasks need. The scorer's and the history's queues are
// background QoS (the lowest CPU and I/O tier macOS has; utility in a test
// process, which waits on them: `BackgroundQoS`), the live forecaster's
// utility. The scorer's forecasts run on its worker threads; its queue only
// reads, plans and saves.

/// What an engine needs from the runtime. A value: the engine reads the
/// roster and cache synchronously and never awaits the runtime.
public struct ArenaEngineLink: Sendable {
    public let roster: ArenaRoster
    public let cache: ArenaLiveCache
    /// How many ranked models after the pick a window draws by default, best
    /// first (`MeterModelBoard.Row.drawnByDefault`). Each arena model among
    /// them is a live projection per refit; the engine's own methods are
    /// drawn from the fit and cost nothing.
    public let compareLimit: Int
    /// Whether every pinned weight a model (and its children) needs is on
    /// this Mac: one that can't run is not ranked, and shows as downloading.
    public let weightsPresent: @Sendable (ArenaModelSpec) -> Bool
    /// Whether the grader has finished a pass over an account's whole depth
    /// under the current grading and inputs (`ArenaScoringProgressBoard`).
    public let gradedThrough: @Sendable (String) -> Bool
    /// Where the grader is with an account (`ArenaScoringProgressBoard`).
    public let progress: @Sendable (String) -> ArenaScoringProgress?
    /// What the budget gives the scorer now: which measured pace the board's
    /// time left is made from (`ArenaScoringProgress.eta`).
    public let rate: @Sendable () -> ArenaScoringProgress.Rate
    /// Ask for live projections. Returns at once; they land in `cache`.
    public let requestLive: @Sendable ([ArenaLiveRequest]) -> Void
    /// Make one request's projections now, at the live lane's priority, and
    /// return once they are in `cache` (or their failures are): the compare
    /// sheet's "draw this model" (`ArenaLiveForecaster.makeNow`). Nil: none
    /// can be made on demand.
    public let makeLive: (@Sendable (ArenaLiveRequest) async -> Void)?

    public init(roster: ArenaRoster, cache: ArenaLiveCache, compareLimit: Int = 4,
                weightsPresent: @escaping @Sendable (ArenaModelSpec) -> Bool = { _ in true },
                gradedThrough: @escaping @Sendable (String) -> Bool = { _ in false },
                progress: @escaping @Sendable (String) -> ArenaScoringProgress? = { _ in nil },
                rate: @escaping @Sendable () -> ArenaScoringProgress.Rate = { .share },
                requestLive: @escaping @Sendable ([ArenaLiveRequest]) -> Void,
                makeLive: (@Sendable (ArenaLiveRequest) async -> Void)? = nil) {
        self.roster = roster; self.cache = cache; self.compareLimit = compareLimit; self.requestLive = requestLive
        self.weightsPresent = weightsPresent; self.gradedThrough = gradedThrough; self.progress = progress
        self.rate = rate
        self.makeLive = makeLive
    }
}

/// One window's live projections to make.
public struct ArenaLiveRequest: Sendable, Hashable {
    public let binding: ArenaWindowBinding
    public let resetsAt: Date
    /// The newest reading the engine fitted on: a projection made after it
    /// is current.
    public let latestReadingAt: Date
    public let models: [String]
    /// Cut the history here rather than at the newest it holds: an on-demand
    /// projection is drawn beside the fit's lines, and the cache serves it
    /// only to a cycle whose `now` is near its cut (`ArenaLiveCache.maxAge`).
    /// Never later than the history.
    public let cutAt: Date?

    public init(binding: ArenaWindowBinding, resetsAt: Date, latestReadingAt: Date, models: [String],
                cutAt: Date? = nil) {
        self.binding = binding; self.resetsAt = resetsAt; self.latestReadingAt = latestReadingAt; self.models = models
        self.cutAt = cutAt
    }
}

/// A flag checked between models and inside them (`ArenaServices.isCancelled`).
final class ArenaCancelFlag: @unchecked Sendable {
    private let lock = NSLock()
    private var value = false
    var isSet: Bool { lock.lock(); defer { lock.unlock() }; return value }
    func set(_ v: Bool) { lock.lock(); value = v; lock.unlock() }
    /// Read and clear (a one-shot request, like memory relief).
    func take() -> Bool { lock.lock(); defer { value = false; lock.unlock() }; return value }
}

/// Whether the live lane's current model is urgent: its checkpoints
/// (`ArenaServices.isCancelled`) read it. The window's pick is; the models
/// drawn beside it for comparison are not (`ArenaLiveForecaster.drain`).
final class ArenaLaneUrgency: @unchecked Sendable {
    private let lock = NSLock()
    private var value = true
    var isUrgent: Bool { lock.lock(); defer { lock.unlock() }; return value }
    func set(_ v: Bool) { lock.lock(); value = v; lock.unlock() }
}

/// Drops what the arena keeps that can be made again when macOS reports
/// memory pressure (`MemoryPressure`): the runners' forecast memos (up to 24 MB
/// in a pass, 16 MB an account live), the calibration layer's network cache and
/// the networks' kept scratch buffers (`FMScratch`).
/// On a Mac short of memory those pages were what got compressed and swapped,
/// and touching them again is a page-in on whatever thread asks.
final class ArenaMemoryRelief: @unchecked Sendable {
    private let pressure: MemoryPressure
    private var listener: UUID?

    init(pressure: MemoryPressure, live: ArenaLiveForecaster, memo: ArenaForecastMemo) {
        self.pressure = pressure
        listener = pressure.listen { level in
            guard level > .normal else { return }
            FMCalCutCache.shared.removeAll()
            FMScratch.release()
            FMSeries.storeSeriesCache.removeAll()
            memo.removeAll()
            Task.detached(priority: .utility) {
                await live.dropRunners()
                MemoryHygiene.relieve()
                Log.write("Arena", "memory pressure (\(level.name)): dropped forecast memos and caches")
            }
        }
    }

    deinit { if let listener { pressure.unlisten(listener) } }
}

/// Models log through the runner, and during a backfill a model is asked
/// thousands of times: the calibration layer writes two lines a forecast,
/// each with its own numbers. A model's first few lines are written, then
/// one saying the rest are not, once per process.
final class ArenaLogGate: @unchecked Sendable {
    static let linesPerModel = 3
    private let lock = NSLock()
    private var counts: [String: Int] = [:]
    func write(_ model: String, _ message: String) {
        lock.lock()
        let n = counts[model, default: 0]
        counts[model] = n + 1
        lock.unlock()
        if n < Self.linesPerModel {
            Log.write("Arena", "\(model): \(message)")
        } else if n == Self.linesPerModel {
            Log.write("Arena", "\(model): further lines not logged")
        }
    }
}

// MARK: - The record scorer

/// Grades the arena models over completed cycles into the engine's record, in
/// the background. See the file header.
///
/// Every model is graded on every completed cycle of a window up to the
/// shared depth (`EngineSelfEval.rlDepth`), at every cut of the current
/// grading (`EngineSelfEval.rlGrading`): the same cuts, depth and rows the
/// engine grades its own methods into. Nothing is pruned: a model that is
/// well behind today is still graded on every cycle, so the cycles since are
/// what can show it winning. The only order is cost (cheap models first,
/// `ArenaModelCosts`) and recency (newest cycles first).
public actor ArenaRecordScorer {

    public struct Config: Sendable {
        /// Share of one core the arena may use, in CPU time, scorer and live
        /// projections together (`ArenaCPUBudget`). A fifth: with the refits,
        /// scans and views on top, the app as a whole stays near a quarter
        /// to a third of one core while a backfill runs.
        public var dutyCycle: Double = 0.2
        /// The share while the Mac is plugged in, cool and idle
        /// (`ArenaBudgetGovernor`): one core. More only by the user's
        /// speed-up (`ArenaWorkerPolicy`).
        public var idleDutyCycle: Double = 1
        /// Whether `ArenaRuntime.start` lets the governor raise the share
        /// to `idleDutyCycle` (the app); off, it stays at `dutyCycle`.
        public var adaptiveBudget = true
        /// New outcomes are saved and handed to the engines in batches, at
        /// most this often (or at `flushOutcomes`), and at the end of a pass:
        /// a save per cycle was hundreds of saves on a first pass, each a
        /// write on the store the scan and the views read, and each batch an
        /// ingest on the engine actor every ask queues behind.
        public var flushInterval: TimeInterval = 60
        public var flushOutcomes = 2000
        /// The most completed cycles graded per window, newest first: the
        /// shared depth every model, the engine's included, is ranked over
        /// (`EngineSelfEval.rlDepth`).
        public var sessionCycleCap = EngineSelfEval.rlDepth(weekly: false)
        public var weeklyCycleCap = EngineSelfEval.rlDepth(weekly: true)
        /// Between passes: one pass scores whatever completed since.
        public var rescanInterval: TimeInterval = 15 * 60
        /// The longest a full read of an account's history waits out memory
        /// pressure before going ahead (`holdReading`).
        public var fullReadWait: TimeInterval = 5 * 60
        /// What an incremental pass reads, as the engine's refit does: the
        /// live tables only, which hold every row of the last
        /// `OAuthPoller.liveWindowDays` (`ArenaHistoryBuilder.readLimits`).
        public var incrementalDays = 32
        /// Whether an account's limit rows were written since a pass last read
        /// them, without a read (`RateLimitWriteCounter.shared` in the app):
        /// an account with nothing written and no cycle due is not read at
        /// all (`quietCheck`). Nil: every pass reads the rows written since
        /// the last instead, a few rows through the index (tests write the
        /// store directly).
        public var limitWrites: RateLimitWriteCounter?
        /// The longest an account goes without a full pass (every cycle in
        /// depth re-planned from the whole history, the archive included),
        /// however quiet it looks: the backstop for a change nothing here
        /// watches. A day, the same ceiling the live history's generations
        /// have (`ArenaHistoryCache.generationCeiling`).
        public var fullPassInterval: TimeInterval = 24 * 3600
        public var grading = EngineSelfEval.rlGrading
        /// What the pass's forecast memo keeps (`ArenaForecastMemo`, in
        /// doubles). One memo serves the whole pass and every worker in it, so
        /// a parent's child backtests, made on a fixed lattice (the calibration
        /// layer's: 24 origins 2 h apart on five-hour windows, 8 h on weekly
        /// ones), are made once and read at every later cut and cycle: a calib
        /// forecast costs 12–25 ms against a filled memo and 86–232 ms against
        /// an empty one. This is the whole bound at one or two workers: 3 M
        /// doubles, 24 MB (`memoLimit` for more).
        public var memoLimitValues = 3_000_000
        /// Cycles a window scores before the next window's turn. A
        /// window's first turn in each phase scores enough for selection
        /// (`EngineSelfEval.rlMinPeriods`), so every window can pick
        /// before any goes deep.
        public var sessionCyclesPerTurn = 4
        public var weeklyCyclesPerTurn = 2
        /// A model whose forecast costs at most this much CPU on this Mac
        /// (`ArenaModelCosts`) is scored in phase 1, over every cycle in
        /// depth, before any heavier one is scored at all.
        public var cheapCostMs = 150.0
        /// Prices for the history's spend; nil: the store's ledger, as the
        /// live meter resolves it (tests and probes pass their own).
        public var pricing: PricingTable.Snapshot?
        /// The pricing and history generations a grade depends on; nil: read
        /// from the store at each pass (`ArenaGradeInputs.read`).
        public var gradeInputs: ArenaGradeInputs?
        public init() {}
    }

    public struct Report: Sendable, Equatable {
        public var cycles = 0
        public var outcomes = 0
        /// Of `outcomes`, grades that replaced one made with older inputs.
        public var regraded = 0
        public var forecasts = 0
        public var declined = 0
        public var busySeconds = 0.0
        /// Busy (wall) seconds, CPU seconds and forecasts per model, for the
        /// log's slowest list.
        public var modelSeconds: [String: Double] = [:]
        public var modelCPUSeconds: [String: Double] = [:]
        public var modelForecasts: [String: Int] = [:]
        /// Cycles visited in each phase (1: the cheap models, 2: the rest).
        public var phaseCycles: [Int: Int] = [:]
        /// Reading the accounts' histories and planning, before any cycle:
        /// what a pass costs a Mac with nothing to catch up. Wall seconds
        /// (budget sleeps included) and the CPU the reading thread used.
        public var readSeconds = 0.0
        public var readCPUSeconds = 0.0
        /// Accounts this pass read nothing of (no rows written, no cycle due),
        /// read only the rows written since the last pass of (no new cycle in
        /// them), and read to grade, full or incremental (`quietCheck`).
        public var accountsQuiet = 0
        public var accountsProbed = 0
        public var accountsRead = 0
        public init() {}
    }

    private let container: ModelContainer
    let roster: ArenaRoster
    private let history: ArenaHistoryCache
    let services: ArenaServices
    private let budget: ArenaCPUBudget
    private let costs: ArenaModelCosts
    /// Every registered model's place in the registry (`DoneKey`).
    private let modelIndex: [String: UInt16]
    private let cancel: ArenaCancelFlag
    /// What the pass's workers remember between them; emptied at the end of
    /// a pass and on memory pressure.
    nonisolated let memo = ArenaForecastMemo()
    /// Wakes the pass while it waits on its workers (`ArenaScoringCrew`).
    private nonisolated let wake = ArenaWakeup()
    /// The pass's worker threads that are running, which a stop raises
    /// (`beginStop`).
    nonisolated let workers = ArenaWorkerThreads()
    let config: Config
    private let calendar: Calendar
    private let landed: @Sendable (_ account: String, _ outcomes: [EngineSelfEval.NewOutcome]) async -> Void
    /// Where each account's pass is, for the compare sheet
    /// (`ArenaScoringProgress`): written at each phase and cycle, read by
    /// anyone without waiting on this actor.
    let progress: ArenaScoringProgressBoard
    /// See the file header.
    private let queue = DispatchSerialQueue(label: "com.ericandrechek.pacer.arena.scorer", qos: BackgroundQoS.queue)
    public nonisolated var unownedExecutor: UnownedSerialExecutor { queue.asUnownedSerialExecutor() }
    /// Outcomes scored but not yet saved (`Config.flushInterval`).
    private var unsaved: [(account: String, surface: String, news: [EngineSelfEval.NewOutcome])] = []
    private var unsavedCount = 0
    private var lastFlush = SuspendingClock.now
    /// (surface, model, cut, period) keys a model declined this process, so a
    /// pass doesn't ask again every fifteen minutes. Relaunch retries them.
    private var declined = Set<String>()
    private var loop: Task<Void, Never>?
    /// What the last completed pass knew of each account (`Watermark`).
    private var watermarks: [String: Watermark] = [:]
    /// Every store read the scorer makes, by kind (tests).
    nonisolated let reads = ArenaStoreReads()

    /// - Parameter services: the weights and log its models use; each worker
    ///   adds the CPU budget's checkpoint to `isCancelled` (`ArenaScoringCrew`).
    init(container: ModelContainer, roster: ArenaRoster, history: ArenaHistoryCache, services: ArenaServices,
         budget: ArenaCPUBudget, costs: ArenaModelCosts = ArenaModelCosts(defaults: nil), cancel: ArenaCancelFlag,
         config: Config = Config(), calendar: Calendar = .pacerGregorian,
         progress: ArenaScoringProgressBoard = ArenaScoringProgressBoard(),
         landed: @escaping @Sendable (String, [EngineSelfEval.NewOutcome]) async -> Void) {
        self.container = container; self.roster = roster; self.history = history; self.services = services
        self.progress = progress
        self.budget = budget; self.costs = costs; self.cancel = cancel; self.config = config; self.calendar = calendar
        self.modelIndex = Dictionary(roster.registry.enumerated().map { ($0.element.name, UInt16($0.offset)) },
                                     uniquingKeysWith: { a, _ in a })
        self.landed = landed
        budget.onWorkersChange { [wake] in wake.signal() }
    }

    /// The generations grades depend on, now.
    private func currentGradeInputs() -> ArenaGradeInputs {
        if let given = config.gradeInputs { return given }
        // Two `ClaudeCodeMeta` rows by their unique key: the one read a pass
        // with nothing new still makes, since new inputs re-grade everything.
        reads.add(.gradeInputs)
        return ArenaGradeInputs.read(container: container)
    }

    /// Each runnable model's grade fingerprint (`ArenaGradeInputs`).
    private func fingerprints(_ inputs: ArenaGradeInputs) -> [String: String] {
        var out: [String: String] = [:]
        for spec in roster.selectable { out[spec.name] = inputs.fingerprint(spec, registry: roster.registryByName) }
        return out
    }

    /// What a full pass is for: the models that can run, how deep, and what
    /// each grade depends on. A change runs a full pass again (so a network
    /// whose weights just arrived, a port whose version moved, or recomputed
    /// prices are graded over the whole depth, not only the recent weeks);
    /// otherwise passes read only the recent weeks.
    func fingerprint(inputs: ArenaGradeInputs) -> String {
        let prints = fingerprints(inputs)
        return "v2|\(config.grading.version)|\(config.sessionCycleCap)/\(config.weeklyCycleCap)|"
            + roster.selectable.filter { Self.weightsPresent($0, roster: roster, services: services) }
                .map { "\($0.name)=\(prints[$0.name] ?? "")" }.sorted().joined(separator: ",")
    }

    // MARK: Loop

    /// Score now, then every `rescanInterval`, until `stop()`. `beforePass`
    /// runs first each time (the runtime fetches any weights still missing).
    func start(accounts: @escaping @Sendable () async -> [String],
               beforePass: @escaping @Sendable () async -> Void = {}) {
        guard loop == nil, !roster.isEmpty, !cancel.isSet else { return }
        loop = Task.detached(priority: BackgroundQoS.priority) { [weak self] in
            while let self, !Task.isCancelled {
                await beforePass()
                let ids = await accounts()
                await self.pass(accounts: ids)
                if await self.isCancelled { return }
                try? await Task.sleep(for: .seconds(self.config.rescanInterval))
            }
        }
    }

    /// The part of a stop that cannot wait: from any thread, without this
    /// actor. Every check from here on finds the stop, every worker runs at
    /// `qos` or above until it leaves (`ArenaWorkerThreads`), and the pass
    /// wakes to save what is back. Returns how many workers it raised.
    @discardableResult
    nonisolated func beginStop(hurryingTo qos: qos_class_t) -> Int {
        cancel.set(true)
        let raised = workers.hurry(to: qos)
        wake.signal()
        return raised
    }

    func stop() async {
        cancel.set(true)
        wake.signal()
        loop?.cancel()
        await loop?.value
        loop = nil
    }

    var isCancelled: Bool { cancel.isSet }

    // MARK: Pass

    struct Stream {
        let account: String
        let window: WindowSpec
        let binding: ArenaWindowBinding
        /// Every model the window can run, all graded on every cycle.
        var models: [ArenaModelSpec]
        /// Each model's grade fingerprint (`ArenaGradeInputs`): a stored
        /// grade with other inputs is missing, and is graded again.
        let inputs: [String: String]
        let store: ArenaHistoryStore
        let surface: String
        /// Every cycle in depth with something still to grade, newest first.
        let cycles: [BurnTrajectory.Cycle]
        /// Completed cycles in depth (`cycles` is those still to grade).
        let depth: Int
        /// The current phase's cycles still to visit, newest first.
        var queue: [BurnTrajectory.Cycle] = []
        /// What is already graded with current inputs, as small integers: a
        /// pass lasts hours on a first launch, and this as strings (every
        /// method, ~90 characters a key) was megabytes a window.
        var existing: Set<DoneKey>
        /// Keys graded with older inputs: a new grade there replaces a row.
        var stale: Set<DoneKey>
        /// The cuts of the cycles in depth that have no grade (#424): inside
        /// a gap in the readings. Done for every model.
        let ungraded: Set<CutKey>
        /// Each cycle's place in `cycles`, by period key.
        let periodIndex: [String: UInt16]
        /// Turns this window has had in the current phase.
        var turns = 0
    }

    /// One (model, cut, cycle) of a window's record, by index: the model in
    /// the registry, the cut in the grading's cuts, the cycle among the
    /// window's completed cycles in depth (`periodIndex`).
    struct DoneKey: Hashable { let model: UInt16; let cut: UInt8; let period: UInt16 }
    /// One cut of one cycle in depth, every model: `DoneKey` without the model.
    struct CutKey: Hashable { let cut: UInt8; let period: UInt16 }

    nonisolated func doneKey(_ s: Stream, _ model: String, cut: Int, period: String) -> DoneKey? {
        guard let m = modelIndex[model], let p = s.periodIndex[period] else { return nil }
        return DoneKey(model: m, cut: UInt8(cut), period: p)
    }

    /// Graded with current inputs, or a cut with no grade (`Stream.ungraded`).
    nonisolated func isDone(_ s: Stream, _ model: String, cut: Int, period: String) -> Bool {
        guard let key = doneKey(s, model, cut: cut, period: period) else { return false }
        return s.existing.contains(key) || s.ungraded.contains(CutKey(cut: key.cut, period: key.period))
    }

    /// The two phases of a pass: the cheap models over every cycle in depth,
    /// then the rest (`Config.cheapCostMs`, `ArenaModelCosts`).
    public enum Phase: Int, CaseIterable, Sendable { case cheap = 1, heavy = 2 }

    /// The stream's models this phase scores: in phase 1 the ones whose
    /// forecast costs at most `cheapCostMs` here (re-read every cycle, so a
    /// model timed heavier than its prior moves to phase 2 at once); in
    /// phase 2 every one still missing anything.
    nonisolated func phaseModels(_ s: Stream, _ phase: Phase) -> [ArenaModelSpec] {
        switch phase {
        case .heavy: return s.models
        case .cheap:
            let weekly = s.window.isWeeklyScale
            return s.models.filter { costs.cost($0, weekly: weekly, registry: roster.registryByName) <= config.cheapCostMs }
        }
    }

    /// Whether any of `models` is missing at any cut of `cycle`.
    nonisolated private func needs(_ s: Stream, _ cycle: BurnTrajectory.Cycle, models: [ArenaModelSpec]) -> Bool {
        let period = EngineSelfEval.periodKeyRL(cycle.resetsAt)
        for ci in config.grading.cuts.indices {
            for m in models where !isDone(s, m.name, cut: ci, period: period) { return true }
        }
        return false
    }

    /// What a phase planned for each account when it started: cycles queued
    /// and the models with anything missing in them (`ArenaScoringProgress`).
    struct ProgressPlan {
        var cycles: [String: Int] = [:]
        var models: [String: Set<String>] = [:]
        /// When the last cycle ended (the phase's start before the first),
        /// and the wall time and cycles visited since the phase began at
        /// each of the budget's rates, all accounts: the measured paces the
        /// sheet's estimate is made from (`ArenaScoringProgress.Pace`).
        var mark = SuspendingClock.now
        var spent: [ArenaScoringProgress.Rate: (seconds: Double, cycles: Int)] = [:]

        mutating func visited(_ rate: ArenaScoringProgress.Rate) {
            let now = SuspendingClock.now
            let d = now - mark
            mark = now
            var e = spent[rate] ?? (0, 0)
            e.seconds += Double(d.components.seconds) + Double(d.components.attoseconds) * 1e-18
            e.cycles += 1
            spent[rate] = e
        }

        /// A pause is no part of what the next cycle took.
        mutating func resumed() { mark = SuspendingClock.now }

        var pace: ArenaScoringProgress.Pace {
            .init(seconds: spent.compactMapValues { $0.cycles > 0 ? $0.seconds / Double($0.cycles) : nil })
        }
    }

    /// What the budget gives the scorer now.
    nonisolated var currentRate: ArenaScoringProgress.Rate {
        budget.rate > ArenaCPUBudget.clampRate(config.dutyCycle) ? .cores(max(1, budget.scorerWorkers)) : .share
    }

    /// The models `phase` has something to score for in `cycles`: phase 2
    /// queues every model, but the cheap ones had every cycle in phase 1, so
    /// what it is scoring is the heavy ones. By the stored record only: a
    /// model's declines this process are not counted, so one that declined
    /// stays listed until the phase moves past it.
    nonisolated private func displayModels(_ s: Stream, _ phase: Phase, cycles: [BurnTrajectory.Cycle]) -> Set<String> {
        var models = phaseModels(s, phase)
        if phase == .heavy {
            let cheap = Set(phaseModels(s, .cheap).map(\.name))
            models.removeAll { cheap.contains($0.name) }
        }
        var out = Set<String>()
        for c in cycles {
            let period = EngineSelfEval.periodKeyRL(c.resetsAt)
            for m in models where !out.contains(m.name) {
                if config.grading.cuts.indices.contains(where: { !isDone(s, m.name, cut: $0, period: period) }) {
                    out.insert(m.name)
                }
            }
            if out.count == models.count { break }
        }
        return out
    }

    /// Publish where `account` is in `phase`: its cycles still queued against
    /// those the phase planned, the planned models, each window's depth and
    /// the measured pace. An account done with phase 1 while others are not
    /// shows what phase 2 has for it, which is what it is waiting for.
    nonisolated func publishProgress(_ streams: [Stream], account: String, phase: Phase, plan: ProgressPlan) {
        let mine = streams.filter { $0.account == account }
        let remaining = mine.reduce(0) { $0 + $1.queue.count }
        let depth = Dictionary(mine.map { ($0.window.key, $0.depth) }, uniquingKeysWith: { a, _ in a })
        if remaining > 0 {
            let total = plan.cycles[account] ?? remaining
            progress.set(.init(phase: phase, cyclesDone: max(0, total - remaining), cyclesTotal: total,
                               models: (plan.models[account] ?? []).sorted(), updatedAt: Date(),
                               windowDepth: depth, pace: plan.pace,
                               cyclesAhead: cyclesUntilDone(streams, account: account)),
                         account: account)
            return
        }
        guard phase == .cheap else { progress.set(nil, account: account); return }
        var total = 0
        var models = Set<String>()
        for s in mine {
            let heavy = phaseModels(s, .heavy)
            let ahead = heavy.isEmpty ? [] : s.cycles.filter { needs(s, $0, models: heavy) }
            guard !ahead.isEmpty else { continue }
            total += ahead.count
            models.formUnion(displayModels(s, .heavy, cycles: ahead))
        }
        progress.set(total > 0 ? .init(phase: .heavy, cyclesDone: 0, cyclesTotal: total, models: models.sorted(),
                                       updatedAt: Date(), windowDepth: depth) : nil,
                     account: account)
    }

    /// Cycles the phase grades, every window's, before `account`'s queue is
    /// empty: windows take turns of `CyclesPerTurn`, so the account is done
    /// after as many rounds as its longest queue needs, and every other
    /// window gets those rounds too.
    nonisolated private func cyclesUntilDone(_ streams: [Stream], account: String) -> Int {
        func perTurn(_ s: Stream) -> Int {
            max(1, s.window.isWeeklyScale ? config.weeklyCyclesPerTurn : config.sessionCyclesPerTurn)
        }
        let rounds = streams.filter { $0.account == account }
            .map { ($0.queue.count + perTurn($0) - 1) / perTurn($0) }.max() ?? 0
        return streams.reduce(0) { $0 + min($1.queue.count, rounds * perTurn($1)) }
    }

    /// One pass over `accounts`: a full one (120 days, the first time an
    /// account is seen with this roster and these inputs) or an incremental
    /// one (the recent weeks). Returns what it did.
    @discardableResult
    public func pass(accounts: [String], now: Date = Date()) async -> Report {
        var report = Report()
        guard !roster.isEmpty, !cancel.isSet else { return report }
        // However the pass ends, it has no more work for these accounts, and
        // nothing runs a forecast until the next pass or refit.
        defer {
            progress.clear(accounts: accounts)
            memo.removeAll()
            FMScratch.keepPerNetwork = 1
        }
        // Nothing can run yet (every model waits on a download): no history
        // to read.
        guard roster.selectable.contains(where: { Self.weightsPresent($0, roster: roster, services: services) })
        else { return report }
        memo.limitValues = config.memoLimitValues
        let started = SuspendingClock.now
        var streams: [Stream] = []
        let inputs = currentGradeInputs()
        let fingerprint = self.fingerprint(inputs: inputs)
        let prints = fingerprints(inputs)
        // What "graded through" means from here: a pass under these inputs.
        progress.setCurrentFingerprint(fingerprint)
        // A full pass reads months of history per account before it can plan
        // a single cycle: minutes at the everyday share, during which the
        // sheet had nothing to say. Say that it is reading; an account found
        // to have nothing to grade is cleared as soon as it is read.
        // Incremental passes read a few weeks and say nothing.
        var fullReasons: [String: ReadReason] = [:]
        for account in accounts {
            if let reason = Self.fullPassReason(watermarks[account], fingerprint: fingerprint, now: now,
                                                interval: config.fullPassInterval) {
                fullReasons[account] = reason
            }
        }
        let fullPass = Set(fullReasons.keys)
        for account in accounts where fullPass.contains(account) {
            progress.set(.reading(at: Date()), account: account)
        }
        // What this pass learns of each account, kept only once it completes
        // (a stopped pass leaves the next to read again).
        var marks: [String: Watermark] = [:]
        let cpuAtStart = budget.totals.spent
        for account in accounts {
            let full = fullPass.contains(account)
            let reason: ReadReason
            if let r = fullReasons[account] {
                reason = r
            } else if let mark = watermarks[account] {
                switch quietCheck(account: account, mark: mark, now: now) {
                case .quiet(let next, let probed):
                    marks[account] = next
                    if probed { report.accountsProbed += 1 } else { report.accountsQuiet += 1 }
                    TelemetryCounters.add("arena.grader.skipped")
                    continue
                case .read(let r):
                    reason = r
                }
            } else {
                reason = .first
            }
            report.accountsRead += 1
            TelemetryCounters.add("arena.grader.ran.\(reason.rawValue)")
            reads.ran(reason)
            // Taken before the read: a write that lands while it runs moves
            // the generation past these, and the next pass looks again.
            let writes = config.limitWrites?.generation(of: account)
            let rewrites = config.limitWrites?.historyRewrites
            await holdReading(full: full)
            guard !cancel.isSet else { saveUnsaved(); return report }
            let (mine, read) = await self.streams(account: account, now: now, full: full, fresh: reason != .ceiling,
                                                  prints: prints)
            if mine.isEmpty, full { progress.set(nil, account: account) }
            streams += mine
            marks[account] = Watermark(read: read, fingerprint: fingerprint,
                                       fullAt: full ? now : watermarks[account]?.fullAt ?? now,
                                       writes: writes, rewrites: rewrites)
        }
        let read = SuspendingClock.now - started
        report.readSeconds = Double(read.components.seconds) + Double(read.components.attoseconds) * 1e-18
        report.readCPUSeconds = budget.totals.spent - cpuAtStart
        if !fullPass.isEmpty {
            Log.write("Arena", String(format: "read %d account(s) in %.1f s, %.1f CPU s, on %@", fullPass.count,
                                      report.readSeconds, report.readCPUSeconds, Self.rateText(budget.rate)))
        }
        let depth = streams.reduce(0) { $0 + $1.cycles.count }
        guard depth > 0 else {
            watermarks.merge(marks) { _, new in new }
            progress.setGradedThrough(accounts: accounts, fingerprint: fingerprint)
            return report
        }

        // Phase 1 scores only the models that are cheap on this Mac, over
        // every cycle in depth; phase 2 the rest. Within a phase each window
        // takes its turn, newest cycles first, so every window's selection
        // has something to go on early. One memo serves the whole pass: a
        // parent's child backtests over neighbouring cuts and cycles mostly
        // repeat, and it answers them whichever worker asks.
        var lastLog = SuspendingClock.now
        var planned = 0
        for phase in Phase.allCases {
            for i in streams.indices {
                let models = phaseModels(streams[i], phase)
                streams[i].queue = models.isEmpty ? [] : streams[i].cycles.filter { needs(streams[i], $0, models: models) }
                streams[i].turns = 0
            }
            let queued = streams.reduce(0) { $0 + $1.queue.count }
            guard queued > 0 else { continue }
            planned += queued
            var plan = ProgressPlan()
            for s in streams {
                plan.cycles[s.account, default: 0] += s.queue.count
                plan.models[s.account, default: []].formUnion(displayModels(s, phase, cycles: s.queue))
            }
            for account in Set(streams.map(\.account)) { publishProgress(streams, account: account, phase: phase, plan: plan) }
            let names = Set(streams.flatMap { phaseModels($0, phase).map(\.name) })
            Log.write("Arena", "phase \(phase.rawValue): grading \(queued) cycle(s) over "
                      + "\(streams.filter { !$0.queue.isEmpty }.count) window(s), \(names.count) model(s)"
                      + (phase == .cheap ? String(format: " (≤ %.0f ms a forecast)", config.cheapCostMs) : "")
                      + ", " + Self.rateText(budget.rate))
            let crew = ArenaScoringCrew(scorer: self, phase: phase, streams: streams, declined: declined, plan: plan,
                                        wake: wake, budget: budget, cancel: cancel, threads: workers)
            await run(crew, phase: phase, report: &report, planned: planned, started: started, lastLog: &lastLog)
            (streams, declined) = crew.finish()
            guard !cancel.isSet else {
                saveUnsaved()
                costs.save()
                return report
            }
            log(report, phase: phase, of: planned, since: started, done: true)
        }
        await flush()
        // Every cycle the pass read is graded (declines aside): what it read
        // is what the next pass measures "new" against.
        watermarks.merge(marks) { _, new in new }
        // Every account in the pass has had its whole depth graded under the
        // current grading and inputs (declines aside): the engine may stop
        // waiting on it before switching gradings (`rlGradingInUse`).
        progress.setGradedThrough(accounts: accounts, fingerprint: fingerprint)
        // Nothing runs a network until the next pass or refit: its kept
        // scratch is only memory now (`FMScratch`).
        memo.removeAll()
        FMScratch.release()
        MemoryHygiene.relieve()
        Self.sendPassTelemetry(report)
        return report
    }

    /// `1 core`, `9 cores`, or `20% of a core`, for the log.
    static func rateText(_ rate: Double) -> String {
        rate > 1 ? "\(Int(rate.rounded())) cores" : String(format: "%.0f%% of a core", rate * 100)
    }

    /// What the pass's memo may hold at this many workers: one lattice's worth
    /// while there are one or two, more beyond. Workers on neighbouring cycles
    /// spread over more of it; at eight, four times the limit halved the memo's
    /// misses and took 13% off the CPU and 14% off the wall time, at no higher a
    /// peak footprint (the memo's 72 MB more were forecasts not made again).
    static func memoLimit(_ limit: Int, workers: Int) -> Int { limit * max(1, (workers + 1) / 2) }

    /// Wait, with no thread, before reading an account's history: while the
    /// governor has back-scoring paused, and for a full read (months of turns,
    /// about 267 MB of transient heap on a heavy account) while macOS reports
    /// any pressure, up to `Config.fullReadWait` so a busy Mac still gets one.
    private func holdReading(full: Bool) async {
        let began = SuspendingClock.now
        while !cancel.isSet {
            if budget.scorerWorkers == 0 {
                await wake.wait()
            } else if full, budget.liveLane != .all, SuspendingClock.now - began < .seconds(config.fullReadWait) {
                try? await Task.sleep(for: .seconds(min(5, config.fullReadWait)))
            } else {
                return
            }
        }
    }

    /// One phase, from here on the actor's side of it: keep the crew at the
    /// count the governor sets, take what comes back, and save.
    private func run(_ crew: ArenaScoringCrew, phase: Phase, report: inout Report, planned: Int,
                     started: SuspendingClock.Instant, lastLog: inout SuspendingClock.Instant) async {
        var workers = 0
        var parked = false
        while true {
            // Each network keeps as many scratch workspaces as workers can
            // call it at once: a workspace freed after each call has to fault
            // all its pages in again on the next (`FMScratch`).
            let target = budget.scorerWorkers
            if target != workers {
                if target < workers { FMScratch.keepPerNetwork = max(1, target); FMScratch.release() }
                else { FMScratch.keepPerNetwork = max(1, target) }
                memo.limitValues = Self.memoLimit(config.memoLimitValues, workers: target)
                workers = target
            }
            crew.staff()
            // Asked before the drain: a worker's last handback and its leaving
            // can both land after a drain, and those rows would go unsaved.
            let finished = crew.isFinished
            for back in crew.drain() {
                merge(back.report, into: &report)
                if !back.abandoned {
                    report.cycles += 1
                    report.phaseCycles[phase.rawValue, default: 0] += 1
                }
                if !back.news.isEmpty {
                    report.outcomes += back.news.count
                    unsaved.append((back.account, back.surface, back.news))
                    unsavedCount += back.news.count
                }
                // Per handback, not per drain: how many cycles came back
                // before this actor woke is timing, and what gets saved
                // together, and handed over in what order, must not be.
                if unsavedCount >= config.flushOutcomes, !cancel.isSet { await flush() }
            }
            if cancel.isSet {
                // Stopping: what is back is saved now, not once every worker
                // is. A worker still out may be one the Mac is not running,
                // and a quit does not wait for it for long (#446,
                // `ArenaRuntime.stop`). Saved only: the engines are stopping
                // too, and read the record from the store at the next launch.
                saveUnsaved()
            } else if SuspendingClock.now - lastFlush >= .seconds(config.flushInterval) {
                await flush()
            }
            if SuspendingClock.now - lastLog >= .seconds(120) {
                lastLog = SuspendingClock.now
                log(report, phase: phase, of: planned, since: started)
            }
            if finished { return }
            if target == 0, crew.activeWorkers == 0 {
                // Everything is back. What the workers were holding when the
                // pressure came has only just been returned to its pools.
                if !parked {
                    parked = true
                    await flush()
                    memo.removeAll()
                    FMScratch.release()
                    MemoryHygiene.relieve()
                    Log.write("Arena", "back-scoring paused: low memory")
                }
            } else if parked {
                parked = false
                crew.resumed()
                Log.write("Arena", "back-scoring resumed")
            }
            await wake.wait()
        }
    }

    private func merge(_ r: Report, into total: inout Report) {
        total.outcomes += r.outcomes
        total.regraded += r.regraded
        total.forecasts += r.forecasts
        total.declined += r.declined
        total.busySeconds += r.busySeconds
        total.modelSeconds.merge(r.modelSeconds, uniquingKeysWith: +)
        total.modelCPUSeconds.merge(r.modelCPUSeconds, uniquingKeysWith: +)
        total.modelForecasts.merge(r.modelForecasts, uniquingKeysWith: +)
    }

    /// What one pass reports. A pass that graded nothing sends nothing: every
    /// 15 minutes an incremental pass visits the recent cycles, finds each
    /// model already graded and returns at once. `cycles` counts those visits,
    /// so gating on it sent `arena.pass_seconds` and `arena.cpu_seconds` as 0
    /// on every such pass, and Sentry's distributions were all zeros. Gate on
    /// forecasts actually run.
    struct PassMetrics: Equatable {
        var passSeconds: Double
        var cpuSeconds: Double
        var modelsGraded: Int
        var slowestModel: String?
    }

    static func passMetrics(_ report: Report) -> PassMetrics? {
        guard report.forecasts > 0 else { return nil }
        return PassMetrics(passSeconds: report.busySeconds,
                           cpuSeconds: report.modelCPUSeconds.values.reduce(0, +),
                           modelsGraded: report.modelSeconds.count,
                           slowestModel: report.modelSeconds.max { $0.value < $1.value }?.key)
    }

    private static func sendPassTelemetry(_ report: Report) {
        guard let m = passMetrics(report) else { return }
        var attrs: Telemetry.Attributes = [:]
        if let slowest = m.slowestModel { attrs["slowest_model"] = .string(slowest) }
        Telemetry.distribution("arena.pass_seconds", m.passSeconds, unit: .second, attributes: attrs)
        Telemetry.distribution("arena.cpu_seconds", m.cpuSeconds, unit: .second, attributes: attrs)
        Telemetry.count("arena.models_graded", m.modelsGraded)
    }

    /// Save what is unsaved, then hand each account's share to its engine.
    private func flush() async {
        lastFlush = SuspendingClock.now
        costs.save()
        let batch = saveUnsaved()
        for (account, news) in batch where !news.isEmpty { await landed(account, news) }
    }

    /// Save what is unsaved in one transaction; returns it by account. Also
    /// what a cancelled pass does on its way out (the engines are stopping
    /// with it). A re-grade has the key of the row it replaces, and SwiftData
    /// writes it over that row (`.unique`): the record holds one grade per
    /// (model, cut, cycle), the newest.
    @discardableResult
    private func saveUnsaved() -> [String: [EngineSelfEval.NewOutcome]] {
        guard !unsaved.isEmpty else { return [:] }
        let context = ModelContext(container)
        let now = Date()
        var byAccount: [String: [EngineSelfEval.NewOutcome]] = [:]
        for (account, surface, news) in unsaved {
            for n in news {
                context.insert(EngineEvalOutcome(surface: surface, method: n.method, bucket: n.bucket,
                                                 periodKey: n.periodKey, predicted: n.predicted, truth: n.truth,
                                                 recordedAt: now, inputs: n.inputs, reading: n.reading))
            }
            byAccount[account, default: []] += news
        }
        try? context.save()
        unsaved.removeAll()
        unsavedCount = 0
        return byAccount
    }

    private func log(_ r: Report, phase: Phase, of total: Int, since started: SuspendingClock.Instant,
                     done: Bool = false) {
        let awake = SuspendingClock.now - started
        let cpu = budget.totals
        // The three that cost the most CPU in all, with their CPU per forecast.
        let slowest = r.modelCPUSeconds.sorted { $0.value > $1.value }.prefix(3).map { id, s in
            String(format: "%@ %.0f ms", id, s * 1000 / Double(max(1, r.modelForecasts[id] ?? 1)))
        }.joined(separator: ", ")
        Log.write("Arena", (done ? "phase \(phase.rawValue) done, " : "phase \(phase.rawValue) progress ")
                  + "\(r.cycles)/\(total) cycle(s): +\(r.outcomes) outcome(s) "
                  + (r.regraded > 0 ? "(\(r.regraded) re-graded) " : "")
                  + "from \(r.forecasts) forecast(s), \(r.declined) declined, "
                  + String(format: "busy %.0f s of %.0f s awake; arena cpu %.0f s since launch "
                           + "(%.0f%% of a core), paced %.0f s", r.busySeconds,
                           Double(awake.components.seconds), cpu.spent, budget.averageShare * 100, cpu.slept)
                  + (slowest.isEmpty ? "" : "; slowest: \(slowest)"))
    }

    /// The windows of `account` there is something to grade in, and what the
    /// read showed (`ReadMark`). `fresh`: a full pass builds the history
    /// itself and hands it to the cache (the first pass, or new grade
    /// inputs); otherwise it takes the cache's, which keeps its own
    /// generations (`ArenaHistoryCache`).
    private func streams(account: String, now: Date, full: Bool, fresh: Bool = true,
                         prints: [String: String]) async -> ([Stream], ReadMark) {
        // All of this is the scorer's work, charged to the budget: the reads,
        // the build, segmenting and the record below.
        let budget = self.budget, cancel = self.cancel
        budget.mark()
        let days = full ? ArenaHistoryBuilder.depthDays : config.incrementalDays
        // An incremental pass reads the live tables only, as the engine's
        // refit does: they hold every row of the last 35 days
        // (`ArenaHistoryBuilder.readLimits`).
        let limits = ArenaHistoryBuilder.readLimits(
            container: container, account: account, since: now.addingTimeInterval(-Double(days) * 86400),
            archive: full)
        reads.add(full ? .fullLimits : .limits)
        var read = ReadMark(limits)
        guard limits.count > 0 else { budget.checkpoint(cancelled: { cancel.isSet }); return ([], read) }
        let store: ArenaHistoryStore
        var buildHere = full
        if full, !fresh { buildHere = !(await history.holds(account: account)) }
        if buildHere {
            // Months of turns, priced: the pass's one burst of reading,
            // paced by the budget a day at a time.
            let built = ArenaHistoryBuilder.build(container: container, account: account, now: now, limits: limits,
                                                  pricing: config.pricing,
                                                  pace: { budget.checkpoint(cancelled: { cancel.isSet }) })
            budget.checkpoint(cancelled: { cancel.isSet })
            await history.install(built, account: account)
            store = built.store
        } else {
            budget.checkpoint(cancelled: { cancel.isSet })
            store = await history.store(account: account, now: now)
        }
        reads.add(.history)
        // A suspension may have moved this to another thread.
        budget.mark()
        defer { budget.checkpoint(cancelled: { cancel.isSet }) }
        // The engine's own windows and cycles, from the same rows: what the
        // arena models are graded on is exactly what the curve fits are.
        let f = EngineFeatures.build(now: now, calendar: calendar, daily: [], hourly: [],
                                     rate: limits.rate, lastArrivalAt: nil, scoped: limits.scoped)
        let grading = config.grading
        let cutIndex = Dictionary(grading.cuts.enumerated().map { (grading.bucket($0.element), $0.offset) },
                                  uniquingKeysWith: { a, _ in a })
        var out: [Stream] = []
        for window in f.windows {
            guard let binding = ArenaWindowBinding.make(account: account, window: window),
                  let samples = f.rateLimit[window.key], !samples.isEmpty else { continue }
            let available = roster.specs(for: binding.target).filter { Self.weightsPresent($0, roster: roster, services: services) }
            guard !available.isEmpty else { continue }
            let (_, cycles) = BurnTrajectory.segment(samples: samples, duration: window.duration, now: now)
            // A cycle another has followed but whose reset is still ahead
            // (an early reset) is graded once it passes: the next pass looks
            // then, whatever else is quiet.
            if let soonest = cycles.lazy.filter({ $0.resetsAt > now }).map(\.resetsAt).min() {
                read.due = min(read.due ?? soonest, soonest)
            }
            let cap = window.isWeeklyScale ? config.weeklyCycleCap : config.sessionCycleCap
            // The cycles with a grade (#424): one whose readings show none
            // of the cuts has nothing to grade, so it does not take one of
            // the depth's places. The engine's record has no row for it
            // either, and its depth counts only cycles with rows.
            let completed = Array(cycles.filter { $0.resetsAt <= now }.sorted { $0.resetsAt > $1.resetsAt }
                .lazy.compactMap { c -> (cycle: BurnTrajectory.Cycle, cuts: Set<Double>)? in
                    let cuts = c.gradedCuts(grading.cuts)
                    return cuts.isEmpty ? nil : (c, Set(cuts))
                }
                .prefix(cap))
            let surface = EngineScope.account(account).qualify(EngineSelfEval.rlSurface(window.key))
            var periodIndex: [String: UInt16] = [:]
            // The cuts of each cycle in depth its readings do not show: never
            // graded, so done (`isDone`).
            var ungraded = Set<CutKey>()
            for (i, c) in completed.enumerated() {
                periodIndex[EngineSelfEval.periodKeyRL(c.cycle.resetsAt)] = UInt16(i)
                for (ci, cf) in grading.cuts.enumerated() where !c.cuts.contains(cf) {
                    ungraded.insert(CutKey(cut: UInt8(ci), period: UInt16(i)))
                }
            }
            let arenaNames = Set(available.map(\.name))
            // Only this grading's rows of the models that can run matter:
            // what is graded, and with which inputs.
            var existing = Set<DoneKey>(), stale = Set<DoneKey>()
            if !periodIndex.isEmpty { reads.add(.record) }
            for r in storedRecords(surface: surface, periods: Array(periodIndex.keys)) where arenaNames.contains(r.method) {
                guard let m = modelIndex[r.method], let c = cutIndex[r.bucket], let p = periodIndex[r.periodKey]
                else { continue }
                let key = DoneKey(model: m, cut: UInt8(c), period: p)
                if r.inputs == prints[r.method] { existing.insert(key) } else { stale.insert(key) }
            }
            if !stale.isEmpty {
                Log.write("Arena", "\(window.key) …\(account.suffix(4)): \(stale.count) grade(s) made with older "
                          + "inputs, grading again")
            }
            let todo = completed.map(\.cycle).filter { c in
                guard let p = periodIndex[EngineSelfEval.periodKeyRL(c.resetsAt)] else { return false }
                for m in available {
                    guard let mi = modelIndex[m.name] else { continue }
                    for ci in grading.cuts.indices
                    where !ungraded.contains(CutKey(cut: UInt8(ci), period: p))
                        && !existing.contains(DoneKey(model: mi, cut: UInt8(ci), period: p)) {
                        return true
                    }
                }
                return false
            }
            guard !todo.isEmpty else { continue }
            out.append(Stream(account: account, window: window, binding: binding, models: available, inputs: prints,
                              store: store, surface: surface, cycles: Array(todo), depth: completed.count,
                              existing: existing, stale: stale, ungraded: ungraded, periodIndex: periodIndex))
        }
        return (out, read)
    }

    // MARK: Watermarks

    /// Why a pass reads an account (`arena.grader.ran.<reason>`): a full pass
    /// the first time (`first`), when the grade inputs moved (`inputs`) or a
    /// day after the last (`ceiling`); otherwise older rows were rewritten
    /// (`rewrite`), a cycle another had followed reached its reset (`due`),
    /// or the rows written since show a cycle not seen before or a change in
    /// the windows the latest poll reports (`new_cycle`).
    enum ReadReason: String, Sendable {
        case first, inputs, ceiling, rewrite, due
        case newCycle = "new_cycle"
    }

    /// What one read of an account's limit rows showed: enough to tell, from
    /// the rows written since, whether a cycle can have become gradable.
    ///
    /// A completed cycle is graded once another cycle has begun after it (a
    /// window's newest reset is never graded) and its own reset has passed
    /// (`streams`, `BurnTrajectory.segment`), in a window the latest poll
    /// reports (`EngineFeatures.build`). Rows written later can only make a
    /// cycle gradable by showing a reset the series had not shown, which
    /// begins a cycle and closes the one before, or by bringing back a window
    /// the poll the last read ended on did not report; time can only do it by
    /// passing the reset of a cycle already followed (`due`). Nothing else a
    /// pass reads decides it: the record's rows the engine deletes are ones
    /// the grader skips anyway (cuts in a gap, cycles past the depth), grade
    /// inputs are in the fingerprint, and a model's weights arriving is too.
    struct ReadMark: Sendable, Equatable {
        /// The newest reading read.
        var readThrough: Date?
        /// Every reset each series showed (a rate window, `r|five_hour`, or a
        /// scoped identity, `s|…`), to the minute, the way segmentation groups
        /// a cycle's readings.
        var resets: [String: Set<Int64>] = [:]
        /// The windows the read's latest poll reports, the only ones a pass
        /// grades: the fixed ones (`EngineFeatures.presentFixedWindows`) and
        /// the scoped identities (`EngineFeatures.scopedWindows`). Nil for a
        /// kind the read had no rows of, which says nothing about its windows.
        var fixedWindows: Set<String>?
        var scopedWindows: Set<String>?
        /// The soonest reset of a cycle another had followed, still ahead.
        var due: Date?

        init(_ rows: ArenaHistoryBuilder.LimitRows) {
            var newest: Date?
            func add(_ series: String, _ reset: Date?, _ at: Date) {
                newest = max(newest ?? at, at)
                guard let reset else { return }
                resets[series, default: []].insert(Self.minute(reset))
            }
            for r in rows.rate { add("r|" + r.window, r.resetsAt, r.at) }
            for r in rows.scoped { add("s|" + r.identity, r.resetsAt, r.at) }
            readThrough = newest
            if !rows.rate.isEmpty {
                fixedWindows = Set(EngineFeatures.presentFixedWindows(rows.rate).map(\.key))
            }
            // The latest poll as `ArenaHistoryBuilder.readLimits` stamps it,
            // from the instants alone: the probe's rows carry no stamp.
            if let last = rows.scoped.lazy.map(\.at).max() {
                let cutoff = last.addingTimeInterval(-ArenaHistoryBuilder.latestBatchTolerance)
                scopedWindows = Set(rows.scoped.lazy
                    .filter { $0.at >= cutoff && EngineFeatures.isModelScoped($0) }.map(\.identity))
            }
        }

        /// `BurnTrajectory.segment`'s grouping key, in minutes.
        static func minute(_ reset: Date) -> Int64 { Int64((reset.timeIntervalSince1970 / 60).rounded()) }
    }

    /// What the last completed pass knew of an account.
    struct Watermark: Sendable {
        var read: ReadMark
        /// The grade inputs and roster it graded under (`fingerprint`).
        var fingerprint: String
        /// When its last full pass read it.
        var fullAt: Date
        /// `Config.limitWrites`' generations, taken before the read.
        var writes: UInt64?
        var rewrites: UInt64?
    }

    /// Why `mark`'s account needs a full pass, or nil.
    static func fullPassReason(_ mark: Watermark?, fingerprint: String, now: Date,
                               interval: TimeInterval) -> ReadReason? {
        guard let mark else { return .first }
        if mark.fingerprint != fingerprint { return .inputs }
        if now.timeIntervalSince(mark.fullAt) >= interval { return .ceiling }
        return nil
    }

    enum QuietCheck {
        /// Nothing new to grade: the watermark to keep, and whether the rows
        /// written since were read to tell.
        case quiet(Watermark, probed: Bool)
        case read(ReadReason)
    }

    /// Whether anything can have become gradable in `account` since `mark`.
    /// No read at all when no limit row was written for it and no followed
    /// cycle's reset has passed; when rows were written, only those (a
    /// minute's polls through the `(accountId, sampledAt)` index), looking for
    /// a reset the account had not shown.
    func quietCheck(account: String, mark: Watermark, now: Date) -> QuietCheck {
        if let due = mark.read.due, now >= due { return .read(.due) }
        var next = mark
        if let writes = config.limitWrites {
            if writes.historyRewrites != mark.rewrites { return .read(.rewrite) }
            let generation = writes.generation(of: account)
            if generation == mark.writes { return .quiet(mark, probed: false) }
            // Taken before the read below, as the full read's are.
            next.writes = generation
        }
        // From two minutes before the last row seen: a poll saved just after
        // a later one is still read (`ArenaHistoryBuilder.extend` allows the same).
        let from = mark.read.readThrough ?? now.addingTimeInterval(-Double(config.incrementalDays) * 86400)
        let fresh = ArenaHistoryBuilder.readLiveLimits(container: container, account: account,
                                                       since: from.addingTimeInterval(-120))
        reads.add(.probe)
        let seen = ReadMark(fresh)
        for (series, resets) in seen.resets where !resets.isSubset(of: mark.read.resets[series] ?? []) {
            return .read(.newCycle)
        }
        // A pass grades only the latest poll's windows: one that drops out of
        // a poll and comes back with a reset already seen shows nothing new
        // above, and the cycles it finished meanwhile waited for its next
        // cycle or the day's full pass (#544 review). Any change in the set
        // reads again; a kind with no rows written since has not changed.
        if let windows = seen.fixedWindows, windows != mark.read.fixedWindows { return .read(.newCycle) }
        if let windows = seen.scopedWindows, windows != mark.read.scopedWindows { return .read(.newCycle) }
        if let t = seen.readThrough { next.read.readThrough = max(next.read.readThrough ?? t, t) }
        return .quiet(next, probed: true)
    }

    /// Every cut of one completed cycle, every model still missing at it: cuts
    /// outer, models inner, one history cut shared by the models. On a worker's
    /// thread, touching nothing of the pass's: what it found goes back in the
    /// handback (`ArenaScoringCrew`).
    ///
    /// `stopped` is the worker's latch, which `runner`'s checks also set. A
    /// forecast it turned true during has not earned a row: a model may have
    /// swallowed the cancellation in a child and answered from less than it
    /// should, which is the one way a row could differ between worker counts.
    nonisolated func grade(_ job: ArenaScoringCrew.Job, runner: ArenaRunner, warm: inout Set<String>,
                           stopped: @Sendable () -> Bool) -> ArenaScoringCrew.Handback {
        var back = ArenaScoringCrew.Handback(stream: job.stream, account: job.account, surface: job.surface,
                                             cycle: job.cycle)
        let cycle = job.cycle
        // The engine's rule (`newOutcomesRL`, #424): no grade at a cut
        // inside a gap.
        guard let truth = cycle.gradedFinal else { return back }
        let duration = cycle.resetsAt.timeIntervalSince(cycle.cycleStart)
        guard duration > 0 else { return back }
        let period = job.period
        let grading = config.grading
        for (ci, models) in job.cuts {
            guard !stopped() else { back.abandoned = true; return back }
            // The governor's QoS, read at every cut so a speed-up starting or
            // ending mid-pass takes hold within one (`ArenaBudgetPolicy.scorerQoS`);
            // background as `BackgroundQoS` applies it (utility in a test, #431).
            ArenaQoS.apply(BackgroundQoS.applied(budget.scorerQoS))
            let cutNow = cycle.cycleStart.addingTimeInterval(duration * grading.cuts[ci])
            // The engine's own rule (`newOutcomesRL`), so both are graded on
            // the same cuts.
            guard let seen = cycle.gradedReadings(at: cutNow) else { continue }
            let partial = BurnTrajectory.PartialCycle(samples: seen, now: cutNow, cycleStart: cycle.cycleStart,
                                                      resetsAt: cycle.resetsAt)
            let cut = ArenaHistory(store: job.store, now: ArenaCut.millis(cutNow), accounts: [job.account])
            let busyStart = SuspendingClock.now
            for spec in models {
                let k = Self.key(job.surface, spec.name, grading.bucket(grading.cuts[ci]), period)
                back.report.forecasts += 1
                let modelStart = SuspendingClock.now
                // CPU, not wall: the wall time is mostly the budget's sleeps.
                let cpuStart = budget.threadCPUSeconds()
                var timed = true
                defer {
                    let d = SuspendingClock.now - modelStart
                    back.report.modelSeconds[spec.name, default: 0] += Double(d.components.seconds)
                        + Double(d.components.attoseconds) * 1e-18
                    let cpu = max(0, budget.threadCPUSeconds() - cpuStart)
                    back.report.modelCPUSeconds[spec.name, default: 0] += cpu
                    back.report.modelForecasts[spec.name, default: 0] += 1
                    // A model's first forecast for an account fills the memo
                    // (see `ArenaModelCosts`); a cancelled one is partial.
                    if timed, !warm.insert("\(job.account)|\(spec.name)").inserted {
                        costs.record(spec.name, weekly: job.weekly, cpuMs: cpu * 1000)
                    }
                }
                // The model's CPU is charged at every check inside it (the
                // worker's `isCancelled`) and its tail here.
                budget.mark()
                defer { budget.checkpoint(cancelled: stopped) }
                do {
                    let p = try runner.projection(model: spec.name, binding: job.binding, history: cut,
                                                  resetAt: ArenaTime.millis(cycle.resetsAt))
                    if stopped() { timed = false; back.abandoned = true; return back }
                    let shown = BurnTrajectory.displayedAtReset(p.closure, partial: partial)
                    guard shown.isFinite else { back.declined.append(k); back.report.declined += 1; continue }
                    back.news.append(EngineSelfEval.NewOutcome(
                        surface: job.baseSurface, method: spec.name, bucket: grading.bucket(grading.cuts[ci]),
                        periodKey: period, predicted: shown, truth: truth, inputs: job.inputs[spec.name],
                        reading: partial.usedNow))
                    back.graded.append((spec.name, ci))
                } catch ArenaError.cancelled {
                    timed = false
                    back.abandoned = true
                    return back
                } catch {
                    if stopped() { timed = false; back.abandoned = true; return back }
                    back.declined.append(k)
                    back.report.declined += 1
                }
            }
            let busy = SuspendingClock.now - busyStart
            back.report.busySeconds += Double(busy.components.seconds) + Double(busy.components.attoseconds) * 1e-18
        }
        return back
    }

    static func key(_ surface: String, _ model: String, _ bucket: String, _ period: String) -> String {
        EngineEvalOutcome.makeKey(surface: surface, method: model, bucket: bucket, periodKey: period)
    }

    /// A window's stored rows of the current grading for these cycles, every
    /// method: only the cycles a pass could grade, so a pass every fifteen
    /// minutes doesn't load the whole record. Raw SQLite when the store is a
    /// file.
    private func storedRecords(surface: String, periods: [String]) -> [EngineSelfEval.Record] {
        guard !periods.isEmpty else { return [] }
        let grading = config.grading
        if let url = ArenaHistoryBuilder.storeURL(container),
           let rows = RawEvalReader.surfaceRows(storeURL: url, surface: surface, periods: periods,
                                                bucketSuffix: "|\(grading.version)") {
            return rows.filter { grading.contains(bucket: $0.bucket) }.map {
                .init(method: $0.method, bucket: $0.bucket, periodKey: $0.periodKey, predicted: $0.predicted,
                      truth: $0.truth, inputs: $0.inputs, reading: $0.reading)
            }
        }
        let d = FetchDescriptor<EngineEvalOutcome>(
            predicate: #Predicate { $0.surface == surface && periods.contains($0.periodKey) })
        return ((try? ModelContext(container).fetch(d)) ?? []).filter { grading.contains(bucket: $0.bucket) }.map {
            .init(method: $0.method, bucket: $0.bucket, periodKey: $0.periodKey, predicted: $0.predicted,
                  truth: $0.truth, inputs: $0.inputs, reading: $0.reading)
        }
    }

    /// Whether every pinned weight `spec` and its children need is on this
    /// Mac (`ArenaRunner.requiredWeights`, transitive). A model missing one
    /// throws `weightsUnavailable` at every cut, so it is not offered.
    static func weightsPresent(_ spec: ArenaModelSpec, roster: ArenaRoster, services: ArenaServices) -> Bool {
        ArenaRunner(registry: roster.registry).requiredWeights(spec.name).allSatisfy { services.weights($0) != nil }
    }
}

// MARK: - Live projections

/// Makes the live projections the engine draws, one request at a time, off
/// the engine actor. A request for a window whose projections already saw
/// its newest reading costs nothing.
public actor ArenaLiveForecaster {
    private let roster: ArenaRoster
    private let history: ArenaHistoryCache
    private let cache: ArenaLiveCache
    private let services: ArenaServices
    private let budget: ArenaCPUBudget
    private let cancel: ArenaCancelFlag
    private let urgency: ArenaLaneUrgency
    private let landed: @Sendable (Set<String>) async -> Void
    /// The time the history is asked to be known at. Injected so a test can
    /// hold the lane at a chosen instant: the cut is the history's
    /// `builtThrough`, which the lane sets from this.
    private let clock: @Sendable () -> Date
    /// See the file header.
    private let queue = DispatchSerialQueue(label: "com.ericandrechek.pacer.arena.live", qos: .utility)
    public nonisolated var unownedExecutor: UnownedSerialExecutor { queue.asUnownedSerialExecutor() }
    private var pending: [String: ArenaLiveRequest] = [:]
    private var draining = false
    /// One runner per account, kept across refits for as long as the history
    /// it ran on is the same full build: the calibration layer's child
    /// backtests sit on a fixed lattice, so a later cut reuses all but the
    /// newest (12–25 ms a calib forecast warm, 86–232 ms cold).
    private var runners: [String: (generation: UUID, runner: ArenaRunner)] = [:]
    static let liveMemoLimitValues = 2_000_000
    /// Failures already logged, so a model that can't forecast a window
    /// says so once, not every refit.
    private var logged = Set<String>()

    /// - Parameter services: the live forecaster's own: its `isCancelled` is
    ///   the CPU budget's urgent checkpoint (`ArenaRuntime`).
    ///   `urgency`: what those checkpoints read to know whether the model
    ///   running is urgent.
    init(roster: ArenaRoster, history: ArenaHistoryCache, cache: ArenaLiveCache, services: ArenaServices,
         budget: ArenaCPUBudget, cancel: ArenaCancelFlag, urgency: ArenaLaneUrgency = ArenaLaneUrgency(),
         clock: @escaping @Sendable () -> Date = { Date() },
         landed: @escaping @Sendable (Set<String>) async -> Void) {
        self.roster = roster; self.history = history; self.cache = cache; self.services = services
        self.budget = budget; self.cancel = cancel; self.urgency = urgency; self.landed = landed
        self.clock = clock
    }

    /// What one round of the lane did, for its log line.
    struct Round {
        var made = 0, picks = 0, skipped = 0, failed = 0
        var cpu = 0.0
        /// One line, only for a round that ran something: a round of skips
        /// (a refit with no new reading) says nothing.
        func line(wall: TimeInterval) -> String? {
            guard made + failed > 0 else { return nil }
            return String(format: "live round: %d made (%d picks), %d skipped, %d failed, %.1f CPU s in %.1f s",
                          made, picks, skipped, failed, cpu, wall)
        }
    }

    /// Queue requests; the newest per window wins.
    public func submit(_ requests: [ArenaLiveRequest]) {
        for r in requests where !r.models.isEmpty {
            pending["\(r.binding.account)|\(r.binding.windowKey)"] = r
        }
        guard !draining, !pending.isEmpty else { return }
        draining = true
        Task.detached(priority: .utility) { [weak self] in await self?.drain() }
    }

    /// Forget the kept runners and their memos (memory pressure); the next
    /// request makes fresh ones.
    func dropRunners() { runners.removeAll() }

    /// Wait until everything queued so far has been made (tests).
    public func settle() async {
        while draining || !pending.isEmpty { try? await Task.sleep(for: .milliseconds(5)) }
    }

    /// Each round makes every window's pick first, urgent: the scorer waits at
    /// its checkpoints and the dashboard's line lands first. The models drawn
    /// beside it for comparison then run at the everyday share, taking turns
    /// with the scorer rather than holding it off (#368). Urgency is held only
    /// while the actor runs models, never across an await: a non-urgent
    /// checkpoint of this lane must not wait for an urgent `makeNow` that
    /// cannot run until this lane's model returns.
    private func drain() async {
        while !pending.isEmpty, !cancel.isSet {
            let batch = Array(pending.values)
            pending.removeAll()
            // Under memory pressure (`ArenaBudgetPolicy.decide`): nothing, or
            // only each window's pick. The next refit asks again for the rest.
            let lane = budget.liveLane
            guard lane != .none else { break }
            let started = Date()
            var round = Round()
            var cuts: [(account: String, cut: ArenaHistory, asOf: Date, runner: ArenaRunner,
                        requests: [ArenaLiveRequest])] = []
            for (account, requests) in Dictionary(grouping: batch, by: { $0.binding.account }) {
                let built = await history.built(account: account, now: clock())
                let cutMs = ArenaCut.millis(built.builtThrough)
                cuts.append((account, ArenaHistory(store: built.store, now: cutMs, accounts: [account]),
                             ArenaTime.date(cutMs), runner(account: account, built: built), requests))
            }
            for urgent in lane == .all ? [true, false] : [true] {
                if urgent { budget.beginUrgent() }
                var changed = Set<String>()
                for c in cuts {
                    for r in c.requests where make(r, models: urgent ? Array(r.models.prefix(1)) : Array(r.models.dropFirst()),
                                                   cut: c.cut, asOf: c.asOf, runner: c.runner, urgent: urgent,
                                                   round: &round) {
                        changed.insert(c.account)
                    }
                }
                if urgent { budget.endUrgent() }
                if !changed.isEmpty { await landed(changed) }
            }
            if let line = round.line(wall: Date().timeIntervalSince(started)) { Log.write("Arena", line) }
            // A filled memo and warm scratch are what the pressure is about.
            if lane != .all {
                runners.removeAll()
                FMScratch.release()
            }
        }
        draining = false
    }

    /// The account's kept runner while its history is the same full build.
    private func runner(account: String, built: ArenaHistoryBuilder.Built) -> ArenaRunner {
        if let kept = runners[account], kept.generation == built.generation { return kept.runner }
        let runner = ArenaRunner(registry: roster.registry, services: services)
        runner.memoLimitValues = Self.liveMemoLimitValues
        runners[account] = (built.generation, runner)
        return runner
    }

    /// Make `request`'s projections now and return once each is in the cache
    /// or has failed into it: one model the compare sheet was asked to draw,
    /// usually one the refit doesn't ask for. Urgent like every live
    /// request, so the scorer waits; a model already made at this cut for
    /// this cycle is not run again (`make`). Not queued behind `pending`: the
    /// sheet is waiting on this one, and a refit's newer request for the
    /// same window must not replace it.
    public func makeNow(_ request: ArenaLiveRequest) async {
        guard !request.models.isEmpty, !cancel.isSet else { return }
        let account = request.binding.account
        let built = await history.built(account: account, now: clock())
        let cutMs = min(ArenaCut.millis(built.builtThrough), request.cutAt.map(ArenaCut.millis) ?? .max)
        let cut = ArenaHistory(store: built.store, now: cutMs, accounts: [account])
        // Urgent only while the models run (see `drain`).
        budget.beginUrgent()
        var round = Round()
        let any = make(request, models: request.models, cut: cut, asOf: ArenaTime.date(cutMs),
                       runner: runner(account: account, built: built), urgent: true, round: &round)
        budget.endUrgent()
        if any { await landed([account]) }
    }

    /// How long a projection that has seen the window's newest reading is
    /// kept before it is made again anyway: half the time the cache serves it
    /// (`ArenaLiveCache.maxAge`), so it is remade, at a refit, before it stops
    /// being drawn. 7.5 min on a five-hour window, an hour on a weekly one.
    /// The bound is what brings in what readings don't show: new spend, which
    /// spend-reading models forecast from.
    static func refreshAge(duration: TimeInterval) -> TimeInterval {
        ArenaLiveCache.maxAge(duration: duration) / 2
    }

    /// Whether `e` is still the answer for `r`: made for this cycle, after the
    /// newest reading the engine fitted on (`latestReadingAt`), and younger
    /// than `refreshAge`. An extension moves the cut at every refit, so "made
    /// at this cut" was never true and every refit re-ran every model of
    /// every window (#368); a refit with no new reading now costs nothing.
    static func isCurrent(_ e: ArenaLiveCache.Entry, request r: ArenaLiveRequest, cut: Date,
                          duration: TimeInterval) -> Bool {
        guard RateLimitCycle.contains(sampleReset: e.resetsAt, resets: r.resetsAt, duration: duration) else {
            return false
        }
        if e.asOf >= cut { return true }      // made at this cut (or a later one): the same answer
        return e.asOf >= r.latestReadingAt && cut.timeIntervalSince(e.asOf) < refreshAge(duration: duration)
    }

    /// Make `models` of `r`, at the lane's urgency. Returns whether anything
    /// new landed.
    private func make(_ r: ArenaLiveRequest, models: [String], cut: ArenaHistory, asOf: Date, runner: ArenaRunner,
                      urgent: Bool, round: inout Round) -> Bool {
        let duration = TimeInterval(r.binding.target.windowMillis) / 1000
        var any = false
        urgency.set(urgent)
        defer { urgency.set(true) }
        for model in models {
            guard !cancel.isSet else { return any }
            let key = ArenaLiveCache.Key(account: r.binding.account, windowKey: r.binding.windowKey, model: model)
            if let e = cache.entry(key), Self.isCurrent(e, request: r, cut: asOf, duration: duration) {
                round.skipped += 1
                continue
            }
            budget.mark()
            // The thread's own CPU: the checkpoints' sleeps inside cost none.
            let cpu0 = budget.threadCPUSeconds()
            defer {
                round.cpu += budget.threadCPUSeconds() - cpu0
                budget.checkpoint(urgent: urgent, cancelled: { cancel.isSet })
            }
            do {
                let p = try runner.projection(model: model, binding: r.binding, history: cut,
                                              resetAt: ArenaTime.millis(r.resetsAt))
                cache.store(.init(resetsAt: r.resetsAt, asOf: asOf, projection: p), for: key)
                any = true
                round.made += 1
                if urgent && model == r.models.first { round.picks += 1 }
            } catch ArenaError.weightsUnavailable {
                round.failed += 1
                cache.fail(key, reason: "downloading")
            } catch ArenaError.cancelled {
                return any
            } catch {
                round.failed += 1
                cache.fail(key, reason: "no forecast this cycle")
                if logged.insert("\(model)|\(r.binding.windowKey)").inserted {
                    Log.write("Arena", "live \(model) on \(r.binding.windowKey) …\(r.binding.account.suffix(4)): \(error)")
                }
            }
        }
        return any
    }
}

/// Whether each model's pinned weights (its children's too) are on this Mac,
/// as `ArenaRecordScorer.weightsPresent` says, remembered for a minute: every
/// refit asks it for every model of every window, and the answer is a walk of
/// the model's tree and a file check per weight. A download that lands is
/// seen within the minute.
final class ArenaWeightsPresence: @unchecked Sendable {
    static let ttl: TimeInterval = 60
    private let roster: ArenaRoster
    private let services: ArenaServices
    private let lock = NSLock()
    private var known: [String: (present: Bool, at: Date)] = [:]

    init(roster: ArenaRoster, weights: @escaping @Sendable (String) -> URL?) {
        self.roster = roster
        self.services = ArenaServices(weights: weights)
    }

    func present(_ spec: ArenaModelSpec, now: Date = Date()) -> Bool {
        lock.lock()
        if let k = known[spec.name], now.timeIntervalSince(k.at) < Self.ttl { lock.unlock(); return k.present }
        lock.unlock()
        let here = ArenaRecordScorer.weightsPresent(spec, roster: roster, services: services)
        lock.lock(); known[spec.name] = (here, now); lock.unlock()
        return here
    }
}

// MARK: - The runtime

/// The arena models in the app: one per process, made by
/// `AppBackgroundService` on the shared container.
public final class ArenaRuntime: Sendable {
    public let roster: ArenaRoster
    public let cache = ArenaLiveCache()
    public let history: ArenaHistoryCache
    public let scorer: ArenaRecordScorer
    public let live: ArenaLiveForecaster
    /// The arena's share of the CPU, scorer and live together.
    public let budget: ArenaCPUBudget
    /// Sets the share, and the scorer's workers, from `start`: raises it while
    /// the Mac is plugged in and idle or sped up, pauses it on memory pressure.
    public let governor: ArenaBudgetGovernor?
    /// The user's speed-up the governor honours (`ArenaSpeedUp`).
    public let speedUp: ArenaSpeedUp
    /// Where the scorer is with each account (`ArenaScoringProgress`).
    public let progress: ArenaScoringProgressBoard
    let cancel = ArenaCancelFlag()
    private let relief: ArenaMemoryRelief
    /// Frees a network's kept scratch once it has gone two minutes unused
    /// (`FMScratch.releaseIdle`): a backfill keeps its networks warm, and
    /// between passes and refits nothing is held.
    private let scratchSweep: DispatchSourceTimer
    private let ensureWeights: @Sendable ([String]) async -> Void
    private let weights: @Sendable (String) -> URL?
    /// Whether a model's weights are here, for every refit's ranking and
    /// board (`ArenaEngineLink.weightsPresent`).
    private let presence: ArenaWeightsPresence
    public let compareLimit: Int

    /// Pretrained weights (`ArenaWeightStore`): the folder holding a pinned
    /// network when it is on this Mac, never a download. A model whose
    /// weights (or a child's) are missing is not offered or scored until a
    /// later pass finds them.
    public static let defaultWeights: @Sendable (String) -> URL? = ArenaWeightStore.services
    /// Fetches what is missing: one file at a time, never on an expensive or
    /// constrained network, each verified against its pin.
    public static let defaultEnsureWeights: @Sendable ([String]) async -> Void = { ids in
        await ArenaWeightStore.ensureAvailable(ids)
    }

    /// - Parameters:
    ///   - onRecordLanded: new outcomes for an account were saved; hand them
    ///     to its engine (`UsageIntelligenceEngine.ingestArenaOutcomes`).
    ///   - onLiveLanded: live projections for these accounts are in the
    ///     cache; have their engines draw them
    ///     (`UsageIntelligenceEngine.refreshArenaResolution`).
    ///   - progress: where the scorer publishes its progress; the app's
    ///     sheet reads `ArenaScoringProgressBoard.shared`.
    ///   - speedUp: the speed-up the governor honours; the app's sheet
    ///     turns on `ArenaSpeedUp.shared`.
    ///   - maxWorkers: the most scorer threads a speed-up may run
    ///     (`ArenaWorkerPolicy`).
    ///   - pressure: the memory level the governor holds back-scoring for, and
    ///     the caches are dropped on (tests inject one they drive).
    ///   - clock: the time the live lane asks its history to be known at
    ///     (tests pin it).
    public init(container: ModelContainer, roster: ArenaRoster = .standard,
                weights: @escaping @Sendable (String) -> URL? = ArenaRuntime.defaultWeights,
                ensureWeights: @escaping @Sendable ([String]) async -> Void = ArenaRuntime.defaultEnsureWeights,
                config: ArenaRecordScorer.Config = .init(), compareLimit: Int = 4,
                costs: ArenaModelCosts = ArenaModelCosts(defaults: nil),
                progress: ArenaScoringProgressBoard = .shared,
                speedUp: ArenaSpeedUp = .shared,
                maxWorkers: Int = ArenaWorkerPolicy.forThisMac,
                pressure: MemoryPressure = .shared,
                clock: @escaping @Sendable () -> Date = { Date() },
                onRecordLanded: @escaping @Sendable (String, [EngineSelfEval.NewOutcome]) async -> Void,
                onLiveLanded: @escaping @Sendable (Set<String>) async -> Void) {
        self.roster = roster
        self.compareLimit = compareLimit
        self.progress = progress
        self.speedUp = speedUp
        self.ensureWeights = ensureWeights
        self.weights = weights
        let presence = ArenaWeightsPresence(roster: roster, weights: weights)
        self.presence = presence
        // One thread per BLAS call, process-wide (only the arena uses BLAS),
        // from before the first live forecast: Accelerate otherwise spreads
        // each matrix product over every core, so a quarter of a core by the
        // calling thread's clock could be the whole machine by the process's,
        // and the budget counts the calling thread.
        FMBackends.setBLASThreading(singleThreaded: true)
        let cancel = self.cancel
        let budget = ArenaCPUBudget(rate: config.dutyCycle)
        self.budget = budget
        // A speed-up holds while any account has catch-up queued.
        self.governor = config.adaptiveBudget
            ? ArenaBudgetGovernor(budget: budget, shareRate: config.dutyCycle, fullRate: config.idleDutyCycle,
                                  maxWorkers: maxWorkers, pressure: pressure,
                                  speedUp: speedUp, pending: { progress.hasWork })
            : nil
        // The history pays like the rest but never waits for the urgent lane:
        // the live forecaster is often what it is building for, and waits on it.
        let history = ArenaHistoryCache(container: container, pricing: config.pricing,
                                        pace: { budget.checkpoint(urgent: true, cancelled: { cancel.isSet }) },
                                        inputs: Self.rebuildInputs(container: container, roster: roster,
                                                                   pricing: config.pricing, presence: presence))
        self.history = history
        let gate = ArenaLogGate()
        // Every check a model makes for cancellation is also where it pays
        // for its CPU: the scorer's workers wait behind live work
        // (`ArenaScoringCrew`), the live forecaster's does not.
        let scorerServices = ArenaServices(weights: weights, log: { gate.write($0, $1) })
        let urgency = ArenaLaneUrgency()
        let liveServices = ArenaServices(weights: weights, log: { gate.write($0, $1) }, isCancelled: {
            budget.checkpoint(urgent: urgency.isUrgent, cancelled: { cancel.isSet })
            return cancel.isSet
        })
        self.scorer = ArenaRecordScorer(container: container, roster: roster, history: history,
                                        services: scorerServices, budget: budget, costs: costs, cancel: cancel,
                                        config: config, progress: progress, landed: onRecordLanded)
        self.live = ArenaLiveForecaster(roster: roster, history: history, cache: cache, services: liveServices,
                                        budget: budget, cancel: cancel, urgency: urgency, clock: clock,
                                        landed: onLiveLanded)
        self.relief = ArenaMemoryRelief(pressure: pressure, live: live, memo: scorer.memo)
        let sweep = DispatchSource.makeTimerSource(queue: .global(qos: .utility))
        sweep.schedule(deadline: .now() + 60, repeating: 60, leeway: .seconds(5))
        sweep.setEventHandler { FMScratch.releaseIdle() }
        // Active from here, as the memory relief is: a source released
        // before it was ever activated is a crash in libdispatch.
        sweep.activate()
        self.scratchSweep = sweep
    }

    deinit { scratchSweep.cancel() }

    /// An account's inputs to its history's generation besides its rows
    /// (`ArenaRebuildInputs`). The build, the models' code and settings and
    /// `EngineParams` are fixed for the process; the prices, cost mode, plan
    /// and weights are read each time (every six hours an account).
    static func rebuildInputs(container: ModelContainer, roster: ArenaRoster, pricing: PricingTable.Snapshot?,
                              presence: ArenaWeightsPresence) -> @Sendable (String) -> ArenaRebuildInputs {
        let info = Bundle.main.infoDictionary
        let build = "\(info?["CFBundleShortVersionString"] as? String ?? "0")(\(info?["CFBundleVersion"] as? String ?? "0"))"
        let specs = roster.registry.sorted { $0.name < $1.name }
        let version = ArenaRebuildInputs.digest(build + "|" + specs.map { "\($0.name)@\($0.version)" }.joined(separator: ","))
        let params = ArenaRebuildInputs.digest(EngineParams.current.versionTag + "|" + specs.map { spec in
            spec.name + ":" + spec.config.values.keys.sorted().map { "\($0)=\(spec.config.values[$0]!)" }
                .joined(separator: ";")
        }.joined(separator: ","))
        return { account in
            let context = ModelContext(container)
            var d = FetchDescriptor<Account>(predicate: #Predicate { $0.id == account })
            d.fetchLimit = 1
            let row = (try? context.fetch(d))?.first
            return ArenaRebuildInputs(
                version: version, params: params,
                catalog: ArenaRebuildInputs.catalog(pricing ?? ArenaHistoryBuilder.pricing(container: container),
                                                    mode: PacerPreferences.costMode()),
                plan: "\(row?.subscriptionType ?? "")|\(row?.rateLimitTier ?? "")",
                models: roster.selectable.filter { presence.present($0) }.map(\.name).sorted().joined(separator: ","))
        }
    }

    /// What every engine adopts.
    public var link: ArenaEngineLink {
        let live = self.live, board = self.progress, presence = self.presence, governor = self.governor
        return ArenaEngineLink(roster: roster, cache: cache, compareLimit: compareLimit,
                               weightsPresent: { presence.present($0) },
                               gradedThrough: { board.isGradedThrough(account: $0) },
                               progress: { board.progress(account: $0) },
                               rate: { governor?.current.map(ArenaBudgetPolicy.paceRate) ?? .share },
                               requestLive: { reqs in Task.detached(priority: .utility) { await live.submit(reqs) } },
                               makeLive: { req in await live.makeNow(req) })
    }

    /// Start scoring `accounts()` in the background, and fetch any pinned
    /// weights the roster needs (without waiting: models whose weights are
    /// missing are skipped until a later pass finds them). Every pass asks
    /// for the missing weights again, so a download that failed is retried
    /// in the same process (`ArenaWeightStore` backs off between tries).
    public func start(accounts: @escaping @Sendable () async -> [String]) {
        guard !roster.isEmpty else { return }
        // What the models that can be picked need, children included.
        let runner = ArenaRunner(registry: roster.registry)
        let ids = Array(Set(roster.selectable.flatMap { runner.requiredWeights($0.name) })).sorted()
        let ensure = ensureWeights, local = weights
        let fetchMissing: @Sendable () async -> Void = {
            let missing = ids.filter { local($0) == nil }
            guard !missing.isEmpty else { return }
            // Not awaited: a download takes minutes and the pass needs none.
            Task.detached(priority: BackgroundQoS.priority) { await ensure(missing) }
        }
        let scorer = self.scorer
        governor?.start()
        Task.detached(priority: BackgroundQoS.priority) { await scorer.start(accounts: accounts, beforePass: fetchMissing) }
    }

    /// The longest `stop` waits for the scorer to wind down (#446). This
    /// bounds only the arena's part of a quit: the scan's stop, the telemetry
    /// flushes and the log flush after it have waits of their own. Raised, the
    /// workers reach their next check in moments (a budget sleep is at most
    /// `ArenaCPUBudget.sleepStep`).
    public static let stopBound: Duration = .seconds(1)

    /// Stop every lane: each worker at the next check inside its model, the
    /// scorer once it has saved what is back. Waits for that at most `bound`,
    /// and returns whether it all wound down in time.
    ///
    /// A quit waits here (`AppBackgroundService.stop`), and must not wait on
    /// work the Mac is not running (#446). The workers run at background QoS,
    /// which a saturated Mac does not schedule at all, so the stop first
    /// raises each one to `qos` (`ArenaWorkerThreads`); the scorer's queue is
    /// raised by dispatch for the job the wait puts on it. The scorer saves
    /// what has come back as soon as it wakes, without waiting for the workers
    /// still out (`run`).
    ///
    /// `qos` is user-initiated, not the caller's class: a quit is
    /// user-initiated whoever asks for it (the user, logout, an installer),
    /// and a class inherited from the calling task depends on which thread
    /// made it. The quit's task is made on the main thread and inherits its
    /// class there; nothing guarantees that, and a waiter at utility would
    /// have raised the workers to nothing.
    ///
    /// Past `bound`, what is still out is left to the process's exit, and
    /// nothing of it is lost that matters: a worker holds only its cycle's
    /// forecasts, in memory; grades reach the store only in the scorer's own
    /// transactions, which SQLite commits whole or not at all; and the next
    /// launch's pass grades whatever is missing (`RuntimeStopTests`).
    @discardableResult
    public func stop(within bound: Duration = ArenaRuntime.stopBound,
                     raisingTo qos: qos_class_t = QOS_CLASS_USER_INITIATED) async -> Bool {
        let began = ContinuousClock.now
        cancel.set(true)
        governor?.stop()
        let raised = scorer.beginStop(hurryingTo: qos)
        let scorer = self.scorer
        let done = await BoundedWait.atMost(bound) { await scorer.stop() }
        FMScratch.release()
        let ms = Int((ContinuousClock.now - began) / .milliseconds(1))
        let raisedText = raised > 0 ? ", \(raised) worker(s) raised" : ""
        if done {
            Log.write("Arena", "stopped in \(ms) ms\(raisedText)")
        } else {
            Log.write("Arena", "stop: stopped waiting after \(ms) ms\(raisedText), \(scorer.workers.count) "
                      + "worker(s) still out; what they hold is graded again at the next launch")
        }
        return done
    }
}

/// Every store read the scorer makes, by kind: what its tests hold a quiet
/// pass to (none).
final class ArenaStoreReads: @unchecked Sendable {
    enum Kind: Sendable, CaseIterable { case fullLimits, limits, probe, history, record, gradeInputs }
    private let lock = NSLock()
    private var counts: [Kind: Int] = [:]
    func add(_ kind: Kind) { lock.lock(); counts[kind, default: 0] += 1; lock.unlock() }
    func count(_ kind: Kind) -> Int { lock.lock(); defer { lock.unlock() }; return counts[kind] ?? 0 }
    var total: Int { lock.lock(); defer { lock.unlock() }; return counts.values.reduce(0, +) }
    /// Every read of the account's rows or record: all but the grade inputs.
    var history: Int { total - count(.gradeInputs) }
    /// Why accounts were read, as `arena.grader.ran.<reason>` counts it.
    private var reasons: [ArenaRecordScorer.ReadReason: Int] = [:]
    func ran(_ reason: ArenaRecordScorer.ReadReason) { lock.lock(); reasons[reason, default: 0] += 1; lock.unlock() }
    func count(_ reason: ArenaRecordScorer.ReadReason) -> Int {
        lock.lock(); defer { lock.unlock() }; return reasons[reason] ?? 0
    }
}
