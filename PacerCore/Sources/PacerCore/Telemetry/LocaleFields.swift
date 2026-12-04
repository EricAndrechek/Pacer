import Foundation

/// The daily check-in's locale and language fields (`env.language`,
/// `env.region`, `env.currency`, `env.measurement`, `env.hour_cycle`,
/// `env.app_language`), apart from the app target so they can be tested.
///
/// Why: whether translations and a display currency (#199) are worth building
/// depends on where users are, and nothing else says. Each field is one coarse
/// code from a closed list (ISO 639, 3166, 4217), never a full locale
/// identifier, so no combination of them is more specific than the GeoIP
/// country PostHog already derives. A code outside its list becomes `other`,
/// so a custom or malformed locale can never carry free text out.
/// Docs: docs/telemetry-plan.md, "Locale and language".
public enum LocaleFields {

    public static let other = "other"

    private static let languages = Set(Locale.LanguageCode.isoLanguageCodes.map(\.identifier))
    private static let regions = Set(Locale.Region.isoRegions.map(\.identifier))
    private static let currencies = Set(Locale.Currency.isoCurrencies.map(\.identifier))

    /// The language part of a BCP 47 / Foundation identifier (`zh-Hans-CN` is
    /// `zh`), lowercased, or `other` when it is not an ISO 639 code.
    public static func language(_ identifier: String?) -> String {
        guard let identifier else { return other }
        let head = identifier.split(whereSeparator: { $0 == "-" || $0 == "_" }).first.map { $0.lowercased() } ?? ""
        return languages.contains(head) ? head : other
    }

    /// An ISO 3166 alpha-2 region (`DE`), uppercased, or `other`.
    public static func region(_ code: String?) -> String {
        guard let code else { return other }
        let up = code.uppercased()
        return up.count == 2 && regions.contains(up) ? up : other
    }

    /// An ISO 4217 currency (`EUR`), uppercased, or `other`.
    public static func currency(_ code: String?) -> String {
        guard let code else { return other }
        let up = code.uppercased()
        return up.count == 3 && currencies.contains(up) ? up : other
    }

    public static func measurement(_ system: Locale.MeasurementSystem) -> String {
        switch system {
        case .us: "us"
        case .uk: "uk"
        default: "metric"
        }
    }

    public static func hourCycle(_ cycle: Locale.HourCycle?) -> String {
        switch cycle {
        case .zeroToEleven, .oneToTwelve: "12"
        default: "24"
        }
    }

    /// The six `env.*` fields. `preferredLanguages` and `locale` are what the
    /// user chose in System Settings; `appLocalization` is what the app's own
    /// strings resolved to (`Bundle.main.preferredLocalizations.first`).
    public static func attributes(preferredLanguages: [String], locale: Locale,
                                  appLocalization: String?) -> [String: String] {
        [
            "env.language": language(preferredLanguages.first),
            "env.region": region(locale.region?.identifier),
            "env.currency": currency(locale.currency?.identifier),
            "env.measurement": measurement(locale.measurementSystem),
            "env.hour_cycle": hourCycle(locale.hourCycle),
            "env.app_language": language(appLocalization),
        ]
    }

    public static func current() -> [String: String] {
        attributes(preferredLanguages: Locale.preferredLanguages, locale: .current,
                   appLocalization: Bundle.main.preferredLocalizations.first)
    }
}
