import Foundation

/// The five billable token categories Anthropic prices independently:
/// input, output, cache_read, and cache_creation split into 5m / 1h
/// ephemeral tiers.
public struct TokenBreakdown: Sendable, Equatable, Hashable {
    public var inputTokens: Int64
    public var outputTokens: Int64
    public var cacheReadTokens: Int64
    public var cacheCreation5mTokens: Int64
    public var cacheCreation1hTokens: Int64

    public init(
        inputTokens: Int64 = 0,
        outputTokens: Int64 = 0,
        cacheReadTokens: Int64 = 0,
        cacheCreation5mTokens: Int64 = 0,
        cacheCreation1hTokens: Int64 = 0
    ) {
        self.inputTokens = inputTokens
        self.outputTokens = outputTokens
        self.cacheReadTokens = cacheReadTokens
        self.cacheCreation5mTokens = cacheCreation5mTokens
        self.cacheCreation1hTokens = cacheCreation1hTokens
    }

    public static let zero = TokenBreakdown()

    /// Every token, all five categories. **This is what "tokens" means** on
    /// every surface that shows, ranks or charts a token count (#215), and
    /// what ccusage's `totalTokens` is.
    ///
    /// Three definitions used to coexist — input + output, input + output +
    /// cache reads, and this one — so the same project read differently on
    /// two screens, and Top Days ranked by input + output put months-old days
    /// first while cache reads and writes, ~98% of a real store's tokens and
    /// what drives cost, went uncounted.
    public var all: Int64 {
        inputTokens + outputTokens + cacheReadTokens + cacheWrite
    }

    /// Input + output: the tokens no cache served or stored. A surface that
    /// shows this labels it "uncached tokens", never just "tokens".
    public var uncached: Int64 {
        inputTokens + outputTokens
    }

    /// Both cache-write tiers.
    public var cacheWrite: Int64 {
        cacheCreation5mTokens + cacheCreation1hTokens
    }

    public static func + (a: TokenBreakdown, b: TokenBreakdown) -> TokenBreakdown {
        var sum = a
        sum.add(b)
        return sum
    }

    public static func += (a: inout TokenBreakdown, b: TokenBreakdown) { a.add(b) }

    public mutating func add(_ other: TokenBreakdown) {
        inputTokens += other.inputTokens
        outputTokens += other.outputTokens
        cacheReadTokens += other.cacheReadTokens
        cacheCreation5mTokens += other.cacheCreation5mTokens
        cacheCreation1hTokens += other.cacheCreation1hTokens
    }
}

/// A cost split by the category that produced it.
///
/// As the daemon's `cost` of a row (`core/docs/api.md`), whose parts add up to its `costUSD`.
public struct CostComponents: Sendable, Hashable, Codable {
    public var input: Double = 0
    public var output: Double = 0
    public var cacheRead: Double = 0
    public var cacheWrite5m: Double = 0
    public var cacheWrite1h: Double = 0

    public init(
        input: Double = 0, output: Double = 0, cacheRead: Double = 0,
        cacheWrite5m: Double = 0, cacheWrite1h: Double = 0
    ) {
        self.input = input
        self.output = output
        self.cacheRead = cacheRead
        self.cacheWrite5m = cacheWrite5m
        self.cacheWrite1h = cacheWrite1h
    }

    public static let zero = CostComponents()

    public var total: Double { input + output + cacheRead + cacheWrite5m + cacheWrite1h }

    public static func + (a: CostComponents, b: CostComponents) -> CostComponents {
        CostComponents(
            input: a.input + b.input, output: a.output + b.output,
            cacheRead: a.cacheRead + b.cacheRead,
            cacheWrite5m: a.cacheWrite5m + b.cacheWrite5m,
            cacheWrite1h: a.cacheWrite1h + b.cacheWrite1h)
    }

    public static func - (a: CostComponents, b: CostComponents) -> CostComponents {
        CostComponents(
            input: a.input - b.input, output: a.output - b.output,
            cacheRead: a.cacheRead - b.cacheRead,
            cacheWrite5m: a.cacheWrite5m - b.cacheWrite5m,
            cacheWrite1h: a.cacheWrite1h - b.cacheWrite1h)
    }

    public static func += (a: inout CostComponents, b: CostComponents) { a = a + b }
    public static func -= (a: inout CostComponents, b: CostComponents) { a = a - b }

}
