import Foundation
import Testing
@testable import PacerCore

/// Network weights read back from disk (`ArenaColdReads`): held under memory
/// pressure and for the calm after it, and otherwise bounded by the hour's
/// cold reads. Residency is measured with `mincore`, on files written past
/// the system's cache so they start out of memory.
@Suite("Arena runtime: network cold reads", .serialized)
struct RuntimeColdReadsTests {

    final class Clock: @unchecked Sendable {
        private let lock = NSLock()
        private var t = 1000.0
        var now: Double { lock.lock(); defer { lock.unlock() }; return t }
        func advance(_ s: Double) { lock.lock(); t += s; lock.unlock() }
    }

    final class Lines: @unchecked Sendable {
        private let lock = NSLock()
        private var all: [String] = []
        func add(_ l: String) { lock.lock(); all.append(l); lock.unlock() }
        var logged: [String] { lock.lock(); defer { lock.unlock() }; return all }
    }

    static let mib: UInt64 = 1 << 20

    static func reads(capacity: UInt64 = 1000 * mib, perHour: UInt64 = 360 * mib, clock: Clock,
                      lines: Lines = Lines()) -> ArenaColdReads {
        ArenaColdReads(capacity: capacity, perHour: perHour, clock: { clock.now }, log: { lines.add($0) })
    }

    /// A weights folder whose `model.safetensors` (`bytes` long) was written
    /// with the cache bypassed: out of memory until something reads it.
    static func coldFolder(bytes: Int) throws -> URL {
        let dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("cold-reads-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let file = dir.appendingPathComponent("model.safetensors")
        let fd = open(file.path, O_CREAT | O_TRUNC | O_WRONLY, 0o600)
        #expect(fd >= 0)
        defer { close(fd) }
        _ = fcntl(fd, F_NOCACHE, 1)
        let chunk = [UInt8](repeating: 7, count: 1 << 20)
        var left = bytes
        while left > 0 {
            let n = min(left, chunk.count)
            _ = chunk.withUnsafeBytes { write(fd, $0.baseAddress, n) }
            left -= n
        }
        fsync(fd)
        return dir
    }

    // MARK: Residency

    /// `mincore` sees a file's pages wherever they are cached: a file written
    /// past the cache is all out of memory, and once read, none of it is.
    @Test func residencyIsWhatReadingItWouldCost() throws {
        let dir = try Self.coldFolder(bytes: 8 << 20)
        defer { try? FileManager.default.removeItem(at: dir) }
        let file = dir.appendingPathComponent("model.safetensors")
        let before = try #require(SafeTensors.coldBytes(file: file))
        // Written past the cache: (nearly) all of it is out of memory.
        #expect(before >= UInt64(7 << 20))
        #expect(before <= UInt64(8 << 20))
        _ = try Data(contentsOf: file)
        #expect(SafeTensors.coldBytes(file: file) == 0)
        #expect(ArenaColdReads.coldBytes(ids: ["acme/net@1"], weights: { _ in dir }) == 0)
        // A network not on this Mac reads nothing.
        #expect(ArenaColdReads.coldBytes(ids: ["acme/net@1"], weights: { _ in nil }) == 0)
        #expect(SafeTensors.coldBytes(file: dir.appendingPathComponent("missing")) == nil)
    }

    // MARK: The bucket

    /// A network in memory runs free; one out of memory takes what it will
    /// read, waits once the hour's reads cannot cover it (said once), and
    /// runs again when they can.
    @Test func coldReadsComeOutOfTheHoursBytes() {
        let clock = Clock(), lines = Lines()
        let r = Self.reads(clock: clock, lines: lines)
        #expect(r.admit(cold: 0) == .run)
        #expect(r.admit(cold: ArenaColdReads.warmBytes) == .run)
        #expect(r.available == 1000 * Self.mib)
        #expect(r.admit(cold: 800 * Self.mib) == .run)
        #expect(r.available == 200 * Self.mib)
        #expect(r.bytesRead == 800 * Self.mib)
        #expect(lines.logged.isEmpty)
        #expect(r.admit(cold: 800 * Self.mib) == .cold(needed: 800 * Self.mib, available: 200 * Self.mib))
        #expect(r.admit(cold: 800 * Self.mib) == .cold(needed: 800 * Self.mib, available: 200 * Self.mib))
        #expect(lines.logged.count == 1)
        #expect(lines.logged[0].hasPrefix("cold reads: holding network models: 838 MB"))
        // 600 MB more at 360 MB an hour: 100 minutes.
        #expect(r.wait(cold: 800 * Self.mib) == 6000)
        clock.advance(5999)
        #expect(r.admit(cold: 800 * Self.mib) != .run)
        clock.advance(1)
        #expect(r.admit(cold: 800 * Self.mib) == .run)
        #expect(lines.logged.count == 2)
        #expect(lines.logged[1].hasPrefix("cold reads: reading back 838 MB"))
        // Never more than it holds.
        clock.advance(100 * 3600)
        #expect(r.available == 1000 * Self.mib)
        // More than it can ever hold asks for all of it, not forever.
        #expect(r.admit(cold: 5000 * Self.mib) == .run)
        #expect(r.available == 0)
    }

    /// Memory pressure holds every network whatever the bucket holds; the
    /// user's own ask runs anyway and its read still counts.
    @Test func pressureHoldsEveryNetworkButTheUsersAsk() {
        let clock = Clock()
        let r = Self.reads(clock: clock)
        r.lowMemory = true
        #expect(r.admit(cold: 0) == .lowMemory)
        #expect(r.wait(cold: 0) == nil)
        #expect(r.admit(cold: 300 * Self.mib, force: true) == .run)
        #expect(r.available == 700 * Self.mib)
        // Forced past what it holds: taken, and the next one waits for it.
        #expect(r.admit(cold: 900 * Self.mib, force: true) == .run)
        r.lowMemory = false
        #expect(r.admit(cold: 100 * Self.mib) == .cold(needed: 100 * Self.mib, available: 0))
        #expect(r.admit(cold: 0) == .run)
    }

    /// A model that names no weights never asks; one that does is measured
    /// through its weights folder, children included.
    @Test func onlyModelsThatNameWeightsAsk() throws {
        let dir = try Self.coldFolder(bytes: 40 << 20)
        defer { try? FileManager.default.removeItem(at: dir) }
        let plain = ArenaModelSpec(name: "test-plain", targets: [.meterFiveHour]) { _ in fatalError() }
        let net = ArenaModelSpec(name: "test-net", targets: [.meterFiveHour], weights: ["acme/net@1"]) { _ in fatalError() }
        let parent = ArenaModelSpec(name: "test-parent", targets: [.meterFiveHour], children: ["test-net"]) { _ in
            fatalError()
        }
        let runner = ArenaRunner(registry: [plain, net, parent])
        let clock = Clock()
        let r = Self.reads(capacity: 100 * Self.mib, clock: clock)
        r.lowMemory = true
        #expect(r.admit(model: "test-plain", runner: runner, weights: { _ in dir }) == .run)
        #expect(r.admit(model: "test-net", runner: runner, weights: { _ in dir }) == .lowMemory)
        #expect(r.admit(model: "test-parent", runner: runner, weights: { _ in dir }) == .lowMemory)
        r.lowMemory = false
        // 40 MB out of memory, 20 MB in the bucket.
        #expect(r.admit(cold: 80 * Self.mib, force: true) == .run)
        guard case .cold(let needed, _) = r.admit(model: "test-parent", runner: runner, weights: { _ in dir }) else {
            Issue.record("a cold network the bucket cannot cover ran")
            return
        }
        #expect(needed > ArenaColdReads.warmBytes)
    }

    // MARK: The policy and the governor

    /// Networks are held at warning and critical and for the calm after
    /// either, not by a speed-up, and come back once memory is calm.
    @Test func networksWaitForTheCalm() {
        typealias Policy = ArenaBudgetPolicy
        let idle = RuntimeBudgetGovernorTests.signals()
        let calm = ArenaMemoryHold.calmSeconds
        func hold(_ steps: [(MemoryPressure.Level, Double)]) -> ArenaMemoryHold {
            var h = ArenaMemoryHold()
            for (level, t) in steps { h.step(level: level, now: t) }
            return h
        }
        func networks(_ h: ArenaMemoryHold, now: Double, spedUp: Bool = false) -> Bool {
            Policy.decide(idle, spedUp: spedUp, hold: h, now: now, maxWorkers: 4, shareRate: 0.2).networks
        }
        #expect(networks(hold([(.normal, 0)]), now: 0))
        #expect(!networks(hold([(.warning, 0)]), now: 0))
        #expect(!networks(hold([(.warning, 0)]), now: 10_000))
        #expect(!networks(hold([(.critical, 0)]), now: 0))
        let eased = hold([(.warning, 0), (.normal, 100)])
        #expect(!networks(eased, now: 100 + calm - 1))
        #expect(networks(eased, now: 100 + calm))
        // The user's speed-up goes on under a warning, bounded by cold reads.
        #expect(networks(hold([(.warning, 0)]), now: 0, spedUp: true))
        // Critical pauses everything, sped up or not.
        #expect(!networks(hold([(.critical, 0)]), now: 0, spedUp: true))
        // The rest of the decision is what it was.
        let w = Policy.decide(idle, hold: hold([(.warning, 0)]), now: 0, shareRate: 0.2)
        #expect(w.mode == .share(.lowMemory) && w.workers == 1 && w.liveLane == .picksOnly)
    }

    /// The governor sets the hold on the shared budget and says so, before
    /// the budget line, once each way.
    @Test func theGovernorHoldsNetworksAndSaysSo() {
        let script = RuntimeBudgetTests.Script()
        let budget = ArenaCPUBudget(rate: 0.2, burst: 0, clock: script.clock)
        let pressure = MemoryPressure()
        let clock = RuntimeMemoryHoldTests.Clock()
        let s = RuntimeBudgetGovernorTests.Signals()
        s.set(RuntimeBudgetGovernorTests.signals(idle: 1))
        let g = ArenaBudgetGovernor(budget: budget, shareRate: 0.2, fullRate: 1, pressure: pressure,
                                    now: { clock.now }, read: { s.get() }, log: { s.log($0) })
        g.evaluate()
        #expect(!budget.coldReads.lowMemory)
        #expect(s.logged == ["budget: 20% of a core (in use)"])
        pressure.set(.warning)
        g.evaluate()
        #expect(budget.coldReads.lowMemory)
        // The everyday share already: no budget line, only the hold's.
        #expect(s.logged.last == "networks held: low memory (warning); models that run a network wait")
        pressure.set(.normal)
        g.evaluate()
        #expect(budget.coldReads.lowMemory)
        clock.advance(ArenaMemoryHold.calmSeconds)
        g.evaluate()
        #expect(!budget.coldReads.lowMemory)
        #expect(s.logged.filter { $0.hasPrefix("networks") }.count == 2)
        #expect(s.logged.contains("networks resumed: memory calm for 120 s"))
    }

    // MARK: The live lane

    final class Ran: @unchecked Sendable {
        nonisolated(unsafe) static var names: [String] = []
        static let lock = NSLock()
        static func reset() { lock.lock(); names = []; lock.unlock() }
        static var all: [String] { lock.lock(); defer { lock.unlock() }; return names }
    }

    final class Probe: ArenaModel {
        let name: String
        init(context: ArenaContext) { name = context.spec.name }
        func fit(_ history: ArenaHistory) { Ran.lock.lock(); Ran.names.append(name); Ran.lock.unlock() }
        func forecast(_ request: ArenaRequest) throws -> ArenaForecast {
            ArenaForecast(byKey: Dictionary(uniqueKeysWithValues: request.targets.map {
                ($0.key, ArenaTargetForecast.point(Array(repeating: 10, count: $0.grid.count)))
            }))
        }
    }

    /// Under pressure the lane runs the models that read nothing and holds
    /// the network ones, keeping their lines; the compare sheet's ask runs.
    /// Out of pressure, a network out of memory waits for the hour's reads.
    @Test func theLiveLaneHoldsNetworkModels() async throws {
        typealias E = RuntimeEngineTests
        let container = try E.seeded()
        let dir = try Self.coldFolder(bytes: 48 << 20)
        defer { try? FileManager.default.removeItem(at: dir) }
        let specs = [
            ArenaModelSpec(name: "test-net", targets: E.meters, weights: ["acme/net@1"]) { Probe(context: $0) },
            ArenaModelSpec(name: "test-plain", targets: E.meters) { Probe(context: $0) },
            ArenaModelSpec(name: "test-net-2", targets: E.meters, weights: ["acme/net@1"]) { Probe(context: $0) },
        ]
        let rt = ArenaRuntime(container: container, roster: ArenaRoster(registry: specs), weights: { _ in dir },
                              config: E.noSleep(), progress: ArenaScoringProgressBoard(), pressure: MemoryPressure(),
                              onRecordLanded: { _, _ in }, onLiveLanded: { _ in })
        let binding = ArenaWindowBinding(account: E.account, windowKey: "five_hour", target: .meterFiveHour, cap: nil)
        Ran.reset()
        rt.budget.coldReads.lowMemory = true
        await rt.live.submit([ArenaLiveRequest(binding: binding, resetsAt: E.now.addingTimeInterval(3 * 3600),
                                               latestReadingAt: E.now, models: ["test-net", "test-plain"])])
        await rt.live.settle()
        #expect(Ran.all == ["test-plain"])
        let key = ArenaLiveCache.Key(account: E.account, windowKey: "five_hour", model: "test-net")
        #expect(rt.cache.entry(key) == nil)
        #expect(rt.cache.failure(key) == nil)

        // The sheet's ask is the user's: it runs.
        Ran.reset()
        await rt.live.makeNow(ArenaLiveRequest(binding: binding, resetsAt: E.now.addingTimeInterval(3 * 3600),
                                               latestReadingAt: E.now, models: ["test-net"]))
        #expect(Ran.all == ["test-net"])

        // No pressure, but the hour's reads are spent: still held. (The
        // probe reads nothing, so its file is still out of memory.)
        rt.budget.coldReads.lowMemory = false
        _ = rt.budget.coldReads.admit(cold: ArenaColdReads.capacityBytes, force: true)
        #expect(rt.budget.coldReads.available == 0)
        Ran.reset()
        await rt.live.submit([ArenaLiveRequest(binding: binding, resetsAt: E.now.addingTimeInterval(3 * 3600),
                                               latestReadingAt: E.now, models: ["test-net-2"])])
        await rt.live.settle()
        #expect(Ran.all.isEmpty)
        #expect(rt.cache.entry(ArenaLiveCache.Key(account: E.account, windowKey: "five_hour", model: "test-net-2")) == nil)
    }

    final class Counter: @unchecked Sendable {
        private let lock = NSLock()
        private var n = 0
        func next() -> Int { lock.lock(); defer { lock.unlock() }; n += 1; return n }
    }

    /// The grader's worker waits before a network model, with no CPU, until
    /// the hold lifts; a stop ends the wait; a model that names no weights
    /// never waits.
    @Test func theGraderWaitsForTheNetworksAndStops() throws {
        typealias E = RuntimeEngineTests
        let container = try E.seeded()
        let specs = [
            ArenaModelSpec(name: "test-net", targets: E.meters, weights: ["acme/net@1"]) { Probe(context: $0) },
            ArenaModelSpec(name: "test-plain", targets: E.meters) { Probe(context: $0) },
        ]
        let rt = ArenaRuntime(container: container, roster: ArenaRoster(registry: specs), weights: { _ in nil },
                              config: E.noSleep(), progress: ArenaScoringProgressBoard(), pressure: MemoryPressure(),
                              onRecordLanded: { _, _ in }, onLiveLanded: { _ in })
        let runner = ArenaRunner(registry: specs)
        rt.budget.coldReads.lowMemory = true
        let checks = Counter()
        #expect(!rt.scorer.awaitNetworks("test-net", runner: runner, stopped: { checks.next() > 3 }))
        #expect(rt.scorer.awaitNetworks("test-plain", runner: runner, stopped: { false }))
        let budget = rt.budget
        DispatchQueue.global().asyncAfter(deadline: .now() + 0.3) { budget.coldReads.lowMemory = false }
        let began = Date()
        #expect(rt.scorer.awaitNetworks("test-net", runner: runner, stopped: { false }))
        #expect(Date().timeIntervalSince(began) <= ArenaRecordScorer.networkRecheck + 1)
    }

    /// The calibration layer's network answers survive a warning (making
    /// them again is forward passes over evicted weights) and go at critical.
    @Test func theCalibrationCacheOutlastsAWarning() throws {
        typealias E = RuntimeEngineTests
        let container = try E.seeded()
        let pressure = MemoryPressure()
        let rt = ArenaRuntime(container: container, roster: ArenaRoster(registry: []), weights: { _ in nil },
                              config: E.noSleep(), progress: ArenaScoringProgressBoard(), pressure: pressure,
                              onRecordLanded: { _, _ in }, onLiveLanded: { _ in })
        let key = FMCalCutCache.Key(tag: "cold-reads-test|\(UUID().uuidString)", context: [1, 2, 3])
        FMCalCutCache.shared.put(key, FMCalCutCache.Entry(lv: [0.5], rows: [[1]]))
        pressure.set(.warning)
        #expect(FMCalCutCache.shared.get(key) != nil)
        pressure.set(.normal)
        pressure.set(.critical)
        #expect(FMCalCutCache.shared.get(key) == nil)
        pressure.set(.normal)
        _ = rt
    }

    @Test func aHeldRoundSaysWhy() {
        var r = ArenaLiveForecaster.Round()
        r.held = 2
        r.heldFor = .lowMemory
        #expect(r.line(wall: 0.5) == "live round: 0 made (0 picks), 0 skipped, 0 failed, 2 held (networks: low memory), "
                + "0.0 CPU s in 0.5 s")
        r.heldFor = .cold(needed: 837_271_648, available: 120_000_000)
        r.made = 1
        #expect(r.line(wall: 1)?.contains("2 held (networks: 837 MB to read back, 120 MB left)") == true)
    }
}
