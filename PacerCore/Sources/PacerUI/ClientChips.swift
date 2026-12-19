import SwiftUI

/// One client active on an account (#245): a Desktop install, a pinned
/// profile. A plain value so any screen can hold one.
public struct PacerClientChip: Equatable, Hashable, Identifiable, Sendable {
    public let id: String
    public let label: String
    public let help: String

    public init(id: String, label: String, help: String) {
        self.id = id
        self.label = label
        self.help = help
    }
}

/// The clients active on an account, as compact chips. Renders nothing when
/// there are none, so a screen can always place it.
public struct PacerClientChips: View {
    public let chips: [PacerClientChip]

    public init(_ chips: [PacerClientChip]) { self.chips = chips }

    public var body: some View {
        HStack(spacing: 4) {
            ForEach(chips) { chip in
                Chip(text: chip.label, tint: .green, size: .compact)
                    .help(chip.help)
            }
        }
    }
}
