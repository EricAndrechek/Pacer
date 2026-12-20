import PacerClient
import PacerCore

/// Why Claude Code does not tell Pacer of each request, where something keeps it from it.
enum RequestsApart {
    /// In a sentence. Nil where nothing does. `shell` is what the program cannot see: an app has
    /// nothing of a shell's in its environment.
    static func why(_ requests: SetupAnswer.Requests?, shell: ShellStartup.Telemetry?, inBackground: Bool) -> String? {
        if let shell { return isTaken(by: shell.name, in: shell.path) }
        switch requests?.why {
        case .other(let name, let path)?: return isTaken(by: name, in: path ?? "this Mac's environment")
        case .old?: return "Claude Code has to be newer for it."
        case .trouble(let sentence)?: return sentence
        case .noService?: return needsBackground
        case .declined?, nil: return inBackground ? nil : needsBackground
        }
    }

    private static func isTaken(by name: String, in place: String) -> String {
        "Telemetry is already set up by \(name) in \(place), so Pacer leaves it alone."
    }

    private static let needsBackground = "It needs “Keep counting in the background”, which is off."
}
