import Foundation
import PacerCore
import PacerUI

/// What the picture of a limit's chart says: everything that the share sheet needs to draw and to
/// name it.
///
/// It goes to people who do not know Pacer, so what the card says in a color is a word here. Whose
/// the limit is it never says: a picture outlives the window that it was made in.
public struct PaceSharePayload: Equatable, Sendable {
    public let title: String
    public let data: PaceChartView.Data
    public let duration: TimeInterval
    public let resetsAt: Date
    public let usedPct: Double
    public let paceEndPct: Double
    public let fileName: String

    public init(title: String, data: PaceChartView.Data, duration: TimeInterval, resetsAt: Date,
                usedPct: Double, paceEndPct: Double, fileName: String) {
        self.title = title
        self.data = data
        self.duration = duration
        self.resetsAt = resetsAt
        self.usedPct = usedPct
        self.paceEndPct = paceEndPct
        self.fileName = fileName
    }

    /// Nil while there is no line to show.
    public init?(_ limit: PaceCard.Limit, at now: Date) {
        guard let line = limit.line(at: now), let cycle = limit.cycle(at: now), let used = limit.used,
              let resetsAt = limit.resetsAt else { return nil }
        // "5-hour" as a title is "5-Hour". A model's name is written as it is.
        let name = limit.isScoped ? limit.name : limit.name.capitalized
        let word = limit.name.lowercased().replacingOccurrences(of: " ", with: "-")
            .filter { $0.isLetter || $0.isNumber || $0 == "-" }
        self.init(title: "\(name) Usage Pace", data: line, duration: limit.duration, resetsAt: resetsAt,
                  usedPct: used, paceEndPct: cycle.paceFraction * 100,
                  fileName: "pacer-\(word.isEmpty ? "window" : word)-pace.png")
    }

    public var band: PaceBand { PaceBand(usedPct: usedPct, paceEndPct: paceEndPct) }

    public var used: String { pacerWholePercent(usedPct) }
    public var evenPace: String { "/ \(pacerWholePercent(paceEndPct)) pace" }

    public var standing: String {
        switch band {
        case .green: "Under pace"
        case .white: "On pace"
        case .yellow: "Ahead of pace"
        case .red: "Near the limit"
        }
    }

    /// "Resets Mon 3 PM · in 4 days", and for a window of hours "Resets 9:14 PM · in 2 hours".
    public func caption(at now: Date = PacerClock.now) -> String {
        let when = duration <= 6 * 3600 ? pacerClockTime(resetsAt) : pacerWeekdayClock(resetsAt)
        return "Resets \(when) · \(pacerRelative(resetsAt, style: .full, now: now))"
    }
}
