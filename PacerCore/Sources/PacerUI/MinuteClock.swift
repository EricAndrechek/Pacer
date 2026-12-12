import SwiftUI
import Observation
import PacerCore

/// The clocks the app's ages and countdowns are drawn on, held while every
/// display sleeps or the screen is locked (#428, #616): `minute`, `PacerReadAge.Schedule`'s whole minutes,
/// and `fifteenSeconds`, for the token pool's "just now" and cooling.
///
/// Every age, countdown and "limit in 40 min" on the dashboard and in the
/// menu's dropdown used to sit in its own `TimelineView`. A `TimelineView`
/// runs on SwiftUI's clock, which `ViewRefreshGate` cannot hold: on a
/// sleeping Mac each whole minute re-ran all of them, and the text that moved
/// ("3m ago" to "4m ago") laid the whole window out again, 0.1-0.2 s of main
/// thread a minute in a time profile, for nobody.
///
/// One task drives each clock. It sleeps until its next tick comes due on
/// the app's clock (`PacerClock.now`), then waits in
/// `ViewRefreshGate.untilAwake()`, which returns at once while anyone could be
/// looking; while every display sleeps or the screen is locked it waits for
/// the wake or the unlock. Either way it then
/// publishes what the app's clock says at that moment. Views read `now` in
/// their own `body` (`PacerMinuteTimeline`, `PacerFifteenSecondTimeline`), so
/// each tick redraws exactly the views a `TimelineView` would have, and
/// nothing else.
///
/// **Never ahead of the app's clock.** A published value is always the
/// clock's own reading (kept from going backwards), never a tick's computed
/// instant: under the README screenshots' pinned clock (`ScreenshotClock`,
/// #154) a computed "next minute" drew "read 1m ago" a minute into the run,
/// at a time the pinned clock never reached, and every ready-for-review got a
/// screenshot commit.
@MainActor
@Observable
public final class PacerViewClock {

    /// Whole minutes of the wall clock: the shared age schedule.
    public static let minute = PacerViewClock(
        start: PacerClock.now, ticks: sleepUntil(PacerReadAge.nextChange(after:)),
        source: { PacerClock.now }, gate: ViewRefreshGate.shared)

    /// Every 15 s.
    public static let fifteenSeconds = PacerViewClock(
        start: PacerClock.now, ticks: sleepUntil { $0.addingTimeInterval(15) },
        source: { PacerClock.now }, gate: ViewRefreshGate.shared)

    /// The app's clock as of the latest tick (or the moment the clock
    /// started). A view shows `max(now, when it appeared)`, as a
    /// `TimelineView` would.
    public private(set) var now: Date

    /// Runs for the clock's life: a shared one's is the process's. A test's
    /// ends when its `ticks` returns false.
    @ObservationIgnored private var loop: Task<Void, Never>?

    /// `ticks` returns once the next tick has come due (false: stop), and
    /// `source` is the clock every published value is read from; tests pass
    /// their own, and their own `gate`.
    init(start: Date,
         ticks: @escaping @MainActor () async -> Bool,
         source: @escaping @MainActor () -> Date,
         gate: ViewRefreshGate) {
        now = start
        loop = Task { @MainActor [weak self] in
            while !Task.isCancelled {
                guard await ticks() else { return }
                // Held while every display sleeps; on wake, at once, the time
                // it is then, not the tick the displays slept through.
                await gate.untilAwake()
                guard !Task.isCancelled, let self else { return }
                self.now = max(source(), self.now)
            }
        }
    }

    /// Sleeps until the instant `next` names after the app's clock's now has
    /// come on that clock: a sleep that woke early sleeps the rest, so a tick
    /// never lands before its minute and leaves the old one up for another.
    /// Under a pinned clock the instant never comes, so nothing ticks.
    /// `clock` is the app's unless a test passes its own.
    static func sleepUntil(_ next: @escaping (Date) -> Date,
                           clock: @escaping () -> Date = { PacerClock.now }) -> @MainActor () async -> Bool {
        {
            let due = next(clock())
            while true {
                let remaining = due.timeIntervalSince(clock())
                if remaining <= 0 { return true }
                try? await Task.sleep(for: .seconds(max(0.05, remaining)))
                if Task.isCancelled { return false }
            }
        }
    }
}

/// `TimelineView(PacerReadAge.Schedule()) { context in … }` on
/// `PacerViewClock.minute`, so it holds while every display sleeps (#428).
///
/// `content` gets the instant to draw at: the moment this view appeared, then
/// each whole minute, exactly the schedule's entries; after a hold, the
/// moment a display woke. For the app's own views only: the widget extension
/// draws its own timelines.
public struct PacerMinuteTimeline<Content: View>: View {
    @State private var appeared = PacerClock.now
    private let content: (Date) -> Content

    public init(@ViewBuilder content: @escaping (Date) -> Content) {
        self.content = content
    }

    public var body: some View {
        // Read here, so a tick redraws this view and not its parent.
        content(max(PacerViewClock.minute.now, appeared))
    }
}

/// `TimelineView(.periodic(from: .now, by: 15))` on
/// `PacerViewClock.fifteenSeconds`, held while every display sleeps (#428).
public struct PacerFifteenSecondTimeline<Content: View>: View {
    @State private var appeared = PacerClock.now
    private let content: (Date) -> Content

    public init(@ViewBuilder content: @escaping (Date) -> Content) {
        self.content = content
    }

    public var body: some View {
        content(max(PacerViewClock.fifteenSeconds.now, appeared))
    }
}
