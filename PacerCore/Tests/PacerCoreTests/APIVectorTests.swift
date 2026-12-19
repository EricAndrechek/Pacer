import Foundation
import SwiftData
import Testing
@testable import PacerCore

/// `core/testdata/api/` against the app's own answers (#692). The Rust core has to
/// answer the same routes from the same history, so that what reads the API today goes
/// on working there. A field renamed here without it would leave the two apart, each
/// with its tests green.
///
/// `history.json` is written by hand, the answers by this code. After a change to a
/// route, or to the history:
///
///     PACER_API_VECTORS=write make test FILTER=APIVectorTests
///
/// then read the diff: every changed line is something a client sees.
@Suite("API answers for the Rust core")
struct APIVectorTests {

    private static let testdata = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        .appendingPathComponent("core/testdata")
    private static let writing = ProcessInfo.processInfo.environment["PACER_API_VECTORS"] == "write"

    @ScanActor
    @Test func everyQuestionAboutTheHistory() async throws {
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .custom { decoder in
            let text = try decoder.singleValueContainer().decode(String.self)
            let style = Date.ISO8601FormatStyle(includingFractionalSeconds: text.contains("."))
            return try Date(text, strategy: style)
        }
        let file = Self.testdata.appendingPathComponent("api/history.json")
        let history = try decoder.decode(History.self, from: Data(contentsOf: file))
        let container = try await history.store(prices: Self.prices())
        for (file, question) in history.questions.sorted(by: { $0.key < $1.key }) {
            try Self.settle(file, Self.answer(question, from: container, history))
        }
    }

    /// The frozen price list, which the core prices with too.
    private static func prices() throws -> PricingTable.Snapshot {
        let file = testdata.appendingPathComponent("prices/list.json")
        let list = try CuratedPriceHistory.decode(Data(contentsOf: file))
        return .init(pricingByModel: [:], ledger: PriceLedger(records: list.records + list.catalog))
    }

    /// What the local server sends for `question`, without the parts that come from
    /// this process and not from the store.
    private static func answer(_ question: String, from container: ModelContainer, _ history: History) throws -> String {
        let url = try #require(URLComponents(string: question))
        let items = (url.queryItems ?? []).map { ($0.name, $0.value ?? "") }
        let query = Dictionary(items) { _, last in last }
        let now = history.now
        let context = ModelContext(container)
        let snapshot = try PacerAPISnapshot.build(container: container, activeAccountId: history.active,
                                                  desktop: nil, now: now)
        var account: String?
        switch snapshot.resolve(query) {
        case .all: break
        case .scoped(let key): account = key
        case .rejected(let message): return message
        }
        switch url.path {
        case "/metrics":
            return PacerOfflineAPI.metrics(snapshot: snapshot, query: query, now: now, version: "0", build: "0").body
        case "/v1/snapshot":
            return try #require(snapshot.payload(account: account, at: now)).encodedJSON()
        case "/v1/accounts":
            // It also looks for login profiles in the home folder of whoever runs this.
            let here = AccountParallelism.mode(context: context).rawValue
            let nowhere = AccountParallelism.mode(context: context, homeDirectory: testdata).rawValue
            return try PacerAccountsBuilder.list(context: context, now: now, clients: .empty).encodedJSON()
                .replacingOccurrences(of: "\"parallelism\" : \"\(here)\"", with: "\"parallelism\" : \"\(nowhere)\"")
        case "/v1/session":
            return PacerOfflineAPI.session(id: query["id"], snapshot: snapshot, now: now) { _ in nil }.body
        case "/v1/sessions":
            return PacerOfflineAPI.sessions(query: query, resolve: snapshot.resolve) { within, account in
                try PacerSessionLookupBuilder.list(container: container, withinSeconds: within,
                                                   account: account, now: now, desktop: nil)
            }.body
        case "/v1/usage/daily":
            let days = query["days"].flatMap { Int($0) } ?? 30
            return try PacerUsageBuilder.daily(context: context, days: days, account: account, now: now).encodedJSON()
        case "/v1/usage/models":
            return try PacerUsageBuilder.models(context: context, account: account, now: now).encodedJSON()
        case "/v1/limits/history":
            return try PacerLimitHistoryBuilder.history(
                container: container, hours: query["hours"].flatMap { Int($0) } ?? 24,
                bucketSeconds: PacerLimitHistoryBuilder.parseBucket(query["bucket"]),
                account: account, activeAccountId: history.active, now: now).encodedJSON()
        default:
            throw CocoaError(.featureUnsupported)
        }
    }

    /// Write the answer, or check that it is what writing would leave.
    private static func settle(_ file: String, _ answer: String) throws {
        let url = testdata.appendingPathComponent("api/\(file)")
        // Dollars are added up in whatever order a dictionary has, which changes their last digits.
        let rounded = answer.replacing(/\d+\.\d{10,}/) { number in
            Double(number.output).map { "\(($0 * 1e9).rounded() / 1e9)" } ?? String(number.output)
        }
        let text = rounded.hasSuffix("\n") ? rounded : rounded + "\n"
        if writing {
            try text.write(to: url, atomically: true, encoding: .utf8)
            return
        }
        let committed = try String(contentsOf: url, encoding: .utf8)
        guard committed != text else { return }
        let before = committed.split(separator: "\n"), after = text.split(separator: "\n")
        let changed = zip(before, after).first { $0 != $1 }
        Issue.record("\(file) is not what the app answers now, first at: \(changed?.1 ?? "(its end)")")
    }
}

/// `history.json`.
private struct History: Decodable {
    struct Login: Decodable {
        let id: String, name: String, active: Bool
        let loggedInSince: Date?
        let firstSeen: Date, lastSeen: Date
    }
    struct Request: Decodable {
        let at: Date, session: String, account: String?, folder: String, model: String
        let input: Int64, output: Int64, cacheRead: Int64, cacheWrite5m: Int64, cacheWrite1h: Int64
    }
    struct Reading: Decodable {
        struct Window: Decodable { let window: String, model: String?, percent: Double, resets: Date? }
        let at: Date, account: String, windows: [Window]
    }
    let now: Date
    let accounts: [Login], requests: [Request], readings: [Reading]
    /// The file each answer is in, and what was asked.
    let questions: [String: String]

    var active: String? { accounts.first(where: \.active)?.id }

    /// The store the app would have after all this, its rollups made by its own code.
    @ScanActor
    func store(prices: PricingTable.Snapshot) async throws -> ModelContainer {
        let container = try ModelContainer(
            for: Schema(PacerStore.allModelTypes),
            configurations: ModelConfiguration(isStoredInMemoryOnly: true))
        let context = ModelContext(container)
        for login in accounts {
            let last = readings.last { $0.account == login.id }
            func window(_ name: String) -> Reading.Window? { last?.windows.first { $0.window == name } }
            let short = window(RateLimitWindowName.fiveHour), long = window(RateLimitWindowName.sevenDay)
            context.insert(Account(
                id: login.id, organizationId: login.id, displayName: login.name, isActive: login.active,
                firstSeenAt: login.firstSeen, lastSeenAt: login.lastSeen,
                latestFiveHourPct: short?.percent, latestFiveHourResetsAt: short?.resets,
                latestSevenDayPct: long?.percent, latestSevenDayResetsAt: long?.resets,
                latestPolledAt: last?.at))
            if let since = login.loggedInSince {
                context.insert(AccountActivation(accountId: login.id, startedAt: since,
                                                 source: AccountActivation.sourceObserved))
            }
        }
        for reading in readings {
            for window in reading.windows {
                if let model = window.model {
                    context.insert(UsageLimitSample(
                        sampledAt: reading.at, identity: "\(window.window)|\(model)|", kind: window.window,
                        group: "weekly", label: model, percent: window.percent, resetsAt: window.resets,
                        severity: "normal", isActive: false, modelDisplayName: model,
                        source: RateLimitSource.oauth, accountId: reading.account))
                } else {
                    context.insert(RateLimitSample(
                        sampledAt: reading.at, window: window.window, usedPercentage: window.percent,
                        resetsAt: window.resets, source: RateLimitSource.oauth, accountId: reading.account))
                }
            }
        }
        var days = Set<DateModelPair>()
        for request in requests {
            let sample = TokenSample(
                sampledAt: request.at, date: TokenSample.formatDate(request.at), model: request.model,
                inputTokens: request.input, outputTokens: request.output, cacheReadTokens: request.cacheRead,
                cacheCreation5mTokens: request.cacheWrite5m, cacheCreation1hTokens: request.cacheWrite1h,
                sessionId: request.session, projectPath: request.folder)
            sample.accountId = request.account
            context.insert(sample)
            days.insert(DateModelPair(date: sample.date, model: sample.model))
        }
        try context.save()
        // One at a time in order: the order of the rows decides how the sums round.
        let daily = AggregateRecomputer(container: container, context: context, pricing: prices)
        for day in days.sorted(by: { ($0.date, $0.model) < ($1.date, $1.model) }) {
            _ = try await daily.recompute(pairs: [day])
        }
        let sessions = SessionInfoRecomputer(container: container, context: context, pricing: prices)
        for session in Set(requests.map(\.session)).sorted() {
            _ = try await sessions.recompute(sessionIds: [session])
        }
        try context.save()
        return container
    }
}
