// AppIntents' Swift 6 concurrency annotations are incomplete in Xcode
// 16.x — `static let appShortcuts: [AppShortcut]` triggers a Sendable
// error even though AppShortcut is meant as immutable manifest data.
// `@preconcurrency` demotes those API-mismatch errors to warnings until
// Apple finishes annotating the framework.
@preconcurrency import AppIntents
import Foundation
import PacerClient
import PacerCore
import PacerFeed

/// Pacer's Shortcuts.app / Spotlight / Siri integration — the supported,
/// permissionless way for third-party automations (Stream Deck, Raycast,
/// menu-bar scripts, …) to read Pacer's usage data.
///
/// What each action gives is in `ShortcutAnswers`; here it has its name. **A struct's name is its
/// identity** in the shortcuts that people made: renaming one, or giving it another kind of value,
/// breaks those.
///
/// The `AppShortcuts` provider at the bottom registers a curated subset with
/// system Shortcuts so they appear in the picker / Spotlight without the user
/// authoring a shortcut first. Every intent defined here is usable as a
/// Shortcuts *action* regardless of whether it's in that gallery list.

// MARK: - Asking

/// Why an action gives nothing, as Shortcuts shows it.
struct PacerIntentError: Error, CustomLocalizedStringResourceConvertible {
    let sentence: String

    var localizedStringResource: LocalizedStringResource { "\(sentence)" }
}

@MainActor
private extension AppIntent {
    /// Runs the action, counts that it ran, and turns whatever went wrong into a sentence.
    func counted<Value: Sendable>(_ run: () async throws -> Value) async throws -> Value {
        TelemetryCounters.add("intent.\(Self.self)")
        Analytics.capture(.shortcutRun(intent: "\(Self.self)"))
        do {
            return try await run()
        } catch let error as PacerClientError {
            throw PacerIntentError(sentence: error.whyNoAnswer)
        } catch let missing as ShortcutAnswers.Missing {
            throw PacerIntentError(sentence: missing.sentence)
        }
    }

    func answer<Value: Sendable>(
        _ pick: (ShortcutAnswers) throws -> ShortcutAnswer<Value>
    ) async throws -> ShortcutAnswer<Value> {
        try await counted { try pick(try await ShortcutAnswers(CoreFeed.shared.client)) }
    }
}

// MARK: - Get 5-hour usage

struct GetUsageIntent: AppIntent {
    static let title: LocalizedStringResource = "Get 5-Hour Usage"
    static let description = IntentDescription(
        "Returns the current 5-hour rate-limit utilization as a percentage (0–100)."
    )
    static let openAppWhenRun = false

    @MainActor
    func perform() async throws -> some IntentResult & ProvidesDialog & ReturnsValue<Double> {
        let answer = try await answer { try $0.fiveHourUsage() }
        return .result(value: answer.value, dialog: "\(answer.sentence)")
    }
}

// MARK: - Get 7-day usage

struct GetSevenDayUsageIntent: AppIntent {
    static let title: LocalizedStringResource = "Get 7-Day Usage"
    static let description = IntentDescription(
        "Returns the current 7-day rate-limit utilization as a percentage (0–100)."
    )
    static let openAppWhenRun = false

    @MainActor
    func perform() async throws -> some IntentResult & ProvidesDialog & ReturnsValue<Double> {
        let answer = try await answer { try $0.sevenDayUsage() }
        return .result(value: answer.value, dialog: "\(answer.sentence)")
    }
}

// MARK: - Get today's cost

struct GetTodayCostIntent: AppIntent {
    static let title: LocalizedStringResource = "Get Today's Cost"
    static let description = IntentDescription(
        "Returns today's Claude Code spend in USD."
    )
    static let openAppWhenRun = false

    @MainActor
    func perform() async throws -> some IntentResult & ProvidesDialog & ReturnsValue<Double> {
        let answer = try await answer { $0.todayCost }
        return .result(value: answer.value, dialog: "\(answer.sentence)")
    }
}

// MARK: - Get this week's cost

struct GetWeekCostIntent: AppIntent {
    static let title: LocalizedStringResource = "Get This Week's Cost"
    static let description = IntentDescription(
        "Returns the last 7 days of Claude Code spend in USD (rolling, includes today)."
    )
    static let openAppWhenRun = false

    @MainActor
    func perform() async throws -> some IntentResult & ProvidesDialog & ReturnsValue<Double> {
        let answer = try await answer { $0.weekCost }
        return .result(value: answer.value, dialog: "\(answer.sentence)")
    }
}

// MARK: - Get this month's cost

struct GetMonthCostIntent: AppIntent {
    static let title: LocalizedStringResource = "Get This Month's Cost"
    static let description = IntentDescription(
        "Returns this calendar month's Claude Code spend so far, in USD."
    )
    static let openAppWhenRun = false

    @MainActor
    func perform() async throws -> some IntentResult & ProvidesDialog & ReturnsValue<Double> {
        let answer = try await answer { $0.monthCost }
        return .result(value: answer.value, dialog: "\(answer.sentence)")
    }
}

// MARK: - Get today's tokens

struct GetTodayTokensIntent: AppIntent {
    static let title: LocalizedStringResource = "Get Today's Tokens"
    static let description = IntentDescription(
        "Returns today's total input + output token count (cache tokens excluded)."
    )
    static let openAppWhenRun = false

    @MainActor
    func perform() async throws -> some IntentResult & ProvidesDialog & ReturnsValue<Int> {
        let answer = try await answer { $0.todayTokens }
        return .result(value: answer.value, dialog: "\(answer.sentence)")
    }
}

// MARK: - When does the 5-hour limit reset

struct GetFiveHourResetIntent: AppIntent {
    static let title: LocalizedStringResource = "Get 5-Hour Reset Time"
    static let description = IntentDescription(
        "Returns the date/time the current 5-hour rate-limit window rolls over."
    )
    static let openAppWhenRun = false

    @MainActor
    func perform() async throws -> some IntentResult & ProvidesDialog & ReturnsValue<Date> {
        let answer = try await answer { try $0.fiveHourReset() }
        return .result(value: answer.value, dialog: "\(answer.sentence)")
    }
}

// MARK: - Get projected today's cost

struct GetProjectedTodayCostIntent: AppIntent {
    static let title: LocalizedStringResource = "Get Projected Cost Today"
    static let description = IntentDescription(
        "Returns Pacer's projected end-of-day Claude Code spend in USD. Falls back to spend-so-far when there isn't enough history to project."
    )
    static let openAppWhenRun = false

    @MainActor
    func perform() async throws -> some IntentResult & ProvidesDialog & ReturnsValue<Double> {
        let answer = try await counted { try await ShortcutAnswers.projectedToday(CoreFeed.shared.client) }
        return .result(value: answer.value, dialog: "\(answer.sentence)")
    }
}

// MARK: - Will I hit my limit?

struct GetWillHitLimitIntent: AppIntent {
    static let title: LocalizedStringResource = "Will I Hit My Limit"
    static let description = IntentDescription(
        "Returns true if Pacer projects you'll reach 100% of any of your rate-limit windows before it resets."
    )
    static let openAppWhenRun = false

    @MainActor
    func perform() async throws -> some IntentResult & ProvidesDialog & ReturnsValue<Bool> {
        let answer = try await counted { try await ShortcutAnswers.willHitLimit(CoreFeed.shared.client) }
        return .result(value: answer.value, dialog: "\(answer.sentence)")
    }
}

// MARK: - Get pace status

struct GetPaceStatusIntent: AppIntent {
    static let title: LocalizedStringResource = "Get Spending Pace"
    static let description = IntentDescription(
        "Returns how today's spend so far compares to your own norm: \"running hot\", \"about normal\", or \"quieter than usual\"."
    )
    static let openAppWhenRun = false

    @MainActor
    func perform() async throws -> some IntentResult & ProvidesDialog & ReturnsValue<String> {
        let answer = try await counted { try await ShortcutAnswers.pace(CoreFeed.shared.client) }
        return .result(value: answer.value, dialog: "\(answer.sentence)")
    }
}

// MARK: - Full snapshot (JSON firehose)

struct GetPacerSnapshotIntent: AppIntent {
    static let title: LocalizedStringResource = "Get Usage Snapshot (JSON)"
    static let description = IntentDescription(
        """
        Returns the full Pacer usage snapshot as a JSON string: 5-hour and 7-day \
        limits with reset times, costs (today/week/month/all-time), token totals, \
        the running session, and data-source freshness. Pipe into "Get Dictionary \
        from Input" to read any field. Schema is versioned for forward compatibility.
        """
    )
    static let openAppWhenRun = false

    @MainActor
    func perform() async throws -> some IntentResult & ProvidesDialog & ReturnsValue<String> {
        let answer = try await answer { try $0.json() }
        return .result(value: answer.value, dialog: "\(answer.sentence)")
    }
}

// MARK: - Refresh scan

struct RefreshScanIntent: AppIntent {
    static let title: LocalizedStringResource = "Refresh Pacer Scan"
    static let description = IntentDescription(
        "Has Pacer take in what Claude Code wrote since the last look, so that the next action has it."
    )
    static let openAppWhenRun = false

    @MainActor
    func perform() async throws -> some IntentResult & ProvidesDialog {
        try await counted { try await ShortcutAnswers.catchUp(CoreFeed.shared.client) }
        return .result(dialog: "Refresh requested.")
    }
}

// MARK: - AppShortcutsProvider

/// Registers a curated subset of Pacer's intents with Shortcuts.app so they
/// appear in the picker (and Spotlight) without the user authoring a custom
/// shortcut first. The `phrases` are the natural-language triggers; they
/// expand `applicationName` into the actual app name at runtime. Apple
/// takes at most ten, so rarer ones (today's tokens, the projected cost
/// today) are left off this list, as in 0.9 — they're still available as
/// Shortcuts actions.
struct PacerAppShortcuts: AppShortcutsProvider {
    static let appShortcuts: [AppShortcut] = [
        AppShortcut(
            intent: GetUsageIntent(),
            phrases: [
                "Get my 5-hour \(.applicationName) usage",
                "What's my \(.applicationName) 5-hour usage",
                "How much \(.applicationName) have I used"
            ],
            shortTitle: "5-hour usage",
            systemImageName: "gauge.with.dots.needle.50percent"
        ),
        AppShortcut(
            intent: GetSevenDayUsageIntent(),
            phrases: [
                "Get my 7-day \(.applicationName) usage",
                "What's my \(.applicationName) weekly usage"
            ],
            shortTitle: "7-day usage",
            systemImageName: "calendar"
        ),
        AppShortcut(
            intent: GetTodayCostIntent(),
            phrases: [
                "How much did I spend on \(.applicationName) today",
                "What's my \(.applicationName) cost today"
            ],
            shortTitle: "Today's cost",
            systemImageName: "dollarsign.circle"
        ),
        AppShortcut(
            intent: GetWeekCostIntent(),
            phrases: [
                "What's my \(.applicationName) cost this week"
            ],
            shortTitle: "This week's cost",
            systemImageName: "calendar.badge.clock"
        ),
        AppShortcut(
            intent: GetMonthCostIntent(),
            phrases: [
                "What's my \(.applicationName) cost this month"
            ],
            shortTitle: "This month's cost",
            systemImageName: "calendar.circle"
        ),
        AppShortcut(
            intent: GetFiveHourResetIntent(),
            phrases: [
                "When does my \(.applicationName) limit reset"
            ],
            shortTitle: "5-hour reset",
            systemImageName: "clock.arrow.circlepath"
        ),
        AppShortcut(
            intent: GetWillHitLimitIntent(),
            phrases: [
                "Will I hit my \(.applicationName) limit",
                "Am I going to run out of \(.applicationName)"
            ],
            shortTitle: "Will I hit my limit",
            systemImageName: "exclamationmark.triangle"
        ),
        AppShortcut(
            intent: GetPaceStatusIntent(),
            phrases: [
                "What's my \(.applicationName) pace"
            ],
            shortTitle: "Spending pace",
            systemImageName: "speedometer"
        ),
        AppShortcut(
            intent: GetPacerSnapshotIntent(),
            phrases: [
                "Get my \(.applicationName) snapshot",
                "Get my \(.applicationName) usage data"
            ],
            shortTitle: "Usage snapshot",
            systemImageName: "doc.text"
        ),
        AppShortcut(
            intent: RefreshScanIntent(),
            phrases: [
                "Refresh \(.applicationName)"
            ],
            shortTitle: "Refresh scan",
            systemImageName: "arrow.clockwise"
        )
    ]
}
