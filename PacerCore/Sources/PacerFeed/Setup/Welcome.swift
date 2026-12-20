import PacerCore

/// The banner at the top of the dashboard while there is little below it, or something in it can
/// still change.
public struct Welcome: Equatable, Sendable {
    public let title: String
    public let text: String
    public var progress: HistoryProgress?
    /// Leads to the window that sets Pacer up.
    public var offersSetup = false

    /// `hasData` is nil until the engine has answered, and then there is no banner, or a start with
    /// data would show it for a moment.
    public init?(setup: SetupState, progress: HistoryProgress?, hasData: Bool?) {
        if setup != .done {
            title = "Pacer is not set up yet"
            // After a "Not Now" the alerts of an older Pacer go on (`HistoryIntake`).
            let now = setup == .due ? "It counts while it is open, and sends no alerts yet." : "It counts while it is open."
            text = now + " Setting it up shows your limits too, and keeps it counting while it is closed."
            offersSetup = true
        } else if let progress, progress.isLong {
            title = "Your history is on its way"
            text = "The numbers below grow until all of it is read. You can use Pacer meanwhile, or close it."
            self.progress = progress
        } else if hasData == false {
            title = "Welcome to Pacer"
            text = "Tracking your Claude Code usage in realtime. On first launch Pacer reads every transcript in `~/.claude/projects` so you start with the data you already have. Numbers will appear within seconds of any Claude Code activity."
        } else {
            return nil
        }
    }
}
