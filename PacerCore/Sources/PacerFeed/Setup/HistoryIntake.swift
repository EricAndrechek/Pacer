import Foundation
import Observation
import PacerClient
import PacerCore

/// What Pacer reads in before everything is there: Claude Code's whole history, which the daemon
/// does by itself, and then what an older Pacer kept, for which the program is started here, once
/// and only after somebody has pressed "Set Up".
///
/// It goes on without a window, and at the next start where the app was quit meanwhile. An import
/// that is cut off goes on where it stopped.
@MainActor
@Observable
public final class HistoryIntake {
    /// The daemon's last answer.
    public private(set) var store: Store?
    /// For the line under the screen that sets up. Nil once all is here, and before any answer.
    public private(set) var progress: HistoryProgress?
    /// Why what an older Pacer kept is not all here.
    public private(set) var trouble: String?

    @ObservationIgnored private let client: PacerClient
    /// Whether an older Pacer's store is there, and somebody has set this one up.
    @ObservationIgnored private let hasOld: @Sendable () -> Bool
    /// Takes it in, and returns when that has ended.
    @ObservationIgnored private let takeInOld: @Sendable () async throws -> Void
    /// Whether the older Pacer said its alerts.
    @ObservationIgnored private let hadAlerts: @Sendable () -> Bool
    /// They are on here, or somebody has said that they are not to be.
    @ObservationIgnored private var alertsAreSaid = false
    @ObservationIgnored private let pause: Duration
    @ObservationIgnored private var following: Task<Void, Never>?
    @ObservationIgnored private var isTakingIn = false
    /// Once for each start of the app.
    @ObservationIgnored private var hasTried = false
    /// And whenever somebody asks for it.
    @ObservationIgnored private var isAskedFor = false

    public init(client: PacerClient, pause: Duration = .seconds(1), hasOld: @escaping @Sendable () -> Bool,
                hadAlerts: @escaping @Sendable () -> Bool = { false },
                takeInOld: @escaping @Sendable () async throws -> Void) {
        self.client = client
        self.pause = pause
        self.hasOld = hasOld
        self.takeInOld = takeInOld
        self.hadAlerts = hadAlerts
    }

    /// Follows it to its end. Nothing happens when that is already done.
    public func start() {
        guard following == nil else { return }
        following = Task { [weak self] in
            while let self, await self.step() { try? await Task.sleep(for: self.pause) }
            self?.following = nil
        }
    }

    /// After a no.
    public func tryAgain() {
        isAskedFor = true
        trouble = nil
        following?.cancel()
        following = nil
        start()
    }

    /// False once there is nothing more to wait for.
    private func step() async -> Bool {
        guard !Task.isCancelled else { return false }
        // Away for a moment, as while it is replaced. What was known stays.
        guard let store = try? await client.store() else { return true }
        let isDue = await isDue(store)
        if isDue {
            (isTakingIn, hasTried, isAskedFor) = (true, true, false)
            Task { [takeInOld] in
                var failure: String?
                do { try await takeInOld() } catch { failure = SetupTrouble(error).sentence }
                self.isTakingIn = false
                self.trouble = failure
            }
        }
        let goesOn = isTakingIn || store.imported?.doing != nil
        if self.store != store { self.store = store }
        let progress = HistoryProgress(store, waitsForOld: goesOn)
        if self.progress != progress { self.progress = progress }
        if !goesOn, trouble == nil, hasOld(), store.imported?.isWhole != true { trouble = store.imported?.trouble }
        return await !keepAlerts(store) || progress != nil
    }

    /// Alerts stay on for whoever had them on. Only once the import is through, as before it they
    /// would come at percentages that nobody chose, and only where nobody has said anything of them:
    /// in the window that sets Pacer up the switch decides. The import itself leaves them off, as it
    /// can be run beside a Pacer that still says them. False while there is something left to do.
    private func keepAlerts(_ store: Store) async -> Bool {
        guard !alertsAreSaid, let last = store.imported, last.hasSettings ?? last.isWhole, hadAlerts(), hasOld() else { return true }
        do {
            if try await client.setting(.alertsOn).saidAt == nil {
                try await client.set(.alertsOn, to: .bool(true))
                Log.write("Setup", "alerts are on, as they were in the older Pacer")
            }
        } catch {
            // It was there a moment ago, so it is asked again. One that says no says it again, and is
            // asked at the next start.
            if let error = error as? PacerClientError, error.isSilence || error == .busy { return false }
        }
        alertsAreSaid = true
        return true
    }

    private func isDue(_ store: Store) async -> Bool {
        guard store.isRead, hasOld(), store.imported?.doing == nil, !isTakingIn else { return false }
        guard let last = store.imported else { return isAskedFor || !hasTried }
        if last.isWhole { return false }
        if isAskedFor { return true }
        if hasTried { return false }
        // It said why, and says the same again until it is another Pacer.
        guard last.endedAt != nil else { return true }
        guard let now = try? await client.about() else { return false }
        return EngineBuild(now) != EngineBuild(version: last.version, build: last.build)
    }
}
