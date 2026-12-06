import Foundation
import SwiftData
import Testing
@testable import PacerCore
import PacerUI

/// The Projects tab's read (#573): the key it builds in `body`, which read it
/// shows, and the rows the read returns. The SwiftUI half (`.task(id:)`
/// re-running on the key) is the framework's; what decides what lands on
/// screen, and what it holds, is here.
@Suite("Projects read")
@MainActor
struct ProjectsReadTests {

    // MARK: - The key

    /// A gate, a samples signal and a collections signal of their own, with
    /// displays driven here.
    @MainActor
    private final class Rig {
        let center = NotificationCenter()
        var allAsleep = false
        private(set) var gate: ViewRefreshGate!
        private(set) var signal: SampleWriteSignal!
        let collections = CollectionsWriteSignal()

        init() {
            gate = ViewRefreshGate(center: center,
                                   allDisplaysAsleep: { [unowned self] in self.allAsleep },
                                   log: { _ in })
            signal = SampleWriteSignal(center: center)
            gate.displaysReported(asleep: false)
        }

        func key(_ view: ProjectsReadKey.View = .init(account: nil, since: "2026-09-07")) -> ProjectsReadKey {
            ProjectsReadKey(view: view, signal: signal, collections: collections)
        }

        func scan() {
            center.post(name: .pacerScanCycleDidComplete, object: ScanCycleSummary(samplesChanged: true))
        }

        func merge() {
            center.post(name: .pacerScanCycleDidComplete,
                        object: ScanCycleSummary(projectAttributionChanged: true))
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

    /// Every input moves the key, so the page's task re-runs on each: the
    /// scope, the range, the day, a write, a merge and a collection edit. Only
    /// the scope and the range make it another view.
    @Test func theKeyMovesOnEveryInput() {
        let rig = Rig()
        let base = rig.key()
        #expect(base.day == PacerToday.shared.key)
        #expect(rig.key() == base)

        let account = rig.key(.init(account: "orgA", since: "2026-09-07"))
        #expect(account != base)
        #expect(!account.sameView(as: base))

        let range = rig.key(.init(account: nil, since: "2026-11-06"))
        #expect(range != base)
        #expect(!range.sameView(as: base))

        let allTime = rig.key(.init(account: nil, since: nil))
        #expect(allTime != base)
        #expect(!allTime.sameView(as: base))

        let nextDay = ProjectsReadKey(view: base.view, day: "2099-01-01", writes: base.writes,
                                      attributions: base.attributions, collections: base.collections)
        #expect(nextDay != base)
        #expect(nextDay.sameView(as: base))

        rig.scan()
        let written = rig.key()
        #expect(written != base)
        #expect(written.sameView(as: base))

        rig.merge()
        let merged = rig.key()
        #expect(merged != written)
        #expect(merged.sameView(as: base))

        rig.collections.saved()
        let edited = rig.key()
        #expect(edited != merged)
        #expect(edited.sameView(as: base))
    }

    /// While every display sleeps the key holds through any number of scans
    /// and merges: no read, no rebuild, nothing on the main thread for a
    /// window nobody can see. Wake moves it once.
    @Test func asleepTheKeyHoldsAndWakeMovesItOnce() {
        let rig = Rig()
        let before = rig.key()
        rig.sleep()
        for _ in 0..<50 {
            rig.scan()
            rig.merge()
        }
        #expect(rig.key() == before)

        rig.wake()
        let woken = rig.key()
        #expect(woken != before)
        #expect(woken.writes == before.writes + 1)
        #expect(woken.attributions == before.attributions + 1)
        // A second wake report delivers nothing new.
        rig.gate.displaysReported(asleep: false)
        #expect(rig.key() == woken)
    }

    /// A poll writes no project row: it must not send the page to the store.
    @Test func aPollLeavesTheKey() {
        let rig = Rig()
        let before = rig.key()
        rig.center.post(name: .pacerScanCycleDidComplete,
                        object: ScanCycleSummary(rateLimitsChanged: true, rateLimitAccountId: "orgA"))
        #expect(rig.key() == before)
    }

    @Test func everyCollectionSaveMovesItsSignal() {
        let signal = CollectionsWriteSignal()
        signal.saved()
        signal.saved()
        #expect(signal.generation == 2)
    }

    // MARK: - Which read is shown

    private static func key(_ account: String?, _ since: String?, writes: UInt64) -> ProjectsReadKey {
        ProjectsReadKey(view: .init(account: account, since: since), day: "2026-12-05",
                        writes: writes, attributions: 0, collections: 0)
    }

    // The macros take their argument as a closure, which cannot mutate the
    // ledger: each step runs first, and its result is checked after.

    /// A read that lands after a newer one for the same view would put older
    /// rows back: it is dropped.
    @Test func aStaleReadNeverReplacesANewerOne() throws {
        var reads = DashboardReadLedger<ProjectsReadKey>()
        let olderAsked = reads.begin(Self.key(nil, "2026-09-07", writes: 1))
        let older = try #require(olderAsked)
        let newerAsked = reads.begin(Self.key(nil, "2026-09-07", writes: 2))
        let newer = try #require(newerAsked)
        let newerLanded = reads.land(newer)
        let olderLanded = reads.land(older)
        #expect(newerLanded)
        #expect(!olderLanded)
        #expect(reads.shown == newer.key)
    }

    /// A newer write arriving mid-read does not drop the read: during a burst
    /// of scans faster than a read, the page would never update.
    @Test func aReadOvertakenByAWriteStillLands() throws {
        var reads = DashboardReadLedger<ProjectsReadKey>()
        let firstAsked = reads.begin(Self.key(nil, nil, writes: 1))
        let first = try #require(firstAsked)
        let secondAsked = reads.begin(Self.key(nil, nil, writes: 2))
        let second = try #require(secondAsked)
        let firstLanded = reads.land(first)
        #expect(firstLanded)
        let secondLanded = reads.land(second)
        #expect(secondLanded)
        #expect(reads.shown == second.key)
    }

    /// A read for a scope or range left behind would draw one account's rows
    /// under another's name: dropped. The page keeps its previous rows until
    /// the wanted view's read lands.
    @Test func aReadForAViewLeftBehindIsDropped() throws {
        var reads = DashboardReadLedger<ProjectsReadKey>()
        let allAsked = reads.begin(Self.key(nil, "2026-09-07", writes: 1))
        let all = try #require(allAsked)
        let workAsked = reads.begin(Self.key("orgA", "2026-09-07", writes: 1))
        let work = try #require(workAsked)
        let allLanded = reads.land(all)
        let workLanded = reads.land(work)
        #expect(!allLanded)
        #expect(workLanded)

        let ninetyAsked = reads.begin(Self.key("orgA", "2026-09-07", writes: 2))

        let ninety = try #require(ninetyAsked)
        let weekAsked = reads.begin(Self.key("orgA", "2026-11-29", writes: 2))
        let week = try #require(weekAsked)
        let ninetyLanded = reads.land(ninety)
        let weekLanded = reads.land(week)
        #expect(!ninetyLanded)
        #expect(weekLanded)
    }

    /// A failed read keeps the rows when they are this view's, and clears
    /// them after a switch rather than leave another scope's rows up.
    @Test func aFailedReadKeepsThisViewsRowsOnly() throws {
        var reads = DashboardReadLedger<ProjectsReadKey>()
        let firstAsked = reads.begin(Self.key(nil, nil, writes: 1))
        let first = try #require(firstAsked)
        _ = reads.land(first)
        let againAsked = reads.begin(Self.key(nil, nil, writes: 2))
        let again = try #require(againAsked)
        let clearedSame = reads.failed(again)
        #expect(!clearedSame)

        let otherAsked = reads.begin(Self.key("orgA", nil, writes: 2))

        let other = try #require(otherAsked)
        let clearedOther = reads.failed(other)
        #expect(clearedOther)
    }

    private typealias Ticket = DashboardReadLedger<ProjectsReadKey>.Ticket

    // MARK: - The rows

    /// The rows the read returns are the rows the tab built on the main
    /// thread from its `@Query`s before #573, for every account and one, over
    /// a range and all time: the same projects in the same order, the same
    /// totals, badges and colours, the same collection chips, dots and
    /// "Made up of" parts.
    @Test(arguments: [
        ProjectsReadKey.View(account: nil, since: nil),
        ProjectsReadKey.View(account: nil, since: "2026-05-15"),
        ProjectsReadKey.View(account: "orgA", since: nil),
        ProjectsReadKey.View(account: "orgA", since: "2026-05-15"),
    ])
    func theReadMatchesTheOldMainThreadRows(view: ProjectsReadKey.View) throws {
        let container = try ProjectsFixture.container()
        let old = OldProjectsPage(context: ModelContext(container), view: view)
        let read = try #require(ProjectsRead.load(
            container: container, view: view, displayNames: pacerDisambiguatedNames))

        #expect(!old.rows.isEmpty)
        #expect(read.view == view)
        #expect(read.projects.map(\.path) == old.rows.map(\.path))
        for (new, was) in zip(read.projects, old.rows) {
            #expect(new.displayName == was.displayName, "\(was.path)")
            #expect(close(new.totals.cost, was.cost), "\(was.path)")
            #expect(new.totals.tokens == was.tokens, "\(was.path)")
            #expect(close(new.totals.costParts, was.costParts), "\(was.path)")
            #expect(new.totals.sessionCount == was.sessionCount, "\(was.path)")
            #expect(new.totals.lastActive == was.lastActive, "\(was.path)")
            #expect(new.modelCount == was.modelCount, "\(was.path)")
            #expect(new.hasGitRoot == was.hasGitRoot, "\(was.path)")
            #expect(new.colorSeed == was.colorSeed, "\(was.path)")
            #expect(new.colorHex == was.colorHex, "\(was.path)")
        }

        #expect(read.collections.map(\.id) == old.collections.map(\.id))
        #expect(read.collections.map(\.name) == old.collections.map(\.name))
        #expect(read.membership == old.membership)

        #expect(read.rollups.map(\.id) == old.rollups.map(\.id))
        for (new, was) in zip(read.rollups, old.rollups) {
            #expect(new.memberPaths == was.memberPaths, "\(was.name)")
            #expect(close(new.totals.cost, was.totals.cost), "\(was.name)")
            #expect(new.totals.tokens == was.totals.tokens, "\(was.name)")
            #expect(new.totals.sessionCount == was.totals.sessionCount, "\(was.name)")
            #expect(new.directProjectCount == was.directProjectCount, "\(was.name)")
            #expect(new.hasRule == was.hasRule, "\(was.name)")
        }

        #expect(Set(read.compositions.keys) == Set(old.compositions.keys))
        for (id, was) in old.compositions {
            let new = try #require(read.compositions[id])
            #expect(new.overlaps == was.overlaps)
            #expect(new.parts.map(\.id) == was.parts.map(\.id))
            for (n, w) in zip(new.parts, was.parts) {
                #expect(n.name == w.name)
                #expect(close(n.cost, w.cost) && close(n.share, w.share))
                #expect(n.isDirect == w.isDirect)
            }
        }
    }

    /// The fixture exercises what the page draws: a scope with fewer
    /// projects, a range that drops one, the badges, a colour, a nested
    /// collection with an overlap and a direct part.
    @Test func theFixtureCoversWhatThePageDraws() throws {
        let container = try ProjectsFixture.container()
        let all = try #require(ProjectsRead.load(
            container: container, view: .init(account: nil, since: nil), displayNames: pacerDisambiguatedNames))
        let ranged = try #require(ProjectsRead.load(
            container: container, view: .init(account: nil, since: "2026-05-15"),
            displayNames: pacerDisambiguatedNames))
        let scoped = try #require(ProjectsRead.load(
            container: container, view: .init(account: "orgA", since: nil), displayNames: pacerDisambiguatedNames))

        #expect(ranged.projects.count < all.projects.count)
        #expect(scoped.projects.count < all.projects.count)
        #expect(Set(all.projects.map(\.hasGitRoot)) == [true, false, nil])
        #expect(all.projects.contains { $0.colorHex == "#112233" })
        // Two "website"s, told apart.
        let websites = all.projects.filter { $0.path.hasSuffix("/website") }.map(\.displayName)
        #expect(websites.count == 2 && Set(websites).count == 2)
        let nested = try #require(all.compositions[ProjectsFixture.workId])
        #expect(nested.overlaps)
        #expect(nested.parts.contains { $0.isDirect })
        // Two equal costs in the range: path breaks the tie, so the order
        // never flips between reads.
        let tied = ranged.projects.filter { $0.path.hasPrefix("/w/acme/") }
        #expect(tied.map(\.path) == ["/w/acme/api", "/w/acme/web"])
        #expect(tied[0].totals.cost == tied[1].totals.cost)
        // A rule matches the projects under it.
        #expect(all.rollups.first { $0.id == "globbed" }?.memberPaths == ["/p/website", "/q/website"])
    }

    // MARK: - The page

    /// The page no longer re-runs on the scan-meta probe, or on any `@Query`:
    /// SwiftData re-fetches those on the main thread after every save, which
    /// no gate can hold. It reads on `ProjectsReadKey`.
    @Test func theProjectsPageHoldsNoQuery() throws {
        let body = try Self.code("App/Views/ProjectsView.swift")
        #expect(!body.contains("@Query"))
        #expect(!body.contains("scanCompletedProbe"))
        #expect(!body.contains("scanMeta"))
        #expect(body.contains("ProjectsReadKey(view:"))
        #expect(body.contains(".task(id: key)"))
    }

    /// Models had the same shape (two rollup `@Query`s and a rebuild on the
    /// scan-meta one) and reads on `DashboardRollupKey` now.
    @Test func theModelsPageHoldsNoQuery() throws {
        let body = try Self.code("App/Views/ModelsView.swift")
        #expect(!body.contains("@Query"))
        #expect(!body.contains("scanCompletedProbe"))
        #expect(body.contains("DashboardRollupKey(account:"))
        #expect(body.contains(".task(id: key)"))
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

    // MARK: - Helpers

    private func close(_ a: Double, _ b: Double) -> Bool { abs(a - b) < 1e-9 }

    private func close(_ a: CostComponents, _ b: CostComponents) -> Bool {
        close(a.input, b.input) && close(a.output, b.output) && close(a.cacheRead, b.cacheRead)
            && close(a.cacheWrite5m, b.cacheWrite5m) && close(a.cacheWrite1h, b.cacheWrite1h)
    }
}

/// A store with what the Projects page draws from.
private enum ProjectsFixture {
    static let workId = "work"

    private static func at(_ hours: Double) -> Date {
        Date(timeIntervalSince1970: 1_780_000_000 + hours * 3600)
    }

    private static func parts(_ cost: Double) -> CostComponents {
        CostComponents(input: cost * 0.1, output: cost * 0.5, cacheRead: cost * 0.2,
                       cacheWrite5m: cost * 0.15, cacheWrite1h: cost * 0.05)
    }

    private struct Day {
        let path: String
        let date: String
        let cost: Double
        let tokens: Int64
        let sessions: Int
        let models: Int
        let hour: Double
    }

    private static let days: [Day] = [
        Day(path: "/w/acme/api", date: "2026-06-01", cost: 3, tokens: 1000, sessions: 2, models: 2, hour: 10),
        Day(path: "/w/acme/api", date: "2026-05-01", cost: 7, tokens: 4000, sessions: 1, models: 1, hour: 1),
        Day(path: "/w/acme/web", date: "2026-06-02", cost: 3, tokens: 900, sessions: 3, models: 1, hour: 20),
        Day(path: "/p/website", date: "2026-06-03", cost: 1.25, tokens: 300, sessions: 1, models: 1, hour: 30),
        Day(path: "/q/website", date: "2026-06-03", cost: 0.75, tokens: 200, sessions: 1, models: 2, hour: 31),
        Day(path: "/p/tool", date: "2026-05-20", cost: 0.5, tokens: 50, sessions: 1, models: 1, hour: 5),
        Day(path: "/p/tool", date: "2026-04-01", cost: 2, tokens: 60, sessions: 1, models: 1, hour: 2),
        // Only before the range: in all time, not in the range.
        Day(path: "/old/retired", date: "2026-03-01", cost: 4, tokens: 70, sessions: 2, models: 1, hour: 0),
        Day(path: ProjectDailyAggregate.unknownProjectPath, date: "2026-06-01", cost: 0.1, tokens: 5,
            sessions: 1, models: 1, hour: 9),
    ]

    /// Which days each account had: orgA most of them, orgB the rest.
    private static let accountOf: [String: String] = [
        "/w/acme/web": "orgB", "/q/website": "orgB",
    ]

    static func container() throws -> ModelContainer {
        let container = try PacerStore.makeInMemoryContainer()
        let context = ModelContext(container)
        for d in days {
            let tokens = TokenBreakdown(inputTokens: d.tokens, outputTokens: d.tokens / 2,
                                        cacheReadTokens: d.tokens * 3, cacheCreation5mTokens: d.tokens / 4,
                                        cacheCreation1hTokens: d.tokens / 8)
            let global = ProjectDailyAggregate(
                projectPath: d.path, date: d.date,
                inputTokens: tokens.inputTokens, outputTokens: tokens.outputTokens,
                cacheReadTokens: tokens.cacheReadTokens,
                cacheCreation5mTokens: tokens.cacheCreation5mTokens,
                cacheCreation1hTokens: tokens.cacheCreation1hTokens,
                totalCostUSD: d.cost, sessionCount: d.sessions, modelCount: d.models,
                lastActive: at(d.hour))
            global.costComponents = parts(d.cost)
            context.insert(global)
            let scoped = AccountProjectDailyAggregate(
                accountId: accountOf[d.path] ?? "orgA", projectPath: d.path, date: d.date,
                inputTokens: tokens.inputTokens, outputTokens: tokens.outputTokens,
                cacheReadTokens: tokens.cacheReadTokens,
                cacheCreation5mTokens: tokens.cacheCreation5mTokens,
                cacheCreation1hTokens: tokens.cacheCreation1hTokens,
                totalCostUSD: d.cost, sessionCount: d.sessions, modelCount: d.models,
                lastActive: at(d.hour), sessionIdsJSON: Data(), modelBreakdownJSON: nil)
            scoped.costComponents = parts(d.cost)
            context.insert(scoped)
        }
        context.insert(ProjectPathProbe(path: "/w/acme/api", gitRoot: "/w/acme/api"))
        context.insert(ProjectPathProbe(path: "/p/tool", gitRoot: nil))
        context.insert(ProjectMeta(projectPath: "/w/acme/api", colorSeed: "git@example.com:acme/api"))
        context.insert(ProjectMeta(projectPath: "/p/tool", colorSeed: "/p/tool", colorHex: "#112233"))

        let acme = ProjectCollection(id: "acme", name: "Acme", sortOrder: 1, rules: ["/w/acme"])
        let websites = ProjectCollection(
            id: "websites", name: "Websites", sortOrder: 2,
            includePaths: ["/p/website", "/q/website", "/w/acme/web"], excludePaths: ["/q/website"])
        let work = ProjectCollection(
            id: workId, name: "All work", sortOrder: 3,
            includePaths: ["/p/tool"], childCollectionIDs: ["acme", "websites", "gone"])
        let globbed = ProjectCollection(id: "globbed", name: "Every website", sortOrder: 4, rules: ["/*/website"])
        let empty = ProjectCollection(id: "empty", name: "Nothing yet", sortOrder: 0, includePaths: ["/nowhere"])
        for c in [acme, websites, work, globbed, empty] { context.insert(c) }
        try context.save()
        return container
    }
}

/// The Projects page as it was built on the main thread before #573
/// (`ProjectsContent.computeAllRowsSync`, `refreshAllRows` and
/// `scopeComposition`), from what its `@Query`s returned, kept here verbatim
/// so the off-main read is held to it.
@MainActor
private struct OldProjectsPage {
    struct Row {
        let path: String
        let displayName: String
        let cost: Double
        let tokens: TokenBreakdown
        let costParts: CostComponents
        let sessionCount: Int
        let lastActive: Date
        let modelCount: Int
        /// The badge with every folder present: nil for `.unknown`, else git
        /// or no git.
        let hasGitRoot: Bool?
        let colorSeed: String?
        let colorHex: String?
    }

    struct Composition {
        struct Part { let id: String; let name: String; let cost: Double; let share: Double; let isDirect: Bool }
        let parts: [Part]
        let overlaps: Bool
    }

    let rows: [Row]
    let collections: [ProjectCollection]
    let membership: [String: [String]]
    let rollups: [CollectionRollupResult]
    let compositions: [String: Composition]

    init(context: ModelContext, view: ProjectsReadKey.View) {
        // The `@Query`s, as `ProjectsContent.init` built them.
        let acct = view.account ?? UsageScope.noAccountSentinel
        let aggregates: [any ProjectDailyReadable]
        if let cutoffString = view.since {
            aggregates = view.account == nil
                ? (try? context.fetch(FetchDescriptor<ProjectDailyAggregate>(
                    predicate: #Predicate { $0.date >= cutoffString }))) ?? []
                : (try? context.fetch(FetchDescriptor<AccountProjectDailyAggregate>(
                    predicate: #Predicate { $0.date >= cutoffString && $0.accountId == acct }))) ?? []
        } else {
            aggregates = view.account == nil
                ? (try? context.fetch(FetchDescriptor<ProjectDailyAggregate>())) ?? []
                : (try? context.fetch(FetchDescriptor<AccountProjectDailyAggregate>(
                    predicate: #Predicate { $0.accountId == acct }))) ?? []
        }
        let probes = (try? context.fetch(FetchDescriptor<ProjectPathProbe>())) ?? []
        let collections = (try? context.fetch(FetchDescriptor<ProjectCollection>(
            sortBy: [SortDescriptor(\ProjectCollection.sortOrder, order: .reverse)]))) ?? []
        let projectMetas = (try? context.fetch(FetchDescriptor<ProjectMeta>())) ?? []
        self.collections = collections

        // computeAllRowsSync
        struct Acc {
            var totals = ProjectUsageTotals.zero
            var modelCount: Int = 0
        }
        var byProject: [String: Acc] = [:]
        for r in aggregates {
            var a = byProject[r.projectPath] ?? Acc()
            a.totals.add(r)
            a.modelCount += r.modelCount
            byProject[r.projectPath] = a
        }
        let probeByPath = Dictionary(uniqueKeysWithValues: probes.map { ($0.path, $0) })
        let names = pacerDisambiguatedNames(Array(byProject.keys))
        let metaByPath = Dictionary(projectMetas.map { ($0.projectPath, $0) }, uniquingKeysWith: { a, _ in a })
        let unsorted = byProject.map { (key, a) in
            Row(
                path: key,
                displayName: names[key] ?? pacerShortPath(key),
                cost: a.totals.cost,
                tokens: a.totals.tokens,
                costParts: a.totals.costParts,
                sessionCount: a.totals.sessionCount,
                lastActive: a.totals.lastActive,
                modelCount: a.modelCount,
                hasGitRoot: probeByPath[key].map { $0.gitRoot != nil },
                colorSeed: metaByPath[key]?.colorSeed,
                colorHex: metaByPath[key]?.colorHex
            )
        }
        let rows = unsorted.sorted { lhs, rhs in
            lhs.cost != rhs.cost ? lhs.cost > rhs.cost : lhs.path < rhs.path
        }
        self.rows = rows

        // refreshAllRows
        let allPaths = rows.map(\.path)
        membership = CollectionResolver.membership(
            of: allPaths, collections: collections, knownPaths: allPaths
        )
        rollups = CollectionUsageRollup
            .resolveAll(collections: collections, aggregates: aggregates)
            .sorted {
                $0.totals.cost != $1.totals.cost
                    ? $0.totals.cost > $1.totals.cost
                    : $0.id < $1.id
            }

        // scopeComposition, for every collection the filter could select.
        var compositions: [String: Composition] = [:]
        for selected in collections {
            guard let parent = collections.first(where: { $0.id == selected.id }),
                  !parent.childCollectionIDs.isEmpty else { continue }
            let byID = Dictionary(collections.map { ($0.id, $0) }, uniquingKeysWith: { a, _ in a })
            let perPath = CollectionUsageRollup.perPathTotals(from: aggregates)
            let known = Array(perPath.keys)
            let parentMembers = CollectionResolver.resolve(parent.id, collections: byID, knownPaths: known)
            let parentCost = CollectionUsageRollup.totals(for: parentMembers, perPath: perPath).cost
            guard parentCost > 0 else { continue }

            var parts: [Composition.Part] = []
            var childUnion: Set<String> = []
            var shareSum = 0.0
            for cid in parent.childCollectionIDs {
                guard let child = byID[cid] else { continue }
                let m = CollectionResolver.resolve(cid, collections: byID, knownPaths: known)
                childUnion.formUnion(m)
                let cost = CollectionUsageRollup.totals(for: m, perPath: perPath).cost
                let share = cost / parentCost
                shareSum += share
                parts.append(.init(id: cid, name: child.name, cost: cost, share: share, isDirect: false))
            }
            let directOnly = parentMembers.subtracting(childUnion)
            let directCost = CollectionUsageRollup.totals(for: directOnly, perPath: perPath).cost
            if directCost > 0 {
                parts.append(.init(id: "__direct__", name: "Directly in \(parent.name)",
                                   cost: directCost, share: directCost / parentCost, isDirect: true))
            }
            let overlaps = (shareSum + directCost / parentCost) > 1.001
            compositions[parent.id] = Composition(parts: parts.sorted { $0.cost > $1.cost }, overlaps: overlaps)
        }
        self.compositions = compositions
    }
}
