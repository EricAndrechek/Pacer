import Foundation

/// The project that a widget was set to.
public enum WidgetProjectChoice: Equatable, Sendable {
    case one(WidgetFile.Project)
    /// It was set by Pacer 0.9, and two are called that now.
    case several(name: String)
    /// Nobody worked on it for as long as the file goes back.
    case none(name: String?)

    /// Pacer 0.9 wrote down the project's folder. The file says nothing of folders, but a project
    /// is called after its own there, so such a widget goes on showing its project unless two
    /// have that name.
    public init(_ id: String, in file: WidgetFile?) {
        let projects = file?.projects ?? []
        let folder = id.contains("/") ? (id as NSString).lastPathComponent : nil
        let called = projects.filter { $0.name == folder }
        if let project = projects.first(where: { $0.id == id }) ?? (called.count == 1 ? called[0] : nil) {
            self = .one(project)
        } else if let folder, called.count > 1 {
            self = .several(name: folder)
        } else {
            self = .none(name: folder)
        }
    }

    public var name: String? {
        switch self {
        case .one(let project): project.name
        case .several(let name): name
        case .none(let name): name
        }
    }
}
