import Foundation
@testable import PacerFeed
import Testing

@Suite("A budget as somebody types it")
struct ProjectBudgetTests {
    private let us = Locale(identifier: "en_US"), german = Locale(identifier: "de_DE")

    private func read(_ text: String, _ locale: Locale) -> Double? { try? DollarField.read(text, locale: locale) }

    @Test func asTheRegionWritesIt() throws {
        for (text, locale, usd) in [
            ("50", us, 50), ("50.25", us, 50.25), (".5", us, 0.5), ("1,234.50", us, 1234.5), ("1234.5", us, 1234.5),
            ("$50", us, 50), ("50 $", us, 50), ("US$ 12.5", us, 12.5), ("12.5 usd", us, 12.5),
            ("50,25", german, 50.25), ("1.234,50 $", german, 1234.5), ("1.234", german, 1234),
            ("1 234,5", Locale(identifier: "fr_FR"), 1234.5), ("1'234.5", Locale(identifier: "de_CH"), 1234.5),
            ("1’234.5", Locale(identifier: "de_CH"), 1234.5), ("12,34,567", Locale(identifier: "en_IN"), 1_234_567),
        ] as [(String, Locale, Double)] {
            #expect(read(text, locale) == usd, "\(text) in \(locale.identifier)")
        }
        #expect(try DollarField.read("", locale: us) == nil)
        #expect(try DollarField.read("  ", locale: us) == nil)
    }

    @Test func whatIsNoAmount() {
        for (text, locale) in [
            ("12a", us), ("abc", us), ("$", us), (".", us), ("1.2.3", us), ("-5", us), ("0", us), ("0.001", us),
            // 1.50 as a German writes it, or 150 with a comma too many: nobody can tell.
            ("1,50", us), ("12.50", german), ("1e3", us), ("inf", us), ("nan", us), ("99999999999999", us), ("50 €", german),
        ] as [(String, Locale)] {
            #expect(throws: DollarField.Unreadable.self, "\(text) in \(locale.identifier)") {
                try DollarField.read(text, locale: locale)
            }
        }
    }

    @Test func whatIsShownIsReadAgain() throws {
        for id in ["en_US", "de_DE", "fr_FR", "de_CH", "ar_EG", "hi_IN"] {
            let locale = Locale(identifier: id)
            #expect(read(DollarField.text(1234.5, locale: locale), locale) == 1234.5, "\(id)")
        }
        #expect(DollarField.text(12.5, locale: us) == "12.50")
        #expect(DollarField.text(nil) == "")
    }

    /// It was taken away before: what nobody could read counted as no limit.
    @Test func aFieldThatIsNoAmountLeavesTheLimitThatIsThere() {
        let saved = BudgetDraft(on: true, dayUSD: 20, weekUSD: 100)
        let typed = BudgetForm(on: true, day: "20 dollars", week: "80").draft(over: saved, locale: us)
        #expect(typed.draft == BudgetDraft(on: true, dayUSD: 20, weekUSD: 80))
        #expect(typed.wrong == [.day])
        let empty = BudgetForm(on: true, day: "", week: "").draft(over: saved, locale: us)
        #expect(empty.draft == BudgetDraft(on: true) && empty.wrong.isEmpty)
    }
}
