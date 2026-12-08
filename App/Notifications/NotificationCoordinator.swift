import Foundation
import SwiftData
// `@preconcurrency` downgrades UserNotifications' (pre-Swift-6)
// non-Sendable result types like UNNotificationSettings to warnings.
// Without it, `await center.notificationSettings()` fails strict
// concurrency on Swift 6.0 (macos-15 runner) even though we only
// read a Sendable enum off the result. macOS 15 SDK hasn't fully
// audited the framework yet.
@preconcurrency import UserNotifications
import PacerCore
import PacerUI

/// Posts local notifications when rate-limit usage or daily cost crosses
/// user-configured thresholds. The actual posting only happens while the
/// app is running — daemons inside the app bundle can't reliably post
/// banners, and the menu bar icon already gives at-a-glance escalation.
/// For "always-on push warnings" we'd need a separate UNNotification
/// extension or a helper LaunchAgent app; this is the v1 path.
///
/// Cycle dedup: we record `(window, threshold, resetsAt)` in
/// `ClaudeCodeMeta` after posting, so the same notification doesn't
/// fire twice in the same rate-limit cycle. Crossing 90% twice in one
/// 5h window posts once. A new cycle (different `resetsAt`) clears the
/// dedup naturally.
@MainActor
public final class NotificationCoordinator {
    public static let shared = NotificationCoordinator()

    private let center = UNUserNotificationCenter.current()
    private var authorizationRequested = false

    public init() {}

    /// Ask the system for authorization. No-op if already requested in
    /// this process. Safe to call from app launch even if the user
    /// hasn't enabled notifications yet — the actual posting is gated
    /// on `notificationsEnabled` further down.
    public func requestAuthorizationIfNeeded() async {
        guard !authorizationRequested else { return }
        authorizationRequested = true
        _ = try? await center.requestAuthorization(options: [.alert, .sound])
    }

    public enum TestOutcome: Sendable {
        case delivered
        case denied
        case failed(String)
    }

    /// User-initiated dry-run from Settings. Posts a one-shot banner
    /// labeled "test" so the user can verify the auth flow + delivery
    /// without waiting for a real threshold crossing. Returns a typed
    /// outcome so the UI can render the right state.
    public func sendTestNotification() async -> TestOutcome {
        // Force-request auth even if we asked before — covers the
        // "user denied last time, then changed mind in System
        // Settings, now wants to retest" path.
        let granted: Bool
        do {
            granted = try await center.requestAuthorization(options: [.alert, .sound])
            authorizationRequested = true
        } catch {
            return .failed(error.localizedDescription)
        }
        if !granted {
            return .denied
        }

        let content = UNMutableNotificationContent()
        content.title = "Pacer test notification"
        content.body = "Notifications are working. Real warnings fire when a window crosses your threshold."
        content.sound = .default
        // `.active`, like every Pacer alert: none asks to break through Focus
        // (owner, 2026-10-29). Pacer never had the Time Sensitive entitlement,
        // so `.timeSensitive` was never honoured as such anyway.
        content.interruptionLevel = .active
        // The window alerts' buttons, so the test shows what a real warning
        // looks like. No window key: "Mute until reset" has nothing to mute.
        content.categoryIdentifier = Self.windowCategory
        let request = UNNotificationRequest(
            identifier: "pacer.test.\(Int(Date().timeIntervalSince1970))",
            content: content,
            trigger: nil
        )
        do {
            try await center.add(request)
            Analytics.capture(.notificationShown(.test, window: nil))
            return .delivered
        } catch {
            return .failed(error.localizedDescription)
        }
    }

    /// Inspect the latest `RateLimitSample` for a window and post a
    /// notification for every configured threshold the sample just
    /// crossed upward. `previousPct` is what we observed last time —
    /// passing it lets us detect "crossed upward" so we don't fire
    /// every time the sample sits above the line.
    ///
    /// Multi-threshold: a user with 50/75/90 configured for 5-hour
    /// gets up to three banners per cycle (one each as the line is
    /// crossed). Cycle dedup is keyed on `(window, threshold,
    /// resetsAt)` so re-launching mid-cycle doesn't re-fire any
    /// banner that's already been delivered.
    /// `account` namespaces the per-cycle dedup so two logins crossing 90% in
    /// the same window do not silence each other; `accountLabel` names the
    /// account in the banner and is nil on a single-account machine, where the
    /// wording is unchanged.
    /// `estimated`: `currentPct` is the live meter's estimate in whole
    /// points, not a reading (#318); the banner says so. Same per-cycle,
    /// per-threshold dedup keys either way, so a line crossed by an estimate
    /// and then by the reading is announced once.
    public func handleRateLimitUpdate(
        window: String,
        account: String?,
        accountLabel: String?,
        currentPct: Double,
        previousPct: Double?,
        resetsAt: Date?,
        estimated: Bool = false,
        catchUp: RateLimitAlertRules.CatchUp? = nil,
        context: ModelContext
    ) async {
        let defaults = PacerSettings.store
        guard defaults.bool(forKey: PacerSettings.Key.notificationsEnabled) else { return }
        let thresholds = PacerSettings.thresholds(forWindow: window)
        let label: String = window == "five_hour" ? "5-hour" : "7-day"
        await postThresholdCrossings(
            windowKey: Self.scopedKey(window, account: account),
            label: Self.decorate(label, with: accountLabel),
            thresholds: thresholds,
            currentPct: currentPct, previousPct: previousPct,
            resetsAt: resetsAt, estimated: estimated, catchUp: catchUp, context: context)
    }

    /// `<key>#<account>`, the same `#` suffix `EngineScope` uses for a scoped
    /// surface. Unsuffixed when there is no account, so a store that predates
    /// account stamping keeps the keys it already wrote.
    ///
    /// Changing a dedup key means a crossing already notified in the *current*
    /// cycle can fire once more. That is a one-time cost on the cycle in flight
    /// when this ships, and the alternative — keeping the bare key for whichever
    /// account happens to be active — is the ambiguity that made the scope
    /// mirror hard to reason about.
    static func scopedKey(_ key: String, account: String?) -> String {
        guard let account, !account.isEmpty else { return key }
        return "\(key)#\(account)"
    }

    /// Banner wording. `nil` label ⇒ a single-account machine, where naming the
    /// account would be noise.
    static func decorate(_ label: String, with accountLabel: String?) -> String {
        guard let accountLabel, !accountLabel.isEmpty else { return label }
        return "\(label) · \(accountLabel)"
    }

    /// Scoped per-model / per-surface window equivalent of
    /// `handleRateLimitUpdate`. Fires the SAME threshold-crossing banners as the
    /// fixed 5h/7d windows, driven by the latest `UsageLimitSample` for a scoped
    /// `identity`. Thresholds come from the window's `AlertRule` rows (gathered
    /// by the caller via `ScopedRateLimitAlerts.thresholds(forIdentity:in:)`) —
    /// the scoped analogue of the fixed windows' CSV threshold list. `label` is
    /// the window's human name for the banner (e.g. "Fable · weekly").
    ///
    /// Dormancy is handled upstream: the caller only invokes this for identities
    /// present in the active account's latest poll, so a window that vanishes is
    /// never evaluated (its rules are kept) and resumes when it returns.
    public func handleScopedRateLimitUpdate(
        identity: String,
        account: String?,
        accountLabel: String?,
        label: String,
        thresholds: [Int],
        currentPct: Double,
        previousPct: Double?,
        resetsAt: Date?,
        estimated: Bool = false,
        catchUp: RateLimitAlertRules.CatchUp? = nil,
        context: ModelContext
    ) async {
        let defaults = PacerSettings.store
        guard defaults.bool(forKey: PacerSettings.Key.notificationsEnabled) else { return }
        await postThresholdCrossings(
            windowKey: Self.scopedKey(identity, account: account),
            label: Self.decorate(label, with: accountLabel),
            thresholds: thresholds,
            currentPct: currentPct, previousPct: previousPct,
            resetsAt: resetsAt, estimated: estimated, catchUp: catchUp, context: context)
    }

    /// The shared post path for both the fixed and scoped rate-limit threshold
    /// banners — extracted so the two windows can't drift on wording, crossing
    /// rule, or per-cycle dedup. `windowKey` namespaces the dedup key (a fixed
    /// window name or a scoped identity); `label` is what the banner shows.
    private func postThresholdCrossings(
        windowKey: String,
        label: String,
        thresholds: [Int],
        currentPct: Double,
        previousPct: Double?,
        resetsAt: Date?,
        estimated: Bool = false,
        catchUp: RateLimitAlertRules.CatchUp? = nil,
        context: ModelContext
    ) async {
        // Already-notified thresholds are dropped against every key the
        // cycle has had (`RateLimitAlertRules.thresholdKeys`).
        let toPost = RateLimitAlertRules.toPost(
            windowKey: windowKey, previous: previousPct, current: currentPct, thresholds: thresholds,
            resetsAt: resetsAt, notified: { alreadyNotified(key: $0, in: context) })
        guard let highest = toPost.last else { return }
        // Every crossed threshold is marked, but only the highest is posted.
        // They share one slot, so posting 90% and then 95% a few milliseconds
        // apart would show a banner and immediately replace it — exactly the
        // burst an account switch onto a busy account used to produce.
        for (_, cycleKey) in toPost { markNotified(key: cycleKey, in: context) }
        if isMuted(windowKey: windowKey) {
            Log.write("Notify", "muted \(highest.key)")
            return
        }
        await requestAuthorizationIfNeeded()
        let content = UNMutableNotificationContent()
        content.title = "Pacer rate-limit warning"
        content.body = RateLimitAlertRules.thresholdBody(
            label: label, percent: currentPct, threshold: highest.threshold, estimated: estimated,
            catchUp: catchUp)
        content.sound = .default
        content.interruptionLevel = .active
        await postWindowAlert(kind: .threshold, content, windowKey: windowKey, resetsAt: resetsAt,
                              dedupKey: highest.key)
    }

    /// Identifier for the "Pacer paused" banner. Shared between the
    /// post path (`notifyCollectionPaused`) and the launch-time clear
    /// (`clearCollectionPausedNotification`) so the two stay in sync.
    private static let collectionPausedIdentifier = "pacer.collection.paused"

    /// Posts a one-shot banner when the user quits Pacer. Without it,
    /// a user with launch-at-login on but the menu bar hidden has no
    /// visible signal that data collection has stopped — Pacer goes
    /// silent and the next time they open it they'd see a gap with no
    /// idea why. Best-effort: if notifications haven't been authorized
    /// the post is silently dropped (we don't surface a permission
    /// prompt during quit, that'd be bad UX).
    ///
    /// The trigger is a small delay rather than immediate. A fast
    /// quit→relaunch cycle (e.g. `make install`) gives the new process
    /// time to preempt the still-pending request via
    /// `clearCollectionPausedNotification()` in `applicationDidFinish-
    /// Launching`. A genuine quit with no relaunch sees the banner
    /// land a few seconds later — invisible delay for the user.
    public func notifyCollectionPaused() async {
        let settings = await center.notificationSettings()
        guard settings.authorizationStatus == .authorized
            || settings.authorizationStatus == .provisional else {
            return
        }
        let content = UNMutableNotificationContent()
        content.title = "Pacer paused"
        content.body = "Reopen Pacer to resume tracking. Historical JSONL gets re-scanned on next launch."
        content.sound = nil // quiet — user just quit, don't be loud
        let request = UNNotificationRequest(
            identifier: Self.collectionPausedIdentifier,
            content: content,
            trigger: UNTimeIntervalNotificationTrigger(timeInterval: 5, repeats: false)
        )
        try? await center.add(request)
    }

    /// Clears any "Pacer paused" banner — pending or already delivered
    /// — for this bundle. Called from the app's launch path: by
    /// definition the user has reopened Pacer, so the "reopen Pacer"
    /// banner is moot. Also handles the dev-cycle case where the
    /// previous process scheduled but didn't finish delivering the
    /// notification before SIGKILL: the queued request can flush late
    /// once a process for the bundle exists again, and removing the
    /// pending request preempts it.
    public func clearCollectionPausedNotification() {
        // Off the main thread: both calls wait on the notification daemon
        // (PACER-1G, a 2 s+ hang at launch). The center is thread-safe.
        let ids = [Self.collectionPausedIdentifier]
        let center = center
        OffMainQueue.notifications.run {
            center.removeDeliveredNotifications(withIdentifiers: ids)
            center.removePendingNotificationRequests(withIdentifiers: ids)
        }
    }

    /// Once-per-day informational summary. Fires at most once per
    /// local date once the configured hour has been reached.
    /// Independent of the daily-cost ceiling banner — that one fires
    /// when the user crosses a threshold; this one is purely
    /// informational ("here's how today went") at a time of the
    /// user's choosing.
    public func handleDailySummary(
        currentCost: Double,
        topModel: String?,
        modelCount: Int,
        date: String,
        context: ModelContext
    ) async {
        let defaults = PacerSettings.store
        guard defaults.bool(forKey: PacerSettings.Key.notifyDailySummary) else { return }
        // Hour gate: only fire once we're at or past the configured
        // hour locally.
        let configuredHour = defaults.integer(forKey: PacerSettings.Key.dailySummaryHour)
        let nowHour = Calendar.current.component(.hour, from: Date())
        guard nowHour >= configuredHour else { return }
        // Don't notify when there's literally nothing to report —
        // gives the user a clean "did Pacer break?" signal: if the
        // banner doesn't fire on a known-active day, something's
        // wrong upstream.
        guard currentCost > 0 else { return }

        let key = "notif.dailySummary.\(date)"
        if alreadyNotified(key: key, in: context) {
            return
        }

        await requestAuthorizationIfNeeded()
        let content = UNMutableNotificationContent()
        content.title = "Pacer daily summary"
        let costStr = pacerCostExact(currentCost)
        if let topModel, modelCount > 0 {
            let modelLabel = topModel
                .split(separator: "/").last.map(String.init) ?? topModel
            content.body = modelCount > 1
                ? "\(costStr) today across \(modelCount) models. Top: \(modelLabel)."
                : "\(costStr) today on \(modelLabel)."
        } else {
            content.body = "\(costStr) today."
        }
        content.sound = nil // quiet — informational, not urgent
        content.interruptionLevel = .passive
        content.categoryIdentifier = Self.generalCategory

        let request = UNNotificationRequest(identifier: key, content: content, trigger: nil)
        await post(request, kind: .dailySummary)
        markNotified(key: key, in: context)
    }

    /// "Your window just reset" detection. Fires when the rolling
    /// window rolled over: previous utilization was meaningful (≥ this
    /// threshold), current utilization is near-zero, AND `resetsAt`
    /// moved forward (proving a real cycle boundary crossed — not just
    /// an unrelated dip in the same cycle).
    ///
    /// Dedup is keyed on the NEW `resetsAt` so we fire at most once
    /// per cycle even when the OAuth poller writes multiple low
    /// samples back-to-back as the new window starts at zero. The rule is
    /// `RateLimitAlertRules.isReset`.

    public func handleRateLimitReset(
        window: String,
        account: String? = nil,
        accountLabel: String? = nil,
        currentPct: Double,
        previousPct: Double?,
        resetsAt: Date?,
        previousResetsAt: Date?,
        labelOverride: String? = nil,
        context: ModelContext
    ) async {
        let defaults = PacerSettings.store
        // Readings only: the alert monitor never passes an estimate here, so
        // an estimate that climbed and was corrected down cannot read as a
        // window that fell. Without the resetsAt advance (the same cycle's
        // utilization dipping on a server-side recompute) there is no proof
        // the cycle rolled.
        guard RateLimitAlertRules.isReset(previousPct: previousPct, currentPct: currentPct,
                                          previousResetsAt: previousResetsAt, resetsAt: resetsAt),
              let resetsAt else { return }
        // The old cycle's warning is no longer true, whether or not the user
        // wants a reset notice: clear it (and its mute) before the settings
        // gates. `sweepStaleWindowAlerts` catches the resets this never sees.
        let windowKey = Self.scopedKey(window, account: account)
        await windowDidReset(windowKey: windowKey)
        guard defaults.bool(forKey: PacerSettings.Key.notificationsEnabled) else { return }
        guard defaults.bool(forKey: PacerSettings.Key.notifyOnReset) else { return }

        let cycleKey = "notif.reset.\(Self.scopedKey(window, account: account))."
            + ISO8601DateFormatter().string(from: resetsAt)
        if alreadyNotified(key: cycleKey, in: context) {
            return
        }

        await requestAuthorizationIfNeeded()
        let content = UNMutableNotificationContent()
        // Scoped windows pass their human name; fixed windows fall back to the
        // 5h/7d label derived from the key.
        let base: String = labelOverride ?? (window == "five_hour" ? "5-hour" : "7-day")
        let label = Self.decorate(base, with: accountLabel)
        content.title = "Pacer \(label) limit reset"
        content.body = "You're back to \(SafeInt.value(currentPct, rounding: .toNearestOrAwayFromZero))%. Next reset \(Self.formatRelative(resetsAt))."
        content.sound = nil  // informational — no need to startle
        content.interruptionLevel = .passive

        // Into the window's slot: the reset notice is the window's latest news.
        await postWindowAlert(kind: .reset, content, windowKey: windowKey, resetsAt: resetsAt,
                              dedupKey: cycleKey)
        markNotified(key: cycleKey, in: context)
    }

    private static func formatRelative(_ date: Date) -> String {
        let f = RelativeDateTimeFormatter()
        f.unitsStyle = .full
        return f.localizedString(for: date, relativeTo: Date())
    }

    /// Burn-rate warning — fires when the engine projects the window will hit
    /// its cap before resetting. Tiered per cycle via `BurnWarningPolicy`:
    /// a **heads-up** on the first projected crossing, an **imminent**
    /// escalation when the hit comes within the user's configured window,
    /// and (optionally) a re-send when the projection gets materially worse.
    /// This method gates on settings + the ≥50% used floor, persists the
    /// per-cycle notified state, and formats the banner; the send/stay-silent
    /// decision itself is the pure policy.
    ///
    /// Scoped per-model windows reuse this exact path: they pass `labelOverride`
    /// (the window's human name, e.g. "Fable") so the banner reads "On pace to
    /// hit the Fable limit …" and `windowDurationHours` (the scoped window's
    /// length) so the "burning about X%/hr" line is derived from the right
    /// window, not the fixed 5h/7d assumption. When both are nil the fixed
    /// behaviour is reproduced byte-for-byte. The opt-in gate + cold-start guard
    /// live in the scoped caller (`ScopedRateLimitAlerts.shouldWarnBurnRate`).
    public func handleBurnRateWarning(
        window: String,
        account: String? = nil,
        projection: BurnRate.Projection,
        resetsAt: Date?,
        usedPct: Double,
        hitRangeEarliest: Date? = nil,
        hitRangeLatest: Date? = nil,
        capPaceRatio: Double? = nil,
        labelOverride: String? = nil,
        windowDurationHours: Double? = nil,
        context: ModelContext
    ) async {
        let defaults = PacerSettings.store
        guard defaults.bool(forKey: PacerSettings.Key.notificationsEnabled) else { return }
        guard defaults.bool(forKey: PacerSettings.Key.notifyBurnRate) else { return }
        guard BurnRate.warrantsWarning(projection, usedPct: usedPct) else { return }
        guard let projectedFullAt = projection.projectedFullAt else { return }

        let anchorKey = resetsAt.map { ISO8601DateFormatter().string(from: $0) } ?? "noreset"
        let cycleKey = "notif.burnrate.\(window).\(anchorKey)"
        let now = Date()
        let imminentMinutes = defaults.object(forKey: PacerSettings.Key.burnRateImminentMinutes) as? Double ?? 60
        let rearm = defaults.bool(forKey: PacerSettings.Key.notifyBurnRateRearm)

        let prior = notifiedBurnState(key: cycleKey, in: context)
        guard let tier = BurnWarningPolicy.decide(
            prior: prior,
            projectedFullAt: projectedFullAt,
            now: now,
            imminentSeconds: imminentMinutes * 60,
            rearmEnabled: rearm
        ) else { return }

        let windowKey = Self.scopedKey(window, account: account)
        if isMuted(windowKey: windowKey, now: now) {
            // Recorded as sent, so unmuting by reset starts a clean cycle
            // rather than delivering this cycle's warning late.
            markBurnNotified(key: cycleKey,
                             state: .init(tier: tier, etaUnix: projectedFullAt.timeIntervalSince1970),
                             in: context)
            Log.write("Notify", "muted \(cycleKey).t\(tier.rawValue)")
            return
        }

        await requestAuthorizationIfNeeded()
        let content = UNMutableNotificationContent()
        // Scoped windows pass their human name; fixed windows fall back to the
        // 5h/7d label derived from the key.
        let label: String = labelOverride ?? (window == "five_hour" ? "5-hour" : "7-day")
        // Title carries the point ETA (points not ranges — Eric, 2026-07-06);
        // the calibrated earliest–latest range lives in the body's "likely
        // between…" line where there's room for it.
        content.title = tier == .imminent
            ? "\(label) limit imminent — projected \(Self.formatRelative(projectedFullAt))"
            : "On pace to hit the \(label) limit \(ForecastChip.relativeCrossing(projectedFullAt, now: PacerClock.now) ?? Self.formatRelative(projectedFullAt))"

        // Body: the hit (with its plausible range when meaningfully tight),
        // the reset it beats, the current level, and the pace multiple.
        var parts: [String] = []
        if let early = hitRangeEarliest, let late = hitRangeLatest,
           late.timeIntervalSince(early) < projectedFullAt.timeIntervalSince(now) * 1.5,
           late > early {
            let fmt = Date.FormatStyle.dateTime.hour(.defaultDigits(amPM: .abbreviated)).minute()
            parts.append("Likely between \(early.formatted(fmt)) and \(late.formatted(fmt))")
        }
        if let resetsAt {
            parts.append("the window resets \(Self.formatRelative(resetsAt))")
        }
        var status = "You're at \(SafeInt.value(usedPct, rounding: .toNearestOrAwayFromZero))%"
        if let ratio = capPaceRatio, ratio > 0.05 {
            // Plain %/hr, not the "N× sustainable pace" jargon (Eric,
            // 2026-06-12). Derive the rate from the ratio so this stays a
            // pure function of what the caller already passes. Scoped windows
            // pass their own length; fixed windows keep the 5h/7d assumption.
            let windowHours = windowDurationHours ?? (window == RateLimitWindowName.fiveHour ? 5.0 : 7.0 * 24)
            let slope = ratio * (100.0 / windowHours)
            status += String(format: ", burning about %.1f%%/hr", slope)
        }
        parts.append(status + ".")
        content.body = parts.joined(separator: " — ").replacingOccurrences(of: " — You're", with: ". You're")
        content.sound = .default
        content.interruptionLevel = .active

        // The window's slot, like its threshold alerts: an escalation from
        // heads-up to imminent replaces the heads-up and alerts again, rather
        // than stacking a second banner beside it (owner, 2026-10-29).
        await postWindowAlert(kind: .burnRate, 
            content, windowKey: windowKey, resetsAt: resetsAt,
            dedupKey: "\(cycleKey).t\(tier.rawValue).\(Int(projectedFullAt.timeIntervalSince1970))")
        markBurnNotified(key: cycleKey,
                         state: .init(tier: tier, etaUnix: projectedFullAt.timeIntervalSince1970),
                         in: context)
    }

    /// Per-cycle burn-warning state, persisted as JSON in `ClaudeCodeMeta`
    /// (same table the boolean dedups use; richer payload).
    private func notifiedBurnState(key: String, in context: ModelContext) -> BurnWarningPolicy.NotifiedState? {
        let predicate = #Predicate<ClaudeCodeMeta> { $0.key == key }
        guard let raw = try? context.fetch(FetchDescriptor<ClaudeCodeMeta>(predicate: predicate)).first?.value,
              let data = raw.data(using: .utf8) else { return nil }
        return try? JSONDecoder().decode(BurnWarningPolicy.NotifiedState.self, from: data)
    }

    private func markBurnNotified(key: String, state: BurnWarningPolicy.NotifiedState, in context: ModelContext) {
        guard let data = try? JSONEncoder().encode(state),
              let json = String(data: data, encoding: .utf8) else { return }
        let predicate = #Predicate<ClaudeCodeMeta> { $0.key == key }
        if let existing = try? context.fetch(FetchDescriptor<ClaudeCodeMeta>(predicate: predicate)).first {
            existing.value = json
        } else {
            context.insert(ClaudeCodeMeta(key: key, value: json))
        }
        try? context.save()
    }

    /// "Anthropic reset your limits early" detection. Distinct from
    /// `handleRateLimitReset`: that one fires on the on-schedule rollover
    /// (the anchor advances); this fires on an *off-schedule* global
    /// reset where utilization collapsed but the cycle anchor stayed put.
    /// The hard part — confirming it's sustained and not a blip — is done
    /// upstream by `GlobalRateLimitReset.detect`; this method just gates
    /// on settings, dedups, and posts.
    ///
    /// Dedup is keyed on the unchanged anchor so we fire at most once per
    /// cycle. A later cycle has a different anchor and fires fresh.
    ///
    /// `cause` is whose doing the fall was (`GlobalRateLimitReset.cause`).
    /// Every cause ends the warning and its mute like any reset. Then:
    /// Anthropic's reset posts the "reset early" banner; a limit reset the
    /// account's owner spent (#594) posts nothing, since they did it
    /// themselves; a fall nobody can attribute posts a plain "limit reset"
    /// banner that names no cause; and one still waiting on another
    /// account's reading posts nothing yet. `accountLabel` is the caption
    /// the other banners carry, nil on a single-account machine.
    public func handleGlobalRateLimitReset(
        window: String,
        account: String? = nil,
        accountLabel: String? = nil,
        detection: GlobalRateLimitReset.Detection,
        cause: GlobalRateLimitReset.Cause = .anthropic,
        context: ModelContext
    ) async {
        let defaults = PacerSettings.store
        let anchorKey = detection.resetsAt.map { ISO8601DateFormatter().string(from: $0) } ?? "noreset"
        let cycleKey = "notif.globalreset.\(window).\(anchorKey)"
        if alreadyNotified(key: cycleKey, in: context) {
            return
        }
        // An early reset is still a reset: the warning and its mute end here,
        // whether or not the user wants to be told about it. Once per cycle,
        // so a warning posted after the reset is not cleared on the next poll.
        // Under a key of its own, because an undecided fall stops here
        // without marking the banner's.
        let windowKey = Self.scopedKey(window, account: account)
        let clearedKey = "notif.globalreset.cleared.\(window).\(anchorKey)"
        if !alreadyNotified(key: clearedKey, in: context) {
            await windowDidReset(windowKey: windowKey)
            markNotified(key: clearedKey, in: context)
        }
        switch cause {
        case .undecided:
            // Another account may yet say whose it was: decided on a later
            // poll, with the banner's key unmarked until then.
            return
        case .usedReset:
            // The owner's own limit reset: another account was read across
            // it and did not fall, so this is final. No banner.
            markNotified(key: cycleKey, in: context)
            return
        case .anthropic, .unclear:
            break
        }
        guard defaults.bool(forKey: PacerSettings.Key.notificationsEnabled),
              defaults.bool(forKey: PacerSettings.Key.notifyGlobalReset) else {
            markNotified(key: cycleKey, in: context)
            return
        }
        let windowLabel: String = window == "five_hour" ? "5-hour" : "7-day"
        guard let banner = GlobalRateLimitReset.banner(
            for: cause, windowLabel: windowLabel, label: Self.decorate(windowLabel, with: accountLabel),
            detection: detection)
        else { return }

        await requestAuthorizationIfNeeded()
        let content = UNMutableNotificationContent()
        content.title = banner.title
        content.body = banner.body
        if cause == .anthropic {
            content.sound = .default
            content.interruptionLevel = .active
        } else {
            // A fact, like the ordinary reset banner: no need to startle.
            content.sound = nil
            content.interruptionLevel = .passive
        }

        await postWindowAlert(kind: .globalReset, content, windowKey: windowKey, resetsAt: detection.resetsAt,
                              dedupKey: cycleKey)
        markNotified(key: cycleKey, in: context)
    }

    /// Today's-cost ceiling notification. Fires once per day-and-threshold
    /// pair so re-launching the app doesn't re-notify.
    public func handleDailyCostUpdate(
        currentCost: Double,
        date: String,
        context: ModelContext
    ) async {
        let defaults = PacerSettings.store
        guard defaults.bool(forKey: PacerSettings.Key.notifyOnDailyCost) else { return }
        let threshold = defaults.double(forKey: PacerSettings.Key.dailyCostThresholdUSD)
        guard threshold > 0 else { return }
        guard currentCost >= threshold else { return }

        let key = "notif.dailyCost.\(date).\(Int(threshold))"
        if alreadyNotified(key: key, in: context) {
            return
        }

        await requestAuthorizationIfNeeded()
        let content = UNMutableNotificationContent()
        content.title = "Pacer spend warning"
        content.body = String(format: "Today's cost reached $%.2f (threshold $%.2f).", currentCost, threshold)
        content.sound = .default
        content.interruptionLevel = .active
        content.categoryIdentifier = Self.generalCategory

        let request = UNNotificationRequest(identifier: key, content: content, trigger: nil)
        await post(request, kind: .dailyCost)
        markNotified(key: key, in: context)
    }

    /// Per-project budget breach. Fires once per (project, period,
    /// date) so a sustained over-budget day doesn't re-notify each
    /// time the recomputer touches the project's aggregate. Period
    /// is `"day"` or `"week"` — the caller decides which window the
    /// current cost compares against.
    public func handleProjectBudgetUpdate(
        projectPath: String,
        displayName: String,
        currentCost: Double,
        limit: Double,
        period: String,
        date: String,
        context: ModelContext
    ) async {
        let defaults = PacerSettings.store
        guard defaults.bool(forKey: PacerSettings.Key.notificationsEnabled) else { return }
        guard limit > 0 else { return }
        guard currentCost >= limit else { return }

        // Dedup key includes the date so a new day fresh-fires. Per-
        // period so daily + weekly breaches don't suppress each other
        // when both cross on the same calendar day.
        let key = "notif.projectBudget.\(period).\(projectPath).\(date)"
        if alreadyNotified(key: key, in: context) {
            return
        }

        await requestAuthorizationIfNeeded()
        let content = UNMutableNotificationContent()
        content.title = "Pacer project budget"
        let periodLabel = period == "week" ? "weekly" : "daily"
        content.body = String(
            format: "%@ %@ budget reached %@ (limit %@).",
            displayName,
            periodLabel,
            pacerCost(currentCost),
            pacerCost(limit)
        )
        content.sound = .default
        content.interruptionLevel = .active
        content.categoryIdentifier = Self.generalCategory

        let request = UNNotificationRequest(identifier: key, content: content, trigger: nil)
        await post(request, kind: .projectBudget)
        markNotified(key: key, in: context)
    }

    /// Custom user-defined alert rule. Dedup keyed on rule id + date
    /// so an over-threshold day only notifies once. A new day fresh-
    /// fires the rule.
    public func handleCustomRuleUpdate(
        ruleId: String,
        ruleName: String,
        metric: String,
        currentValue: Double,
        threshold: Double,
        date: String,
        context: ModelContext
    ) async {
        let defaults = PacerSettings.store
        guard defaults.bool(forKey: PacerSettings.Key.notificationsEnabled) else { return }
        guard threshold > 0 else { return }
        guard currentValue >= threshold else { return }

        let key = "notif.customRule.\(ruleId).\(date)"
        if alreadyNotified(key: key, in: context) {
            return
        }

        await requestAuthorizationIfNeeded()
        let content = UNMutableNotificationContent()
        content.title = "Pacer alert: \(ruleName)"
        content.body = Self.formatRuleBody(
            metric: metric,
            currentValue: currentValue,
            threshold: threshold
        )
        content.sound = .default
        content.interruptionLevel = .active
        content.categoryIdentifier = Self.generalCategory

        let request = UNNotificationRequest(identifier: key, content: content, trigger: nil)
        await post(request, kind: .customRule)
        markNotified(key: key, in: context)
    }

    private static func formatRuleBody(
        metric: String,
        currentValue: Double,
        threshold: Double
    ) -> String {
        if AlertRuleMetric.isCurrency(metric) {
            return String(
                format: "%@ reached %@ (threshold %@).",
                AlertRuleMetric.label(for: metric),
                pacerCost(currentValue),
                pacerCost(threshold)
            )
        } else {
            return String(
                format: "%@ reached %@ (threshold %@).",
                AlertRuleMetric.label(for: metric),
                pacerTokens(Int64(currentValue)),
                pacerTokens(Int64(threshold))
            )
        }
    }

    /// Every alert banner goes out through here and leaves a line in the log.
    /// Without one, "why didn't I get an alert?" had no answer short of
    /// reading the dedup rows. `logAs` is the dedup key when it differs from
    /// the identifier (a window's slot), so the line still says which window,
    /// threshold and cycle fired.
    func post(_ request: UNNotificationRequest, logAs dedupKey: String? = nil,
              kind: AnalyticsEvent.NotificationKind, window: String? = nil) async {
        let what = dedupKey.map { "\(request.identifier) (\($0))" } ?? request.identifier
        do {
            try await center.add(request)
            Log.write("Notify", "posted \(what)")
            Analytics.capture(.notificationShown(kind, window: window))
        } catch {
            Log.write("Notify", "could not post \(what): \(error)")
        }
    }

    // MARK: - Cycle dedup helpers (keyed via ClaudeCodeMeta)

    /// Returns true if we've already notified for this key. Returns
    /// false on read failure rather than throwing so the caller never
    /// silently suppresses a notification because of a transient
    /// SwiftData hiccup.
    private func alreadyNotified(key: String, in context: ModelContext) -> Bool {
        let predicate = #Predicate<ClaudeCodeMeta> { $0.key == key }
        let descriptor = FetchDescriptor<ClaudeCodeMeta>(predicate: predicate)
        guard let rows = try? context.fetch(descriptor) else { return false }
        return rows.first?.value == "1"
    }

    private func markNotified(key: String, in context: ModelContext) {
        let predicate = #Predicate<ClaudeCodeMeta> { $0.key == key }
        let descriptor = FetchDescriptor<ClaudeCodeMeta>(predicate: predicate)
        if let existing = try? context.fetch(descriptor).first {
            existing.value = "1"
        } else {
            context.insert(ClaudeCodeMeta(key: key, value: "1"))
        }
        try? context.save()
    }
}
