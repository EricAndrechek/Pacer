# The Mac app

How Pacer for the Mac is put together since 1.0, and what was decided about it. It is stage 3 of
[`core-design.md`](core-design.md): decided on 2026-12-19 as one clean rewrite on a branch, used on the
owner's Mac for some days, and released as a new major version.

## The rule for everything here

**The daemon knows, the app shows.** The app and the widgets open no store, read no transcript, ask
no server about limits, work out no cost and judge no alert. If a screen needs a number that the
daemon does not give, the daemon learns to give it, and then Linux has it too.

Two things follow. Nothing is built twice, so two places can't disagree. And nothing only serves the
move, except the import of the old history, which every Mac needs once.

## The parts

| Part | Does |
| --- | --- |
| `Contents/MacOS/pacerd` | the Rust program: daemon, and `pacer` on the command line by its link. Signed with the app's identifier, started at login by macOS (`SMAppService.agent`) |
| `Pacer.app` | menu bar, window, setup, updates (Sparkle). A client of the daemon's socket |
| `PacerWidgets.appex` | draws from one file that the daemon keeps in the App Group container |

**Quitting the app closes the menu bar icon and the window. The daemon goes on counting**, posts
notices and answers agents. That is the switch "Keep counting in the background", which is off until
somebody presses Set Up. While it is off the app starts the daemon itself and ends it when it quits,
and what was used in between is caught up on. The same happens where the person has turned the login
item off in System Settings.

**One version.** App and daemon come in one bundle. The daemon ends itself when its own file was
replaced, and macOS, or the app, starts the new one, so there is nothing to ask and no button for it.
Another Pacer's engine, of `pacer setup` or of a second copy of the app, can hold the data folder
and be older: then the app talks to that one, and the line above every tab says so and what to do
(`OlderEngine`). Version and build tell which is older; the build is when `core/` was last changed
(`bin/build-pacerd.sh`), as two engines of one version can differ.

## How the app gets its data

- `PacerClient` is HTTP over the Unix socket: one function and one typed answer for each route, and no
  knowledge of any view. Its tests read the recorded answers that the Rust tests check.
- One stream (`/v1/changes`) tells what changed, as a revision for each topic. Nothing polls.
- `CoreFeed` listens to it on the main actor and goes through `ViewRefreshGate`: while every display
  sleeps or the screen is locked, what is drawn is not read again.
- A card asks with `.reads`, for a question that has every input in it. It is asked off the main actor,
  gets a plain value and keeps the last one until the next is there (`AGENTS.md`, "How a view gets its
  numbers").
- When the daemon does not answer, the window says so in one line with one button, and the last
  numbers stay with their age.

## What people set up

**Every setting of the person's is the engine's** (decided 2026-12-23), so that every client sees one
truth and somebody can keep them in their dotfiles (`~/.config/pacer/settings.toml`): joined projects,
colors, budgets, collections, names of accounts, alerts, the local API, what the menu bar shows
(`menubar`) and the two switches of Privacy (`telemetry.crashes`, `.usage`). What each one looks
like is in [`core/docs/settings.md`](../core/docs/settings.md). The cards change them through
`SettingEdits`, like any other door, and show what the engine says, so `pacer config set` or a line of
the file shows up in Settings too.

The menu bar label and every send are always running, so they do not read the engine on each draw or
send. `AppSettingsFollower` reads its settings when they change, also while every display sleeps, and
keeps a copy of the two that the app itself needs: the label's look in the app's own defaults
(`PacerPreferences.privateStore`, which nothing watches), so that the next launch draws the last look
before the engine answers, and the switches in the App Group store, which every send reads
(`TelemetryConsent`). The label is drawn again only once somebody can see it, and only when what it
draws changed (`MenuBarLabelSettings`). Until the switches were read once, nothing is sent.

Once, the first start of 1.0 writes the menu bar and the switches as the app before it had them into
the engine, where the engine has nothing said of them yet; the old keys are not read after that.

What stays in the app is of this Mac and its windows, not of the person: a tab's range and sort, where
a window was, a card's height, the app's own bookkeeping (when the feed was asked, what was carried).
And two switches that are macOS's to keep, as they start a program: "Open at Login" (a login item) and
"Keep counting in the background" (`pacer.engine.keepCounting`), which registers the engine with launchd
on this Mac, so the engine cannot be where it is kept.

**Setup** is one window with five switches and one button, **Set Up**
([`setup-screen.png`](setup-screen.png)): counting in the background, limits, notices, the `pacer`
command, agents that wait at a limit. Before that button nothing is registered, nothing is written
into Claude Code's settings and macOS asks nothing. The link "Show what changes" has each line that would
be written, and to which file. What it does is the program's: `pacer setup --json`
([`core/docs/setup.md`](../core/docs/setup.md)). "Not Now" leaves Pacer counting while it is open.
With limits and counting in the background both on, Claude Code also tells the daemon of each request,
for those that no transcript has. Where that was left out, as somebody has telemetry of their own, the
window says so at its end and names it. Once all is done the window says so, also while the history is still
read in: the bar has a percentage (`import.share`), and nobody has to wait for it.

The window is for the first time only: it opens by itself until it was answered, and after "Not Now"
from the banner of the dashboard. After that each thing it did has its switch in Settings (decided
2026-12-20: opened a second time, with every switch on already, nobody could tell whether it had changed
anything). Counting in the background is under Startup, notices under Notifications, the command under
Command line, and what goes into Claude Code's settings under **Claude Code**: limits, requests, agents
(`ClaudeCodeCard`, `ClaudeCodeSwitches`).

- A switch there shows how it **is**, by `pacer setup --json`, and not what was once wanted. Pressed, it
  shows the lines that would go in or out, and only the button below them writes. They are looked at once
  more before that: where the file has changed meanwhile, the new lines are shown and nothing is written.
- What was not done says why in a line. Nothing looks done that is not.
- **Telemetry of the person's own** is left alone. The program sees what is in Claude Code's settings and
  in its own environment. An app has nothing of a shell's, so the app reads the files that set the shell up
  (`ShellStartup`, as for the PATH) and does not ask for the lines where one gives an `OTEL_…` variable or
  `CLAUDE_CODE_ENABLE_TELEMETRY` a value. A file that one of these reads in is not followed.
- **An app has the environment of whoever opened it.** One opened by a Claude Code session has that
  session's `CLAUDE…` variables, and the engine once took its telemetry for the person's. So neither the
  program nor the engine that the app starts is given them (`PacerProgram.environment`), and our scripts
  open Pacer through `bin/clean-env.sh`.

## Alerts

The daemon judges them after each write that can change one and remembers what it has said, so they
come whether or not the app is open: one notice for each limit and account until it resets. `pacerd`
posts under the app's name ([`research/macos-background-agent.md`](research/macos-background-agent.md)).
No alert goes by the account that the window shows.

## Crash reports and usage data

The app and the daemon each tell of themselves, under the two switches of Settings → Privacy, which are
settings of the daemon's. Until the app has said them once, the daemon in an app sends nothing, and the
app sends nothing until it has read them once
([`telemetry-plan.md`](telemetry-plan.md), [`core/docs/reports.md`](../core/docs/reports.md)).

## Widgets

The daemon writes one file into the App Group container when something in it changed, whole and at most
every 15 seconds ([`core/docs/widget-file.md`](../core/docs/widget-file.md)). An entry is for a
moment, so the views ask no clock. An older or a missing file draws the empty state.

## The old data

`pacer import mac-store` copies the requests, the limit readings, who was logged in and what people
set up out of the database of Pacer 0.9. It only reads the old file, checks its totals against it, can
be stopped and run again, and says what differs ([`core/docs/import-mac.md`](../core/docs/import-mac.md)).
It runs once, after the setup window was answered. Until it is through, the window shows what is there
already and one line about the rest. The old file stays until the person presses "Free This Space…" in
Settings, which names its size.

- Work from before Pacer watched logins stays with the account the app gave it, marked as imported.
- What the app showed as one project stays one. New folders follow the core's rule, by repository.

## Projects and collections

A collection points to projects, folders and other collections, and changes nothing about them. One
project can be in several, so **what collections come to does not add up to a total**, and the page
does not add it up. Limits can't be shown for a collection or a project: a limit is the account's.
Project colors have no picker (owner: colors that nobody has to look after;
[`identity-colors.md`](identity-colors.md)).

## Forecasts

They were Swift in 0.9, and went with its views. They come back written in Rust, in the core, for
every system, each with a view made for what it answers, in the order the owner chose (2026-12-23):
where a limit will be at its reset first, then today's cost by midnight; the month's outlook only if
it is missed; no "is today normal". The model comparison came back on his word for parity with 0.9
(2026-12-23), below. A forecast is shown only where it did
better than the plain pace on the person's own history, and "may hit the limit" only where that
claim was right at least two times in three, always as "may", and without a clock time for a week.

- **Where a limit will be at its reset** (`/v1/limits/forecast`): on the pace card 0.9's chip, in
  its words and its one colour rule, the colour saying where the limit ends up (`UsageBand`):
  "≈67% at reset" in yellow, "may hit limit in 45 min" in red, "holds until reset" in grey where it
  ends at the number already shown; the calibrated range and how it was worked out are in its
  tooltip (`PaceCard.AtReset.Chip`). The chart has 0.9's forecast line: faint and dashed from now
  to the reset, red with a dot where it reaches the limit (`PaceChartView.Data.projection`). The
  even pace stays as it has always been drawn, solid and blue. In the menu, after the reset it
  names: "· ≈67% by then", or in red "· 5-hour may hit limit in 45 min" (`MenuBlock.ahead`). A
  limit not read any more, or full already, has none; a forecast of a full limit that the daemon
  does not back as a claim is shown nowhere.
- **Today's cost by midnight** (`/v1/usage/forecast`): 0.9's bar under the Today tile's number,
  filled from spent to "≈$700 by tonight" at two figures, and the menu's Outlook row saying the
  same; the exact point, the calibrated range ("at least $610 · could reach $910 on a heavy day")
  and the record ("projections at this hour have landed within ~12% for you") in the tooltip
  (`ByTonight`). Not 0.9's "$X spent" beside it: the tile's number says that. Where the daemon says
  nothing, nothing is shown, as in 0.9; the menu's row then says where today stands among one's
  days, or "—" (`TodaysOutlook`).
- **Every way of saying it** (`/v1/limits/forecast/compare`): 0.9's chart icon, shown on hover in
  each limit's header beside the share button, opens 0.9's "Compare models" sheet, also where the
  forecast is withheld (the sheet says why); so does a click on the forecast chip
  (`ForecastCompareView`, `ForecastComparison`). The sheet's chart is its own, drawn as 0.9's was
  (`ProjectionChart`): zoomed from a quarter of the stretch ahead before now to where the lines end, the even pace grey and dashed across it, a dashed line at now, the card's line
  coloured by pace, and each drawn model dashed from now to where it has the limit at the reset in
  its identity colour, the dashboard's on top and stronger. The first port drew these on the
  dashboard's whole-window chart, where they lay on top of each other; the dashboard's chart is
  untouched. "Chosen by record" has no row of its own, as it is always one of the others: the one
  it took carries "on the dashboard". Below, every model in one list, best first, those without a
  record last, each with its number at the reset, its range and how far it was typically off at this
  point of a window. A click on a row draws or hides its line, ten at most; it opens with the
  dashboard's and the best three. Its whole job is the uncertainty, so the ranges stand there
  directly. 0.9's "Well behind" fold is not there: the daemon gives no such verdict, and eight rows
  need none. A row says instead where a model beat the average pace. What was learned is in
[`research/intelligence-engine.md`](research/intelligence-engine.md),
[`research/forecast-ensemble.md`](research/forecast-ensemble.md),
[`research/predictions-redesign.md`](research/predictions-redesign.md) and
[`../research/`](../research/ARCHIVE.md). How they are shown is decided: a point, the range one step in
(`AGENTS.md`).

The setting for how costs are worked out is gone for good. Costs are worked out from tokens and the
price at the time.

## Tooltips in the menu

`NSMenu` shows none for a view in it, neither SwiftUI's `.help` nor AppKit's own. It was built both
ways and measured (`make verify-tooltip`): the pointer was on the row and no window came. Only a menu
that is not an `NSMenu` would have them, which changes how the menu bar looks and hands over to its
neighbours. That is the owner's to decide, and nothing to try again.

## Looking at it without a screen

`make render-live` and the README's pictures run the app against a daemon: the real one, which a client
cannot write by looking, or one on an invented history (`bin/dev-invented.py`). The socket is the only
thing that differs.
