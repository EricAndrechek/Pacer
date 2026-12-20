import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// What of History and Models is only there after a click or under the pointer, for
/// `LiveRenderMode`.
enum HistoryRender {
    @MainActor
    static var states: [(name: String, view: AnyView)] {
        let today = PacerToday.shared.key
        return [
            ("collection", AnyView(Collection())),
            ("detail", AnyView(
                HistoryView().frame(height: 900).pacerModalNavigation(.day(today), root: .constant(.day(today))))),
            ("pointer", AnyView(Pointer(day: today))),
        ]
    }

    /// Through the first collection that there is.
    private struct Collection: View {
        var body: some View {
            HistoryView()
                .frame(height: 1650)
                .task {
                    let all = try? await CoreFeed.shared.client.collections().collections
                    ProjectsPageState.shared.collectionFilter = all?.first?.id ?? ""
                }
                .onDisappear { ProjectsPageState.shared.collectionFilter = "" }
        }
    }

    /// Over a day of the heatmap and over one of the models.
    private struct Pointer: View {
        let day: String
        @State private var history = Answer<History>()
        @State private var models = Answer<ModelsUsed>()

        var body: some View {
            VStack(spacing: PacerDesign.sectionSpacing) {
                if let year = history.value?.year { HeatmapCard(year: year, openDay: { _ in }, hovered: day) }
                if let trend = models.value?.byModel.trend {
                    ModelsTrendCard(trend: trend, openDay: { _ in }, hovered: day)
                }
            }
            .reads($history, on: [], for: .init(account: nil, range: .all)) { try await History($0, $1) }
            .reads($models, on: [], for: .init(account: nil, range: .ninetyDays)) { try await ModelsUsed($0, $1) }
        }
    }
}
