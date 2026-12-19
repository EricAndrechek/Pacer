import PacerClient
import SwiftUI

/// Where a page or a detail will be, until the daemon has answered for the first time. That it
/// does not is said once for the whole window (`EngineLine`).
struct FirstAnswer: View {
    let trouble: PacerClientError?

    var body: some View {
        ProgressView()
            .controlSize(.small)
            .opacity(trouble == nil ? 1 : 0)
            .frame(maxWidth: .infinity, minHeight: 120)
    }
}
