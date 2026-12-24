import SwiftUI

/// Spent so far → where it will likely end, in the fill-on-a-track grammar of the budget bar, as
/// Pacer 0.9 drew it under the Today tile: the projection in words above the track's end, the
/// calibrated range and the record in the tooltip.
///
/// Without 0.9's "$X spent" on the left: the tile's big number above says that, and a page writes
/// one number once. `SpendProgressTrack` is the bar without its words.
public struct SpendProgressBar: View {
    private let spent: Double
    /// Never under `spent`: callers clamp.
    private let projected: Double
    private let projectedLabel: String
    private let help: String

    public init(spent: Double, projected: Double, projectedLabel: String, help: String = "") {
        self.spent = spent
        self.projected = projected
        self.projectedLabel = projectedLabel
        self.help = help
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            HStack(spacing: 4) {
                Spacer(minLength: 0)
                Text(projectedLabel)
                    .font(.system(size: 10, weight: .medium))
                    .foregroundStyle(.secondary)
                    .monospacedDigit()
                    .lineLimit(1)
            }
            SpendProgressTrack(spent: spent, projected: projected)
        }
        .modifier(OptionalHelp(text: help))
    }
}

/// The spent → projected bar on its own: the filled share of the track is `spent` over
/// `projected`.
public struct SpendProgressTrack: View {
    private let spent: Double
    /// Never under `spent`: callers clamp.
    private let projected: Double

    /// The bar's height, for a caller that holds its room before it draws.
    public static let height: CGFloat = 5

    public init(spent: Double, projected: Double) {
        self.spent = spent
        self.projected = projected
    }

    public var body: some View {
        GeometryReader { geo in
            // In steps: Xcode 16 finds mixed CGFloat and Double arithmetic ambiguous.
            let ratio: Double = projected > 0 ? min(1, max(0, spent / projected)) : 0
            let fill: CGFloat = max(4, geo.size.width * CGFloat(ratio))
            ZStack(alignment: .leading) {
                Capsule()
                    .fill(Color.accentColor.opacity(0.18))
                Capsule()
                    .fill(Color.accentColor)
                    .frame(width: fill)
            }
        }
        .frame(height: Self.height)
    }
}
