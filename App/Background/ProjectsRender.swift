import Foundation
import PacerClient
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
            State(name: "narrow", width: 720, view: .init(what: .tab(inCollection: false, search: ""))),
            State(name: "collection", view: .init(what: .tab(inCollection: true, search: ""))),
            State(name: "search", view: .init(what: .tab(inCollection: false, search: "no such project"))),
        ] + budgets
    }

    /// With an amount that is none, and an amount as it is.
    private static var budgets: [State] {
        let text = #"""
            {"id":"p","name":"storefront","budget":{"on":true,"dayUSD":60,"weekUSD":250,"usedTodayUSD":41.5,"usedInWeekUSD":263}}
            """#
        guard let project = try? JSONDecoder().decode(Projects.Project.self, from: Data(text.utf8)) else { return [] }
        return [ColorScheme.dark, .light].map { scheme in
            State(name: scheme == .light ? "budget-light" : "budget", width: 720, scheme: scheme, view: .init(what: .other(AnyView(
                ProjectBudgetCard(project: project, typed: .init(on: true, day: "60 dollars", week: DollarField.text(250)))
                    .padding(20)))))
        }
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
