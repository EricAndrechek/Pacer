import Foundation
import PacerClient

/// What somebody pressed on one of Pacer's notices, where macOS tells the app of it.
///
/// The engine posts them. macOS 27 tells it of every press. macOS 15 tells only the app while that
/// runs, so what the button sets comes with the notice (`for_the_app` in
/// `core/crates/platform-native/src/notices/mac.rs`), and the app passes it on.
public enum NoticePress: Equatable, Sendable {
    /// The notice itself, or the button for it.
    case open
    /// Keeps the limit quiet until it is reset.
    case mute(SettingName, until: Double)

    public static let muteAction = "pacer.mute"
    public static let mutes = "pacer.mutes"
    public static let until = "pacer.until"

    /// Nil for a button that was pressed on a notice which does not say what it sets.
    public init?(action: String, userInfo: [AnyHashable: Any]) {
        guard action == Self.muteAction else {
            self = .open
            return
        }
        guard let key = userInfo[Self.mutes] as? String, let name = SettingName(key: key),
              let until = (userInfo[Self.until] as? String).flatMap(Double.init) else { return nil }
        self = .mute(name, until: until)
    }
}
