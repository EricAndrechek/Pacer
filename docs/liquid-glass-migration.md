# Which SDK releases are built with, and why

macOS draws the current design (Liquid Glass) only for programs linked against the SDK of macOS 26 or
later. It is a property of the build, not of the Mac it runs on. Pacer's releases moved to that SDK on
2026-09-17. What was decided then still holds:

- **The runner is pinned to `macos-26`,** in `release.yml` and for the app's build in `ci.yml`, never
  `macos-latest`. That label moves when GitHub likes, and the runner is the one setting that restyles
  the whole app without a word. The tests of the Swift package run on `macos-15` too: that is how a
  difference between the systems is found, as macOS 26's other idea of a folder's `URL`.
- **`MACOSX_DEPLOYMENT_TARGET` stays 15.0.** A new SDK leaves nobody behind: people on macOS 15 keep
  the look their system has.
- **SDK 26 in CI is good enough while there is Xcode 27 at home** (settled 2026-09-17). GitHub's image
  for 27 was a preview, which can be changed or taken away, and nothing that signs and publishes an
  update should stand on one. Looked at again when it is released for good.
- **There is no way back by a key.** `UIDesignRequiresCompatibility` is ignored from SDK 27 on. Going
  back means building with an older Xcode, which here means changing the runner.
- **Widgets have less contrast than their colors say, and that stays** (decided 2026-09-17). From macOS
  26 on the system puts its own material under a widget: a background of `rgb(30, 30, 30)` came out
  between 42 and 60. Every app's widgets get that. Colors of our own against it would make Pacer's the
  odd ones out, and `cardBackground` is the dashboard's too.
- **Only what the system restyles by itself is new.** No `.glassEffect` on Pacer's own cards.

What has to be looked at on a new SDK: controls get taller and rounder, and Pacer's pages are dense, so
the settings and the sheets (`make render-live`), then the menu bar and the widgets on a real Mac,
which no render shows.
