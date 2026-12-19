import PacerFeed
import SwiftUI

/// What is at a project's folder, beside its name in the Projects tab and in its detail. In orange
/// what somebody probably wants to spot: work outside of any repository, and a folder that is gone,
/// which often was renamed and can become part of the new one. Nothing where nobody looked yet.
struct ProjectStatusBadge: View {
    let place: ProjectPlace?

    var body: some View {
        switch place {
        case .git: pill(icon: "arrow.triangle.branch", text: "git", color: .secondary)
        case .noGit: pill(icon: "folder", text: "no git", color: .orange)
        case .missing: pill(icon: "folder.badge.questionmark", text: "missing", color: .orange)
        case nil: EmptyView()
        }
    }

    private func pill(icon: String, text: String, color: Color) -> some View {
        HStack(spacing: 3) {
            Image(systemName: icon)
                .font(.system(size: 9))
            Text(text)
                .font(.system(size: 10, weight: .medium))
        }
        .padding(.horizontal, 6)
        .padding(.vertical, 2)
        .foregroundStyle(color)
        .background(Capsule().fill(color.opacity(0.12)))
        .accessibilityLabel(Text(text))
    }
}
