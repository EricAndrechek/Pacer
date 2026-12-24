import Foundation

/// Whether the app is there to say when a widget would look different.
///
/// While it is, a widget's timeline asks macOS for nothing by the clock: the app asks for a
/// reload when what the widget shows would be something else (`WidgetsHanded`), and what changes
/// by the clock alone is in the timeline already. While the app is closed nobody says, and the
/// daemon goes on counting, so a timeline then asks again after some minutes, as before.
///
/// A promise with an end, and not a switch: an app that was killed cannot take it back, and the
/// widgets would stand still until somebody opened Pacer. So the app says "until", renews it
/// while it runs (`renewIfDue`), and a timeline asks again when its promise is over.
public enum WidgetNews {
    static let key = "pacer.widgets.appTellsUntil"
    /// How far ahead the app promises, and how much must be left before it does again: a write to
    /// the shared settings every six hours.
    public static let promised: TimeInterval = 12 * 3600
    public static let renewedWithin: TimeInterval = 6 * 3600

    /// Until when the app says so, as far as it is still ahead of `now`.
    public static func appTells(at now: Date, in store: UserDefaults = PacerPreferences.store) -> Date? {
        let until = Date(timeIntervalSince1970: store.double(forKey: key))
        // One further ahead than any promise is of a clock that was set back since.
        return until > now && until <= now.addingTimeInterval(promised) ? until : nil
    }

    /// The app runs: promises again when less than `renewedWithin` is left. Returns whether it
    /// wrote, which is when the timelines made before had no promise to go by.
    @discardableResult
    public static func renewIfDue(at now: Date, in store: UserDefaults = PacerPreferences.store) -> Bool {
        if let until = appTells(at: now, in: store), until.timeIntervalSince(now) >= renewedWithin { return false }
        store.set(now.addingTimeInterval(promised).timeIntervalSince1970, forKey: key)
        return true
    }

    /// The app ends: from the next timeline on, the widgets ask by themselves again.
    public static func takeBack(in store: UserDefaults = PacerPreferences.store) {
        store.removeObject(forKey: key)
    }

    /// How long after its moments are used up a timeline asks by itself, while the app says: the
    /// app asks at that moment, seen by somebody, and this is for when it could not.
    public static let afterUsedUp: TimeInterval = 300

    /// When macOS is to ask for a timeline again. With the app's promise: when that is over, or
    /// some minutes after its moments are used up (`more`), should the app not have asked by
    /// then. With none: after `interval`, and when they are used up.
    public static func next(
        at now: Date, more: Date?, promisedUntil: Date?, interval: TimeInterval
    ) -> Date {
        guard let promisedUntil else { return min(more ?? .distantFuture, now.addingTimeInterval(interval)) }
        return min(more?.addingTimeInterval(afterUsedUp) ?? .distantFuture, promisedUntil.addingTimeInterval(60))
    }
}
