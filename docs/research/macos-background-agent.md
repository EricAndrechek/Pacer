# A background agent inside Pacer.app: what macOS shows and allows

**Measured 2026-12-18 and 2026-12-19** in headless virtual machines: first with a signed,
notarized test app ("PacerSpike") that held a Rust daemon, on macOS 15.7.7, 26.6.2, 27.0 and 27.3,
and then with Pacer 1.0 itself on 15, 26 and 27. `bin/vm-check.sh` does the most of it again for a
build.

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
- The running daemon keeps the old binary until it exits: restart it after an
  update.
- Switching the item off in Login Items stops the daemon. The app goes on and sees the change
  when it looks. (On macOS 27 the test app was ended with it once. Pacer was not.)
- `/usr/bin/security` reads a keychain item made by `security` silently. The
  keychain API prompts with the executable's file name.

## What launchd keeps

It was given a plist and a place when the agent was registered, and goes on with those.
`SMAppService.status` says `enabled` all the while, so the status does not tell that nothing runs.

- **A changed plist is not read after an update**, only at the next login, or after
  `unregister()` and `register()`. `BackgroundAgent` remembers which plist it registered, and does
  that at the first launch with another one. It shows no second notice.
- **An app that was moved, or thrown away and installed again**, leaves a job that fails every ten
  seconds with `last exit code = 78: EX_CONFIG`. Only `unregister()` and `register()` helps.
  `BackgroundAgent` does it when no engine answers for ten seconds.
- `ProgramArguments` beside `BundleProgram` is fine, and so is a program that starts itself anew
  through `taskpolicy`: launchd has the same pid for it. An argument with `~` in it arrives as it
  is written: launchd does not expand it.
- Nothing tells the app that its item was switched off or on in Login Items. It has to look.

## Pacer's own

| | |
| --- | --- |
| Started by Set Up | one notice, one row, priority 20, answers within a second |
| Restart of the Mac | runs before the app is opened |
| Beside "Open Pacer at login" | two rows called Pacer, one under "Open at Login" and one under "App Background Activity". Each is switched by itself, and the other goes on |
| Off in Login Items | the engine ends, and the app runs one itself about 10 s later. On again: the app notices within half a minute, ends its own, and launchd's answers 5 to 7 s after that. The same on 15, 26 and 27 |
| The app quits or is killed while it runs the engine | that one is gone within 0.01 s |
| An update by Sparkle | the new engine answers 1 to 4 s after the new app is there, `last exit code = 0`, no second notice and no second row |
| Moved, or installed again | the engine ends within 5 s; after the app is opened one answers within about 11 s |
| Thrown away | it ends within 5 s |
| Opened from its disk image | nothing is registered, and the app runs the engine |
| Beside the service of `pacer setup` | the second one ends with 1 and is tried again every 10 s, until the first is gone. So `pacer setup` leaves its service out where the app's runs in the same folder, and says so |
| Waiting, while nothing happens | 0.02 s of processor time in 120 s for the whole engine (27), nothing of it on the main thread, which waits in its run loop. 0.00 s in 60 s on 15 |
| Writes into the App Group | no question on 15, 26 or 27, at the first start and after an update |

## Notices

- macOS asks **the app in front** whether a notice of that bundle is shown, whichever of its
  programs posted it. Without `userNotificationCenter(_:willPresent:)` in the app, what the daemon
  posts goes to Notification Centre without a banner while Pacer is in front.
- **Who is told of a press depends on the version.** macOS 27 tells the program that posted the
  notice, also while the app runs. macOS 15 tells the app while that runs, and the engine only when
  it does not. So both answer: the engine puts what its "Mute until reset" sets into the notice, and
  the app sets that. On 26 both buttons work; which of the two is told was not looked at.
- Whoever is told gets it on the main queue, and has to serve that. `pacerd` in an app has a run loop
  on its main thread for it.
- A press that opens Pacer is `pacer://notice` from the engine, so that the app knows that somebody
  asked for its window.
- The permission question stays until it is answered, and its small x counts as a refusal.
  Afterwards only System Settings can allow it.

## Coming to the front

For an `LSUIElement` app that was opened by a double click in the Finder: `NSApp.activate()`, the same
a moment later, and `NSRunningApplication.current.activate()` are all refused, and its window stays
behind what is open. `orderFrontRegardless()` puts the window on top, but the app is not active.
What works is `.regular`, `makeKeyAndOrderFront(nil)` and then `NSApp.activate(ignoringOtherApps: true)`.
`DashboardWindow` does that when somebody asked for the window: the menu, the shortcut, a widget, a
notice, or opening Pacer.

**Who opened it** is all that macOS tells a launch, and only as the app that asked for it, its parent
(`ParentPSN` of `ProcessInformationCopyDictionary`). It is there from the start of the process.
Measured on 15.7.7 and 27.3, and by the Finder, `open -g` and a notice on 26.6.2 too:

| Opened by | Its parent | `LaunchOrigin` |
| --- | --- | --- |
| A double click in the Finder, also of a download in quarantine after "Open" (27) | the Finder | a person |
| The Dock, Launchpad | the Dock | a person |
| Spotlight (27; on 15 the machine has no index) | `com.apple.campo` | a person |
| An app, through `NSWorkspace` (one made for this; Raycast itself was not tried) | that app; none if it has ended by then | a person; not if it has ended |
| `open`, `open -g`, a script | none | nobody |
| An update | none, or Sparkle's Updater | nobody |
| The login item, and macOS opening again what was open | `com.apple.loginwindow` | macOS at login |

`open` and `open -g` look the same, and so does a press on a notice until its `pacer://notice`
arrives, after the launch, and asks for the window itself.

- **A person** gets the dashboard, also if it was closed when Pacer was quit, in front of what is open
  and with Pacer's menus. Otherwise nothing takes the front, and a window that was closed stays closed.
- **An update** comes back as Pacer was. It writes a note of it only if somebody pressed its button
  and has the dashboard in front of them as Pacer ends.
- Whether there is a window is said to SwiftUI's scene as it is made (`defaultLaunchBehavior`). To
  close it again after the launch does not work on 27: there the window comes after
  `applicationDidFinishLaunching`.
- **The menus of the app before stay on 15** if Pacer is active already when it becomes `.regular`, as a
  press on a notice makes it. Activating it again, or later, does not help. Giving the front back to
  the app that has the menu bar, and then taking it, does (`DashboardWindow.goIntoDock`).
- **macOS opened a Pacer again that had been quit** (27.3) only in a machine whose power was cut and
  which had never been restarted properly. After one proper restart it did not, nor when the power was
  cut later. `NSApp.disableRelaunchOnLogin()` at quit changes nothing about it.

## The administrator's password on macOS 27

`osascript` with `administrator privileges` has the app's own text in its dialog on 15 and 26. On 27
it shows macOS's, and none of the app's: "Allow
administrator access for a script started by "Pacer"? […] Apple could not verify this script is free
of malware that may harm your Mac or compromise your privacy." Asked through Authorization Services
by an app that is not notarized it says the same of "this app". Not tried with a notarized one.

## A window's background

`underPageBackgroundColor` is `F6F6F6` on macOS 27 and a middle grey (`969696`) on 26, in the light
appearance. From 26 on `windowBackgroundColor` is the white of a card.

## Not tested

- The engine of a download that macOS has put into quarantine and that is opened where it lies: only
  who its parent is was looked at, with Pacer 0.9.23.
- Widgets in Notification Centre. Those on the desktop were.
- A real sleep of the Mac: a virtual one does not sleep.
