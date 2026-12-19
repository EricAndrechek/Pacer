import PacerCore
import PacerFeed
import SwiftUI

/// The Projects tab and its sheets as `LiveRenderMode` draws them, with what there is to open
/// looked up in the same answer as the tab's.
struct ProjectsRender: View {
    struct State {
        let name: String
        var width: CGFloat = 1200
        var scheme = ColorScheme.dark
        let view: ProjectsRender
    }

    private enum What { case tab(inCollection: Bool, search: String), editor, other(AnyView) }

    private let what: What
    @SwiftUI.State private var tab = Answer<ProjectsTab>()

    static var states: [State] {
        [
            State(name: "light", scheme: .light, view: .init(what: .tab(inCollection: false, search: ""))),
            State(name: "narrow", width: 720, view: .init(what: .tab(inCollection: false, search: ""))),
            State(name: "collection", view: .init(what: .tab(inCollection: true, search: ""))),
            State(name: "search", view: .init(what: .tab(inCollection: false, search: "no such project"))),
        ]
    }

    static var sheets: [State] {
        func both(_ name: String, _ width: CGFloat, _ what: What) -> [State] {
            [State(name: name, width: width, view: .init(what: what)),
             State(name: "\(name)-light", width: width, scheme: .light, view: .init(what: what))]
        }
        return both("aliases", 640, .other(AnyView(ProjectAliasManager())))
            + both("merge", 620, .other(AnyView(JoinProjectsSheet(request: .init(target: nil)).frame(height: 620))))
            + both("collections", 640, .other(AnyView(CollectionsManager())))
            + both("collection", CollectionEditor.size.width, .editor)
            + both("collection-new", CollectionEditor.size.width, .other(AnyView(CollectionsManager(startNew: true))))
    }

    var body: some View {
        let shown = tab.value
        // One that is made of others has the most to show.
        let collection = shown?.collections.first { !$0.parts.isEmpty } ?? shown?.collections.first
        Group {
            switch what {
            case .tab(let inCollection, let search):
                ProjectsView()
                    .onChange(of: collection?.id, initial: true) {
                        ProjectsPageState.shared.collectionFilter = inCollection ? collection?.id ?? "" : ""
                        ProjectsPageState.shared.searchText = search
                    }
            case .editor:
                if let collection {
                    CollectionsManager(editCollectionID: collection.id).background(Color(nsColor: .windowBackgroundColor))
                }
            case .other(let sheet):
                sheet.background(Color(nsColor: .windowBackgroundColor))
            }
        }
        .reads($tab, on: [], for: .init(account: nil, range: .ninetyDays)) { try await ProjectsTab($0, $1) }
    }
}

/// All of a project's detail, which scrolls in the app.
struct ProjectRender: View {
    @State private var tab = Answer<ProjectsTab>()

    var body: some View {
        VStack(spacing: 0) {
            if let first = tab.value?.rows.first {
                ProjectDetailView(id: first.id, name: first.label, range: .ninetyDays)
            }
        }
        .frame(height: 2100, alignment: .top)
        .background(Color(nsColor: .windowBackgroundColor))
        .reads($tab, on: [], for: .init(account: UsageScope.shared.accountId, range: .ninetyDays)) {
            try await ProjectsTab($0, $1)
        }
    }
}
