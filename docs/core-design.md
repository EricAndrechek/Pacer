# Pacer core: one engine under every UI

**Status: draft for the owner's review (2026-12-18).** Nothing here is built.
Decisions marked **[decided]** were made by the owner that day; the rest is a
proposal. Evidence: [`research/claude-code-data-sources.md`](research/claude-code-data-sources.md)
(what Claude Code sends) and the macOS background-agent tests (results below).

## What changes, and why

Pacer becomes a Rust core (a daemon and a command line) that owns collection,
the store, the pace rules, settings, notifications and updates. Every UI is a
client of it and optional.

- **Resource use.** Today's app holds 480–620 MB with a window open, and most
  of the hard performance work has been fighting SwiftData and SwiftUI's
  refresh behaviour. The core should sit well under 100 MB in steady state.
- **Platforms.** Linux (with or without a full Claude login), and Windows
  later, from the same code.
- **Sources Claude Code itself offers.** A login made with `claude
  setup-token` cannot use the usage endpoint at all, and pushed data is
  clearly permitted. The core takes tokens and limits from Claude Code's own
  OpenTelemetry, statusline and headless output, and polls only where a full
  login exists.
- **Sync later.** The data is shaped so that combining two machines is a
  merge, without building any sync now.

## Decisions [decided]

1. In stages: headless Linux first; the Mac moves onto the core once the core
   matches it. No big-bang rewrite.
2. Linux v0 ships without forecasts; the engine is ported later.
3. Rust for the core, in this repo (a `core/` workspace).
4. Every machine runs its own Pacer. Nothing is sent to a shared Pacer. The
   gate stays correct because the server's percentages, and the burn read
   from them, are already account-wide.
5. The keychain and usage endpoint stay an optional source on the Mac.
   `settings.json` changes are one opt-in that shows the diff.
6. The macOS daemon is a login agent (`SMAppService.agent`), replacing the
   crash relauncher. A DMG install's first launch registers it and sets
   everything up on one screen; today's "nothing registers until you flip a
   switch" rule goes.
7. Linux ships through an install script and Homebrew; distro packages later.
   Script installs update themselves by default, with a switch.
8. No rollback machinery on any platform.
9. The desktop toolkit for Linux and Windows is chosen at stage 5.

## The pieces

| Piece | What it is | Ships |
| --- | --- | --- |
| `pacer` | one Rust binary: the daemon (`pacer daemon`) and the command line | everywhere |
| statusline step | a tiny `#![no_std]` binary, or a few lines in a user's own native statusline | where the statusline is used |
| Pacer.app | SwiftUI menu bar and dashboard, widgets: clients of the core | macOS |
| desktop UI | tray and window, toolkit to be chosen | Linux, Windows (stage 5) |

On the Mac the Rust binary sits in the app as `Contents/MacOS/pacerd`
(`pacer` would collide with `Pacer` on a case-insensitive disk); the `pacer`
command on PATH links to it.

## Where data comes from

| Data | Source, in order of preference |
| --- | --- |
| Per-request tokens, cache tiers, cost, latency, tools, errors | OpenTelemetry push to the daemon, ~2 s after each request, `claude -p` included |
| 5h / 7d limits | statusline step; usage endpoint with a full login; on a setup-token box running only `claude -p`, Pacer's own small check (below) |
| Per-model weekly limits | headless `usageScopes`; usage endpoint |
| Other accounts' room, readings while nothing runs | usage endpoint, full login only |
| Session name, folder, prompt-cache state | statusline step |
| Everything before setup, and the check on all of it | JSONL transcripts (backfill and reconciliation) |

Rules the measurements impose:

- A response's limit reading shows usage from *before* that response, and
  Claude Code's percentage can sit one point under the endpoint's. A reading
  is stored with its source and time; near a safe limit the core treats a
  Claude Code reading as up to one point low.
- The first statusline render of a session has no limits; a headless run on
  a setup-token box renders no statusline at all, and prints limits only with
  `--output-format stream-json --verbose`. **Proposed:** the daemon sees the
  run's requests through OpenTelemetry and, when its last reading is old,
  starts one minimal `claude -p` of its own and reads the limits from that
  (about 400 tokens). Only while requests are arriving, so it never opens a
  5-hour window on an idle machine; never more often than every few minutes;
  with a switch. A `pacer run -- claude -p …` wrapper is not needed: it would
  have to add those flags and translate the output back.
- The JSONL stays the ground truth. Pushed data gives freshness; a scan on
  start and on a slow cadence reconciles, so nothing missed while the daemon
  was down is lost.

**OpenTelemetry setup.** The daemon listens on loopback only, on a Pacer
port (not the standard 4318, which may be someone's collector). Setup adds
Claude Code's telemetry environment variables to `settings.json`, with a
random token in the OTLP headers so another local user cannot post. If an
endpoint is already configured, Pacer offers to sit in front and forward
everything unchanged, or to leave it alone. Prompt text is dropped at the
receiver even if the user has turned prompt logging on.

## Data: facts, derived data, settings

### Facts

Facts are what was observed. They are written once, keyed by an id that is
unique everywhere, and never edited.

- **Request:** key = request id, plus the message id when known. The same
  request carries the same id in OpenTelemetry and in the transcript (checked:
  3 of 3 matched), so both sources land on one row. On a real 1.66 M-row
  store, five request ids carried two messages, hence the message id in the
  key; 131 rows had no request id. Those stay local and never sync.
- **Limit reading:** key = account, window, source and time bucket, because a
  reading has no id of its own.
- **Session event:** start, name change, end, folder.
- **API error / limit hit.**

When two copies of one request disagree (the transcript writes a streamed
message several times), the existing precedence decides: the finished copy,
else the larger output, else the earliest. That rule gives the same answer in
any order, so merging facts from two machines can never conflict.

A fact holds only fields that cannot change: UTC time, token counts by tier,
model, raw folder, session id, Claude Code version, machine id. Two more
things only this machine knows are written as facts of their own when first
seen: the git remote of each folder, and which login was active when. A setup
token names no account anywhere, so `pacer setup` asks for a name; the account
is linked to requests, never written into them, so naming or merging accounts
later rewrites nothing. Not in a fact: the local
date (time zones differ), the cleaned-up project path, or any cost: an earlier
review of the sync design found those get rewritten in place, and two
machines would overwrite each other forever.

### Derived data

Costs, daily and project totals, rollups, forecasts. Always rebuildable from
facts, never synced. Cost uses the price in effect when the request was made.

### Project identity

Each request keeps the raw folder it ran in. Projects are grouped by a key:
the repository's remote (`git:<host>/<owner>/<repo>`) or, without one, the
local path. The same repository on two machines is then one project.

### Settings

Owned by the core, read and written through it by every UI and by `pacer
config`. Each setting has a scope (this machine, this account, everywhere) and
a changed-at time, so a later sync knows what travels, and the latest change
wins.

### One record format

A versioned JSON Lines record per fact and per setting, used for export,
import and backup now, and as the wire format if sync comes. Nothing is ever
deleted from raw history.

### Sync, later

Settled now, because stored history cannot be fixed afterwards: the keys, the
machine id, the git remote, the account link, and which settings travel. Left
open: the transport, encryption and pairing, which only move these records.
[`ios-multidevice-sync.md`](ios-multidevice-sync.md) chose iCloud, which
Linux cannot use, so its data rules carry over and its transport does not.
Credentials never sync. Stage 2 proves the shape: export from two machines,
import both in either order, twice, and get identical totals.

## Store

- SQLite in WAL mode. **One writer, the daemon**; the app, widgets and CLI
  read. No SwiftData.
- On the Mac it lives in the App Group container, which the widgets can read.
  On Linux, in `$XDG_DATA_HOME/pacer`.
- Only the daemon migrates; a reader refuses a newer schema and says so.
- The DuckDB archive's role is settled in stage 2 by size and speed
  measurements.
- **Targets**, measured on a real store: daemon under 100 MB footprint, near
  zero CPU when Claude Code is quiet.

## Interface

- **A Unix socket** in the data directory (owner-only permissions): HTTP with
  today's `/v1` routes, so agents, the `pacer` skill and scripts keep working.
  A separate datagram socket takes statusline bytes.
- The optional network API keeps its rules: the user chooses whether it is on
  and whether it needs a token.
- The CLI talks to the daemon; with no daemon it reads the store directly.

## Statusline step

Requirements and measurements are in the research doc. In short:

1. No statusline yet: Pacer's binary is the statusline.
2. A native statusline: a few lines in it send the raw bytes to the datagram
   socket. Microseconds.
3. Anything else: Pacer's step in front reads the bytes into a fixed buffer,
   sends them with a non-blocking send (dropped if the daemon is away), and
   replaces itself with the user's command (`execve`), the exact bytes on
   stdin. It costs one process start, about half a millisecond.

It never parses JSON, allocates, writes a file or touches the network. The
setting falls through to the user's command with shell built-ins if Pacer's
binary is missing. Parsing happens in the daemon; unknown or missing fields
are counted by name and reported once per Claude Code version.

## macOS

From tests on macOS 15.7, 26.6 and 27.0 (a signed, notarized app with a Rust
daemon; the chosen layout behaves the same on all three except where noted):

- **Where the daemon lives:** `Pacer.app/Contents/MacOS/pacerd`, signed with
  the app's own bundle identifier. Only then can the daemon post
  notifications, under the app's name and icon, with one Notifications entry
  and one permission. A daemon with its own identifier is refused; a bare
  helper elsewhere crashes; a separate helper app shows a second name.
  Fallback, also proven: the daemon starts the app's own executable to post.
- **Registration:** register when the status is `notRegistered` **or
  `notFound`** (a fresh install reports `notFound`). Never unregister on an
  update. A changed agent file takes effect only after unregister then
  register, which does not re-show the notice.
- **What the user sees once:** one "can run in the background" notice (macOS
  draws a system icon on it for every app) and one Login Items row with
  Pacer's icon. Updates showed neither again.
- **Turning it off** in Login Items also quits the app on macOS 27; on 15 and
  26 the app stays open and sees the change live. Registering while it is off
  fails, so the app links to the switch instead.
- **Keychain:** read through `/usr/bin/security`, silent, as today. The
  keychain API would prompt with the executable's name. Anthropic has said it
  is tightening this item, so a failed read means "unavailable", never a
  retry loop.
- **Setup screen** on first launch, one pass, each row live, with a direct
  link wherever macOS needs System Settings:
  - the background agent;
  - notifications;
  - the `pacer` command (one password prompt, only where `/usr/local/bin`
    belongs to root);
  - the Claude Code hookup, with its diff.
- **Login:** the daemon collects from login on. "Open at Login" becomes only
  whether the menu bar app opens too.

## Linux

- One binary in `~/.local/bin` and a systemd user service; on a headless box,
  lingering enabled so it runs with nobody logged in. No root.
- **Full logins** work as on the Mac: the usage endpoint, several accounts,
  following cswap. Claude Code keeps the login in
  `~/.claude/.credentials.json` or the desktop keyring (libsecret); Pacer
  reads, never refreshes. The newer `.credentials.json.sealed` form is still
  to be examined.
- **Setup-token boxes** hold no Pacer credential at all.
- `pacer setup` shows the diff and asks; `--yes` is the consent for
  provisioning scripts.
- **WSL2** is the stopgap for Windows: it is a Linux install. Claude Code
  running natively on Windows is not seen.

## Windows (later)

A winget package, the daemon as a per-user process started at sign-in (a
service would run as another user, without access to the person's Claude
files), toast notifications.

## Releases and updates

- **Build and packaging:** `dist` (formerly cargo-dist) from the existing
  tag-triggered release: Linux binaries, tarballs, the install script, the
  Homebrew formula, later the Windows installer. nFPM for deb and rpm when
  wanted. The Mac keeps its own build, DMG and cask, with the Rust binaries
  built inside the Xcode release.
- **One updater in the core** for Linux (and later Windows): the daemon checks
  a feed on the site every few hours; `pacer update` does it now. It verifies
  Ed25519 **and** ML-DSA signatures, renames the new binary over the old in
  one step, and asks systemd to restart the daemon. The feed supports phased
  rollouts, and pulling a release is an edit to the feed.
- **On the Mac, Sparkle replaces the whole signed bundle.** The daemon runs
  Sparkle's command-line updater when no window is open, notices the new
  version, finishes its work and exits; launchd starts the new one.
  Permissions follow the signing identity, not the files.
- **Who updates itself:** only our release builds have the updater compiled
  in. Script installs do it automatically. A binary downloaded by hand gets
  `pacer update`, and automatic updates only once turned on. Homebrew, distro
  and source builds never self-update: `pacer update` says what to run
  instead. The Mac cask already declares `auto_updates true`.

## Telemetry

- The daemon is the only process that sends, through one door with the
  existing scrubber, budget and consent rules
  ([`telemetry-plan.md`](telemetry-plan.md)). The CLI and the statusline step
  never send; they append to local logs the daemon reads.
- Both switches live in the core's settings, on by default on Linux as on the
  Mac, and `pacer setup` says so **[decided]**. Off means nothing leaves.
- Field-name drift in Claude Code's output is a deduplicated problem report:
  names only, never values.

## Stages and their gates

1. **Design and epic.** This document, approved.
2. **The core, headless on Linux.** Sources, store, gate, status, wait,
   report, setup, updates. No forecasts: the gate's safe limit needs only
   readings and burn. Its forecast pause (`--eta`) and the live estimate
   between readings wait for their own ports; until then the gate says it
   runs without them.
   *Gate:* on one frozen real `~/.claude`, the core and today's Swift ingest
   agree row for row on ids and every token field, and on daily totals;
   hand-computed price fixtures pass; gate verdicts match on recorded
   readings; the statusline step meets its instruction budget.
3. **The Mac moves onto the core.** The daemon runs beside today's app first,
   into its own store, compared daily; then the app and widgets read the core
   and SwiftData goes. Every existing raw sample is imported.
   *Gate:* identical numbers on real stores over a soak; memory and CPU
   measured before and after.
4. **Forecasts in the core.** Until then the Mac app runs its forecast engine
   on the core's data.
5. **Desktop UI for Linux and Windows** (a toolkit spike of GPUI, Tauri and
   Slint, tray support first), then sync.

0.9.x maintenance continues throughout.

## Open questions and risks

- macOS 27.3, if it can be tested on this host.
- Headless setup-token boxes: the owner's yes or no on Pacer's own small check.
- Anthropic tightening the keychain item would end endpoint polling on the
  Mac for every third-party tool. The pushed sources then carry Pacer alone,
  without other accounts' room.
- OpenTelemetry field names and the statusline JSON are not a stable contract;
  the daemon must notice drift fast.
- The store migration (about 1.7 M rows on the largest known store) must be
  quick and restartable.
- Update-check traffic counts toward the site's daily request limit: a check
  every 6 h is 4 requests a day per machine.

## Not doing

Rollback of updates; a `.pkg` installer (it cannot skip the setup screen, and
adds root scripts and password prompts; possible later for managed Macs);
running `brew upgrade` for the user; a shared Pacer for several machines; any
change to how Claude Code logs in or refreshes tokens.
