import Foundation
import Observation
import PacerCore
import Sparkle
import SwiftUI

/// Sparkle 2.x wrapper. `SPUStandardUpdaterController` owns an
/// `SPUUpdater` and a `SPUStandardUserDriver` and handles the on-launch
/// check + 6-hour scheduled checks automatically when `startingUpdater`
/// is true. The wrapper exists so SwiftUI can `@StateObject` it, so the
/// Check-for-Updates menu item can disable while a check is in flight
/// (`canCheckForUpdates` is KVO-observable, which `UpdateControls` below
/// adapts to `@Published`), and so that only a Pacer its own team signed
/// starts Sparkle at all (`UpdateEligibility`, #679).
///
/// `ObservableObject` only so that `@StateObject` creates it when the scene
/// graph is first built, after the app delegate. What views follow is `state`,
/// through Observation: published, its change at launch would rebuild every
/// scene to update one menu item.
@MainActor @Observable
final class PacerUpdater: ObservableObject {
    /// Who signed this Pacer decides whether Sparkle runs.
    enum State {
        /// The signature is being read: milliseconds, at launch.
        case deciding
        case on(SPUStandardUpdaterController)
        /// A build made from source: there is no updater, so nothing can read
        /// the feed or offer the official build in its place.
        case off
    }

    private(set) var state: State = .deciding

    // User-driver delegate that supplies a custom version displayer (see
    // PacerUserDriverDelegate). Retained here because `SPUStandardUserDriver`
    // holds its delegate weakly. Applies to every build, not just Debug:
    // it controls the version text in Sparkle's standard update dialogs.
    private let uiDelegate = PacerUserDriverDelegate()

    // The updater delegate: telemetry outcomes plus the
    // install-at-a-quiet-moment hand-off (`UpdateInstallScheduler`). Retained
    // for the updater's lifetime, because `SPUUpdater` holds its delegate
    // weakly: without this strong reference it would deallocate immediately,
    // and the Debug veto would never fire.
    #if DEBUG
    // Local Debug builds: a delegate that vetoes automatic (launch +
    // scheduled) update checks. See DevBuildUpdaterDelegate.
    private let updaterDelegate = DevBuildUpdaterDelegate()
    #else
    private let updaterDelegate = PacerUpdaterDelegate()
    #endif

    /// No answer about the signature by then counts as unreadable, so a system
    /// service that hangs cannot leave a released Pacer without updates.
    private static let signatureDeadline: TimeInterval = 10

    /// `signature` is a parameter for the update end-to-end test app
    /// (`UpdateE2E/`), which is signed ad hoc.
    init(signature: @escaping @Sendable () -> UpdateEligibility.Signature = UpdateEligibility.runningSignature) {
        // Now, not when an update first arrives: the policy needs to know when
        // Pacer was last in use, which it only learns by watching from launch.
        _ = UpdateInstallScheduler.shared
        // Off the main thread: usually a few milliseconds, but the read can
        // wait for a system service, and nothing at launch waits for updates.
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let read = signature()
            Task { @MainActor [weak self] in self?.decide(read) }
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + Self.signatureDeadline) { [weak self] in
            self?.decide(.unreadable(nil))
        }
    }

    /// The first answer stands: the read's, or the deadline's.
    private func decide(_ signature: UpdateEligibility.Signature) {
        guard case .deciding = state else { return }
        if case .unreadable(let status) = signature {
            let why = status.map { "status \($0)" } ?? "no answer"
            Log.write("Update", "could not read who signed this Pacer (\(why)); updates stay on")
        }
        if UpdateEligibility.allowsUpdates(signature) {
            start()
        } else {
            Log.write("Update", "updates off: this build is not signed by Pacer's release team")
            UpdateInstallScheduler.shared.turnOff()
            state = .off
        }
    }

    private func start() {
        // `startingUpdater: true` schedules the on-launch check + 6h
        // recurrence using the feed URL and interval declared in
        // Info.plist (SUFeedURL, SUScheduledCheckInterval). No extra
        // wiring needed here.
        let controller = SPUStandardUpdaterController(
            startingUpdater: true,
            updaterDelegate: updaterDelegate,
            userDriverDelegate: uiDelegate
        )
        state = .on(controller)
        // What the scheduler arms (#470): the check it starts at the install
        // moment is this updater's.
        UpdateInstallScheduler.shared.attach(controller.updater)
        scheduleCatchUpCheck(controller.updater)
        clearHelperQuarantine()
    }

    /// Sparkle 2.11 leaves a downloaded Pacer's "from the internet" mark on
    /// the helper it starts during an update (`UpdateHelperQuarantine`). At
    /// launch, long before any update can be installed, and off the main
    /// thread.
    private func clearHelperQuarantine() {
        guard LaunchMode.isNormalLaunch else { return }
        // The framework's own `Updater.app` is a link into `Versions`.
        let helper = Bundle(for: SPUUpdater.self).bundleURL
            .appendingPathComponent("Updater.app").resolvingSymlinksInPath()
        Task.detached(priority: .utility) {
            let result = UpdateHelperQuarantine.clear(helper)
            if result.cleared > 0 {
                Log.write("Update", "cleared the download mark from the update helper (\(result.cleared) files)")
            }
            if let error = result.firstError {
                Log.write("Update", "could not clear the download mark from the update helper (errno \(error))")
            }
        }
    }

    /// Just updated (the build differs from the last launch's)? Check again in
    /// a couple of minutes, once: an update held while Pacer ran an older
    /// version may already have a newer one behind it. Only the user's own
    /// launch records the build.
    private func scheduleCatchUpCheck(_ updater: SPUUpdater) {
        guard LaunchMode.isNormalLaunch,
              let build = Bundle.main.object(forInfoDictionaryKey: "CFBundleVersion") as? String else { return }
        let store = PacerPreferences.store
        let previous = store.string(forKey: UpdateRetryPolicy.lastLaunchBuildKey)
        store.set(build, forKey: UpdateRetryPolicy.lastLaunchBuildKey)
        guard UpdateRetryPolicy.needsCatchUpCheck(previousBuild: previous, currentBuild: build) else { return }
        DispatchQueue.main.asyncAfter(deadline: .now() + UpdateRetryPolicy.catchUpDelay) {
            // Sparkle does not enforce the user's "check automatically" choice
            // on a call like this one.
            guard updater.automaticallyChecksForUpdates else { return }
            updater.checkForUpdatesInBackground()
        }
    }

    /// `nil` while the signature is being read, and in a build made from source.
    var updater: SPUUpdater? {
        guard case .on(let controller) = state else { return nil }
        return controller.updater
    }
}

/// Writes what Sparkle did to `UpdateOutcomeLog`, for the daily check-in, and
/// takes over installing a downloaded update (`willInstallUpdateOnQuit`), which
/// Sparkle would otherwise leave until a quit that a menu-bar agent never does:
/// see `UpdateInstallScheduler`. That hand-off and the download deferral
/// (`shouldProceedWithUpdate`, #470) are the callbacks here that change what
/// Sparkle does, besides the Debug-only `mayPerform` veto below.
/// Every build uses it; the Debug delegate subclasses it so both keep
/// reporting. In Debug the hand-off never fires: it comes only from the
/// automatic (background) driver, and the veto stops every background check
/// before it downloads anything.
///
/// It also tells `UpdateStatus` how the check is going, for the surfaces that
/// show it (the sidebar footer, the status menu).
///
/// Sparkle delivers "you're up to date" through the error channel
/// (`SUNoUpdateError`), so that code is mapped to its own outcome rather than
/// recorded as a failure.
///
/// Sparkle calls every method here on the main thread (`SPUUpdater` is
/// main-thread only), which is what the `assumeIsolated` calls rely on.
private class PacerUpdaterDelegate: NSObject, SPUUpdaterDelegate {
    /// Called before every check; one that throws is not made. The Debug
    /// delegate overrides it to veto background checks, and calls this only
    /// for the checks it lets through.
    ///
    /// Sparkle calls this right before every check and reads `httpHeaders`
    /// only afterwards. Setting them here, from scratch each time, makes a
    /// toggle change land on the very next request. Sparkle has already
    /// stamped `lastUpdateCheckDate` with now by this point (SPUUpdater.m),
    /// so "since the last check" comes from Pacer's own previous-check date,
    /// read before it is written. Never throws: it only decorates the request.
    func updater(_ updater: SPUUpdater, mayPerform updateCheck: SPUUpdateCheck) throws {
        // `.updates` is the user's "Check for Updates…"; the launch and
        // scheduled checks (`.updatesInBackground`) and the info-only probe
        // are `scheduled`.
        note(.checkStarted)
        feedLoaded = false
        let last = FeedRequestHeaders.previousCheck(
            key: PacerPreferenceKeys.appcastLastCheck, store: PacerPreferences.store,
            now: Date(), record: LaunchMode.isNormalLaunch)
        // The fallback feed (raw.githubusercontent.com) gets none of them:
        // `X-Pacer-*` reach only pacer.andrechek.com. The chooser's state
        // cannot change between here and the request.
        // The first-today mark is decided only here, so a fallback check does
        // not use up the day.
        var headers: [String: String] = [:]
        if !feedChooser.usesFallback {
            headers = FeedRequestHeaders.headers(
                check: updateCheck == .updates ? .manual : .scheduled,
                since: last,
                id: FeedRequestIdentity.appHeaders())
            for (k, v) in FeedRequestHeaders.firstTodayHeader(
                kind: .appcast, store: PacerPreferences.store, now: Date(),
                record: LaunchMode.isNormalLaunch) { headers[k] = v }
        }
        updater.httpHeaders = headers
    }

    /// Which appcast the next check reads: `SUFeedURL` (the site) unless the
    /// check before it could not reach it, then the same file on `main`, once.
    /// Sparkle's own words: "An appcast feed URL to check for new updates in,
    /// or nil for the default behavior" (`feedURLStringForUpdater:`).
    private var feedChooser = FeedFallback.AppcastChooser()

    func feedURLString(for updater: SPUUpdater) -> String? {
        feedChooser.feedURLString
    }

    // Sparkle also puts `httpHeaders` on the update archive and delta
    // downloads and on release-notes fetches, which are not our site (GitHub
    // releases). Nothing X-Pacer-* may reach them, the id least of all.
    func updater(_ updater: SPUUpdater, willDownloadUpdate item: SUAppcastItem, with request: NSMutableURLRequest) {
        FeedRequestHeaders.strip(request)
        note(.downloadStarted(version: item.displayVersionString))
        MainActor.assumeIsolated { UpdateInstallScheduler.shared.noteDownloadStarted() }
    }

    /// Someone answered one of Sparkle's own update dialogs. During an arm,
    /// Sparkle shows one only when the silent install needs authorization: it
    /// gets 4008 from the installer launcher (`SPUInstallerDriver.m:472-473`),
    /// keeps the download resumable and shows it at once
    /// (`SPUAutomaticUpdateDriver.m:150`, `SPUUIBasedUpdateDriver.m:257-258`).
    /// The scheduler backs its next arm off, or the dialog would come back
    /// with every one.
    func updater(_ updater: SPUUpdater, userDidMake choice: SPUUserUpdateChoice, forUpdate updateItem: SUAppcastItem,
                 state: SPUUserUpdateState) {
        MainActor.assumeIsolated { UpdateInstallScheduler.shared.noteShownToUser() }
    }

    func updater(_ updater: SPUUpdater, shouldDownloadReleaseNotesForUpdate updateItem: SUAppcastItem) -> Bool {
        // Notes are inline today; a notes URL elsewhere would get the headers.
        guard let url = updateItem.releaseNotesURL ?? updateItem.fullReleaseNotesURL else { return true }
        return FeedRequestHeaders.isPacerSite(url)
    }

    func updater(_ updater: SPUUpdater, didFinishLoading appcast: SUAppcast) {
        feedLoaded = true
    }

    /// Download now, or leave the update on the server until Pacer can install
    /// it (`UpdateDeferral`, #470). Sparkle asks after reading the feed and
    /// choosing the best item, before downloading anything or calling
    /// `didFindValidUpdate`, and never for an update it is resuming
    /// (`SPUBasicUpdateDriver.m:150-158`, Sparkle 2.11.0). Throwing vetoes it:
    /// the cycle aborts with this error, nothing resumable is kept, and the
    /// next scheduled check runs as usual (the walk-through is in
    /// `UpdateDeferral`). The user's "Check for Updates…" is never vetoed.
    func updater(_ updater: SPUUpdater, shouldProceedWithUpdate item: SUAppcastItem,
                 updateCheck: SPUUpdateCheck) throws {
        let found = UpdateDeferral.Found(
            background: updateCheck == .updatesInBackground,
            automaticDownloads: updater.automaticallyDownloadsUpdates,
            critical: item.isCriticalUpdate,
            informationOnly: item.isInformationOnlyUpdate,
            majorUpgrade: item.isMajorUpgrade)
        let version = item.displayVersionString
        let build = item.versionString
        let decision = MainActor.assumeIsolated {
            UpdateInstallScheduler.shared.decide(found, version: version, build: build)
        }
        guard decision == .defer else { return }
        throw UpdateDeferral.error(version: version)
    }

    func updater(_ updater: SPUUpdater, didFindValidUpdate item: SUAppcastItem) {
        UpdateOutcomeLog.record(.found, version: item.displayVersionString)
    }

    func updaterDidNotFindUpdate(_ updater: SPUUpdater) {
        UpdateOutcomeLog.record(.noUpdate)
        note(.noUpdate)
    }

    // Extracted is as far as the progress goes: what follows is the hold
    // (`UpdateInstallScheduler`, which `UpdateStatus` reads) or Sparkle's own
    // install prompt.
    func updater(_ updater: SPUUpdater, didExtractUpdate item: SUAppcastItem) {
        note(.prepared)
    }

    func updater(_ updater: SPUUpdater, failedToDownloadUpdate item: SUAppcastItem, error: any Error) {
        note(.downloadFailed)
        // Domain and code only (and the underlying error's): never the description.
        let ns = error as NSError
        let underlying = ns.userInfo[NSUnderlyingErrorKey] as? NSError
        UpdateOutcomeLog.record(.downloadFailed, version: item.displayVersionString,
                                error: UpdateOutcomeLog.errorDetail(domain: ns.domain, code: ns.code,
                                                                    underlyingDomain: underlying?.domain,
                                                                    underlyingCode: underlying?.code))
        FeedFallback.reportDownloadFailure(domain: ns.domain, code: ns.code,
                                           underlyingDomain: underlying?.domain, underlyingCode: underlying?.code)
        // Sooner than the 6 h interval, with backoff: 30 min, 2 h, then normal.
        downloadFailures += 1
        if let delay = UpdateRetryPolicy.downloadRetryDelay(afterFailures: downloadFailures) {
            recheck(updater, after: delay)
        }
    }

    /// One extra background check, never when the user turned automatic checks
    /// off (Sparkle does not enforce that on a direct call). If a session is
    /// already running Sparkle ignores it.
    private func recheck(_ updater: SPUUpdater, after delay: TimeInterval) {
        DispatchQueue.main.asyncAfter(deadline: .now() + delay) { [weak updater] in
            guard let updater, updater.automaticallyChecksForUpdates else { return }
            updater.checkForUpdatesInBackground()
        }
    }

    /// The re-check that reads the fallback feed after the site failed. When
    /// the failed check was an arm, this one is that arm's retry (#470): a
    /// plain check would find the update, defer it and spend the fallback, so
    /// nothing would arm while the site stays down.
    private func failoverRecheck(_ updater: SPUUpdater, after delay: TimeInterval) {
        DispatchQueue.main.asyncAfter(deadline: .now() + delay) { [weak updater] in
            guard let updater, updater.automaticallyChecksForUpdates else { return }
            let armed = MainActor.assumeIsolated { UpdateInstallScheduler.shared.armForFailover() }
            if !armed { updater.checkForUpdatesInBackground() }
        }
    }

    /// Set by `didFinishLoadingAppcast`, cleared before every check: what
    /// separates "the feed was unreachable" from "the archive download failed",
    /// which are both `SUDownloadError`.
    private var feedLoaded = false

    /// Failed downloads in a row; a download that gets to install ends the run.
    private var downloadFailures = 0

    func updater(_ updater: SPUUpdater, willInstallUpdate item: SUAppcastItem) {
        downloadFailures = 0
        let byPolicy = MainActor.assumeIsolated { UpdateInstallScheduler.shared.installingByPolicy }
        // `item` is the one being installed: after a failed delta Sparkle swaps
        // in the full-DMG item before this fires (`fallBackAndDownloadRegularUpdate`),
        // so a fallback reads `false` here, which is the point.
        UpdateOutcomeLog.record(byPolicy ? .idleInstall : .willInstall, version: item.displayVersionString,
                                delta: item.isDeltaUpdate)
        note(.prepared)
    }

    // Returning true keeps the automatic driver, and so Sparkle's session,
    // alive until the block runs: no check can resume this update or find
    // another behind it meanwhile (`UpdateInstallScheduler` has the source
    // walk-through). Sparkle still installs on quit if Pacer quits first.
    func updater(_ updater: SPUUpdater, willInstallUpdateOnQuit item: SUAppcastItem,
                 immediateInstallationBlock immediateInstallHandler: @escaping () -> Void) -> Bool {
        downloadFailures = 0
        let version = item.displayVersionString
        // This item is the one the automatic driver was handed; a later
        // `willInstallUpdate` carries the one actually installed and overwrites.
        let delta = item.isDeltaUpdate
        let held = MainActor.assumeIsolated {
            UpdateInstallScheduler.shared.hold(version: version, updater: updater, install: immediateInstallHandler)
        }
        if held { UpdateOutcomeLog.record(.readyToInstall, version: version, delta: delta) }
        note(.prepared)
        return held
    }

    func updaterWillRelaunchApplication(_ updater: SPUUpdater) {
        MainActor.assumeIsolated { UpdateInstallScheduler.shared.noteRelaunching() }
    }

    func updater(_ updater: SPUUpdater, didAbortWithError error: any Error) {
        MainActor.assumeIsolated { UpdateInstallScheduler.shared.release() }
        let ns = error as NSError
        // A deferred download ends its cycle through the error channel too;
        // it is no failure (the offer shows from the scheduler).
        note(.aborted(noUpdate: UpdateState.isQuietEnd(domain: ns.domain, code: ns.code)))
    }

    func updater(_ updater: SPUUpdater, didFinishUpdateCycleFor updateCheck: SPUUpdateCheck, error: (any Error)?) {
        // A held update's cycle only ends when its driver is gone, and the
        // block with it.
        MainActor.assumeIsolated { UpdateInstallScheduler.shared.release() }
        let ns = error as NSError?
        let deferred = ns.map { UpdateDeferral.isDeferral(domain: $0.domain, code: $0.code) } ?? false
        // How an arm ended, if one was under way (`UpdateSchedule.cycleEnded`).
        // A deferral ends none: it is how an update became available, already
        // handled in `shouldProceedWithUpdate`.
        if let end = UpdateSchedule.CycleEnd.classify(errorDomain: ns?.domain, code: ns?.code,
                                                      feedLoaded: feedLoaded) {
            MainActor.assumeIsolated { UpdateInstallScheduler.shared.cycleEnded(end) }
        }
        let underlying = ns?.userInfo[NSUnderlyingErrorKey] as? NSError
        // "Up to date" arrives as an error too; only a feed that could not be
        // reached counts (see `FeedFallback.appcastFailure`).
        let failure = ns.flatMap { FeedFallback.appcastFailure($0, feedLoaded: feedLoaded) }
        let wasFallback = feedChooser.usesFallback
        if case .report(let primary, let fallbackOK) = feedChooser.finished(failure: failure) {
            FeedFallback.report(feed: .appcast, failure: primary, fallbackOK: fallbackOK)
        }
        // The primary just failed: read the fallback soon, not in ~6 h.
        if !wasFallback, feedChooser.usesFallback { failoverRecheck(updater, after: FeedFallback.failoverRecheckDelay) }
        // A check that got through (an answer, even "up to date" or "later") ends the backoff.
        if ns == nil || deferred || (ns?.domain == "SUSparkleErrorDomain" && ns?.code == 1001) { downloadFailures = 0 }
        let failed = ns.map { !UpdateState.isQuietEnd(domain: $0.domain, code: $0.code) } ?? false
        note(.cycleFinished(failed: failed))
        // Recorded as `available` when it was deferred, never as an error.
        guard let ns, !deferred else { return }
        // Domain and code only (and the underlying error's): never the description.
        UpdateOutcomeLog.recordEndOfCycle(domain: ns.domain, code: ns.code,
                                          underlyingDomain: underlying?.domain,
                                          underlyingCode: underlying?.code)
    }

    fileprivate func note(_ event: UpdateState.Event) {
        MainActor.assumeIsolated { UpdateStatus.shared.note(event) }
    }
}

/// Controls the version text Sparkle prints in its standard update
/// dialogs ("…is now available—you have…", "…is currently the newest
/// version available").
///
/// Sparkle's default `SUVersionDisplay` disambiguates two builds that
/// share a `CFBundleShortVersionString` by appending the differing
/// `CFBundleVersion` in parentheses — which, because Pacer's build
/// number is a unix timestamp, surfaced as e.g. "Pacer 0.1.1
/// (1780503333)". (It only appears when the marketing versions collide,
/// i.e. a dev build checking against a same-version release; a normal
/// 0.1.1 → 0.2.0 update never triggers it. But it's ugly when it shows.)
///
/// Returning the marketing version unchanged from
/// `formatBundleDisplayVersion(…)` suppresses the appended build number;
/// leaving the update-side formatter unimplemented makes Sparkle fall
/// back to the appcast's plain `sparkle:shortVersionString` there too.
/// This mirrors the About window, which also shows only the marketing
/// version (with the build on hover).
private final class PacerUserDriverDelegate: NSObject, SPUStandardUserDriverDelegate, SUVersionDisplay {
    func standardUserDriverRequestsVersionDisplayer() -> (any SUVersionDisplay)? {
        self
    }

    // Required by SUVersionDisplay. Used for the "…is now available—you
    // have…" alert. Return the update's marketing version and leave the
    // bundle's display version (passed in) untouched — so neither side
    // gets the build number appended.
    func formatUpdateVersion(
        fromUpdate update: SUAppcastItem,
        andBundleDisplayVersion inOutBundleDisplayVersion: AutoreleasingUnsafeMutablePointer<NSString>,
        withBundleVersion bundleVersion: String
    ) -> String {
        update.displayVersionString
    }

    // Optional. Used for the "…is currently the newest version available"
    // (no-update) message. Return the marketing version unchanged.
    func formatBundleDisplayVersion(
        _ bundleDisplayVersion: String,
        withBundleVersion bundleVersion: String,
        matchingUpdate: SUAppcastItem?
    ) -> String {
        bundleDisplayVersion
    }
}

#if DEBUG
/// Vetoes Sparkle's *automatic* update checks in local Debug builds.
///
/// A dev build's `CFBundleVersion` is stamped with its build timestamp
/// (see bin/dev-install.sh), which keeps a *fresh* build at or above the
/// latest release — but a dev build left running while a newer release
/// ships would still see that release as "newer" on the next scheduled
/// check and offer to install it, silently replacing the locally-built
/// app with the public DMG. Blocking only the background check closes
/// that footgun while leaving the user-initiated "Check for Updates…"
/// item fully functional, so the flow can still be exercised on purpose.
///
/// This denies at runtime rather than flipping `automaticallyChecksForUpdates`,
/// which would persist into the `SUEnableAutomaticChecks` user default and
/// leak into a release build sharing the same bundle identifier.
///
/// Compiled out of Release builds entirely.
private final class DevBuildUpdaterDelegate: PacerUpdaterDelegate {
    override func updater(_ updater: SPUUpdater, mayPerform updateCheck: SPUUpdateCheck) throws {
        // `.updatesInBackground` is the launch/scheduled check;
        // `.updates` is the user clicking "Check for Updates…".
        if updateCheck == .updatesInBackground {
            throw NSError(
                domain: "com.ericandrechek.pacer",
                code: 1,
                userInfo: [NSLocalizedDescriptionKey: "Automatic update checks are disabled in Debug builds."]
            )
        }
        // A check that goes ahead shows as one (`UpdateStatus`).
        try super.updater(updater, mayPerform: updateCheck)
    }
}
#endif

/// The Check-for-Updates menu item (`.menu`) and the About window's link
/// (`.single`): the controls, or the one line that says why there are none.
struct CheckForUpdatesView: View {
    enum Style { case single, menu }

    let updater: PacerUpdater
    var style: Style = .single

    var body: some View {
        switch updater.state {
        case .on(let controller):
            UpdateControls(updater: controller.updater, style: style)
        case .deciding:
            Button(UpdateCopy.checkForUpdates) {}.disabled(true)
        case .off:
            switch style {
            // A disabled item, how a menu states a fact.
            case .menu: Button(UpdateCopy.sourceBuild) {}.disabled(true)
            case .single: Text(UpdateCopy.sourceBuild).foregroundStyle(.secondary)
            }
        }
    }
}

/// SwiftUI bridge for a running updater. Watches its
/// `canCheckForUpdates` (true except during an active check)
/// and disables the menu item accordingly. Sparkle's recommended
/// SwiftUI integration shape.
///
/// While an update is offered (pending since #470, or downloaded and waiting
/// for a quiet moment, `UpdateInstallScheduler`), "Update to 0.9.5 — Restart",
/// the status menu's words (`UpdateCopy`), installs it. The app menu (`.menu`)
/// shows that item above "Check for Updates…" and keeps the check, which runs
/// Sparkle's own dialog whenever no session is open (a held update keeps one
/// open, so it is greyed out then). The About window's single link (`.single`)
/// turns into the install while there is one to offer.
private struct UpdateControls: View {
    @ObservedObject private var checker: UpdaterChecker
    private let style: CheckForUpdatesView.Style

    init(updater: SPUUpdater, style: CheckForUpdatesView.Style) {
        self.checker = UpdaterChecker(updater: updater)
        self.style = style
    }

    var body: some View {
        // Read here, in this body, so the titles follow the schedule.
        let state = UpdateStatus.shared.state
        let offered = state.readyVersion
        switch style {
        case .menu:
            if let offered {
                Button(UpdateCopy.menuInstall(offered)) { install() }
                    .disabled(state.isInstalling)
            }
            Button(UpdateCopy.checkForUpdates) { checker.updater.checkForUpdates() }
                .disabled(!checker.canCheckForUpdates)
        case .single:
            Button(offered.map(UpdateCopy.menuInstall) ?? UpdateCopy.checkForUpdates) {
                // Decided at the click, not from the render: the hold can end
                // between the two.
                if UpdateInstallScheduler.shared.offeredVersion != nil {
                    install()
                } else {
                    checker.updater.checkForUpdates()
                }
            }
            .disabled(state.isInstalling || (offered == nil && !checker.canCheckForUpdates))
        }
    }

    private func install() {
        UpdateStatus.shared.installNow()
    }
}

/// Tiny KVO-to-@Published adapter so the menu item state tracks the
/// updater. Sparkle exposes `canCheckForUpdates` as a KVO-observable
/// property; the @Published mirror is what SwiftUI redraws against.
@MainActor
private final class UpdaterChecker: ObservableObject {
    let updater: SPUUpdater
    @Published var canCheckForUpdates: Bool

    private var observation: NSKeyValueObservation?

    init(updater: SPUUpdater) {
        self.updater = updater
        self.canCheckForUpdates = updater.canCheckForUpdates
        self.observation = updater.observe(\.canCheckForUpdates, options: [.new]) { [weak self] _, change in
            guard let newValue = change.newValue else { return }
            Task { @MainActor in
                self?.canCheckForUpdates = newValue
            }
        }
    }
}
