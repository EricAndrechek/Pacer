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
        /// The window that sets Pacer up puts it right, which is what `pacer setup` does there.
        public let isForSetup: Bool
    }

    public let lines: [Line]

    private static let setup = "pacer setup"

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

    /// `accounts` are the daemon's, as everywhere else in the app: the doctor knows an account only by
    /// the first eight characters of its id, and says "Account 0000ac3e" where the app has the
    /// name its person gave it (or "Account ac3e" where nobody did).
    public init(_ answer: DoctorAnswer, accounts: [Accounts.Account] = []) {
        var lines: [Line] = []
        for (about, title) in Self.shown {
            for (place, check) in answer.checks.filter({ $0.about == about }).enumerated() {
                lines.append(Line(
                    id: lines.count, title: place == 0 ? title : "",
                    text: Self.named(check.text, answer.accounts, accounts), state: check.state,
                    commands: (check.run ?? []).filter { $0 != Self.setup },
                    isForSetup: check.run?.contains(Self.setup) == true))
            }
        }
        self.lines = lines
    }

    /// The doctor's own words, up to the account's: "Account 0000ac3e: 5h 74%." A text that does
    /// not begin so, as one of a newer engine's, stays as it is. The proper fix is the label in the
    /// doctor's answer, which is the engine's to give.
    private static func named(_ text: String, _ seen: [DoctorAnswer.Account], _ accounts: [Accounts.Account]) -> String {
        for short in seen.map(\.name) {
            let start = "Account \(short): "
            guard text.hasPrefix(start), let known = accounts.first(where: { $0.id.hasPrefix(short) }) else { continue }
            return known.label + ": " + text.dropFirst(start.count)
        }
        return text
    }
}
