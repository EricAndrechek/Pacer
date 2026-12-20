import AppIntents
import Foundation
import PacerCore
import PacerUI

/// AppIntent types for user-configurable widget options. Long-press a
/// widget on the desktop / Notification Center → "Edit Widget" → these
/// surface as native pickers without any per-widget UI work on our end.
///
/// Kept in one file because the pickers (`PaceWindowEntity` /
/// `LookbackRangeOption`) are shared across more than one widget; the
/// intents themselves are tiny so co-locating them avoids a hop when
/// adding/changing options.

// MARK: - Pace window picker (PaceChart, PaceGauges)

/// One selectable rate-limit window for a pace widget's configuration —
/// the 5-hour / 7-day blocks plus whatever scoped per-model windows
/// the account currently has ("Fable", "cowork", …). The `id`
/// is the daemon's `identity`, which Pacer 0.9 stored too, so
/// a selection survives a relabel and the update.
struct PaceWindowEntity: AppEntity, Identifiable {
    let id: String
    let displayName: String  // "5-hour", "7-day", "Fable", …
    /// A *stable* one-line descriptor for the option row — the window's scope
    /// and cadence ("Weekly limit · all models", "Per-model · weekly"), never
    /// a live percentage. The config sheet is edited rarely, so a number that
    /// changes every poll would only read as noise here. `nil` when the window
    /// can't be classified (best-effort re-hydrate of a briefly-absent id).
    var subtitle: String? = nil

    static let typeDisplayRepresentation: TypeDisplayRepresentation = "Usage window"
    static let defaultQuery = PaceWindowQuery()

    var displayRepresentation: DisplayRepresentation {
        if let subtitle {
            return DisplayRepresentation(title: "\(displayName)", subtitle: "\(subtitle)")
        }
        return DisplayRepresentation(title: "\(displayName)")
    }
}

extension PaceWindowEntity {
    init(_ choice: WidgetLimitChoice) {
        self.init(id: choice.id, displayName: choice.name, subtitle: choice.about)
    }

    /// What a config slot defaults to, so the Edit sheet shows a real
    /// selection (5-hour / 7-day) instead of "None".
    static func usual(_ id: String) -> PaceWindowEntity {
        PaceWindowEntity(WidgetLimits(nil, account: nil, at: PacerClock.now).choice(for: id))
    }
}

/// Dynamic options provider for the window pickers. `suggestedEntities()`
/// returns the LIVE window set of the account that the widgets draw, so the
/// picker never offers a window they cannot render. `entities(for:)`
/// re-hydrates a stored id even when its
/// window is briefly absent (a scoped window between polls) so a saved
/// selection is never silently dropped.
struct PaceWindowQuery: EntityQuery {
    private var limits: WidgetLimits {
        let drawing = WidgetDrawing()
        return drawing.limits(at: drawing.now)
    }

    func entities(for identifiers: [PaceWindowEntity.ID]) async throws -> [PaceWindowEntity] {
        let limits = limits
        return identifiers.map { PaceWindowEntity(limits.choice(for: $0)) }
    }

    func suggestedEntities() async throws -> [PaceWindowEntity] {
        limits.choices.map { PaceWindowEntity($0) }
    }
}

/// Configuration for the pace-chart widget. Two window slots so the medium
/// family can show any pair (5h+7d, 5h+Fable, …); small uses only the first;
/// large shows every window regardless.
///
/// **The names of these types and of their parameters are what macOS stored
/// for each widget that is already on somebody's desktop.** With another name
/// that widget falls back to its defaults.
///
/// Both slots carry a real default (`primaryWindow` = 5-hour, `secondaryWindow`
/// = 7-day) via the non-deprecated macOS-15 `@Parameter(default:)` entity init,
/// so the Edit sheet opens on a concrete pair rather than "None". The params
/// stay optional so the on-disk config shape is unchanged: a legacy widget
/// placed before this (nil slots) still decodes and, like an unset default,
/// resolves to 5h primary / 7d secondary in the provider — the rendered output
/// is byte-for-byte identical either way. A user's explicit pick is stored by
/// id and re-hydrated by `PaceWindowQuery`, so it's never replaced by the
/// default even when a scoped window is briefly absent between polls.
struct PaceChartConfigurationIntent: WidgetConfigurationIntent {
    static let title: LocalizedStringResource = "Rate-limit pace"
    static let description = IntentDescription(
        "Choose which usage windows the pace chart shows. The small widget shows the left window; medium shows left and right side by side; large shows every window.")

    static var parameterSummary: some ParameterSummary {
        Summary("Left \(\.$primaryWindow), right \(\.$secondaryWindow)")
    }

    @Parameter(
        title: "Left window",
        description: "The left chart on the medium widget — and the only chart the small widget shows.",
        default: .usual("five_hour"))
    var primaryWindow: PaceWindowEntity?

    @Parameter(
        title: "Right window",
        description: "The right chart on the medium widget. Not shown on the small widget.",
        default: .usual("seven_day"))
    var secondaryWindow: PaceWindowEntity?
}

/// Configuration for the pace-gauges widget — same two-slot window picker as
/// the chart (same defaults, same optional-but-pre-filled behaviour), kept in
/// lockstep so a user sees the same options and defaults on both.
struct PaceGaugesConfigurationIntent: WidgetConfigurationIntent {
    static let title: LocalizedStringResource = "Rate limits"
    static let description = IntentDescription(
        "Choose which usage windows the gauges show. The small widget shows the left window; medium shows left and right side by side; large shows every window.")

    static var parameterSummary: some ParameterSummary {
        Summary("Left \(\.$primaryWindow), right \(\.$secondaryWindow)")
    }

    @Parameter(
        title: "Left window",
        description: "The left gauge on the medium widget — and the only gauge the small widget shows.",
        default: .usual("five_hour"))
    var primaryWindow: PaceWindowEntity?

    @Parameter(
        title: "Right window",
        description: "The right gauge on the medium widget. Not shown on the small widget.",
        default: .usual("seven_day"))
    var secondaryWindow: PaceWindowEntity?
}

// MARK: - Lookback range picker (DailyChart, TopProjects)

/// Lookback windows for cost-history widgets. Shared between DailyChart
/// and TopProjects so users see a consistent set of options.
enum LookbackRangeOption: String, AppEnum {
    case days7
    case days14
    case days30
    case days90

    /// Number of days to roll up. Used by the providers' fetch logic.
    var days: Int {
        switch self {
        case .days7:  return 7
        case .days14: return 14
        case .days30: return 30
        case .days90: return 90
        }
    }

    /// Compact label for chart titles ("LAST 7d" etc.).
    var shortLabel: String {
        switch self {
        case .days7:  return "7d"
        case .days14: return "14d"
        case .days30: return "30d"
        case .days90: return "90d"
        }
    }

    /// Long-form label for status lines ("last 7 days" etc.).
    var longLabel: String {
        "last \(days) days"
    }

    static let typeDisplayRepresentation: TypeDisplayRepresentation = "Range"
    static let caseDisplayRepresentations: [LookbackRangeOption: DisplayRepresentation] = [
        .days7:  DisplayRepresentation(title: "Last 7 days"),
        .days14: DisplayRepresentation(title: "Last 14 days"),
        .days30: DisplayRepresentation(title: "Last 30 days"),
        .days90: DisplayRepresentation(title: "Last 90 days")
    ]
}

struct DailyChartConfigurationIntent: WidgetConfigurationIntent {
    static let title: LocalizedStringResource = "Daily cost"
    static let description = IntentDescription("Choose how far back the daily cost chart looks.")

    @Parameter(title: "Range", default: .days14)
    var range: LookbackRangeOption
}

// MARK: - TopProjects: range + optional pinned project

/// One project surfaced in the picker.
struct ProjectEntity: AppEntity, Identifiable {
    /// The daemon's for the project. A widget that Pacer 0.9 configured has the
    /// project's folder here (`WidgetProjectChoice`).
    let id: String
    let displayName: String

    static let typeDisplayRepresentation: TypeDisplayRepresentation = "Project"
    static let defaultQuery = ProjectQuery()

    var displayRepresentation: DisplayRepresentation {
        DisplayRepresentation(title: "\(displayName)")
    }
}

/// Dynamic options provider — reads the user's actual project list
/// so the picker always reflects what they've been working
/// on. 90-day lookback so the suggestion list stays current without
/// surfacing dormant projects, the dearest first.
struct ProjectQuery: EntityQuery {
    func entities(for identifiers: [ProjectEntity.ID]) async throws -> [ProjectEntity] {
        let file = WidgetFile.read()
        return identifiers.compactMap { id in
            // With the id that it was asked for, or macOS would take it for another one.
            WidgetProjectChoice.name(of: id, in: file).map { ProjectEntity(id: id, displayName: $0) }
        }
    }

    func suggestedEntities() async throws -> [ProjectEntity] {
        // Of every account, as the widget can be set up under any.
        WidgetUsage(.read(), account: nil, at: PacerClock.now).projects(inLast: 90)
            .map { ProjectEntity(id: $0.id, displayName: $0.name) }
    }
}

struct TopProjectsConfigurationIntent: WidgetConfigurationIntent {
    static let title: LocalizedStringResource = "Top projects"
    static let description = IntentDescription("Choose the lookback range. Optionally pin a single project to focus the widget on it.")

    @Parameter(title: "Range", default: .days7)
    var range: LookbackRangeOption

    @Parameter(title: "Focus project (optional)")
    var pinnedProject: ProjectEntity?
}
