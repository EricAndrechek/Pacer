# Pacer

[![CI](https://github.com/EricAndrechek/Pacer/actions/workflows/ci.yml/badge.svg)](https://github.com/EricAndrechek/Pacer/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![macOS 15+](https://img.shields.io/badge/macOS-15%2B-black?logo=apple)](https://www.apple.com/macos/)
[![Latest release](https://img.shields.io/github/v/release/EricAndrechek/Pacer?label=download)](https://github.com/EricAndrechek/Pacer/releases/latest)
[![Website](https://img.shields.io/badge/website-pacer.andrechek.com-0e9f6e)](https://pacer.andrechek.com/)

**Know what Claude Code is costing you — and how close you are to your limits — right from your Mac's menu bar.**

Pacer is a free, open-source macOS app that keeps an eye on your Claude Code
usage: the tokens you're burning, what they cost, how close you are to your
5-hour and weekly rate limits, and where the spend is going — by project, by
model, by day. It sits quietly in your menu bar, keeps itself up to date, and
keeps all of your data on your own Mac.

<!-- The dashboard automatically shows light or dark to match your GitHub theme. -->
<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/dashboard-dark.png">
    <img src="docs/screenshots/dashboard.png" width="760"
         alt="Pacer dashboard — today's cost, 5-hour / 7-day / per-model rate-limit pacing, live burn rate, and a projected end-of-day total">
  </picture>
</p>

<table align="center">
  <tr>
    <td align="center" valign="middle" width="42%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/menubar-dark.png">
        <img src="docs/screenshots/menubar.png" width="320"
             alt="Pacer in the menu bar — the readout chips and the click-down popover with 5-hour, 7-day, and per-model pace gauges">
      </picture>
      <br><sub><b>Menu bar &amp; click-down popover</b></sub>
    </td>
    <td align="center" valign="middle" width="58%">
      <img src="docs/screenshots/widgets.png" width="440"
           alt="Pacer home-screen and Notification Center widgets — today's cost, rate-limit gauges, live session, daily cost chart, and top projects">
      <br><sub><b>Home-screen &amp; Notification Center widgets</b></sub>
    </td>
  </tr>
</table>

<!-- Share any chart as a branded image — light/dark follows the GitHub theme. -->
<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/share-card-dark.png">
    <img src="docs/screenshots/share-card.png" width="520"
         alt="Pacer share card — a blown-up 7-day rate-limit burn chart showing your usage versus the ideal pace line, exported as a branded image">
  </picture>
  <br><sub><b>Share your 5-hour &amp; 7-day burn charts as an image</b></sub>
</p>

<details>
<summary><strong>More screenshots</strong> — models, projects &amp; collections, six-month history</summary>
<br>
<p align="center">
  <img src="docs/screenshots/models.png" width="760"
       alt="Pacer models tab — a token/cost share donut, a daily model-mix trend, and a per-model table; every Claude model in its own color, groupable by model or class">
  <br><sub><b>Models — share, trend, and per-model table; group by model or class</b></sub>
</p>
<p align="center">
  <img src="docs/screenshots/projects-collections.png" width="760"
       alt="Pacer projects tab with collections — group projects into non-destructive, overlapping, nestable collections and scope totals to them">
  <br><sub><b>Projects &amp; Collections — group projects, scope totals to a collection</b></sub>
</p>
<p align="center">
  <img src="docs/screenshots/history.png" width="760"
       alt="Pacer history — lifetime totals, a six-month GitHub-style activity heatmap, and monthly spend">
  <br><sub><b>History — lifetime totals, six-month heatmap, monthly spend</b></sub>
</p>
</details>

> **Heads up — early days.** Pacer is pre-1.0 and under active development. It
> works and it's useful today, but expect the occasional rough edge, and your
> saved history may need to be rebuilt between 0.x versions.

## Download & install

1. **[Download the latest version →](https://pacer.andrechek.com/download/)**
   (or grab the `Pacer-x.y.z.dmg` file under "Assets" on the
   [latest release](https://github.com/EricAndrechek/Pacer/releases/latest)).
2. Open the downloaded file and drag **Pacer** into your **Applications** folder.
3. Launch Pacer. It lives in your **menu bar** — look for the little gauge icon
   up top (there's no Dock icon). Click it to open the dashboard.
4. The first time, macOS asks permission for Pacer to read Claude Code's files.
   Click **Allow** — that's how Pacer sees your usage. It stays on your Mac.

Or with Homebrew:

```sh
brew install --cask ericandrechek/tap/pacer
```

That's all. **Pacer keeps itself up to date automatically:** when a new version
ships, it offers to install it for you — no re-downloading, no reinstalling.

**You'll need** macOS 15 (Sequoia) or newer, on either Apple Silicon or Intel.
Tested on macOS 15, 26 (Tahoe) and 27. One build serves all of them: on macOS 26
and newer Pacer adopts the system's Liquid Glass design, and on macOS 15 it looks
exactly as it always has.

## What you get

- **Rate-limit pacing.** Your 5-hour, weekly, and any **per-model** windows —
  the scoped caps Anthropic reports for your account, like a weekly Fable
  limit — as easy-to-read pace charts. Are you ahead, on track, or about to hit
  the wall? Color bands (behind / on track / ahead / nearly maxed) tell you at a
  glance, and *every* window gets the same forecast: projected fill,
  time-to-limit, and calibrated bands. Refreshed every few minutes from
  Anthropic's usage data. On an Ultra plan, which has no 5-hour limit, Pacer
  shows the weekly and per-model windows only.
- **Costs, your way.** See spend the way Claude Code reports it, or have Pacer
  price it from tokens itself — switchable in Settings. Daily, monthly, and
  all-time totals included.
- **Where it's going.** Break usage down by project — grouped into your own
  non-destructive **collections** — and by model, with every Claude model in its
  own color and groupable by class. Drill into any single day, and see a
  GitHub-style activity heatmap of the last six months.
- **Live "today" view.** Your current burn rate plus a running "at this pace,
  today will end at about $X" projection.
- **Multiple accounts.** Signed into more than one Claude account? Every token
  and dollar is attributed to the account that earned it, and a toolbar menu
  scopes the whole app — dashboard, history, projects, models, widgets, menu
  bar — to one account or all of them. Rate limits always show the account
  you're signed into, since that's what your next message is billed against.
- **Works with [claude-swap](https://github.com/realiti4/claude-swap).** Switch
  accounts with `cswap` — or `/logout`, or a `CLAUDE_CONFIG_DIR` profile — and
  Pacer follows, because it watches Claude Code's own record of who is signed
  in rather than any one tool. It also reads cswap's usage cache instead of
  asking Anthropic the same question with the same token: that budget is
  per-token, and two clients polling it independently rate-limit each other.
- **At a glance, always.** A configurable menu-bar readout — an activity-ring
  icon, percent chips, and an explicit choice of which window drives the icon —
  plus home-screen-style widgets, each pickable to whichever window you care
  about (5-hour, weekly, or a per-model cap) for cost and pacing.
- **The window stays where you put it.** Park the dashboard on whichever
  display and Space suits you and it comes back there — across relaunches,
  updates and a monitor that was asleep at login. Summoning it from the menu
  bar takes you to it rather than dragging it to you, and a dashboard you
  closed stays closed.
- **Optional nudges.** Local notifications when you cross a rate-limit threshold
  (50 / 75 / 90%) — on any window, including a per-model cap — or blow past a
  daily spending limit you set. Off by default.
- **Pace your agents, not just yourself.** Pacer ships a Claude Code plugin.
  Install it and Claude can read every window before it fans out a hundred
  subagents — per-model caps and your other account included — pause and
  checkpoint when one is nearly full, and wait out the reset rather than
  losing the run. One shared read serves the whole fan-out, and pacing is on
  in every session with nothing to add to your `CLAUDE.md`:

  ```sh
  claude plugin install pacer --marketplace EricAndrechek/Pacer
  ```

  Or press Install in Settings → Integrations, or run `pacer plugin install`:
  both run that same command after you confirm, since it changes Claude
  Code's settings. `pacer plugin status` says which you have. Settings can
  still copy the skill into `~/.claude/skills` instead, kept in step with the
  app, with one optional `CLAUDE.md` line that makes it the default for long
  runs. With `PACER_TOOL_GATE=1` in a session's environment, the plugin also
  refuses that session's tool calls once its login is past the safe limit,
  all but the ones that save work, and tells it to checkpoint and wait.
- **`pacer` in your terminal.** `pacer report` shows every window for the
  account you're on; `pacer gate` and `pacer wait` are what the skill paces
  with, for your own scripts too. It reads Pacer directly, so the local API
  can stay off. A Homebrew install puts `pacer` on your PATH; with the
  download, Settings → Integrations → Command line does it (no password if
  `/usr/local/bin` is already yours).
- **Export.** Send daily totals, daily-by-model, or per-project numbers to a
  CSV for your own spreadsheets.

## How Pacer compares

You've got options for keeping an eye on Claude Code usage — Claude Code's own
`/usage`, the popular [`ccusage`](https://github.com/ccusage/ccusage) CLI, and
several menu-bar apps: [Token Pacer](https://tokenpacer.app), a namesake with a
paid Pro tier, [Claude God](https://claudegod.app) and
[ccseva](https://github.com/Iamshankhadeep/ccseva), plus multi-provider trackers
like [CodexBar](https://github.com/steipete/CodexBar) and
[ClaudeBar](https://github.com/tddworks/ClaudeBar). They're good tools; here's
the honest lay of the land.

| | **Pacer** | **[Token Pacer](https://tokenpacer.app)** | **[Claude God](https://claudegod.app)** | **[ccseva](https://github.com/Iamshankhadeep/ccseva)** | **[ccusage](https://github.com/ccusage/ccusage)** | **CC `/usage`** |
|---|:---:|:---:|:---:|:---:|:---:|:---:|
| Form factor | Menu-bar app | Menu-bar app | Menu-bar app | Menu-bar app | Command line | In the terminal |
| Native app (not Electron) | ✓ | ? | ✓ | ✓ | n/a | n/a |
| Limit % read from Anthropic, not estimated | ✓ | ◐ | ✓ | ✓ | – | ✓ |
| Per-model limit windows | ✓ | ? | ✓ | – | – | ? |
| Usage paced against an even burn | ✓ | ◐ | ◐ | – | – | – |
| End-of-day spend projection | ✓ | ◐ | ◐ | ◐ | ? | – |
| Activity heatmap | ✓ | ? | ✓ | ? | ? | ◐ |
| Per-project and per-model breakdown | ✓ | ✓ | ✓ | ✓ | ✓ | ◐ |
| Other agents (Codex, opencode, …) | – | ✓ | ? | – | ✓ | n/a |
| Desktop widgets | ✓ | ? | ✓ | ? | n/a | n/a |
| Threshold alerts | ✓ | ✓ | ✓ | ✓ | ? | – |
| CSV export | ✓ | ✓ | ✓ | ? | ? | – |
| Cost against git commits | – | ? | ✓ | ? | ? | – |
| Claude Code plugin manager | – | ? | ✓ | ? | ? | n/a |
| Price | Free | Free mode; Pro $29 one-time (launch price) | Free | Free | Free | Included with Claude Code |
| Open source | MIT | ? | MIT | MIT | MIT | Part of Claude Code |
| Runs on | macOS 15 or newer | macOS 13 or newer | macOS 13 or newer | macOS 14 or newer | Any terminal with npx, bunx or Nix | Wherever Claude Code runs |

<sub>✓ does it · – doesn't · ◐ partly · ? its own pages don't say · n/a doesn't
apply. Each column is read from that tool's own site or repository, as of
November 2026; the notes behind each cell, and CodexBar, ClaudeBar and Claude
Code Usage Monitor alongside these, are on
[pacer.andrechek.com/compare](https://pacer.andrechek.com/compare/). These tools
all move fast, so corrections are welcome via an issue or PR.</sub>

**The gist:**

- **vs. `/usage`** — Claude Code's built-in view is a *snapshot you ask for* in
  one terminal; Pacer is the always-on, zoomed-out companion that remembers every
  session. The speedometer in one car vs. the dashboard that logs every trip.
  `/usage` does attribute your plan usage to skills, subagents, plugins and MCP
  servers, which Pacer doesn't.
- **vs. `ccusage`** — a great CLI for scriptable numbers (Pacer's tests even
  cross-check their scanner against it), and it now reads Codex and about twenty
  other agents too; Pacer is the GUI you glance at instead of a command you
  re-run, and it reads your *actual* limit % from Anthropic rather than
  estimating from logs.
- **vs. Claude God / ccseva** — the closest rivals, and genuinely nice. Claude
  God now covers much of the same ground (per-model quotas, a heatmap, widgets)
  and goes further on cost-per-commit ROI and a Claude Code plugin manager;
  ccseva keeps to a small, free native app with the 5-hour and weekly gauges and
  a predicted cutoff. Pacer leans into *pacing* (every window against an
  even-burn line, "will I run out before the reset?"), native + quiet-by-default,
  signed/notarized self-update, and a skill that pauses your agents before a
  limit. Pick the one that thinks about your usage the way you do — they coexist
  happily.
- **vs. Token Pacer** — the close namesake: also a macOS menu-bar
  tracker, and it reaches *wider*, covering Codex and opencode alongside Claude
  Code, with "next action" nudges. Its Pro tier is $29 one-time at launch (there
  is a Free mode) and its source isn't public, where Pacer is free and open.
  Multi-agent and willing to pay? Fair pick. Claude Code-first and value open
  source? Pacer.
- **vs. CodexBar / ClaudeBar** — if you use Codex, Cursor, Gemini or Copilot
  alongside Claude, these put every provider's quota in one menu (CodexBar runs
  on Linux too). Pacer stays with Claude Code and goes deeper there: cost by
  project, model and day, priced at the rate in effect at the time, and agent
  pacing.

## Privacy

Pacer reads Claude Code's own files on your Mac and uses your Claude Code login
only to ask Anthropic for your rate limits.

Pacer sends crash reports to [Sentry](https://sentry.io) and anonymous usage
stats to [PostHog](https://posthog.com) so I can find bugs and see what gets used.
Never your prompts, projects, files or accounts. Turn either off in
**Settings → Privacy**.

---

## For developers

Pacer is SwiftUI + SwiftData + Charts, signed with Developer ID and notarized,
auto-updating via [Sparkle](https://sparkle-project.org). Contributions welcome —
see [`CONTRIBUTING.md`](CONTRIBUTING.md).

### Components

| Component | Role |
| --- | --- |
| `Pacer.app` | Main UI + menu-bar item. Data collection (FSEvents JSONL scan + OAuth poll) runs in-process inside this binary — there is no separate daemon. |
| `PacerWidgets` | WidgetKit extension — reads the shared App Group store directly. |
| `PacerCore` | Shared Swift package — parsers, models, scan coordinator, recomputers. |
| `Skills/` | The Claude Code plugin (#132), listed by the marketplace in `.claude-plugin/marketplace.json`: `pacer/` is the skill, `hooks/` loads its `pacing.md` into every session (and holds the opt-in tool gate, `pre-tool-pause.sh`), `.claude-plugin/plugin.json` carries the version (the newest release's). The same `Skills/pacer` is copied into `Pacer.app/Contents/Resources` and, on request, into `~/.claude/skills/`; `ClaudeSkillInstaller` re-syncs that copy after an app update. |
| `PacerRelauncher` | At `Pacer.app/Contents/Helpers/PacerRelauncher`: a small process each running Pacer starts, which relaunches Pacer if it crashes or is killed (never after a quit), and stops after three relaunches in 30 minutes. It collects nothing; its logic is the `PacerRelaunch` library in `PacerCore`. |
| `PacerCLI.app` | The `pacer` command line, at `Pacer.app/Contents/Helpers/PacerCLI.app/Contents/MacOS/pacer`: an app-like bundle signed into the App Group, so it can read the store with the local API off. Its logic is the `PacerPace` library in `PacerCore`. |

### Building from source

For everyday use, the [released DMG](https://github.com/EricAndrechek/Pacer/releases/latest)
is what you want — this section is only for hacking on Pacer.

**Requirements:** Xcode 26 or newer and `xcodegen` (`brew install xcodegen`).
CI and releases build on `macos-26` runners; this is developed against Xcode 27.

The deployment target is macOS 15.0 whichever SDK you build against, so one
binary runs everywhere from Sequoia up — the SDK never decides compatibility.
It does decide *appearance*: built against the macOS 26+ SDK the app adopts
Liquid Glass on macOS 26+, and there is no opting back out
(`UIDesignRequiresCompatibility` is ignored from the 27 SDK on). macOS 15 users
are unaffected, because their AppKit has no new design to draw.

Older Xcodes still compile the project — the PacerCore tests run on macOS 15
with Xcode 16 in CI — but an app built that way renders in the old appearance
and will not match a release.
The Xcode project is generated from `project.yml` — never edit the `.xcodeproj`
directly.

```sh
make verify       # unsigned compile-only check (no Apple account needed)
make test         # PacerCore unit + ground-truth tests
make install      # signed + notarized build → /Applications/Pacer.app
make screenshots APPROVED=1  # local preview of the README screenshots (CI renders the real ones — see docs/screenshots.md)
make help         # everything else
```

`make verify` and `make test` need no signing setup and are all that CI runs.
To build a *runnable* app you need your own Apple Developer account — point the
install at it with `PACER_SIGN_IDENTITY="Developer ID Application: <Name> (<TEAMID>)" make install`.
See [CONTRIBUTING → "Building and running it yourself"](CONTRIBUTING.md#building-and-running-it-yourself)
for the full story (and why an App Group ties signing to your Team ID).

[`AGENTS.md`](AGENTS.md) is the deep architectural guide (performance invariants,
the SwiftData schema, the recomputer pattern); [`docs/`](docs) covers the design,
perf-tuning, [screenshot generation](docs/screenshots.md), and release process.

### Releasing

Pushing a `vX.Y.Z` tag triggers
[`.github/workflows/release.yml`](.github/workflows/release.yml), which builds,
signs, notarizes, packages a DMG, signs the Sparkle update, publishes the GitHub
Release, and publishes the update feed: the new item goes into
[`site/public/appcast.xml`](site/public/appcast.xml) on `main`, which the
website serves at `https://pacer.andrechek.com/appcast.xml`, and the same
bytes to the `gh-pages` branch, the legacy mirror that Pacer 0.9.3 and earlier
read. See [`docs/releasing.md`](docs/releasing.md) for the secrets, the
cut-a-release checklist and where the feed lives.

## License

[MIT](LICENSE). Pacer reads data from Anthropic's Claude Code product but is not
affiliated with or endorsed by Anthropic. Forecasting models ported or downloaded
from Mistral AI, Amazon and Google: [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).
