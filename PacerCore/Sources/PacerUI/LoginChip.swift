import PacerCore
import SwiftUI

/// When an account's login ends, that it ended or that it is signed out, beside its name: "login
/// ends Fri 8:15 PM", "signed out". Its tooltip says how to sign in again.
///
/// One value for the pace card, Settings and the menu, so that the three say it in the same words
/// and the same colours.
public struct PacerLoginChip: Equatable, Sendable {
    public enum Kind: Equatable, Sendable {
        /// Its end is further away: only Settings says it, for whoever wants to plan.
        case later
        /// Within a few days of its end.
        case ending
        /// Its end passed. Its sessions go on until the last token it gave ends.
        case ended
        /// Its sessions stopped.
        case signedOut
    }

    public let kind: Kind
    public let text: String
    /// "Renew with `cswap login 1`".
    public let help: String

    public init(kind: Kind, text: String, help: String) {
        self.kind = kind
        self.text = text
        self.help = help
    }

    /// Of the ramp every limit is drawn in: orange for what is coming, red for what stopped. Quiet
    /// where nothing has to be done yet.
    public var color: Color {
        switch kind {
        case .later: .secondary
        case .ending, .ended: UsageBand.orange.color
        case .signedOut: UsageBand.red.color
        }
    }
}

/// A `PacerLoginChip` as a compact chip, beside an account's name. Renders nothing for nil, so a
/// screen can always place it.
public struct PacerLoginItem: View {
    public let chip: PacerLoginChip?

    public init(_ chip: PacerLoginChip?) { self.chip = chip }

    public var body: some View {
        if let chip {
            Chip(text: chip.text, tint: chip.color, size: .compact)
                .help(chip.help)
        }
    }
}
