import PacerClient

/// What setting up would write, file by file, as the link "Show what changes" shows it. Shown before
/// anything is written, so nothing in it may read as done.
public struct SetupChanges: Equatable, Sendable {
    public struct Part: Equatable, Identifiable, Sendable {
        public let title: String
        /// As they stand in the file.
        public let lines: [String]
        public var id: String { title }
    }

    public let parts: [Part]

    public init(_ answer: SetupAnswer) {
        var parts: [Part] = []
        for change in answer.changes {
            let file = Self.name(change.path, linkTo: change.linkTo)
            var adds = change.adds
            if let step = change.inFront { adds.append("statusLine: \(step)…") }
            if !adds.isEmpty { parts.append(Part(title: "Adds to \(file):", lines: adds)) }
            if !change.removes.isEmpty { parts.append(Part(title: "Takes out of \(file):", lines: change.removes)) }
        }
        for file in answer.byHand {
            var adds = [file.adds].filter { !$0.isEmpty }
            if let step = file.inFront { adds.append("statusLine: \(step)…") }
            parts.append(Part(title: "Pacer leaves \(Self.name(file.path)) alone: \(file.why). To add yourself:", lines: adds))
        }
        if let folder = answer.ownFiles { parts.append(Part(title: "Pacer's own files go to \(folder)", lines: [])) }
        if parts.isEmpty { parts.append(Part(title: "Nothing. All of it is there.", lines: [])) }
        self.parts = parts
    }

    /// The usual file by what it is; another one, as with `CLAUDE_CONFIG_DIR`, by its path. One
    /// that is a link says where the lines really go.
    private static func name(_ path: String, linkTo: String? = nil) -> String {
        let name = path == "~/.claude/settings.json" ? "Claude Code's settings" : path
        return linkTo.map { "\(name) (\($0))" } ?? name
    }
}
