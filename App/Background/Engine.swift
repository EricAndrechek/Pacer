import PacerCore
import PacerFeed
import SwiftUI

/// The app's side of the engine: that one runs, and what the window says when none answers.
enum Engine {
    static let agent = BackgroundAgent()

    /// At launch, and when the switch "Keep counting in the background" was turned.
    @discardableResult
    static func keepCounting() async -> BackgroundAgent.Status {
        await agent.keepCounting(inBackground: PacerPreferences.keepCounting())
    }

    static func startAnew() async {
        await agent.startAnew(inBackground: PacerPreferences.keepCounting())
        await CoreFeed.shared.start()
    }
}

/// Above every tab while no engine answers. The numbers below it stay, with their age.
struct EngineLine: View {
    @State private var isStarting = false

    var body: some View {
        if case .silent = CoreFeed.shared.engine {
            HStack(spacing: 8) {
                Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.orange)
                Text("Pacer's engine is not answering")
                Spacer(minLength: 12)
                Button("Start It Again") {
                    isStarting = true
                    Task {
                        await Engine.startAnew()
                        isStarting = false
                    }
                }
                .disabled(isStarting)
            }
            .font(.callout)
            .padding(.horizontal, 16)
            .padding(.vertical, 8)
            .background(.orange.opacity(0.1))
        }
    }
}
