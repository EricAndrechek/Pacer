import Foundation
import PacerClient
import PacerFeed
import SwiftUI

/// The window that sets Pacer up and the banner of the dashboard, in every state, for pictures.
/// Nothing of this Mac is asked for them, and nothing is done.
struct SetupRender: View {
    struct Case {
        let name: String
        var scheme = ColorScheme.dark
        var width: CGFloat = 500
        let view: SetupRender
    }

    private enum Shown {
        case screen(SetupScreen)
        case changes(SetupChanges)
        case banner(Welcome)
    }

    private let shown: Shown

    var body: some View {
        switch shown {
        case .screen(let screen):
            // Its title bar is empty and transparent: the same gap.
            SetupView(screen: screen, isReady: true, changes: nil, actions: .init(
                choose: { _, _ in }, press: { _ in }, setUp: {}, notNow: {}, openPacer: {}))
                .padding(.top, 28)
                .background(SetupView.surface)
        case .changes(let changes):
            SetupChangesView(changes: changes).background(Color(nsColor: .windowBackgroundColor))
        case .banner(let welcome):
            WelcomeBanner(welcome: welcome).padding(20).background(Color(nsColor: .windowBackgroundColor))
        }
    }

    static var states: [Case] {
        let progress = HistoryProgress(text: "Reading your history: 612 of 1,480 files", share: 0.41)
        var before = SetupFound()
        (before.background, before.notices, before.command) = (.off, .notAsked, .off)
        before.program = answer(limits: false)
        var during = before
        (during.background, during.program) = (.on, answer(limits: true))
        var after = during
        (after.notices, after.command) = (.refused, .on)
        var all = after
        all.notices = .allowed
        var trouble = after
        (trouble.background, trouble.command) = (.needsApproval, .off)
        trouble.program = answer(limits: false, byHand: true)
        var leftOut = all
        leftOut.program = answer(limits: true, requests: #"{"on":false,"why":"other","name":"OTEL_LOGS_EXPORTER","path":"~/.claude/settings.json"}"#)
        let failed = [SetupPart.command: "It needs your password once."]

        func screen(_ name: String, _ scheme: ColorScheme, _ screen: SetupScreen) -> Case {
            Case(name: name, scheme: scheme, view: Self(shown: .screen(screen)))
        }
        func banner(_ name: String, _ welcome: Welcome?) -> [Case] {
            [.dark, .light].compactMap { scheme in
                welcome.map {
                    Case(name: name + (scheme == .light ? "-light" : ""), scheme: scheme, width: 900, view: Self(shown: .banner($0)))
                }
            }
        }
        let choosing = SetupScreen(stage: .choosing, choices: .usual, found: before)
        let done = SetupScreen(stage: .done, choices: .usual, found: after, progress: progress)
        let copying = HistoryProgress(text: "Copying your requests… 42%", share: 0.42)
        let meanwhile = SetupScreen(stage: .done, choices: .usual, found: all, progress: copying)
        // The two first positions of the command's switch: where a password is asked for, on macOS 27,
        // and where none is.
        var free = before
        free.commandNeedsPassword = false
        func first(_ found: SetupFound) -> SetupScreen {
            let choices = SetupChoices.first(command: .off, needsPassword: found.commandNeedsPassword, distrusts: true)
            return SetupScreen(stage: .choosing, choices: choices, found: found)
        }
        var elsewhere = before
        elsewhere.command = .taken(path: "/usr/local/bin/pacer")
        return [
            screen("choosing", .dark, choosing), screen("choosing-light", .light, choosing),
            screen("first-password", .dark, first(before)), screen("first-password-light", .light, first(before)),
            screen("first-free", .dark, first(free)), screen("first-free-light", .light, first(free)),
            screen("agents", .light, SetupScreen(stage: .choosing, choices: .init([.agents]), found: elsewhere)),
            screen("working", .light, SetupScreen(stage: .working(.notices), choices: .usual, found: during, progress: progress)),
            screen("done", .dark, done), screen("done-light", .light, done),
            screen("meanwhile", .dark, meanwhile), screen("meanwhile-light", .light, meanwhile),
            screen("all", .light, SetupScreen(stage: .done, choices: .usual, found: all)),
            screen("trouble", .light, SetupScreen(stage: .done, choices: .usual, found: trouble, failed: failed)),
            screen("left-out", .dark, SetupScreen(stage: .done, choices: .usual, found: leftOut)),
            screen("left-out-light", .light, SetupScreen(stage: .done, choices: .usual, found: leftOut)),
            Case(name: "changes", width: 420, view: Self(shown: .changes(SetupChanges(answer(limits: false))))),
            Case(name: "changes-light", scheme: .light, width: 420,
                 view: Self(shown: .changes(SetupChanges(answer(limits: false, byHand: true))))),
        ] + banner("banner-due", Welcome(setup: .due, progress: nil, hasData: true))
            + banner("banner", Welcome(setup: .later, progress: nil, hasData: true))
            + banner("banner-reading", Welcome(setup: .done, progress: progress, hasData: true))
            + banner("banner-empty", Welcome(setup: .done, progress: nil, hasData: false))
    }

    /// As the program in the app says it.
    private static func answer(limits: Bool, byHand: Bool = false, requests: String? = nil) -> SetupAnswer {
        let step = #"'~/Library/Application Support/Pacer/bin/pacer-statusline' "#
        var adds = [
            #"\"enabledPlugins\": { \"pacer-readings@pacer-local\": true }"#,
            #"\"extraKnownMarketplaces\": { \"pacer-local\": { \"source\": { \"source\": \"directory\", \"path\": \"~/Library/Application Support/Pacer/plugins\" } } }"#,
        ]
        let telling = [
            #"\"CLAUDE_CODE_ENABLE_TELEMETRY\": \"1\""#, #"\"OTEL_LOGS_EXPORTER\": \"otlp\""#,
            #"\"OTEL_METRICS_EXPORTER\": \"none\""#, #"\"OTEL_EXPORTER_OTLP_LOGS_PROTOCOL\": \"http/json\""#,
            #"\"OTEL_EXPORTER_OTLP_LOGS_ENDPOINT\": \"http://127.0.0.1:7225/v1/logs\""#,
            #"\"OTEL_EXPORTER_OTLP_LOGS_COMPRESSION\": \"none\""#,
            #"\"OTEL_EXPORTER_OTLP_LOGS_TIMEOUT\": \"250\""#, #"\"OTEL_LOGS_EXPORT_INTERVAL\": \"1000\""#,
        ].joined(separator: #",\n  "#)
        let path = #""path":"~/.claude/settings.json""#
        adds.append(#"\"env\": {\n  \#(telling)\n}"#)
        let change = #"{\#(path),"adds":["\#(adds.joined(separator: #"",""#))"],"removes":[],"inFront":"\#(step)"}"#
        let left = #"{\#(path),"why":"it is not JSON that Pacer can read","adds":"\#(adds[0])"}"#
        let text = #"""
            {"limits":{"on":\#(limits)},"agents":{"on":false},"requests":\#(requests ?? #"{"on":\#(limits)}"#),
             "changes":[\#(limits || byHand ? "" : change)],"byHand":[\#(byHand ? left : "")]}
            """#
        do { return try JSONDecoder().decode(SetupAnswer.self, from: Data(text.utf8)) } catch { fatalError("\(error)") }
    }
}
