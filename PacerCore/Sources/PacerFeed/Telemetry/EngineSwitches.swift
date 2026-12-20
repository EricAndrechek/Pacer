import Foundation
import Observation
import PacerClient
import PacerCore

/// Brings the engine's two switches to what the app's are, which are the ones for both
/// (`core/docs/reports.md`, "In the Mac app"): at each launch and at each click.
///
/// By the program's own command. It also deletes what the engine still has to send, and has done that
/// when it ends. Until it was said once, the engine in an app sends nothing, so nothing has to be
/// said in time.
@MainActor
@Observable
public final class EngineSwitches {
    /// Why the engine does not know of the last click, in a sentence. It is told again until it does.
    public private(set) var trouble: String?

    @ObservationIgnored private let wanted: () -> (crashes: Bool, usage: Bool)
    @ObservationIgnored private let run: @Sendable ([String]) async throws -> PacerProgram.Ended
    @ObservationIgnored private let pause: Duration
    @ObservationIgnored private var bringing: Task<Void, Never>?
    @ObservationIgnored private var isAskedAgain = false
    @ObservationIgnored private var retry: Task<Void, Never>?

    /// `wanted` is asked each time, so that the last click is what holds.
    public init(pause: Duration = .seconds(60), wanted: @escaping () -> (crashes: Bool, usage: Bool),
                run: @escaping @Sendable ([String]) async throws -> PacerProgram.Ended) {
        (self.pause, self.wanted, self.run) = (pause, wanted, run)
    }

    /// One command at a time, as two that write the same file could end in the wrong order.
    public func bring() {
        retry?.cancel()
        isAskedAgain = true
        guard bringing == nil else { return }
        bringing = Task {
            while isAskedAgain {
                isAskedAgain = false
                let failure = await bringNow()
                if trouble != failure { trouble = failure }
            }
            bringing = nil
            guard trouble != nil else { return }
            retry = Task { [pause] in
                try? await Task.sleep(for: pause)
                if !Task.isCancelled { bring() }
            }
        }
    }

    /// The sentence of the first that failed. The other is said all the same.
    private func bringNow() async -> String? {
        let wanted = wanted()
        var failure: String?
        // What is to be off comes first.
        for (name, isOn) in [("crashes", wanted.crashes), ("usage", wanted.usage)].sorted(by: { !$0.1 && $1.1 }) {
            do {
                let ended = try await run(["telemetry", name, isOn ? "on" : "off"])
                guard ended.code == 0 else { throw PacerProgramError.failed(ended.errors) }
            } catch PacerProgramError.missing {
                // No engine, so nobody who could send.
                return nil
            } catch {
                failure = failure ?? (error as? PacerProgramError)?.sentence ?? error.localizedDescription
            }
        }
        return failure
    }
}
