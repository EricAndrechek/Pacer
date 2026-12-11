import Foundation
import SwiftData

/// Starts an early fit (`SpendMeterFitWorker.fitEarly`, #613) when an
/// account's readings land: at most once per `minInterval` per account, one
/// at a time per account, off the main actor, and only once the app has run
/// today's daily fit.
///
/// **Where it is called.** The poller, after the save that writes a poll's
/// readings (`OAuthPoller.recordPoll`). That costs the poll a lock and a
/// dictionary lookup; everything else (the fit probe, the reads, the fit)
/// runs in a detached task with its own model actor, as the daily job does.
/// An account with a strong fit for every window it reports costs one fit
/// probe per window every `minInterval` and nothing more. A young window is
/// fitted on this same throttle whether or not a tier rate covers it (#633).
///
/// **Not during a history rebuild**, checked when a pass starts (see
/// `readingsLanded`).
///
/// **Armed by the app.** Nothing starts until `arm(day:)` names today: the
/// app arms it once its daily fit has run for the day (or found it already
/// done). An early fit writes today's row, and a row for today written first
/// would make `SpendMeterFitWorker.runIfDue` skip every account's daily fit.
/// A test process never arms `shared`, so a poller under test starts nothing.
public final class SpendMeterEarlyFit: @unchecked Sendable {

    public static let shared = SpendMeterEarlyFit()

    /// The most often one account is looked at. A new login's first fit
    /// lands within this of its data allowing one.
    public static let minInterval: TimeInterval = 15 * 60

    private let lock = NSLock()
    private var armedDay: String?
    private var lastStart: [String: Date] = [:]
    private var running: Set<String> = []

    public init() {}

    /// The local day whose daily fit has run, or nil to start nothing.
    public func arm(day: String?) {
        lock.lock(); defer { lock.unlock() }
        armedDay = day
    }

    /// Whether an early fit for `account` may start at `now`, recording it
    /// as started when it may. In memory only.
    func claim(account: String, now: Date, timeZone: TimeZone = .current) -> Bool {
        lock.lock(); defer { lock.unlock() }
        guard let armedDay, armedDay == TokenSample.formatDate(now, timeZone: timeZone),
              !running.contains(account) else { return false }
        if let last = lastStart[account], now.timeIntervalSince(last) < Self.minInterval { return false }
        lastStart[account] = now
        running.insert(account)
        return true
    }

    func finish(account: String) {
        lock.lock(); defer { lock.unlock() }
        running.remove(account)
    }

    /// Readings of `windows` (the keys a fit is stored under: the fixed
    /// windows and the model-scoped caps) just landed for `account`.
    public func readingsLanded(account: String, windows: [String], container: ModelContainer,
                               now: Date = Date()) {
        guard !windows.isEmpty, claim(account: account, now: now) else { return }
        Task.detached(priority: .utility) { [self] in
            defer { finish(account: account) }
            // Not while the scan rebuilds history: the hourly rollup the fit
            // reads is half-built then. The next look, `minInterval` on, tries
            // again. Checked once, as a pass starts, as the daily job checks
            // it: a rebuild that begins during the pass's few milliseconds is
            // not seen, and its fit stands until the next pass refits it (an
            // early row is refitted every pass) or the daily fit replaces it.
            let rebuilding = await MainActor.run { HistoryRebuildStatus.shared.step != nil }
            guard !rebuilding else { return }
            do {
                let entries = try await SpendMeterFitWorker(modelContainer: container)
                    .fitEarly(account: account, windows: windows, now: now)
                if entries.contains(where: \.wrote) {
                    await MainActor.run { LiveMeterBoard.shared.refresh() }
                }
            } catch {
                Log.write("SpendMeterFit", "\(account.suffix(4)): early fit failed: \(error)")
            }
        }
    }
}
