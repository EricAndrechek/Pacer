import Foundation
import PacerClient

/// What a project may cost, as the card of it is filled in.
public struct BudgetDraft: Equatable, Sendable {
    public var on: Bool
    /// Nil for no limit.
    public var dayUSD: Double?
    public var weekUSD: Double?

    public init(on: Bool = false, dayUSD: Double? = nil, weekUSD: Double? = nil) {
        self.on = on
        self.dayUSD = dayUSD
        self.weekUSD = weekUSD
    }

    public var hasLimit: Bool { dayUSD != nil || weekUSD != nil }

    public init(_ budget: Projects.Budget?) {
        self.init(on: budget?.on ?? false, dayUSD: budget?.dayUSD, weekUSD: budget?.weekUSD)
    }
}

/// The card's two fields as somebody typed them, beside its switch.
public struct BudgetForm: Equatable, Sendable {
    public enum Field: Hashable, Sendable { case day, week }

    public var on: Bool
    public var day: String
    public var week: String

    public init(on: Bool = false, day: String = "", week: String = "") {
        self.on = on
        self.day = day
        self.week = week
    }

    /// What is to be saved over `saved`, and which fields are no amount. Such a field keeps the
    /// limit that is there: what nobody can read must not take it away.
    public func draft(over saved: BudgetDraft, locale: Locale = .current) -> (draft: BudgetDraft, wrong: Set<Field>) {
        var draft = saved
        var wrong: Set<Field> = []
        draft.on = on
        do { draft.dayUSD = try DollarField.read(day, locale: locale) } catch { wrong.insert(.day) }
        do { draft.weekUSD = try DollarField.read(week, locale: locale) } catch { wrong.insert(.week) }
        return (draft, wrong)
    }
}

/// An amount of dollars in a text field, written as the person's region writes numbers.
public enum DollarField {
    public struct Unreadable: Error, Equatable {}

    /// In cents, as it is shown again. Nil where the field is empty.
    public static func read(_ text: String, locale: Locale = .current) throws -> Double? {
        // A region that puts a space between the thousands has one of several kinds of it.
        var typed = String(text.filter { !$0.isWhitespace })
        for sign in ["US$", "USD", "$"] {
            if typed.uppercased().hasPrefix(sign) { typed.removeFirst(sign.count) } else if typed.uppercased().hasSuffix(sign) { typed.removeLast(sign.count) } else { continue }
            break
        }
        guard !typed.isEmpty else {
            // The sign alone is no amount.
            guard text.allSatisfy(\.isWhitespace) else { throw Unreadable() }
            return nil
        }
        let decimal = locale.decimalSeparator ?? "."
        let halves = typed.components(separatedBy: decimal)
        guard halves.count <= 2, let whole = wholeNumber(halves[0], locale: locale),
              let cents = halves.count == 2 ? digits(halves[1]) : "", !(whole + cents).isEmpty,
              let amount = Double("\(whole.isEmpty ? "0" : whole).\(cents.isEmpty ? "0" : cents)")
        else { throw Unreadable() }
        let usd = (amount * 100).rounded() / 100
        // Nothing to spend at all is no limit that anybody can keep, and the engine takes none.
        guard usd > 0, usd < 1e12 else { throw Unreadable() }
        return usd
    }

    /// As it is typed, so without the thousands apart.
    public static func text(_ usd: Double?, locale: Locale = .current) -> String {
        usd.map { $0.formatted(.number.precision(.fractionLength(2)).grouping(.never).locale(locale)) } ?? ""
    }

    /// What a message gives as an example.
    public static func example(locale: Locale = .current) -> String { text(12.5, locale: locale) }

    /// With the thousands apart or not: 1234, 1,234, and 12,34,567 where that is usual. "1,50" is
    /// neither where a comma parts the thousands, and reading 150 there would be a guess.
    private static func wholeNumber(_ text: String, locale: Locale) -> String? {
        let apart = locale.groupingSeparator ?? ","
        // Both of them are typed for the Swiss one.
        let alike: Set<Character> = ["'", "’"]
        let isApart = { (letter: Character) in String(letter) == apart || alike.contains(letter) && alike.contains(apart.first ?? " ") }
        let groups = text.split(omittingEmptySubsequences: false, whereSeparator: isApart)
        guard groups.count > 1 else { return digits(text) }
        guard let first = groups.first, (1...3).contains(first.count), groups.last?.count == 3,
              groups.dropFirst().allSatisfy({ (2...3).contains($0.count) }) else { return nil }
        return digits(groups.joined())
    }

    /// In the digits of any script. Nil where something else is among them.
    private static func digits(_ text: String) -> String? {
        var plain = ""
        for letter in text {
            guard let digit = letter.wholeNumberValue, (0...9).contains(digit) else { return nil }
            plain += "\(digit)"
        }
        return plain
    }
}

public extension PacerClient {
    /// One without any limit is none, on or not.
    func setBudget(_ budget: BudgetDraft, of project: String) async throws {
        let name = SettingName.projectBudget(project)
        guard budget.hasLimit else {
            try await remove(name)
            return
        }
        try await change(name) {
            $0["on"] = .bool(budget.on)
            $0["day_usd"] = budget.dayUSD.map(JSON.number)
            $0["week_usd"] = budget.weekUSD.map(JSON.number)
        }
    }
}
