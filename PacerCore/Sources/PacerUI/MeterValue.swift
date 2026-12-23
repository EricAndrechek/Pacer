import SwiftUI
import PacerCore

/// A limit's current %, drawn the one way every surface draws it (#318): the reading whole,
/// "42%"; the daemon's estimate with its decimal, "42.6%" (`PacerMeterFormat` says why).
///
/// Plain values in, so the menu bar, its menu, the pace card and the widgets take it whatever they
/// hold. Font, weight and size come from the caller's environment; `color` is the caller's.
public struct PacerMeterValue: View {
    let percent: Double
    let isEstimate: Bool
    let color: Color
    let prefix: String
    let percentSign: Bool

    public init(_ percent: Double, isEstimate: Bool, color: Color = .primary, prefix: String = "",
                percentSign: Bool = true) {
        self.percent = percent
        self.isEstimate = isEstimate
        self.color = color
        self.prefix = prefix
        self.percentSign = percentSign
    }

    /// A readout's number: its estimate, else its reading.
    public init(_ readout: LiveReadout, color: Color = .primary, prefix: String = "", percentSign: Bool = true) {
        self.init(readout.percent, isEstimate: readout.isEstimate, color: color, prefix: prefix,
                  percentSign: percentSign)
    }

    public var body: some View {
        Text(verbatim: prefix + PacerMeterFormat.number(percent, isEstimate: isEstimate) + (percentSign ? "%" : ""))
            .foregroundStyle(color)
            .monospacedDigit()
    }
}

/// The line under a limit's number on a card: what was last read, always. "estimate · Anthropic
/// read 42% 3m ago" under an estimate, "read 3m ago" under a reading. On `PacerMinuteTimeline`,
/// so it changes with every other age on screen.
///
/// Font and colour are the caller's.
public struct PacerMeterCaption: View {
    let readout: LiveReadout
    let readAt: Date
    let help: ((Date) -> String)?

    public init(_ readout: LiveReadout, readAt: Date, help: ((Date) -> String)? = nil) {
        self.readout = readout
        self.readAt = readAt
        self.help = help
    }

    public var body: some View {
        let parts = readout.captionParts
        PacerAgeLabel(readAt, help: help) { age in
            Text("\(parts.lead) \(age)\(parts.trail)")
        }
    }
}

/// The hover on a limit's number: "read 42% 3m ago", and of an estimate "read 42% 3m ago ·
/// estimate 42.6% · likely 42–44%". Build it with the date of the schedule the caption beside it
/// is drawn on, and the two say the same age.
public func pacerMeterHelp(_ readout: LiveReadout, now: Date = PacerClock.now) -> String {
    guard let readAt = readout.readAt else { return readout.isEstimate ? "estimate \(readout.text)" : "" }
    return readout.help(age: PacerReadAge.string(readAt, now: now))
}

public extension PacerViewClock {
    /// Waits until `instant` on the app's clock, and then for as long as nobody can see
    /// (`ViewRefreshGate`): for a value that stops holding then and that nothing will say again, as
    /// an estimate at its end (`LiveEstimate.until`). One sleep, not a ticking clock. Returns the
    /// moment it is then, or nil when it was cancelled.
    static func waitUntil(_ instant: Date) async -> Date? {
        guard await sleepUntil({ _ in instant })() else { return nil }
        await ViewRefreshGate.shared.untilAwake()
        return Task.isCancelled ? nil : PacerClock.now
    }
}
