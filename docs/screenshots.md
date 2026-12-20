# Screenshots

The pictures in `docs/screenshots/`, which the README and the site show, are **made, not taken by hand**: the app's real
window, its real menu and its real widgets, over an invented history, the same to the pixel each time. So a change that
touches no screen changes no picture, and one that does shows it in its pull request.

**They are made on GitHub's runners.** Marking a draft PR **ready for review** runs `.github/workflows/screenshots.yml` on
`macos-26`, with the SDK that releases are built with, and pushes a `docs: regenerate README screenshots` commit onto the
branch of the PR, to be reviewed with the change. By hand: `gh workflow run screenshots.yml --ref <branch>` (on `main` the
commit goes to an `automation/readme-screenshots-*` branch instead). No artifacts are kept.

**Never on a Mac that somebody uses.** The run shows windows in front, adds a display, and changes the desktop picture, the
clock and the appearance of the whole Mac; `bin/dev-screenshots.sh` refuses elsewhere. What the pictures will show can be
looked at anywhere, drawn off-screen over the same history at the same moment:

```sh
make verify
bin/dev-invented.py /tmp/acme --still --days 100 &      # wait for "ready"
PACER_SOCKET=/tmp/acme/data/pacer.sock PACER_ISOLATED_DEFAULTS=1 \
    make render-live STILL=1 SCOPES=all APP=$PWD/Build/Products/Debug/Pacer.app
```

## Which there are

| File | What it shows | How |
| --- | --- | --- |
| `dashboard.png`, `-dark` | the dashboard, with the sidebar | the window |
| `history.png`, `models.png` | those tabs, without the sidebar | the window |
| `projects-collections.png` | Projects, and the collections above the list | the window |
| `projects-collections-scoped.png` | Projects, seen through one collection that is made of others | the window |
| `collections-manager.png`, `collections-editor.png` | the sheets that collections are kept in | the window with its sheet |
| `scoped-firstclass-dashboard.png`, `-dark` | the limits card, with a model that has a limit of its own | the window, cut to the card |
| `menubar.png`, `-dark` | the menu bar with Pacer's menu open | the real bar, with macOS itself light, then dark |
| `share-card.png`, `-dark` | the picture that "Share…" makes | drawn by what "Share…" uses, with a margin and a shadow |
| `widgets.png` | five widgets | WidgetKit Simulator, see below |
| `scoped-firstclass-widget.png` | the two large widgets, with a model that has a limit of its own | WidgetKit Simulator |

All have two pixels to a point, and the shadow and the corners that macOS drew, on nothing. Those with a `-dark` beside them are
shown by the appearance of whoever reads the README:

```html
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/dashboard-dark.png">
  <img src="docs/screenshots/dashboard.png" alt="…">
</picture>
```

## How it works

`make screenshots` is `bin/dev-screenshots.sh`:

1. It builds the app (`make verify`), with widgets that show an invented file and nothing else.
2. `bin/dev-invented.py --still` writes a hundred days of three invented accounts into a folder and starts the engine on it.
   Every name is made up (Acme, Globex, Initech), and has to stay so. Its folder, `/Users/Shared/acme`, is in the pictures,
   as the place of each project.
3. `bin/pacer-screenshot-capture.swift` adds a display with two pixels to a point, as the runner's has one, and waits for
   orders. It is another process, so that Pacer itself never needs the permission to record a screen.
4. Pacer runs with `PACER_SCREENSHOT_MODE=1` on that engine. `App/Background/ReadmePictures.swift` has the list of the pictures.
   For each it puts the window on that display, goes to the tab, waits until everything in it has loaded, and orders the
   picture from the helper, which asks the window server for it. It exits with 1 if one is missing.
5. `bin/widgetkit-sim-shots.sh` does the widgets.
6. The workflow packs the images without changing a pixel and puts those back whose pixels are the committed ones'
   (`bin/png-pixels-equal.swift`), so only what changed is in the commit.

**Another picture** is a line in `ReadmePictures.pictures`. **Something else to show in them** belongs in
`bin/dev-invented.py`, which is also what `make render-live` is looked at with. Never draw a window's frame by hand: that was
done once, and drifted from the real one again and again (#128).

## The same each time

Whatever a picture depends on stands still (#154, #166):

- **The moment and the time zone** are in `ScreenshotClock`, Friday 2026-09-18 14:30 in Los Angeles, and nowhere else. The engine and
  the app both run with their clock held there from outside (`bin/fixed-clock.sh`). It does not go on. So whatever waits for a
  time of day waits for ever (`ReadmePictures` waits by `ContinuousClock`, and the script ends a run after 15 minutes), and an
  animation that goes by the time of day stays at its first frame.
- **The history** has no chance in it but a seeded one, and its git commits have fixed dates, as a project's colour comes from them.
- **The widgets** have `PacerClock`, `NSTimeZone.default` and SwiftUI's `\.timeZone` set, as no library can be put under an extension.
- **The menu bar** has the desktop behind it, and the clock of macOS in it:
  - The desktop picture is two gradients that the helper draws. Apple's own came out 66,000 pixels different between runs (#175).
  - The clock of the runner is set to 9:41 before Pacer puts its item into the bar, and back after both pictures. Set later, the
    bar was laid out anew, and the item stood beside its menu by 1 to 3 points, by the day of the week (#238). The workflow sets
    the time from the network afterwards, as nothing else works with a wrong one.
  - Pacer's item is the only one in the bar, and what is compared is only what is inside Pacer's own windows. The helper
    writes where those are to `$PACER_SCREENSHOT_SIDECARS`, which is not in `docs/`.
- **What counts as the same:** up to 2 levels of 255 in each channel, as what shines through comes out one or two levels apart.
  There is no limit on how many pixels differ, as a change of one label would stay under it.

## What went wrong before

- **SwiftUI gives the window its toolbar and its title as it comes on the screen,** but not the first time after the launch.
  Away and back again it does.
- **SwiftUI's `.sheet` did not come up** in the run, where the window goes away and comes back behind its back. AppKit's
  `beginSheet` with the same view does. The window's picture has the sheet in it; asked for the sheet alone, macOS gives it squeezed.
- **Only a key window has coloured traffic lights,** and only an app in front has one.
- **Clicked by program, the status item opens nothing** on the runner, and nothing can be opened after that. `popUpStatusItemMenu:`
  opens it as a click does.
- **The menu is as large as what it has when it opens,** so it is opened once before its picture.
- **A menu that was opened from a task had no number beside "Today".** It keeps its caller until it closes, a task runs on the main
  queue, and no answer gets through while that is kept. The run loop opens it.
- **The menu then was open and not on the screen.** A run that shows no window closes whatever comes up (`DashboardWindow.suppress`),
  and that had waited for the main queue too. It leaves menus alone now, and the helper fails where no menu is open.
- **Moving the runner's own display aside turned the text in the status item upside down.** It mirrors the added one instead.

## Widgets (`bin/widgetkit-sim-shots.sh`)

WidgetKit Simulator is part of macOS (`/System/Library/CoreServices`) and draws the extension as the desktop does.

- **Which widget and which size** it takes from what Xcode sets for it: `_XCWidgetKind`, `_XCWidgetFamily` (`small`, `medium`, `large`)
  and `_XCWidgetDefaultView`. `open --env` sets the same. Without them it shows the first widget, small.
- **An invented file, and in no build that ships:** the script builds with `PACER_WIDGET_FIXTURES`, for every target. The extension
  then has one `ReadmeShotWidget` for each picture, which is the widget's own view over `WidgetFixtures`, and no other widget.
- **Registering it:** before each start the copy in `/Applications` gets a higher build number than any before, is signed by nobody
  (one without any signature is not loaded), and is registered with `pluginkit -a`. macOS looks at an extension's widgets again only
  for a new version. Not with `lsregister -f`, which took it away again a second later.

*Failed to load widget … WidgetDocument.Error error N* means, in this order: `getPlaceholder`, `getTimeline`, `getDescriptors`,
`noDescriptors` (3: the extension has no widgets, or crashed as it was asked: `~/Library/Logs/DiagnosticReports/PacerWidgets*`),
`notSupported`, `noExtension` (5: not registered, or an unsigned copy instead). With `PACER_WIDGETSIM_DEBUG=1` each window of the
simulator goes to `docs/screenshots/debug-widgets/`, for looking into a failure and not for a commit.

Notification Center, which shows widgets of every size too, is off on GitHub's runners and could not be started there.
