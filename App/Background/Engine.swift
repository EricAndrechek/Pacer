import PacerClient
import PacerCore
import PacerFeed
import SwiftUI

/// The app's side of the engine: that one runs, and what the window says when none answers.
enum Engine {
    /// Without what a Claude Code session gives to what it starts: with its `CLAUDE_CONFIG_DIR` the
    /// engine would count only what is there.
    static let agent = BackgroundAgent(environment: PacerProgram.environment())

    /// At launch, and when the switch "Keep counting in the background" was turned.
    @discardableResult
    static func keepCounting() async -> BackgroundAgent.Status {
        await agent.keepCounting(inBackground: PacerPreferences.keepCounting())
    }

    /// Where none answers, one is started without being asked (`BackgroundAgent.recover`). Not at
    /// once: on a busy Mac the first one can take a moment.
    @MainActor
    static func lookAfter() {
        CoreFeed.shared.whenSilent = {
            Task {
                try? await Task.sleep(for: .seconds(5))
                await agent.recover(inBackground: PacerPreferences.keepCounting())
                CoreFeed.shared.start()
            }
        }
    }

    static func startAnew() async {
        await agent.startAnew(inBackground: PacerPreferences.keepCounting())
        await CoreFeed.shared.start()
    }

    /// Whether the one that answers is another Pacer's and older than the app's own, which is asked
    /// only when it is another's: that starts a program.
    static func older(_ answering: EngineBuild?) async -> OlderEngine? {
        guard let answering else { return nil }
        guard case .another = await agent.status().engine else { return nil }
        // After an update it can be the old one of ours, which ends in a moment, and then another
        // one answers.
        try? await Task.sleep(for: .seconds(20))
        let running = await agent.status().engine
        guard !Task.isCancelled, case .another = running, let said = try? await MacSetup.program.run(["--version"]) else { return nil }
        let own = EngineBuild(printed: String(decoding: said.output, as: UTF8.self))
        return OlderEngine(running, answering: answering, own: own)
    }
}

/// Above every tab while no engine answers, or one that is older than the app. The numbers below it
/// stay, with their age.
struct EngineLine: View {
    @State private var isStarting = false
    @State private var older: OlderEngine?

    /// `older` is for a picture, where no other engine is looked for.
    init(older: OlderEngine? = nil) { _older = State(initialValue: older) }

    var body: some View {
        let engine = CoreFeed.shared.engine
        // Always there, or nobody would ask again once another engine answers.
        VStack(spacing: 0) {
            if case .silent = engine {
                line("Pacer's engine is not answering") {
                    Button("Start It Again") {
                        isStarting = true
                        Task {
                            await Engine.startAnew()
                            isStarting = false
                        }
                    }
                    .disabled(isStarting)
                }
            } else if let older {
                line(older.text) {}
            }
        }
        .task(id: engine) {
            guard !LaunchMode.isDiagnosticRun else { return }
            older = nil
            guard case .answering(let build) = engine else { return }
            let found = await Engine.older(build)
            if !Task.isCancelled { older = found }
        }
    }

    private func line(_ text: String, @ViewBuilder button: () -> some View) -> some View {
        HStack(spacing: 8) {
            Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.orange)
            Text(text).fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 12)
            button()
        }
        .font(.callout)
        .padding(.horizontal, 16)
        .padding(.vertical, 8)
        .background(.orange.opacity(0.1))
    }
}
