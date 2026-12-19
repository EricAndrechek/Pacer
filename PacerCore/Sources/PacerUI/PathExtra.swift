/// What a project's or a folder's row has beside the standard columns: how many sessions ran in it.
public struct PacerPathExtra: PacerUsageExtra, Sendable, Equatable {
    /// The column's id.
    public static let sessions = "sessions"
    public let sessions: Int
    /// Where it is on this computer, to be shown in the Finder. A project can be without one here.
    public let folder: String?

    public init(sessions: Int, folder: String? = nil) {
        self.sessions = sessions
        self.folder = folder
    }

    public func sortKey(forColumn id: String) -> PacerUsageSortKey? {
        id == Self.sessions ? .number(Double(sessions)) : nil
    }
}
