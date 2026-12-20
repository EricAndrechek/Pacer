import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// "Today's traffic": which kinds of token the day's cost came from. Cost and tokens as a whole are
/// on the tile above, and so not here again.
struct TodayDetailsCard: View {
    /// Nil until the engine answered.
    let today: TodaysParts?

    var body: some View {
        PacerCard("Today's traffic", trailing: {
            if let today {
                HStack(spacing: 8) {
                    if !today.isEmpty {
                        let models = "\(today.models.count) model\(today.models.count == 1 ? "" : "s")"
                        Text(models)
                            .font(.system(size: 11, weight: .medium))
                            .foregroundStyle(.secondary)
                            .help("\(pacerTokensExact(today.whole.tokens.all)) tokens across \(models)")
                    }
                    Text(today.day)
                        .font(.system(size: 11, design: .monospaced))
                        .foregroundStyle(.secondary)
                }
            }
        }) {
            if let today, !today.isEmpty {
                PacerCostBreakdownView(today.whole)
            } else {
                Text("No usage logged today yet. Pacer will write within seconds of any Claude Code activity.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .opacity(today == nil ? 0 : 1)
            }
        }
    }
}
