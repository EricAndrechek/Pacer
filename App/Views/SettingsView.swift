import PacerCore
import PacerUI
import SwiftUI

/// Pacer's preferences, the fifth place in the sidebar (⌘5, ⌘, and the menu bar's menu): a column
/// of cards in sections, each with its own file in `App/Settings`. What decides a number or an
/// alert is a setting in the daemon; what is only this Mac's look is in the app's defaults.
struct SettingsView: View {
    /// Who keeps the engine running. Nil until `StartupCard` has asked.
    @State private var engine: BackgroundAgent.Status?

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 28) {
                SettingsSection("General") {
                    StartupCard(engine: $engine)
                    MenuBarCard()
                }
                SettingsSection("Notifications") { AlertCards() }
                SettingsSection("Accounts and sources") {
                    AccountsCard()
                    SourcesCard()
                    TokensCard()
                }
                SettingsSection("Data") {
                    ProjectAliasesPointerCard()
                    StorageCard()
                    DatabaseCard()
                    LogsCard()
                }
                SettingsSection("Integrations") {
                    PortCard()
                    ClaudeCodeCard(inBackground: engine.map { $0.registration == .on })
                    CommandLineCard()
                }
                SettingsSection("Privacy") { PrivacyCard() }
            }
            .padding(.horizontal, 24)
            .padding(.top, 18)
            .padding(.bottom, 28)
            // Cap inner width so wide windows don't stretch the cards across the entire detail
            // pane; left-aligned so the cards sit consistently flush with the sidebar.
            .frame(maxWidth: 760, alignment: .leading)
            .frame(maxWidth: .infinity, alignment: .topLeading)
        }
        .modifier(DismissFocusOnOutsideClick())
    }
}
