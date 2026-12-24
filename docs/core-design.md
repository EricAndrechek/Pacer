# Pacer core: one engine under every UI

**Status: approved by the owner to build (2026-12-18).** The Mac app has stood
on it since 1.0 ([`mac-app-design.md`](mac-app-design.md)); what is next is in
#682. Decisions marked **[decided]** are the owner's; change them only with him. Evidence: [`research/claude-code-data-sources.md`](research/claude-code-data-sources.md)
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
  clearly permitted. The core takes limits from a small plugin inside Claude
  Code and what no transcript has from its OpenTelemetry, and polls only where
  a full login exists.
- **Sync later.** The data is shaped so that combining two machines is a
  merge, without building any sync now.

## Decisions [decided]

1. Headless Linux first; the Mac moves onto the core once the core matches it.
   That move is one clean rewrite on a branch, used on the owner's Mac for a few
   days and released as a new major version (2026-12-19): no hidden trial, no
   second implementation to switch back to, no code that only serves the move,
   except the one-time import of the old history.
2. Forecasts are left out, on Linux and in the new Mac app, until the rest works
   cleanly on the core. Then they are written in Rust, inside it (2026-12-19).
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
10. While the core is built, the Mac app gets fixes and small improvements;
    large data or forecasting features wait for the core.
11. The first Linux version goes to the owner only, until its numbers match the
    Mac's. Releasing or announcing it needs the owner's word.
12. Sync of any kind is later.

## The pieces

| Piece | What it is | Ships |
| --- | --- | --- |
| `pacer` | one Rust binary: the daemon (`pacer daemon`) and the command line | everywhere |
| Claude Code plugins | one passes the limits on to Pacer, one pauses and wakes agents; each optional | where Claude Code runs |
| statusline step | a tiny `#![no_std]` binary, for when the plugin is not used | where Claude Code runs |
| Pacer.app | SwiftUI menu bar and dashboard, widgets: clients of the core | macOS |
| desktop UI | tray and window, toolkit to be chosen | Linux, Windows (stage 5) |

On the Mac the Rust binary sits in the app as `Contents/MacOS/pacerd`
(`pacer` would collide with `Pacer` on a case-insensitive disk); the `pacer`
command on PATH links to it.

## Where data comes from

| Data | Source, in order of preference |
| --- | --- |
| Per-request tokens, cache tiers, cost, errors | JSONL transcripts, 0.1–0.6 s after each answer with the daemon (measured) |
| Latency, and requests no transcript has (titles, summaries, sessions that keep none) | OpenTelemetry push to the daemon, 0.3–1.5 s after each answer (measured), `claude -p` included |
| 5h / 7d limits, and which account | the plugin, or the statusline step (no account); usage endpoint with a full login |
| Per-model weekly limits | the plugin; usage endpoint |
| Other accounts' room, readings while nothing runs | usage endpoint, full login only |
| Session name, folder, prompt-cache state | transcripts; the plugin |
| Everything before setup, and the check on all of it | JSONL transcripts (backfill and reconciliation) |

Rules the measurements impose:

- A response's limit reading shows usage from *before* that response, and
  Claude Code's percentage can sit one point under the endpoint's. A reading
  is stored with its source and time; near a safe limit the core treats a
  Claude Code reading as up to one point low.
- **Two ways to read limits; what arrives decides, not a guess at setup.** An
  account switch can turn the plugin off (an organization's settings come with
  the login), so a choice made once would go stale. Both pass on what they see,
  the daemon keeps one copy, and whichever still works after a switch carries
  on by itself.
  - *Plugin:* every response's limit headers and the organization id, in
    interactive sessions, `claude -p` and the Agent SDK; no extra call, no
    measurable delay, nothing printed, nothing added to the agent's context.
  - *Statusline step:* for older Claude Code, organizations that ban outside
    plugins, people who do not want a plugin, and as the way back if plugins
    lose this data. Someone who already has a statusline gets the step in front
    of it; someone who has none is not given one unless Pacer sees requests on
    an account with no limit readings, and then it offers it once.
  - *The account* comes from the plugin. Without it: the login file for a full
    login, the account switcher, then the reset time matched to a known
    account; a reading that fits none is kept without an account, not guessed.
  - *Neither runs* in safe mode, or where an organization allows only its own
    hooks. Tokens and cost still arrive (transcripts); limits
    then come from another session on the account or from the usage endpoint.
    `--bare` does not use subscription logins, so it has no limits to read.
  - *The usage endpoint* is asked by the daemon alone, with logins it reads
    from files and never renews, and by the Mac's rules: at most once per
    token in five minutes, whoever asks
    ([`core/docs/online.md`](../core/docs/online.md)).
  - A reading always shows its age. `pacer doctor` lists, per account, which
    source last reported and what is missing.
- The JSONL stays the ground truth, and is the first to say anything, too.
  OpenTelemetry only adds to it (decided 2026-12-18, when it turned out to be
  later than the transcript): what no transcript has, and how long answers took.
  A scan on start and on a slow cadence reconciles, so nothing that a transcript
  has is lost while the daemon is down.

**OpenTelemetry setup.** The daemon listens on loopback only, on a Pacer
port (not the standard 4318, which may be someone's collector), and each person
on a computer has one of their own. Setup adds
Claude Code's telemetry environment variables to `settings.json`, and only
together with the background service. A random token in the OTLP headers keeps
another local user from posting. It is in Pacer's folder and never in the
settings, which people keep in repositories. If an
endpoint is already configured, Pacer offers to sit in front and forward
everything unchanged, or to leave it alone. Prompt text is dropped at the
receiver even if the user has turned prompt logging on. (Built as
[`core/docs/telemetry.md`](../core/docs/telemetry.md) says. Sitting in front is
not built: until it is, Pacer leaves it alone.)

## Data: facts, derived data, settings

### Facts

Facts are what was observed. They are written once, keyed by an id that is
unique everywhere, and never edited.

- **Request:** key = the source that read it, request id, plus the message id
  when known. The same request carries the same id in OpenTelemetry and in the
  transcript (checked: 3 of 3 matched), so what both sources stored is counted
  as one request. Their copies stay apart in the store: which of them to believe
  is a rule that can still change. On a real 1.66 M-row store, five request ids
  carried two messages, hence the message id in the key. 131 rows had no request
  id: those go by the message's id, which is the same on every machine that has
  the transcript, so they travel like any other.
- **Limit reading:** key = account, window, scope (which model), source and minute, because a
  reading has no id of its own.
- **Session event:** start, name change, end, folder.
- **API error / limit hit.**

When two copies of one request from one source disagree (the transcript writes a
streamed message several times), the existing precedence decides: the finished
copy, else the one a newer version of the reader made, else the larger output,
else the earliest. That rule gives the same answer in any order, so merging facts
from two machines can never conflict. Every request says which version read it,
so a mistake in reading is corrected by reading the transcripts again, as long as
they are there.

A fact holds only fields that cannot change: UTC time, token counts by tier,
model, raw folder, session id, Claude Code version, machine id. Two more
things only this machine knows are facts of their own, recorded when first
seen: what git says about a folder (below), and which account a login belongs
to (the organization id from the plugin). The account is linked to requests,
never written into them, so merging accounts later rewrites nothing. Not in a fact: the local
date (time zones differ), the cleaned-up project path, or any cost: an earlier
review of the sync design found those get rewritten in place, and two
machines would overwrite each other forever.

### Derived data

Costs, daily and project totals, rollups, forecasts. Always rebuildable from
facts. Cost uses the price in effect when the request was made. Totals are kept
per UTC time slot, account, project and model, change by small additions, and
each change can be sent on, so a device that keeps no requests can follow them
(see the hub).

### Project identity

Measured on a real store: 40% of sessions use more than one folder, 93% of
folders ever used no longer exist, and 4.7% of requests ran outside any
repository.

- **A request belongs to the folder it ran in.** A session has a list of
  projects with shares, not one project. Subagents follow the same rule.
- **The first time a folder is seen, Pacer records what git says**: main
  checkout, worktree, subfolder, every remote, first commits, and whether it is
  a temporary folder. It may be gone tomorrow.
- **The project is computed from that**, so the rule can improve later without
  touching history: the `origin` address without scheme, user, password or
  port, host aliases resolved. Any password or token is removed before anything
  is written. Two logins to one server are one project,
  except for an ssh path inside a home folder, which is another place for each.
- **A folder can hold one repository after another.** What was done there belongs
  to the one that was there at the time. Git's own folder says when it was made:
  a rename never changes that, and a new clone always does. So a folder is looked
  at again each day and whenever a session that is new works in it.
- **A renamed repository** joins its old history automatically when the same
  checkout's address changed (the address is read again while the folder
  exists; today's app reads it once). When it could also be a fork or a copied
  template, both stay separate and a suggestion waits in the app and in `pacer
  projects`. It blocks nothing, any merge can be undone, and an answer holds
  for later folders too. It never merges on a folder's name.
- **No remote, or no repository:** the folder on that machine is the project. A
  parent folder holding several repositories is its own project; Pacer does not
  guess which one the work was for.
- OpenTelemetry carries no folder, so a request that no transcript has belongs to
  no project.

### Machines

A random id made with each store, never a hardware id, plus a name the user can
change. Kept: name, OS and major version, architecture, kind (Mac, Linux, WSL,
container), Pacer version, time-zone changes. Not kept: serial numbers,
hardware ids, network addresses, usernames. A store that finds itself in another
file or on a machine that looks different says so, with what it looked like
before and since, and keeps its id: a container whose data is kept looks like
another machine at every start. What is another file is told by when the store's
own was made and its number in the file system, never by the hardware. Two copies
of one store that are both used write under one id; which of them wrote what
shows by when each began. Boxes rebuilt daily
are grouped by a name given at setup. The id is not part of a request's key,
and is unrelated to the telemetry id.

### Settings

Owned by the core, read and written through it by every UI and by `pacer
config`. Each setting has a scope (this machine, this account, everywhere) and
a changed-at time, so a later sync knows what travels, and the latest change
wins.

[decided] **Every setting lives in one place, the engine,** the Mac app's menu
bar and its two privacy switches too (`menubar`, `telemetry.crashes`,
`telemetry.usage`); what a window looks like now and the app's own bookkeeping
stay in the app. **And they can be kept in a person's dotfiles:** the engine
writes every setting that was said to `~/.config/pacer/settings.toml` (XDG, on
macOS too) after each change, and takes in what is changed there, as a change
said then. The store stays the truth: a line missing from the file never
changes a setting (Pacer writes it back; `pacer config unset`, the app and the
API take one back), what a file that Pacer has no record of says fills only
what the store has no word of, and a line that cannot be used is said by its
line and left alone. Where nobody can say which came first, a no to telling
Pacer's makers wins: a switch turns on only by somebody who turns it. The
settings of one computer go under a table of its name, made that computer's by
the id of its store's file, so one file serves every computer and a copied
store has a table of its own. This is not sync: the file carries what a person
chose, never history. `core/docs/settings.md`, "The file", has the rules.

### One record format, and sync later

**What travels** (sizes from a real store, compressed): requests, 82 MB; limit
readings, 15 MB; and the small things that make them make sense: what git says
about each folder (921 rows), accounts, plan changes and when each login was
active (589), the user's merges, collections, names, alerts and settings, and
the machine. **What does not:** indexes, totals, file positions, change
history, prices (every machine gets the same list).

Plain JSON Lines, compressed with zstd, in small batches that never change once
written, one series per machine. Importing a batch twice, or in any order,
changes nothing; each names the one before it, so a gap shows. A setting
changed on two machines: the latest change wins. A deletion is a record too.

**The work is small.** Measured with a Rust prototype on 1,666,257 real
requests (M-series Mac): everything into SQLite with its index and hourly
totals, 2.3 s, 163 MB; 1,000 new requests from another machine into that store,
1 ms and 46 KB on the wire. The busiest day in the last month had 55,000.

**A hub, not only a folder of files.** A phone, a widget or a small box should
not rebuild totals, so something must keep them and push changes. The hub is
Pacer's own counting code running somewhere: it takes batches, drops repeats,
keeps totals and limits, and pushes each change. Every machine still has its
own store and works without it. Every day's totals ever, by project and model,
are 132 KB; hourly, 551 KB.

- *Self-hosted:* `pacer` in hub mode, one program with SQLite.
- *Own Cloudflare account:* a template with a Durable Object (SQLite, live push)
  and stored batches. The same code as WebAssembly is 136 KB and handles 2,000
  requests in about 1.2 ms on a Mac, against a free limit of 10 ms. One row per
  request would break the free limit of 100,000 rows written a day, so requests
  stay in batches there. Open: dropping repeats within that limit, and how
  updates reach a deployed template.
- *Another service:* the hub sits behind a small interface (send a batch, read
  totals, follow changes). Everything sent is append-only with a unique id and
  settings are "latest wins", so any service that ingests, keeps of each id the
  better copy and streams can stand in. Nothing is left out, unfinished requests
  neither (a fifth of a real history never shows its end), so one that keeps the
  first copy of an id has to be given every batch to count from. On a copy of a real archive, DuckDB gave
  daily totals over 1.66 M requests in about 10 ms and took 1,000 more in about
  6 ms, so behind such a service, with one process owning the file, it needs no
  separate totals table.
- *Not planned:* one we host; Postgres (one person's data does not need it);
  DuckDB's Quack as the sync itself (both ends must be DuckDB, no push, no
  offline merge, protocol not yet stable in 2.0).
- A box that will vanish sends as it works and at session end, and downloads
  only settings and current limits, never history.

**Settled now**, because stored history cannot be repaired: the keys, the
folder records, the machine id, the account link, the order rules. `domain` and
the counting code have no operating system in them, and CI builds them for
WebAssembly so it stays true. The hub, encryption and pairing are built later.
iCloud was looked at first ([`research/iphone-and-icloud.md`](research/iphone-and-icloud.md)), but
Linux cannot use it. Credentials never sync. Stage 2 proves the shape: export from two
machines, import both in either order, twice, and get identical totals.

Nothing is ever deleted from raw history unless the user asks.

## Store

- SQLite in WAL mode, behind one module. **Only Rust opens it**: the daemon
  writes, the CLI reads directly when no daemon runs, and the app and widgets
  ask the daemon. No SwiftData.
- On the Mac it lives in `~/Library/Application Support`, not in the App Group
  container: the plugin and the statusline step run inside Claude Code and write
  to the inbox there, and macOS asks "would like to access data from other apps"
  when a program outside a group touches its container. On Linux, in
  `$XDG_DATA_HOME/pacer`.
- The widgets are sandboxed. They draw from one small file that the daemon writes
  into the App Group container and replaces whole. To be tested on macOS 15, 26
  and 27.
- Only the daemon migrates; a reader refuses a newer schema and says so.
- The DuckDB archive's role is settled in stage 2 by size and speed
  measurements.
- **Targets**, measured on a real store: daemon under 100 MB footprint, near
  zero CPU when Claude Code is quiet.

## Modules and interfaces

Today's `PacerCore` is one module of 433 files in which database rows are the
objects the screens hold, so the median change touches 8 files in 5 folders.
The core is about twelve crates, and a crate can only use what its manifest
lists, so the compiler keeps the walls up:

| Crate | Owns |
| --- | --- |
| `domain` | facts, ids, the record format, pure rules (which copy wins, prices, gate arithmetic) |
| `ports` | the interfaces, in-memory test versions, and the tests every implementation must pass |
| `store-sqlite` | all SQL |
| `source-claude` | everything that knows Claude Code |
| `platform-native` | notifications, credentials, file watching, the system's products of matrices, per OS |
| `engine` | ingest, gate, alerts; sees only `domain` and `ports` |
| `forecast` | the forecast engines (stage 4) |
| `api`, `daemon`, `client` | the messages, the server, the client |
| `pacer` | the program; the only place implementations are chosen |
| `statusline` | the statusline step; depends on nothing |

- **Interfaces exist where there are two implementations now** (a test version
  counts) or certainly soon: store, usage source, notifications, credentials,
  clock, client, forecasts (`pacer_ports::Forecasts`, since stage 4). Pipeline
  steps, prices and transport are plain code.
- **They speak the domain**: "usage per day for this project", never a query.
- **The store is local and synchronous on purpose.** A remote store would not
  give sync: sync merges histories written apart, while a shared store is one
  history with two writers, and every answer would wait on a network. Sync
  belongs above the store, on the record batches.
- **One change signal**: each write returns a revision and what kind of thing
  changed; every client listens to that.

## Other agents

Nothing but Claude Code is supported now. Each provider is a self-contained
crate that depends on one small interface crate and nothing else of Pacer's, so
it can live in this repo or in someone's own, and is added with one line where
`pacer` lists its providers (then built in, not loaded at run time).

**A provider says what it knows; Pacer does the rest.** It gives its name and
icon, accounts, limits ("34 of 100 prompts, resets at midnight"), and, if it has
them, requests with tokens or cost. How it finds out is its own business.
History, pace, charts, alerts, the menu bar and sync come from Pacer and work
for any limit that has a level, a start and an end. Claude is written against
the same interface; what only Claude has (forecasts tuned on it, pausing agents)
is an optional extra. Checked by compiling a small version with Claude, a
Copilot monthly allowance and the Gemini app's daily prompt counts: one pace
function served all three. Today's app names Claude's two windows 1,145 times
in 109 files.

No provider that needs browser cookies or a product's private calls is included
for now (owner's decision).

Built in from day one, because stored data cannot be fixed later:

- every fact names the agent that wrote it, and every account says who bills;
- a limit belongs to an account and is data: id, window, unit, scope, which
  products draw on it, and what happens at the end (blocked, or a budget, then
  blocked). The words "five hour" and "seven day" appear only in
  `source-claude`, checked in CI;
- token kinds never overlap; "not reported" is never zero; input whose cached
  part is unknown is its own kind;
- a reported cost has a unit (dollars, credits, requests), and a turn can carry
  a charge for several requests;
- usage known only as a total (a session, or a day) is stored as a total and
  never added to requests that cover the same work;
- fields the core does not know are kept, exported and synced as they came.

Checked against Codex, GitHub Copilot and Google's products (December 2026).
Copilot: AI credits a month since 2026-06-01, per-call records in the Copilot
CLI's files, the month's total only from GitHub's billing endpoint. Google:
Gemini CLI stopped serving individual plans on 2026-06-18; Antigravity reports
its quota; the Gemini app leaves no usage data on the machine.

No third-party extension system is planned.

## Interface

- **A Unix socket** in the data directory (owner-only permissions): HTTP with
  today's `/v1` routes, so agents, the `pacer` skill and scripts keep working.
  Limit readings do not come this way. The plugin and the statusline step leave
  them as files in the inbox ([`core/docs/inbox.md`](../core/docs/inbox.md)),
  which the daemon watches: one way in, the same with and without a daemon, and
  nothing inside Claude Code ever waits for Pacer.
- The optional network API keeps its rules: the user chooses whether it is on
  and whether it needs a token.
- The CLI talks to the daemon; with no daemon it catches up and answers from
  the store itself (see Linux).

## Two plugins, both optional

Shipped from the marketplace entry Pacer already has, each with its own switch:

- **Readings:** the limits source above. The agent never sees it.
- **For agents:** today's skill, plus pausing done by the plugin instead of by
  commands the agent must remember to run. Tested: while paused, the plugin
  refused a command and the agent ended its turn; when there was room, the
  plugin started a new turn and the work went on. The shipped one does not lock
  tools (owner's decision): it tells the agent to commit and stop, starts no new
  subagents, and wakes it when there is room. `pacer gate` and `pacer wait` stay
  for scripts, `claude -p` and other agents.

## Statusline step

A step in front of the user's own command, in the same shell line; alone when
there is none. It looks at the input without taking it and leaves a copy in the
inbox when the limits moved, else once a minute. The user's command then reads
the input from where Claude Code put it, whatever became of the step. A native
statusline can leave the same file itself. The research doc has the bar it must
meet.

## macOS

From tests on macOS 15.7, 26.6, 27.0 and 27.3
([`research/macos-background-agent.md`](research/macos-background-agent.md)):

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
- **Setup screen** on first launch [decided 2026-12-19], as in
  [the picture](setup-screen.png):
  1. Switches to choose with. Nothing happens yet. On from the start: the
     background agent, limits (the Claude Code hookup, with its diff behind
     "Show what changes"), notifications, and the `pacer` command (one password
     prompt, only where `/usr/local/bin` belongs to root). Off: agents waiting at
     a limit. Below them, what Pacer sends home, with a link to change it.
  2. One "Set Up" does all of it in one go, and each row shows how far it is.
     macOS asks its own questions here. The history is being read from this
     moment on.
  3. "Almost done": the switches are back and say how each went. Only what
     needs the person has a button, which goes straight to the place in System
     Settings. "Open Pacer" does not wait for the history.
- **Login:** the daemon collects from login on. "Open at Login" becomes only
  whether the menu bar app opens too.

## Linux

- **Everything works on demand; the daemon only keeps it fresher.** The engine
  can open the store, catch up, answer and exit. With no daemon (a Docker
  container, usually without systemd) every `pacer` command first takes in the
  inbox and the new transcript lines. Pausing works the same, and the agent plugin
  does its own waking. Only what needs a running process is lost:
  OpenTelemetry (so the requests that no transcript has), notifications, automatic updates and
  polling other accounts. History lives as long as the container unless the
  data directory is on a volume.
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
  Ed25519 **and** ML-DSA signatures and renames the new binary over the old in
  one step. The daemon sees that another file lies where it was started from,
  whoever put it there, ends between two batches, and its service starts the
  new one. The feed supports phased rollouts, and pulling a release is an edit
  to the feed. Details: [`core/docs/update-feed.md`](../core/docs/update-feed.md).
- **Two versions on one store** (an old daemon, a newer command) must not
  count it again in turns. The store remembers the Pacer whose rules it follows; an
  older one with other rules stores nothing, says so, and only reads.
- **On the Mac, Sparkle replaces the whole signed bundle.** The daemon runs
  Sparkle's command-line updater when no window is open, notices the new
  version, finishes its work and exits; launchd starts the new one.
  Permissions follow the signing identity, not the files.
- **Who updates itself:** only our release builds have the updater compiled
  in (the feature `self-update`). Asking for limits and prices is another
  feature, `online`, which every build has unless it is turned off; without
  both the program has no network code. Script installs update
  automatically. A binary downloaded by hand gets `pacer update`, and
  automatic updates only once turned on. Homebrew, distro and source builds
  never self-update: `pacer update` says what to run instead. The Mac cask
  already declares `auto_updates true`.

## Telemetry

- The daemon is the only process that sends, through one door with the
  existing scrubber, budget and consent rules
  ([`telemetry-plan.md`](telemetry-plan.md)). The CLI and the plugin
  never send; they append to local logs the daemon reads.
- Both switches are on by default on Linux as on the Mac, and `pacer setup` says
  so **[decided]**. Off means nothing leaves. They are in a file beside the store
  and not in its settings: that the store cannot be used is one of the things to
  tell. What is sent and how:
  [`core/docs/reports.md`](../core/docs/reports.md).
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
   readings; the plugin adds no measurable delay.
3. **The Mac app, rewritten on the core** [decided 2026-12-19], as in
   [`mac-app-design.md`](mac-app-design.md). The daemon
   collects, stores and asks for limits; the app and the widgets only show what
   it answers. Built on one branch, with no forecasts. The old history is
   imported once on every Mac: requests, limit readings, who was logged in and
   what the person set up. The import checks its totals against the old database,
   only ever reads it, and can be repeated. The old file stays until the person
   presses "Free this space". Work from before the app watched logins stays with
   the account the app gave it, and every project list stays as it was.
   *Gate:* on the owner's Mac for some days, the same numbers as the released app
   on the same history; memory and CPU measured before and after.
4. **Forecasts in the core**, in Rust, for every system at once.
5. **Desktop UI for Linux and Windows** (a toolkit spike of GPUI, Tauri and
   Slint, tray support first), then sync.

0.9.x maintenance continues throughout.

## Open questions and risks

- The daemon beside today's Open-at-Login item, and after a real Sparkle update.
- Whether the major release waits for the forecasts: today's users have them.
- Anthropic tightening the keychain item would end endpoint polling on the
  Mac for every third-party tool. The pushed sources then carry Pacer alone,
  without other accounts' room.
- OpenTelemetry field names, the limit headers and the plugin interface are not a
  stable contract;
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
