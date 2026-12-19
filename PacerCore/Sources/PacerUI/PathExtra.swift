/// What a project's or a folder's row has beside the standard columns: how many sessions ran in it.
public struct PacerPathExtra: PacerUsageExtra, Sendable, Equatable {
    /// The column's id.
    public static let sessions = "sessions"
    public let sessions: Int

    public init(sessions: Int) { self.sessions = sessions }

    public func sortKey(forColumn id: String) -> PacerUsageSortKey? {
        id == Self.sessions ? .number(Double(sessions)) : nil
    }
}
