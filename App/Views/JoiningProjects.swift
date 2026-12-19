import PacerClient
import PacerFeed
import SwiftUI

/// Asks before one project becomes part of another, does it, and says why where it cannot. For the
/// Projects tab and a project's detail, which both have a menu of the others.
extension View {
    func joinsProjects(_ pair: Binding<ProjectJoins.Pair?>, trouble: Binding<String?>) -> some View {
        modifier(JoinsProjects(pair: pair, trouble: trouble, shownPair: pair.wrappedValue,
                               shownTrouble: trouble.wrappedValue))
    }
}

private struct JoinsProjects: ViewModifier {
    @Binding var pair: ProjectJoins.Pair?
    @Binding var trouble: String?
    /// Both as the view with the state read them, which makes this run again with a change.
    let shownPair: ProjectJoins.Pair?
    let shownTrouble: String?

    func body(content: Content) -> some View {
        content
            .confirmationDialog(
                shownPair.map { "Merge \($0.project.name) into \($0.other.name)?" } ?? "",
                isPresented: Binding(get: { shownPair != nil }, set: { if !$0 { pair = nil } }),
                titleVisibility: .visible, presenting: shownPair
            ) { pair in
                Button("Merge") {
                    Task {
                        trouble = await CoreFeed.shared.client.trying {
                            try await $0.join(pair.project.id, to: pair.other.id)
                        }
                    }
                }
                Button("Cancel", role: .cancel) {}
            } message: { pair in
                Text("Everything \(pair.project.name) used will count for \(pair.other.name). You can undo it with Aliases… in the Projects tab.")
            }
            .alert(
                "Could not save",
                isPresented: Binding(get: { shownTrouble != nil }, set: { if !$0 { trouble = nil } })
            ) {
                Button("OK", role: .cancel) {}
            } message: {
                Text(shownTrouble ?? "")
            }
    }
}

extension PacerClient {
    /// Changes something that people set up. What went wrong, for them to read, or nil.
    func trying(_ change: @Sendable (PacerClient) async throws -> Void) async -> String? {
        do {
            try await change(self)
            return nil
        } catch {
            return ((error as? PacerClientError) ?? .unreadable).whyNotSaved
        }
    }
}
