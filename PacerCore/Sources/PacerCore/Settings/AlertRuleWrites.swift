import Foundation
import Observation
import SwiftData

/// Bumped after every save that changed the alert rules: the "read again"
/// trigger for Settings' alert cards, which draw the rules without a `@Query`
/// (#577).
///
/// Settings is the only writer of `AlertRule` (the alerts cards' add, remove,
/// slider and toggle, through `AlertRuleWrites`), so the writer says so here
/// after its save, as the collections' writers do (`CollectionsWriteSignal`).
/// Not gated by `ViewRefreshGate`: an edit is made by someone looking at the
/// screen.
@MainActor
@Observable
public final class AlertRulesWriteSignal {

    public static let shared = AlertRulesWriteSignal()

    /// A counter, not a timestamp: two saves in the same instant (a slider
    /// dragged) must each move it (AGENTS.md, "Reload signals change on every
    /// write").
    public private(set) var generation: UInt64 = 0

    init() {}

    /// Record a save that changed the rules.
    public func saved() {
        generation &+= 1
    }
}

/// An alert rule as Settings draws it: the row's fields as plain values, read
/// off the main actor (`SettingsRead`).
public struct AlertRuleValue: Sendable, Equatable, Identifiable {
    public let id: String
    public var name: String
    public var metric: String
    public var thresholdValue: Double
    public var enabled: Bool
    public let createdAt: Date
    public var scopedWindow: String?
    public var accountId: String?

    public init(id: String, name: String, metric: String, thresholdValue: Double, enabled: Bool,
                createdAt: Date, scopedWindow: String? = nil, accountId: String? = nil) {
        self.id = id
        self.name = name
        self.metric = metric
        self.thresholdValue = thresholdValue
        self.enabled = enabled
        self.createdAt = createdAt
        self.scopedWindow = scopedWindow
        self.accountId = accountId
    }

    public init(_ rule: AlertRule) {
        self.init(id: rule.id, name: rule.name, metric: rule.metric, thresholdValue: rule.thresholdValue,
                  enabled: rule.enabled, createdAt: rule.createdAt, scopedWindow: rule.scopedWindow,
                  accountId: rule.accountId)
    }

    /// A scoped rate-limit threshold for `identity` (the Rate-limit alerts
    /// card's rows), as `ScopedRateLimitAlerts` stores them.
    public func isScopedThreshold(for identity: String) -> Bool {
        metric == AlertRuleMetric.rateLimitPct && scopedWindow == identity
    }
}

public extension Sequence where Element == AlertRuleValue {
    /// `ScopedRateLimitAlerts.configuredIdentities`, over values.
    var configuredScopedIdentities: Set<String> {
        var out: Set<String> = []
        for rule in self where rule.metric == AlertRuleMetric.rateLimitPct {
            if let id = rule.scopedWindow, !id.isEmpty { out.insert(id) }
        }
        return out
    }

    /// `ScopedRateLimitAlerts.dormantIdentities`, over values: configured
    /// scoped windows absent from the current poll.
    func dormantScopedIdentities(present: Set<String>) -> Set<String> {
        configuredScopedIdentities.subtracting(present)
    }
}

/// Settings' writes of alert rules, on the main context: the row by id,
/// changed, saved, and the save announced (`AlertRulesWriteSignal`).
///
/// The cards draw values read off the main actor, so they no longer hold the
/// model objects their controls used to write through. Each write returns
/// what it saved, which the card shows at once: the read that follows the
/// signal lands later, and a control must never wait for it to show what the
/// user just set.
@MainActor
public enum AlertRuleWrites {

    /// Insert `rule` and save. Its value, as saved.
    @discardableResult
    public static func insert(_ rule: AlertRule, in context: ModelContext,
                              signal: AlertRulesWriteSignal = .shared) -> AlertRuleValue {
        context.insert(rule)
        save(context, signal)
        return AlertRuleValue(rule)
    }

    /// Change the rule `id` and save. Its value, as saved; nil when no such
    /// rule exists (removed meanwhile), and nothing is written.
    ///
    /// A change that leaves the rule as it was is neither saved nor
    /// signalled: a slider reports every drag event, and each signal starts
    /// both alert cards' reads again. Judged on `AlertRuleValue`, which
    /// carries every stored field of `AlertRule`; a field added to one goes
    /// in the other.
    @discardableResult
    public static func update(_ id: String, in context: ModelContext,
                              signal: AlertRulesWriteSignal = .shared,
                              _ change: (AlertRule) -> Void) -> AlertRuleValue? {
        guard let rule = fetch(id, in: context) else { return nil }
        let before = AlertRuleValue(rule)
        change(rule)
        let after = AlertRuleValue(rule)
        if after != before { save(context, signal) }
        return after
    }

    /// Remove the rule `id` and save. Nothing happens when it is already gone.
    public static func delete(_ id: String, in context: ModelContext,
                              signal: AlertRulesWriteSignal = .shared) {
        guard let rule = fetch(id, in: context) else { return }
        context.delete(rule)
        save(context, signal)
    }

    private static func fetch(_ id: String, in context: ModelContext) -> AlertRule? {
        var d = FetchDescriptor<AlertRule>(predicate: #Predicate { $0.id == id })
        d.fetchLimit = 1
        return (try? context.fetch(d))?.first
    }

    /// `try?`, as the cards saved before: a failed save leaves the change in
    /// the context for the next one. Signalled either way, so the cards read
    /// back what the store holds.
    private static func save(_ context: ModelContext, _ signal: AlertRulesWriteSignal) {
        try? context.save()
        signal.saved()
    }
}
