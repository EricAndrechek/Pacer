import PacerClient
import PacerCore
import PacerFeed
import SwiftUI

/// Whose numbers the window shows: one account's, or everybody's. Nothing with one account.
struct AccountScopeControl: View {
    @State private var accounts = Answer<[ScopeChoice]>()

    var body: some View {
        // Read here, and not in the menu's closures, which are not this view's.
        let scope = UsageScope.shared
        let choices = accounts.value ?? []
        let chosen = scope.accountId
        Group {
            if choices.count > 1 {
                Menu {
                    Picker("Account", selection: Binding { chosen } set: { scope.select($0) }) {
                        Text("All accounts").tag(nil as String?)
                        ForEach(choices) { choice in
                            // Here one asks which account one is in, as it may have been switched
                            // by a program.
                            Text(choice.isSignedIn ? "\(choice.name)  ·  signed in" : choice.name)
                                .tag(choice.id as String?)
                        }
                    }
                    .pickerStyle(.inline)
                } label: {
                    Label(choices.first { $0.id == chosen }?.name ?? "All accounts", systemImage: "person.2")
                }
                .help("Which account the spend and token views show")
            } else {
                // Or there would be no view to ask for the accounts.
                Color.clear.frame(width: 0, height: 0)
            }
        }
        .reads($accounts, on: [.accounts], for: 0, atMostEvery: .seconds(60)) { daemon, _ in
            try await ScopeChoice.read(daemon)
        }
    }
}
