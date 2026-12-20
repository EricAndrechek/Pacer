import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// At the top of the dashboard, while there is little below it yet (`Welcome`). There is no
/// "dismiss": it says how things are, and goes by itself.
///
/// A tinted banner rather than a full-fat card, so that it reads as ephemeral and does not compete
/// with the hero strip below.
struct WelcomeCard: View {
    @State private var heard = Answer<LastHeard>()

    var body: some View {
        let hasData = heard.value.map { $0.usedAt != nil || $0.readAt != nil }
        let welcome = Welcome(
            setup: SetupSession.shared.state, progress: MacSetup.intake.progress, hasData: hasData)
        VStack(spacing: 0) {
            if let welcome { WelcomeBanner(welcome: welcome).padding(.bottom, PacerDesign.sectionSpacing) }
        }
        .reads($heard, on: [.usage, .limits], for: 0, atMostEvery: .seconds(hasData == true ? 3600 : 5)) { daemon, _ in
            try await LastHeard(daemon, account: nil)
        }
    }
}

struct WelcomeBanner: View {
    let welcome: Welcome
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        HStack(alignment: .top, spacing: 16) {
            Image("PacerLogo")
                .resizable()
                .interpolation(.high)
                .frame(width: 40, height: 40)
            VStack(alignment: .leading, spacing: 6) {
                Text(welcome.title)
                    .font(.title3)
                    .fontWeight(.semibold)
                Text(.init(welcome.text))
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                if let progress = welcome.progress {
                    HistoryProgressLine(progress: progress).padding(.top, 4)
                }
                if welcome.offersSetup {
                    Button("Set Up Pacer…") { openWindow(id: SetupWindow.id) }.padding(.top, 4)
                }
            }
            Spacer(minLength: 0)
        }
        .padding(20)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(
            RoundedRectangle(cornerRadius: PacerDesign.cardCornerRadius, style: .continuous)
                .fill(Color.accentColor.opacity(0.06))
        )
        .overlay(
            RoundedRectangle(cornerRadius: PacerDesign.cardCornerRadius, style: .continuous)
                .stroke(Color.accentColor.opacity(0.18), lineWidth: 1)
        )
    }
}
