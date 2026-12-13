import Foundation

/// Request headers on Pacer's two periodic requests to its own site, the
/// Sparkle appcast and the curated price history, so the site can count active
/// Macs and versions (owner's decision, 2026-11-25; `docs/telemetry-plan.md`,
/// "Feed requests").
///
/// - `X-Pacer-Check`: `manual` only for a check the user started; everything
///   else is `scheduled`.
/// - `X-Pacer-Since-Last-Check`: a coarse bucket of the time since the
///   previous request of this kind (`never` when there was none).
/// - `X-Pacer-Version` (price history only; the appcast's User-Agent already
///   carries it).
/// - `X-Pacer-First-Today: 1` on the first request of each kind in the Mac's
///   local day, absent otherwise (#634). Counting the requests that carry it
///   gives Macs per day with no id, telemetry-off Macs included. Not
///   identifying: one bit a day, the same for every Mac.
/// - `X-Pacer-Build: release|debug` (#634), so source builds are not counted
///   as releases. The app supplies it (PacerCore cannot see its build
///   configuration), with the id, only from the user's own app.
/// - `X-Pacer-Id`: the install id, **only** while the Usage-data toggle is on.
///   `idHeader` takes the toggle as a closure and is called per request, so a
///   change applies to the very next one. PacerCore does not know where the
///   id comes from: the app supplies it.
public enum FeedRequestHeaders {

    public enum Check: String, Sendable { case manual, scheduled }

    public static let checkField = "X-Pacer-Check"
    public static let sinceField = "X-Pacer-Since-Last-Check"
    public static let versionField = "X-Pacer-Version"
    public static let idField = "X-Pacer-Id"
    public static let firstTodayField = "X-Pacer-First-Today"
    public static let buildField = "X-Pacer-Build"

    /// The two feeds, each with its own "first request today".
    public enum Kind: Sendable {
        case appcast, priceHistory

        /// Last local day (`YYYY-MM-DD`) on which this kind sent the header,
        /// next to `pacer.appcast.lastCheck` / `pacer.priceHistory.lastFetch`.
        public var lastFirstTodayKey: String {
            switch self {
            case .appcast: PacerPreferenceKeys.appcastLastFirstToday
            case .priceHistory: PacerPreferenceKeys.priceHistoryLastFirstToday
            }
        }
    }

    /// `[X-Pacer-First-Today: 1]` when this is the first request of `kind` in
    /// the Mac's local day, else `[:]`. Only when `record` (the user's own
    /// app: tests and diagnostic runs neither send it nor use up the day, or
    /// they would stand in for a Mac). The attempt counts, a failed one
    /// included, like the since-last-check date: a day whose first request
    /// never reached the site goes uncounted, a small undercount.
    public static func firstTodayHeader(kind: Kind, store: UserDefaults, now: Date, record: Bool,
                                        calendar: Calendar = .pacerGregorian) -> [String: String] {
        guard record else { return [:] }
        let today = CheckInFields.format(now, calendar: calendar)
        if store.string(forKey: kind.lastFirstTodayKey) == today { return [:] }
        store.set(today, forKey: kind.lastFirstTodayKey)
        return [firstTodayField: "1"]
    }

    /// `X-Pacer-Build` for a build configuration name (`release` or `debug`).
    public static func buildHeader(_ config: String) -> [String: String] {
        ["release", "debug"].contains(config) ? [buildField: config] : [:]
    }

    /// Bucket edges are inclusive at the lower bound: exactly 1 h is `1-6h`.
    public static func sinceBucket(since last: Date?, now: Date) -> String {
        guard let last else { return "never" }
        let hours = now.timeIntervalSince(last) / 3600
        switch hours {
        case ..<1: return "lt1h"      // includes a clock that moved backwards
        case ..<6: return "1-6h"
        case ..<12: return "6-12h"
        case ..<24: return "12-24h"
        case ..<168: return "1-7d"
        default: return "gt7d"
        }
    }

    /// The headers every request carries. `id` is added by the caller only
    /// when `idHeader` returned one.
    public static func headers(check: Check, since last: Date?, now: Date = Date(),
                               version: String? = nil, id: [String: String] = [:]) -> [String: String] {
        var out = [checkField: check.rawValue, sinceField: sinceBucket(since: last, now: now)]
        if let version, !version.isEmpty { out[versionField] = version }
        for (k, v) in id { out[k] = v }
        return out
    }

    /// The pacer.andrechek.com hosts these headers may reach.
    public static func isPacerSite(_ url: URL?) -> Bool {
        guard let host = url?.host?.lowercased() else { return false }
        return host == "pacer.andrechek.com"
    }

    /// Removes every `X-Pacer-*` header. Sparkle's `httpHeaders` also ride on
    /// the update archive/delta download and the release-notes fetch, which go
    /// to GitHub (a 302 to release-assets.githubusercontent.com): the ID and
    /// the rest must only ever reach our own site, so the delegate strips
    /// them from those requests.
    public static func strippingPacerHeaders(_ headers: [String: String]) -> [String: String] {
        headers.filter { !$0.key.lowercased().hasPrefix("x-pacer-") }
    }

    public static func strip(_ request: NSMutableURLRequest) {
        for key in (request.allHTTPHeaderFields ?? [:]).keys where key.lowercased().hasPrefix("x-pacer-") {
            request.setValue(nil, forHTTPHeaderField: key)
        }
    }

    /// No id when telemetry is switched off from the environment, which
    /// PostHog and Sentry both honour and `isNormalLaunch` does not cover.
    public static func mayCarryId(isNormalLaunch: Bool, environment: [String: String]) -> Bool {
        isNormalLaunch && environment["PACER_TELEMETRY"] != "off"
    }

    /// The previous check's time, then (when `record`) now. Read before
    /// write: Sparkle stamps its own `lastUpdateCheckDate` before the
    /// delegate runs, so it cannot answer "since the last check".
    public static func previousCheck(key: String, store: UserDefaults, now: Date, record: Bool) -> Date? {
        let last = store.object(forKey: key) as? Date
        if record { store.set(now, forKey: key) }
        return last
    }

    /// `X-Pacer-Id` iff this is the user's own app, the Usage-data toggle is on
    /// and an id already exists. Every input is a closure read right now.
    public static func idHeader(usageAllowed: () -> Bool, isNormalLaunch: () -> Bool,
                                installId: () -> String?) -> [String: String] {
        guard isNormalLaunch(), usageAllowed(),
              let id = installId(), !id.isEmpty else { return [:] }
        return [idField: id]
    }
}

/// The price-history fetch's header source. The app installs a provider at
/// launch that adds the id and the build; the default carries only version, check kind and
/// the since bucket.
public final class FeedRequestHeaderProvider: @unchecked Sendable {
    public typealias Provider = @Sendable () -> [String: String]

    public static let priceHistory = FeedRequestHeaderProvider()

    private let lock = NSLock()
    private var extra: Provider = { [:] }

    /// Extra headers merged over the defaults on every request (called per request).
    public func setExtra(_ provider: @escaping Provider) {
        lock.lock(); extra = provider; lock.unlock()
    }

    func currentExtra() -> [String: String] {
        lock.lock(); let p = extra; lock.unlock()
        return p()
    }

    /// Defaults plus the app's extras; the price fetch is always `scheduled`.
    func headers(lastFetch: Date?, now: Date = Date(), version: String? = nil) -> [String: String] {
        FeedRequestHeaders.headers(check: .scheduled, since: lastFetch, now: now,
                                   version: version, id: currentExtra())
    }
}
