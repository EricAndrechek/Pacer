import PacerClient
import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// What Pacer opens with, the most urgent first: what happens now, how full the limits are, then
/// what today, this week, the last 30 days and this month were made of.
struct DashboardView: View {
    @State private var scope = UsageScope.shared
    @State private var modalRoot: PacerModalDestination?
    @State private var refusals: [PacerClientError] = []

    var body: some View {
        // Read here and not in the scaffold's content, which is drawn later (AGENTS.md).
        let account = scope.accountId
        let why = refusals
        PageScaffold(
            "Dashboard",
            subtitle: "Realtime view of your Claude Code usage.",
            // All at once: there are few cards, and one that is made as it comes into view makes
            // the scrolling stutter.
            lazy: false,
            trailing: { HeaderChips(account: account).layoutShiftProbe("header") }
        ) {
            ForEach(why, id: \.whyNoAnswer) { FirstAnswer(trouble: $0) }
            // One place for both, as there is mostly no banner and then no gap for it either.
            VStack(spacing: 0) {
                WelcomeCard().layoutShiftProbe("welcome")
                NowStrip(account: account, onToday: openToday) { modalRoot = .session(id: $0, project: $1) }
                    .layoutShiftProbe("now-strip")
            }
            // Its limits are asked for without a refusal, and it would go on waiting for a reading.
            if !why.contains(.unknownAccount) {
                PaceChartCard(scope: account) { modalRoot = .projection(account: $0.account, window: $0.window) }
                    .layoutShiftProbe("pace")
            }
            TodayCards(account: account, onToday: openToday)
            LastDaysCards(account: account) { modalRoot = .day($0) }
        }
        .onPreferenceChange(Refusals.self) { refusals = $0 }
        .pacerModalNavigation(modalRoot, root: $modalRoot)
    }

    private func openToday() { modalRoot = .day(DayKey.of(PacerClock.now)) }
}

/// What stands out about today, and where the limits are from, beside the title. With several the
/// chips go on in a second row, each whole.
private struct HeaderChips: View {
    let account: String?
    @State private var said = Answer<DashboardRemarks>()

    var body: some View {
        let remarks = said.isOfAnother ? [] : said.value?.remarks ?? []
        FlowLayout {
            ForEach(remarks) { RemarkChip(remark: $0) }
            LimitSourceChip(account: account)
        }
        .reads($said, on: [.usage], for: account, atMostEvery: .seconds(60)) {
            try await DashboardRemarks($0, account: $1)
        }
    }
}

/// "Acme · via oauth · 3m ago" beside the title, as it is about the whole page. Yellow when there
/// should be something newer.
private struct LimitSourceChip: View {
    let account: String?
    @State private var source = Answer<LimitSource?>()

    var body: some View {
        let shown = source.isOfAnother ? nil : source.value ?? nil
        HStack(spacing: 0) {
            if let shown {
                PacerMinuteTimeline { now in
                    let warning = shown.warning(at: now)
                    HStack(spacing: 4) {
                        if warning != nil {
                            Image(systemName: "exclamationmark.triangle.fill").font(.system(size: 10))
                        }
                        Text("\(shown.text) · \(PacerReadAge.text(shown.readAt, now: now))")
                            .font(.system(size: 11))
                    }
                    .foregroundStyle(warning == nil ? .secondary : Color.yellow)
                    .help(warning ?? pacerMinuteExact(shown.readAt))
                }
            }
        }
        // Who told and how many minutes ago, of a moment kept to the minute: every half minute
        // while readings keep coming. Whose the limits are is `accounts`, and there at once.
        .reads($source, on: [.limits, .accounts], for: account, atMostEvery: .seconds(30), butSoonOn: [.accounts]) {
            try await LimitSource.read($0, account: $1)
        }
    }
}

/// The three cards about today. One question for all of them, so that they add up to the same.
struct TodayCards: View {
    let account: String?
    let onToday: () -> Void
    @State private var today = Answer<TodaysParts>()

    private struct Question: Equatable, Sendable {
        var account: String?
        /// The rows have the colors of their models in them, and those can change.
        var colors: UInt64
    }

    var body: some View {
        let parts = today.value
        // As tall as they last were, until the first answer of a run is there.
        let waiting = parts == nil
        VStack(alignment: .leading, spacing: PacerDesign.sectionSpacing) {
            TodayDetailsCard(today: parts).holdsHeight("today-details", while: waiting)
                .layoutShiftProbe("today-details")
            TodayTimelineCard(today: parts, onToday: onToday).holdsHeight("today-timeline", while: waiting)
                .layoutShiftProbe("today-timeline")
            PerModelTodayCard(today: parts).holdsHeight("per-model", while: waiting)
                .layoutShiftProbe("per-model")
        }
        .opacity(today.isOfAnother ? 0.5 : 1)
        .unlessRefused(today.refusal)
        // The day so far in three cards, 13 to 15 kB of it, drawn again twelve times a minute at
        // every 5 s: the sum above them and the Now tile say what happens right now.
        .reads($today, on: [.usage], for: Question(account: account, colors: PacerModelPaletteSignal.shared.generation),
               atMostEvery: .seconds(15)) {
            try await TodaysParts($0, account: $1.account)
        }
    }
}

/// The three cards about the days before.
struct LastDaysCards: View {
    let account: String?
    let onDay: (String) -> Void
    @State private var last = Answer<LastDays>()

    var body: some View {
        let days = last.value
        let waiting = days == nil
        VStack(alignment: .leading, spacing: PacerDesign.sectionSpacing) {
            WeeklyComparisonCard(days: days).holdsHeight("weekly", while: waiting).layoutShiftProbe("weekly")
            DailyCostChartCard(last: days, onDay: onDay).layoutShiftProbe("daily-cost")
            PacerMonthSummary(days?.month).holdsHeight("month", while: waiting).layoutShiftProbe("month")
        }
        .opacity(last.isOfAnother ? 0.5 : 1)
        .unlessRefused(last.refusal)
        // Weeks of days, 47 kB of them, of which a request moves the last bar by a hair: three
        // cards were drawn again twelve times a minute for it.
        .reads($last, on: [.usage], for: account, atMostEvery: .seconds(30)) {
            try await LastDays($0, account: $1)
        }
    }
}
