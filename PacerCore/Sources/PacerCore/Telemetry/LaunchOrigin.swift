import Foundation

/// Who opened Pacer. It decides whether its window comes to the front at launch, and the daily
/// check-in counts how often "Open at Login" did it.
///
/// macOS puts no launch of Pacer in front, as it is no app of the Dock then (`LSUIElement`), and tells
/// it nothing about whether one should be. But it does tell which app asked for the launch, and that
/// is enough: people open apps by an app (docs/research/macos-background-agent.md).
public enum LaunchOrigin: String, Sendable {
    /// macOS, at login: as a login item, or as one that was open before.
    case login
    /// Somebody, who wants to see it.
    case person
    /// A script, an installer, an update, or what cannot be told. Nobody asked for a window.
    case other

    /// - opener: the app that asked for the launch, by its bundle identifier. Nil of a program that is
    ///   not an app, as `open` is, and of one that has ended.
    /// - isForWindow: the launch says itself that somebody wants the window.
    public static func of(opener: String?, isForWindow: Bool) -> LaunchOrigin {
        switch opener {
        case "com.apple.loginwindow": .login
        case _ where isForWindow: .person
        // Sparkle's, which has an update opened.
        case nil, "org.sparkle-project.Sparkle.Updater": .other
        default: .person
        }
    }

    /// Says `isForWindow` in the arguments, for an open that somebody else passes on (`LaunchHandoff`).
    public static let windowArgument = "--opened-by-a-person"

    // MARK: - After an update

    private static let updateKey = "PacerUpdateComesBackToFrontSince"

    /// Pacer ends now and is opened again by an update that somebody asked for with its window in
    /// front of them. So it comes back there.
    public static func comesBackToFront(now: Date = .now, store: UserDefaults = PacerPreferences.privateStore) {
        store.set(now, forKey: updateKey)
    }

    /// Whether this launch is that one. Asked once, as it holds for one launch, and not for one that
    /// comes when the person has gone on to something else.
    public static func takeComesBackToFront(
        now: Date = .now, store: UserDefaults = PacerPreferences.privateStore
    ) -> Bool {
        guard let since = store.object(forKey: updateKey) as? Date else { return false }
        store.removeObject(forKey: updateKey)
        return (0..<60).contains(now.timeIntervalSince(since))
    }

    // MARK: - Counted

    public static let loginKey = "pacer.telemetry.lifecycle.launches_login"
    public static let manualKey = "pacer.telemetry.lifecycle.launches_manual"

    /// The tally for one launch.
    public func record(store: UserDefaults = PacerPreferences.store) {
        let key = self == .login ? Self.loginKey : Self.manualKey
        store.set(store.integer(forKey: key) + 1, forKey: key)
    }

    /// Launches since the last call, cleared. For the daily check-in.
    public static func drain(store: UserDefaults = PacerPreferences.store) -> (login: Int, manual: Int) {
        let counts = (store.integer(forKey: loginKey), store.integer(forKey: manualKey))
        store.set(0, forKey: loginKey)
        store.set(0, forKey: manualKey)
        return counts
    }
}
