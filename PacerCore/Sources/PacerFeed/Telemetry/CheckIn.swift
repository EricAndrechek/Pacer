import Foundation
import PacerClient
import PacerCore

/// What the app tells Pacer's makers once a day, under "Usage data": which Mac it is on, how it is
/// set up, how it starts and updates, and what the daemon answers of accounts, limits and storage.
/// docs/telemetry-plan.md, "The check-in", has every field and who reads it.
///
/// The engine tells of itself (`core/docs/reports.md`), with an id of its own. What its message has is
/// not here, but for the few that the app's events are grouped by: accounts, plans and what is set up.
///
/// A plain value. `CheckInSender` in the app asks macOS and sends it.
public struct CheckIn: Sendable, Equatable {
    public private(set) var attributes: Telemetry.Attributes

    /// `parts` are the fields, each part with its own names.
    public init(day: String, reason: CheckInSchedule.Reason, _ parts: [Telemetry.Attributes], counters: [String: Int]) {
        attributes = ["checkin.day": .string(day), "checkin.reason": .string(reason.rawValue)]
        for part in parts { attributes.merge(part) { _, new in new } }
        for (key, count) in counters { attributes["counter.\(key)"] = .int(count) }
    }

    /// What goes to Sentry: as much as it takes to say how many of a version's Macs had a crash.
    public var core: Telemetry.Attributes { attributes.filter { Self.coreKeys.contains($0.key) } }

    private static let coreKeys: Set<String> = [
        "checkin.day", "checkin.reason", "env.macos", "env.model", "env.model_name", "build.config",
    ]

    /// For PostHog. `person` is what every event says, to which this adds what it knows more of.
    public func event(person: Analytics.Properties) -> AnalyticsEvent {
        var person = person
        for key in AnalyticsProfile.keys {
            if let value = attributes[key] { person[key] = value.analyticsValue }
        }
        let first = attributes["install.first_seen"].map { ["install.first_seen": $0.analyticsValue] }
        return .dailyCheckin(attributes: attributes, person: person, setOnce: first ?? [:])
    }
}
