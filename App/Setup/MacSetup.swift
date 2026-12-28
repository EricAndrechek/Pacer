import AppKit
import PacerClient
import PacerCore
import PacerFeed
import UserNotifications

/// What setting up does on this Mac, and what it knows of it.
enum MacSetup {
    static let program = PacerProgram(file: Bundle.main.bundleURL.appending(path: BackgroundAgent.programPath))

    /// Never in a diagnostic run, which is beside the Pacer that somebody uses.
    static var tools: SetupTools {
        precondition(!LaunchMode.isDiagnosticRun)
        return SetupTools(
            background: { await Engine.agent.status().registration },
            countInBackground: { wanted in
                PacerPreferences.store.set(wanted, forKey: PacerPreferenceKeys.keepCounting)
                return await Engine.keepCounting().registration
            },
            noticePermission: { await Notices.permission() },
            askForNotices: { await Notices.ask() },
            command: {
                await Task.detached { [link = CommandLink.ofTheApp()] in (link.state(), link.needsPassword) }.value
            },
            addCommand: { wanted in try await PacerCommand.put(wanted) },
            look: { try await program.lookAtSetup(for: $0) },
            setUp: { try await program.setUp($0) },
            shellTelemetry: shellTelemetry)
    }

    /// For the switches in Settings. Nothing of it is called in a diagnostic run (`ClaudeCodeCard`).
    static var claudeCode: ClaudeCodeTools {
        ClaudeCodeTools(
            look: { try await program.lookAtSetup(for: $0) },
            setUp: { try await program.setUp($0) },
            shellTelemetry: shellTelemetry,
            before: { await Task.detached { [old = OldSkill()] in (old.hasCopy, old.hasPlugin) }.value })
    }

    /// Off the main thread, as it reads files.
    @Sendable private static func shellTelemetry() async -> ShellStartup.Telemetry? {
        await Task.detached { ShellStartup().telemetry }.value
    }

    /// The switch of 0.9, which is still in the app's defaults.
    @Sendable private static func hadAlerts() -> Bool {
        PacerPreferences.store.object(forKey: "pacer.notifications.enabled") as? Bool ?? false
    }

    /// What the switches are at the first time: what somebody had in 0.9, or what most want.
    static func firstChoices() async -> SetupChoices {
        await Task.detached {
            let link = CommandLink.ofTheApp()
            let state = link.state()
            guard OldHistory.ofThisMac?.isThere == true else {
                return SetupChoices.first(command: state, needsPassword: link.needsPassword)
            }
            return SetupChoices.after09(
                notices: hadAlerts(),
                command: state.isThere,
                agents: OldSkill().isThere)
        }.value
    }

    /// At each launch, for an app that was moved or is another one now: what leads to its program
    /// leads to this one, and an old copy of the skill says what this one does. Off the main thread.
    static func follow() {
        let steps: [(String, () throws -> Void)] = [
            ("the link to the program", { try ProgramLink.ofTheApp().keep() }),
            ("Homebrew's link", { try CommandLink.ofTheApp().mendHomebrews() }),
            ("the command of 0.9's skill, which is the gate now", { try OldSkill().follow(Bundle.main.bundleURL.appending(path: BackgroundAgent.gatePath)) }),
            ("the text of 0.9's skill", { try SkillCopy.ofTheApp()?.renew() }),
        ]
        for (what, follow) in steps {
            do { try follow() } catch let error as NSError {
                Log.write("Setup", "\(what) is still that of another app: \(error.domain) \(error.code)")
            }
        }
    }

    /// Follows what is read in, from the launch on.
    @MainActor static let intake = HistoryIntake(
        client: CoreFeed.shared.client,
        // Also after "Not Now": it is Pacer's own history, and without it one would think it lost.
        // Not before an answer, as that window says what happens first.
        hasOld: { SetupState.now() != .due && OldHistory.ofThisMac?.isThere == true },
        hadAlerts: hadAlerts,
        takeInOld: {
            Log.write("Setup", "taking in what an older Pacer kept")
            let ended = try await program.run(["import", "mac-store"])
            Log.write("Setup", "that ended with \(ended.code)")
            // 3 is that something is missing. The daemon says so, as it says what.
            guard [0, 3].contains(ended.code) else { throw PacerProgramError.failed(ended.errors) }
        })
}

/// The `pacer` in a terminal, put there and taken away.
enum PacerCommand {
    static func put(_ wanted: Bool) async throws {
        try await Task.detached {
            let link = CommandLink.ofTheApp()
            let folder = link.folderWords
            let verb = wanted ? "add" : "remove"
            let asRoot: (String) throws -> Void = { line in
                switch AdminShell.run(line, prompt: "Pacer wants to \(verb) the pacer command in \(folder).") {
                case .succeeded: break
                case .cancelled: throw SetupTrouble(wanted ? "It needs your password once." : "It stays, without your password.")
                case .failed(let why): throw SetupTrouble(why)
                }
            }
            try wanted ? link.add(asRoot: asRoot) : link.remove(asRoot: asRoot)
        }.value
    }
}

/// Whether macOS lets Pacer show a notice. The app asks, as macOS shows the app's name and icon for
/// it; the daemon is signed as a part of the app and shows them (docs/research/macos-background-agent.md).
enum Notices {
    /// Whether macOS shows it. The same app posts the real ones, from the engine.
    static func sendTest() async throws -> Bool {
        guard await ask() == .allowed else { return false }
        let notice = UNMutableNotificationContent()
        notice.title = "Pacer test notification"
        notice.body = "Notifications are working. Real warnings fire when a window crosses your threshold."
        notice.sound = .default
        // Never breaks through Focus, like every alert of Pacer's (owner, 2026-10-29).
        notice.interruptionLevel = .active
        let id = "pacer.test.\(Int(Date().timeIntervalSince1970))"
        try await UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: id, content: notice, trigger: nil))
        return true
    }

    static func permission() async -> NoticePermission {
        let settings = await UNUserNotificationCenter.current().notificationSettings()
        return switch settings.authorizationStatus {
        case .notDetermined: .notAsked
        case .denied: .refused
        default: .allowed
        }
    }

    /// macOS asks once ever. After that the answer is in System Settings.
    static func ask() async -> NoticePermission {
        let now = await permission()
        guard now == .notAsked else { return now }
        _ = try? await UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound])
        return await permission()
    }

    @MainActor static func openSystemSettings() {
        let id = Bundle.main.bundleIdentifier ?? ""
        let address = "x-apple.systempreferences:com.apple.Notifications-Settings.extension?id=" + id
        if let url = URL(string: address) { NSWorkspace.shared.open(url) }
    }
}
