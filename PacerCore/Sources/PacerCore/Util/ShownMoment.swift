import Foundation

public extension Date {
    /// This moment as far as anything that is drawn tells it apart: the whole minute of the wall
    /// clock nearest to it.
    ///
    /// For a moment that is only ever shown as an age, or asked whether minutes went by since. Ages
    /// are said in minutes, rounded, at the whole minutes of the wall clock (`PacerReadAge`,
    /// `PacerViewClock.minute`), so "3m ago" of a moment and of the minute nearest to it are the
    /// same words at every instant they are drawn at. What is said in hours, or drawn at another
    /// instant (the minute after a launch or a wake, the menu as it opens), can change half a
    /// minute sooner or later than of the moment itself, and no more.
    ///
    /// Why not the moment itself: while agents work, a limit is read again every few seconds with
    /// the same number in it. Kept to the second, each of those was another answer, and the title,
    /// the menu bar's label and the pace card with its charts were worked out and laid out again
    /// 10 to 16 times a minute to draw what was there already (measured 2026-12-24).
    var toTheMinute: Date { Date(timeIntervalSince1970: (timeIntervalSince1970 / 60).rounded() * 60) }
}
