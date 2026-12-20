import Foundation
import PacerClient
import PacerCore

/// The part of the check-in that the daemon and the program know. Each is asked by itself, and what
/// does not answer leaves its fields out.
public struct CheckInAnswers: Sendable {
    var accounts: [Accounts.Account]?
    var settings: Settings?
    var collections: Int?
    /// Yesterday's, by model.
    var used: [Usage.Row]?
    /// How full each kind of window got yesterday, of any account.
    var peaks: [String: Double]?
    var store: Store?
    var setup: SetupAnswer?

    /// `yesterday` is a day as the daemon has them. `look` is `pacer setup --json`, which changes
    /// nothing.
    public init(of yesterday: String, _ daemon: PacerClient,
                look: @Sendable () async throws -> SetupAnswer) async {
        accounts = try? await daemon.accounts().accounts.filter { !$0.unattributed }
        settings = try? await daemon.settings()
        collections = try? await daemon.collections().collections.count
        used = try? await daemon.usage(UsageQuestion(from: .day(yesterday), to: .day(yesterday), by: [.model])).rows
        if let accounts { peaks = try? await Self.peaks(yesterday, of: accounts, daemon) }
        store = try? await daemon.store()
        setup = try? await look()
    }

    private static let windows = [RateLimitWindowName.fiveHour, RateLimitWindowName.sevenDay]

    private static func peaks(_ day: String, of accounts: [Accounts.Account],
                              _ daemon: PacerClient) async throws -> [String: Double] {
        var peaks: [String: Double] = [:]
        // Without any, the readings of nobody known.
        for account in accounts.isEmpty ? [nil] : accounts.map({ Optional($0.id) }) {
            let question = ReadingsQuestion(from: .day(day), to: .day(day), account: account, windows: windows)
            for reading in try await daemon.readings(question).readings {
                peaks[reading.window] = max(peaks[reading.window] ?? 0, reading.usedPercent)
            }
        }
        return peaks
    }

    // MARK: - As fields

    /// `oldHistory` is whether Pacer 0.9's store is on this Mac, and `oldSkill` what it gave agents.
    public func fields(oldHistory: Bool, oldSkill: OldSkill) -> Telemetry.Attributes {
        var fields: Telemetry.Attributes = [:]
        if let accounts { fields.merge(Self.of(accounts)) { _, new in new } }
        if let collections { fields["collections.count"] = .int(collections) }
        if let settings { fields.merge(Self.of(settings)) { _, new in new } }
        if let accounts, let peaks { fields.merge(Self.of(peaks, accounts)) { _, new in new } }
        if let used {
            fields["usage.models_used"] = .int(Set(used.filter { $0.tokens > 0 }.compactMap(\.model)).count)
            fields["usage.tokens_magnitude"] = .string(TelemetryBands.magnitude(used.reduce(0) { $0 + Int64($1.tokens) }))
        }
        if let store {
            fields.merge(Self.of(store)) { _, new in new }
            fields["setup.old_history"] = .string(Self.oldHistory(isThere: oldHistory, store.imported))
        }
        if let setup {
            fields["setup.readings_plugin"] = .bool(setup.limits.on)
            fields["setup.agents_plugin"] = .bool(setup.agents.on)
            fields["setup.statusline_step"] = setup.statuslineStep.map(Telemetry.Value.bool)
            let delivery = switch (oldSkill.hasCopy, setup.agents.on || oldSkill.hasPlugin) {
            case (false, false): "none"
            case (true, false): "copied"
            case (false, true): "plugin"
            case (true, true): "both"
            }
            fields["settings.skill_delivery"] = .string(delivery)
        }
        return fields
    }

    private static func of(_ accounts: [Accounts.Account]) -> Telemetry.Attributes {
        let tiers = accounts.map { CheckInFields.planTier($0.rateLimitTier) }
        var fields: Telemetry.Attributes = [
            "accounts.count": .int(accounts.count),
            "accounts.plans": .string(CheckInFields.plans(tiers: tiers)),
        ]
        for (tier, of) in Dictionary(grouping: tiers, by: { $0 }) { fields["accounts.tier.\(tier)"] = .int(of.count) }
        let subscriptions = accounts.map { CheckInFields.sanitized($0.subscriptionType ?? "unknown") }
        for (word, of) in Dictionary(grouping: subscriptions, by: { $0 }) {
            fields["accounts.subscription.\(word)"] = .int(of.count)
        }
        return fields
    }

    private static func of(_ settings: Settings) -> Telemetry.Attributes {
        func isOn(_ name: SettingName) -> Telemetry.Value {
            let value = settings[name]?.value
            return .bool(value?.bool ?? value?["on"]?.bool ?? false)
        }
        return [
            "settings.api_server_on": isOn(.apiPort),
            "settings.notifications_on": isOn(.alertsOn),
            "settings.notify_daily_cost_on": isOn(.alertDayCost),
            "settings.notify_reset_on": isOn(.alertReset),
            "settings.notify_global_reset_on": isOn(.alertEarlyReset),
            "settings.notify_daily_summary_on": isOn(.alertDaySummary),
        ]
    }

    private static func of(_ peaks: [String: Double], _ accounts: [Accounts.Account]) -> Telemetry.Attributes {
        // An account without this limit can neither be near it nor far from it.
        let hasNone = accounts.map { $0.limits?.fiveHourPercent == nil && $0.limits?.sevenDayPercent != nil }
        let hasFiveHour = CheckInFields.reportsFiveHour(
            scopedHasNoFiveHour: nil, allHaveNoFiveHour: hasNone, scopedToAccount: false)
        var fields: Telemetry.Attributes = [:]
        for window in windows where hasFiveHour || window != RateLimitWindowName.fiveHour {
            let peak = peaks[window] ?? 0
            fields["usage.\(window).peak_band"] = .int(TelemetryBands.percentBand(peak))
            fields["usage.\(window).hit_100"] = .bool(peak >= 100)
        }
        return fields
    }

    private static func of(_ store: Store) -> Telemetry.Attributes {
        var fields: Telemetry.Attributes = [
            "env.store_mb_bucket": .int(TelemetryBands.megabytesBucket(bytes: store.bytes)),
            "storage.database_size_band": .string(StorageBands.database(bytes: store.bytes)),
        ]
        if let all = store.transcripts {
            fields["env.transcript_files_bucket"] = .int(TelemetryBands.countBucket(all.files))
            fields["storage.transcript_count_band"] = .string(StorageBands.transcripts(count: all.files))
            fields["storage.transcript_size_band"] = .string(StorageBands.transcripts(bytes: all.bytes))
            if all.files > 0 {
                fields["storage.transcript_avg_size_band"] = .string(StorageBands.transcript(bytes: all.bytes / Int64(all.files)))
            }
        }
        return fields
    }

    /// How it went with what Pacer 0.9 kept.
    static func oldHistory(isThere: Bool, _ last: Store.Import?) -> String {
        guard let last else { return isThere ? "waiting" : "none" }
        if last.isWhole { return "whole" }
        if last.doing != nil { return "running" }
        return last.endedAt == nil ? "broken_off" : "not_whole"
    }
}
