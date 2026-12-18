import Foundation
import Testing
@testable import PacerCore

/// One request and what it costs, with the field names of the core's record
/// format (`core/docs/record-format.md`).
struct PriceVector: Encodable {
    var model: String
    /// UTC milliseconds.
    var at: Int64
    var tokens = PriceVector.tokens(prompt: small)
    var speed: String?
    var region: String?
    /// Billionths of a dollar; null when the price is not known.
    var nanoUSD: Int64?

    private enum CodingKeys: String, CodingKey {
        case model, at, speed, region
        case input = "in", output = "out", cacheRead = "cache_read", cache5m = "cache_5m", cache1h = "cache_1h"
        case nanoUSD = "nano_usd"
    }

    func encode(to encoder: any Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(model, forKey: .model)
        try c.encode(at, forKey: .at)
        try c.encodeIfPresent(speed, forKey: .speed)
        try c.encodeIfPresent(region, forKey: .region)
        try c.encode(tokens.inputTokens, forKey: .input)
        try c.encode(tokens.outputTokens, forKey: .output)
        try c.encode(tokens.cacheReadTokens, forKey: .cacheRead)
        try c.encode(tokens.cacheCreation5mTokens, forKey: .cache5m)
        try c.encode(tokens.cacheCreation1hTokens, forKey: .cache1h)
        // Null says "not known" out loud; a missing field could be a forgotten one.
        try c.encode(nanoUSD, forKey: .nanoUSD)
    }

    static let small: Int64 = 29_200

    /// A request with some of every kind, all different, whose prompt is `prompt`.
    /// Hundreds, so that at every real rate the cost is a whole number of
    /// billionths and no rounding can hide a difference (`answered` checks it).
    static func tokens(prompt: Int64) -> TokenBreakdown {
        TokenBreakdown(inputTokens: 1_100, outputTokens: 2_300, cacheReadTokens: prompt - 8_500,
                       cacheCreation5mTokens: 3_100, cacheCreation1hTokens: 4_300)
    }

    func answered(by ledger: PriceLedger) throws -> PriceVector {
        let cost = ledger.cost(
            model: model, at: Date(timeIntervalSince1970: Double(at) / 1000),
            speed: PriceSpeed(usageSpeed: speed), geo: region.flatMap(CanonicalModelID.Region.init(usageGeo:)),
            breakdown: tokens)
        var out = self
        out.nanoUSD = nil
        if cost.flags.isDisjoint(with: [.unpriced, .unpricedPremium]) {
            let nanos = cost.total * 1e9
            try #require(abs(nanos - nanos.rounded()) < 1e-3, "\(model) costs a fraction of a billionth: \(nanos)")
            out.nanoUSD = Int64(nanos.rounded())
        }
        return out
    }
}

// MARK: - Every price in a list

extension PriceVector {

    /// For every model on every cloud and region: just before and at each change,
    /// and a month after the last one; in each, at and just over every prompt size
    /// that has a price of its own; fast where there is a fast price; and kept in
    /// the US or the EU where that can cost more. Then each model where the list
    /// does not have it.
    static func covering(_ ledger: PriceLedger) throws -> [PriceVector] {
        var out: [PriceVector] = []
        var latest: [String: Int64] = [:]
        let keys = ledger.keys.sorted { ($0.model, $0.provider, $0.region) < ($1.model, $1.provider, $1.region) }
        for key in keys {
            let model = try #require(spelled(key), "no name reaches \(key)")
            let records = ledger.records(for: key)
            let changes = Set(records.flatMap { [$0.effectiveFrom, $0.effectiveTo] }.compactMap(\.self).map(ms))
            let last = changes.max()! + 30 * 86_400_000
            latest[key.model] = max(latest[key.model] ?? 0, last)
            let sizes = [small] + Set(records.map(\.tierAbovePromptTokens)).subtracting([0]).sorted().flatMap { [$0, $0 + 100] }
            let hasFast = records.contains { $0.speed == .fast || $0.fastMultiplier != nil }

            func add(_ at: Int64, speed: String? = nil, region: String? = nil) {
                for size in sizes {
                    out.append(PriceVector(model: model, at: at, tokens: tokens(prompt: size), speed: speed, region: region))
                }
            }
            for at in changes.flatMap({ [$0 - 1, $0] }).sorted() + [last] {
                add(at)
                if hasFast || at == last { add(at, speed: "fast") }
            }
            if key.provider == .anthropic {
                for region in ["us", "eu", "not_available"] { add(last, region: region) }
                if hasFast { add(last, speed: "fast", region: "us") }
            }
        }
        for model in latest.keys.sorted() {
            for (provider, region) in everywhere {
                let key = CanonicalModelID(model: model, provider: provider, region: region)
                guard !keys.contains(key), let name = spelled(key) else { continue }
                out.append(PriceVector(model: name, at: latest[model]!))
            }
        }
        return out
    }

    private static let everywhere: [(CanonicalModelID.Provider, CanonicalModelID.Region)] =
        [(.anthropic, .global), (.vertex, .global), (.foundry, .global)] + CanonicalModelID.Region.allCases.map { (.bedrock, $0) }

    static func ms(_ date: Date) -> Int64 { Int64((date.timeIntervalSince1970 * 1000).rounded()) }

    /// A name that means `key`, as that cloud writes it.
    private static func spelled(_ key: CanonicalModelID) -> String? {
        let name: String
        switch (key.provider, key.region) {
        case (.anthropic, _): name = key.model
        case (.vertex, _): name = key.model + "@20260101"
        case (.foundry, _): name = "azure_ai/" + key.model
        case (.bedrock, let region): name = region.rawValue + ".anthropic." + key.model
        case (.other, _): name = key.model
        }
        return CanonicalModelID.parse(name) == key ? name : nil
    }
}

// MARK: - Names

/// A model's name as some source writes it, and what prices look up.
struct PriceNameVector: Encodable {
    let name: String
    let model: String
    let cloud: String
    let area: String

    init(_ name: String) {
        let id = CanonicalModelID.parse(name)
        self.name = name
        model = id.model
        cloud = id.provider.rawValue
        area = id.region.rawValue
    }

    static let all: [PriceNameVector] = [
        "claude-opus-5-5", "claude-opus-5-5[1m]", "Claude-Opus-5-5[1M]", "  claude-opus-5-5\n", "claude-opus-5-5[", "[1m]", "",
        "claude-haiku-4-5-20251001", "claude-haiku-4-5-20251001[1m]", "claude-3-5-sonnet-20241022", "claude-opus-4-5",
        "claude-opus-4-5-2025100", "claude-opus-4-5-202510011", "20251001", "-20251001",
        "claude-opus-4-7-thinking", "claude-opus-5-5-fast", "claude-sonnet-5-5-latest",
        "anthropic/claude-opus-5-5", "anthropic/claude-haiku-4-5-20251001",
        "us.anthropic.claude-sonnet-5", "us-gov.anthropic.claude-sonnet-4-5-20250929-v1:0",
        "us.anthropic.claude-sonnet-4-5-20250929-v1:0", "eu.anthropic.claude-opus-5", "apac.anthropic.claude-opus-5",
        "jp.anthropic.claude-opus-5", "au.anthropic.claude-opus-5", "global.anthropic.claude-sonnet-5",
        "ca.anthropic.claude-opus-5", "anthropic.claude-haiku-4-5-20251001-v1:0", "anthropic.claude-sonnet-5-v2",
        "anthropic.claude-sonnet-5-v1:0:200k", "claude-sonnet-5-v1", "claude-sonnet-5-v1:0", "claude-sonnet-5-v", "claude-v2:1",
        "us.claude-sonnet-5", "bedrock/anthropic.claude-sonnet-5", "bedrock/us.anthropic.claude-sonnet-5",
        "bedrock/us-gov-west-1/anthropic.claude-haiku-4-5-20251001-v1:0", "bedrock/us-east-1/anthropic.claude-opus-5",
        "bedrock/eu-central-1/anthropic.claude-opus-5", "bedrock/ap-northeast-1/anthropic.claude-opus-5",
        "bedrock/sa-east-1/anthropic.claude-opus-5", "bedrock/us-east-1/eu.anthropic.claude-opus-5",
        "bedrock/invoke/us-east-1/anthropic.claude-opus-5", "bedrock/claude-opus-5",
        "claude-sonnet-4-5@20250929", "claude-opus-4@default", "vertex_ai/claude-opus-5@default", "vertex_ai/claude-opus-5",
        "vertex_ai/claude-opus-5-v1:0", "anthropic.claude-opus-5@20260724", "azure_ai/claude-opus-5-5",
        "azure_ai/claude-opus-5-5@x", "openrouter/anthropic/claude-opus-5", "anthropic/claude/opus-5",
        "vertex_ai/publishers/claude-opus-5", "gpt-9", "gpt-9-mini-20260101", "gemini-3-pro", "o7", "<synthetic>",
    ].map(PriceNameVector.init)
}
