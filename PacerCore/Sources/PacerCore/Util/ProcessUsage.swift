import Darwin
import Foundation

/// What this process has cost so far, as the system counts it: one reading
/// for the `[Memory]` line and for the off-screen render's cost report.
public struct ProcessUsage: Sendable, Equatable {
    /// Processor time spent by this process, user and system together.
    public var processorSeconds: Double
    /// `phys_footprint`: what Activity Monitor's Memory column shows and what
    /// the system's memory pressure charges this process for.
    public var footprint: UInt64
    /// The highest `footprint` has been since launch.
    public var peakFootprint: UInt64

    public init(processorSeconds: Double, footprint: UInt64, peakFootprint: UInt64) {
        self.processorSeconds = processorSeconds
        self.footprint = footprint
        self.peakFootprint = peakFootprint
    }

    /// Read it now: one system call, cheap enough for a timer.
    public static func now() -> ProcessUsage {
        var usage = rusage_info_v4()
        _ = withUnsafeMutablePointer(to: &usage) {
            $0.withMemoryRebound(to: rusage_info_t?.self, capacity: 1) { proc_pid_rusage(getpid(), RUSAGE_INFO_V4, $0) }
        }
        var ticks = mach_timebase_info_data_t()
        mach_timebase_info(&ticks)
        let spent = Double(usage.ri_user_time + usage.ri_system_time) * Double(ticks.numer) / Double(ticks.denom)
        return ProcessUsage(processorSeconds: spent / 1e9, footprint: usage.ri_phys_footprint,
                            peakFootprint: usage.ri_lifetime_max_phys_footprint)
    }

    /// `footprint 412 MB peak 2190 MB`: the `[Memory]` line's text, as 0.9 wrote
    /// its head (megabytes of 10^6 bytes, rounded), so one grep reads both.
    public static func memoryLine(footprint: UInt64, peak: UInt64) -> String {
        "footprint \(megabytes(footprint)) MB peak \(megabytes(peak)) MB"
    }

    static func megabytes(_ bytes: UInt64) -> Int { Int((Double(bytes) / 1_000_000).rounded()) }
}

/// Writes the app's own memory to the log at launch and then once an hour, so
/// a regression shows in `Pacer.err.log` and not only in Activity Monitor. The
/// engine logs its own.
public enum MemoryLog {
    public static let interval: Duration = .seconds(60 * 60)

    /// A task that writes the line now and every `interval` after, off the main
    /// actor. Cancel it to stop; it sleeps in between, so it wakes nothing else.
    public static func start() -> Task<Void, Never> {
        Task.detached(priority: .utility) {
            while !Task.isCancelled {
                write()
                try? await Task.sleep(for: interval)
            }
        }
    }

    static func write() {
        let usage = ProcessUsage.now()
        Log.write("Memory", ProcessUsage.memoryLine(footprint: usage.footprint, peak: usage.peakFootprint))
    }
}
