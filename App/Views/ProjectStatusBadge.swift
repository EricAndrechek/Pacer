import SwiftUI
import PacerCore
import PacerUI

/// Small pill announcing a project's filesystem + git status.
/// Renders next to the project name in the Projects list and under
/// the project-detail subtitle. Three states cover what's actionable
/// for the user without adding visual noise:
///
/// - `.git` — directory exists on disk AND has a `.git` ancestor.
///   The default state for a healthy git-tracked project; rendered
///   subtle/secondary so it doesn't shout.
/// - `.noGit` — directory exists but no `.git` is reachable by
///   walking up. Slightly louder (orange-ish) because it's the
///   unusual case the user probably wants to spot — random folders
///   where Claude Code ran, not part of a real repo.
/// - `.missing` — directory no longer exists. Loud (orange) because
///   it usually means the folder was renamed/deleted and the user
///   may want to merge the historical samples into the current
///   path.
///
/// `.unknown` is shown when the probe hasn't run yet for a path
/// (first launch right after install, before the scan cycle wrote
/// a probe row). Renders as no badge at all — better than
/// surfacing a misleading state.
struct ProjectStatusBadge: View {
    enum State: Equatable {
        case git
        case noGit
        case missing
        case unknown
    }

    let state: State

    var body: some View {
        switch state {
        case .git:     pill(icon: "arrow.triangle.branch", text: "git", color: .secondary)
        case .noGit:   pill(icon: "folder", text: "no git", color: .orange)
        case .missing: pill(icon: "folder.badge.questionmark", text: "missing", color: .orange)
        case .unknown: EmptyView()
        }
    }

    @ViewBuilder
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
        .background(
            Capsule().fill(color.opacity(0.12))
        )
        .accessibilityLabel(Text(text))
    }
}

/// The badge state for a project path, from what its git probe found and
/// whether its folder is on disk. Both are read ahead of time (the probe by
/// the Projects tab's off-main read, the folder by its off-main existence
/// check), so this is a lookup, safe to run per row.
///
/// `hasGitRoot` is nil when the path has no probe row yet; otherwise whether
/// the probe found a `.git` ancestor. Two ways a path qualifies as "git":
/// it IS its own git root, or it was aliased to one and the list shows the
/// canonical path, whose probe records itself as the root. The paths the
/// Projects list shows are typically the first case: they ARE git roots
/// after auto-merge.
func projectStatusBadgeState(hasGitRoot: Bool?, existsOnDisk: Bool) -> ProjectStatusBadge.State {
    if !existsOnDisk { return .missing }
    guard let hasGitRoot else { return .unknown }
    return hasGitRoot ? .git : .noGit
}
