import Foundation

/// The once-a-day PostHog events (`daily_checkin`, `widget_inventory`). Pure, so their mapping is
/// tested; the app gathers the inputs (`CheckInSender`).
extension AnalyticsEvent {

    /// The check-in snapshot (the approved field list the Sentry
    /// `checkin.snapshot` carried until 2026-11) as one event, plus the
    /// person properties PostHog groups people by.
    public static func dailyCheckin(attributes: Telemetry.Attributes, person: Analytics.Properties,
                                    setOnce: Analytics.Properties) -> AnalyticsEvent {
        var p: Analytics.Properties = [:]
        for (key, value) in attributes { p[key] = value.analyticsValue }
        return AnalyticsEvent(.dailyCheckin, properties: p, set: person, setOnce: setOnce)
    }
}

/// Installed widgets, from `WidgetCenter.getCurrentConfigurations`, as the
/// `widget_inventory` event and the `widgets.*` person properties.
public enum WidgetInventory {

    /// One placed widget. `fields` are its configuration as our own words:
    /// window kinds (`five_hour`, `seven_day`, `scoped`), a lookback range,
    /// whether a project is pinned. Never an account id, a project or a
    /// scoped window's identity.
    public struct Item: Sendable, Equatable {
        public let kind: String
        public let family: String
        public let fields: [String: String]

        public init(kind: String, family: String, fields: [String: String] = [:]) {
            self.kind = kind; self.family = family; self.fields = fields
        }
    }

    /// The config field names that may be sent.
    public static let fieldNames: Set<String> = ["primary_window", "secondary_window", "range", "pinned_project"]
    static let ranges: Set<String> = ["days7", "days14", "days30", "days90"]

    /// A widget's window parameter (an entity id: a fixed window key or a
    /// scoped identity), as its kind; `default` when unset.
    public static func windowField(_ id: String?) -> String {
        guard let id, !id.isEmpty else { return "default" }
        return AnalyticsVocabulary.windowKind(id)
    }

    public static func rangeField(_ raw: String?) -> String {
        guard let raw else { return "default" }
        return ranges.contains(raw) ? raw : "other"
    }

    /// The event. `refreshes` is yesterday's granted timeline refreshes per
    /// kind, from `WidgetRefreshLog`.
    public static func event(_ items: [Item], refreshes: [String: Int]) -> AnalyticsEvent {
        let sorted = items.sorted { ($0.kind, $0.family) < ($1.kind, $1.family) }
        let list: [Analytics.Value] = sorted.map { item in
            var o: [String: Analytics.Value] = [
                "kind": .string(AnalyticsVocabulary.known(item.kind, in: AnalyticsVocabulary.widgetKinds)),
                "family": .string(AnalyticsVocabulary.known(item.family, in: AnalyticsVocabulary.widgetFamilies)),
            ]
            for (k, v) in item.fields where fieldNames.contains(k) {
                o[k] = .string(AnalyticsVocabulary.token(v))
            }
            return .object(o)
        }
        var p: Analytics.Properties = ["widgets": .list(list), "count": .int(items.count)]
        for kind in AnalyticsVocabulary.widgetKinds.sorted() {
            if let n = refreshes[kind] { p["refreshes.\(WidgetRefreshLog.shortName(kind))"] = .int(n) }
        }
        return AnalyticsEvent(.widgetInventory, properties: p, set: personProperties(items))
    }

    /// `widgets.count`, `widgets.kinds` (distinct short names, sorted,
    /// `+`-joined, `none`) and `widgets.families`.
    public static func personProperties(_ items: [Item]) -> Analytics.Properties {
        let kinds = Set(items.map { AnalyticsVocabulary.known($0.kind, in: AnalyticsVocabulary.widgetKinds) })
            .map { $0 == "other" ? $0 : WidgetRefreshLog.shortName($0) }.sorted()
        let families = Set(items.map { AnalyticsVocabulary.known($0.family, in: AnalyticsVocabulary.widgetFamilies) }).sorted()
        return [
            "widgets.count": .int(items.count),
            "widgets.kinds": .string(kinds.isEmpty ? "none" : kinds.joined(separator: "+")),
            "widgets.families": .string(families.isEmpty ? "none" : families.joined(separator: "+")),
        ]
    }

    /// Granted timeline refreshes per kind in `[since, until)`.
    public static func refreshCounts(_ entries: [WidgetRefreshLog.Entry], since: Date, until: Date) -> [String: Int] {
        var out: [String: Int] = [:]
        for e in entries where e.event == .timeline && e.at >= since && e.at < until {
            out[e.kind, default: 0] += 1
        }
        return out
    }
}

/// Which `TelemetryCounters` keys are usage (PostHog only, since 2026-11)
/// rather than health or performance (still Sentry metrics too).
public enum CounterRouting {
    /// Usage: which tabs, menus, modals and Shortcuts were used. Not usage: click delay, stalls.
    public static func isUsage(_ key: String) -> Bool {
        if key.hasPrefix("ui.click.") { return false }
        return key.hasPrefix("ui.") || key.hasPrefix("intent.")
    }
}

/// What the engine opens when a notice was pressed (`open_app` in
/// `core/crates/platform-native/src/notices/mac.rs`). Opening the app and nothing more could also
/// be a script's doing, which is not to have the front.
public enum NoticeURL {
    public static let address = "pacer://notice"

    public static func isIt(_ url: URL) -> Bool {
        url.scheme == WidgetTapURL.scheme && url.host == "notice"
    }
}

/// The URL a widget opens when tapped: `pacer://widget?kind=<kind>&family=<family>`.
/// The app opens the dashboard and records `widget_tapped` (kind and family
/// only). Without a URL a tap only activated the app, and the app could not
/// tell a widget tap from any other launch.
public enum WidgetTapURL {
    public static let scheme = "pacer"
    public static let host = "widget"

    public static func make(kind: String, family: String) -> URL? {
        var c = URLComponents()
        c.scheme = scheme
        c.host = host
        c.queryItems = [URLQueryItem(name: "kind", value: kind), URLQueryItem(name: "family", value: family)]
        return c.url
    }

    /// Kind and family of a widget tap URL; nil for any other URL.
    public static func parse(_ url: URL) -> (kind: String, family: String)? {
        guard url.scheme == scheme, url.host == host,
              let items = URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems else { return nil }
        let kind = items.first { $0.name == "kind" }?.value ?? "other"
        let family = items.first { $0.name == "family" }?.value ?? "other"
        return (kind, family)
    }
}
