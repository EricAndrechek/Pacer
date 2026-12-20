import PacerClient

/// What setting up would write, file by file, as the link "Show what changes" shows it.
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
            let file = change.linkTo.map { "\(change.path) (\($0))" } ?? change.path
            var adds = change.adds
            if let step = change.inFront { adds.append("statusLine: \(step)…") }
            if !adds.isEmpty { parts.append(Part(title: "Written to \(file)", lines: adds)) }
            if !change.removes.isEmpty { parts.append(Part(title: "Taken out of \(file)", lines: change.removes)) }
        }
        for file in answer.byHand {
            var adds = [file.adds].filter { !$0.isEmpty }
            if let step = file.inFront { adds.append("statusLine: \(step)…") }
            parts.append(Part(title: "\(file.path) stays as it is: \(file.why). To add yourself:", lines: adds))
        }
        if let folder = answer.ownFiles { parts.append(Part(title: "Pacer's own files go to \(folder)", lines: [])) }
        if parts.isEmpty { parts.append(Part(title: "Nothing. All of it is there.", lines: [])) }
        self.parts = parts
    }
}
