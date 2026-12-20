import PacerCore

/// What stands below the switch "Keep counting in the background".
public struct BackgroundLine: Equatable, Sendable {
    public let text: String
    public var needsYou = false
    /// Only the person can turn it on again, in System Settings.
    public var isInLoginItems = false

    public init?(_ status: BackgroundAgent.Status?, wanted: Bool) {
        guard let status else { return nil }
        if case .another(let path) = status.engine {
            let whose = path.map { " (\($0))" } ?? ""
            text = "Another Pacer engine is already running\(whose). This one takes over when that one ends."
            needsYou = true
        } else if wanted, status.registration == .needsApproval {
            text = "Turned off for Pacer in System Settings. Until then Pacer counts while it is open."
            (needsYou, isInLoginItems) = (true, true)
        } else if wanted, status.registration == .off {
            text = "macOS did not add Pacer to what starts when you log in. Pacer counts while it is open."
            needsYou = true
        } else {
            return nil
        }
    }
}
