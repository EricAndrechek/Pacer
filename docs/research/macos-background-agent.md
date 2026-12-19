# A background agent inside Pacer.app: what macOS shows and allows

**Measured 2026-12-18** in headless virtual machines on macOS 15.7.7, 26.6.2,
27.0 and 27.3, with a signed, notarized test app ("PacerSpike") holding a Rust
daemon registered with `SMAppService.agent`.

## The layout that works

The daemon is `Contents/MacOS/<daemon>`, code-signed with **the app's own
bundle identifier** (`codesign -i <app id>`), hardened runtime, Developer ID.
The agent file is `Contents/Library/LaunchAgents/<label>.plist` with `Label`,
`BundleProgram`, `RunAtLoad`, `KeepAlive`.

| Layout | Notification from the daemon |
| --- | --- |
| **App's identifier, in `Contents/MacOS`** | works: one prompt, app's name and icon, one entry, shared permission |
| Own identifier, in `Contents/MacOS` | refused, no prompt (`UNErrorDomain 1`) |
| Bare binary in `Contents/Helpers` | crashes in `UNUserNotificationCenter.current()` |
| Helper `.app` | refused; keychain prompts show a second name |
| Daemon starts the app's executable to post | works (fallback; tried on 27.0) |

## What the user sees

- **One notice** when the agent is first registered ("Background Items Added"
  on 15, "App Background Activity" on 26 and 27). macOS draws a grey gear on it
  for every app. It uses the bundle's **file** name.
- **One row** in Login Items, with the app's icon.
- No second notice or prompt after an in-place update, a changed agent file,
  registering again, switching off and on, or a clean restart (27.0). A hard
  power-off repeated the notice once.

## Rules that follow

- `SMAppService.status` is **`notFound`** on a fresh install: register on
  `notRegistered` or `notFound`.
- When it is `requiresApproval`, `register()` fails (`SMAppServiceErrorDomain
  1`): send the user to Login Items.
- A changed agent file loads only after `unregister()` then `register()`.
- The running daemon keeps the old binary until it exits: restart it after an
  update.
- Switching the item off stops the daemon. **macOS 27 also quits the app**; on
  15 and 26 the app keeps running and sees the change live.
- `/usr/bin/security` reads a keychain item made by `security` silently. The
  keychain API prompts with the executable's file name.
- App Group writes caused no prompt.

## Not tested, and how to

Each of these needs a Mac where somebody is logged in and something may go wrong: a virtual machine
with macOS 15, 26 and 27, never the owner's Mac. `BackgroundAgent` (PacerCore) and the parts of the
bundle have tests of their own, so this is only what macOS does with them.

**The app.** A Release build signed by `bin/sign-app.sh` with the Developer ID, notarized, in
`/Applications` of the machine. Two of them, the second with a higher `CURRENT_PROJECT_VERSION`, and
another `version` in `core/Cargo.toml`, so that `/healthz` tells them apart. Where the app has no
switch "Keep counting in the background" yet, a stand-in does what the switch does. Put it in before
signing: `swiftc -target arm64-apple-macos15.0 -o Pacer.app/Contents/MacOS/Pacer agent.swift`, with

```swift
import ServiceManagement
let agent = SMAppService.agent(plistName: "com.ericandrechek.pacer.engine.plist")
switch CommandLine.arguments.dropFirst().first {
case "on": try agent.register()
case "off": try agent.unregister()
default: break
}
print(["notRegistered", "enabled", "requiresApproval", "notFound"][agent.status.rawValue])
```

**What to look at each time**, in a terminal of the logged-in user:

```sh
launchctl print gui/$(id -u)/com.ericandrechek.pacer.engine | grep -E 'state|pid|program|runs|exit'
curl -s --unix-socket ~/Library/Application\ Support/pacer-core/pacer.sock http://localhost/healthz
tail -5 ~/Library/Application\ Support/pacer-core/daemon.log
```

1. **It starts as the file says.** Switch it on (stand-in: `…/MacOS/Pacer on`). Expect one notice and
   one row in Login Items, both under Pacer's name; `state = running`; `/healthz` with the version.
   `ps -o pri,args -p <pid>` shows a priority of 20 or less and `pacerd daemon` **without**
   `--in-background`: the program has started itself anew through `taskpolicy`, and launchd still has
   the same pid. This is the one thing in the file that the test app of 2026-12-18 did not have, with
   `ProgramArguments` beside `BundleProgram`. If launchd refuses either, drop the option from the file.
2. **Login.** Log out and in, and restart. Expect it to run before the app is opened.
3. **Beside "Open Pacer at Login"**, with that switched on in Settings too. Expect two rows or one
   that covers both, and note which. Switch each off in Login Items by itself and look at what the
   other does.
4. **Off and on in Login Items.** Off: `pacerd` ends, the status is `requiresApproval`, and the app
   runs one itself (`ps -o ppid` is the app). On again and open the app: the child ends, the agent's
   runs. Quit the app while it runs the child, and then force-quit it: both times the child is gone
   within a second.
5. **An update by Sparkle**, from the first build to the second, with a feed of your own as
   [releasing](../releasing.md) has it under "Testing the update path end to end". Expect `/healthz`
   with the new version within about 15 seconds, `runs` one higher, `last exit code = 0`, no new
   notice and no second row. Do it once with the app closed as well, and once with a delta.
6. **An app that may already notify.** Install the released Pacer, allow its notifications, and
   update to a build in which `pacerd` notifies. Expect no new question.
7. **The app is moved and thrown away.** Drag it to the desktop while the agent runs, then to the
   Trash, then empty that. Expect `pacerd` to end within 5 seconds each time. Note whether launchd
   finds it at the new place and when the row in Login Items goes.
8. **Never from a disk image.** Open the app from the DMG without copying it, and switch it on.
   Expect nothing to be registered, and the app to run the engine itself. Not with the stand-in: it
   is `BackgroundAgent` that refuses.
9. **Beside the service of `pacer setup`** (`com.ericandrechek.pacer.core`), which has the same data
   folder. Set that up first, then switch the app's on. Expect the app's to end with exit code 1 and
   be tried again every 10 seconds, the app to say that another Pacer engine is already running, and
   the app's to answer within about 10 seconds of `pacer setup --remove`. Also the other way round.
10. **No question about other apps' data.** Once `pacerd` writes the widget's file into the App
    Group: no "would like to access data from other apps", on the first start and after an update.
