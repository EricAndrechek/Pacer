# The window on Linux and Windows

A tray icon and a window for Pacer where there is no Mac app: `pacer-window`, in
`crates/window`, drawn with [Slint](https://slint.dev). Decided by the owner on 2026-12-23, after
`research/linux-ui/` on the branch `exp/linux-ui`. The Mac app stays SwiftUI. Nothing of this is
released yet.

## The rule

**The engine knows, the window shows**, as in [the Mac app](../../docs/mac-app-design.md). The
window opens no store, reads no transcript and works out no cost, level or alert. It asks the
daemon's [API](api.md), draws what it says, and changes a setting only by asking the daemon to.
A number the window needs and the API does not give is a change to the daemon, not to the window.

## What it shows

One window, two pages: the dashboard and Settings.

**The dashboard**, as the Mac's, in its words and its order:

- **Today.** What today cost on every account, "$12.3", the one number of the card (the exact sum
  in its tooltip); under it, how that compares with days like today by this hour ("1.6× usual
  Thursday spend", orange from 1.3×, red from 3×), where the daemon says it
  (`/v1/usage/compared`), and today's tokens, "799K tokens", every kind of them counted as the Mac
  counts them.
- **Now**, beside Today: what the last hour cost as a rate ("$34.8/hr", the last 60 minutes, asked
  again each minute, as the Mac's `HappeningNow` does), a "live" chip while a session was used in the last ten
  minutes, and under it the session used last ("storefront · 1.9 hr session · $39.0") or, with
  none running, the tokens of the hour. From `/v1/usage` of that hour and
  `/v1/sessions`; where nothing was spent, "Nothing running." and when it last was.
- **Rate-limit pace.** For each account that has limits, in the order the daemon gives them, its
  limits side by side, the shortest first and each model's own after the others of its length.
  Each block has the account's name above it, "signed in" by the one Claude Code uses, and what
  it has used all told, "24,565 turns · Jun 10 – Sep 18" (`/v1/usage?by=account`). Each limit has:
  - its name, from `label` (a limit is data: no window is named in the code);
  - "resets in 2 hr. · 9:14 PM", the time left and the clock time of its reset;
  - how full it is, "42%", and beside it, smaller, where an even pace would be by now, "/ 31%";
  - its chart: the readings since the window began, the even pace as a **solid blue** line from
    0% at the start to 100% at the reset, and a dot where it is now; a silence in the readings
    breaks the line rather than drawing across it. The levels 0, 50 and 100% are labelled on the
    right; the 5-hour window's hours are clock times ("1p 2p 3p", or 24-hour where the locale
    says so) and the weekly windows' days are names;
  - "read 3m ago", how old the newest reading is, and the chips the Mac has: how fast it is rising
    from the last half hour's readings ("+4.0%/hr"), "at the limit", "reset early Thu 3 PM", and
    after a reset with no reading yet, "Awaiting first sample of new cycle".

  The number has the colour of `UsageBand`: green below 50%, yellow below 75%, orange below 90%,
  red from there. The line and the dot have the Mac's `PaceBand`, which compares a reading with
  the even pace at the same moment: red from 90% or more than 15 points above the pace, yellow
  more than 5 points above it, green more than 5 below it, and otherwise the primary colour (dark
  in light mode, light in dark mode). A stretch has the colour of its earlier reading.

Point estimates only. Ranges, when forecasts come, go in a tooltip. **No number is printed twice
on a page:** the cost is in Today and nowhere else, a percentage once in its column.

**Settings.** The switches that everybody has and a window can offer plainly, each one setting
of [settings.md](settings.md), shown as the daemon answers and changed with one `PUT`:
alerts on this computer (`alerts.on`), "when a limit resets" (`alert.reset`), "when a limit
resets early" (`alert.early_reset`), and asking the provider for the limits (`online.limits`).
Then About: the version, the licence, where the source is.

Light and dark follow the system (`PACER_WINDOW_THEME=light` or `dark` says otherwise). The
colours are the Mac's system colours, the fonts the desktop's own, the controls Slint's
`cupertino` style.

## How it reads the engine

- **Where.** On Linux the socket `pacer.sock` in Pacer's data folder: `PACER_DATA_DIR`, else
  `$XDG_DATA_HOME/pacer`, else `~/.local/share/pacer`, as the daemon finds it. On Windows, which
  has no such socket in Rust's library, the port: `http://127.0.0.1:7223` unless `PACER_API` says
  another, with the token from the file `api-token` in that folder if there is one. The port is
  off until somebody turns it on (`api.port`), and without a token it does not answer settings,
  which the window then says.
- **What.** `/v1/accounts` (names, order, who is signed in), `/v1/limits` (every account's
  limits), `/v1/limits/readings` with `stretch` for each chart, `/v1/usage` of today and
  `/v1/usage/compared` for Today, `/v1/settings` for Settings. All of it on a thread of its own;
  the window only receives what to draw.
- **When.** One connection to `/v1/changes` for as long as the program runs. Each event names its
  topics, and only what they name is asked again: `limits` the limits and charts, `usage` Today,
  `accounts` both, `settings` Settings. Nothing polls.
- **Only what is shown.** The tray shows the limits and what today cost, so without a window
  only `/v1/limits` and today's `/v1/usage` are asked: not the charts' readings, the Now card,
  the accounts' totals, the comparison with other days or the settings, and the end of a minute
  asks nothing. A window that opens asks for everything at once (it ends the wait on
  `/v1/changes` and begins as after a start), and shows what was known last until the answers
  are there.
- **A chart grows.** The readings of a week are the longest answer there is, 0.5 to 1 MB for one
  login. They are asked whole when a window opens, when a limit is new or in another cycle, and
  every half hour. In between, an account none of whose limits was read again is not asked, and
  one that was is asked for what came since the last reading that the window has, two minutes
  before it for one that was told late. The line is thinned as the daemon thins an answer with
  `stretch`, so that it does not become every reading of the week.
- **The clock.** "Resets in", "read 3m ago" and where the even pace is move with time, and no event
  says so. They are drawn again once a minute from the answers already there, without asking, and
  only what then reads differently is given to the tray and to the window: an answer or a minute
  that changes nothing that is shown draws nothing. Three
  moments do change answers, and the daemon tells none: a reset, the end of the day and the end
  of each minute (the Now card). At those the window asks again, once, for each that has passed
  (after a suspend, more than one; at midnight, two at the same instant).
- **No engine.** While nothing answers at the socket, the window says "Pacer's engine is not
  running." with the command that starts it, and the tray says the same. The numbers it had stay,
  with their ages, under "Pacer's engine is not answering". It tries again every few seconds,
  which is a connection that fails at once, and draws everything anew when one answers: a daemon
  that began again has new revisions.

## The tray

A StatusNotifierItem over D-Bus on Linux (`ksni`, no GTK): KDE, Xfce, sway's bars, and GNOME
with the AppIndicator extension show it. `tray-icon` on Windows.

- **The icon** is a ring filled as far as one limit is used, in its `UsageBand` colour: of the
  account that is signed in, the limit nearest its end, which is the one used the most (the sooner
  reset first where two are level). Its tooltip names it: "5-hour 42% · resets in 45 min".
- **The menu**, as the Mac menu bar's dropdown:
  - for each account, its name where there are several; a row for each limit, "5H  42%", and
    one line of when they reset, as the Mac's caption has it: the full ones first, then the one
    used most, "5-hour resets in 45 min · 7-day resets in 3 days";
  - "Today  $12.3";
  - Open Pacer, Settings…, Quit Pacer.

  The rows are text: a menu over D-Bus has no bars. Before the first answer the tooltip is
  "Pacer — collecting…".

## Lifecycle

- One process, `pacer-window`, with the tray and, while it is open, the window. It starts with
  the window open; `--tray` starts it without, as a login item would.
- **Closing the window leaves the tray.** The window is dropped, and with it what it drew with.
  Open Pacer brings it back, Settings… brings it back on Settings, and Quit Pacer ends the
  program. The daemon goes on counting in every case: it is another program, which the window
  never starts or stops.
- Where no tray can be shown (no StatusNotifierWatcher on the bus), closing the window ends the
  program, as nothing would be left to bring it back.
- One at a time: a second `pacer-window` on Linux tells the first to open its window and ends
  (a socket in `$XDG_RUNTIME_DIR`).

## The licence split

- Slint is used under the **GPLv3**, its free option. There is no "Made with Slint" badge and no
  AboutSlint widget.
- `pacer-window` is its own crate and its own Cargo workspace (`crates/window`, with its own
  `Cargo.lock`), outside the engine's. Pacer's own sources there keep the MIT licence of the rest;
  **the program as it is built and given out is GPL-3.0 as a whole.** It comes with the GPL text
  (`crates/window/COPYING`) and its own `licenses.txt`, made by `cargo xtask licences window`
  from what it links on Linux (x86-64 and ARM) and Windows, and says in About, in `--help` and in
  `pacer-window --licenses` (which prints that file) that the source is at
  <https://github.com/EricAndrechek/Pacer>.
- **Nothing else links Slint.** `pacerd`, the `pacer` command, the statusline step, the widgets
  and whatever the Mac app bundles stay MIT. `cargo xtask check` fails when the engine's
  `Cargo.lock` has a crate of the toolkit or the trays, when a release program links anything
  under a licence not on its list (GPL is not), and when `pacer-window` uses any crate of this
  repository but `pacer-api` and `pacer-domain`.
- **The forecasts stay out.** The window does not link `pacer-forecast`, the forecasting networks
  or their weights, whose licence has a condition GPL can't carry. It only reads the daemon's
  answers.
- Every crate the window links is under a licence GPL-3.0 can include (the list is in
  `xtask/src/licences/spdx.rs`: the engine's list, and for the window alone GPL-3.0 where a crate
  offers nothing else, which is Slint, and the Boost licence of two clipboard crates on Windows),
  and `cargo xtask check window` fails on any other, on a `licenses.txt` out of date, on any use of
  this repository's crates but the two, and on network code in what it links.

## Where it lives

`crates/window`: `src/engine.rs` asks the daemon, `src/feed.rs` follows `/v1/changes` on its own
thread and asks again what changed, `src/answers.rs` reads the answers, `src/screen.rs` turns them
into what is drawn (rows, percentages, colours, countdowns, chart points, the tray's rows) with
the words of `src/words.rs`, `ui/window.slint` draws it, `src/tray/` is the tray, `src/app.rs` the
lifecycle and `src/single.rs` the one-at-a-time socket. `screen.rs` knows nothing of Slint, so its
tests are plain and fast; `tests/answers.rs` runs them against the answers recorded in
`crates/pacer/tests/screens`.

Its CI is a job of its own on Linux (`.github/workflows/window.yml`): format, clippy, the tests
(with a session bus, for the tray; the window drawn from recorded answers by Slint's software
renderer, light and dark, into `target/pictures`), clippy for Windows, which compiles all of its
Windows code without linking it, and `cargo xtask check window`. The engine's job neither builds
nor downloads any of it.

## Packaging, later

Not built now. One binary per platform, beside the daemon rather than in it:

- **Linux:** the binary, a `.desktop` file and an icon, and an autostart entry (`--tray`) that
  `pacer setup` can offer. At login the session's StatusNotifierWatcher may not be on the bus yet
  when `--tray` starts: the tray is then not shown, and a program that was asked to stay in the
  tray has no window to fall back on. The entry has to start it after the panel (a delay, or
  `X-GNOME-Autostart-Delay`, or a retry of the watcher in the program) until the program waits
  for a watcher itself; in the release tarball beside `pacer`, and later a Flatpak, whose
  sandbox would need the socket's folder. The software renderer needs no GPU and only fontconfig,
  FreeType, xkbcommon and X or Wayland from the system.
- **Windows:** the binary, signed, with an installer that adds a Start menu entry and a login
  item; the daemon's own install on Windows comes first.
- Each package carries `COPYING`, the window's `licenses.txt` and the address of the source, and
  says the program is GPL-3.0.
