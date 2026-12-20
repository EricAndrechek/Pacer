import Foundation

/// The project that a widget was set to.
public enum WidgetProjectChoice: Equatable, Sendable {
    case one(WidgetFile.Project)
    /// It was set by Pacer 0.9, and more than one is called that.
    case several(name: String)
    /// Nobody worked on it for as long as the file goes back.
    case gone

    /// Pacer 0.9 wrote down the project's folder. The file says nothing of folders, but a project
    /// is called after its own there, so such a widget goes on showing its project unless
    /// another has the same name.
    public init(_ id: String, in file: WidgetFile?) {
        let projects = file?.projects ?? []
        let folder = id.contains("/") ? (id as NSString).lastPathComponent : nil
        let called = projects.filter { $0.name == folder }
        if let project = projects.first(where: { $0.id == id }) ?? (called.count == 1 ? called[0] : nil) {
            self = .one(project)
        } else if let folder, called.count > 1 {
            self = .several(name: folder)
        } else {
            self = .gone
        }
    }

    /// What it is called where widgets are set up. Also one that the file does not have: macOS
    /// forgets for good what it gets no name for, and a file without it can have it in a moment, as
    /// after an update, when the daemon reads everything anew. Until then the widget shows all
    /// projects.
    public static func name(of id: String, in file: WidgetFile?) -> String {
        switch WidgetProjectChoice(id, in: file) {
        case .one(let project): project.name
        case .several(let name): name
        // Every id ends with the project's folder or its repository.
        case .gone: (id as NSString).lastPathComponent
        }
    }
}
