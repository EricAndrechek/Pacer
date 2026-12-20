import Foundation

/// Whether somebody set this Pacer up (the window "Set Up Pacer").
public enum SetupState: String, Sendable {
    /// Nobody has said anything yet, as after the first launch, also of somebody who had 0.9. The
    /// window opens by itself.
    case due
    /// "Not Now".
    case later
    case done

    public static func now(in store: UserDefaults = PacerPreferences.store) -> SetupState {
        store.string(forKey: PacerPreferenceKeys.setup).flatMap(SetupState.init) ?? .due
    }

    public func keep(in store: UserDefaults = PacerPreferences.store) {
        store.set(rawValue, forKey: PacerPreferenceKeys.setup)
    }
}
