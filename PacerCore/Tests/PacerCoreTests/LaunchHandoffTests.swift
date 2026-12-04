import Foundation
import Testing
@testable import PacerCore

// A diagnostic run that an open reaches hands it on (`LaunchHandoff`). On
// 2026-12-04 a render took the owner's Raycast and Dock opens and showed
// nothing for a minute. These pin which events count as the user's open, that
// one click is one hand-off, and where it goes: the running Pacer, a new one,
// or (for a run that needs Pacer closed) a new one when the run ends.

@Suite("Launch hand-off")
struct LaunchHandoffTests {

    private static let t0 = Date(timeIntervalSince1970: 1_000_000)
    private static let installed = URL(fileURLWithPath: "/Applications/Pacer.app")
    private static let buildFolder = URL(fileURLWithPath: "/tmp/build/Pacer.app")
    private static let tap = URL(string: "pacer://widget/today?family=small")!

    // MARK: Batching: which events are a user's open

    @Test("a Dock click (reopen, then activation) is one request that brings the app forward")
    func dockClick() {
        var batch = LaunchHandoffBatch(activationsComeFromUser: true)
        #expect(batch.note(.reopen, at: Self.t0) == .startBatch)
        #expect(batch.note(.activated, at: Self.t0 + 0.05) == .joinedBatch)
        #expect(batch.close(at: Self.t0 + 0.25, frontmostIsSelf: false)
                == LaunchHandoff.Request(activate: true))
        #expect(batch.close(at: Self.t0 + 0.3, frontmostIsSelf: false) == nil)
    }

    @Test("a reopen with no activation (`open -g`) asks for the background")
    func backgroundOpen() {
        var batch = LaunchHandoffBatch(activationsComeFromUser: true)
        #expect(batch.note(.reopen, at: Self.t0) == .startBatch)
        #expect(batch.close(at: Self.t0 + 0.25, frontmostIsSelf: false)
                == LaunchHandoff.Request(activate: false))
    }

    @Test("Launch Services putting this process in front counts as asking to activate")
    func frontmost() {
        var batch = LaunchHandoffBatch(activationsComeFromUser: false)
        _ = batch.note(.reopen, at: Self.t0)
        #expect(batch.close(at: Self.t0 + 0.25, frontmostIsSelf: true)
                == LaunchHandoff.Request(activate: true))
    }

    @Test("an activation alone is an open only in a process that cannot activate itself")
    func activationAlone() {
        var prohibited = LaunchHandoffBatch(activationsComeFromUser: true)
        #expect(prohibited.note(.activated, at: Self.t0) == .startBatch)
        #expect(prohibited.close(at: Self.t0 + 0.25, frontmostIsSelf: false)?.activate == true)

        var accessory = LaunchHandoffBatch(activationsComeFromUser: false)
        #expect(accessory.note(.activated, at: Self.t0) == .ignored(.activationNotFromUser))
        #expect(!accessory.isOpen)
        // …but an activation that comes with a reopen is that open's.
        #expect(accessory.note(.reopen, at: Self.t0 + 1) == .startBatch)
        #expect(accessory.note(.activated, at: Self.t0 + 1.1) == .joinedBatch)
        #expect(accessory.close(at: Self.t0 + 1.25, frontmostIsSelf: false)?.activate == true)
    }

    @Test("URLs opened in one action travel together")
    func urls() {
        var batch = LaunchHandoffBatch(activationsComeFromUser: true)
        #expect(batch.note(.activated, at: Self.t0) == .startBatch)
        #expect(batch.note(.open([Self.tap]), at: Self.t0 + 0.1) == .joinedBatch)
        #expect(batch.close(at: Self.t0 + 0.25, frontmostIsSelf: false)
                == LaunchHandoff.Request(urls: [Self.tap], activate: true))
    }

    @Test("events just after a hand-off are dropped, then a new click is handled")
    func coolDown() {
        var batch = LaunchHandoffBatch(activationsComeFromUser: true)
        _ = batch.note(.reopen, at: Self.t0)
        _ = batch.close(at: Self.t0 + 0.25, frontmostIsSelf: true)
        // The app's own reopen bouncing back here, or an impatient second click.
        #expect(batch.note(.reopen, at: Self.t0 + 1) == .ignored(.coolingDown))
        #expect(batch.note(.activated, at: Self.t0 + 2.2) == .ignored(.coolingDown))
        #expect(batch.note(.reopen, at: Self.t0 + 0.25 + LaunchHandoffBatch.coolDown) == .startBatch)
    }

    // MARK: Deciding where it goes

    @Test("a running Pacer is shown; with none, a new one is started")
    func decision() {
        let request = LaunchHandoff.Request(activate: true)
        #expect(LaunchHandoff.action(for: request, realInstance: 4242, app: Self.installed, runsBesideTheApp: true)
                == .showRunning(pid: 4242, request))
        #expect(LaunchHandoff.action(for: request, realInstance: nil, app: Self.installed, runsBesideTheApp: true)
                == .launchNew(app: Self.installed, request))
        // A run that needs Pacer closed starts it on its way out instead.
        #expect(LaunchHandoff.action(for: request, realInstance: nil, app: Self.installed, runsBesideTheApp: false)
                == .launchAtExit(app: Self.installed, request))
        #expect(LaunchHandoff.action(for: request, realInstance: 4242, app: Self.installed, runsBesideTheApp: false)
                == .showRunning(pid: 4242, request))
    }

    @Test("the user's Pacer is the recorded lock holder, only while it is a running Pacer and not this process")
    func realInstance() {
        #expect(LaunchHandoff.realInstance(recorded: nil, own: 1, isRunningPacer: { _ in true }) == nil)
        #expect(LaunchHandoff.realInstance(recorded: 1, own: 1, isRunningPacer: { _ in true }) == nil)
        #expect(LaunchHandoff.realInstance(recorded: 4242, own: 1, isRunningPacer: { _ in false }) == nil)
        #expect(LaunchHandoff.realInstance(recorded: 4242, own: 1, isRunningPacer: { $0 == 4242 }) == 4242)
    }

    @Test("a new instance comes from the installed app, not a build folder")
    func appToLaunch() {
        #expect(LaunchHandoff.appToLaunch(own: Self.buildFolder, installed: Self.installed) == Self.installed)
        #expect(LaunchHandoff.appToLaunch(own: Self.buildFolder, installed: nil) == Self.buildFolder)
    }

    @Test("modes that need Pacer closed do not run beside it")
    func besideTheApp() {
        #expect(LaunchMode.runBesideTheApp([.liveRender, .screenshot]))
        #expect(LaunchMode.runBesideTheApp([.coldStartProbe]))
        #expect(LaunchMode.runBesideTheApp([.tooltipSelfTest, .screenshot]))
        #expect(!LaunchMode.runBesideTheApp([.archiveBackfill]))
        #expect(!LaunchMode.runBesideTheApp([.archiveRoundTrip]))
        #expect(!LaunchMode.runBesideTheApp([.accountAssign]))
    }

    // MARK: The coordinator, against a recording workspace

    @MainActor
    final class RecordingWorkspace: LaunchHandoffWorkspace {
        enum Call: Equatable {
            case show(pid: Int32, LaunchHandoff.Request)
            case launch(app: URL, LaunchHandoff.Request)
        }
        let ownPID: Int32 = 1
        let ownApp = LaunchHandoffTests.buildFolder
        var recorded: Int32?
        var running: Set<Int32> = []
        var installed: URL? = LaunchHandoffTests.installed
        var front = false
        var calls: [Call] = []
        var scheduled = 0

        func recordedRealInstance() -> Int32? { recorded }
        func isRunningPacer(_ pid: Int32) -> Bool { running.contains(pid) }
        func installedApp() -> URL? { installed }
        func frontmostIsSelf() -> Bool { front }
        func showRunning(pid: Int32, _ request: LaunchHandoff.Request) { calls.append(.show(pid: pid, request)) }
        func launchNew(app: URL, _ request: LaunchHandoff.Request) async { calls.append(.launch(app: app, request)) }
        func schedule(after delay: Duration, _ work: @escaping @MainActor () -> Void) { scheduled += 1 }
        func log(_ line: String) {}
    }

    @Test("a click while the user's Pacer runs asks it to show itself, once")
    @MainActor
    func coordinatorShowsRunning() async {
        let workspace = RecordingWorkspace()
        workspace.recorded = 4242
        workspace.running = [4242]
        var clock = Self.t0
        let coordinator = LaunchHandoffCoordinator(workspace: workspace, activationsComeFromUser: true,
                                                   runsBesideTheApp: true, now: { clock })
        coordinator.handle(.reopen)
        coordinator.handle(.activated)
        #expect(workspace.scheduled == 1)
        clock += 0.25
        await coordinator.flush()
        #expect(workspace.calls == [.show(pid: 4242, .init(activate: true))])
        #expect(await coordinator.flush() == nil)
    }

    @Test("a click with no Pacer running starts the installed one")
    @MainActor
    func coordinatorLaunches() async {
        let workspace = RecordingWorkspace()
        // A pid left by a Pacer that has ended.
        workspace.recorded = 4242
        workspace.front = true
        var clock = Self.t0
        let coordinator = LaunchHandoffCoordinator(workspace: workspace, activationsComeFromUser: true,
                                                   runsBesideTheApp: true, now: { clock })
        coordinator.handle(.open([Self.tap]))
        clock += 0.25
        let action = await coordinator.flush()
        let request = LaunchHandoff.Request(urls: [Self.tap], activate: true)
        #expect(action == .launchNew(app: Self.installed, request))
        #expect(workspace.calls == [.launch(app: Self.installed, request)])
    }

    @Test("a run that needs Pacer closed starts it when the run ends")
    @MainActor
    func coordinatorHoldsForExit() async {
        let workspace = RecordingWorkspace()
        var clock = Self.t0
        let coordinator = LaunchHandoffCoordinator(workspace: workspace, activationsComeFromUser: false,
                                                   runsBesideTheApp: false, now: { clock })
        coordinator.handle(.reopen)
        clock += 0.25
        await coordinator.flush()
        #expect(workspace.calls.isEmpty)
        // A second click after the cool-down asks for the front: the held
        // request takes the stronger of the two.
        clock += LaunchHandoffBatch.coolDown
        workspace.front = true
        coordinator.handle(.reopen)
        clock += 0.25
        await coordinator.flush()
        #expect(workspace.calls.isEmpty)
        await coordinator.finishBeforeExit()
        #expect(workspace.calls == [.launch(app: Self.installed, .init(activate: true))])
        await coordinator.finishBeforeExit()
        #expect(workspace.calls.count == 1)
    }

    @Test("a held request goes to a Pacer that started meanwhile, not to a second one")
    @MainActor
    func heldRequestFindsRunning() async {
        let workspace = RecordingWorkspace()
        var clock = Self.t0
        let coordinator = LaunchHandoffCoordinator(workspace: workspace, activationsComeFromUser: true,
                                                   runsBesideTheApp: false, now: { clock })
        coordinator.handle(.activated)
        clock += 0.25
        await coordinator.flush()
        workspace.recorded = 4242
        workspace.running = [4242]
        await coordinator.finishBeforeExit()
        #expect(workspace.calls == [.show(pid: 4242, .init(activate: true))])
    }

    @Test("nothing reaches the workspace for an activation the user did not ask for")
    @MainActor
    func coordinatorIgnoresSelfActivation() async {
        let workspace = RecordingWorkspace()
        let coordinator = LaunchHandoffCoordinator(workspace: workspace, activationsComeFromUser: false,
                                                   runsBesideTheApp: true, now: { Self.t0 })
        coordinator.handle(.activated)
        #expect(workspace.scheduled == 0)
        #expect(await coordinator.flush() == nil)
        #expect(workspace.calls.isEmpty)
    }
}
