import Foundation

/// The switch for arena history reuse (#536): whether the six-hourly read of
/// an account's history may carry its generation on, and with it every model
/// trained and backtest made on it (`ArenaHistoryCache`). It gates all of
/// what came with that: the reuse decision, extensions that thin on exactly
/// as one build of the whole span (`ArenaHistoryBuilder.ThinEnd`), and a
/// generation that keeps its UTC offset with a move starting a new one at
/// once. Off, the history is built as before #536: every six-hourly read is a
/// new generation (`arena.history.retrained.disabled`), extensions thin on
/// from their last row, and each takes the device's offset at the time.
///
/// **Ships off** (owner, 2026-12-04). Its effect on forecast accuracy is
/// measured against `forecast.band_coverage`, first sent by 0.9.14, so the
/// fleet runs some days without it first; other releases do not wait for
/// that. A release turns it on by changing `releaseDefault`. Until then, one
/// Mac can run it early:
///
///     defaults write com.ericandrechek.pacer arena.historyReuse -bool YES
///
/// `delete` goes back to the release default; `-bool NO` keeps it off after
/// that flips. Read at each full read of a history (the first, the scorer's,
/// and every six-hourly one), never per refit: extensions follow the setting
/// their generation was read under.
public enum ArenaHistoryReuse {
    /// What every Mac without the override runs.
    public static let releaseDefault = false

    /// The override, in the app's own defaults (`PacerPreferences
    /// .privateStore`): nothing else reads it and nothing watches that store.
    public static let defaultsKey = "arena.historyReuse"

    /// The override when it is set, else `releaseDefault`.
    public static func isEnabled(in defaults: UserDefaults = PacerPreferences.privateStore) -> Bool {
        defaults.object(forKey: defaultsKey) == nil ? releaseDefault : defaults.bool(forKey: defaultsKey)
    }
}
