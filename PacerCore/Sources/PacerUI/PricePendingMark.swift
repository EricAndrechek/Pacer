import PacerCore
import SwiftUI

/// What the "price pending" mark says, apart from the view so it is tested
/// without one. A cost that includes a model with no price yet reads low
/// (that model's share is $0), and the mark says so where the number is,
/// instead of leaving a legal-looking total. The daemon says how many requests
/// are in no cost (`unpriced`), and prices them once it has a price.
public enum PacerPricePending {

    /// The mark's SF Symbol.
    public static let symbol = "hourglass"

    /// Among the models of a cost: one that nobody here can name, as where the daemon was asked by
    /// project or by session. The mark is drawn for it all the same.
    public static let unnamed = ""

    /// The tooltip for a cost that includes `models` (raw ids), or nil when
    /// it includes none, which is also when no mark is drawn.
    public static func help(_ models: [String]) -> String? {
        guard !models.isEmpty else { return nil }
        // Two spellings of one model (a `[1m]` variant, a Bedrock id) are named once.
        var names: [String] = []
        for model in models where model != unnamed {
            let name = pacerModelDisplayName(model)
            if !names.contains(name) { names.append(name) }
        }
        guard !names.isEmpty else {
            return "Part of this has no price yet and is not in it; costs update once one is published"
        }
        return "No price yet for \(names.joined(separator: ", ")); costs update once one is published"
    }
}

/// The quiet mark beside a cost that includes a model with no price yet:
/// a small tertiary glyph with the tooltip `PacerPricePending.help` gives.
/// Draws nothing for an empty `models`, so a caller can always place it.
///
/// `menuBar`: also set the AppKit tooltip, for content hosted in the menu
/// bar's dropdown, where `.help()` does nothing on macOS 26+ (`pacerToolTip`).
public struct PacerPricePendingMark: View {
    let models: [String]
    let size: CGFloat
    let menuBar: Bool

    public init(models: [String], size: CGFloat = 9, menuBar: Bool = false) {
        self.models = models
        self.size = size
        self.menuBar = menuBar
    }

    public var body: some View {
        if let help = PacerPricePending.help(models) {
            let mark = Image(systemName: PacerPricePending.symbol)
                .font(.system(size: size, weight: .semibold))
                .foregroundStyle(.tertiary)
                .help(help)
                .accessibilityLabel(help)
            if menuBar {
                mark.pacerToolTip(help)
            } else {
                mark
            }
        }
    }
}
