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

## Not tested

Beside the app's existing Open-at-Login item; an app that already has
notification permission gaining the daemon in an update; a real Sparkle update
(the swap was simulated with an atomic rename).
