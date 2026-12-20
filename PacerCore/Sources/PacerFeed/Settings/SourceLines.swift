import PacerClient

/// How what Pacer counts and reads from is doing, as `pacer doctor` says it, in the words of
/// Settings.
public struct SourceLines: Equatable, Sendable {
    public struct Line: Equatable, Sendable, Identifiable {
        public let id: Int
        /// Empty where the one before has the same.
        public let title: String
        public let text: String
        public let state: DoctorAnswer.Check.State
        /// What to type in a terminal.
        public let commands: [String]
    }

    public let lines: [Line]

    /// In this order. What else it looks at has a card of its own, or is the engine's.
    private static let shown: [(about: String, title: String)] = [
        ("transcripts", "Claude Code's history"),
        ("claude", "Claude Code"),
        ("plugin", "Plugin"),
        ("statusline", "Statusline"),
        ("limits", "Limits"),
        ("keychain", "Keychain"),
        ("requests", "Other clients"),
        ("time", "Clock"),
    ]

    public init(_ answer: DoctorAnswer) {
        var lines: [Line] = []
        for (about, title) in Self.shown {
            for (place, check) in answer.checks.filter({ $0.about == about }).enumerated() {
                lines.append(Line(
                    id: lines.count, title: place == 0 ? title : "", text: check.text, state: check.state,
                    commands: check.run ?? []))
            }
        }
        self.lines = lines
    }
}
