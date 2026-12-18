import Foundation
import Testing
@testable import PacerCore

/// A small invented price file, requests, and what they cost: one rule at a time,
/// where the real list only shows the rules it happens to need.
struct PriceRuleVector: Encodable {
    let name: String
    /// One sentence, for whoever meets a failure.
    let proves: String
    let list: List
    var requests: [PriceVector]

    /// The published format (`site/public/price-history.schema.json`).
    struct List: Encodable {
        let schema = 1
        let asOf: String
        let records: [Row]
        let catalog: Catalog
        private enum CodingKeys: CodingKey { case schema, asOf, records, catalog }
    }

    struct Catalog: Encodable {
        let changedAt: String, checkedAt: String
        let records: [Row]
    }

    struct Row: Encodable {
        var model = "claude-x"
        var provider: String?
        var region: String?
        var speed: String?
        var tierAbovePromptTokens: Int64?
        var effectiveFrom: String
        var effectiveTo: String?
        var perMTok: Rates
        var fastMultiplier: Double?
        var regionalMultiplier: Double?
        var reviewedAt: String?
    }

    struct Rates: Encodable {
        let input: Double, output: Double, cacheRead: Double, cacheWrite5m: Double, cacheWrite1h: Double
    }

    func answered() throws -> PriceRuleVector {
        let file = try CuratedPriceHistory.decode(try JSONEncoder().encode(list))
        let ledger = PriceLedger(records: file.records + file.catalog)
        var out = self
        out.requests = try requests.map { try $0.answered(by: ledger) }
        return out
    }
}

extension PriceRuleVector {

    /// Input at `input` dollars a million, the rest at Anthropic's usual ratios.
    private static func at(_ input: Double, read: Double? = nil) -> Rates {
        Rates(input: input, output: input * 5, cacheRead: read ?? input / 10, cacheWrite5m: input * 1.25, cacheWrite1h: input * 2)
    }

    private static func row(_ input: Double, read: Double? = nil, from: String = "2026-01-01", to: String? = nil,
                            _ change: (inout Row) -> Void = { _ in }) -> Row {
        var row = Row(effectiveFrom: from, effectiveTo: to, perMTok: at(input, read: read))
        change(&row)
        return row
    }

    private static func ask(_ when: String, _ model: String = "claude-x", prompt: Int64 = PriceVector.small,
                            speed: String? = nil, region: String? = nil) -> PriceVector {
        PriceVector(model: model, at: PriceVector.ms(try! CuratedPriceHistory.date(when)),
                    tokens: PriceVector.tokens(prompt: prompt), speed: speed, region: region)
    }

    private init(_ name: String, _ proves: String, curated: [Row] = [], catalog: [Row] = [], _ requests: [PriceVector]) {
        self.init(name: name, proves: proves,
                  list: List(asOf: "2026-06-01", records: curated,
                             catalog: Catalog(changedAt: "2026-06-01", checkedAt: "2026-12-01T06:00:00Z", records: catalog)),
                  requests: requests)
    }

    static let all: [PriceRuleVector] = when + whose + tiers + fast + places

    // MARK: When

    private static let when = [
        PriceRuleVector(
            "a-change", "a request is priced at the rate in effect when it was made, and the new rate holds from its first moment",
            curated: [row(2, to: "2026-03-01"), row(3, from: "2026-03-01")],
            [ask("2026-02-28T23:59:59Z"), ask("2026-03-01"), ask("2026-05-01")]),
        PriceRuleVector(
            "before-the-first-price", "use older than every record takes the first price there was",
            curated: [row(2, to: "2026-03-01"), row(3, from: "2026-03-01")], [ask("2025-06-01")]),
        PriceRuleVector(
            "a-gap", "use in a gap, or after the last record ended, takes the price that ended last",
            curated: [row(2, to: "2026-02-01"), row(3, from: "2026-03-01", to: "2026-04-01")],
            [ask("2026-02-15"), ask("2026-03-15"), ask("2026-05-01")]),
        PriceRuleVector(
            "overlap", "where two curated records overlap the later start wins",
            curated: [row(2), row(3, from: "2026-03-01", to: "2026-04-01")],
            [ask("2026-02-01"), ask("2026-03-15"), ask("2026-04-15")]),
    ]

    // MARK: Curated against the catalog

    private static let whose = [
        PriceRuleVector(
            "curated-first", "a curated record beats a catalog one the reviewer could see",
            curated: [row(2, read: 0.1)], catalog: [row(2, read: 0.2), row(9, from: "2026-05-01")].ended(at: "2026-05-01"),
            [ask("2026-02-01"), ask("2026-05-15"), ask("2026-07-01")]),
        PriceRuleVector(
            "news", "a catalog price that opened after the review beats a curated record still in effect, from its start",
            curated: [row(2)], catalog: [row(2), row(3, from: "2026-08-01")].ended(at: "2026-08-01"),
            [ask("2026-07-31T23:59:59Z"), ask("2026-08-01"), ask("2027-01-01")]),
        PriceRuleVector(
            "own-review", "a record's own review date counts, not the file's",
            curated: [row(2) { $0.reviewedAt = "2026-09-01" }], catalog: [row(3, from: "2026-08-01")], [ask("2026-10-01")]),
        PriceRuleVector(
            "news-about-fast-mode", "a catalog price that differs only in a multiplier is news too",
            curated: [row(2) { $0.fastMultiplier = 2 }], catalog: [row(2, from: "2026-08-01")],
            [ask("2026-07-01", speed: "fast"), ask("2026-08-01", speed: "fast"), ask("2026-08-01")]),
        PriceRuleVector(
            "a-correction", "a curated record with an end beats the catalog inside it: how a wrong catalog price is repaired",
            curated: [row(2), row(2, from: "2026-08-01", to: "2026-08-03") { $0.reviewedAt = "2026-08-03" }],
            catalog: [row(50, from: "2026-08-01", to: "2026-08-03"), row(2, from: "2026-08-03")],
            [ask("2026-08-02"), ask("2026-08-04")]),
        PriceRuleVector(
            "a-known-end", "a curated record with an end is not overruled by news, however late it was reviewed",
            curated: [row(2, to: "2026-12-01")], catalog: [row(3, from: "2026-08-01")],
            [ask("2026-10-01"), ask("2026-12-01")]),
        PriceRuleVector(
            "not-news", "a catalog record that only repeats the curated price is not news, even beside one that is",
            curated: [row(2)], catalog: [row(3, from: "2026-08-01"), row(2, from: "2026-09-01")], [ask("2026-10-01")]),
        PriceRuleVector(
            "catalog-alone", "a model only the catalog has is priced by it",
            catalog: [row(2, to: "2026-03-01"), row(3, from: "2026-03-01")], [ask("2026-02-01"), ask("2026-03-01")]),
    ]

    // MARK: Prompt size

    private static func above(_ size: Int64, _ input: Double, to: String? = nil, speed: String? = nil) -> Row {
        row(input, to: to) { $0.tierAbovePromptTokens = size; $0.speed = speed }
    }

    private static let tiers = [
        PriceRuleVector(
            "whole-request", "over the line every token takes the higher price, and cache reads alone can cross it",
            curated: [row(1), above(100_000, 5)],
            [ask("2026-02-01", prompt: 100_000), ask("2026-02-01", prompt: 100_100)]),
        PriceRuleVector(
            "two-lines", "the highest line crossed decides",
            curated: [row(1), above(100_000, 5), above(200_000, 10)],
            [ask("2026-02-01"), ask("2026-02-01", prompt: 200_000), ask("2026-02-01", prompt: 200_100)]),
        PriceRuleVector(
            "a-line-that-ended", "a higher price that is no longer in effect, or not yet, does not exist",
            curated: [row(1, from: "2025-12-01"), above(200_000, 2, to: "2026-03-01")],
            [ask("2025-12-15", prompt: 250_000), ask("2026-02-01", prompt: 250_000), ask("2026-03-01", prompt: 250_000)]),
    ]

    // MARK: Fast mode

    private static let fast = [
        PriceRuleVector(
            "fast-multiplier", "fast mode multiplies every kind of token, and the tier is chosen first",
            curated: [row(4) { $0.fastMultiplier = 2 }, above(100_000, 8).with { $0.fastMultiplier = 3 }],
            [ask("2026-02-01", speed: "fast"), ask("2026-02-01", speed: "Fast"), ask("2026-02-01", speed: "standard"),
             ask("2026-02-01", prompt: 150_000, speed: "fast")]),
        PriceRuleVector(
            "fast-unknown", "a fast request of a model with no fast price has no known cost, and is not priced as an ordinary one",
            curated: [row(4)], [ask("2026-02-01", speed: "fast"), ask("2026-02-01", speed: "turbo")]),
        PriceRuleVector(
            "fast-own-price", "a fast price of its own beats the multiplier while it is in effect, with tiers of its own",
            curated: [row(4) { $0.fastMultiplier = 2 },
                      row(9, to: "2026-04-01") { $0.speed = "fast" },
                      above(200_000, 20, to: "2026-03-01", speed: "fast")],
            [ask("2026-02-01", speed: "fast"), ask("2026-02-01", prompt: 250_000, speed: "fast"),
             ask("2026-03-15", prompt: 250_000, speed: "fast"), ask("2026-04-01", speed: "fast"), ask("2026-02-01")]),
    ]

    // MARK: Clouds and regions

    private static let places = [
        PriceRuleVector(
            "residency", "data kept in one region multiplies every kind of token, on top of fast mode and the tier",
            curated: [row(4) { $0.regionalMultiplier = 1.1; $0.fastMultiplier = 2 },
                      above(100_000, 8).with { $0.regionalMultiplier = 1.1 }],
            [ask("2026-02-01", region: "us"), ask("2026-02-01", region: "EU"), ask("2026-02-01", region: "global"),
             ask("2026-02-01", speed: "fast", region: "us"), ask("2026-02-01", prompt: 150_000, region: "us")]),
        PriceRuleVector(
            "residency-unknown", "a region nobody knows, or one with no premium, adds nothing",
            curated: [row(4) { $0.regionalMultiplier = 1.1 }, row(4) { $0.model = "claude-y" }],
            [ask("2026-02-01", region: "not_available"), ask("2026-02-01", region: "mars"), ask("2026-02-01", "claude-y", region: "us")]),
        PriceRuleVector(
            "residency-own-price", "a price listed for the region is used as it is, without the multiplier",
            curated: [row(4) { $0.regionalMultiplier = 1.1 }, row(7) { $0.region = "us"; $0.regionalMultiplier = 1.1 }],
            [ask("2026-02-01", region: "us"), ask("2026-02-01", region: "eu"), ask("2026-02-01")]),
        PriceRuleVector(
            "cloud-own-price", "a cloud's own price beats Anthropic's, and residency says nothing about a cloud",
            curated: [row(4) { $0.regionalMultiplier = 1.1 }],
            catalog: [row(5) { $0.provider = "bedrock"; $0.region = "us" }, row(6) { $0.provider = "vertex" }],
            [ask("2026-02-01", "us.anthropic.claude-x"), ask("2026-02-01", "claude-x@20260101"),
             ask("2026-02-01", "us.anthropic.claude-x", region: "eu")]),
        PriceRuleVector(
            "cloud-without-a-price", "a place the list does not have takes Anthropic's price, with the premium when it is a region",
            curated: [row(4) { $0.regionalMultiplier = 1.1 }],
            [ask("2026-02-01", "eu.anthropic.claude-x"), ask("2026-02-01", "global.anthropic.claude-x"),
             ask("2026-02-01", "azure_ai/claude-x")]),
        PriceRuleVector(
            "only-a-cloud-has-it", "a model only clouds list takes a global endpoint's price: Vertex, then Foundry, then Bedrock",
            catalog: [row(5) { $0.provider = "bedrock" }, row(6) { $0.provider = "foundry" },
                      row(7) { $0.provider = "vertex"; $0.regionalMultiplier = 1.2 },
                      row(5) { $0.model = "claude-y"; $0.provider = "bedrock" },
                      row(6) { $0.model = "claude-y"; $0.provider = "foundry" },
                      row(5) { $0.model = "claude-z"; $0.provider = "bedrock"; $0.region = "eu" }],
            [ask("2026-02-01"), ask("2026-02-01", region: "us"), ask("2026-02-01", "eu.anthropic.claude-x"),
             ask("2026-02-01", "claude-y"), ask("2026-02-01", "claude-z"), ask("2026-02-01", "eu.anthropic.claude-z")]),
        PriceRuleVector(
            "never-a-sibling", "a model with no price has none, however close its name is to one that has",
            curated: [row(2) { $0.model = "claude-sonnet-5" }],
            [ask("2026-02-01", "claude-sonnet-5"), ask("2026-02-01", "claude-sonnet-5-20260101"), ask("2026-02-01", "claude-sonnet-5-5"),
             ask("2026-02-01", "claude-sonnet-5-thinking"), ask("2026-02-01", "claude-sonnet"),
             ask("2026-02-01", "openrouter/anthropic/claude-sonnet-5"), ask("2026-02-01", "<synthetic>")]),
    ]
}

private extension PriceRuleVector.Row {
    func with(_ change: (inout Self) -> Void) -> Self {
        var row = self
        change(&row)
        return row
    }
}

private extension [PriceRuleVector.Row] {
    /// The first record closed where the next one opens, as the catalog job does.
    func ended(at date: String) -> Self {
        var rows = self
        rows[0].effectiveTo = date
        return rows
    }
}
