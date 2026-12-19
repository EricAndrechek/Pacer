import AppKit
import Foundation
import Observation

/// Which day it is here, as the daemon writes days (`DayKey`).
///
/// An input of everything that is about today: no change of the daemon's tells that a day ended,
/// so a window left open across midnight would go on about yesterday. `.reads` has it in every
/// card's question; a view that draws the day itself reads `key` in its body.
@MainActor
@Observable
public final class PacerToday {
    public static let shared = PacerToday()

    public private(set) var key = DayKey.of(PacerClock.now)

    private init() {
        // macOS says it at midnight. It can be missed while the Mac sleeps, so waking and coming
        // to the front look again; the other two move the day without a midnight.
        let center = NotificationCenter.default
        for name in [.NSCalendarDayChanged, .NSSystemClockDidChange, .NSSystemTimeZoneDidChange,
                     NSApplication.didBecomeActiveNotification] as [Notification.Name] {
            follow(name, of: center)
        }
        follow(NSWorkspace.didWakeNotification, of: NSWorkspace.shared.notificationCenter)
    }

    private func follow(_ name: Notification.Name, of center: NotificationCenter) {
        center.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.refresh() }
        }
    }

    private func refresh() {
        // At midnight the displays are usually asleep, and every card would draw a day anew.
        guard DayKey.of(PacerClock.now) != key else { return }
        ViewRefreshGate.shared.offer(.day) { [weak self] in
            let now = DayKey.of(PacerClock.now)
            if now != self?.key { self?.key = now }
        }
    }
}
