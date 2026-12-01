import SwiftUI
import SwiftData
import PacerCore
import PacerUI

/// First-run welcome banner. Renders at the top of the dashboard while
/// the SwiftData store has zero `TokenSample` and zero `RateLimitSample`
/// rows; disappears the moment any data lands. We deliberately don't
/// add a "dismiss" action — the goal is to communicate state, not
/// persist UI chrome.
///
/// Visually it's a tinted banner rather than a full-fat card so it
/// reads as ephemeral and doesn't compete with the hero strip below.
struct WelcomeCard: View {
    /// Read in `body`. Nil until the store has answered, which draws nothing:
    /// a launch with data never flashes the banner.
    @State private var probe = FirstDataProbe.shared

    private var showsWelcome: Bool { probe.hasAnyData == false }

    var body: some View {
        if !showsWelcome {
            EmptyView()
        } else {
            HStack(alignment: .top, spacing: 16) {
                Image("PacerLogo")
                    .resizable()
                    .interpolation(.high)
                    .frame(width: 40, height: 40)
                VStack(alignment: .leading, spacing: 6) {
                    Text("Welcome to Pacer")
                        .font(.title3)
                        .fontWeight(.semibold)
                    Text("Tracking your Claude Code usage in realtime. On first launch Pacer scans every JSONL transcript in `~/.claude/projects` so you start with the data you already have. Numbers will appear within seconds of any Claude Code activity.")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
                Spacer(minLength: 0)
            }
            .padding(20)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(
                RoundedRectangle(cornerRadius: PacerDesign.cardCornerRadius, style: .continuous)
                    .fill(Color.accentColor.opacity(0.06))
            )
            .overlay(
                RoundedRectangle(cornerRadius: PacerDesign.cardCornerRadius, style: .continuous)
                    .stroke(Color.accentColor.opacity(0.18), lineWidth: 1)
            )
        }
    }
}

/// Whether the store holds any turn or any rate-limit reading: the welcome
/// banner's question, answered off the main actor.
///
/// The card held two one-row `@Query` probes. SwiftData re-ran them on the
/// main thread after every scan cycle's save and every poll's, all day, with
/// every display asleep too (#428), to answer a question whose answer turns
/// to yes once and never back. So this asks at launch and, while the answer
/// is no, again after each write of either kind (the raw signals: the answer
/// moves once, so there is nothing to hold for a wake), and stops at yes.
@MainActor
@Observable
final class FirstDataProbe {
    static let shared = FirstDataProbe()

    /// Nil until the first answer.
    private(set) var hasAnyData: Bool?

    @ObservationIgnored private var task: Task<Void, Never>?

    /// Answer from `container`, now and after each write until yes.
    /// Idempotent; `AppBackgroundService` starts it with the store.
    func start(container: ModelContainer) {
        guard task == nil else { return }
        task = Task { [weak self] in
            while !Task.isCancelled {
                let before = Self.writes
                let found = await Task.detached(priority: .utility) {
                    RollupRows.hasAnyData(in: ModelContext(container))
                }.value
                guard let self else { return }
                // Nil: the read failed; keep the answer and ask again after
                // the next write.
                if let found, self.hasAnyData != found { self.hasAnyData = found }
                if found == true { return }
                // A write that landed during the read: read again rather than
                // wait for the next one, which may be a while.
                if Self.writes != before { continue }
                await Self.nextWrite()
            }
        }
    }

    private static var writes: [UInt64] {
        [SampleWriteSignal.shared.generation, RateLimitWriteSignal.shared.generation]
    }

    /// Returns at the next write of turns or rate-limit rows. Armed in the
    /// same main-actor turn as the check above, so none falls between.
    private static func nextWrite() async {
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            withObservationTracking {
                _ = SampleWriteSignal.shared.generation
                _ = RateLimitWriteSignal.shared.generation
            } onChange: {
                continuation.resume()
            }
        }
    }
}
