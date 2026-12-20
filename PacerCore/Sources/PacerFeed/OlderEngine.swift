import Foundation
import PacerClient
import PacerCore

/// What the window says where the engine of another, older Pacer answers: it does not know all that
/// the app asks, so something is missing in places that do not say why.
///
/// The app's own engine is never older for longer than a moment: it ends when its file is replaced,
/// and the new one is started. Another one, of `pacer setup` or of a second copy of the app, keeps
/// the data folder for as long as it runs, and ours waits for it (`BackgroundAgent.Engine.another`).
public struct OlderEngine: Equatable, Sendable {
    public let text: String

    /// `answering` and `own` are nil where that could not be found out.
    public init?(_ running: BackgroundAgent.Engine, answering: EngineBuild?, own: EngineBuild?) {
        guard case .another(let path) = running, let answering, let own, answering.isOlder(than: own) else { return nil }
        let place = path.map { " (\(($0 as NSString).abbreviatingWithTildeInPath))" } ?? ""
        let isInApp = path?.contains(".app/Contents/") == true
        let what = isInApp
            ? "Update that one, or turn off “Keep counting in the background” in it and quit it."
            : "Update that one with “pacer update”, or end it with “pacer setup --remove”."
        text = "An older Pacer does the counting\(place), so some of this can be missing. \(what)"
    }
}
