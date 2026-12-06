import Foundation
import SwiftData
import Testing
@testable import PacerCore

/// History's and Settings' reads (#577): the keys their pages build in
/// `body`, which read each shows, and the rows each returns. The SwiftUI half
/// (`.task(id:)` re-running on a key) is the framework's; what decides what
/// lands on screen, and what it holds, is here.
@Suite("History and Settings reads")
@MainActor
struct HistorySettingsReadTests {

    // MARK: - Rig

    /// A gate and the signals the two pages key on, with displays driven here.
    @MainActor
    private final class Rig {
        let center = NotificationCenter()
        var allAsleep = false
        private(set) var gate: ViewRefreshGate!
        private(set) var samples: SampleWriteSignal!
        private(set) var accounts: AccountList!
        private(set) var rateLimits: RateLimitWriteSignal!
        let rules = AlertRulesWriteSignal()
        let collections = CollectionsWriteSignal()

        init() {
            gate = ViewRefreshGate(center: center,
                                   allDisplaysAsleep: { [unowned self] in self.allAsleep },
                                   log: { _ in })
            samples = SampleWriteSignal(center: center)
            accounts = AccountList(center: center, gate: gate)
            rateLimits = RateLimitWriteSignal(gate: gate)
            gate.displaysReported(asleep: false)
        }

        func historyKey(account: String? = nil, since: String? = "2025-11-01") -> HistoryReadKey {
            HistoryReadKey(view: .init(account: account, since: since), signal: samples)
        }

        func settingsKey(_ parts: SettingsReadKey.Parts, account: String? = nil) -> SettingsReadKey {
            SettingsReadKey(parts: parts, account: account, accountList: accounts,
                            rateLimits: rateLimits, rules: rules)
        }

        func scan() {
            center.post(name: .pacerScanCycleDidComplete, object: ScanCycleSummary(samplesChanged: true))
        }

        func poll() {
            center.post(name: .pacerScanCycleDidComplete,
                        object: ScanCycleSummary(rateLimitsChanged: true, rateLimitAccountId: "orgA"))
            rateLimits.note(Date(), account: "orgA")
            AccountWriteSignal.post(center: center)
        }

        func sleep() {
            allAsleep = true
            gate.displaysReported(asleep: true)
        }

        func wake() {
            allAsleep = false
            gate.displaysReported(asleep: false)
        }
    }

    // MARK: - History: the key

    /// Every input moves the key, so the page's task re-runs on each: the
    /// scope, the window, the day and a write. Only the scope and the window
    /// make it another view.
    @Test func theHistoryKeyMovesOnEveryInput() {
        let rig = Rig()
        let base = rig.historyKey()
        #expect(base.day == PacerToday.shared.key)
        #expect(rig.historyKey() == base)

        let account = rig.historyKey(account: "orgA")
        #expect(account != base)
        #expect(!account.sameView(as: base))

        let allTime = rig.historyKey(since: nil)
        #expect(allTime != base)
        #expect(!allTime.sameView(as: base))

        let nextDay = HistoryReadKey(view: base.view, day: "2099-01-01", writes: base.writes)
        #expect(nextDay != base)
        #expect(nextDay.sameView(as: base))

        rig.scan()
        let written = rig.historyKey()
        #expect(written != base)
        #expect(written.writes == base.writes + 1)
        #expect(written.sameView(as: base))
    }

    /// While every display sleeps the key holds through any number of scans:
    /// no read, no redraw, for a window nobody can see. Wake moves it once.
    @Test func asleepTheHistoryKeyHoldsAndWakeMovesItOnce() {
        let rig = Rig()
        let before = rig.historyKey()
        rig.sleep()
        for _ in 0..<50 { rig.scan() }
        #expect(rig.historyKey() == before)

        rig.wake()
        let woken = rig.historyKey()
        #expect(woken.writes == before.writes + 1)
        rig.gate.displaysReported(asleep: false)
        #expect(rig.historyKey() == woken)
    }

    /// A poll writes no turn: it must not send History to the store.
    @Test func aPollLeavesTheHistoryKey() {
        let rig = Rig()
        let before = rig.historyKey()
        rig.poll()
        #expect(rig.historyKey() == before)
    }

    /// The collection read and the chips key on the collections' own signal,
    /// which every collection save moves, where a `@Query` re-ran the page on
    /// every save of the store.
    @Test func aCollectionSaveMovesTheCollectionKey() {
        let rig = Rig()
        let view = CollectionHistoryData.Key(collectionId: "acme", accountId: nil, since: "2025-11-01")
        let before = CollectionHistoryReadKey(view: view, collections: rig.collections.generation)
        rig.collections.saved()
        let after = CollectionHistoryReadKey(view: view, collections: rig.collections.generation)
        #expect(after != before)
        #expect(after.sameView(as: before))
    }

    /// Every range but all time reads the same window, so a range switch
    /// inside it needs no read; all time reads everything.
    @Test func everyRangeButAllTimeReadsOneWindow() throws {
        let now = Date(timeIntervalSince1970: 1_780_000_000)
        let floor = try #require(Calendar.current.date(byAdding: .day, value: -HistoryRead.windowDays, to: now))
        let week = try #require(Calendar.current.date(byAdding: .day, value: -7, to: now))
        let year = try #require(Calendar.current.date(byAdding: .day, value: -365, to: now))
        #expect(HistoryRead.windowSince(week, now: now) == floor)
        #expect(HistoryRead.windowSince(year, now: now) == floor)
        #expect(HistoryRead.windowSince(nil, now: now) == nil)
    }

    // MARK: - History: which read is shown

    private static func historyKey(_ account: String?, _ since: String?, writes: UInt64) -> HistoryReadKey {
        HistoryReadKey(view: .init(account: account, since: since), day: "2026-12-05", writes: writes)
    }

    // The macros take their argument as a closure, which cannot mutate the
    // ledger: each step runs first, and its result is checked after.

    /// A read that lands after a newer one for the same view would put older
    /// rows back: it is dropped.
    @Test func aStaleHistoryReadNeverReplacesANewerOne() throws {
        var reads = DashboardReadLedger<HistoryReadKey>()
        let olderAsked = reads.begin(Self.historyKey(nil, "2025-11-01", writes: 1))
        let older = try #require(olderAsked)
        let newerAsked = reads.begin(Self.historyKey(nil, "2025-11-01", writes: 2))
        let newer = try #require(newerAsked)
        let newerLanded = reads.land(newer)
        let olderLanded = reads.land(older)
        #expect(newerLanded)
        #expect(!olderLanded)
        #expect(reads.shown == newer.key)
    }

    /// A newer write arriving mid-read does not drop the read: during a burst
    /// of scans faster than a read, the cards would never update.
    @Test func aHistoryReadOvertakenByAWriteStillLands() throws {
        var reads = DashboardReadLedger<HistoryReadKey>()
        let firstAsked = reads.begin(Self.historyKey(nil, nil, writes: 1))
        let first = try #require(firstAsked)
        let secondAsked = reads.begin(Self.historyKey(nil, nil, writes: 2))
        let second = try #require(secondAsked)
        let firstLanded = reads.land(first)
        let secondLanded = reads.land(second)
        #expect(firstLanded)
        #expect(secondLanded)
        #expect(reads.shown == second.key)
    }

    /// A read for a scope or window left behind would draw one account's rows
    /// under another's name: dropped.
    @Test func aHistoryReadForAViewLeftBehindIsDropped() throws {
        var reads = DashboardReadLedger<HistoryReadKey>()
        let allAsked = reads.begin(Self.historyKey(nil, "2025-11-01", writes: 1))
        let all = try #require(allAsked)
        let workAsked = reads.begin(Self.historyKey("orgA", "2025-11-01", writes: 1))
        let work = try #require(workAsked)
        let allLanded = reads.land(all)
        let workLanded = reads.land(work)
        #expect(!allLanded)
        #expect(workLanded)

        let failedAsked = reads.begin(Self.historyKey(nil, nil, writes: 1))
        let failed = try #require(failedAsked)
        // Failed after a switch: the page clears rather than keep orgA's rows
        // up under every account's name.
        let cleared = reads.failed(failed)
        #expect(cleared)
    }

    // MARK: - History: the rows

    /// The read returns the rows the cards' `@Query`s returned: the account
    /// rollups over the window, newest day first, every account or one, and
    /// the sessions of the window.
    @Test func theHistoryReadMatchesTheRollups() throws {
        let container = try HistoryFixture.container()
        let context = ModelContext(container)
        let now = HistoryFixture.now

        let ranged = try #require(HistoryRead.load(
            context: context, view: .init(account: nil, since: "2026-11-01"), now: now))
        let rangedDates = ranged.rows.map(\.date)
        #expect(rangedDates == ["2026-12-04", "2026-12-04", "2026-11-20"])
        #expect(ranged.rows.map(\.model) == ["haiku", "opus", "opus"])
        #expect(ranged.view == .init(account: nil, since: "2026-11-01"))

        let allTime = try #require(HistoryRead.load(
            context: context, view: .init(account: nil, since: nil), now: now))
        #expect(allTime.rows.count == 4)
        #expect(allTime.rows.last?.date == "2024-01-02")

        let scoped = try #require(HistoryRead.load(
            context: context, view: .init(account: "orgA", since: nil), now: now))
        #expect(scoped.rows.map(\.date) == ["2026-12-04"])
        #expect(scoped.rows.first?.totalCostUSD == 3)

        // Sessions: the window's only (the year-old one is past it), and the
        // account's only when scoped.
        let everySession = Set(allTime.sessions.map(\.sessionId))
        #expect(everySession == ["s-recent", "s-month"])
        let scopedSessions = scoped.sessions.map(\.sessionId)
        #expect(scopedSessions == ["s-recent"])

        // A new read is a new serial, so the cards refresh on it.
        let again = try #require(HistoryRead.load(
            context: context, view: .init(account: nil, since: nil), now: now))
        #expect(again.serial != allTime.serial)
    }

    /// The chips: every collection, newest first, as the `@Query` sorted them.
    @Test func theCollectionsReadIsNewestFirst() throws {
        let container = try HistoryFixture.container()
        let chips = try #require(HistoryRead.collections(in: ModelContext(container)))
        #expect(chips.map(\.id) == ["side", "acme"])
        #expect(chips.map(\.name) == ["Side", "Acme"])
    }

    // MARK: - History: the page

    /// The page and its heatmap hold no `@Query` and no scan-meta probe:
    /// SwiftData re-fetches those on the main thread after every save, which
    /// no gate can hold. They read on `HistoryReadKey`, the collections'
    /// signal and the collection read's key.
    @Test func theHistoryPageHoldsNoQuery() throws {
        let page = try Self.code("App/Views/HistoryView.swift")
        #expect(!page.contains("@Query"))
        #expect(!page.contains("Query("))
        #expect(!page.contains("scanCompletedProbe"))
        #expect(!page.contains("scanMeta"))
        #expect(page.contains("HistoryReadKey(view:"))
        #expect(page.contains("CollectionsWriteSignal.shared.generation"))
        #expect(page.contains(".task(id: rollupKey)"))
        #expect(page.contains(".task(id: collectionsKey)"))
        #expect(page.contains(".task(id: loadKey)"))

        let heatmap = try Self.code("App/Views/HeatmapCard.swift")
        #expect(!heatmap.contains("@Query"))
        #expect(!heatmap.contains("Query("))
        #expect(!heatmap.contains("scanMeta"))
    }

    // MARK: - Settings: the key

    /// Each part's signal moves the key of a card that draws that part, and
    /// no other card's: a poll must not send Custom alerts' rules to the
    /// store, and nothing but an account write moves the Menu bar card.
    @Test func theSettingsKeyMovesOnEveryInputOfItsParts() {
        let rig = Rig()
        let alerts = rig.settingsKey([.accounts, .rules, .scopedWindows], account: "orgA")
        let custom = rig.settingsKey([.accounts, .rules])
        let menuBar = rig.settingsKey(.accounts)

        AccountWriteSignal.post(center: rig.center)
        let alertsAfterAccount = rig.settingsKey([.accounts, .rules, .scopedWindows], account: "orgA")
        let customAfterAccount = rig.settingsKey([.accounts, .rules])
        let menuBarAfterAccount = rig.settingsKey(.accounts)
        #expect(alertsAfterAccount.accounts == alerts.accounts + 1)
        #expect(customAfterAccount != custom)
        #expect(menuBarAfterAccount != menuBar)
        // Older account rows are older data for the same card.
        #expect(alertsAfterAccount.sameView(as: alerts))

        rig.rateLimits.note(Date(), account: "orgA")
        let alertsAfterPoll = rig.settingsKey([.accounts, .rules, .scopedWindows], account: "orgA")
        #expect(alertsAfterPoll.limits == alertsAfterAccount.limits + 1)
        #expect(alertsAfterPoll.sameView(as: alertsAfterAccount))
        #expect(rig.settingsKey([.accounts, .rules]) == customAfterAccount)
        #expect(rig.settingsKey(.accounts) == menuBarAfterAccount)

        rig.rules.saved()
        let alertsAfterRule = rig.settingsKey([.accounts, .rules, .scopedWindows], account: "orgA")
        let customAfterRule = rig.settingsKey([.accounts, .rules])
        #expect(alertsAfterRule.rules == alertsAfterPoll.rules + 1)
        #expect(customAfterRule != customAfterAccount)
        #expect(rig.settingsKey(.accounts) == menuBarAfterAccount)
        // A rule save makes it another view: a read from before it would put
        // the old value back over the one the control just set.
        #expect(!alertsAfterRule.sameView(as: alertsAfterPoll))

        let otherLogin = rig.settingsKey([.accounts, .rules, .scopedWindows], account: "orgB")
        #expect(otherLogin != alertsAfterRule)
        #expect(!otherLogin.sameView(as: alertsAfterRule))
    }

    /// While every display sleeps, the polls' account and rate-limit writes
    /// hold: Settings neither reads nor redraws for a window nobody can see.
    /// Wake moves each once.
    @Test func asleepTheSettingsKeyHoldsAndWakeMovesItOnce() {
        let rig = Rig()
        let before = rig.settingsKey([.accounts, .rules, .scopedWindows], account: "orgA")
        rig.sleep()
        for _ in 0..<30 { rig.poll() }
        #expect(rig.settingsKey([.accounts, .rules, .scopedWindows], account: "orgA") == before)

        rig.wake()
        let woken = rig.settingsKey([.accounts, .rules, .scopedWindows], account: "orgA")
        #expect(woken.accounts == before.accounts + 1)
        #expect(woken.limits == before.limits + 1)
        #expect(woken.rules == before.rules)
    }

    @Test func everyRuleSaveMovesItsSignal() {
        let signal = AlertRulesWriteSignal()
        signal.saved()
        signal.saved()
        #expect(signal.generation == 2)
    }

    // MARK: - Settings: which read is shown

    private static func settingsKey(accounts: UInt64, rules: UInt64, account: String? = "orgA") -> SettingsReadKey {
        SettingsReadKey(parts: [.accounts, .rules, .scopedWindows], account: account,
                        accounts: accounts, limits: 0, rules: rules)
    }

    /// A read that lands after a newer one would put older rows back.
    @Test func aStaleSettingsReadNeverReplacesANewerOne() throws {
        var reads = DashboardReadLedger<SettingsReadKey>()
        let olderAsked = reads.begin(Self.settingsKey(accounts: 1, rules: 0))
        let older = try #require(olderAsked)
        let newerAsked = reads.begin(Self.settingsKey(accounts: 2, rules: 0))
        let newer = try #require(newerAsked)
        let newerLanded = reads.land(newer)
        let olderLanded = reads.land(older)
        #expect(newerLanded)
        #expect(!olderLanded)
    }

    /// A poll arriving mid-read does not drop it: older account rows are
    /// still this card's.
    @Test func aSettingsReadOvertakenByAPollStillLands() throws {
        var reads = DashboardReadLedger<SettingsReadKey>()
        let firstAsked = reads.begin(Self.settingsKey(accounts: 1, rules: 0))
        let first = try #require(firstAsked)
        let secondAsked = reads.begin(Self.settingsKey(accounts: 2, rules: 0))
        let second = try #require(secondAsked)
        let firstLanded = reads.land(first)
        let secondLanded = reads.land(second)
        #expect(firstLanded)
        #expect(secondLanded)
    }

    /// The user moves a slider while a read is in flight: the card already
    /// shows the new value (`AlertRuleWrites` returns it), and the read began
    /// before the save, so it must not land and put the old value back. The
    /// read after the save does.
    @Test func aReadFromBeforeARuleSaveNeverLandsOverIt() throws {
        var reads = DashboardReadLedger<SettingsReadKey>()
        let beforeAsked = reads.begin(Self.settingsKey(accounts: 1, rules: 0))
        let beforeSave = try #require(beforeAsked)
        let afterAsked = reads.begin(Self.settingsKey(accounts: 1, rules: 1))
        let afterSave = try #require(afterAsked)
        let beforeLanded = reads.land(beforeSave)
        #expect(!beforeLanded)
        let afterLanded = reads.land(afterSave)
        #expect(afterLanded)
        #expect(reads.shown == afterSave.key)
    }

    // MARK: - Settings: the rows

    /// The read returns what the cards' `@Query`s did: every account, the
    /// rules oldest first, and the login's latest poll's per-model windows in
    /// `latestBatch` order, the account-wide rows left out. A part not asked
    /// for is not read.
    @Test func theSettingsReadMatchesTheStore() throws {
        let container = try SettingsFixture.container()
        let context = ModelContext(container)

        let alertsKey = SettingsReadKey(parts: [.accounts, .rules, .scopedWindows], account: "orgA",
                                        accounts: 0, limits: 0, rules: 0)
        let alerts = try #require(SettingsRead.load(context: context, key: alertsKey))
        let accountIds = Set(alerts.accounts.map(\.id))
        #expect(accountIds == ["orgA", "orgB"])
        let ultra = try #require(alerts.accounts.first { $0.id == "orgB" })
        #expect(ultra.hasNoFiveHourWindow)
        let max = try #require(alerts.accounts.first { $0.id == "orgA" })
        #expect(!max.hasNoFiveHourWindow)
        #expect(max.shortLabel == "work")

        #expect(alerts.rules.map(\.id) == ["r-old", "r-mid", "r-new"])
        // The latest poll only, one row per window, the window in effect
        // first, then the hottest; the session-wide row is the 5h/7d's.
        #expect(alerts.scopedWindows.map(\.identity) == ["weekly|fable|", "weekly|haiku|", "weekly|opus|"])

        let otherLogin = SettingsReadKey(parts: .scopedWindows, account: "orgB",
                                         accounts: 0, limits: 0, rules: 0)
        let other = try #require(SettingsRead.load(context: context, key: otherLogin))
        #expect(other.scopedWindows.map(\.identity) == ["weekly|sonnet|"])
        #expect(other.accounts.isEmpty)
        #expect(other.rules.isEmpty)

        let accountsOnly = SettingsReadKey(parts: .accounts, account: nil, accounts: 0, limits: 0, rules: 0)
        let menuBar = try #require(SettingsRead.load(context: context, key: accountsOnly))
        #expect(menuBar.accounts.count == 2)
        #expect(menuBar.rules.isEmpty)
        #expect(menuBar.scopedWindows.isEmpty)
    }

    /// Every write saves, says so, and returns what it saved, which the card
    /// shows at once; the read that follows finds the same.
    @Test func ruleWritesSaveSignalAndReturnWhatTheySaved() throws {
        let container = try SettingsFixture.container()
        let context = ModelContext(container)
        let signal = AlertRulesWriteSignal()

        let added = AlertRuleWrites.insert(
            AlertRule(id: "r-added", name: "Fable", metric: AlertRuleMetric.rateLimitPct,
                      thresholdValue: 75, scopedWindow: "weekly|fable|"),
            in: context, signal: signal)
        #expect(added.thresholdValue == 75)
        #expect(signal.generation == 1)

        let moved = AlertRuleWrites.update("r-added", in: context, signal: signal) { $0.thresholdValue = 82 }
        #expect(moved?.thresholdValue == 82)
        #expect(signal.generation == 2)

        let switched = AlertRuleWrites.update("r-old", in: context, signal: signal) { $0.enabled = false }
        #expect(switched?.enabled == false)
        #expect(signal.generation == 3)

        AlertRuleWrites.delete("r-mid", in: context, signal: signal)
        #expect(signal.generation == 4)

        // Gone already: nothing written, nothing said.
        let missing = AlertRuleWrites.update("r-mid", in: context, signal: signal) { $0.enabled = true }
        #expect(missing == nil)
        AlertRuleWrites.delete("r-mid", in: context, signal: signal)
        #expect(signal.generation == 4)

        // A fresh context (the read's) sees every write.
        let key = SettingsReadKey(parts: .rules, account: nil, accounts: 0, limits: 0, rules: 0)
        let read = try #require(SettingsRead.load(context: ModelContext(container), key: key))
        #expect(read.rules.map(\.id) == ["r-old", "r-new", "r-added"])
        #expect(read.rules.first { $0.id == "r-added" }?.thresholdValue == 82)
        #expect(read.rules.first { $0.id == "r-old" }?.enabled == false)
    }

    /// A slider reports every drag event, most of them on the whole percent
    /// already saved: those write nothing and say nothing, so neither alert
    /// card reads again.
    @Test func aRuleWriteThatChangesNothingIsNotSaved() throws {
        let container = try SettingsFixture.container()
        let context = ModelContext(container)
        let signal = AlertRulesWriteSignal()

        let moved = AlertRuleWrites.update("r-mid", in: context, signal: signal) { $0.thresholdValue = 86 }
        #expect(moved?.thresholdValue == 86)
        #expect(signal.generation == 1)

        let same = AlertRuleWrites.update("r-mid", in: context, signal: signal) { $0.thresholdValue = 86 }
        #expect(same?.thresholdValue == 86)
        #expect(signal.generation == 1)

        let movedAgain = AlertRuleWrites.update("r-mid", in: context, signal: signal) { $0.thresholdValue = 87 }
        #expect(movedAgain?.thresholdValue == 87)
        #expect(signal.generation == 2)
    }

    /// The dormant windows are worked out over values as they were over
    /// models: configured scoped windows absent from the poll.
    @Test func dormantWindowsOverValues() throws {
        let container = try SettingsFixture.container()
        let key = SettingsReadKey(parts: .rules, account: nil, accounts: 0, limits: 0, rules: 0)
        let read = try #require(SettingsRead.load(context: ModelContext(container), key: key))
        let models = try ModelContext(container).fetch(FetchDescriptor<AlertRule>())
        let present: Set<String> = ["weekly|fable|"]
        let fromValues = read.rules.dormantScopedIdentities(present: present)
        let fromModels = ScopedRateLimitAlerts.dormantIdentities(in: models, present: present)
        #expect(fromValues == fromModels)
        #expect(fromValues == ["weekly|cowork|"])
    }

    // MARK: - Settings: the page

    /// The Settings page holds no `@Query`: the Menu bar, Rate-limit alerts
    /// and Custom alerts cards read on `SettingsReadKey`.
    @Test func theSettingsPageHoldsNoQuery() throws {
        let page = try Self.code("App/Views/SettingsView.swift")
        #expect(!page.contains("@Query"))
        #expect(!page.contains("Query("))
        #expect(!page.contains("@Bindable var rule"))
        #expect(page.contains("SettingsReadKey(parts: .accounts)"))
        #expect(page.contains("SettingsReadKey(parts: [.accounts, .rules, .scopedWindows], account: activeAccountId)"))
        #expect(page.contains("SettingsReadKey(parts: [.accounts, .rules])"))
        #expect(page.contains(".task(id: key)"))
    }

    /// A source file under the repo root, comments stripped.
    private static func code(_ path: String) throws -> String {
        let file = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent(path)
        let source = try String(contentsOf: file, encoding: .utf8)
        return source.components(separatedBy: "\n")
            .map { $0.components(separatedBy: "//").first ?? $0 }
            .joined(separator: "\n")
    }
}

/// A store with what History's unscoped cards draw.
private enum HistoryFixture {
    static let now = Date(timeIntervalSince1970: 1_796_400_000) // 2026-12-04

    private static func daysAgo(_ days: Double) -> Date {
        now.addingTimeInterval(-days * 86_400)
    }

    static func container() throws -> ModelContainer {
        let container = try PacerStore.makeInMemoryContainer()
        let context = ModelContext(container)
        context.insert(DailyAggregate(date: "2026-12-04", model: "opus", inputTokens: 10, totalCostUSD: 4))
        context.insert(DailyAggregate(date: "2026-12-04", model: "haiku", inputTokens: 5, totalCostUSD: 1))
        context.insert(DailyAggregate(date: "2026-11-20", model: "opus", inputTokens: 7, totalCostUSD: 2))
        context.insert(DailyAggregate(date: "2024-01-02", model: "opus", inputTokens: 3, totalCostUSD: 9))
        context.insert(AccountDailyAggregate(
            accountId: "orgA", date: "2026-12-04", model: "opus", inputTokens: 6, outputTokens: 0,
            cacheReadTokens: 0, cacheCreation5mTokens: 0, cacheCreation1hTokens: 0, totalCostUSD: 3))
        context.insert(AccountDailyAggregate(
            accountId: "orgB", date: "2026-11-20", model: "opus", inputTokens: 7, outputTokens: 0,
            cacheReadTokens: 0, cacheCreation5mTokens: 0, cacheCreation1hTokens: 0, totalCostUSD: 2))

        context.insert(SessionInfo(sessionId: "s-recent", firstSeenAt: daysAgo(1), lastSeenAt: daysAgo(0.5),
                                   projectPath: "/p/a"))
        context.insert(SessionInfo(sessionId: "s-month", firstSeenAt: daysAgo(30), lastSeenAt: daysAgo(29),
                                   projectPath: "/p/b"))
        context.insert(SessionInfo(sessionId: "s-old", firstSeenAt: daysAgo(500), lastSeenAt: daysAgo(499),
                                   projectPath: "/p/c"))
        context.insert(AccountSessionInfo(
            accountId: "orgA", sessionId: "s-recent", firstSeenAt: daysAgo(1), lastSeenAt: daysAgo(0.5),
            projectPath: "/p/a", ccVersion: nil, cumulativeCostUSD: 0, cumulativeInputTokens: 0,
            cumulativeOutputTokens: 0, cumulativeCacheReadTokens: 0, cumulativeCacheCreation5mTokens: 0,
            cumulativeCacheCreation1hTokens: 0, topModel: ""))
        context.insert(AccountSessionInfo(
            accountId: "orgB", sessionId: "s-month", firstSeenAt: daysAgo(30), lastSeenAt: daysAgo(29),
            projectPath: "/p/b", ccVersion: nil, cumulativeCostUSD: 0, cumulativeInputTokens: 0,
            cumulativeOutputTokens: 0, cumulativeCacheReadTokens: 0, cumulativeCacheCreation5mTokens: 0,
            cumulativeCacheCreation1hTokens: 0, topModel: ""))

        context.insert(ProjectCollection(id: "acme", name: "Acme", sortOrder: 1, rules: ["/w/acme"]))
        context.insert(ProjectCollection(id: "side", name: "Side", sortOrder: 2, includePaths: ["/p/a"]))
        try context.save()
        return container
    }
}

/// A store with what Settings' alerts and menu-bar cards draw.
private enum SettingsFixture {
    private static let base = Date(timeIntervalSince1970: 1_796_400_000)

    private static func at(_ minutes: Double) -> Date {
        base.addingTimeInterval(minutes * 60)
    }

    private static func window(_ identity: String, model: String?, percent: Double, active: Bool,
                               minutes: Double, account: String) -> UsageLimitSample {
        UsageLimitSample(sampledAt: at(minutes), identity: identity, kind: "weekly", group: "weekly",
                         label: identity, percent: percent, resetsAt: nil, severity: "normal",
                         isActive: active, modelId: model, source: "test", accountId: account)
    }

    static func container() throws -> ModelContainer {
        let container = try PacerStore.makeInMemoryContainer()
        let context = ModelContext(container)
        context.insert(Account(id: "orgA", organizationId: "orgA", displayName: "work", isActive: true,
                               firstSeenAt: base, lastSeenAt: base,
                               latestFiveHourPct: 20, latestSevenDayPct: 40))
        context.insert(Account(id: "orgB", organizationId: "orgB", displayName: "ultra", isActive: false,
                               firstSeenAt: base, lastSeenAt: base,
                               latestFiveHourPct: nil, latestSevenDayPct: 10))

        // Created out of order: the read sorts them oldest first.
        context.insert(AlertRule(id: "r-new", name: "Weekly", metric: AlertRuleMetric.weeklyCost,
                                 thresholdValue: 100, createdAt: at(30)))
        context.insert(AlertRule(id: "r-old", name: "Today", metric: AlertRuleMetric.todayCost,
                                 thresholdValue: 50, createdAt: at(10)))
        context.insert(AlertRule(id: "r-mid", name: "Cowork", metric: AlertRuleMetric.rateLimitPct,
                                 thresholdValue: 85, scopedWindow: "weekly|cowork|", createdAt: at(20)))

        // orgA: an earlier poll, then the latest one (two lanes, so one
        // window twice), plus the session-wide row the fixed windows own.
        context.insert(window("weekly|retired|", model: "retired", percent: 99, active: false,
                              minutes: 0, account: "orgA"))
        context.insert(window("weekly|opus|", model: "opus", percent: 30, active: false,
                              minutes: 60, account: "orgA"))
        context.insert(window("weekly|haiku|", model: "haiku", percent: 70, active: false,
                              minutes: 60, account: "orgA"))
        context.insert(window("weekly|haiku|", model: "haiku", percent: 71, active: false,
                              minutes: 60.01, account: "orgA"))
        context.insert(window("weekly|fable|", model: "fable", percent: 10, active: true,
                              minutes: 60, account: "orgA"))
        context.insert(window("session", model: nil, percent: 90, active: false,
                              minutes: 60, account: "orgA"))
        context.insert(window("weekly|sonnet|", model: "sonnet", percent: 40, active: false,
                              minutes: 60, account: "orgB"))
        try context.save()
        return container
    }
}
