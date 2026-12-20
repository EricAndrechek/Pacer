import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// For `make render-live PAGES=share`: the sheet of the first limit, and below it the picture of
/// each as it is sent, which is not drawn by the window but by `ChartImageRenderer`.
struct ShareRender: View {
    let pictures: [PaceSharePayload]
    @Environment(\.colorScheme) private var scheme

    @MainActor
    static func current() async -> ShareRender {
        let card = try? await PaceCard(CoreFeed.shared.client, scope: UsageScope.shared.accountId)
        let limits = card?.accounts.flatMap(\.limits) ?? []
        return ShareRender(pictures: limits.compactMap { PaceSharePayload($0, at: PacerClock.now) })
    }

    var body: some View {
        VStack(spacing: 24) {
            if let first = pictures.first {
                ChartShareSheet(fileName: first.fileName, chart: .other) { scheme in
                    AnyView(PaceShareCard(payload: first, scheme: scheme))
                }
                .background(Color(nsColor: .windowBackgroundColor), in: .rect(cornerRadius: 12))
            }
            ForEach(pictures.indices, id: \.self) { index in
                let card = PaceShareCard(payload: pictures[index], scheme: scheme)
                if let image = ChartImageRenderer.nsImage(for: card) {
                    Image(nsImage: image)
                }
                Text(pictures[index].fileName).font(.caption).foregroundStyle(.secondary)
            }
        }
    }
}
