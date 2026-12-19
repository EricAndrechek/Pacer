/// What a project's or a folder's row has beside the standard columns: how many sessions ran in it.
public struct PacerPathExtra: PacerUsageExtra, Sendable, Equatable {
    /// The column's id.
    public static let sessions = "sessions"
    public let sessions: Int
    /// The folder on this computer, for the row's menu, where the row does not have it otherwise.
    public let path: String?

    public init(sessions: Int, path: String? = nil) {
        self.sessions = sessions
        self.path = path
    }

    public func sortKey(forColumn id: String) -> PacerUsageSortKey? {
        id == Self.sessions ? .number(Double(sessions)) : nil
    }
}
