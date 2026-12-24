import PacerClient
import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// "Rate-limit pace": a column for each limit, with what was used, where an even pace would be by
/// now, when it starts anew and the line in between.
///
/// Nothing here knows a model or how many limits there are. One that the provider adds is one
/// column more.
struct PaceChartCard: View {
    /// Nil for all accounts, each with its own columns: two people's limits do not add up.
    let scope: String?
    @State private var card = Answer<PaceCard>()
    /// Nothing shows it: it is what `card` need not ask for again.
    @State private var lines = PaceLines()
    @State private var used = Answer<AccountsUsed>()
    @State private var past = Answer<PastCycles>()
    /// A click on a limit's forecast chip.
    var onForecast: ((PaceCard.Limit) -> Void)? = nil

    var body: some View {
        let shown = card.value
        let turns = used.value
        let cycles = past.value
        let isLoading = shown == nil && card.trouble == nil
        PacerCard("Rate-limit pace") {
            if let shown, shown.hasReading {
                PaceCardColumns(accounts: shown.accounts.map { (id: $0.id, columns: $0.limits) }) { id in
                    if let account = shown.accounts.first(where: { $0.id == id }) {
                        PaceAccountHeader(account: account, used: turns?.byId[id])
                    }
                } cell: { limit, arrangement in
                    PaceColumn(limit: limit, owner: Self.owner(of: limit, in: shown, arrangement),
                               past: cycles?.byLimit[limit.id], onForecast: onForecast)
                        .equatable()
                }
                .modifier(RememberedHeight(scope: shown.scope))
            } else if shown != nil {
                NoReadingYet()
            } else {
                // As high as the columns were the last time, so that they push nothing down.
                HStack(spacing: 10) {
                    if isLoading {
                        ProgressView().pacerDenseControl()
                        Text("Loading history…")
                            .font(.subheadline)
                            .foregroundStyle(.secondary)
                    }
                }
                .frame(maxWidth: .infinity, minHeight: RememberedHeight.last(scope: scope) ?? 110)
            }
        } footer: {
            if shown.map(\.hasScoped) ?? RememberedHeight.lastHadScoped(scope: scope) {
                Text("Per-model windows Anthropic reports for this account, shown the same way as the 5-hour and 7-day pace: used, an even pace by now, and how past cycles ended. A dot marks the window currently in effect.")
            }
        }
        .opacity(card.isOfAnother ? 0.5 : 1)
        .unlessRefused(card.refusal)
        .onChange(of: shown?.hasScoped) { _, hasScoped in
            if let hasScoped { RememberedHeight.storeHadScoped(hasScoped, scope: scope) }
        }
        // Where several programs ask, readings come every few seconds. No later than the title and
        // the menu bar shows them, or the card looks behind. Not on `usage`, which comes with each
        // request: which other programs use an account follows the next reading.
        .reads($card, on: [.limits, .accounts], for: scope, atMostEvery: .seconds(5)) {
            try await PaceCard($0, scope: $1, lines: lines)
        }
        .background {
            // It moves only when a window ends.
            Color.clear.reads($past, on: [.limits, .accounts], for: scope, atMostEvery: .seconds(300)) {
                try await PastCycles($0, account: $1)
            }
            // Only the headers of several accounts say it.
            if (shown?.accounts.count ?? 0) > 1 {
                Color.clear.reads($used, on: [.usage, .accounts], for: true, atMostEvery: .seconds(60)) { daemon, _ in
                    try await AccountsUsed(daemon)
                }
            }
        }
    }

    /// Whose the column is, where no header above it says so.
    private static func owner(
        of limit: PaceCard.Limit, in card: PaceCard, _ arrangement: PaceCardArrangement
    ) -> PaceCard.Account? {
        guard card.accounts.count > 1, arrangement != .grouped else { return nil }
        return card.accounts.first { $0.limits.contains { $0.id == limit.id } }
    }
}

/// Whose the columns under it are, once for all of them.
struct PaceAccountHeader: View {
    let account: PaceCard.Account
    /// "12,431 turns · 3 Jun – 9 Sep".
    let used: String?

    var body: some View {
        // A program counts for 30 minutes after it was used, also where nothing new is asked.
        let now = PacerViewClock.minute.now
        HStack(spacing: 8) {
            Text(account.name)
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(.secondary)
            if let plan = account.plan { Chip(text: plan, tint: .secondary, size: .compact) }
            if account.isSignedIn { SignedInChip() }
            PacerClientChips(account.clients.chips(at: now))
            if let used {
                Text(used)
                    .font(.system(size: 10))
                    .foregroundStyle(.secondary)
            }
            PacerMinuteTimeline { now in
                PacerLoginItem(account.login?.chip(at: now, within: AccountLogin.cardAhead))
                // Signed out, using it renews nothing.
                if account.isPaused(at: now), account.login?.isSignedOut != true {
                    Text("auth paused")
                        .font(.system(size: 10))
                        .foregroundStyle(.orange)
                        .help("Token expired while the account was idle. Readings resume when it is next used.")
                }
            }
            Spacer(minLength: 0)
        }
    }
}

struct SignedInChip: View {
    var body: some View {
        Chip(text: "signed in", tint: .green, size: .compact)
            .help("Claude Code is using this account right now — these are the numbers your terminal reports.")
    }
}

private struct NoReadingYet: View {
    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            Image(systemName: "antenna.radiowaves.left.and.right")
                .font(.title3)
                .foregroundStyle(.tint)
                .padding(.top, 2)
            VStack(alignment: .leading, spacing: 4) {
                Text("Waiting for the first rate-limit reading")
                    .font(.body.weight(.medium))
                Text("Your limits come from your Claude Code sessions, once “Show your limits” is on in Pacer's setup. They appear here with the next answer.")
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Spacer()
        }
        .frame(minHeight: 96, alignment: .topLeading)
    }
}

/// How high the columns were the last time, also before Pacer was started, so that the cards below
/// do not jump down by a few hundred points when the answer is there.
///
/// A picture run (`make render-live`) reads it and keeps nothing: it is the same app with the same
/// defaults, drawing at another width, often an invented history, and the next launch held the card
/// at the picture's height (1108 or 1899 points where the person's is 1660).
private struct RememberedHeight: ViewModifier {
    let scope: String?
    private static let key = "PaceChartCard.rememberedHeight"
    private static let scopedKey = "PaceChartCard.rememberedHadScoped"
    private static var defaults: UserDefaults { PacerPreferences.privateStore }

    static func last(scope: String?) -> CGFloat? {
        (defaults.dictionary(forKey: key)?[scope ?? "all"] as? Double).map { CGFloat($0) }
    }

    static func lastHadScoped(scope: String?) -> Bool {
        defaults.dictionary(forKey: scopedKey)?[scope ?? "all"] as? Bool ?? false
    }

    static func storeHadScoped(_ value: Bool, scope: String?) { store(value, as: scopedKey, scope: scope) }

    private static func store(_ value: Any, as key: String, scope: String?) {
        guard !LaunchMode.isDiagnosticRun else { return }
        var all = defaults.dictionary(forKey: key) ?? [:]
        all[scope ?? "all"] = value
        defaults.set(all, forKey: key)
    }

    func body(content: Content) -> some View {
        content.onGeometryChange(for: CGFloat.self) { $0.size.height.rounded() } action: { height in
            guard height > 0, Self.last(scope: scope) != height else { return }
            Self.store(Double(height), as: Self.key, scope: scope)
        }
    }
}
