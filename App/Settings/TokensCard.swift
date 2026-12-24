import AppKit
import PacerClient
import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// Every token that the daemon asks Anthropic for limits with, under its account, with a field to
/// add one and a button to take one away: 0.9's Tokens card, on the engine's `/v1/tokens`. Below
/// them the two switches of where the daemon may read logins: Claude Code's item in the keychain,
/// and Claude Desktop's.
///
/// The tokens are asked for every five seconds while the card is there, as `/v1/changes` does not
/// tell of them; their accounts' names and the switches on the topics that do.
struct TokensCard: View {
    /// For a picture, where nothing is asked and nothing is sent.
    struct Sample {
        var said: TokenSettings
        var list: TokenList?
        var added: TokenDesk.Added?
    }

    var sample: Sample?

    /// Parsed once, here, and not at each draw.
    private static let pasteLine = EngineSentence("…then paste the result above. It must be a `user:profile` token: one from `claude setup-token` can't give readings. A token for a *different* account is kept too, and listed under it.")

    @State private var said = Answer<TokenSettings>()
    @State private var listed = Answer<TokenList>()
    @State private var edits = SettingEdits.ofTheApp()
    @State private var desk = TokenDesk(client: CoreFeed.shared.client)
    /// What is typed into the field. Emptied as it is sent, whatever comes of it.
    @State private var draft = ""
    @State private var highlighted: String?
    @FocusState private var isTyping: Bool

    var body: some View {
        let settings = sample?.said.settings ?? said.value?.settings
        let accounts = sample?.said.accounts ?? said.value?.accounts
        let list = sample.map(\.list) ?? listed.value
        let added = sample.map(\.added) ?? desk.added
        let limitsOn = edits.isOn(.onlineLimits, in: settings)
        PacerCard("Tokens", trailing: {
            if let list { countLine(list) }
        }, content: {
            VStack(alignment: .leading, spacing: 0) {
                if let list, accounts != nil {
                    if list.count == 0 {
                        Text("No tokens yet — sign into Claude Code, turn on Claude Desktop's logins below, or add one manually.")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(.vertical, 4)
                    } else {
                        TokenColumns()
                        // "expired", the ages and the next ask are judged against the clock, and
                        // the list changes only when a token is asked with.
                        PacerMinuteTimeline { now in
                            groups(list, now: now)
                        }
                    }
                    if !list.canAdd {
                        Group {
                            if limitsOn {
                                TroubleLine(text: "This Pacer's engine was built without the code that asks Anthropic, so no token is asked with or added.")
                            } else {
                                NeedsYouLine(text: "Limits are not asked for now, so no token is asked with or added. Turn on “Ask Anthropic for your limits” under Sources.")
                            }
                        }
                        .padding(.top, 8)
                    }
                } else if let refusal = listed.refusal ?? said.refusal, sample == nil {
                    TroubleLine(text: refusal.whyNoAnswer)
                        .padding(.vertical, 4)
                } else {
                    HStack(spacing: 6) {
                        ProgressView().pacerDenseControl()
                        Text("Loading tokens…")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.vertical, 4)
                }
                TroubleLine(sentence: desk.trouble).padding(.top, 4)
                addRow(added: added, list: list)
                Divider().opacity(0.4).padding(.vertical, 12)
                switches(settings, limitsOn: limitsOn)
            }
        }, footer: {
            VStack(alignment: .leading, spacing: 4) {
                Text("Pacer spreads usage polls across every token it can read for an account, so it refreshes more often without exceeding any single token's rate limit.")
                Text("Claude Code, claude-swap and (if turned on above) Claude Desktop are read automatically. Only *add* a token Pacer can't read here — e.g. from another Mac, where you'd run this in Terminal:")
                    .padding(.top, 2)
                CopyableCommand("security find-generic-password -s 'Claude Code-credentials' -w | jq -r .claudeAiOauth.accessToken")
                    .padding(.vertical, 6)
                Text(Self.pasteLine.styled)
                Text("Pacer keeps a copy of each in a keychain item of its own. It never renews one.")
                    .padding(.top, 2)
            }
        })
        .reads($said, on: [.accounts, .settings], for: 0, atMostEvery: .seconds(2)) { daemon, _ in
            try await TokenSettings(daemon)
        }
        .reads($listed, on: [], for: TokenList.Question(accounts: accounts ?? [], changes: desk.changes),
               polling: .seconds(5)) { daemon, question in
            try await TokenList(daemon, question)
        }
        .onChange(of: added) { _, now in
            guard case .kept(let fingerprint, _, _) = now else { return }
            highlight(fingerprint)
        }
        .onChange(of: listed.value) { _, now in
            if let now { desk.settled(by: now.fingerprints) }
        }
    }

    // MARK: - The list

    private func countLine(_ list: TokenList) -> some View {
        HStack(spacing: 6) {
            Circle()
                .fill(list.isAnswering ? Color.green : Color.secondary.opacity(0.6))
                .frame(width: 7, height: 7)
            Text("\(list.count) token\(list.count == 1 ? "" : "s")")
                .font(.caption)
                .foregroundStyle(.secondary)
                .lineLimit(1)
        }
    }

    @ViewBuilder
    private func groups(_ list: TokenList, now: Date) -> some View {
        ForEach(list.groups) { group in
            Text(group.title)
                .font(.system(size: 9, weight: .semibold))
                .tracking(0.5)
                .foregroundStyle(Color.accentColor.opacity(0.85))
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.top, 8)
                .padding(.bottom, 2)
            ForEach(group.rows) { row in
                Divider().opacity(0.35)
                TokenRow(row: row, now: now, isHighlighted: row.id == highlighted,
                         isRemoving: desk.removing.contains(row.id)) {
                    desk.remove(row.fingerprint)
                }
            }
        }
    }

    private func highlight(_ fingerprint: String) {
        highlighted = fingerprint
        Task { @MainActor in
            try? await Task.sleep(for: .seconds(2.5))
            if highlighted == fingerprint { highlighted = nil }
        }
    }

    // MARK: - Adding one

    private func addRow(added: TokenDesk.Added?, list: TokenList?) -> some View {
        // Not on whether this is a picture: that only keeps `add` from sending, and a picture of
        // limits that are off must look as it does for a person.
        let canAdd = list?.canAdd == true
        return VStack(alignment: .leading, spacing: 6) {
            Divider().opacity(0.35).padding(.top, 4)
            HStack(spacing: 8) {
                SecureField("Paste a token to add (e.g. from another Mac)", text: $draft)
                    .textFieldStyle(.roundedBorder)
                    .font(.system(size: 11, design: .monospaced))
                    .focused($isTyping)
                    .onSubmit(add)
                    // Not on the field's own emptying, which would take the answer away with it.
                    .onChange(of: draft) { _, typed in if !typed.isEmpty { desk.typed() } }
                    .disabled(!canAdd || added == .asking)
                    .opacity(canAdd ? 1 : 0.5)
                if added == .asking {
                    ProgressView().pacerDenseControl()
                } else {
                    Button("Add", action: add)
                        .pacerDenseControl()
                        .disabled(!canAdd || draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                        .opacity(canAdd ? 1 : 0.5)
                }
            }
            if let added { answer(added, list: list) }
        }
        .padding(.top, 8)
    }

    @ViewBuilder
    private func answer(_ added: TokenDesk.Added, list: TokenList?) -> some View {
        switch added {
        case .asking:
            Text("Asking Anthropic…")
                .font(.caption)
                .foregroundStyle(.secondary)
        // As 0.9 said it, which gave the readings too: the daemon's answer has none. One that the
        // daemon keeps at its next look is in the list within seconds, as one kept now is.
        case .kept(_, let account, _):
            AddedLine(icon: "checkmark.circle.fill", color: .green,
                      text: AttributedString((["Added"] + [list?.name(of: account)].compactMap { $0 }).joined(separator: " · ")))
        case .refused(let why):
            AddedLine(icon: "xmark.circle.fill", color: .red, text: why.styled)
        }
    }

    private func add() {
        guard sample == nil else { return }
        isTyping = false
        desk.add(from: &draft)
    }

    // MARK: - Where logins are read

    private func switches(_ settings: SaidSettings?, limitsOn: Bool) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            Toggle("Read Claude Code's login from the keychain", isOn: switched(.onlineKeychain, settings))
            // An engine that has no such setting (an older one) lists none: then there is nothing to turn.
            if settings == nil || settings?[.onlineDesktop] != nil {
                VStack(alignment: .leading, spacing: 3) {
                    Toggle("Read Claude Desktop's logins", isOn: switched(.onlineDesktop, settings))
                    Text("The keychain asks you each time Pacer reads Claude Desktop's key, so Pacer reads it only when Desktop has new logins and none it kept still works.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                        // Below the words of the switch, and not its box.
                        .padding(.leading, 20)
                }
            }
            TroubleLine(text: edits.trouble(of: "online.keychain", "online.desktop"))
        }
        .disabled(settings == nil || !limitsOn)
    }

    private func switched(_ name: SettingName, _ settings: SaidSettings?) -> Binding<Bool> {
        Binding(get: { edits.isOn(name, in: settings) }, set: { edits.turn(name, $0, in: settings) })
    }
}

/// So that a row's columns line up with the header's. SOURCE is flexible and the first to truncate
/// as the window narrows; the others are fixed and small, as in 0.9.
private enum TokenColumn {
    static let plan: CGFloat = 70
    static let status: CGFloat = 86
    static let expires: CGFloat = 58
    static let updated: CGFloat = 72
    static let trash: CGFloat = 24
    static let spacing: CGFloat = 12
}

private struct TokenColumns: View {
    var body: some View {
        HStack(spacing: TokenColumn.spacing) {
            Text("SOURCE").frame(maxWidth: .infinity, alignment: .leading)
            Text("PLAN").frame(width: TokenColumn.plan, alignment: .leading)
            Text("STATUS").frame(width: TokenColumn.status, alignment: .leading)
            Text("EXPIRES").frame(width: TokenColumn.expires, alignment: .leading)
            Text("UPDATED").frame(width: TokenColumn.updated, alignment: .leading)
                .help("When Pacer last fetched usage with this token")
            Color.clear.frame(width: TokenColumn.trash, height: 1)
        }
        .font(.system(size: 9, weight: .semibold))
        .tracking(0.5)
        .foregroundStyle(.tertiary)
        .padding(.bottom, 6)
    }
}

/// One token. Those that Pacer keeps and nobody else has carry a Remove button: Claude Code's and
/// claude-swap's own go when they have them no more.
private struct TokenRow: View {
    let row: TokenList.Row
    /// The clock that its ages and its status are judged against.
    let now: Date
    let isHighlighted: Bool
    let isRemoving: Bool
    let remove: () -> Void

    var body: some View {
        let status = row.status(at: now)
        HStack(spacing: TokenColumn.spacing) {
            HStack(spacing: 7) {
                Image(systemName: row.icon)
                    .font(.system(size: 12))
                    .foregroundStyle(.secondary)
                    .frame(width: 15)
                VStack(alignment: .leading, spacing: 1) {
                    Text(row.name)
                        .font(.system(size: 12, weight: .medium))
                        .lineLimit(1)
                    Text(row.detail)
                        .font(.system(size: 9))
                        .foregroundStyle(.tertiary)
                        .lineLimit(1)
                        .truncationMode(.tail)
                        .help("Token fingerprint \(row.fingerprint)")
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)

            Text(row.plan ?? "—")
                .font(.system(size: 11))
                .foregroundStyle(.secondary)
                .lineLimit(1)
                .truncationMode(.tail)
                .frame(width: TokenColumn.plan, alignment: .leading)

            Group {
                if status.tone == .notAsked {
                    // Plain, as the other columns: nothing is wrong, it is just not asked with.
                    Text(status.text)
                        .font(.system(size: 11))
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .padding(.horizontal, 6)
                        .padding(.vertical, 2)
                        .help(TokenList.Row.notAskedHelp)
                } else {
                    Text(status.text)
                        .font(.system(size: 10, weight: .medium))
                        .foregroundStyle(color(status.tone))
                        .lineLimit(1)
                        .padding(.horizontal, 6)
                        .padding(.vertical, 2)
                        .background(Capsule().fill(color(status.tone).opacity(0.14)))
                        .help(row.nextAsk(at: now))
                }
            }
            .frame(width: TokenColumn.status, alignment: .leading)

            Text(row.expires(at: now))
                .font(.system(size: 11))
                .foregroundStyle(.secondary)
                .lineLimit(1)
                .help(row.endsAt.map(pacerRelativeExact) ?? "")
                .frame(width: TokenColumn.expires, alignment: .leading)

            HStack(spacing: 3) {
                // Answered to claude-swap, which Pacer leaves it to: its own icon, as in the SOURCE column.
                if row.isUpdatedBySwitcher {
                    Image(systemName: "arrow.left.arrow.right").font(.system(size: 9))
                }
                Text(row.updated(at: now))
                    .lineLimit(1)
            }
            .font(.system(size: 11))
            .foregroundStyle(.secondary)
            .help(row.updatedAt.map { (row.isUpdatedBySwitcher ? "\(TokenList.Row.switcherName): " : "") + pacerRelativeExact($0) } ?? "")
            .frame(width: TokenColumn.updated, alignment: .leading)

            // Always the column's width, so that every row lines up with the header.
            Group {
                if row.isRemovable {
                    Button(action: remove) {
                        Image(systemName: "trash").font(.system(size: 11))
                    }
                    .buttonStyle(.borderless)
                    .foregroundStyle(.secondary)
                    .disabled(isRemoving)
                    .help("Remove Pacer's copy of this token")
                } else {
                    Color.clear.frame(width: 1, height: 1)
                }
            }
            .frame(width: TokenColumn.trash, alignment: .trailing)
        }
        .padding(.vertical, 7)
        .opacity(isRemoving ? 0.5 : 1)
        .background(
            // Out to the card's edges, around the icon, without moving what is in the row.
            RoundedRectangle(cornerRadius: 7, style: .continuous)
                .fill(isHighlighted ? Color.accentColor.opacity(0.16) : Color.clear)
                .padding(.horizontal, -10)
        )
        .animation(.easeInOut(duration: 0.25), value: isHighlighted)
    }

    private func color(_ tone: TokenList.Row.Tone) -> Color {
        switch tone {
        case .good: .green
        case .trouble: .red
        case .waiting: .orange
        case .quiet, .notAsked: .gray
        }
    }
}

/// What came of a token that was added, below the field.
private struct AddedLine: View {
    let icon: String
    let color: Color
    let text: AttributedString

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 5) {
            Image(systemName: icon).foregroundStyle(color).font(.system(size: 11))
            Text(text)
                .font(.caption)
                .foregroundStyle(color)
                .fixedSize(horizontal: false, vertical: true)
        }
    }
}

/// A command to run elsewhere, copied with a click.
private struct CopyableCommand: View {
    let command: String
    @State private var copied = false

    init(_ command: String) { self.command = command }

    var body: some View {
        Button(action: copy) {
            HStack(spacing: 14) {
                Image(systemName: "terminal")
                    .font(.system(size: 11))
                    .foregroundStyle(.secondary)
                Text(command)
                    .font(.system(size: 11, design: .monospaced))
                    .foregroundStyle(.primary)
                    .lineLimit(1)
                    // Drawn at its whole width, and cut off by the box.
                    .fixedSize(horizontal: true, vertical: false)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .clipped()
                    .mask(LinearGradient(
                        stops: [.init(color: .black, location: 0), .init(color: .black, location: 0.9),
                                .init(color: .clear, location: 1.0)],
                        startPoint: .leading, endPoint: .trailing))
                ZStack {
                    Image(systemName: "doc.on.doc").opacity(copied ? 0 : 1)
                    Image(systemName: "checkmark").foregroundStyle(.green).opacity(copied ? 1 : 0)
                }
                .font(.system(size: 12, weight: .medium))
                .foregroundStyle(.secondary)
                // Fixed, so that the one cannot move what is beside it when it becomes the other.
                .frame(width: 18, height: 16)
                .animation(.easeInOut(duration: 0.15), value: copied)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 10)
            .background(RoundedRectangle(cornerRadius: 6, style: .continuous).fill(Color.primary.opacity(0.06)))
            .overlay(RoundedRectangle(cornerRadius: 6, style: .continuous).stroke(Color.primary.opacity(0.08), lineWidth: 1))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .help("Copy")
    }

    private func copy() {
        pacerCopyToPasteboard(command)
        NSHapticFeedbackManager.defaultPerformer.perform(.generic, performanceTime: .now)
        copied = true
        Task { @MainActor in
            try? await Task.sleep(for: .seconds(1.6))
            copied = false
        }
    }
}
