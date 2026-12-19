import SwiftUI

/// What the Projects tab looks for and through. History has the same collection, so that the two
/// always look through the same one. Until Pacer quits.
@MainActor @Observable
final class ProjectsPageState {
    static let shared = ProjectsPageState()

    var searchText = ""
    /// The id of a collection, or empty for all projects.
    var collectionFilter = ""
}
