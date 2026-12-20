import PacerClient
import PacerCore
import SwiftUI

/// Where a page or a detail will be, until the daemon has answered for the first time, and why
/// there is nothing where it said so. That it says nothing at all is said once for the whole window
/// (`EngineLine`).
struct FirstAnswer: View {
    let trouble: PacerClientError?

    var body: some View {
        VStack(spacing: 10) {
            if let trouble {
                if !trouble.isSilence {
                    Text(trouble.whyNoAnswer)
                        .font(.callout)
                        .foregroundStyle(.secondary)
                        .multilineTextAlignment(.center)
                        .fixedSize(horizontal: false, vertical: true)
                }
                // The way out also where the toolbar has no other account to offer.
                if trouble == .unknownAccount {
                    Button("Show All Accounts") { UsageScope.shared.select(nil) }
                }
            } else {
                ProgressView().controlSize(.small)
            }
        }
        .frame(maxWidth: .infinity, minHeight: 120)
    }
}

/// Why parts of a page are not there, each reason once.
struct Refusals: PreferenceKey {
    static let defaultValue: [PacerClientError] = []

    static func reduce(value: inout [PacerClientError], nextValue: () -> [PacerClientError]) {
        value += nextValue().filter { !value.contains($0) }
    }
}

extension View {
    /// For a part of a page that asks on its own: where it was refused its numbers it is not drawn,
    /// and the page says why, once for all of its parts (`Refusals`). Before `.reads`, which
    /// goes on asking.
    func unlessRefused(_ why: PacerClientError?) -> some View {
        VStack(spacing: 0) {
            if why == nil { self } else { Color.clear.frame(height: 0) }
        }
        .preference(key: Refusals.self, value: why.map { [$0] } ?? [])
    }
}
