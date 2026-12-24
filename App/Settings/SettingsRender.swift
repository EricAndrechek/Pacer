import Foundation
import PacerClient
import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// The cards of Settings that say how this Mac is, with something made up in its place, for
/// pictures.
struct SettingsRender: View {
    struct Case {
        let name: String
        var width: CGFloat = 720
        let scheme: ColorScheme
        let view: SettingsRender
    }

    private enum Shown {
        case thisMac
        case claudeCode(ClaudeCodeLines)
        case question(SetupChanges, yes: String?, isNew: Bool)
        case tokens(TokensCard.Sample)
        case login(Accounts)
        case loginAlert(SaidSettings)
    }

    private let shown: Shown

    static var states: [Case] {
        func both(_ name: String, width: CGFloat = 720, _ shown: Shown) -> [Case] {
            [Case(name: name, width: width, scheme: .dark, view: Self(shown: shown)),
             Case(name: name + "-light", width: width, scheme: .light, view: Self(shown: shown))]
        }
        return both("this-mac", .thisMac)
            + tokens.flatMap { both("tokens-" + $0.name, .tokens($0.sample)) }
            + claudeCode.flatMap { both("claude-" + $0.name, .claudeCode($0.lines)) }
            + questions.flatMap { both("claude-asks-" + $0.name, width: 420, .question($0.changes, yes: $0.yes, isNew: $0.isNew)) }
            + logins.flatMap { both("login-" + $0.name, .login($0.accounts)) }
            + loginAlerts.flatMap { both("alert-login-" + $0.name, .loginAlert($0.settings)) }
    }

    var body: some View {
        switch shown {
        case .thisMac:
            VStack(alignment: .leading, spacing: 16) {
                SourcesCard(sample: Self.sources)
                StorageCard(sample: Self.store)
                CommandLineCard(sample: .on)
            }
            .padding(20)
            .background(Color(nsColor: .windowBackgroundColor))
        case .claudeCode(let lines):
            ClaudeCodeCard(sample: lines).padding(20).background(Color(nsColor: .windowBackgroundColor))
        case .question(let changes, let yes, let isNew):
            ClaudeCodeQuestion(changes: changes, yes: yes, isNew: isNew).background(Color(nsColor: .windowBackgroundColor))
        case .tokens(let sample):
            TokensCard(sample: sample).padding(20).background(Color(nsColor: .windowBackgroundColor))
        case .login(let accounts):
            // Where each of the three screens says it: the pace card's account lines, Settings and
            // the menu, which says it only within the day.
            let now = PacerClock.now
            VStack(alignment: .leading, spacing: 16) {
                PacerCard("Rate-limit pace") {
                    VStack(alignment: .leading, spacing: 10) {
                        ForEach(accounts.accounts) { account in
                            PaceAccountHeader(account: .init(header: account), used: "413,848 turns")
                        }
                    }
                }
                AccountsCard(sample: AccountSettings(accounts: accounts, settings: Self.made(#"{"revision":1,"settings":[]}"#)))
                MenuBlocksPicture(blocks: accounts.accounts.map { MenuBlock($0, windows: Self.windows(now)) }, now: now)
                    .background(Color(nsColor: .windowBackgroundColor))
                    .clipShape(.rect(cornerRadius: 10, style: .continuous))
                    .overlay {
                        RoundedRectangle(cornerRadius: 10, style: .continuous)
                            .strokeBorder(Color.primary.opacity(0.1), lineWidth: 1)
                    }
            }
            .padding(20)
            .background(Color(nsColor: .windowBackgroundColor))
        case .loginAlert(let settings):
            LoginAlertCard(settings: settings, edits: .ofTheApp())
                .padding(20)
                .background(Color(nsColor: .windowBackgroundColor))
        }
    }

    // MARK: - Logins that end

    /// The switch of the notices of logins, on (as where nothing was said) and off.
    private static var loginAlerts: [(name: String, settings: SaidSettings)] {
        func said(_ on: Bool) -> SaidSettings {
            made(#"{"revision":1,"settings":[{"name":"alert.login","here":false,"value":{"on":\#(on)}}]}"#)
        }
        return [("on", said(true)), ("off", said(false))]
    }

    /// Acme's login ends in two days (claude-swap's account 1), in five hours (Claude Code's), it
    /// is signed out, or nothing is near. Globex's ends in three weeks, which nothing says.
    private static var logins: [(name: String, accounts: Accounts)] {
        let now = PacerClock.now
        let iso = ISO8601DateFormatter()
        func account(_ id: String, _ name: String, active: Bool, endsIn hours: Double, renew: String,
                     signedOut: Bool = false) -> String {
            #"""
            {"id":"\#(id)","label":"\#(name)","displayName":"\#(name)","isActive":\#(active),"unattributed":false,
             "plan":"Max 20x","limits":{"fiveHourPercent":34,"sevenDayPercent":61},
             "loginEndsAt":"\#(iso.string(from: now.addingTimeInterval(hours * 3600)))","renewWith":\#(renew),
             "signedOut":\#(signedOut)}
            """#
        }
        let swap = #"{"kind":"claude-swap","slot":1}"#
        let code = #"{"kind":"claude-code"}"#
        let globex = account("bbbbbbbb-2222-4222-8222-0000000000b2", "Globex", active: false, endsIn: 21 * 24,
                             renew: #"{"kind":"claude-swap","slot":2}"#)
        func accounts(_ acme: String) -> Accounts {
            made(#"{"generatedAt":"\#(iso.string(from: now))","activeAccountId":"aaaaaaaa-1111-4111-8111-0000000000a1","accounts":[\#(acme),\#(globex)]}"#)
        }
        let acme = "aaaaaaaa-1111-4111-8111-0000000000a1"
        return [
            ("ends-in-2-days", accounts(account(acme, "Acme", active: true, endsIn: 48, renew: swap))),
            ("ends-in-5-hours", accounts(account(acme, "Acme", active: true, endsIn: 5, renew: code))),
            ("signed-out", accounts(account(acme, "Acme", active: true, endsIn: -2, renew: swap, signedOut: true))),
            ("nothing", accounts(account(acme, "Acme", active: true, endsIn: 10 * 24, renew: code))),
        ]
    }

    private static func windows(_ now: Date) -> [MenuBarWindowItem] {
        [MenuBarWindowItem(key: RateLimitWindowName.fiveHour, displayName: "5-hour", usedPercentage: 34, sampledAt: now,
                           resetsAt: now.addingTimeInterval(3 * 3600), duration: 5 * 3600, group: "session", isScoped: false),
         MenuBarWindowItem(key: RateLimitWindowName.sevenDay, displayName: "7-day", usedPercentage: 61, sampledAt: now,
                           resetsAt: now.addingTimeInterval(4 * 86_400), duration: 7 * 86_400, group: "weekly", isScoped: false)]
    }

    // MARK: - Tokens

    /// Empty; one account with three tokens; a token that was refused; one that was kept; Claude
    /// Desktop's logins off and on; and limits that are not asked for.
    private static var tokens: [(name: String, sample: TokensCard.Sample)] {
        let now = PacerClock.now
        let iso = ISO8601DateFormatter()
        func at(_ minutes: Double) -> String { "\"\(iso.string(from: now.addingTimeInterval(minutes * 60)))\"" }
        let signedIn = "aaaaaaaa-1111-4111-8111-0000000000a1"
        let accounts = [TokenList.Account(id: signedIn, name: "Acme", isSignedIn: true)]
        func settings(desktop: Bool, limits: Bool = true) -> TokenSettings {
            TokenSettings(accounts: accounts, settings: made(#"""
                {"revision":1,"settings":[{"name":"online.limits","here":true,"value":\#(limits)},
                 {"name":"online.keychain","here":true,"value":true},
                 {"name":"online.desktop","here":true,"value":\#(desktop)}]}
                """#))
        }
        func list(_ tokens: [String], canAdd: Bool = true) -> TokenList {
            TokenList(made(#"{"generatedAt":\#(at(0)),"canAdd":\#(canAdd),"tokens":[\#(tokens.joined(separator: ","))]}"#),
                      accounts: accounts)
        }
        let keychain = #"""
            {"fingerprint":"3f2a9c1b04de","account":"\#(signedIn)","plan":"Max 20x","source":"keychain","isKept":true,
             "isRemovable":false,"endsAt":\#(at(300)),"lastAnswer":"answered","lastAskedAt":\#(at(-1)),"nextAskAt":\#(at(4))}
            """#
        let kept = #"""
            {"fingerprint":"5d0e7a2c9b31","account":"\#(signedIn)","plan":"Max 20x","source":"keychain","isKept":true,
             "isRemovable":true,"endsAt":\#(at(90)),"lastAnswer":"too-often","lastAskedAt":\#(at(-3)),"nextAskAt":\#(at(2))}
            """#
        let desktop = #"""
            {"fingerprint":"77aa00bb11cc","account":"\#(signedIn)","plan":"Max 20x","source":"desktop","isKept":true,
             "isRemovable":true,"lastAnswer":"answered","lastAskedAt":\#(at(-2)),"nextAskAt":\#(at(1))}
            """#
        let added = #"""
            {"fingerprint":"9e8d7c6b5a40","account":"\#(signedIn)","source":"added","isKept":true,"isRemovable":true,
             "lastAnswer":"answered","lastAskedAt":\#(at(0)),"nextAskAt":\#(at(5))}
            """#
        let swap = #"""
            {"fingerprint":"c0ffee123456","account":"\#(signedIn)","plan":"Pro","source":"claude-swap","isKept":true,
             "isRemovable":false,"endsAt":\#(at(200)),"lastAnswer":"answered","lastAskedAt":\#(at(-2)),"nextAskAt":\#(at(3))}
            """#
        let imported = #"""
            {"fingerprint":"1a2b3c4d5e6f","account":"\#(signedIn)","plan":"Max 20x","source":"imported","isKept":true,
             "isRemovable":true,"lastAnswer":"answered","lastAskedAt":\#(at(-4)),"nextAskAt":\#(at(1))}
            """#
        let unknown = #"""
            {"fingerprint":"d00dfeed0001","source":"unknown","isKept":true,"isRemovable":true}
            """#
        /// Kept, and not asked with now: the same tokens with their switch or limits off.
        func idle(_ token: String) -> String {
            token.replacingOccurrences(of: #",\s*"nextAskAt":"[^"]*""#, with: "", options: .regularExpression)
        }
        let three = [kept, desktop, keychain]
        let requestsOnly = "That token is for requests only, as `claude setup-token` makes them: Anthropic does not tell it the limits, so it cannot give readings. It was not kept."
        return [
            ("empty", .init(said: settings(desktop: false), list: list([]))),
            ("three", .init(said: settings(desktop: true), list: list(three))),
            ("refused", .init(said: settings(desktop: true), list: list(three), added: .refused(EngineSentence(requestsOnly)))),
            ("kept", .init(said: settings(desktop: true), list: list(three + [added]),
                           added: .kept(fingerprint: "9e8d7c6b5a40", account: signedIn, isNow: true))),
            ("desktop-off", .init(said: settings(desktop: false), list: list([kept, keychain]))),
            ("desktop-on", .init(said: settings(desktop: true), list: list(three))),
            ("limits-off", .init(said: settings(desktop: true, limits: false), list: list(three, canAdd: false))),
            ("sources", .init(said: settings(desktop: true), list: list([keychain, swap, desktop, added, kept, imported, unknown]))),
            ("not-asked", .init(said: settings(desktop: true, limits: false),
                                list: list([keychain, swap, desktop, added, kept, imported].map(idle), canAdd: false))),
        ]
    }

    // MARK: - Claude Code

    private static var claudeCode: [(name: String, lines: ClaudeCodeLines)] {
        func answer(_ limits: Bool, _ requests: String, _ agents: Bool) -> SetupAnswer {
            made(#"{"limits":{"on":\#(limits)},"requests":{\#(requests)},"agents":{"on":\#(agents)},"changes":[],"byHand":[]}"#)
        }
        let on = #""on":true"#
        let all = answer(true, on, true)
        let others = answer(true, #""on":false,"why":"other","name":"OTEL_LOGS_EXPORTER","path":"~/.claude/settings.json""#, false)
        let shell = ShellStartup.Telemetry(name: "OTEL_EXPORTER_OTLP_ENDPOINT", path: "~/.zshrc")
        return [
            ("all", ClaudeCodeLines(.init(all), inBackground: true)),
            ("one-off", ClaudeCodeLines(.init(answer(true, on, false), hasOldCopy: true), inBackground: true)),
            ("other-telemetry", ClaudeCodeLines(.init(others), inBackground: true)),
            ("shell-telemetry", ClaudeCodeLines(.init(answer(true, #""on":false"#, false), shell: shell), inBackground: true)),
            ("no-background", ClaudeCodeLines(.init(answer(true, #""on":false"#, true)), inBackground: false)),
            ("on-no-background", ClaudeCodeLines(.init(all), inBackground: false)),
            ("writing", ClaudeCodeLines(.init(all), inBackground: true, move: .init(part: .agents, on: false, isWriting: true))),
            ("failed", ClaudeCodeLines(
                .init(answer(false, #""on":false"#, false), isOutOfDate: true), inBackground: true,
                failed: [.limits: "Pacer left ~/.claude/settings.json alone: it is read-only."])),
        ]
    }

    private static var questions: [(name: String, changes: SetupChanges, yes: String?, isNew: Bool)] {
        func changes(_ changes: String = "", byHand: String = "") -> SetupChanges {
            SetupChanges(made(#"{"limits":{"on":true},"agents":{"on":false},"changes":[\#(changes)],"byHand":[\#(byHand)]}"#))
        }
        let path = #""path":"~/.claude/settings.json""#
        let telling = #"\"env\": {\n  \"CLAUDE_CODE_ENABLE_TELEMETRY\": \"1\",\n  \"OTEL_LOGS_EXPORTER\": \"otlp\",\n  \"OTEL_EXPORTER_OTLP_LOGS_ENDPOINT\": \"http://127.0.0.1:7225/v1/logs\"\n}"#
        let names = #""CLAUDE_CODE_ENABLE_TELEMETRY","OTEL_LOGS_EXPORTER","OTEL_EXPORTER_OTLP_LOGS_ENDPOINT""#
        return [
            ("on", changes(#"{\#(path),"adds":["\#(telling)"],"removes":[]}"#), "Turn On", false),
            ("off", changes(#"{\#(path),"adds":[],"removes":[\#(names)]}"#), "Turn Off", false),
            ("new", changes(#"{\#(path),"adds":["\"enabledPlugins\": { \"pacer-agents@pacer-local\": false }"],"removes":[]}"#),
             "Turn Off", true),
            ("by-hand", changes(byHand: #"{\#(path),"why":"it is not JSON that Pacer can read","adds":"\"enabledPlugins\": { \"pacer-agents@pacer-local\": true }"}"#),
             nil, false),
        ]
    }

    // MARK: - The rest

    private static let sources = SourceLines(made(#"""
        {"checks":[
         {"about":"transcripts","state":"ok","text":"1,480 files in ~/.claude/projects, read a minute ago."},
         {"about":"claude","state":"ok","text":"Claude Code 2.1 is set up in ~/.claude/settings.json."},
         {"about":"statusline","state":"note","text":"No session has sent its limits yet. The next one does."},
         {"about":"limits","state":"todo","text":"Claude Code runs without the plugin that sends its limits.","run":["pacer setup"]}],
         "accounts":[]}
        """#))

    private static let store = StorageCard.Sample(store: made(#"""
        {"bytes":412000000,"isRead":true,"transcripts":{"files":1480,"bytes":2900000000},
         "import":{"version":"1.0.0","beganAt":"2026-01-01T10:00:00Z","endedAt":"2026-01-01T10:05:00Z","isWhole":true,
          "hasSettings":true,"left":[
           {"kind":"account_alert","name":"Weekly 70%"},{"kind":"account_alert","name":"Saga 85%"},
           {"kind":"pace_alerts"},{"kind":"desktop_transcripts","name":"/work/initech/claude"},
           {"kind":"kept_apart","name":"/work/acme/site-next"}]}}
        """#), logs: 5_200_000, old: 1_430_000_000)

    private static func made<Answer: Decodable>(_ text: String) -> Answer {
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        do { return try decoder.decode(Answer.self, from: Data(text.utf8)) } catch { fatalError("\(error)") }
    }
}
