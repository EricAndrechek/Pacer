import PacerClient
import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// Where other programs can ask Pacer: an address of this Mac, off by default. The daemon answers
/// there, also while the app is closed.
///
/// Port, address and token are drafts until "Save & restart", so that a port that is half typed
/// moves nothing. The switch works at once.
struct PortCard: View {
    /// Goes up when something was changed here: what became of it is known a moment later.
    @State private var changes = 0
    @State private var read = Answer<PortSettings>()
    @State private var edits = SettingEdits.ofTheApp()
    /// Nil where nobody has typed anything.
    @State private var typed: PortDraft?
    @State private var token = ""
    @State private var tokenTrouble: String?

    private static let paths = ["/v1/snapshot", "/v1/accounts", "/v1/session", "/v1/limits/history", "/metrics", "/v1/changes"]

    var body: some View {
        let now = read.value
        let said = edits.value(.apiPort, said: now?.setting.value, revision: now?.setting.revision)
        let draft = typed ?? PortDraft(said)
        let isOn = PortDraft(said).isOn
        let isDirty = !draft.isLike(said) || !token.isEmpty
        let status = PortLine(now, isOn: isOn)
        PacerCard("Local API & metrics server", content: {
            VStack(alignment: .leading, spacing: 14) {
                Toggle("Enable local API & metrics server", isOn: Binding(get: { isOn }, set: { wanted in
                    edits.turn(.apiPort, wanted, from: said)
                    lookAgain()
                }))
                StatusLine(color: status.color, text: status.text, textColor: status.isTrouble ? .red : .secondary)

                Divider().opacity(0.4)

                LabeledControlRow(label: "Port") {
                    TextField("7223", text: Binding(get: { draft.port }, set: { edit(draft, \.port, $0) }))
                        .frame(width: 90)
                        .multilineTextAlignment(.trailing)
                        .onSubmit { save(draft, isOn: isOn) }
                }
                LabeledControlRow(label: "Bind address") {
                    TextField("127.0.0.1", text: Binding(get: { draft.address }, set: { edit(draft, \.address, $0) }))
                        .frame(width: 160)
                        .multilineTextAlignment(.trailing)
                        .onSubmit { save(draft, isOn: isOn) }
                }
                LabeledControlRow(label: "Token (optional)") {
                    HStack(spacing: 6) {
                        TextField(now?.hasToken == true ? "set" : "none", text: $token)
                            .font(.system(size: 11, design: .monospaced))
                            .frame(width: 200)
                        Button("Generate") { token = Self.randomToken() }
                            .pacerDenseControl()
                        if now?.hasToken == true {
                            Button("Remove") { setToken(nil) }
                                .pacerDenseControl()
                        }
                    }
                }

                if !draft.isHereAlone, now?.hasToken == false, token.isEmpty {
                    HStack(alignment: .top, spacing: 8) {
                        Image(systemName: "exclamationmark.triangle.fill")
                            .foregroundStyle(.yellow)
                        Text("This address is reachable from other devices and no token is set — anyone on your network could read your usage data. Set a token, or use 127.0.0.1.")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                TroubleLine(text: edits.trouble(of: "api.port") ?? tokenTrouble)

                HStack(spacing: 8) {
                    Spacer(minLength: 8)
                    if isDirty {
                        Text("Unsaved changes").font(.caption).foregroundStyle(.secondary)
                    }
                    Button("Save & restart") { save(draft, isOn: isOn) }
                        .pacerDenseControl()
                        .keyboardShortcut(.defaultAction)
                        .disabled(!isDirty || draft.number == nil)
                }

                if let at = now?.now?.at, isOn {
                    Divider().opacity(0.4)
                    VStack(alignment: .leading, spacing: 3) {
                        ForEach(Self.paths, id: \.self) { path in
                            // Verbatim: a localized `Text` would make a link of it.
                            Text(verbatim: at + path)
                                .font(.system(size: 11, design: .monospaced))
                                .foregroundStyle(.secondary)
                                .textSelection(.enabled)
                        }
                    }
                }
            }
        }, footer: {
            VStack(alignment: .leading, spacing: 4) {
                Text("Exposes the same data the dashboard shows over local HTTP, so third-party apps (Stream Deck, scripts) and observability scrapers can read it without parsing Claude's logs themselves. Off by default; bound to loopback unless you widen the address.")
                Text("`GET /v1/snapshot` full JSON · `GET /metrics` Prometheus (point Grafana Alloy here) · `GET /v1/changes` Server-Sent Events · `GET /healthz` liveness")
                    .padding(.top, 2)
                Text("`GET /v1/accounts` lists accounts. `/v1/usage/daily` and `/v1/usage/models` report every account unless you pass `?account=<id>`; the dashboard's scope switcher does not affect them.")
                Text("`GET /v1/limits/history?hours=24&bucket=15m` is every window's utilization over time, with a cycle index so a reset is never read as a slope.")
                Text(verbatim: "curl -s \(now?.now?.at ?? "http://127.0.0.1:\(draft.port)")/v1/snapshot\(now?.hasToken == true ? " -H 'Authorization: Bearer …'" : "")")
                    .font(.system(size: 11, design: .monospaced))
                    .foregroundStyle(.primary)
                    .textSelection(.enabled)
            }
        })
        .disabled(now == nil)
        .reads($read, on: [.settings], for: changes) { daemon, _ in try await PortSettings(daemon) }
    }

    private func edit(_ draft: PortDraft, _ field: WritableKeyPath<PortDraft, String>, _ text: String) {
        var draft = draft
        draft[keyPath: field] = text
        typed = draft
    }

    private func save(_ draft: PortDraft, isOn: Bool) {
        guard let value = draft.json(on: isOn) else { return }
        edits.set(.apiPort, to: value)
        typed = nil
        let wanted = token.trimmingCharacters(in: .whitespacesAndNewlines)
        if wanted.isEmpty { lookAgain() } else { setToken(wanted) }
    }

    private func setToken(_ wanted: String?) {
        tokenTrouble = nil
        Task {
            do {
                try await CoreFeed.shared.client.setAPIToken(wanted)
                token = ""
            } catch {
                tokenTrouble = (error as? PacerClientError)?.whyNotSaved ?? error.localizedDescription
            }
            lookAgain()
        }
    }

    private func lookAgain() {
        Task {
            try? await Task.sleep(for: .seconds(1))
            changes += 1
        }
    }

    private static func randomToken() -> String {
        let chars = Array("abcdefghijklmnopqrstuvwxyz0123456789")
        return String((0..<32).compactMap { _ in chars.randomElement() })
    }
}
