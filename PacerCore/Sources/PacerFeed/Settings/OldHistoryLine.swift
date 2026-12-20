import PacerClient

/// What Settings says of what Pacer kept itself before 1.0, while it is still there.
public struct OldHistoryLine: Equatable, Sendable {
    public enum Offer: Sendable { case free, tryAgain }

    public let bytes: Int64
    public let text: String
    public var needsYou = false
    public let offer: Offer?
    /// What somebody had set up and is not here, one line for each kind of thing.
    public let left: [String]

    /// `trouble` is why it is not taken in, where the program could not even begin.
    public init(_ store: Store, bytes: Int64, trouble: String?) {
        self.bytes = bytes
        left = Self.lines(store.imported?.left ?? [])
        if let doing = store.imported?.doing {
            (text, offer) = ("Being added to the new database: \(doing)", nil)
        } else if store.imported?.isWhole == true {
            (text, offer) = (left.isEmpty ? "All of it is in the new database."
                                          : "All the usage is in the new database. Not taken over:", .free)
        } else if let trouble = trouble ?? store.imported?.trouble {
            (text, needsYou, offer) = (trouble + (left.isEmpty ? "" : " Also not taken over:"), true, .tryAgain)
        } else {
            (text, offer) = ("Not in the new database yet.", store.isRead ? .tryAgain : nil)
        }
    }

    /// As the daemon has them, which is by kind.
    private static func lines(_ left: [Store.LeftOut]) -> [String] {
        var kinds: [String] = []
        for one in left where !kinds.contains(one.kind) { kinds.append(one.kind) }
        // Two kinds that a newer daemon has and this app does not are one line here.
        var said: [String] = []
        for kind in kinds {
            let names = left.filter { $0.kind == kind }.compactMap(\.name)
            let line = line(kind, names.isEmpty ? "" : ": \(some(names))")
            if !said.contains(line) { said.append(line) }
        }
        return said
    }

    /// What it was, and what to do about it or what is so instead.
    private static func line(_ kind: String, _ names: String) -> String {
        switch kind {
        case "account_alert": "Alerts for one account\(names). An alert is for every account now."
        case "pace_alerts": "Alerts that a limit will fill up before it resets. There are none for now."
        case "estimate_alerts": "Alerts from estimates between two readings."
        case "muted_alerts": "Alerts muted until the next reset. They are on again."
        case "kept_apart": "Folders kept apart from the rest of their repository\(names). They are one project now."
        case "in_another_project": "Projects that are partly in another one\(names)."
        case "switcher_name": "Account names from your account switcher\(names)."
        case "api": "The local API's address\(names). Set it up again under Integrations."
        case "api_token": "The local API's token. The API is open without one; make a new one under Integrations."
        case "desktop_transcripts": "A second Claude Desktop's own transcripts\(names). They are read only where CLAUDE_CONFIG_DIR names the folder."
        case "unreadable": "Settings that could not be read\(names)."
        default: "Other settings\(names)."
        }
    }

    private static func some(_ names: [String]) -> String {
        let (few, rest) = (names.prefix(3), names.count - 3)
        return few.joined(separator: ", ") + (rest > 0 ? " and \(rest) more" : "")
    }
}
