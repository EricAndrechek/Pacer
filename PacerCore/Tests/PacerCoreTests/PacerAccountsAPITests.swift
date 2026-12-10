import Foundation
import SwiftData
import Testing
@testable import PacerCore

@Suite("Accounts over the HTTP API")
struct PacerAccountsAPITests {

    private func row(id: String, label: String, displayName: String,
                     organizationName: String? = nil, active: Bool = false,
                     unattributed: Bool = false,
                     cost: Double = 0) -> PacerAccountList.Row {
        PacerAccountList.Row(
            id: id, label: label, displayName: displayName,
            organizationName: organizationName, subscriptionType: "max20x",
            isActive: active, unattributed: unattributed,
            firstSeenAt: Date(timeIntervalSince1970: 1_700_000_000),
            lastSeenAt: Date(timeIntervalSince1970: 1_700_100_000),
            usage: PacerAccountList.Usage(
                input: 10, output: 20, cacheRead: 30, cacheCreation5m: 4,
                cacheCreation1h: 2, costUSD: cost,
                firstDate: "2026-01-01", lastDate: "2026-09-04"),
            limits: PacerAccountList.Limits(
                fiveHourPercent: 42, fiveHourResetsAt: nil,
                sevenDayPercent: 11, sevenDayResetsAt: nil,
                overageUSD: 1.5, polledAt: nil))
    }

    private func usageRow(model: String, cost: Double,
                          input: Int = 100, output: Int = 200,
                          cacheRead: Int = 300) -> PacerDailyUsage.Row {
        PacerDailyUsage.Row(date: "2026-09-04", model: model, input: input, output: output,
                            cacheRead: cacheRead, cacheCreation5m: 0, cacheCreation1h: 0,
                            costUSD: cost, inProgress: true)
    }

    // MARK: - The list payload

    @Test func listEncodesIdentityUsageAndLimits() throws {
        let list = PacerAccountList(
            schemaVersion: 1,
            generatedAt: Date(timeIntervalSince1970: 1_700_000_000),
            activeAccountId: "org-work",
            accounts: [row(id: "org-work", label: "eng@example.com",
                           displayName: "Claude account (max20x)",
                           organizationName: "Acme", active: true, cost: 70.78)])
        let json = try list.encodedJSON()
        #expect(json.contains("\"activeAccountId\" : \"org-work\""))
        #expect(json.contains("\"organizationName\" : \"Acme\""))
        #expect(json.contains("\"costUSD\" : 70.78"))
        #expect(json.contains("\"fiveHourPercent\" : 42"))
    }

    /// The unattributed bucket is a row, not a hidden remainder: a consumer
    /// summing the array has to land on `/v1/usage/daily`'s global total.
    @Test func unattributedIsCarriedAsARowSoTheSumIsWhole() throws {
        let list = PacerAccountList(
            schemaVersion: 1, generatedAt: Date(), activeAccountId: "org-work",
            accounts: [row(id: "org-work", label: "w", displayName: "w", active: true, cost: 70),
                       row(id: "org-home", label: "h", displayName: "h", cost: 30),
                       row(id: PacerAccountsBuilder.unattributedAlias, label: "Unattributed",
                           displayName: "Unattributed", unattributed: true, cost: 5)])
        let total = list.accounts.compactMap(\.usage).reduce(0) { $0 + $1.costUSD }
        #expect(total == 105)
        #expect(list.accounts.filter(\.unattributed).count == 1)
    }

    /// The API names the unattributed row by its own stable alias, not by the
    /// rollup's internal key. That key must also survive SQLite: it once
    /// started with U+0000, which SQLite cut off (the store read it back as "").
    @Test func unattributedAliasIsURLSafeUnlikeTheRollupKey() {
        #expect(PacerAccountsBuilder.unattributedAlias == "unattributed")
        #expect(!AccountDailyAggregate.unattributedKey.contains("\u{0000}"))
        #expect(AccountDailyAggregate.unattributedKey != PacerAccountsBuilder.unattributedAlias)
        #expect(PacerAccountsBuilder.unattributedAlias
            .addingPercentEncoding(withAllowedCharacters: .urlQueryAllowed)
            == PacerAccountsBuilder.unattributedAlias)
    }

    @Test func unknownAccountCarriesTheLegalValues() {
        let error = PacerAccountsBuilder.ResolveError.unknownAccount(known: ["org-work", "unattributed"])
        guard case .unknownAccount(let known) = error else { return #expect(Bool(false)) }
        #expect(known == ["org-work", "unattributed"])
    }

    // MARK: - The scoped usage payloads

    @Test func scopedPayloadsEchoTheAccountAndUnscopedOnesOmitIt() throws {
        let scoped = PacerDailyUsage(
            schemaVersion: 1, generatedAt: Date(), account: "org-work",
            today: "2026-09-04", rows: [usageRow(model: "claude-opus-5", cost: 1)])
        #expect(try scoped.encodedJSON().contains("\"account\" : \"org-work\""))

        let global = PacerDailyUsage(
            schemaVersion: 1, generatedAt: Date(), account: nil,
            today: "2026-09-04", rows: [usageRow(model: "claude-opus-5", cost: 1)])
        #expect(!(try global.encodedJSON().contains("\"account\"")))

        let models = PacerModelUsage(
            schemaVersion: 1, generatedAt: Date(), account: "org-home", models: [])
        #expect(try models.encodedJSON().contains("\"account\" : \"org-home\""))
    }

    // MARK: - Prometheus

    @Test func perAccountSeriesUseTheIdAndNeverTheEmailLabel() throws {
        let text = metrics(accounts: [
            PacerMetrics.AccountToday(
                account: row(id: "org-work", label: "eng@example.com",
                             displayName: "Claude account (max20x)",
                             organizationName: "Globex", active: true),
                models: [usageRow(model: "claude-opus-5", cost: 2.5)]),
            PacerMetrics.AccountToday(
                account: row(id: "org-home", label: "me@example.com",
                             displayName: "Claude account (max20x)"),
                models: [usageRow(model: "claude-opus-5", cost: 0.25)]),
        ])
        #expect(text.contains("pacer_account_cost_usd{account=\"org-work\"} 2.5"))
        #expect(text.contains("pacer_account_tokens{account=\"org-home\",kind=\"output\"} 200"))
        // Checked as individual labels rather than one exact sequence: the
        // order is incidental to what this is protecting, and pinning it made
        // adding `plan` look like a regression.
        let info = text.split(separator: "\n").first { $0.hasPrefix("pacer_account_info{account=\"org-work\"") }
        let line = try #require(info.map(String.init))
        #expect(line.contains("name=\"Globex\""))
        #expect(line.contains("active=\"true\""))
        // The plan is the denominator a percentage per hour is read against.
        #expect(line.contains("plan=\"max20x\""))
        // The display label may be an email; a scraped endpoint must not carry one.
        #expect(!text.contains("@example.com"))
    }

    /// A single-account install would emit the same numbers twice under a
    /// different name, so it emits none.
    @Test func perAccountSeriesAreOmittedWithOneAccount() {
        let text = metrics(accounts: [
            PacerMetrics.AccountToday(
                account: row(id: "org-work", label: "w", displayName: "w", active: true),
                models: [usageRow(model: "claude-opus-5", cost: 2.5)]),
        ])
        #expect(!text.contains("pacer_account_cost_usd"))
        #expect(!text.contains("pacer_account_info"))
    }

    /// A name the user typed is published verbatim — it is the only readable
    /// label available, and they chose it.
    @Test func infoSeriesPublishesADeliberateRename() {
        let text = metrics(accounts: [
            PacerMetrics.AccountToday(
                account: row(id: "a", label: "someone@example.com", displayName: "Work"),
                models: []),
            PacerMetrics.AccountToday(
                account: row(id: "b", label: "other@example.com", displayName: "Personal"),
                models: []),
        ])
        #expect(text.contains("account=\"a\",name=\"Work\""))
        #expect(text.contains("account=\"b\",name=\"Personal\""))
    }

    /// The case that actually happens: Anthropic derives the org name from the
    /// account's email, so `organizationName` is
    /// `"<someone>@<domain>'s Organization"` and nothing observed is safe to
    /// scrape. Caught live — the first version of this shipped the address.
    @Test func infoSeriesNeverPublishesAnEmailDerivedOrgName() {
        let text = metrics(accounts: [
            PacerMetrics.AccountToday(
                account: row(id: "0000-1111-aaaa-4ea8", label: "someone@example.com",
                             displayName: "Claude account (max)",
                             organizationName: "someone@example.com's Organization"),
                models: []),
            PacerMetrics.AccountToday(
                account: row(id: "2222-3333-bbbb-8c95", label: "other@example.com",
                             displayName: "Claude account (max)",
                             organizationName: "other@example.com's Organization"),
                models: []),
        ])
        #expect(!text.contains("@"))
        #expect(text.contains("name=\"Account 4ea8\""))
        #expect(text.contains("name=\"Account 8c95\""))
    }

    /// A real org name — one that is not just an address — is worth keeping.
    @Test func infoSeriesKeepsARealOrgName() {
        let text = metrics(accounts: [
            PacerMetrics.AccountToday(
                account: row(id: "a", label: "x", displayName: "Claude account (max)",
                             organizationName: "Globex"),
                models: []),
            PacerMetrics.AccountToday(
                account: row(id: "b", label: "y", displayName: "Claude account (max)"),
                models: []),
        ])
        #expect(text.contains("name=\"Globex\""))
        #expect(text.contains("name=\"Account b\""))
    }

    /// The rename is what makes `pacer_account_info` worth joining on: without
    /// one every account reports `Account <last 4>`, because nothing Pacer
    /// observes is safe to publish.
    @Test func aRenameReachesTheMetricLabel() {
        let text = metrics(accounts: [
            PacerMetrics.AccountToday(
                account: row(id: "0000-4ea8", label: "Personal", displayName: "Personal",
                             organizationName: "someone@example.com's Organization"),
                models: []),
            PacerMetrics.AccountToday(
                account: row(id: "1111-8c95", label: "someone@example.com",
                             displayName: "Claude account (max)"),
                models: []),
        ])
        #expect(text.contains("name=\"Personal\""))
        #expect(text.contains("name=\"Account 8c95\""))
        #expect(!text.contains("@"))
    }

    private func metrics(accounts: [PacerMetrics.AccountToday]) -> String {
        let snapshot = PacerSnapshotPayload(
            schemaVersion: 1, generatedAt: Date(timeIntervalSince1970: 1_700_000_000),
            limits: .init(fiveHour: nil, sevenDay: nil),
            cost: .init(todayUSD: 0, weekUSD: 0, monthUSD: 0, allTimeUSD: 0,
                        projectedTodayUSD: nil, projectedTodayLowUSD: nil, projectedTodayHighUSD: nil,
                        projectedMonthUSD: nil, projectedMonthLowUSD: nil, projectedMonthHighUSD: nil),
            tokens: .init(todayInput: 0, todayOutput: 0, todayCacheRead: 0, todayTotal: 0),
            pace: .init(percentile: nil, status: nil),
            session: nil, overageUSD: 0,
            dataSource: .init(source: nil, lastSampleAt: nil, ageSeconds: nil, forecastFresh: false))
        return PacerMetrics(snapshot: snapshot, todayAccounts: accounts,
                            version: "1.0", build: "1").prometheusText()
    }
}

/// Resolving a session's own config directory to the account signed into it.
///
/// The half of the join a client cannot do: a Claude Code session pinned to its
/// own profile knows the directory it was handed and nothing else, and only
/// Pacer knows whose login is inside it. Without this a script running in a
/// pinned session paces against whichever account holds the *default* login —
/// under concurrent use, a different account's windows entirely.
@Suite("Config directory resolves to an account")
struct PacerConfigDirResolutionTests {

    private static func makeContainer() throws -> ModelContainer {
        try ModelContainer(
            for: Account.self, AccountActivation.self,
            configurations: ModelConfiguration(isStoredInMemoryOnly: true))
    }

    @MainActor
    private static func seed(_ context: ModelContext) {
        // The default login: no root pinned to it.
        context.insert(AccountActivation(
            accountId: "org-work", startedAt: Date(timeIntervalSince1970: 1_000),
            endedAt: nil, rootPath: nil, source: AccountActivation.sourceObserved))
        // A second account running beside it in its own profile.
        context.insert(AccountActivation(
            accountId: "org-home", startedAt: Date(timeIntervalSince1970: 2_000),
            endedAt: nil, rootPath: "/tmp/profiles/2", source: AccountActivation.sourceObserved))
        // A profile that has since been handed back.
        context.insert(AccountActivation(
            accountId: "org-old", startedAt: Date(timeIntervalSince1970: 500),
            endedAt: Date(timeIntervalSince1970: 900), rootPath: "/tmp/profiles/9",
            source: AccountActivation.sourceObserved))
        try? context.save()
    }

    @MainActor
    @Test func aPinnedRootResolvesToItsOwnAccount() throws {
        let container = try Self.makeContainer()
        Self.seed(ModelContext(container))
        #expect(try PacerAccountsBuilder.resolve(configDir: "/tmp/profiles/2",
                                                 container: container) == "org-home")
    }

    /// `CLAUDE_CONFIG_DIR` is comma-separated; the first root an activation
    /// claims is the login the session is writing under.
    @MainActor
    @Test func aCommaSeparatedListPicksTheClaimedRoot() throws {
        let container = try Self.makeContainer()
        Self.seed(ModelContext(container))
        #expect(try PacerAccountsBuilder.resolve(
            configDir: "/tmp/nowhere,/tmp/profiles/2", container: container) == "org-home")
    }

    @MainActor
    @Test func trailingSlashesAndDotsAreTheSameDirectory() throws {
        let container = try Self.makeContainer()
        Self.seed(ModelContext(container))
        #expect(try PacerAccountsBuilder.resolve(configDir: "/tmp/profiles/2/",
                                                 container: container) == "org-home")
        #expect(try PacerAccountsBuilder.resolve(configDir: "/tmp/profiles/./2",
                                                 container: container) == "org-home")
    }

    /// A closed activation is not a live login: that profile is not currently
    /// anyone's, so the caller falls back to the active account rather than
    /// being told a stale answer.
    @MainActor
    @Test func aReleasedProfileResolvesToNothing() throws {
        let container = try Self.makeContainer()
        Self.seed(ModelContext(container))
        #expect(try PacerAccountsBuilder.resolve(configDir: "/tmp/profiles/9",
                                                 container: container) == nil)
    }

    /// A brand-new profile Pacer has never seen a login in is a real state, and
    /// "cannot say" beats inventing an account.
    @MainActor
    @Test func anUnknownRootIsNilRatherThanAGuess() throws {
        let container = try Self.makeContainer()
        Self.seed(ModelContext(container))
        #expect(try PacerAccountsBuilder.resolve(configDir: "/tmp/profiles/77",
                                                 container: container) == nil)
        #expect(try PacerAccountsBuilder.resolve(configDir: "", container: container) == nil)
    }
}

/// Turning Anthropic's tier string into a plan a human — or an agent sizing a
/// fan-out — can act on.
@Suite("Plan labels")
struct PlanLabelTests {

    private func credential(subscription: String?, tier: String?) -> OAuthCredential {
        OAuthCredential(accessToken: "x", expiresAt: nil,
                        subscriptionType: subscription, rateLimitTier: tier)
    }

    /// The reason this exists: `subscriptionType` calls both tiers "max", and
    /// an Ultra budget is not a Max one. Both read by the names Anthropic gave
    /// them on 2026-10-30 (Max 20× → Ultra, Max 5× → Max); the tier strings
    /// kept the old multipliers.
    @Test func theTierDistinguishesWhatTheSubscriptionTypeCannot() {
        #expect(credential(subscription: "max", tier: "default_claude_max_20x").planLabel == "Ultra")
        #expect(credential(subscription: "max", tier: "default_claude_max_5x").planLabel == "Max")
        // Both report the same coarse family.
        #expect(credential(subscription: "max", tier: nil).planLabel == "Max")
    }

    /// A Team seat reports a Max tier; the label names the plan it is on.
    @Test func teamAndEnterpriseSeatsAreLabelledByTheirSubscriptionFamily() {
        #expect(credential(subscription: "team", tier: "default_claude_max_5x").planLabel == "Team")
        #expect(credential(subscription: "Team", tier: nil).planLabel == "Team")
        #expect(credential(subscription: "enterprise", tier: "default_claude_max_20x").planLabel == "Enterprise")
        #expect(credential(subscription: "ENTERPRISE", tier: "default_claude_pro").planLabel == "Enterprise")
        #expect(credential(subscription: "max", tier: "default_claude_max_20x").planLabel == "Ultra")
        #expect(credential(subscription: "max", tier: "default_claude_max_5x").planLabel == "Max")
    }

    @Test func tiersWithoutAMultiplierReadAsTheirFamily() {
        #expect(credential(subscription: "pro", tier: "default_claude_pro").planLabel == "Pro")
        #expect(credential(subscription: "free", tier: "default_claude_free").planLabel == "Free")
    }

    /// Parsed rather than enumerated, so a tier that ships next month renders
    /// as itself instead of being mapped to something wrong — the same rule
    /// the rest of Pacer applies to Anthropic's open vocabularies.
    @Test func anUnfamiliarTierIsReportedRatherThanGuessedAt() {
        #expect(credential(subscription: "max", tier: "default_claude_ultra_50x").planLabel == "Ultra 50×")
        #expect(credential(subscription: nil, tier: "something_else_entirely").planLabel
            == "Something")
        #expect(credential(subscription: nil, tier: nil).planLabel == nil)
    }

    @Test func aBlankTierFallsBackToTheSubscription() {
        #expect(credential(subscription: "max", tier: "   ").planLabel == "Max")
        #expect(credential(subscription: "pro", tier: "").planLabel == "Pro")
    }

    // MARK: - Short ids (#184)

    /// `pacer accounts` prints ids cut to 8 characters, and that is what
    /// people paste back into `PACE_ACCOUNT`.
    @Test func aUniquePrefixResolvesToTheFullId() throws {
        let known = ["74598a77-aaaa", "e34c1364-bbbb", "e34d0000-cccc"]
        #expect(try PacerAccountsBuilder.resolve("74598a77", known: known) == "74598a77-aaaa")
        #expect(try PacerAccountsBuilder.resolve("e34c", known: known) == "e34c1364-bbbb")
        #expect(try PacerAccountsBuilder.resolve("e34d0000-cccc", known: known) == "e34d0000-cccc")
    }

    @Test func anAmbiguousOrTooShortPrefixIsRejected() {
        let known = ["74598a77-aaaa", "e34c1364-bbbb", "e34d0000-cccc"]
        #expect(throws: PacerAccountsBuilder.ResolveError.self) {
            try PacerAccountsBuilder.resolve("e34", known: known)
        }
        #expect(throws: PacerAccountsBuilder.ResolveError.self) {
            try PacerAccountsBuilder.resolve("7459", known: ["74598a77-aaaa", "74599999-dddd"])
        }
        #expect(throws: PacerAccountsBuilder.ResolveError.self) {
            try PacerAccountsBuilder.resolve("ffff", known: known)
        }
    }
}
