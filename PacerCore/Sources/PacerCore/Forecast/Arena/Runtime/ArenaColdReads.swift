import Foundation

/// When the arena may run a model that runs a pretrained network, and how much
/// of the networks' weights it may read back from disk to do it.
///
/// **Why.** The networks are memory-mapped (`SafeTensors`): clean file-backed
/// pages, which macOS drops first when memory is short, and reads back from
/// disk in full on the network's next forward pass (a forward pass touches
/// every weight). The CPU budget does not see that cost: a forward pass of
/// Timestral-209M is a few CPU seconds and 837 MB of reads when its pages were
/// dropped. On 2026-12-04 the installed app read 574 GB from disk in 13 h
/// 22 m on a Mac with about twenty Claude Code sessions open (20 GB
/// compressed, 9.5 GB swapped), 18.9 million of those reads page-ins of
/// mapped files: the same 1.9 GB of networks read back round after round, a
/// round every five minutes. Its hourly `[Memory]` lines had the networks'
/// pages resident at 1.7–1.9 GB some hours and at 28–114 MB others, while
/// macOS still reported normal pressure, so pressure alone is not the signal.
///
/// **The rule.** Two holds, both checked before each model that names
/// weights (`ArenaRunner.requiredWeights`, its children's too):
/// - while macOS reports memory pressure, and for the calm after it, no such
///   model runs at all (`lowMemory`, set by `ArenaBudgetGovernor` from
///   `ArenaMemoryHold.holdsNetworks`);
/// - otherwise a model whose networks are out of memory (`coldBytes`, from
///   `mincore(2)`: what running it would read) takes those bytes from a
///   bucket that holds `capacityBytes` and refills `refillBytesPerHour`. A
///   network in memory costs nothing and always runs; one that is not waits
///   until the bucket covers it. So reading the networks back is bounded by
///   about a gigabyte an hour however often macOS drops them, where it was
///   43 GB an hour on average that day, and a launch or one eviction still
///   reads every network at once.
///
/// What waits: the live lane skips the model and keeps its cached line
/// (`ArenaLiveForecaster`), which the engine draws until it ages out; the
/// grader's worker waits before it (`ArenaRecordScorer.grade`). A model the
/// user asked for in the compare sheet runs anyway (`force`), and its read
/// still counts. CPU-only models never ask.
public final class ArenaColdReads: @unchecked Sendable {
    /// Every network the app maps, once over (1.9 GB, 2.8 GB with TimesFM):
    /// a launch, or one eviction of all of them, is read back at once.
    public static let capacityBytes: UInt64 = 3 << 30
    /// What the bucket regains in an hour: about one more read of all of them.
    public static let refillBytesPerHour: UInt64 = 1 << 30
    /// Out of memory by this much or less, a network counts as in memory: a
    /// few dropped pages are not worth holding a model for, and they are not
    /// charged.
    public static let warmBytes: UInt64 = 32 << 20

    public enum Verdict: Sendable, Equatable {
        case run
        /// Memory pressure holds every network (`ArenaMemoryHold.holdsNetworks`).
        case lowMemory
        /// The networks are `needed` bytes out of memory and the bucket has
        /// `available`.
        case cold(needed: UInt64, available: UInt64)
    }

    public let capacity: UInt64
    private let perSecond: Double
    private let clock: @Sendable () -> Double
    private let log: @Sendable (String) -> Void
    private let lock = NSLock()
    // Guarded by `lock`.
    private var tokens: Double
    private var refilledAt: Double
    private var held = false
    private var deferring = false
    private var readTotal: UInt64 = 0

    /// - Parameters:
    ///   - clock: seconds, monotonic (tests script it).
    public init(capacity: UInt64 = capacityBytes, perHour: UInt64 = refillBytesPerHour,
                clock: @escaping @Sendable () -> Double = { Double(clock_gettime_nsec_np(CLOCK_UPTIME_RAW)) * 1e-9 },
                log: @escaping @Sendable (String) -> Void = { Log.write("Arena", $0) }) {
        self.capacity = max(capacity, 1)
        self.perSecond = Double(perHour) / 3600
        self.clock = clock
        self.log = log
        self.tokens = Double(self.capacity)
        self.refilledAt = clock()
    }

    /// Memory pressure holds every network model (`ArenaBudgetGovernor`).
    public var lowMemory: Bool {
        get { lock.lock(); defer { lock.unlock() }; return held }
        set { lock.lock(); held = newValue; lock.unlock() }
    }

    /// Bytes of weights taken from the bucket so far.
    public var bytesRead: UInt64 { lock.lock(); defer { lock.unlock() }; return readTotal }

    /// What the bucket holds now, bytes.
    public var available: UInt64 {
        lock.lock(); defer { lock.unlock() }
        refill(at: clock())
        return UInt64(max(0, tokens))
    }

    /// Whether `model` may run now: its networks (its children's too) through
    /// `runner`, their folders through `weights`. `.run` for a model that
    /// names none; for one that does, `.run` takes what it will read from the
    /// bucket. `force` (the user asked for it): runs whatever the holds say,
    /// and its read is still taken.
    public func admit(model: String, runner: ArenaRunner, weights: (String) -> URL?,
                      force: Bool = false) -> Verdict {
        let ids = runner.requiredWeights(model)
        guard !ids.isEmpty else { return .run }
        if !force, lowMemory { return .lowMemory }
        return admit(cold: Self.coldBytes(ids: ids, weights: weights), force: force)
    }

    /// The same for networks already measured `cold` bytes out of memory.
    public func admit(cold: UInt64, force: Bool = false) -> Verdict {
        var line: String?
        let verdict: Verdict
        lock.lock()
        refill(at: clock())
        if held && !force {
            verdict = .lowMemory
        } else if cold <= Self.warmBytes {
            verdict = .run
        } else {
            let need = Double(min(cold, capacity))
            if tokens >= need || force {
                tokens -= need
                readTotal += cold
                if deferring {
                    deferring = false
                    line = String(format: "cold reads: reading back %@ of network weights; %@ left this hour",
                                  Self.mb(cold), Self.mb(UInt64(max(0, tokens))))
                }
                verdict = .run
            } else {
                let available = UInt64(max(0, tokens))
                if !deferring {
                    deferring = true
                    let wait = (need - tokens) / max(perSecond, 1e-9)
                    line = String(format: "cold reads: holding network models: %@ of their weights out of memory, "
                                  + "%@ of the hour's %@ left; about %.0f min to cover it",
                                  Self.mb(cold), Self.mb(available), Self.mb(UInt64(perSecond * 3600)), wait / 60)
                    TelemetryCounters.add("arena.networks_held.cold_read")
                }
                verdict = .cold(needed: cold, available: available)
            }
        }
        lock.unlock()
        if let line { log(line) }
        return verdict
    }

    /// Seconds until `cold` bytes would be covered at the refill rate (0 when
    /// they are now); nil while memory pressure holds every network, which no
    /// wait at this rate ends.
    public func wait(cold: UInt64) -> Double? {
        lock.lock(); defer { lock.unlock() }
        if held { return nil }
        if cold <= Self.warmBytes { return 0 }
        refill(at: clock())
        let short = Double(min(cold, capacity)) - tokens
        return short > 0 ? short / max(perSecond, 1e-9) : 0
    }

    private func refill(at now: Double) {
        tokens = min(Double(capacity), tokens + max(0, now - refilledAt) * perSecond)
        refilledAt = now
    }

    /// The bytes of the networks `ids` names that are out of memory now,
    /// through `weights` (the folder of a weights id). A network not on this
    /// Mac counts nothing: its model fails into "downloading" without reading.
    public static func coldBytes(ids: [String], weights: (String) -> URL?) -> UInt64 {
        var total: UInt64 = 0
        for id in ids {
            guard let dir = weights(id) else { continue }
            // Every network family loads this one file (`TimestralNetwork`,
            // `ChronosNetwork`, `TimesFMNetwork`).
            total += SafeTensors.coldBytes(file: dir.appendingPathComponent("model.safetensors")) ?? 0
        }
        return total
    }

    static func mb(_ bytes: UInt64) -> String { "\(bytes / 1_000_000) MB" }
}
