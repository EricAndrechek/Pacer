import Foundation
import PacerClient
import PacerCore
import PacerUI

/// The detail of a day: what it cost and in which hours, and by model, by project and by session.
public struct DayUsed: Equatable, Sendable {
    public struct Question: Equatable, Sendable {
        /// Nil for all of them together.
        public var account: String?
        /// `2026-12-18`.
        public var day: String

        public init(account: String?, day: String) {
            self.account = account
            self.day = day
        }
    }

    public var summary: PacerSummaryModel
    public var models: [ModelUsageRow]
    public var projects: [PathUsageRow]
    /// With what each used on that day, and not before or after.
    public var sessions: [PacerSessionsTable.Row]

    public var isEmpty: Bool { models.isEmpty }

    public init(_ daemon: PacerClient, _ question: Question, now: Date = PacerClock.now) async throws {
        let ask = { @Sendable (grain: UsageQuestion.Grain, by: [UsageQuestion.Part]) in
            try await daemon.usage(UsageQuestion(
                from: .day(question.day), to: .day(question.day), grain: grain, by: by,
                only: question.account.map { [.account: [$0]] } ?? [:]))
        }
        async let hours = ask(.hour, [])
        async let byModel = ask(.all, [.model])
        async let byProject = ask(.all, [.project])
        async let bySession = ask(.all, [.session])
        models = try await byModel.modelRows
        projects = try await byProject.projectRows
        sessions = try await bySession.sessionRows
        summary = PacerSummaryModel.hours(try await hours.rows, stats: [
            PacerSummaryFact("sessions", sessions.count.formatted()),
            PacerSummaryFact("models", models.count.formatted()),
            PacerSummaryFact("projects", projects.count.formatted()),
        ], now: now)
    }
}
