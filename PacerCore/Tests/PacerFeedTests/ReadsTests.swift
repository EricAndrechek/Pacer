import AppKit
import PacerClient
import PacerTestSandbox
import SwiftUI
import Synchronization
import Testing
@testable import PacerFeed

@Suite("How a view gets its numbers")
@MainActor
struct ReadsTests {

    @MainActor
    private final class Told {
        var answers: [Result<Int, PacerClientError>] = []
    }

    /// What was read, in the order it was asked for.
    private final class Reads: Sendable {
        private let count = Mutex(0)
        private let errors: [PacerClientError]
        private let takes: Duration
        private let isHeld: Mutex<Bool>

        /// `held`: no answer before `letGo`.
        init(takes: Duration = .zero, held: Bool = false, failingFirst errors: [PacerClientError] = []) {
            self.takes = takes
            self.errors = errors
            isHeld = Mutex(held)
        }

        func letGo() { isHeld.withLock { $0 = false } }

        var asked: Int { count.withLock { $0 } }

        func read() async throws -> Int {
            let number = count.withLock { $0 += 1; return $0 }
            if takes > .zero { try await Task.sleep(for: takes) }
            while isHeld.withLock({ $0 }) { try await Task.sleep(for: .milliseconds(5)) }
            if number <= errors.count { throw errors[number - 1] }
            return number
        }
    }

    private static let quick = { var pace = Reading<Int, Int>.Pace(); pace.least = .zero
        pace.most = .zero; pace.afterTrouble = .milliseconds(50); return pace }()

    private func reading(
        _ rig: Rig, _ reads: Reads, pace: Reading<Int, Int>.Pace = quick, on topics: Set<Topic> = [.usage],
        soon: Set<Topic> = []
    ) -> (Told, Task<Void, Never>) {
        let told = Told()
        let reading = Reading(feed: rig.feed, topics: topics, question: 0, read: { _, _ in try await reads.read() },
                              pace: pace, soon: soon)
        return (told, Task { await reading.run { told.answers.append($0) } })
    }

    /// For what no topic tells of, as the tokens: asked again that often, and never again once
    /// the view that reads it is gone.
    @Test func whatIsPolledIsAskedAgainWhileItIsShownOnly() async {
        let rig = Rig()
        await rig.start()
        let reads = Reads()
        let told = Told()
        let reading = Reading(feed: rig.feed, topics: [], question: 0, read: { _, _ in try await reads.read() },
                              pace: Self.quick, polling: .milliseconds(40))
        let task = Task { await reading.run { told.answers.append($0) } }
        #expect(await until { told.answers.count >= 4 })
        #expect(told.answers.prefix(4) == [.success(1), .success(2), .success(3), .success(4)])
        task.cancel()
        await task.value
        let asked = reads.asked
        await aMoment()
        #expect(reads.asked == asked)
    }

    @Test func itIsAskedAtOnceAndAgainForItsTopicsOnly() async {
        let rig = Rig()
        await rig.start()
        let reads = Reads()
        let (told, task) = reading(rig, reads)
        #expect(await until { told.answers == [.success(1)] })
        rig.changes.say("limits")
        await aMoment()
        #expect(reads.asked == 1)
        rig.changes.say("usage")
        #expect(await until { told.answers == [.success(1), .success(2)] })
        task.cancel()
        rig.feed.stop()
    }

    /// While an agent works something changes every second. A question that takes longer still
    /// gets its answer, and is asked once more for all that changed meanwhile.
    @Test func aSlowQuestionIsAnsweredThoughThingsGoOnChanging() async {
        let rig = Rig()
        await rig.start()
        let reads = Reads(held: true)
        let (told, task) = reading(rig, reads)
        #expect(await until { reads.asked == 1 })
        // Its first is at once.
        var limits = rig.feed.changes(of: [.limits]).makeAsyncIterator()
        await limits.next(isolation: #isolation)
        for _ in 0..<5 { rig.changes.say("usage") }
        // The last to come, so all of them are here before there is an answer.
        rig.changes.say("limits")
        await limits.next(isolation: #isolation)
        reads.letGo()
        #expect(await until { told.answers.count == 2 })
        await aMoment()
        #expect(reads.asked == 2)
        #expect(told.answers == [.success(1), .success(2)])
        task.cancel()
        rig.feed.stop()
    }

    @Test func troubleIsToldAndTheQuestionAskedAgain() async {
        let rig = Rig()
        await rig.start()
        let (told, task) = reading(rig, Reads(failingFirst: [.away, .busy]))
        #expect(await until { told.answers.count == 3 })
        #expect(told.answers == [.failure(.away), .failure(.busy), .success(3)])
        task.cancel()
        rig.feed.stop()
    }

    /// A question that the daemon refuses is refused the next time too.
    @Test func aRefusedQuestionIsNotAskedAgainForNothing() async {
        let rig = Rig()
        await rig.start()
        let reads = Reads(failingFirst: [.refused("no such account")])
        let (told, task) = reading(rig, reads)
        #expect(await until { told.answers.count == 1 })
        await aMoment()
        #expect(reads.asked == 1)
        rig.changes.say("usage")
        #expect(await until { told.answers.last == .success(2) })
        task.cancel()
        rig.feed.stop()
    }

    @Test func anAnswerNobodyWaitsForAnyMoreIsDropped() async {
        let rig = Rig()
        await rig.start()
        let reads = Reads(takes: .milliseconds(200))
        let (told, task) = reading(rig, reads)
        #expect(await until { reads.asked == 1 })
        task.cancel()
        await task.value
        #expect(told.answers.isEmpty)
        rig.feed.stop()
    }

    @Test func nothingIsAskedWhileNobodyCanSee() async {
        let rig = Rig()
        await rig.start()
        let reads = Reads()
        let (told, task) = reading(rig, reads)
        #expect(await until { told.answers.count == 1 })
        rig.sleep()
        rig.changes.say("usage")
        rig.changes.say("usage", "gaps")
        #expect(await until { rig.feed.pending == [.usage, .gaps] })
        await aMoment()
        #expect(reads.asked == 1)
        rig.wake()
        #expect(await until { told.answers == [.success(1), .success(2)] })
        task.cancel()
        rig.feed.stop()
    }

    /// One question keeps the daemon busy for a tenth of the time at most, and nobody waits
    /// longer than half a minute for what is new.
    @Test func aQuestionWaitsLongerTheLongerItTook() {
        let pace = Reading<Int, Int>.Pace()
        #expect(pace.after(.milliseconds(5)) == readsUsualPace)
        #expect(pace.after(.milliseconds(600)) == .milliseconds(5400))
        #expect(pace.after(.seconds(20)) == .seconds(30))
    }

    // MARK: - What is not to wait

    /// A page of past days that asks every half minute while agents work, and at once when
    /// somebody changed what it shows.
    private static let patient = { var pace = Reading<Int, Int>.Pace(); pace.least = .seconds(30)
        pace.usual = .milliseconds(20); return pace }()

    @Test func aChangeThatIsNotToWaitIsAskedForBeforeThePaceIsOver() async {
        let rig = Rig()
        await rig.start()
        let reads = Reads()
        let (told, task) = reading(rig, reads, pace: Self.patient, on: [.usage, .settings], soon: [.settings])
        #expect(await until { told.answers == [.success(1)] })
        // Usage waits for the half minute.
        rig.changes.say("usage")
        rig.changes.say("usage")
        await aMoment()
        #expect(reads.asked == 1)
        // A setting does not, and one question answers for both.
        rig.changes.say("settings")
        #expect(await until { told.answers == [.success(1), .success(2)] })
        // The pace holds again after it.
        rig.changes.say("usage")
        await aMoment()
        #expect(reads.asked == 2)
        rig.changes.say("settings", "projects", "accounts")
        #expect(await until { told.answers.count == 3 })
        task.cancel()
        rig.feed.stop()
    }

    /// It came while the question was with the daemon, whose answer may be from before it.
    @Test func oneThatCameWhileAskingIsAskedForRightAfter() async {
        let rig = Rig()
        await rig.start()
        let reads = Reads(held: true)
        let (told, task) = reading(rig, reads, pace: Self.patient, on: [.usage, .settings], soon: [.settings])
        #expect(await until { reads.asked == 1 })
        rig.changes.say("settings")
        await aMoment()
        reads.letGo()
        #expect(await until { told.answers == [.success(1), .success(2)] })
        task.cancel()
        rig.feed.stop()
    }

    /// Whatever is not to wait still leaves the daemon nine tenths of its time, and never waits
    /// longer than the pace does.
    @Test func whatIsNotToWaitWaitsAsLongAsAnyCallWould() {
        var pace = Reading<Int, Int>.Pace()
        pace.least = .seconds(30)
        #expect(pace.after(.milliseconds(5)) == .seconds(30))
        #expect(pace.soonAfter(.milliseconds(5)) == readsUsualPace)
        #expect(pace.soonAfter(.milliseconds(600)) == .milliseconds(5400))
        #expect(pace.soonAfter(.seconds(20)) == .seconds(30))
        pace.least = .milliseconds(200)
        #expect(pace.soonAfter(.milliseconds(5)) == .milliseconds(200))
    }

    /// A reading that is gone waits for nothing, and hears of nothing.
    @Test func aReadingThatEndsLeavesNoListenerBehind() async {
        let rig = Rig()
        await rig.start()
        let reads = Reads()
        let (told, task) = reading(rig, reads, pace: Self.patient, on: [.usage, .settings], soon: [.settings])
        #expect(await until { told.answers == [.success(1)] })
        task.cancel()
        await task.value
        rig.changes.say("settings")
        await aMoment()
        #expect(reads.asked == 1)
        rig.feed.stop()
    }

    // MARK: - On a screen

    /// What the card below was drawn with, newest last.
    @MainActor
    @Observable
    final class Stage {
        var account: String? = "acme"
        @ObservationIgnored var drawn: [Answer<String>] = []
        /// The card's `.reads` call, as if it were on this line: one for each test, as the last
        /// answers are kept for the whole process (`LastAnswers`). The same line is the same card.
        let line: UInt

        init(line: UInt) { self.line = line }
    }

    private struct Card: View {
        let stage: Stage
        let feed: CoreFeed
        @State private var name = Answer<String>()

        var body: some View {
            stage.drawn.append(name)
            return Text(name.value ?? "—")
                .reads($name, on: [.accounts], for: stage.account, feed: feed, line: stage.line) { daemon, account in
                    _ = try await daemon.about()
                    if account == "gone" { throw PacerClientError.unknownAccount }
                    return account ?? "all"
                }
        }
    }

    @Test func aCardIsDrawnWithItsAnswerAndWithTheNextQuestions() async {
        let rig = Rig()
        await rig.start()
        let stage = Stage(line: #line)
        let window = NSWindow(contentRect: NSRect(x: -60_000, y: -60_000, width: 200, height: 100),
                              styleMask: [.borderless], backing: .buffered, defer: true)
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: Card(stage: stage, feed: rig.feed))
        window.layoutIfNeeded()
        #expect(await until { stage.drawn.last?.value == "acme" })
        #expect(stage.drawn.first?.value == nil)

        // The same answer draws nothing.
        let passes = stage.drawn.count
        rig.changes.say("accounts")
        try? await Task.sleep(for: .seconds(2))
        #expect(stage.drawn.count == passes)

        // The answer before stays, marked, until the new one is there.
        stage.account = nil
        #expect(await until { stage.drawn.last?.value == "all" })
        #expect(stage.drawn.contains { $0.value == "acme" && $0.isOfAnother })
        #expect(stage.drawn.last?.isOfAnother == false)

        // Refused: the answer before is not shown as if it were this one's, and why is there. It
        // goes with the question.
        stage.account = "gone"
        #expect(await until { stage.drawn.last?.refusal == .unknownAccount })
        #expect(stage.drawn.last?.value == "all" && stage.drawn.last?.shown == nil)
        stage.account = nil
        #expect(await until { stage.drawn.last?.shown == "all" && stage.drawn.last?.isOfAnother == false })
        #expect(stage.drawn.last?.trouble == nil)

        // The daemon goes: what is there stays, with why there is nothing newer.
        rig.daemon.stop()
        rig.changes.hangUp()
        stage.account = "globex"
        #expect(await until { stage.drawn.last?.trouble == .away })
        #expect(stage.drawn.last?.value == "all")
        // The window says that one, and no page does.
        #expect(stage.drawn.last?.refusal == nil)
        window.contentView = nil
        rig.feed.stop()
    }
    /// A card built again, as the Dashboard's are each time its tab comes back, is drawn with its
    /// last answer before anything was asked, and so is never drawn empty first: six cards grew by
    /// up to 160 points at every return before (the log, 2026-12-22).
    @Test func aCardBuiltAgainHasItsLastAnswerBeforeItAsks() async {
        let rig = Rig()
        await rig.start()
        let first = Stage(line: #line)
        let window = NSWindow(contentRect: NSRect(x: -60_000, y: -60_000, width: 200, height: 100),
                              styleMask: [.borderless], backing: .buffered, defer: true)
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: Card(stage: first, feed: rig.feed))
        window.layoutIfNeeded()
        #expect(await until { first.drawn.last?.value == "acme" })

        // With no daemon to ask, what it draws can only be what was kept.
        window.contentView = nil
        rig.daemon.stop()
        rig.changes.hangUp()
        let again = Stage(line: first.line)
        window.contentView = NSHostingView(rootView: Card(stage: again, feed: rig.feed))
        window.layoutIfNeeded()
        #expect(again.drawn.last?.value == "acme")
        #expect(again.drawn.last?.isOfAnother == false)

        // Another card that asks alike has its own.
        let other = Stage(line: #line)
        window.contentView = NSHostingView(rootView: Card(stage: other, feed: rig.feed))
        window.layoutIfNeeded()
        #expect(other.drawn.last?.value == nil)
        window.contentView = nil
        rig.feed.stop()
    }

    /// A card that asks what something is about, and then about that: as the alerts in Settings
    /// ask which limits there are, and then the settings of those.
    private struct Chained: View {
        let stage: Stage
        let feed: CoreFeed
        @State private var about = Answer<String>()
        @State private var name = Answer<String?>()

        var body: some View {
            let shown = (name.value ?? nil) ?? "—"
            stage.drawn.append(Answer(shown))
            return Text(shown)
                .reads($name, on: [.settings], for: about.value, feed: feed, line: stage.line) { daemon, about in
                    guard let about else { return nil }
                    _ = try await daemon.about()
                    return "of " + about
                }
                .background {
                    Color.clear.reads($about, on: [.accounts], for: 0, feed: feed, line: stage.line + 1) { daemon, _ in
                        _ = try await daemon.about()
                        return "acme"
                    }
                }
        }
    }

    /// Built again, it knows its question only once the first of the two has its last answer
    /// back. That one is in its background, appears first and has it before this one looks for
    /// its own, so both are there in the first frame, with nothing asked.
    @Test func aCardThatAsksAboutAnotherAnswerIsBuiltAgainWithBoth() async {
        let rig = Rig()
        await rig.start()
        let first = Stage(line: #line)
        let window = NSWindow(contentRect: NSRect(x: -60_000, y: -60_000, width: 200, height: 100),
                              styleMask: [.borderless], backing: .buffered, defer: true)
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: Chained(stage: first, feed: rig.feed))
        window.layoutIfNeeded()
        #expect(await until { first.drawn.last?.value == "of acme" })

        // With no daemon to ask, what it draws can only be what was kept.
        window.contentView = nil
        rig.daemon.stop()
        rig.changes.hangUp()
        let again = Stage(line: first.line)
        window.contentView = NSHostingView(rootView: Chained(stage: again, feed: rig.feed))
        window.layoutIfNeeded()
        #expect(again.drawn.last?.value == "of acme")
        window.contentView = nil
        rig.feed.stop()
    }

    /// As the welcome banner asks: often until there is something, and then hardly ever.
    private struct Banner: View {
        let stage: Stage
        let feed: CoreFeed
        let reads: Reads
        @State private var number = Answer<Int>()

        var body: some View {
            let hasData = (number.value ?? 0) >= 2
            return Text("\(number.value ?? 0)")
                .reads($number, on: [.accounts], for: 0, atMostEvery: hasData ? .seconds(3600) : .milliseconds(20),
                       feed: feed, line: stage.line) { _, _ in try await reads.read() }
        }
    }

    /// The pace a call names can change with its own answer. The banner went on asking every 5 s
    /// for good, as the task that asks was begun again for another question only, and kept the
    /// pace it began with.
    @Test func aCallThatNamesAnotherPaceAsksAtThatOne() async {
        let rig = Rig()
        await rig.start()
        let reads = Reads()
        let host = NSHostingView(rootView: Banner(stage: Stage(line: #line), feed: rig.feed, reads: reads))
        host.layoutSubtreeIfNeeded()
        #expect(await until { reads.asked == 1 })
        try? await Task.sleep(for: .milliseconds(100))
        // The second answer is the one with data in it. The new pace begins with one question.
        rig.changes.say("accounts")
        #expect(await until { reads.asked == 3 })
        for _ in 0..<3 {
            rig.changes.say("accounts")
            try? await Task.sleep(for: .milliseconds(200))
        }
        // At the old pace each of the three was asked for. One more can be there: a test beside this
        // one that meets a new model changes the colors, which every question depends on.
        #expect(reads.asked < 3 + 3)
        withExtendedLifetime(host) {}
        rig.feed.stop()
    }

    /// As the menu's content is while the menu is closed: it has to be right, and of the right
    /// size, at the moment it opens.
    @Test func whatIsInNoWindowIsReadToo() async {
        let rig = Rig()
        await rig.start()
        let stage = Stage(line: #line)
        let host = NSHostingView(rootView: Card(stage: stage, feed: rig.feed))
        host.layoutSubtreeIfNeeded()
        #expect(await until { stage.drawn.last?.value == "acme" })
        stage.account = "globex"
        #expect(await until { stage.drawn.last?.value == "globex" })
        withExtendedLifetime(host) {}
        rig.feed.stop()
    }
}
