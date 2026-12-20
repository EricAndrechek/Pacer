# The Mac app on the Rust core

The design of stage 3 of [`core-design.md`](core-design.md). Decided on 2026-12-19: one clean
rewrite on a branch (`mac/core`), used on the owner's Mac for some days, released as a new major
version. No forecasts until the rest works; then they are written in Rust, in the core.

## The rule for everything here

**The daemon knows, the app shows.** The app and the widgets open no store, read no transcript, ask
no server about limits, work out no cost and judge no alert. If a screen needs a number that the
daemon does not give, the daemon learns to give it, and then Linux has it too.

Two things follow. Nothing is built twice, so two places can't disagree. And nothing is built that
only serves the move, except the import of the old history, which every Mac needs once.

## The parts

| Part | Does |
| --- | --- |
| `Contents/MacOS/pacerd` | the Rust program: daemon, and `pacer` on the command line by its link. Signed with the app's identifier, started at login by macOS (`SMAppService.agent`) |
| `Pacer.app` | menu bar, window, setup, updates (Sparkle). A client of the daemon's socket |
| Widgets | draw from one file the daemon keeps in the App Group container |

**Quitting the app closes the menu bar icon and the window. The daemon goes on counting**, posts
notices and answers agents. The switch "Keep counting in the background" in Settings ends that;
then the app starts the daemon itself and stops it when it quits. The same happens where the person
has turned the login item off in System Settings.

**One version.** App and daemon come in one bundle. The daemon ends itself when its own file was
replaced, and macOS starts the new one; the app checks the version when it connects and asks for
a restart if they differ.

## How the app gets its data

- `PacerClient`, a new module in the Swift package: HTTP over the Unix socket, typed answers, no
  knowledge of any view. Tested against recorded answers that the Rust tests also check.
- One stream tells what changed, as a revision for each topic (usage, limits, accounts, projects,
  sessions, settings). Nothing polls.
- One observable, `CoreFeed`, on the main actor holds those revisions. It takes the place of
  today's seven write signals and goes through `ViewRefreshGate`: while every display sleeps or the
  screen is locked, what is drawn is not read again.
- A card reads in `.task(id:)`, keyed on its topics' revisions and on every input (account, range,
  day). It reads off the main actor, gets plain values back and assigns them in one turn. It keeps
  showing the last answer until the next one is there.
- When the daemon does not answer, the window says so in one line with one button, and the last
  numbers stay with their age.

The rules of `AGENTS.md` for state, clocks and redraws stay. Those about `@Query`, `ModelContext`,
rollups, `@Model` names and migrations go with the code they are about.

## What people set up

Everything that decides a number or a notice is a setting in the core's store, so that every client
sees one truth. What is only this Mac's look stays in the app's defaults (menu bar style, chips,
ranges, sorting).

| Setting | Value | Holds |
| --- | --- | --- |
| `project.pair/…` | two projects are one, or stay two (exists) | everywhere |
| `project.color/<project>` | `hex` | everywhere |
| `project.budget/<project>` | `day_usd`, `week_usd`, `on` | everywhere |
| `collection/<id>` | `name`, `hex`, `order`, `projects`, `inside` (other collections), `except` | everywhere |
| `collection.folders/<id>` | folders whose projects belong to it | this computer: a path means something on one only |
| `alert.limit/<agent>/<limit>` | the percentages to say something at, and `on` | everywhere |
| `alert.rule/<id>` | `name`, `metric`, `above`, `account`, `on` | everywhere |
| `alert.day_cost`, `alert.reset`, `alert.early_reset`, `alert.day_summary` | the amount, `on`, the hour | everywhere |
| `alerts.on`, `alerts.muted_until/<agent>/<account>/<limit>` | | this computer |
| `api.port` | `on`, `port`, `address` of the local API; its token is a file, and never a setting | this computer |

An unknown field is kept and passed on, as everywhere in the core. Every shape, with an example and
what holds where nobody said anything, is in [`core/docs/settings.md`](../core/docs/settings.md).

## Alerts

The daemon judges them, after each write that can change one, and remembers what it has said, so
they come whether or not the app is open. The rules and the words are today's: one notice for each
limit and account until it resets. `pacerd` posts under the app's name (tested, see
`research/macos-background-agent.md`). "About to hit the limit" needs a forecast and comes back
with it.

## Widgets

The daemon writes one file into the App Group container when something in it changes, whole and at
most every few seconds: today's totals, the daily series, each account's limits, the newest
session, the top projects, and what the widget's own settings can offer. The widget reads the file
as it read the store. An older or missing file draws the empty state.

## The old data

`pacer import mac-store` (in the daemon, run once by setup) copies requests, limit readings, who was
logged in, and what people set up. It only reads the old file, checks its totals against it, can be
stopped and run again, and says what differs. Until it is through, the window shows what is already
there and one line about the rest. The old file stays until the person presses "Free this space" in
Settings, which names its size.

- Work from before Pacer watched logins stays with the account the app gave it, marked as imported.
- Every project list stays as it was: what the app showed as one project stays one. New folders
  follow the core's rule, by repository.

## What is not there at first

Everything that says how it will go on: the projected line and range on the pace card, "may hit the
limit", the month's outlook, the advisor's badges, the prediction details and model comparison, the
live estimate between readings, `pacer gate --eta`. The pace card shows what was used, the even
pace, and when it resets. Views made only for forecasts are deleted, not hidden: Rust forecasts get
views made for what they answer.

The setting for how costs are worked out goes too. Costs are always worked out from tokens and the
price at the time.

## What goes

The scan, the parser, the store and its 33 models, the rollups, the DuckDB archive, the poller and
the token lanes, the price ledger, the live meter, the forecast engine and its networks, the local
API server, the Swift `pacer`, the crash relauncher, and their tests: more than 80,000 of the
104,000 lines in `PacerCore`, and the 26 MB that DuckDB adds to the bundle. Their hand-computed cases move to the core
where it does not have them yet.

## Looking at it without a screen

`make render-live` and the README pictures run the app against a daemon: the real one for
`render-live` (a client cannot write by looking), one on an invented store for the pictures. The
socket is the only thing that differs.

## The order of work

In the core, on `main`, each useful on Linux too where it can be:

1. `/login` on a Mac, the import, the answers for screens, Claude Desktop's sessions (being built).
2. Settings above, with the routes to change them, and their import.
3. Alerts and the Mac's notifier.
4. The widget file. The local API as people have it: address, token, `/metrics`.
5. The bundle: universal build, signature, the agent, restart after an update, CI on macOS.

On the branch `mac/core`:

6. Delete first. What then does not compile is the list of what is left to do.
7. `PacerClient` and `CoreFeed`.
8. The menu bar and the dashboard; then History, Projects, Models and their sheets; then Settings
   and the setup screen; then the widgets.
9. Renders, pictures, telemetry: the app and the engine each tell of themselves, under the app's two
   switches (`docs/telemetry-plan.md`, "Since Pacer 1.0").

## When it is ready

- On the owner's Mac, on the same history: the same tokens and cost for each day and model as the
  last 0.9 release, each difference explained.
- Some days of ordinary use without a wrong number, a missed notice or a hang.
- Memory and CPU of app and daemon together measured against 0.9.23, which held 485 MB sixteen
  minutes after a start on that history, about half of it the scan and the archive.
- An update from 0.9 through Sparkle on macOS 15, 26 and 27, in virtual machines.
