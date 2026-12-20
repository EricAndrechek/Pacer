import Foundation
import PacerClient
import PacerCore
import PacerUI

/// The detail of a session: all it ever used, or of that what one account paid.
public struct SessionUsed: Equatable, Sendable {
    public struct Question: Equatable, Sendable {
        /// Nil for all of them together.
        public var account: String?
        public var session: String

        public init(account: String?, session: String) {
            self.account = account
            self.session = session
        }
    }

    /// What a person called it.
    public var name: String?
    /// "Opus 4.8", the one it used most.
    public var model: String
    public var used: CostBreakdown
    /// What of it has no price yet (`PacerPricePending`).
    public var pricePendingModels: [String]
    public var firstAt: Date
    public var lastAt: Date
    /// The version of the agent that it ended with, and what that agent is called.
    public var client: String?
    public var agent: String
    /// The folder of its project on this computer, or where its repository comes from.
    public var place: String?

    /// Nil when there is no such session, or the account used nothing in it.
    public static func read(_ daemon: PacerClient, _ question: Question) async throws -> SessionUsed? {
        var only: [UsageQuestion.Part: [String]] = [.session: [question.session]]
        if let account = question.account { only[.account] = [account] }
        let usage = try await daemon.usage(UsageQuestion(by: [.session, .agent], only: only))
        guard let row = usage.rows.first(where: { $0.session == question.session }), let firstAt = row.firstAt, let lastAt = row.lastAt else { return nil }
        let session = usage.sessions?.first { $0.id == question.session }
        let project = usage.projects?.first { $0.id == session?.project }
        return SessionUsed(
            name: session?.name, model: pacerModelDisplayName(session?.model ?? Usage.unknown),
            used: row.breakdown, pricePendingModels: row.pendingModels, firstAt: firstAt, lastAt: lastAt,
            client: session?.client, agent: row.agent == "claude-code" ? "Claude Code" : row.agent ?? "Agent",
            place: project?.path ?? project?.repository)
    }
}
