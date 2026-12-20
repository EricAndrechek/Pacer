import PacerClient
import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// Every account that was used here, with the name that its person gives it.
struct AccountsCard: View {
    @State private var read = Answer<AccountSettings>()
    @State private var edits = SettingEdits.ofTheApp()

    var body: some View {
        let accounts = read.value?.accounts
        PacerCard("Accounts", content: {
            VStack(alignment: .leading, spacing: 4) {
                ForEach(accounts ?? []) { account in
                    let named = edits.value(.accountName(account.id), in: read.value?.settings)?["name"]?.text
                    PacerAccountRow(
                        model: .init(
                            name: named ?? account.name, plan: account.plan, subtitle: account.detail,
                            fiveHourPercent: account.fiveHourPercent, sevenDayPercent: account.sevenDayPercent,
                            hasFiveHour: account.hasFiveHour, isActive: account.isSignedIn),
                        onRename: PacerRenameAction { name in
                            edits.set(.accountName(account.id), to: name.isEmpty ? nil : ["name": .text(name)])
                        }
                    ) {
                        if account.isSignedIn {
                            Text("Signed in").font(.system(size: 10, weight: .semibold)).foregroundStyle(.tint)
                        }
                    }
                }
                if accounts?.isEmpty == true {
                    Text("No account yet. One appears once Claude Code was used here.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                TroubleLine(text: edits.trouble(of: "account.name"))
            }
        }, footer: {
            Text("Double-click a name to change it. Pacer uses it everywhere, and changes nothing about the login.")
        })
        .reads($read, on: [.accounts, .limits, .settings], for: 0, atMostEvery: .seconds(2)) { daemon, _ in
            try await AccountSettings(daemon)
        }
    }
}
