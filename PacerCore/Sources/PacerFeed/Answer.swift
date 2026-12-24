import PacerClient
import PacerCore
import PacerUI
import SwiftUI

/// What a view holds of what it asked the daemon, filled by `.reads`.
public struct Answer<Value: Equatable & Sendable>: Sendable {
    /// The last answer. It stays while the next one is asked for, and when that one fails.
    public internal(set) var value: Value?
    /// `value` is to another question, as the account before, until the new answer is there.
    public internal(set) var isOfAnother = false
    /// Why there is nothing newer than `value`. Nil again with the next answer.
    public internal(set) var trouble: PacerClientError?

    /// Why nothing can be shown: there is no answer to what is asked now, and the daemon said why.
    /// Nil while one waits, and while the daemon is silent, which the window says for all of it.
    public var refusal: PacerClientError? {
        guard value == nil || isOfAnother, let trouble, !trouble.isSilence else { return nil }
        return trouble
    }

    /// What a page draws: the value, but not one to another question once the new one was refused.
    /// That would stay there as if it were the answer.
    public var shown: Value? { refusal == nil ? value : nil }

    public init() {}

    /// With a value already, as for a preview or a test.
    public init(_ value: Value) { self.value = value }
}

extension View {
    /// Asks the daemon, and again whenever an answer about `topics` can be another one:
    ///
    ///     @State private var today = Answer<Today>()
    ///
    ///     var body: some View {
    ///         TodayFigures(today.value)
    ///             .reads($today, on: [.usage], for: scope.accountId) { daemon, account in
    ///                 Today(try await daemon.snapshot(account: account))
    ///             }
    ///     }
    ///
    /// - `question` is all that the answer depends on, beside what the daemon knows. A change of
    ///   it asks at once. `read` gets it handed in, so that it need not capture anything.
    /// - `read` runs off the main thread. Let it return just what is drawn, worked out: an answer
    ///   equal to the one before redraws nothing.
    /// - The day is a part of every question, as no topic tells that one ended, and so are the
    ///   colors of the models, which are in the rows that are made here. A question about the last
    ///   minutes takes `PacerViewClock.minute.now` into it.
    /// - `least` is for what need not follow every change: while an agent works there is one each
    ///   second. It may change with what the view knows (`hasData ? 3600 : 5`): the new pace holds
    ///   from then on, after one question more.
    /// - `soon` are those of `topics` that do not wait for `least`: a page of past days asks every
    ///   half minute while agents work, and at once when somebody changed what it shows (a
    ///   collection, a name, two projects made one, which are all `settings`).
    /// - A view built again, as a page is when its tab comes back, draws the last answer this call
    ///   had to the same question at once, and then asks (`LastAnswers`).
    /// - `polling` is for what no topic tells of, as the tokens: it is asked again that often too,
    ///   for as long as the view is there, and not while nobody can see.
    ///
    /// AGENTS.md, "How a view gets its numbers", has a whole card.
    public func reads<Question: Equatable & Sendable, Value: Equatable & Sendable>(
        _ answer: Binding<Answer<Value>>, on topics: Set<Topic>, for question: Question,
        atMostEvery least: Duration = readsUsualPace, butSoonOn soon: Set<Topic> = [], polling: Duration? = nil,
        feed: CoreFeed = .shared,
        file: StaticString = #fileID, line: UInt = #line,
        _ read: @escaping @Sendable (PacerClient, Question) async throws -> Value
    ) -> some View {
        modifier(Reads(answer: answer, topics: topics, question: question, least: least, soon: soon,
                       polling: polling, feed: feed, place: .init(file: "\(file)", line: line), read: read))
    }
}

/// How often a `.reads` whose call names no pace asks again at most.
@usableFromInline let readsUsualPace: Duration = .seconds(1)

/// The last answer to each question, while the app runs.
///
/// A page that is built again (the Dashboard, each time its tab comes back, or when its window
/// opens) starts with empty `@State`. Without this its cards drew without numbers, and grew by up to
/// 160 points when the daemon answered a moment later, at every return (the log, 2026-12-22).
/// Pacer 0.9 kept its reads outside the views for the same reason.
///
/// An answer is kept under the place of its `.reads` call and the whole question, the day and the
/// colors in it, so two cards that ask alike never draw each other's. It is what a card draws, so
/// small, and only the newest `most` are kept.
@MainActor
final class LastAnswers {
    static let shared = LastAnswers()

    /// A `.reads` call in the code.
    struct Place: Equatable {
        let file: String
        let line: UInt
    }

    private struct Entry {
        let place: Place
        let question: Any
        let value: Any
    }

    private var entries: [Entry] = []
    let most: Int

    init(most: Int = 64) { self.most = most }

    func value<Question: Equatable, Value>(at place: Place, for question: Question) -> Value? {
        entries.first { $0.place == place && ($0.question as? Question) == question }?.value as? Value
    }

    func keep<Question: Equatable, Value>(_ value: Value, at place: Place, for question: Question) {
        entries.removeAll { $0.place == place && ($0.question as? Question) == question }
        entries.insert(Entry(place: place, question: question, value: value), at: 0)
        if entries.count > most { entries.removeLast(entries.count - most) }
    }
}

/// How often each `.reads` call was handed an answer that was another one, which is when its view
/// is drawn again. For measuring (`make render-live HOLD=…` prints the most frequent); nothing in
/// the app goes by it.
@MainActor
public final class ReadsDrawn {
    public static let shared = ReadsDrawn()

    private var counts: [String: Int] = [:]

    func count(_ place: LastAnswers.Place) {
        // The file's name is enough to find it by.
        counts["\(place.file.split(separator: "/").last ?? ""):\(place.line)", default: 0] += 1
    }

    /// By the place of the call, as "PaceChartCard.swift:66", the most frequent first, and all are forgotten.
    public func take() -> [(place: String, times: Int)] {
        defer { counts = [:] }
        return counts.map { (place: $0.key, times: $0.value) }.sorted { ($1.times, $0.place) < ($0.times, $1.place) }
    }
}

private struct Reads<Question: Equatable & Sendable, Value: Equatable & Sendable>: ViewModifier {
    @Binding var answer: Answer<Value>
    let topics: Set<Topic>
    let question: Question
    let least: Duration
    let soon: Set<Topic>
    let polling: Duration?
    let feed: CoreFeed
    let place: LastAnswers.Place
    let read: @Sendable (PacerClient, Question) async throws -> Value

    /// What `answer` was last asked for.
    @State private var asked: Question?

    private struct Key: Equatable {
        let question: Question
        let topics: Set<Topic>
        let day: String
        let colors: UInt64
    }

    /// What the task that asks is for. A change of either begins it again, with one question.
    private struct Paced: Equatable {
        let key: Key
        let least: Duration
    }

    func body(content: Content) -> some View {
        let key = Key(question: question, topics: topics, day: PacerToday.shared.key,
                      colors: PacerModelPaletteSignal.shared.generation)
        content
        // Before the first frame (`onAppear` is done by then), so that a card built again is never
        // drawn empty first. `.task` would be too late for that.
        .onAppear {
            if answer.value == nil, let last: Value = LastAnswers.shared.value(at: place, for: key) {
                answer.value = last
            }
        }
        // The pace is a part of what the task is for, and not of what the answer is to: a call
        // that names another one (the welcome banner once there is data, the menu as it closes)
        // went on asking at the pace it began with.
        .task(id: Paced(key: key, least: least)) {
            if let last: Value = LastAnswers.shared.value(at: place, for: key) {
                // This very question was answered before, here or in a view before this one.
                if answer.value != last { answer.value = last }
                if answer.isOfAnother { answer.isOfAnother = false }
            } else if answer.value != nil, asked != question {
                answer.isOfAnother = true
            }
            // Why the question before had none is nothing about this one. A silent daemon is.
            if asked != question, answer.trouble?.isSilence == false { answer.trouble = nil }
            asked = question
            let reading = Reading(
                feed: feed, topics: topics, question: question, read: read, pace: .init(least: least),
                soon: soon, polling: polling)
            await reading.run { result in
                switch result {
                case .success(let value):
                    if answer.value != value {
                        answer.value = value
                        ReadsDrawn.shared.count(place)
                    }
                    LastAnswers.shared.keep(value, at: place, for: key)
                    if answer.isOfAnother { answer.isOfAnother = false }
                    if answer.trouble != nil { answer.trouble = nil }
                case .failure(let trouble):
                    if answer.trouble != trouble { answer.trouble = trouble }
                }
            }
        }
    }
}

/// One question, asked as often as its answer can change, until the task is cancelled.
///
/// Not a `.task(id:)` on a revision: the next change would cancel it, and while an agent works
/// there is one every second, so that a question which takes longer would never be answered.
struct Reading<Question: Sendable, Value: Sendable> {
    let feed: CoreFeed
    let topics: Set<Topic>
    let question: Question
    let read: @Sendable (PacerClient, Question) async throws -> Value
    var pace = Pace()
    /// Those of `topics` whose change is asked for as soon as any call's would be, whatever
    /// `pace.least` is: what somebody did in the app, which is to be there at once.
    var soon: Set<Topic> = []
    /// Also asked again this often, for what `/v1/changes` does not tell of. Nil: on its topics only.
    var polling: Duration?

    /// How long a question waits before it is asked again.
    struct Pace: Sendable {
        var least: Duration = readsUsualPace
        var most: Duration = .seconds(30)
        var afterTrouble: Duration = .seconds(5)
        /// What `least` is where a call names none, and so for a topic that is not to wait.
        var usual: Duration = readsUsualPace

        /// So that one question keeps the daemon busy for a tenth of the time, and no more: one
        /// over a whole history takes seconds.
        func after(_ took: Duration) -> Duration { max(min(took * 9, most), least) }

        /// The same for a change that is not to wait for `least`.
        func soonAfter(_ took: Duration) -> Duration { min(max(min(took * 9, most), usual), after(took)) }
    }

    @MainActor
    func run(_ tell: (Result<Value, PacerClientError>) -> Void) async {
        let (wakes, wake) = AsyncStream.makeStream(of: Void.self, bufferingPolicy: .bufferingNewest(1))
        feed.tell(wake, of: topics)
        // Hears of the same changes as `wakes`, which has them when the wait ends.
        let hurry = Hurry()
        let hurries = soon.isEmpty ? nil : Task { @MainActor [feed, soon] in
            // Its first is at once, and no change.
            var isFirst = true
            for await _ in feed.changes(of: soon) {
                if !isFirst { hurry.now() }
                isFirst = false
            }
        }
        defer { hurries?.cancel() }
        // Ends with the reading, so with the view: nothing is polled for a card that is gone. A
        // tick while an answer is on its way, or while nobody can see, is one more ask after it.
        let ticking = polling.map { every in
            Task {
                while !Task.isCancelled {
                    try? await Task.sleep(for: every)
                    wake.yield()
                }
            }
        }
        defer { ticking?.cancel() }
        for await _ in wakes {
            // What came before this question is in its answer.
            hurry.forget()
            let began = ContinuousClock.now
            let result = await ask()
            // Cancelled: the question is another one by now, or the view is gone.
            guard !Task.isCancelled else { return }
            tell(result)
            if case .failure(let trouble) = result, trouble.canPass {
                Task { [pace] in
                    try? await Task.sleep(for: pace.afterTrouble)
                    wake.yield()
                }
            }
            let took = ContinuousClock.now - began
            await hurry.wait(pace.after(took), orWhenHurried: pace.soonAfter(took))
            await feed.untilSeen()
        }
    }

    private func ask() async -> Result<Value, PacerClientError> {
        // Detached, so that working out what is drawn is off the main thread too.
        let asking = RenderReadiness.task("reading") { [read, question, client = feed.client] in
            do {
                return Result<Value, PacerClientError>.success(try await read(client, question))
            } catch {
                return .failure(error as? PacerClientError ?? .unreadable)
            }
        }
        return await withTaskCancellationHandler { await asking.value } onCancel: { asking.cancel() }
    }
}

/// The wait between two questions of a `Reading`, which a change that is not to wait cuts short.
@MainActor
private final class Hurry {
    private var hurried = false
    private var sleeping: Task<Void, Never>?

    /// A change that is not to wait came.
    func now() {
        hurried = true
        sleeping?.cancel()
    }

    func forget() { hurried = false }

    /// Returns after `whole`, or `short` after it began once `now()` was called since the last
    /// `forget()`, before or while this waits. At once when the task is cancelled.
    func wait(_ whole: Duration, orWhenHurried short: Duration) async {
        let began = ContinuousClock.now
        if !hurried {
            // Its own task, so that `now()` can end it and nothing else of the caller's.
            let sleep = Task { _ = try? await Task.sleep(for: whole) }
            sleeping = sleep
            await withTaskCancellationHandler { await sleep.value } onCancel: { sleep.cancel() }
            sleeping = nil
            guard hurried else { return }
        }
        try? await Task.sleep(until: began + min(short, whole), clock: .continuous)
    }
}

private extension PacerClientError {
    /// Whether the same question can have an answer a little later.
    var canPass: Bool {
        switch self {
        case .away, .noAnswer, .busy, .brokenOff, .unexpected: true
        case .refused, .unknownAccount, .notFound, .unreadable: false
        }
    }
}

extension PacerClientError {
    /// Nothing came back. Anything else is an answer, and why there is none to the question.
    public var isSilence: Bool {
        switch self {
        case .away, .noAnswer, .brokenOff: true
        case .busy, .refused, .unknownAccount, .notFound, .unreadable, .unexpected: false
        }
    }
}
