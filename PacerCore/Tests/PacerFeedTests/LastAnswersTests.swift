import Testing
@testable import PacerFeed

/// What a card built again draws first: the last answer of its own `.reads` call to the same
/// question, and nothing that another call or another question had.
@MainActor
struct LastAnswersTests {
    private let today = LastAnswers.Place(file: "PacerApp/DashboardView.swift", line: 112)
    private let lastDays = LastAnswers.Place(file: "PacerApp/DashboardView.swift", line: 133)

    private struct Question: Equatable {
        var account: String?
        var day: String
    }

    @Test func aCardBuiltAgainFindsItsLastAnswer() {
        let kept = LastAnswers()
        kept.keep(12, at: today, for: Question(account: "acme", day: "2026-12-22"))
        let found: Int? = kept.value(at: today, for: Question(account: "acme", day: "2026-12-22"))
        #expect(found == 12)
    }

    @Test func anotherCallThatAsksAlikeFindsNothing() {
        let kept = LastAnswers()
        kept.keep(12, at: today, for: Question(account: "acme", day: "2026-12-22"))
        let found: Int? = kept.value(at: lastDays, for: Question(account: "acme", day: "2026-12-22"))
        #expect(found == nil)
    }

    @Test func anotherAccountOrDayFindsNothing() {
        let kept = LastAnswers()
        kept.keep(12, at: today, for: Question(account: "acme", day: "2026-12-22"))
        let ofGlobex: Int? = kept.value(at: today, for: Question(account: "globex", day: "2026-12-22"))
        let ofTomorrow: Int? = kept.value(at: today, for: Question(account: "acme", day: "2026-12-23"))
        let ofAll: Int? = kept.value(at: today, for: Question(account: nil, day: "2026-12-22"))
        #expect(ofGlobex == nil && ofTomorrow == nil && ofAll == nil)
    }

    @Test func aNewerAnswerTakesThePlaceOfTheOlder() {
        let kept = LastAnswers()
        let question = Question(account: "acme", day: "2026-12-22")
        kept.keep(12, at: today, for: question)
        kept.keep(14, at: today, for: question)
        let found: Int? = kept.value(at: today, for: question)
        #expect(found == 14)
    }

    @Test func aQuestionOfAnotherKindIsAnotherQuestion() {
        let kept = LastAnswers()
        kept.keep(12, at: today, for: "acme")
        let asked: Int? = kept.value(at: today, for: Question(account: "acme", day: "2026-12-22"))
        let ofAnotherValue: String? = kept.value(at: today, for: "acme")
        #expect(asked == nil && ofAnotherValue == nil)
    }

    @Test func onlyTheNewestAreKept() {
        let kept = LastAnswers(most: 3)
        for day in 1...5 { kept.keep(day, at: today, for: Question(account: nil, day: "2026-12-0\(day)")) }
        let oldest: Int? = kept.value(at: today, for: Question(account: nil, day: "2026-12-02"))
        let newest: Int? = kept.value(at: today, for: Question(account: nil, day: "2026-12-05"))
        let third: Int? = kept.value(at: today, for: Question(account: nil, day: "2026-12-03"))
        #expect(oldest == nil && newest == 5 && third == 3)
    }
}
