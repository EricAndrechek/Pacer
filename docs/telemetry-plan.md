# Telemetry plan: Sentry crash reports + PostHog usage data

**Since 2026-11-03 (two tools, two toggles):** Sentry carries crashes, hangs,
MetricKit and performance; PostHog carries usage data. The current toggle
model, migration and full PostHog event list are in "Two toggles" and
"PostHog" below; older sections are kept as the record of how it got here, and
where they say "Share usage data" about Sentry, read "Crash reports and
performance".

## Two toggles

Settings → Privacy, card "Sharing with Pacer", both on by default, both read on
every send (`TelemetryConsent.state`):

| Toggle | Key | Tool | Covers |
| --- | --- | --- | --- |
| Crash reports and performance | `pacer.telemetry.crashReports` | Sentry | crashes, hangs, MetricKit, problem reports, performance metrics and spans, forecast accuracy, release-health sessions, the minimal check-in |
| Usage data | `pacer.telemetry.usageData` | PostHog | every event in "PostHog" |

"Performance" inside the first toggle is `TelemetryConsent.State.performance`:
the crash toggle, unless the migration hold is set.

**Migration (one time, `pacer.telemetry.migratedTwoToggles`).** In the first
release the usage key also covered Sentry's performance data. If it was
explicitly off at upgrade, `pacer.telemetry.performanceHeld` is set: PostHog
stays off (same key) and Sentry sends only crashes, hangs, MetricKit and
problem reports (no metrics, spans, sessions or check-in). The hold ends the
first time the user changes either Privacy toggle. Matrix (old crash × old
usage → crashes / performance / usage): absent or on × absent or on → on/on/on;
on or absent × off → on/off/off; off × anything → off/off/(usage as stored).
Tests: `TelemetryConsentTests`.

**What moved from Sentry to PostHog (2026-11-03):**
- the check-in snapshot's usage fields: `settings.*`, `clients.*`,
  `accounts.*`, `usage.*` (peak bands, hit/forecast flags, models used, token
  magnitude), `widgets.*`, `lifecycle.*`, `env.*` beyond macOS and model,
  `install.*`, `models.present` (ids with the `@revision` cut to 12 characters: a full 40-hex revision is redacted by the scrubber), `counter.*`;
- the usage counters as Sentry metrics: `ui.*` (tabs, menu, window, modal,
  report problem, alert clicks; not `ui.click.delay.*`), `intent.*`,
  `api.route.*` (`CounterRouting.isUsage`).

**What Sentry keeps:** crashes, hangs, MetricKit, problem reports, sessions,
the `pacer.checkin` span and `checkin.snapshot` metric with only
`checkin.day`, `env.macos`, `env.model`, `env.model_name`, `build.config` (the
release is the version), all performance metrics and spans (stalls, click
delay, slow scans, rebuilds, downloads, arena passes, CLI durations, widget
timeline times, `energy.cpu_seconds`), forecast accuracy, and the health
counters (`data.*`, `oauth.*`, `cred.*`, `telemetry.*`, `main_thread.*`,
`api.snapshot_ms.*`, `ui.click.delay.*`, `accounts.*`, `crash_relaunch.*`).

`oauth.lane_parked_403`: counter of lanes parked in place for 6 h after 3 HTTP 403s in a row on one token while another lane of the pool is healthy (#434), drained by the daily check-in. The healthy lane must be the same account's, except for a token refused from its first poll (so with no account), which any account's healthy lane can vouch for: for Anthropic's scope refusal at once, and for any other body that is not an edge page once every account in use (the signed-in login's, and any a client is active on) has a lane vouching, so the token cannot be an in-use account's refused on every lane; a 403 right after the 6 h parks again at once (#482). Healthy means not refused itself, with a good reading since the streak began: Pacer's own, or the account switcher's reading of the account, which vouches only for a token the switcher cannot be polling with (judged by the token: not the live keychain token or a parked login, whatever its lane's label), since it names no token (#482). That reading may be another Mac's (cswap adopts them), so a 403 only this Mac gets can park this Mac's Desktop and held lanes while cswap keeps the account's data flowing. No ids, bodies or tokens (the body is only classified locally). Non-usage counter, so a Sentry metric.

`oauth.lane_park_declined.<reason>`: counter of polls that were a lane's 3rd or later 403 in a row but did not park it (#482), drained by the daily check-in. `reason` is one of three fixed words, and the `oauth.lane_park_declined.` family is only these three, so it adds up to the declines: `edge` (the body is an edge page, not Anthropic's JSON), `no_account` (a lane that has never had a good reading, so Pacer cannot say whose token it is, refused with a body that is not the scope refusal while some account in use has no lane vouching: the token may be that account's, which keeps its hourly retries; 0.9.18 and earlier counted every such lane here, whatever was in use), `no_sibling` (no healthy lane that could vouch). No ids, bodies or tokens. Non-usage counter, so a Sentry metric.

`oauth.lane_park_no_sibling.<case>`: the same `no_sibling` declines, each also counted under one of five fixed words, over the lanes that could have vouched (the account's own, or every lane for one with no account yet) (#482). A prefix of its own, so summing `oauth.lane_park_declined.` does not count them twice; the `no_sibling` total keeps its series. `none` (there is no other lane), `unstamped` (no other lane, but the account switcher read the account since the streak began, with a token Pacer has no lane for), `refused` (every other one is in a 403 streak or parked), `switcher_ok` (one carries the switcher's good reading since the streak began, but it cannot vouch: the switcher may poll with the refused token, or that lane's own poll failed after the reading), `no_fresh_reading` (none has a standing good reading since the streak began: none at all, or only one its own failed poll came after). No ids, bodies or tokens. Non-usage counter, so a Sentry metric.

`oauth.lane_backoff.<band>` / `oauth.lane_backoff.active_exempt`: counter of reschedules of a lane refused on its 3rd or later 403 in a row while every other lane of its account is refused too, or it is its account's only lane (the `oauth.lane_park_no_sibling.refused` and `none` cases, for a lane that has an account; 0.9.18 and earlier backed off only `refused`), drained by the daily check-in (#482). Such a lane of an account that is not active waits a quarter of its streak's age, between 1 h and 6 h, and is counted under the band its wait starts, one of four fixed words: `1h` (1 to 2 h), `2h` (2 to 4 h), `4h` (4 to 6 h) or `6h`. A lane of an active account keeps ordinary cooling (an hour at most) and is counted as `active_exempt` instead. Active means the signed-in login's account, or one a client is active on now (`AccountClients`, #245: Claude Code, a Claude Desktop install or a pinned profile within 30 minutes of its last activity), or any doubt about which account it is; an account that becomes active has its backoff lifted at once. The streak is in memory only, so a relaunch starts it over. The family adds up only to the `refused` and `none` declines of lanes with an account: `oauth.lane_park_no_sibling.refused` and `none` also count lanes with no account yet (refused, by any body but an edge page, while every lane is refused, or with no other lane at all), which never back off. No ids, bodies or tokens. Non-usage counter, so a Sentry metric.

`oauth.poll_403.<body>.<source>`: counter of polls answered HTTP 403, drained by the daily check-in, beside `oauth.poll.403` (which they add up to) (#482). `body` is the body's local class, one of `scope` (Anthropic's scope refusal), `permission` (any other `permission_error`), `edge` (an HTML or text page) or `unknown`; `source` is where the token came from, one of `keychain`, `held`, `desktop`, `parked` or `override`. The body is classified on the Mac and never sent. No ids, bodies or tokens. Non-usage counter, so a Sentry metric.

`accounts.login_change.explained` / `accounts.login_change.unexplained`: counters of default-login changes a switcher's own log does / does not account for, drained by the daily check-in. No ids. A healthy machine has near zero unexplained; several a day means the switcher-log parse broke (#382). Non-usage counters, so Sentry metrics.

## Linux

The Rust core (`core/`, #696): its daemon and commands, on Linux and as the engine of the new Mac
app, where it tells of itself and the app of the app. What follows is every signal. How it is
kept, cleaned and sent is in [`core/docs/reports.md`](../core/docs/reports.md); the toggles have the
Mac's names and defaults, and a release without addresses sends nothing. `pacer telemetry show`
prints the real messages. Nothing else of this document is about Linux.

In the Mac app the two toggles are the app's, and the program sends nothing until the app has said
once what they are: until then both are off, also one that was turned on at a terminal or in the
settings file. Its messages are told from the app's by `$lib` (`pacer-core`, not `pacer-macos`)
and the release (`pacer-core@…`), from a Linux machine's by `distribution` (`macos`), and have a
random id of their own: the same Mac is another one to each of the two.

**When a toggle is on.** They are settings, `telemetry.crashes` and `telemetry.usage`, kept in the
settings file too ([`core/docs/settings.md`](../core/docs/settings.md#telemetrycrashes-and-telemetryusage)).
One that nobody turned is on. One is turned on only by somebody who turns it: the app's toggle,
`pacer telemetry … on`, a `PUT` of `true`, or a `true` typed into a settings file that Pacer saw say
otherwise. Where nobody can say which came first, the no wins: a `true` in a file that Pacer has no
record of (another computer's dotfiles) is not taken in, nor one that a file Pacer wrote had before,
put back after a no (an older copy from dotfiles or a backup: it stays off, and `pacer config` says
at its line how to turn it on), a line missing from the file changes nothing, and a no in
`switches.json` that is later than the store's yes (an older Pacer's, or one the store could not
take) is stored at the next start. An "off" stops what is sent, and deletes what waits under it,
before it is answered, also when the store cannot take it then.

**Every message** says of the computer: version, distribution and its version (`debian` `13`; a
name that is not among the common ones is `other`), processor (`x86_64`, `arm64`), C library
(`glibc`, `musl`, `mac`), and what kind it is (`container`, `wsl`, `vm`, `metal`, `mac`, or `linux`
where nothing says which). In the Mac app also `app_version`, the version of the app. No host or user name, time zone, hardware id or number of processors. And a random id,
made for this alone.

### Crash reports and performance (Sentry)

| What | When | Fields besides |
| --- | --- | --- |
| a crash | a panic in the daemon or a command, at once, 10 a day | which command, which thread, the place in our code (`crates/engine/src/catch_up.rs:290`), what the language says of it as one of ten fixed sentences (or `other`), our own functions it was in, seconds since its start |
| `The store cannot be used` | once a day | why (one of eleven words), what was being done (a fixed phrase of ours), SQLite's code |
| `Something that was used is not counted` | once a day | up to ten names of Claude Code's fields, if each looks like one, and the last version of Claude Code that wrote them |
| `Claude Code writes fields this version does not know` | once a day | the same |
| `Some lines of Claude Code's could not be read` | once a day | how many lines of a kind this version does not know and how many files it could not open, as bands, and the last version of Claude Code that wrote such lines |
| `Taking in what is new does not end` | once a day | after half an hour (two for the very first); minutes |
| `Taking in what is new is slow` | once a day | more than a minute, but for the first time; seconds as a power of two |
| `An update failed` | once a day | which step (one of ten words), what was being done, the status or the system's code. Not when the server could not be reached |
| `A forecast went wrong` | once a day; a panic in working out a forecast, which the daemon catches (whoever asked hears that it failed), so not a crash | which step (`ask`, `work`), the place in our code (file and line). Never what the panic says |
| `Model has no price` | once for each model, ever (a Mac keeps up to 100), and only after a fresh fetch of the price list that began after the model's first unpriced request still lacks it (200; a fetch that failed, or a request made after the fetch began, waits for the next, which runs hourly while a request of the last two days has no price). The same sentence and fingerprint `["unpriced-model", <model>]` as Pacer 0.9, so a model is one Sentry issue for both | `model`, the canonical versioned Claude id (`claude-sonnet-5-6` for `claude-sonnet-5-6[1m]` or a dated, Bedrock or Vertex spelling). Never an alias without a version (`claude-sonnet-acme-prod`), another backend's name or `<synthetic>`. Nothing new leaves: 0.9 sends this today ("Unpriced models" above) |
| what somebody says with `pacer feedback` | within a minute, 20 a day; as user feedback, not an error | their text as they wrote it, but for what `scrub` takes out (emails, home folders, keys, ids), at most 4,096 characters, and `last_verdict`: what their last `pacer gate` said (`go`, `paused`, `unknown`). Not with `--local` or `PACER_FEEDBACK=local`. The program in Pacer.app sends nothing itself: it marks the line in `feedback.jsonl`, and the app sends it under its own toggle |

### Usage data (PostHog)

Once a day, for the last whole day by the computer's clock.

`core_daily`:

| Field | |
| --- | --- |
| `day`, `version`, `installed` | `script`, `homebrew`, `package`, `by-hand`, `app` (a part of the Mac app) |
| `parts` | on or off: `service`, `readings_plugin`, `agents_plugin`, `statusline_step`, `background_requests`, `limits_online`, `prices_online`, `automatic_updates`, `crash_reports` (the other toggle) |
| `sources` | who told of a limit in the last day and a half: `plugin`, `plugin-usage`, `statusline`, `usage-endpoint`, `claude-swap`, `telemetry` |
| `plans` | of the accounts that were used: `Pro`, `Max`, `Team`, `Ultra`, `Enterprise`, `Free` |
| `accounts`, `sessions`, `projects` | how many were used: exact up to 10, then bands |
| `requests`, `tokens_*`, `cost_usd`, `requests_without_price` | as they are, by kind of token; the cost to the cent |
| `models`, `store_mb` | how many models; the store's size as a power of two |
| `unpriced_models` | how many models of that day had requests with no price, each once whatever its spellings, any model and not only a versioned Claude's, and not `<synthetic>`: Pacer 0.9's `data.unpriced_model` (which counts each model that turns up unpriced), as a day's number. Exact; no name is sent |
| `commands` | how often each ran, by exit code. A `gate` or `status` that the daemon ran for `pacer-gate` counts once, when the daemon has told all of its answer; where it could not, the whole program counts the run |
| `pauses` | how often `pacer gate` said to pause, and how those that were waited for ended (`reset`, `fell`, `accepted`, `switched` to another login or model, `too-far`, `unconfirmed`, `unread`) |
| `daemon_starts` | |
| `times_ms`, `memory_mb`, `memory_most_mb`, `crashes` | only while the first toggle is on too: how often, the middle and the 95th of a hundred of `catch-up`, `first-look`, `gate`, `status` and `usage`, as powers of two. A `gate` or `status` that the daemon ran for `pacer-gate` is timed in the daemon, from the request to its answer, without a program's start, and its switches are read from the variables `pacer-gate` was started with, as the program's own would be |

`core_daily_model`, one for each model used that day, at most twelve: `day`, `model` (a name in our
own price list, or `other`), and the same requests, tokens and cost.

## Hangs (since 2026-11-05)
`HangWatch` watches the main run loop. A stretch runs from waking to sleeping or polling. A `.strict` one-shot timer is armed only while a stretch is open, so an idle app has no wakeups. Launch counts as busy from `PacerAppDelegate.init` until the loop first sleeps.
- Stuck 2 s and still stuck: an `App Hanging` event (mechanism AppHang, all thread stacks, tags `hang.phase` launch/running, `hang.displays` asleep/awake, and `mac.*` (`pressure`, `thermal`, `low_power`, `load_per_core`, `compressor_gb`, `swap_gb`, `ram_gb`: the banded `MachineLoad` set, so "Pacer is slow" reads apart from "the Mac is saturated"), under the `.hang` cap and the crash toggle.
- Not sent while every display is asleep (`DisplaySleepState`, set by `MainThreadStallWatchdog`): macOS slows the process then and nobody is looking, and those events spent the daily hang cap. Counted as `main_thread.hang_displays_asleep`, drained by the daily check-in (non-usage counter, Sentry metric). The marker, log line and `main_thread.hang_ms` are unchanged.
- Not sent either when the screen was locked and nothing of Pacer was on screen (#616), both as read when the hang passed 2 s: the window server's session said locked (`ScreenLock`) and `hang.visible` would have been `none`. The lock screen covers every window while the displays stay lit, macOS App-Naps Pacer a minute in, and nobody can feel the hang: PACER-48, PACER-2Y and PACER-2W (2026-12-11, 2.3-9.4 s) were all that. Counted as `main_thread.hang_unseen_locked`, drained by the daily check-in (non-usage counter, Sentry metric), so the count stays visible. Sent as before when anything of Pacer was visible, when the lock read did not answer in time (unknown is sent), or before the app has reported what is on screen. With every display asleep as well it counts once, as `main_thread.hang_displays_asleep`. Nothing new leaves the Mac. The marker, log line and `main_thread.hang_ms` (with its `visible` attribute) are unchanged, and `HangReportPolicy` decides.
- A hang whose only Pacer frames are the entry point (`main`, `PacerApp.$main`) gets the fingerprint `["app-hang-system", <the first two frames past the run loop and the display cycle's machinery>]`, plus `waiting in <library>` when the innermost frame is a system call (`HangFingerprint`), so distinct system causes are distinct issues (#437). Inside a nested run loop the trigger is what the innermost loop runs. Any other Pacer frame, or none at all (a stack cut off before `main`), keeps Sentry's grouping. **This sends something new:** the event's frames carry only addresses (Sentry names them on its server), so these names are resolved on the Mac (`dladdr`) and sent as the fingerprint. Only frames in Apple's libraries (`/System`, `/usr/lib`) are named for it: code from anywhere else in the process is never named, and a wait in it is `waiting in non-system code`. Symbol names, demangled, and a library's file name, never a path; they go through `TelemetryScrubber` in `beforeSend` like the rest of the event. release.yml fails if the executable loses the symbol table this needs.
- Every `App Hanging` event also carries the tag `hang.main`: `idle` when the main thread's innermost frames are the run loop's wait (`mach_msg*` then `__CFRunLoopServiceMachPort` then `__CFRunLoopRun`, `HangIdleMain`), else `busy`. An idle one gets the fixed fingerprint `["app-hang-idle-main-thread"]`, so every hang where the process was runnable but not scheduled (memory pressure, displays asleep) is one Sentry issue and stays countable (#507). It takes precedence over `app-hang-system`. Nothing new about the user is sent: the tag values are two fixed words, and a stack that is short, empty or unrecognised is `busy`.
- Every 5 s while stuck: `hang-in-progress.json` is updated.
- When it ends: `main_thread.hang_ms` with `ended=recovered` and a `verdict` attribute (asleep/starved/disk/busy/blocked, `WorkVerdict` over the stretch since the event went; omitted if unmeasured). The event itself carries no verdict: it is sent before there is a span to judge.
- Whether macOS had App-Napped Pacer, and what of it anyone could see (since 0.9.17, #598). The `App Hanging` event carries two more tags, from one reading as the hang passes 2 s: `hang.nap` (`yes`, `no`, `unknown`: the process's "suppressed" flag) and `hang.visible` (`dashboard`: the dashboard window was at least partly on screen; `menubar`: only the menu bar item was; `none`: nothing was, which is a locked screen, the screen saver or every display asleep; `unknown`: a hang at launch, before the app has reported what is on screen). `main_thread.hang_ms` with `ended=recovered` carries the same two as `nap` and `visible`, over that reading and one more every 5 s while the hang lasted: `nap` can then also be `partly`, and `visible` is the most that was on screen at any reading, so a hang someone could have seen part of counts as seen. `visible` comes from Pacer's own windows' occlusion as last reported to the main thread, and is `none` at any reading where the window server says the screen is locked. The lock is asked on its own thread after the marker is written and the stacks are taken, and waited for only briefly (0.1 s at the first reading, 0.5 s per heartbeat), so a stuck window server never holds back the report; a reading that is not in counts as unknown and `visible` then comes from the windows alone. Fixed words only. `hang.displays=awake` alone does not mean anyone was looking: the screen saver and the lock screen cover every window while the displays stay lit, and all 19 "awake" hangs of 10 s or more first studied were in that state, napped. The main thread's priority, ceiling, run state and QoS, the app's role and activation policy, the lock itself and the thermal state go in the local log lines (`[Hang]`, and `[MainThread] stalled` of 2 s or more), not in telemetry. Read only while a hang or a long stall is being reported.
- Next launch, if the file is still there: `main_thread.hang_ms` with `ended=terminated` and `version` (a lower bound).
- Not sent while a debugger is attached.
`beforeSend` budgets errors, hangs, crashes and MetricKit (`TelemetryBudget.kind`). Transactions also pass through it, spend nothing there, and are budgeted in `tracesSampler`.
The check-in also runs when the Sentry release differs from `pacer.telemetry.checkin.lastRelease`, with `checkin.reason` = `day`/`version`. A `version` check-in omits `cli.*`, `widget.timeline_ms`, `widget_inventory` `refreshes.*` and `forecast.*`. Count Macs by unique users.
`Telemetry.problem`: a fixed message, with string/bool attributes as tags and numbers as extra, and an optional fingerprint of our own enumerable parts that replaces Sentry's grouping (scrubbed in the sink and again in `beforeSend`); crash toggle and `.error` cap. The sink spends the `.error` budget itself and returns whether the event was taken (toggle on, budget left; false with no sink), so `beforeSend` does not spend it twice for those events. First use is "Store prepare failed": `error.domain`, `error.code`, `error.underlying_*`, `store.before`, extra `elapsed_ms`. Second is the data canary's "Session totals disagree with Claude Code" (see "Data canary" below). Third is "feed unreachable" (see "Feed fallbacks" below). Fourth is "Model has no price" (see "Unpriced models" below), the first with a fingerprint.

## Unpriced models (after 0.9.4)
A model Claude Code uses before any pricing source lists it costs $0 until one does (the silent-$0 class). The scan's ledger reconcile carries the models with usage and no price (`unpriced_models` meta) and, after the cycle's save, hands the state on when it changes (`UnpricedModels`).
- **The issue:** `Telemetry.problem("Model has no price")`, once per model per Mac, with fingerprint `["unpriced-model", <model>]`, so every Mac's report of one model is one Sentry issue and a new model is a new issue (and the "new problem" email). Tags: `model`, the canonical Claude model id (`CanonicalModelID.model`: `claude-sonnet-5-6` for `claude-sonnet-5-6[1m]`, a date-pinned id or a Bedrock one, so the spellings of one model are one issue), and `source`, the lookup step that ran out: `catalog` (a Claude API id: no catalog, built-in or curated price for it or for the same model on a partner cloud's global endpoint) or `partner_only` (only Bedrock, Vertex, Foundry or regional ids, whose Claude API model has no price either).
  - Only versioned Claude ids: `claude-`, lowercase words, then a version number (`claude-sonnet-5-6`, `claude-3-5-sonnet`). A model from another backend, or an alias without a version (`claude-sonnet-acme-prod`), can be a private deployment's name and is never a tag or a fingerprint.
  - Only the user's own app (`LaunchMode.isNormalLaunch`). A model is marked reported (`pacer.telemetry.unpricedModelsReported` in the app's defaults, at most 100) only when the sink took its event; one refused (crash reports off, budget spent) is tried at a later publish or launch. At most 3 reports per launch; the rest go on later launches.
  - Also counted, as before, in `data.unpriced_model` (Sentry metric) and `format.unknown_model` (`model` attribute, first sighting).
- **The hourly checks:** while a reportable Claude model has no price and its first day of usage (the daily rollup's earliest day for it) is under 7 days ago, the pricing refresh runs hourly instead of daily (`PricingRefreshSchedule`, `UnpricedModels.wantsHourlyChecks`). From 0.9.6 that hourly refresh is the price list only (`PriceSources.pass`, #469): the catalogs are fetched directly at most daily, and only when the list falls short, so `pricing.refresh_ms` (the direct fetch) arrives at most once a day plus hourly retries of a failed one; the extra hourly requests are price-history fetches, counted by the site like any other (`since_last_check` `lt1h`). In 0.9.5 the hourly refresh fetched the catalogs too, so `pricing.refresh_ms` arrived up to 24 times a day for a week after a Claude model launched unpriced. Another backend's model, an alias, or a model unpriced for over a week leaves it daily. Nothing new is sent for it.

## Data-path activity (since 0.9.17, #598)
While it records or answers (a scan cycle, a usage poll, a local API request, an API snapshot build, a forecast refit), Pacer holds a `ProcessInfo` activity (`.userInitiatedAllowingIdleSystemSleep`) so App Nap behind a locked screen does not stop it; never for anything drawn, and never between pieces of work (`DataPathActivity`, `docs/perf-tuning.md`, "Starved while the screen is locked"). On by default; `defaults write com.ericandrechek.pacer dataPathActivity.disabled -bool YES` turns it off from the next launch. Three counter families, all non-usage (Sentry metrics, and `counter.*` in PostHog's `daily_checkin`), no ids, nothing about what the work was for:
- `energy.data_path_held.<band>`: one per hour Pacer ran with it on, under the band of seconds the activity was held that hour: `lt10s`, `10_60s`, `1_5m`, `5_15m`, `gt15m`. This is its energy cost: read the day's bands beside `energy.cpu_seconds`, and against the same Macs before 0.9.17. The exact seconds, and how many times it was begun, are in the local hourly `[Memory]` line only.
- `data_path.hold_expired.<work>`: a piece of work that held it for five minutes and was dropped from it; `work` is one of `scan`, `poll`, `api_request`, `api_snapshot`, `forecast_refit`. Should be zero: it means that work was stuck or very slow.
- `data_path.held_but_napped`: a hold of 2 s or more that ended with the process still flagged App-Napped, so the activity did not lift the nap. Should be zero: it is how a macOS that stops honouring the option would show.

## Crash relaunch (since 0.9.1, #412)
`PacerRelauncher` brings Pacer back after it exits without quitting (AGENTS.md, "Relaunch after a crash"). Three health counters (not usage: Sentry metrics, and `counter.*` in PostHog's `daily_checkin`), no ids, no paths:
- `crash_relaunch.relaunched`: launches the relauncher made.
- `crash_relaunch.gave_up`: launches that reached the cap (three relaunches in 30 minutes), after which another unexpected exit leaves Pacer closed.
- `crash_relaunch.unavailable`: normal launches that could not start the relauncher (missing from the build, or the spawn failed), so ran unprotected.

The first two are kept in the app's defaults (`crashRelaunch.unreported.*`) until a check-in sends them (`CrashRelaunch.moveCountsToTelemetry`, just before `TelemetryCounters.drain`), not added to the in-memory tally at launch: in a crash loop no process lives to its check-in. The crash itself still arrives the usual way, from SentryCrash at the relaunched launch, which is now seconds after the crash rather than whenever someone reopens Pacer. A relaunch counts as a manual launch in `lifecycle.launches_manual` and as unclean in `lifecycle.unclean`, like any launch after a crash.

## Data canary (since 0.9.2, #353)
`DataCanary` checks recently finished Claude Code sessions against Pacer's rows, once ten minutes after launch and then once per local day, off the main actor. It looks at every session whose main transcript was written within the last 7 days, in any root the scan reads, and at each project's latest session in Claude Code's configs saved within the last 7 days; it judges one once its transcripts have been still for 15 minutes and Pacer has read every one to its end; each session once (sessions it reads and can't judge are recorded too, so they are not read again). A session that can still get counters (none yet, as while it is open, or turns after its last save) and whose requests all match is not recorded: it is judged on its requests again each run until its token check runs, so a session first read while idle is judged on tokens after its exit, and is counted once. Until #648 it looked only at the configs, which keep one session per project, saved when its process exits, with a resumed session dated from its first start: a Mac whose sessions ran for days judged none for weeks (of its config's 89 sessions, 65 saved more than 7 days before, 19 untimed entries from Claude Code 2.1.197 and older, 5 with no turns; 26 sessions had written transcripts that week). On a copy of that install the first run now judges 7 sessions (2 on tokens too), all matching, and leaves 5 for the next day's byte budget. Two checks.

**Requests, the main one:** every request Claude Code logged (`api-request` lines) and answered with a usage line (`requestRef`) must have a Pacer row, in any session; one missing is a mismatch, at any session size, and whether or not Claude Code's counters cover exactly the session. Logged requests with no answer (1.8% on one install: failed, retried, interrupted) are Claude Code's and don't count, and nor do requests answered more than 7 days ago: a session resumed for weeks is judged on its recent ones, and its history is not reported again. Each transcript is read only up to the size Pacer's cursor was checked against, and a session whose transcripts changed while being read is left for a later run, so a resumed session's newest turns can't read as lost. On 329 real sessions: 386,248 answered requests, none missing.

**Tokens, a backstop** (it is what sees output lost inside requests, as in the 09-23 defect, which kept every request): it compares Claude Code's own totals with Pacer's `SessionInfo`, only where those counters cover exactly the session and either side has at least 20k output tokens. The totals are the last `cost-state` line of the session's own transcript, which Claude Code 2.1.3xx writes at each clean exit for every session, placed at the transcript's newest line before it; else the config's (`.claude.json`: `lastTotal*Tokens`, `lastModelUsage`, `lastStartTime`, `lastDuration`). A resumed session's counters run from its first start, and its duration is its processes' run time, not the time since, so only the transcript dates their save. A session that went on after its last `cost-state` is not judged on tokens (`turns_after_save`), nor is one whose counters hold less than its transcripts' own answered requests in any kind, output, input, cache reads or cache writes (`counters_short`: a process killed before it saved them, then a resume, as in 6% of one Mac's process lives; judged, every kind would read as Pacer counting twice; each kind is tested, since a killed stretch can be under 2% of the output and 5-9% of the cache reads), nor one with no counters at all (`no_counters`). Their requests are still judged. Output is judged both ways (Claude Code's output on every model but Haiku, which runs its own untranscribed housekeeping, against all of Pacer's); input and cache only for Pacer holding more than Claude Code counted. Output above Pacer's is allowed 2%, plus 10k per compaction and 500 per "while you were away" recap in the counters' window (main-model calls whose usage reaches no transcript; each leaves a `compact_boundary` or `away_summary` line), plus 5k per web search the counters ran on a model other than Claude Code's small one, plus 10% for a session Claude Desktop wrote, whose own calls leave no line. Each WebSearch runs as an API request of its own that writes no usage line (only `toolUseResult.searchCount` on its result); Claude Code books every one on its small model (1,220 of 1,220 in one Mac's `cost-state` lines), which the check leaves out, and main-model output per search measured about zero (691 searches, #648). So on a default setup searches are allowed nothing; the 5k covers a small model that is not a Haiku, and counters that don't say which model ran their searches (then every search the transcripts report counts). Main-model output with no Pacer output at all is a mismatch at any size, unless those markers explain it. On 66 sessions written by 2.1.307+ none crosses that allowance (the flat 2% the canary started with crossed on 9: Sentry PACER-28, 1.02-1.1); all 42 sessions with 09-23-era turns above 1.13 do.

A fork skips the token check (local-log skip reason `derived`, #509): a main transcript with a `derived-from` entry of `via` `fork` naming another session id inherits its parent's counters in Claude Code's saved totals, and often its start time, while Pacer files the copied turns under the parent (PACER-28, 1.1-1.25). Its requests are still judged. Skip reasons stay in the local log; no tag changes. Age is tested before missing timing, so an old entry counts `too_old`, not `no_timing`. The run's summary line says how many sessions were found by their transcripts, and each judged session's line where its counters came from (`counters transcript`, `config` or `none`).

Transcripts are streamed, at most 2 GB per session (`too_large` above) and 1 GB per run (`over_budget`: the rest wait for the next day; 1 GB is about 20 s of one utility thread).

Three health counters (not usage: Sentry metrics, and `counter.*` in PostHog's `daily_checkin`), no ids, no paths:
- `data.canary.runs`: runs that read at least one Claude Code config or judged a session (a Mac with no readable config judges sessions found by their transcripts, and reports their mismatches, since 0.9.20).
- `data.canary.checked`: sessions judged, each once however many runs judge its requests while it waits for counters.
- `data.canary.mismatched`: judged sessions with a missing request or a token kind out of tolerance.

On a mismatch, `Telemetry.problem("Session totals disagree with Claude Code")`, at most one per token kind and ratio band per run (crash toggle, `.error` cap), so one upstream defect is one Sentry issue. Tags only: `canary.kind` (`input`, `output`, `cache_read`, `cache_write`, `requests`); `canary.ratio_band`, Claude Code's number over Pacer's (for `requests`, answered over held; `<0.5`, `0.5-0.9`, `0.9-0.98`, `0.98-1.02`, `1.02-1.1`, `1.1-1.25`, `1.25-2`, `>2`; above 1 is Pacer under-counting; through 0.9.2 the top band was `>1.1`); `canary.cc_version`, the Claude Code version that wrote the session's latest turns (`other` unless plain dotted digits, `unknown` if none). Never a token count, an exact ratio, a path, a project or a session id. The local log (`[DataCanary]`) carries the exact ratios and the first eight characters of each session id.

## Install the newest release once (after 0.9.5, #470)
A background check that finds an update no longer downloads it: the update is
*available* until the install moment (`UpdateDeferral`, `UpdateSchedule`,
`UpdateInstallScheduler`), when Pacer runs the check that downloads the newest
release and installs it. Nothing new leaves the Mac beyond these, all health
signals (not usage: Sentry metrics, and `counter.*` in PostHog's
`daily_checkin`), no ids, versions or paths in the keys:
- `lifecycle.update_result=available` (with `lifecycle.update_version`): an update
  was found and left on the server. Recorded when what is pending changes (a first
  sighting, a newer release), not on every six-hourly check that sees it again, so
  `lifecycle.update_result_hours` is how long the Mac has had it pending. The
  deferral itself ends Sparkle's cycle through the error channel; that error
  (`com.ericandrechek.pacer.update` 470) is never recorded as a result or an
  `lifecycle.update_error`.
- `update.arm.<outcome>`: each arm attempt (the check that downloads), by outcome:
  `held` (downloaded and handed over), `installed` (counted at the first launch
  of the new build, since the install relaunches Pacer before a check-in),
  `nothing_newer` (the check found no update: the release was pulled),
  `feed_failed`, `download_failed` (the feed was read and the download, its
  extraction or its signature failed), `needs_authorization` (the install needs
  an administrator, so Sparkle showed its own dialog instead), `busy` (Sparkle
  was in another session when Pacer wanted to arm; once per wish, not per
  minute). Arms that fail past the feed back off: 30 min, 2 h, then 6 h.
- `update.defer_fallback`: an update pending for 72 h was downloaded the way it was
  before #470 (the hold, then install-on-quit), because arming had not managed it.
  Near zero on a healthy fleet; a rise is a bug in arming.

## Archive integrity (after 0.9.2, #433)
The hourly archive check (`ArchiveSync`) counts `data.archive_integrity.ok` / `.mismatch`. On a mismatch it also counts, once per check, which way each gap goes and its order of magnitude (`ArchiveIntegrityGap`; `TelemetryBands.magnitude`, `e0` for 1-9, `e3` for 1,000-9,999), never a count:
- `data.archive_integrity.rows.<over|under|equal>[.eN]`: the archive's turns against the store's (the hourly rollup's count), for whole days before today; `over` is the archive holding more.
- `data.archive_integrity.output.<over|under|equal>[.eN]`: the same for output tokens.
- `data.archive_integrity.input.<over|under|equal>[.eN]`, `.cache_read.…`, `.cc5m.…`, `.cc1h.…`: the same for input, cache-read and the two cache-creation tiers (5-minute, 1-hour), so a check that fails on rows and output equal names the field that differs (#433).
- `data.archive_integrity.rollup_rows.<over|under|equal>[.eN]`: the rollup's count against the store's own samples for those days, so a rollup that disagrees with its samples, which the reconcile never reads, is told from an archive that is off. The count walks the (date, model) index over every row before today (O(rows): 0.24 s of CPU for 1.17M rows), on the scan actor, only on a failing check. While a scan cycle is part-way through, when a bulk rebuild has saved samples the rollups have not caught up with, it is not taken and the key is `data.archive_integrity.rollup_rows.mid_scan`.

`data.archive_integrity.store_duplicates`: once per check that found the store holding a turn on more than one row (#487). Those rows are counted once, as the copy the duplicate repair keeps, before the comparison, so a check failing only on them counts `ok` and none of the keys above. The scan then re-runs the repair, at most once a day, counted in `data.duplicate_repair_run` (each run, including a new repair version's) and `data.duplicate_repair_removed` (rows removed).

Until the per-field keys only `rows` and `output` were sent, so a mismatch only in input or cache tokens showed as `rows.equal` plus `output.equal`, as one Mac did on every check from 0.8.2 on. There is no rollup-against-samples key for tokens: it would sum every sample before today, where `rollup_rows` is an index count.

## Archive restore (#526)
Each launch checks the raw archive for turns the store lacks and puts them back (`ArchiveRestore`). Counted only when it does something or can't:
- `data.archive_restore.run`: a launch whose check found days short and restored them.
- `data.archive_restore.restored`: turns inserted from the archive, summed. Near zero on a Mac whose store was never lost; a whole history on one whose was.
- `data.archive_restore.refused.<newer_schema|unknown_columns|in_use|unreadable>`: the archive was not read (a newer build's, open for writing in this process, or unreadable), or failed part-way (`unreadable`). The transcripts then feed the store alone.

## Transcript reads
Non-usage counters, so Sentry metrics, drained by the daily check-in.
- `data.malformed_line`: a complete transcript line that does not decode. Since 2026-12-04 the scanner decodes only the lines that could be a turn (those holding `"assistant"`, a `\u006`/`\u007` escape or a NUL byte, `TurnLineFilter`), so it counts broken lines of that kind; a broken request log or tool result is no longer decoded, so no longer counted. A token field whose shape changed is on a turn line and still counts.
- `data.cursor_reset`: a transcript shorter than its cursor, read again from the start.

## Rollup integrity (#405)
The daily integrity check reads every sample in the background and compares the rollups with them (#388). It now compares each closed day's daily, hourly and project row, and each session whose turns all fall on closed days, with its samples' totals as well as its presence, and rebuilds a row whose tokens, sample count or cost (to within float summation) disagree, or a closed row with no samples left.
- `data.stale_rollups_rebuilt`: rows found stale and marked for a rebuild, summed over the four tables; counted once per check. A cost-mode change rebuilds every rollup at the next launch instead, deliberately, and is not counted here. Near zero on a healthy Mac: a quit between a cycle's batch save of turns and the save of their rollups (only cycles that insert 1,000 turns or more) is one way to raise it.

## Project-day raw read (since 0.9.20, #653)
A project-day rebuild reads its bucket straight from SQLite (`RawSampleReader.BucketReader`) and falls back to the SwiftData fetch, slower and never wrong, when that read gives up. Each recompute that falls back writes one local `[ProjectAggregate]` line with the reason and SQLite's result code, and counts (not usage: a Sentry metric, and `counter.*` in PostHog's `daily_checkin`), no ids, no paths:
- `data.project_raw_read.fallback.<open|prepare|bind|step|decode>`: recomputes whose raw read gave up, by where: the store would not open read-only, a query would not prepare (a renamed table or column), a bind failed, SQLite stopped mid-read (busy past its one-second timeout, I/O, corruption), or a row the model could not have written. Should be near zero; `prepare` on many Macs means a schema change the reader was not told about.

## Allowance detector (#227 phase 2, #332)
A silent check, once a day per account, of whether what a point of each usage window buys has changed. Nothing is shown and nothing Pacer does changes: no UI, no alert, no forecast input (owner's decision, 2026-12-04). Log lines (`[Allowance]`, one per account × window or pair per day, no dollars) and these PostHog events only, under the **Usage data** toggle (`AllowanceTelemetry.send` reads it for the batch; the sink again per event), the per-name and all-names caps, and `AnalyticsPayload` cleaning. Code: `PacerCore/Allowance/`; research and method: `research/allowance/` (#227 phase 1).

**When.** After the daily spend → meter fit, in the same background task (`AppBackgroundService.startSpendMeterFitTask`), off the main actor. `AllowanceDetectorWorker` keeps the last day it measured, so a relaunch the same day does nothing and a run after days away catches up on up to 7 days (each event carries its own `day`; the timestamp is that day's local noon). It never writes the store; its CUSUM state is a small JSON value in the app's private defaults (`pacer.allowance.detector`), not a `@Model`.

**What it measures**, per account (accounts only as the check-in's `account_index` and `plan`):
- **Meter drift** per window (`five_hour`, `seven_day`, each model cap as `weekly_<family>`): yesterday's rise over the rise the stored fit from 14 days earlier predicts for yesterday's spend (a model the fit has no rate for at its pooled rate, plus the fit's intercept per watched hour).
- **Two-meter ratio**: weekly ÷ 5-hour over the hours both were watched, and each weekly model cap ÷ weekly over the hours that model did ≥90% of the spend; drift against the same two weeks the reference fit covers (needs 10 points on the smaller meter there).
- **CUSUM** on the log of each (k = 0.5, h = 8 for a ratio, 16 for a meter, z clipped to ±3; baseline = the first 7 scored days, relearned after an alarm; a meter's relearning waits for a reference fit made wholly after its alarm). Held to `cusum_replay` in `research/allowance/scripts/analyze.py` by `AllowanceCusumTests`.
- **Skipped days** (logged, nothing sent): under 3 points of rise (on the smaller meter for a ratio); over 20% of the day's spend on models the reference fit has no rate for; under 1 point predicted from local spend; no fit 14–28 days old.
- **Early resets**: a meter falling by ≥2 points to ≤1% between readings under 2 h apart that name the same reset. Sent as an event; that window's day (and its pairs') stays out of the CUSUM.
- **Cost rate** (#332): yesterday's effective $ per token (cost ÷ all tokens) against the account's own 14 days before. Only the relative change leaves, banded; never the rate and never a cost.

**Bands.** Every inner band is closed at its outer edge and the outer bands are strict (+5% is `-5..5`, +35% is `20..35`).
- `drift_band`: `<-35`, `-35..-20`, `-20..-10`, `-10..-5`, `-5..5`, `5..10`, `10..20`, `20..35`, `>35` (percent).
- `volume_band`: `1-4`, `5-19`, `20-49`, `50+` points of rise (the smaller meter for a ratio).
- `size_band`: an alarm's estimated change (the CUSUM run's mean, by magnitude): `0-5`, `5-10`, `10-20`, `20-35`, `>35` percent.
- `from_band`: the meter before an early reset, in 10-point bands (`TelemetryBands.percentBand`).

**Events** (all also carry `plan`, `account_index`, `day`):

| Event | When | Properties |
| --- | --- | --- |
| `allowance_day` | a window's day that was not skipped (an early-reset or relearning day still sends it) | `window` (`five_hour`, `seven_day`, `weekly_<family>`), `drift_band`, `drift_pct`, `volume_band`, `top_model` (canonical versioned Claude id, else `other`), `mix` (`baselined`; `new_model` when ≥5% of the day's spend is on models the reference fit has no rate for) |
| `allowance_ratio_day` | a pair's day that was not skipped and has a two-week reference | `pair` (`seven_day:five_hour`, `weekly_<family>:seven_day`), `drift_band`, `drift_pct`, `volume_band` |
| `allowance_alarm` | a CUSUM alarm | `series` (`meter`, `ratio`), `window` or `pair`, `direction` (`less` / `more` per point: a rising series means each point buys less), `size_band`, `cause` (`new_model` when the day's mix was, for a ratio the weekly meter's; else `step`) |
| `allowance_early_reset` | a zeroing inside one cycle | `window`, `from_band` |
| `cost_rate_day` | a day with use on the account and in its 14 days before | `drift_band`, `drift_pct`, `top_model` |

A day sends at most one `allowance_day` per account and window, one `allowance_ratio_day` per pair and one `cost_rate_day` per account; alarms and early resets are rare. On a catch-up after days away every day is measured (the detector's state stays right) but only the newest day (yesterday) sends its day events; an earlier day sends only its alarms and early resets, at most one alarm per account and window or pair, so a week away is not a burst past the cap. The per-name cap is 100 (debug 30). Fleet-wide, a real change shows as every account of one plan moving its `drift_band` on the same `day`.

**Raw drift (#624).** Beside each `drift_band` the three events above carry `drift_pct`: the same relative change as a number in percent (`+12.5` is a 12.5% rise), unrounded. The bands stay, so queries on them keep working, and a band is always the one `drift_pct` falls in. The owner decided on 2026-12-11 that rates and costs may be sent under Usage data.

### Plan rate (#624, part 1)
`plan_rate_day`: each account's fitted live-meter rate, so a per-plan baseline can be computed from many Macs (published later, #624 part 2). Under the **Usage data** toggle, through the same door, caps and `AnalyticsPayload` cleaning as the allowance events. Sent by `AllowanceDetectorWorker`, once a day (its `lastDay` bookkeeping, so a relaunch the same day sends nothing and a catch-up sends only the newest day), per account and window that has a fit made that day by the daily spend → meter fit. Code: `PacerCore/Allowance/PlanRateTelemetry.swift`.

| Property | Value |
| --- | --- |
| `plan`, `account_index`, `day` | as the allowance events (`day` is the last day the fit covers) |
| `rate_limit_tier` | the raw tier string if it is `default_claude_<word>[_<n>x]` (`default_claude_max_20x`), else `other` |
| `window` | `five_hour`, `seven_day` or `weekly_<family>` |
| `pooled_rate` | meter percent per API-dollar, unrounded |
| `r2`, `hours`, `active_hours` | the fit's quality and size |
| `total_spend_usd`, `total_rise` | the fit span's spend and meter rise |
| `unfitted_spend_share` | share of the spend on models too small to fit |
| `method` | the fit method, e.g. `nnls-hourly-v1` |
| `model_rates` | object: canonical Claude model id (else `other`) → rate, for the 5 models with the most spend |

Never sent: an account id, email, organization or project name.

## PostHog

**Client.** Our own, `App/Telemetry/PostHogClient.swift`: an on-disk queue
(App Group `PostHog/queue.json`, at most 1,000 events) posted to
`<host>/batch/` in batches of 100, 30 s after the first queued event or at
once past 20; no timer while the queue is empty; 2xx or a non-429 4xx removes a
batch, anything else backs off (5 min doubling to 1 h); one bounded (2 s)
send on quit; the toggle going off discards the queue. Not posthog-ios: its
SPM package supports macOS but links a vendored PLCrashReporter (a second
crash reporter beside Sentry's), libwebp for session replay, and has
swizzling and remote-config / feature-flag fetches on by default; we would
still have to wrap every call for the caps, the scrubber, the live toggle and
per-event timestamps. So: no session recording, no autocapture, no surveys or
feature flags, no SDK lifecycle events; every event below is ours.

**Person profile on every event.** Every event carries the install's stable profile as `$set` person properties, not only `daily_checkin`: Mac model and name, macOS, version, build config, plan tiers, account count, client counts, install date and age, widget count and kinds:families, settings summaries, menu bar settings and the three toggles. The check-in saves the part it gathers (`PostHog/profile.json` in the App Group container, `AnalyticsProfile.savedKeys`); the cheap part (`AnalyticsProfile.liveKeys`: defaults, bundle, `hw.model`) is read live per event and wins over the saved copy. A first launch before any check-in sends the live part. Everything stays under the Usage data toggle, the caps and `AnalyticsPayload` cleaning. These keys are all already sent by the check-in, so no new kind of data leaves. **Check-in only, never on other events:** per-day tallies and `counter.*`, `refreshes.*`, `cli.*`, forecast accuracy, usage bands, `lifecycle.*` counters and timings (except `lifecycle.login_item`), `energy.*`, `env.*_bucket`, `models.present`, `checkin.*`. Repeating them would double count, and several need store reads that must never run per click.

**Config.** `PacerPostHogToken` / `PacerPostHogHost` in Info.plist from
`PACER_POSTHOG_TOKEN` / `PACER_POSTHOG_HOST` in `project.yml` (the token is
public by design, like the DSN; either empty → no PostHog). GeoIP from the
request IP is wanted and the project keeps anonymize_ips off.

**Identity.** `distinct_id` = Sentry's install id (`INSTALLATION` in
Sentry's App Group cache folder; created in Sentry's format if Sentry has
not run, `AnalyticsIdentity`), so one Mac is the same in both tools.

**Sentry → PostHog link.** While Usage data is on, every Sentry event carries
a `posthog` context whose `url` is that Mac's person page,
`https://us.posthog.com/project/678727/person/<install id>`
(`PostHogPersonLink`, set and cleared with the toggle in
`TelemetryController.syncPostHogLink`). A context rather than a tag because
Sentry renders a context URL as a link and a tag as a search filter. The id
is the random install id Sentry already holds, so the link adds nothing
identifying. `TelemetryScrubber` exempts exactly this URL shape (its
long-token rule would otherwise redact it); `TelemetryScrubberTests`.

**Every event** carries `distinct_id`, `$lib` (`pacer-macos`),
`$lib_version`, `$os`, `$os_version`, `$app_version`, `$app_build`,
`build.config` (`debug` / `release`; the maintainer's Mac is filterable),
`$process_person_profile`.

**Gates and caps.** `LaunchMode.isNormalLaunch` and not `PACER_TELEMETRY=off`
(no PostHog in tests, renders, probes, self-tests); the Usage data toggle on
every capture and every send; `TelemetryBudget.takeAnalytics`: 500 events a
day per Mac (debug 100), 100 per event name (debug 30), `tab_viewed` and
`menubar_opened` 200 (debug 50); `daily_checkin` and `widget_inventory`
exempt. Drops counted as `telemetry.capped.analytics` and
`telemetry.capped.analytics.<name>`, which the next check-in carries.

**Cleaning** (`AnalyticsPayload`, the last step before the queue): keys naming
forbidden data are dropped (`email`, `path`, `prompt`, `account_id`,
`org_id`, `project`, `cost_usd`, `message`, …); strings go through
`TelemetryScrubber`, then UUIDs → `<id>`, file paths → `<path>`, 200 chars
max. Constructors (`AnalyticsEvents.swift`) take enums; names outside a known
list become `other`, free strings are tokenized (`[a-z0-9_.:+-]`).

**Person properties** (`$set`) on `app_launched` and `daily_checkin`:
`version`, `build.config`, `macos`, `menu_bar.shown`, `menu_bar.chips`
(built-in chips `,`-joined, `scoped` for any per-model chip, `hidden`),
`menu_bar.icon_style`, `menu_bar.icon_driver` (window kind),
`toggles.crash_reports`, `toggles.performance`, `toggles.usage_data`; on
`daily_checkin` also `accounts.count`, `accounts.plans`, `install.age_days`,
`env.model`, `env.model_name`; on the `daily_checkin` event also `collections.count` (project collections, #634; exact, like `accounts.count`); on `widget_inventory` `widgets.count`,
`widgets.kinds`, `widgets.families`. `$set_once`: `install.first_seen`.

**Events** (all fire on a user action or once a day; nothing per scan cycle,
frame or forecast):

| Event | Where | Properties |
| --- | --- | --- |
| `app_launched` | `applicationDidFinishLaunching` | `origin`: `login_item`, `manual`, `after_update`, `other` |
| `app_quit` | terminate path | `uptime_minutes` |
| `update_installed` | first launch on a new version | `from_version`, `to_version` (digits and dots only) |
| `dashboard_opened` | dashboard window becomes visible | `trigger`: `menu`, `hotkey`, `notification`, `settings`, `widget`, `launch`, `dock`, `other` |
| `dashboard_closed` | window closed or hidden by the hotkey | `open_seconds` (coarse) |
| `tab_viewed` | on leaving a tab, or closing on it | `tab` (`dashboard`, `history`, `projects`, `models`, `settings`), `dwell_seconds` |
| `detail_opened` | modal root set or pushed; each sheet/popover appears | `which`: `day`, `project`, `session`, `projection` (prediction details / compare models), `alias_manager`, `alias_editor`, `collections_manager`, `collection_editor`, `bulk_merge`, `chart_share`; `pushed` |
| `control_changed` | card controls (`AnalyticsSettings` watch list, plus the project budget toggle) | `card`, `control`, `value`: History/Models/Projects `range` (`7d`…`all`), Models `grouping`, heatmap `metric`, table `sort` columns, toolbar `account_scope` (`all` / `one`, never the id), `project_budget` `enabled` |
| `export_used` | after a successful export | `flavor`: `daily_totals_csv`, `daily_by_model_csv`, `project_totals_csv`, `chart_image_copy`, `chart_image_save`, `chart_image_share` |
| `chart_share_shown` | the first hover on a chart card that has a share control, at most once per chart per calendar day (`ChartShareShownGate`), so share rates can be computed per chart | `chart`: `five_hour`, `seven_day`, `scoped`, `other` |
| `chart_image_shared` | the system share picker (Share…) finished: a service was chosen and shared or failed, or the picker was dismissed | `service`: `messages`, `mail`, `airdrop`, `notes`, `reminders`, `photos`, `copy_link`, `x`, `slack`, `discord`, `linkedin`, `other` (matched on the service's English title; any unlisted or localized title is `other`, the title never leaves the Mac); `outcome`: `shared`, `failed`, `cancelled`; `chart`: as above. Nothing about the image or the recipient. The card's footer is the fixed text `pacer.andrechek.com`; no other data about the image is recorded |
| `report_problem_opened` | Send Feedback window opened (named for its old title, "Report a Problem", so the series carries on) | `from`: `help_menu`, `status_menu`, `settings`, `sidebar` |
| `feedback_sent` | Send Feedback window: accepted by the site's endpoint, or handed to Open GitHub Issue | `kind`: `idea`, `problem`, `other`; `via`: `site`, `github`. Never the text, the email or the files |
| `setting_changed` | `AnalyticsSettings` watch list | `setting`; `value` only for bools and fixed sets (icon style, alert source, cost mode, time range, chips summary, icon driver as window kind); thresholds, ports and hours send the key alone; tokens, hosts and paths are not watched. Also `open_at_login` (`true`/`false`, sent by the Startup toggle itself: it is a login item, not a defaults key) and `desktop_extra_data_dirs` (`true`/`false`: whether any extra Desktop data folder is set, sent by the Desktop card's add and remove actions; its key holds the folder paths, so the watch never reads it) |
| `menubar_opened` | `menuWillOpen` | — |
| `menubar_item_clicked` | status menu items | `item`: `open_pacer`, `settings`, `report_problem` (Send Feedback…), `install_update` (Update to … — Restart), `quit` |
| `menubar_context_action` | defined, not fired: the status item has no right-click menu today | `item` |
| `widget_inventory` | daily check-in, `WidgetCenter.getCurrentConfigurations` | `widgets`: list of {`kind`, `family`, `primary_window` / `secondary_window` (window kind or `default`), `range`, `pinned_project` (bool)}; `count`; `refreshes.<Kind>` (yesterday's granted timelines, `WidgetRefreshLog`) |
| `widget_tapped` | app opened by `pacer://widget?kind=&family=` (widgets carry `widgetURL`) | `kind`, `family` |
| `cli_command` | daily check-in, from `CLIRunLog`, timestamp = when it ran | `subcommand` (one of `Pace.subcommands`, `mode` included, else `other`; `pacer mode`'s value is never recorded), `flags` (names only, `pacing`, `switch-grace`, `through-next-pause` (since 0.9.17, #612) and `until-pause` (after 0.9.18) included), `outcome` (`ok`, `failure`, `misconfigured`, `hung`, `other`), `exit_code` (other only), `duration_bucket`, `source` (`api`/`offline`/`none`), `sample_weight`; at most 100 a day, evenly thinned |
| `shortcut_run` | each App Intent's `perform` | `intent` (struct name, allow-listed) |
| `api_request` | daily, tallied per route and client | `endpoint` (allow-listed route), `client` (family from User-Agent: `curl`, `python`, `prometheus`, …; the header is never sent), `count` |
| `notification_shown` | after a banner is posted | `kind` (`threshold`, `reset`, `burn_rate`, `global_reset`, `daily_cost`, `project_budget`, `custom_rule`, `daily_summary`, `test`), `window` (kind) |
| `notification_action` | notification response | `action`: `mute`, `open`, `click`, `dismiss`; `window` |
| `arena_speed_up` | compare sheet's Speed up (`ArenaSpeedUp`), and when a speed-up ends on its own | `action`: `start`, `stop`, `caught_up`, `time_up`; `from` (start only): `in_use`, `battery`, `low_power`, `thermal`, `low_memory`, `busy`, `full`, `unknown`; `workers` (start only, this Mac's most, as a band): `1`, `2-4`, `5-8`, `9+`; `minutes` (every end, coarse) |
| `daily_checkin` | daily check-in | every field the Sentry `checkin.snapshot` carried until 2026-11 (settings, clients, accounts and plans, usage bands, lifecycle, environment, install, widgets, models present, `counter.*`) |
| `allowance_day`, `allowance_ratio_day`, `allowance_alarm`, `allowance_early_reset`, `cost_rate_day` | once a day, after the spend → meter fit | bands and `drift_pct`; see "Allowance detector" above |
| `plan_rate_day` | once a day per account and window with a fit | the fitted rate and its quality; see "Plan rate" above |

**Locale and language (2026-12-04).** `daily_checkin` carries six `env.*`
fields so the owner can decide whether translations and a display currency
(#199) are worth building (`LocaleFields`, `LocaleFieldsTests`). PostHog only:
Sentry's core keys do not include them, and they are sent under the Usage data
toggle like the rest of the check-in. Each is one code from a closed list; a
value outside its list becomes `other`. Never a full locale identifier (no
`@calendar=` or `@rg=` keywords, no script or variant), time-zone name or
keyboard layout.

| Property | Source | Allowed values |
| --- | --- | --- |
| `env.language` | first of `Locale.preferredLanguages`, language part only | ISO 639 code (`en`, `de`, `zh`), else `other` |
| `env.region` | `Locale.current.region` | ISO 3166 alpha-2 (`US`), else `other` |
| `env.currency` | `Locale.current.currency` | ISO 4217 (`EUR`), else `other` |
| `env.measurement` | `Locale.current.measurementSystem` | `metric`, `us`, `uk` |
| `env.hour_cycle` | `Locale.current.hourCycle` | `12`, `24` |
| `env.app_language` | `Bundle.main.preferredLocalizations.first`, language part | ISO 639 code (`en` until Pacer is translated), else `other` |

Privacy: region and language are as coarse as the GeoIP country PostHog
already derives, and none of them is a prompt, project, file, account or cost,
so the README's promise is unchanged and its "Privacy" section is not edited.

The `chart_image_copy`, `chart_image_save` and `chart_image_share` names above are `flavor` values of `export_used`, not event names: query `export_used` filtered on `flavor`, not `chart_image_*` events. `chart_image_share` is the Share… click (before a service is chosen); `chart_image_shared` is the outcome.

**Doors.** PacerCore code calls `Analytics.capture` (no-op until the app
installs `PostHogAnalyticsSink`). The widget and the CLI never link PostHog:
the widget's taps arrive as URLs and its refreshes through `WidgetRefreshLog`;
the CLI's runs through `CLIRunLog` (start lines carry flag names,
`CLIRunLog.flagNames`, known names only). A run with `PACER_RUN_LOG=skip` in
its environment is not logged, so not counted in `cli.*` or `cli_command`:
it is for a caller that runs `pacer` many times a minute, which would fill the
log's 512 KB cap within hours and trim away the runs it counts.


Status: PLAN, not built. Branch `exp/sentry-telemetry`, rebased on main aa7fbf7a (2026-11-02). Written 2026-10-21 from a code survey of
this tree, sentry-cocoa 9.30 source, Sentry docs, and live tests against the `ericandrechek/pacer`
project.

## Feed requests (since 0.9.5, owner's decision 2026-11-25)

The two periodic requests Pacer makes to its own site, the Sparkle appcast
(`/appcast.xml`) and the curated price history (`/price-history.json`), carry
headers so the site can count active Macs and versions. The site turns each
of these requests into one `feed_request` event in PostHog ("Feed request
counting on the site", below). Nothing goes to Sentry for this. The `X-Pacer-*` headers only ever
reach pacer.andrechek.com: Sparkle also puts its `httpHeaders` on update
archive/delta downloads and release-notes fetches (GitHub releases), so the
updater delegate strips every `X-Pacer-*` header from those requests
(`willDownloadUpdate`) and declines release notes hosted anywhere else.

| Header | Value | Sent |
| --- | --- | --- |
| `X-Pacer-Check` | `manual` (the user chose "Check for Updates…") or `scheduled` (Sparkle's launch and background checks, every price fetch) | every Mac, every request |
| `X-Pacer-Since-Last-Check` | `lt1h`, `1-6h`, `6-12h`, `12-24h`, `1-7d`, `gt7d` or `never`: time since the previous request of the same kind, from Pacer's own persisted dates (`pacer.appcast.lastCheck`, `pacer.priceHistory.lastFetch`; Sparkle's `lastUpdateCheckDate` is already "now" when the delegate runs) | every Mac, every request |
| `X-Pacer-Version` | `CFBundleShortVersionString` | price history only (the appcast's Sparkle User-Agent has it) |
| `X-Pacer-First-Today` | `1` on the first request of each kind (appcast, price history) in the Mac's local day, absent otherwise (#634). The last day sent is persisted per kind (`pacer.appcast.lastFirstToday`, `pacer.priceHistory.lastFirstToday`), the attempt counts, a failed one included; the fallback host never gets it and does not use the day up. Not identifying (one bit a day, the same on every Mac) | every Mac, whatever the toggles; only the user's own app (not in tests or diagnostic modes, which also leave the day unused) |
| `X-Pacer-Build` | `release` or `debug` (`TelemetryController.buildConfig`; a source build otherwise reports a release version in the User-Agent) (#634) | every Mac, both feeds, whatever the toggles; only the user's own app |
| `X-Pacer-Id` | the install id, the same as PostHog's `distinct_id` | **only while Usage data is on**, decided for each request; absent when off, with `PACER_TELEMETRY=off`, in tests, in diagnostic launch modes, and before the id exists |

The appcast headers are set on `SPUUpdater.httpHeaders` from
`updater(_:mayPerform:)`, which runs before every check; the price-history
headers come from `FeedRequestHeaderProvider`, whose extra (the id) the app
installs from `App/Telemetry/FeedRequestIdentity.swift`. Nothing else about
either request changes. Code: `PacerCore/Util/FeedRequestHeaders.swift`.

### Feed fallbacks (since 0.9.5)

When pacer.andrechek.com cannot be read, Pacer reads the same file from `main` on
`raw.githubusercontent.com` (`FeedFallback`; no `X-Pacer-*` header is ever sent
there) and reports it:

- `Telemetry.problem("feed unreachable")`: crash-reports toggle and `.error` cap, at
  most one per feed per 24 h (`pacer.feed.problemReported.<feed>`, persisted).
  Tags: `feed` (`appcast`, `price_history`), `error.domain` (`NSURLErrorDomain`, `http`,
  `decode`, `SUSparkleErrorDomain`, else `other`), `fallback` (`ok`, `failed`); extra
  `error.code`, and `http.status` when the site answered with one (price history).
  Counts toward the appcast only when the primary check failed with a network or
  appcast error, never for "no update".
- Counter `feed.fallback_used.appcast` / `feed.fallback_used.price_history`, each use.
  The appcast's is reported once the fallback check has ended (the check after the failed one).

Also "update download failed" (`feed=update_archive`, `error.domain`, `error.code`,
`error.underlying_domain`/`error.underlying_code` when present), from Sparkle's
`failedToDownloadUpdate`, under the same once-a-day limit; `lifecycle.update_error` is unchanged.

## The website (pacer.andrechek.com, `site/`)

The site reports to the app's PostHog project (the owner's decision,
2026-11-24), never to Sentry; the one thing it sends Sentry is the app's own
feedback, relayed (see "Feedback" below). Every event carries `surface: 'website'`, so web
and app events never mix, and `environment` (`production` on
pacer.andrechek.com, `preview` on workers.dev, else `development`). Nothing
links a web visitor to an install: conversion is read in aggregate,
`website_download` counts against new installs from `daily_checkin`.

**Browser** (`site/src/components/PostHog.astro`, `site/src/scripts/analytics.ts`):
`persistence: 'memory'` (no cookie, nothing in localStorage, a new random id
per page load), `person_profiles: 'identified_only'` with nothing ever
identified; autocapture, replay, heatmaps, dead clicks, web vitals, surveys,
feature flags and exception capture off; `respect_dnt`, and not loaded under
Global Privacy Control, automation or on localhost. PostHog receives the
visitor's IP with each request and the project keeps it (anonymize_ips is off
for the app); posthog-js cannot drop it.

| Event | When | Properties |
| --- | --- | --- |
| `$pageview` | every page load | PostHog's standard page properties |
| `download_clicked` | a Download link, or the Homebrew command copied | `source`: `button` \| `brew_copy`; `placement`: `hero`, `home-end`, `features-end`, `header`, `menu` |
| `docs_link_clicked` | a link to the repo's docs | `href` (one of the site's own links) |

**Worker** (`site/worker/lib.ts`, `site/worker/pageview.ts`), sent
server-side in `ctx.waitUntil`, so it never delays the answer:

| Event | When | Properties |
| --- | --- | --- |
| `website_download` | a GET of `/download/`, not from a crawler, not with DNT or GPC | `country` (Cloudflare's), `version` (the DMG redirected to), `environment`, `distinct_id` a random UUID per download, `$process_person_profile: false`, `$ip: null`, `$geoip_disable: true` |
| `page_view` | a GET of a page (crawlers and agents included) or of `/.well-known/search`; not HEAD, not a 404, not with DNT or GPC | `path` (the matched route, never a query string), `class` (`human` \| `search_crawler` \| `ai_agent` \| `other_bot`, from `Accept: text/markdown` and the User-Agent, which is not sent), `representation` (`markdown` \| `html`), `status` (`2xx` \| `3xx` \| `304` \| `4xx` \| `5xx`), `environment`, `distinct_id` a random UUID per request, `$process_person_profile: false`, `$ip: null`, `$geoip_disable: true` |

**Cloudflare Web Analytics** is on for the domain (the owner's decision,
2026-11-28): Cloudflare's cookieless beacon, injected into every page by
Cloudflare and reporting to Cloudflare, not PostHog. The CSP allows it
(`site/public/_headers`).

The visitor's IP never reaches PostHog from the Worker: the request is the
Worker's own. The site's Privacy page says all of this in plain words; change
both together.

## Feedback (`POST /api/feedback`, `site/worker/feedback.ts`)

The site's Worker takes the app's feedback and forwards it to Sentry as **user
feedback**, in the app's own project (the DSN in `site/wrangler.jsonc` is
`project.yml`'s `PACER_SENTRY_DSN`, public by design). The app posts JSON; the
Worker checks every field, builds the envelope itself from the checked values,
and posts it from Cloudflare, so the sender's IP address and request headers
never reach Sentry.

**Request** (`Content-Type: application/json`, `User-Agent` starting
`Pacer/`, at most 12 MB):

| Field | Shape |
| --- | --- |
| `kind` | `idea` \| `problem` \| `other` |
| `message` | 1–10,000 characters, not blank |
| `email` | optional; an address, ≤ 254 characters (blank counts as none) |
| `appVersion`, `appBuild` | `X.Y.Z[-pre]`; the build number |
| `devDescribe` | optional; `git describe` of a dev build (makes it `development`) |
| `macOS` | `26.1`, or `26.1 (25B78)` |
| `model` | `hw.model`, e.g. `Mac16,8`, or `unknown` (the app's word when sysctl fails) |
| `locale` | optional; `en_CA` |
| `installId` | optional; the install id, **sent by the app only while Usage data is on** |
| `attachments` | optional; at most three `{filename, contentType, base64}` (the app keeps them to 8 MB in all once encoded): a file name (no path; no control, zero-width or bidi characters), `image/png` \| `image/jpeg` \| `text/plain` \| `application/json` \| `video/quicktime`, standard padded base64 of at most 8 MB decoded |

Any other field, or any value off its shape, is refused with `400 {ok: false,
error}` and a short reason; nothing is forwarded. Also refused: not `POST`
(405), another User-Agent (403), another content type (415), over 12 MB by
`Content-Length` or as it streams (413). The caps keep a request well under the
isolate's 128 MB (the body, its parsed copy, the decoded files and the
envelope are in memory together; the body cap bounds that, whatever the number
of files): an isolate that runs out is restarted with every
request it is serving, price-history requests included.

**What Sentry gets:** one envelope with a `feedback` item and an attachment
item per file:

- `contexts.feedback`: `message`, `contact_email` (only when given), `source:
  website-proxy`. No `name`: Sentry shows it as the reporter's name; the kind
  is a tag. Sentry takes 4,096 characters at most, so a
  longer message is cut there with a note, and the whole text goes with it as
  `feedback-message.txt`.
- tags `kind`, `app_version`, `macos`, `model`, `source: website-proxy`,
  `site_environment` (`production`, or `preview` on workers.dev).
- contexts `os` (macOS, version, build), `device` (Mac, model), `app`
  (version, build, `dev_describe`), `culture` (locale).
- `release` and `environment` as the app's own SDK names them
  (`com.ericandrechek.pacer@<version>+<build>`, `production`; a dev build
  `@dev+<build>`, `development`), so a report sits beside that build's
  crashes.
- `user: {id: installId}` only when the app sent one; never an address.
  `platform: other` and `sdk.settings.infer_ip: never`, so Sentry does not
  infer one either (it would only ever see Cloudflare's).

The app answers on `{ok: true, id}` (the event id) or an error: `429` passes
Sentry's rate limit on with its `Retry-After`, and Sentry refusing, failing or
taking over 20 s is `502`.

**Before sending, the app** takes credentials out of the message with
`FeedbackRedactor` (not `TelemetryScrubber`: the message is the person's own
words, sent on their click, so paths and emails in it stay; the owner's
decision, 2026-11-25; the Worker checks shapes and does not clean free text),
and takes `TelemetryBudget.take(.feedback)` (five a day per Mac).

**Abuse.** There is no per-address rate limit: on Cloudflare's Free plan that
would need KV or a Durable Object. What bounds it: only a `Pacer/` User-Agent
is served, bodies are capped, every field is shape-checked, every refusal is
logged (`feedback refused` with the reason, never the address), and the
feedback category is Sentry's own, not the errors quota. Sentry's spike
protection applies; per-key rate limits are a Business-plan feature
("Send caps"), so the free plan has none. None of this lets anyone do more than
the DSN already allows: it ships in the app, and anyone can post to it
directly.

**CPU.** A text report costs well under a millisecond of the Worker's CPU. Parsing and decoding
a body costs about 0.6 ms per MB on a fast Mac (2.7 MB, about 2 ms; 12 MB,
about 7 ms), so on the Workers Free plan's 10 ms a report with an attachment of
more than a few MB may be stopped by Cloudflare (error 1102) and should be
retried without it, or sent straight to Sentry as Report a Problem does today.

## Feed request counting on the site (since 2026-11-25, `site/worker/lib.ts`)

How many Macs run Pacer, and on which versions, counted from every Mac,
telemetry toggles or not: every Pacer from 0.9.4 on fetches the update feed
(`/appcast.xml`, Sparkle: at launch and every 6 hours) and the price history
(`/price-history.json`, about once a day on the catalog's 24-hour refresh,
retried hourly after a failure; from 0.9.6 on, on the price list's own daily
clock, since it is the app's primary price source, #469) from
pacer.andrechek.com. Both paths run the
site's Worker (`run_worker_first`), which returns the static file exactly as
the assets layer answers it, untouched, and then, in `ctx.waitUntil`, posts
one event to the app's PostHog project. Nothing about the count can change or
delay the answer (`site/README.md`, "The Worker").

The cost (owner's decision, 2026-11-25): the site is on the Workers Free plan,
whose request limit is daily and account-wide. Past it, Worker-first paths
answer 429 until 00:00 UTC, update checks included. Pacer 0.9.5 and later
then read both files from `main` on raw.githubusercontent.com ("Feed
fallbacks"); 0.9.4 has no fallback, so its checks fail until the reset.
Accepted until Macs are on 0.9.5.

**Counted:** GETs whose User-Agent starts `Pacer/` (304s too: a conditional GET
is still a check). Not HEAD or any other method, crawlers, browsers, `curl`
(the release workflow's and `bin/ship.sh`'s own checks), or a request with Do
Not Track or Global Privacy Control.

| Event | When | Properties |
| --- | --- | --- |
| `feed_request` | a counted GET of either file | `surface: 'feed'`; `environment` (`production` on pacer.andrechek.com, `preview` on workers.dev, else `development`); `file` (`appcast` \| `price_history`); `status` (the asset's: 200, 304, …); `app_version` (`X-Pacer-Version` when it is X.Y.Z[-pre], 20 characters at most, else the version in Sparkle's `Pacer/<version> Sparkle/<version>`, else null); `app_build` (the build in CFNetwork's `Pacer/<build> CFNetwork/<v> Darwin/<v>`, the price history's request, else null); `sparkle_version`; `darwin_major` and `macos_major` (from `Darwin/<v>`: 20–24 → 11–15, 25 → 26, 27 on → the same number; null when unknown); `country` (Cloudflare's); `window_6h` (UTC day and 6-hour window, `2026-11-25/2`); `pacer_id_present`; `check_kind`, `since_last_check`, `first_today` and `build` (below; left out when the header is absent); `$process_person_profile: false`, `$ip: null`, `$geoip_disable: true`, `$lib: 'pacer-site-worker'` |

**Request headers** ("Feed requests" above has what the app sends and when):
each value is checked against its list here, and anything else is recorded as
`unknown`; an absent header leaves its property out.

- `X-Pacer-Check` → `check_kind` (`manual`, `scheduled`).
- `X-Pacer-Since-Last-Check` → `since_last_check` (`lt1h`, `1-6h`, `6-12h`,
  `12-24h`, `1-7d`, `gt7d`, `never`).
- `X-Pacer-Version` → `app_version`, over the User-Agent's (CFNetwork's carries
  only the build).
- `X-Pacer-First-Today` → `first_today: true` only for the exact value `1`;
  anything else leaves the property out.
- `X-Pacer-Build` → `build` (`release`, `debug`; else `unknown`).
- `X-Pacer-Id`, sent **only while the Usage data toggle is on**: taken as
  `distinct_id` verbatim (a UUID, or a hex token of 16–64 characters; anything
  else is ignored), so the count joins that Mac's own analytics;
  `pacer_id_present: true`. Still no person profile. Without it, `distinct_id`
  is a new random UUID per request, `pacer_id_present: false`, and nothing ties
  one request to another.

**Never sent:** the client's IP address (the POST is the Worker's own, from
Cloudflare, and `$ip` is null with GeoIP off), the request's headers, the
User-Agent itself, cookies, the query string. Every property is one of the
checked shapes above, so there is no free text for `TelemetryScrubber` to
clean; the Worker never runs the app's code.

**Reading it.** Macs per day, every Mac, no id (#634): count price-history
requests with `first_today` (one per Mac per local day; a day whose first
request never reached the site is missed, and a Mac that crosses midnight
in another time zone can count twice; older apps send none). Tell source
builds apart with `build` (absent on older apps). Macs with Usage data on: distinct `distinct_id` where
`pacer_id_present`. All Macs: `check_kind = 'scheduled'` appcast requests per
`window_6h` (each Mac checks about once per window, and a launch adds a
check), split by `app_version` (Sparkle's User-Agent carries it); or
price-history requests per UTC day, about one per running Mac (count
`since_last_check` other than `lt1h` to leave out hourly retries), whose
`app_version` comes from `X-Pacer-Version` (0.9.5+) and before that only
`app_build`, which maps to its version through the appcast's
`sparkle:version`. Before 0.9.5 there is no `check_kind`, so manual checks
inflate the appcast count a little. A Mac that is offline is not seen, nor is
a request that fell back to raw.githubusercontent.com ("Feed fallbacks"). The website's events (`surface: 'website'`) and these
(`surface: 'feed'`) never mix.

**Volume and caps.** About five events a day per Mac, on PostHog's free
quota with the app's own; no per-Mac cap applies (there is no Mac to cap, only
requests), and anyone can send a `Pacer/` User-Agent: a flood shows up as an
outlier in `country` and `window_6h`. Every feed request is also a Worker
request, so a flood of any User-Agent can use up the account's daily request
limit, and the feed then answers 429 until 00:00 UTC (above; `site/README.md`,
"What routing the feed through the Worker costs").

**Privacy page:** no new disclosure, the owner's decision (2026-11-25). It
lists update checks and the price history among the connections Pacer makes;
its line saying those carry no usage data was removed.

## Memory and slow refits (#389)
`memory.footprint_mb` gains `pressure`, `thermal`, `low_power`, `load_per_core` (lt1, 1_2, 2_4, 4_8, gt8), `compressor_gb`, `swap_gb`, `ram_gb`, `peak_mb`, `file_mb` (power-of-two bands).
`memory.pressure_change`: count, at most once per level per 15 min; the first six attributes above with `ram_gb`, plus `from`, `footprint_mb`, `file_mb`.
`engine.refit_ms` is awake time, not wall. It also carries those Mac attributes, plus `verdict` (asleep, starved, disk, busy, blocked), `cpu_share`, `core_wait_share` (10-point bands), `pagein_mb`, `read_mb`, `window`, `slow`.
`engine.recompute` span durations are awake time; attributes add the same (no `window` or `slow`) plus `core_wait_ms`.
`main_thread.stall_ms` gains `pressure`.
Tallies: `memory.pressure.enter.{warning,critical}`, `memory.pressure.{warning,critical}_minutes`, `engine.refit.deferred_pressure`, `engine.refit.skipped_running`.
Behaviour under pressure: at `.warning` the refit floor doubles and each refit asks the arena for the pick only; at `.critical` the floor is six times, live requests stop, record backfill waits and engines shed scoreboards. The grader follows the same levels (`ArenaMemoryHold`): `.warning` one worker at the everyday share, `.critical` no back-scoring.

## Grader passes skipped and run (2026-12)
The forecast grader's 15-minute pass reads an account only when something can have become gradable since its last read (`ArenaRecordScorer.quietCheck`). Two tallies, drained by the daily check-in as Sentry metrics (non-usage keys), one count per account per pass:
- `arena.grader.skipped`: nothing read of the account's history: no limit rows written since its last read and no followed cycle's reset passed, or only the rows written since were read and showed no new cycle.
- `arena.grader.ran.<reason>`: the account was read to grade. `reason` is one of six fixed words: `first` (the process's first pass), `inputs` (the grade inputs or the runnable models changed), `ceiling` (a day since its last full pass, the backstop), `rewrite` (older limit rows were folded back or adopted), `due` (a cycle another had followed reached its reset), `new_cycle` (the rows written since show a reset not seen before, or a change in the windows the latest poll reports, such as one that dropped out and came back).
No ids, counts of rows or times. Read beside `forecast.error_pp` and its `model` attribute (the pick) per release to see that skipping changed nothing it should not.

## Arena history generations (2026-12)
Every six hours each account's arena history is read again in full (`ArenaHistoryCache`). It keeps its generation, and with it every learned model trained and calibration backtest made on it, only when the read matches it exactly and no other input moved; a day after a generation began it starts a new one whatever the read says. A move of the device's UTC offset starts a new one at the next use of the history, extensions included, not at the six-hourly read. All of this is history reuse, which ships switched off (`ArenaHistoryReuse`, on locally with `defaults write com.ericandrechek.pacer arena.historyReuse -bool YES`, `docs/perf-tuning.md`): off, every six-hourly read is a new generation counted as `disabled`, so the fleet's tallies show it is off. Tallies, drained by the daily check-in as Sentry metrics, one per six-hourly read and, with reuse on, one per offset move:
- `arena.history.reused`: the generation carried on.
- `arena.history.retrained.<reason>`: a new generation, so the models train again. `reason` is one of ten fixed words (`ArenaRebuildReason`): `late_data` (a reading or turn before the last build's end added, changed or removed), `catalog` (the same turns priced differently, or the price catalog, price ledger or cost mode changed), `windows` (a meter appeared or went away), `timezone` (the device's UTC offset moved: travel or a daylight-saving change), `version` (app build or a model's version), `params` (a model's settings or `EngineParams`), `plan` (the account's plan tier), `models` (the models whose weights are on this Mac), `ceiling` (a day old), `disabled` (history reuse is off for this read or was off for the generation it replaces: every read starts a new one, as before reuse).

What to compare before and after a release that changes this: `forecast.error_pp` (median miss of the pick, per window kind and plan), `forecast.gap_to_best_pp`, the pick itself (the `model` attribute of those: the winner per window), `forecast.ranked_models` and `forecast.cycles`, `forecast.band_coverage` per level (it should not move when trained models and backtests are reused), all sent once a day and tagged with the release; and `engine.refit_ms` for refit counts.

## Decisions already made (Eric, 2026-10-21)

- Sentry only for now. Evaluate adding PostHog after seeing what Sentry lacks.
- Crash reporting AND usage data are ON by default, each with its own Settings toggle.
- IP addresses are collected (`sendDefaultPii = true`) so we can see where users are.
- Sentry's own install ID is used (random UUID in its cache folder), no Pacer-made ID.
- Existing users get a release-note bullet and the README rewrite, no in-app notice.
- Apply for Sentry's open-source plan after the first release that carries this.

## Free plan fit

| Quota (Developer, monthly) | Expected use at ~100 installs | Guard |
| --- | --- | --- |
| 5,000 errors | crashes (rare) + hang/diagnostic reports | per-Mac daily send caps ("Send caps" below) in `beforeSend`; over-quota is dropped, never billed |
| 5M spans | 1 heartbeat/day + slow scan cycles (> 1 s, cap 20/day) ≈ 1M worst case | caps |
| 5 GB metrics | stall, click-lag, scan summary values | only stalls ≥ 250 ms; tiny |
| feedback | own category, not the error quota | — |
| sessions | not billed | — |

Limits that matter: 30-day retention (active-install history only goes back 30 days), no GitHub
integration (no automatic issues; email alerts work; `set-commits --local` still gives suspect
commits), no profiling, no Seer. The open-source plan lifts all of these.

## Verified so far

- Location: an error event sent with IP `{{auto}}` came back with `geo.country_code`,
  `geo.subdivision`, `geo.city` (test issue PACER-1, resolved).
- Query layer accepts `count_unique(user.id)` grouped by `release`, `user.geo.country_code`,
  `user.geo.city` on spans, and grouped by `release` on logs and metrics.
- Release-health sessions carry the install ID as `did` (SentryHub.m), so per-version user counts
  work without our own ID.
- NOT yet verified: hand-built test transactions (two attempts) never appeared, not even as drops.
  The real SDK is the first thing to prove (Phase 1 verification).

## Send caps

The Sentry DSN is public (it ships in the binary), and the free plan has no
server-side per-key rate limit (that is Business-only). Any one install, or
anyone who copies the DSN out of the app, could burn the month's quota; the
scarce one is errors (~5k a month). A Debug build on the maintainer's Mac sent
~14,000 `main_thread.stall_ms` metrics in a week. So the app limits itself.
This bounds what an honest Mac can send; it cannot stop someone replaying the
DSN by hand (that needs Sentry's inbound filters or a relay).

Per Mac, per UTC day (`TelemetryBudget`, PacerCore; constants in
`TelemetryBudget.Limits`; where each count is kept is under "State" below):

| Kind | Release | Debug |
| --- | --- | --- |
| error events (excluding crashes) | 25 | 10 |
| app hangs | 10 | 3 |
| crashes (fatal, incl. forwarded widget/CLI crash reports) | 10 | 5 |
| MetricKit diagnostics | 10 | 10 |
| user feedback | 5 | 5 |
| transactions/spans (by root transaction) | 150 | 40 |
| metrics, per metric name | 300 | 60 |
| `main_thread.stall_ms` specifically | 100 | 20 |

Slow-scan traces keep their own, tighter 20 a day inside the transaction cap.
Debug is `#if DEBUG` (`build.config` debug).

- **Where applied**: `beforeSend` (errors, hangs, crashes, MetricKit; returns
  nil over budget), `tracesSampler` (root transactions; over budget samples at
  0), `beforeSendMetric` (per name; stall has its own), the Send Feedback
  window (its endpoint POST; over the cap it offers the GitHub issue instead),
  the CLI's `pacer feedback` POST, and
  `CrashReportForwardingService` (widget/CLI crash envelopes; these bypass the
  SDK's hooks, so they spend the crash budget directly).
- **State**: two dictionaries (UTC day + counts), so a relaunch loop cannot
  reset them (#505). The feedback count, which the CLI's `pacer feedback`
  and the app's sheet share, is in the App Group defaults
  (`pacer.telemetry.budget`). Every other count (errors, hangs, crashes,
  MetricKit, transactions, metrics, analytics) is spent by the app alone and
  kept in its own defaults (`PacerPreferences.privateStore`, the same key):
  the busy ones persist every few seconds, and each write to the App Group
  store re-ran every `@AppStorage` view and change observer in the app. On
  the first launch after the upgrade the app carries today's counts over from
  the App Group dictionary, writing its own store before it rewrites the old
  one with the feedback count alone; the CLI leaves them for the app. Checks
  are in memory; rare kinds persist at once, metrics and transactions at most
  every 10 s and on quit.
- **Counted**: each drop adds `telemetry.capped.<kind>` (and
  `telemetry.capped.metric.<name>`) to `TelemetryCounters`, so the next daily
  check-in shows capping.
- **Never capped**: the daily check-in (`pacer.checkin` transaction,
  `checkin.*` metrics). Its counter metrics are one per name per day, far under
  any cap.
- **Known gap**: the CLI and the app write the same App Group key (the
  feedback count) without a lock, so a feedback sent by the CLI at the instant
  the app persists can lose one count. Harmless at five a day. Since #514 the
  app re-reads that count from the App Group store before each take, refund
  and save on it and adds what the CLI spent since it last looked, instead of
  writing back the count it loaded at launch; the window is now that instant
  only, not the app's whole run.

## Toggle mapping (first release; superseded by "Two toggles")

- **Send crash reports**: crashes (signals, Mach exceptions, uncaught NSExceptions), app hangs,
  MetricKit hang/CPU/disk-write diagnostics, problem reports (in-app and `pacer feedback`).
- **Share usage data**: daily check-in (active installs, version, macOS, location, a feature
  snapshot, installed widgets, yesterday's window/menu opens and CLI command counts, yesterday's
  performance summary), release-health sessions, main-thread stall and click-lag metrics, slow
  scan-cycle traces.
- The SDK starts once if either is on, and every send hook (`beforeSend`, `beforeSendSpan`,
  `beforeSendMetric`) checks the live toggle, so flipping a toggle takes effect immediately without
  restarting the SDK (restart after `close()` is not documented as supported). Both off at launch:
  the SDK never starts.
- Never sent under either toggle: the user's Claude data (costs, tokens, project names, prompts,
  account emails), log lines, file paths.

## Where it runs

- Main app, normal launches only. Never in: screenshot mode, live render, tooltip self-test,
  cold-start probe, archive backfill/round-trip, account assign, test processes
  (`PacerPreferences.isTestProcess`), or with `PACER_TELEMETRY=off` in the environment.
- New central `LaunchMode` classifier replaces the four hand-written lists in
  `PacerAppDelegate` (`:92`, `:138`, `:317`, `:379`); telemetry gates on `.normal`.
- Not in the widget (sandboxed, no network entitlement) and not in the CLI process except the
  feedback send, which attaches the app's install ID read from the shared `cacheDirectoryPath`.
- Debug builds (`make install`) report as environment `development`, release `com.ericandrechek.pacer@dev+<CFBundleVersion>` (the per-build timestamp, so each dev build is its own release and issues can resolve and regress); release
  builds as `production`, `com.ericandrechek.pacer@<version>+<build>`.
- DSN lives in `project.yml` as an Info.plist value (`PacerSentryDSN`); empty disables telemetry
  (forks building from source blank it).

## SDK configuration (sentry-cocoa, SPM product `Sentry`)

- `sendDefaultPii = true`, `environment`, `releaseName` as above.
- `enableAutoSessionTracking = false`; sessions are managed by hand (see "Sessions").
- `cacheDirectoryPath` = a `Sentry/` folder in the App Group container, so the install ID survives
  cache cleaners and the CLI can read it.
- Crash handler on; `enableUncaughtNSExceptionReporting = true`.
- App hangs: `enableAppHangTracking = false` since 2026-11-05; Pacer's own `HangWatch` + `HangReporter` send the same event (see "Hangs"). `enableMetricKit = true`, capped in `beforeSend`. A MetricKit CPU exception (`mx_cpu_exception`) the forecast grader plausibly caused is recorded at level `info` under the fingerprint `["metrickit-cpu","arena"]`, so it neither emails nor reopens an issue (PACER-Z, PACER-C: the grader uses a full core when plugged in and idle, by design). A report qualifies when the grader was in `full` or `multi` at some moment of the minutes the report covers (its timestamp and totalSampledTime), and its CPU rate (totalCPUTime / totalSampledTime, from the exception value) is within the busiest of them: at most 1.25 cores for `full`, at most the Mac's core count for `multi`. Not the `arena.cpu_mode` tag: that is the mode when the report is sent, some seconds or a relaunch after the work, and the grader can have moved on (#670). The app keeps when each busy mode started and ended for a day in its private defaults (`ArenaBusyModeLog`); none of it is sent. Frames can't be used: on the device they carry only binary names and addresses, and function names come from Sentry's server-side symbolication. Every other CPU exception (`fifth` or `paused` throughout, no record of those minutes, more CPU than the mode allows) keeps its level and grouping, so a real regression still emails. `MetricKitCPUClassifier` in PacerCore decides; nothing new is sent, and the report still spends the MetricKit budget.
- Off: `enableSwizzling` (kills network/file auto-instrumentation in one go),
  `enableNetworkTracking`, `enableNetworkBreadcrumbs`, `enableCaptureFailedRequests`,
  `tracePropagationTargets = []`, `enableFileIOTracing`, `enableCoreDataTracing`,
  `enableAutoBreadcrumbTracking`, `enableUserInteractionTracing`, `enableAutoPerformanceTracing`,
  `attachScreenshot`, `attachViewHierarchy`. Logs product not used.
- `tracesSampler`: 1.0 for the heartbeat and selected slow-cycle transactions, 0 otherwise.
- `maxBreadcrumbs = 50`; breadcrumbs are curated only (tab switches, stalls, scan summaries,
  lifecycle), never `Log.write` lines (they carry project names and paths).
- Every hook runs `TelemetryScrubber`.

## Sessions

A Sentry release-health session is one stretch of the app running, ending clean, crashed or
killed. The Releases page derives everything from them: Macs active per version, adoption,
crash-free sessions, crash-free users. Sessions are not billed. The "user" is the install ID
(`did` = `SentryInstallation` id for `cacheDirectoryPath`).

Unit: **one session per Mac per local day, from the app process only.**

| Surface | Process | Sentry SDK | Sessions | How its use shows up |
| --- | --- | --- | --- | --- |
| Menu bar + dashboard window | the app (one process) | yes | one per app-day | window and menu opens counted locally, reported in the check-in |
| Widgets | sandboxed extension, no network | no | none | the app reports installed widgets (kind + size) from `WidgetCenter.getCurrentConfigurations` |
| `pacer` CLI | short-lived, run constantly by agents | no (feedback send only) | none | the CLI bumps a per-subcommand counter in App Group defaults (only when usage data is on); the app reports yesterday's counts |

App session lifecycle:
- Launch: `startSession()` if "Share usage data" is on.
- Local day change: `startSession()` again, which ends the previous one as `exited` and opens a
  new one. Driven by observing `PacerToday.shared.key` (existing `NSCalendarDayChanged` + wake
  handling), so no new timer. Slept through midnight: rotates on wake.
- Quit, including Sparkle's restart for an update: `endSession()` + `flush(timeout: 2)` in
  `applicationShouldTerminate` before replying. The relaunch opens a session on the new release, so
  adoption shows minutes after an update.
- Crash: on the next launch Sentry ends the open session as `crashed` and ties it to the crash
  event (`PreviousRunSessionFinalizer`). To confirm with auto-tracking off in the install test.
- Force quit, power loss, panic: closed as `abnormal` on the next launch.
- "Share usage data" turned off: `endSession()`; turned on: `startSession()`.

Why daily rotation: a Mac only counts as active in a window if it has a session there; one session
left open for weeks would drop running Macs out of "active in the last 24 h". Rotation also makes
crash-free sessions read as crash-free days, independent of how often people restart.

Rejected: Sentry's automatic sessions (start on `didBecomeActive`, so they count window activations,
not running Macs); one session per app run (stale active counts); sessions per sleep/wake (several
per day on laptops, noisy rates); SDK sessions in the CLI (session counts would track agent call
volume, and every call would pay SDK start + exit flush); SDK in the widget (needs a network
entitlement in a process WidgetKit starts and kills constantly). Known gaps: widget-extension and
CLI crashes are not reported.

## Signals

1. **Daily check-in**: one always-sampled transaction `app.heartbeat` per local day (at launch if
   not sent today, then at day rollover). Attributes: feature snapshot (menu bar style, number of
   accounts, API server on, skill delivery, notifications on, cost mode, store size bucket) and
   yesterday's summary (scan cycles, p50/p95/max cycle ms, stalls ≥ 250 ms, max stall ms, click
   delay p95). Gives distinct active installs by version, macOS and location in one query.
   `settings.skill_delivery` is how Claude Code gets the `pacer` skill (#132): `none`, `copied`
   (Pacer's copy in `~/.claude/skills`, its install manifest present), `plugin` (the Claude Code
   plugin installed for the user and on, from `~/.claude/plugins/installed_plugins.json` and
   `enabledPlugins`) or `both` (the skill loads twice until the copy is removed). It replaced the
   boolean `settings.skill_installed` (true was `copied` or `both`). One word, read from two small
   files; no path or name leaves.
   Fallback if traces can't carry location: release-health sessions for installs per version,
   plus one info-level event per Mac per week for location (~430 errors/month at 100 installs).
2. **Lag**: `MainThreadStallWatchdog` stalls ≥ 250 ms → metric `main_thread.stall_ms`
   (distribution); `ClickLatencyProbe` delivery delay → `ui.click_delay_ms`. Percentiles by
   version with no new timers.
3. **Slow scans**: cycles > 1 s (the existing `logIfInteresting` threshold) → a transaction with
   one child span per phase, rebuilt from `ScanReport.phaseTimings`; capped 20 per Mac per day.
   PacerCore emits through a small `TelemetrySink` protocol (no Sentry import in PacerCore).
4. **Crashes, hangs, diagnostics** as above.
5. **Feedback**: "Send Feedback…" (sidebar footer, status menu, Help menu, Settings → Privacy) →
   `POST https://pacer.andrechek.com/api/feedback` (`FeedbackSubmission`, `FeedbackSender`), which
   forwards to Sentry user feedback. Since 2026-11-25 (the owner's decision) it always goes that way,
   whatever the crash-reports toggle, and needs no GitHub account; a GitHub issue is offered only
   when the POST fails or the day's 5 are spent (`TelemetryBudget.take(.feedback)`). JSON body:
   `kind` (`idea`/`problem`/`other`), `message`, `email` (optional, the person's own), `appVersion`,
   `appBuild`, `devDescribe` (dev builds' `git describe`), `macOS`, `model` (`hw.model`), `locale`,
   `installId` (only while "Usage data" is on), `attachments` (≤ 3; PNG, JPEG, plain text, JSON or
   QuickTime; none empty; ≤ 8 MB each decoded and ≤ 8 MB in all once base64-encoded, under the Worker's CPU budget on Cloudflare's free
   plan; the window picture is off by default). Answers: 2xx sent; 400 shows the endpoint's reason;
   429 "try again later"; anything else, or no answer, offers the GitHub issue. The message is the person's own words, sent on their click,
   so it is **not** run through `TelemetryScrubber`: `FeedbackRedactor` removes only credentials
   (`Authorization:` values with a scheme or token, bearer tokens, PEM private keys, `sk-ant-…`,
   `sk-…`, GitHub, Sentry `sntrys_`/`sntryu_`, PostHog `phx_`, Slack `xox?-`, AWS `AKIA…`, Google
   `AIza…` keys, JWTs, values named as secrets (`…_TOKEN=`, `password:`), other 40+ character
   random tokens, also right after `=` or `:`), from the message and from attached text and JSON
   files, and the window shows "1 token removed"; paths, emails, hex ids and the public PostHog
   `phc_` token stay. File names are cleaned (no separators, controls or bidi marks, ≤ 128
   characters), the email is shape-checked before sending, and a send the server did not keep (no
   answer, 400, 413, 415, other errors) gives its budget take back (`TelemetryBudget.refund`):
   only a 2xx or a 429 spends one of the day's five.
   Only a normal launch sends (`LaunchMode.isNormalLaunch`). And
   `pacer feedback` POSTs a `feedback` envelope with the DSN (scrubbed, ≤ 4096 chars, 3 s timeout,
   falls back to today's local inbox + issue link). Off with `--local`, `PACER_FEEDBACK=local`, or
   the crash-reports toggle. This replaces #290's Worker + GitHub App design.

## Scrubbing (`PacerCore/Util/TelemetryScrubber.swift`, pure, unit-tested)

- `/Users/<name>/…` and the home directory → `~/…`; Claude's dashed project dirs
  (`-Users-<name>-…`) → `<project>`; emails → `<email>`; `Bearer …`, `sk-ant-…`, `sk-…`,
  `ghp_…`, `github_pat_…`, hex ≥ 32 and base64 ≥ 40 → `<redacted>`.
- Applied to event message, exception values, breadcrumbs, tags/contexts, span descriptions and
  data, metric attributes, `pacer feedback` text (the window's feedback uses `FeedbackRedactor`
  instead, item 5).

## Release pipeline

- `project.yml`: `DEBUG_INFORMATION_FORMAT: dwarf-with-dsym` for Release explicitly.
- `release.yml`, after the build: install pinned `sentry-cli`; `debug-files upload` of
  `build/Build/Products/Release`; `releases new` / `set-commits --local` / `finalize` with the same
  release string the app reports. Skipped on `dry_run` or when `SENTRY_AUTH_TOKEN` is absent.
- New secret `SENTRY_AUTH_TOKEN` (org token); add to `bin/setup-release-secrets.sh` and
  `docs/releasing.md`.

## Settings UI

New "Privacy" section with one `PacerCard`: two toggles ("Send crash reports", "Share usage
data") and one line linking to the README's privacy section. Terse copy.

## Text to rewrite

README privacy section (exact list per toggle, IP + approximate location, Sentry as processor,
how to turn off, corrected network list incl. `models.dev`, `raw.githubusercontent.com`, `huggingface.co` (forecast weights), `ericandrechek.github.io` (appcast + price history), Sentry),
README:86, `AboutView.swift:96`, `Skills/pacer/SKILL.md:29` and `Pace.swift` "nothing is sent",
`docs/ios-multidevice-sync.md:11`, release-note bullet, and a new AGENTS.md "Telemetry" section
with the invariants (what may be sent, never forward `Log`, scrubber, `LaunchMode` gate, tests).

## Build order (one PR, one commit per step)

1. PacerCore foundations: `LaunchMode`, telemetry pref keys (absent = on), `TelemetryScrubber`,
   `TelemetrySink`, daily scheduler + per-day caps, feedback envelope builder. Tests.
2. App: Sentry package, `TelemetryController` (options, hooks, sessions, heartbeat), DSN plumbing,
   start in `PacerAppDelegate.init` after `registerDefaults()` (normal launch only), flush on quit,
   Privacy settings card.
3. Signals: stall + click metrics, slow-scan transactions, daily summary, curated breadcrumbs.
4. Release pipeline: dSYM upload + releases, secret setup docs.
5. Problem reports: in-app sheet + `pacer feedback` send.
6. Text: README, About, AGENTS.md, SKILL.md, release-note bullet.

## Verification

- `make test`, `make verify` after each step. No app launches by the builder.
- Eric installs the branch build (sequenced with other sessions' installs), uses it normally, then
  triggers a test crash (debug-only Help menu item). I check through the Sentry MCP: heartbeat with
  location, session and crash-free rate, the crash, stall metrics, a test problem report. Idle CPU
  compared with `make perf-snapshot` before and after.
- Symbolication is confirmed on the first release build (dev builds have no uploaded dSYMs).

## After it ships

Apply at sentry.io/for/good; build the Sentry dashboard (active installs by version, installs by
country, crash-free by version, stall p95 by version, slow scans by phase); then decide on PostHog.

## Update 2026-11-02: answers and the full metrics plan

Answers: `pacer feedback` sends to Sentry by default; the CLI counts its commands; Help → "Report a
Problem…" yes; check-in settings list kept. Eric also wants crashes, hangs and slow runs from the
CLI and widget, not just the app. Still a plan: nothing is built.

### Covering the CLI and the widget without Sentry inside them

- Neither runs the Sentry SDK. The widget has no network and a ~30 MB budget; sharing the SDK's
  cache folder with the app is unsupported (no cross-process lock, crash reports are per bundle).
  The CLI is run constantly by agents and must stay fast.
- **Crashes**: macOS writes a crash report (`.ips`) for every crashing process. The app (not
  sandboxed) scans `~/Library/Logs/DiagnosticReports` for `pacer-*` and `PacerWidgets-*` reports
  once a day and at launch, and forwards each new one to Sentry with its binary images
  (`debug_meta`), so it is symbolicated against the uploaded dSYMs like an app crash. Sentry
  documents an `event.applecrashreport` attachment for exactly this; whether it accepts the JSON
  `.ips` form or needs the text form is the first thing to test. Fallback: build the native event
  ourselves (image UUID + base + frame offsets are all in the `.ips`).
- **Hangs and slow runs**: both processes time their own work and append one line per run to a
  file in the App Group container (the `WidgetRefreshLog` pattern: `O_APPEND`, small lines, safe
  with many concurrent `pacer` processes, no defaults read-modify-write). The CLI writes subcommand,
  exit code, duration, API-or-offline; never arguments, accounts or paths. The widget adds the
  timeline build time to its existing refresh log line. The app rolls both up daily into the
  check-in and sends per-subcommand duration distributions; runs over a threshold (CLI > 5 s
  excluding `wait`; widget timeline > 1 s) also go as individual slow-run metrics.
- **CLI freezes**: a stuck `pacer` shows as a run that started but never wrote its end line. The
  CLI writes a start line too; the app counts starts with no end older than 10 minutes (excluding
  `wait`, whose own max-wait is known) as hung runs.
- **App crash that Sentry missed** (e.g. killed by the system): the same `.ips` scan catches
  `Pacer-*` reports Sentry did not already send, deduplicated by crash time.

### Metrics catalog

All under "Share usage data" unless marked (crash). Attributes in brackets; none identify a
person, account, project or path. Account ids are org ids, so never sent; plan tier is used.

1. **Model downloads** (`ArenaWeightStore`, `:325` and `:252`): per download, a span with model,
   bytes, seconds, attempts, resumed; failures counted by error code. Daily: which models are
   present on disk. [model]
2. **Fitting and grading** (no gradient training exists; these are curve fits, rankings and model
   inference): engine refit duration and per-phase breakdown (`recompute` already times phases),
   daily spend-to-meter fit duration and fitted/skipped counts, arena scorer pass time, CPU used,
   and slowest model per pass. [phase, model, window kind]
3. **Upgrades and backfills**: first launch after an update is detectable (last-seen build in
   `WidgetExtensionRelauncher`). One span for the whole post-update rebuild: full re-read, cost
   rebuild, price repricing and rollup bootstraps, with the phase steps `HistoryRebuildStatus`
   already names, entries and files processed, and the record backfill. Plus SwiftData
   index-repair time. [from-version, to-version, what rebuilt]
   Plus one `store.prepare` span per launch that migrated off main. [migrated, before, after]
4. **Forecast accuracy**: once a day per window kind, the model each account picked, its typical
   error (percentage points), the gap to the best model, how many models were ranked, cycles of
   history, and which models were well behind. Per account but labelled only by plan tier and an
   account number local to that Mac (1, 2, 3…). [model, window kind, plan tier]
   `forecast.band_coverage` (gauge, 2026-12): the share of the pick's graded outcomes that fell
   inside the band the engine showed, one series per nominal level, with `forecast.error_pp`'s
   attributes (`model`, `window`, `plan`, `account_index`, `scope`) plus `level` (`80` or `50`).
   Over the same cycles as `forecast.error_pp` (the ranking's span), at the cuts the bands are
   made at (0.2–0.9 of the window), each outcome against the band calibrated on the model's
   earlier cycles only, as it was shown then (`UsageIntelligenceEngine.bandCoverage`). Outcomes
   with no band (too few residuals) are not counted, and a window with none sends nothing. A
   ratio of our own forecasts: no usage, tokens or costs. [model, window kind, plan tier, level]
5. **Accounts and plans**: number of accounts, count per plan tier (raw tier string, stable across
   the Max/Ultra renaming), Claude Desktop, cswap and pinned-profile counts. [tier]
6. **Usage levels** (a new kind of data: see question 1): per window kind, yesterday's peak
   percentage in 10-point bands, whether any window hit 100 % or was forecast to, number of models
   used, and token volume as an order-of-magnitude band. No costs, no exact tokens.
7. **What people use**: dashboard tab views and time on tab, detail sheets opened (kind only),
   menu-bar menu opens and which item, dashboard window opens, settings changed (key name, not
   value, except for the check-in list), notification Mute/Open clicks, Shortcuts actions run,
   local API routes hit, CLI subcommands, installed widgets (kind + size). The least-used shows
   up as zero counts against the full list, which the check-in carries.
8. **Slow operations**: scan cycles > 1 s with phase breakdown (already planned), OAuth poll
   latency and outcome (ok / 401 / 429 / network), pricing refresh time (`pricing.refresh_ms`, the
   direct catalog fetch; from 0.9.6 only when the app falls back to it, #469), local API snapshot build
   time, widget timeline time, CLI command time, main-thread stalls (the watchdog's threshold is
   100 ms in code; send ≥ 250 ms), launch-to-ready time, memory footprint at launch, hourly and
   after a rebuild.
8a. **Check-in core and build/arena tags** (2026-11): the check-in snapshot (a metric, all
   attributes) is also sent as the `pacer.checkin` transaction with a small core, because
   `count_unique(user.id)` works on spans and not metrics. Core: `checkin.day`, `env.macos`,
   `env.model`, `env.model_name` (readable Mac model from `hw.model`, raw identifier when unknown),
   `settings.cost_mode`, `accounts.count`, `accounts.plans` (distinct plan tiers, sorted, joined
   with `+`, `default_claude_` dropped; `none` without accounts), `usage.seven_day.peak_band` and
   `usage.five_hour.peak_band` (the latter only where a 5-hour window exists), `install.first_seen`
   (day only; first launch, or backfilled once from the oldest account row), `install.age_days`
   and `build.config` (`debug`/`release`). Scope tags on every crash, hang and MetricKit report:
   `build.config` and `arena.cpu_mode`, as it was when the report was sent (`full` a whole core, `fifth` the everyday share, `multi` several cores under Speed up, `paused` critical memory pressure). `arena.pass_seconds` is busy worker-seconds.
   `arena.pass_seconds` / `arena.cpu_seconds` are sent only for passes that graded something
   (they were always 0 because no-op incremental passes were reported too).
9. **Crash-side** (crash toggle): app crashes, hangs and MetricKit as planned, plus forwarded CLI
   and widget crashes and hung CLI runs.

Hot paths kept off: no per-click events (aggregate the click probe, send distributions), no
per-cycle or per-forecast events, `ProcessMemory` only hourly.

### PostHog

Still Sentry. Every item above is a count, duration or distribution sliced by version, model,
plan tier, window or install, which Sentry metrics and traces handle with group-by and dashboards.
PostHog adds value for exploring by hand: drilling into one install's history, SQL, funnels and
retention curves, and a world map. Revisit after seeing the Sentry dashboards; if added, it would
take only the usage events (items 5–7) and Sentry keeps crashes, hangs and performance.

### Found along the way

- Every install tries to download all four large forecast networks (~2.7 GB), including models it
  never picks. Worth an issue on its own, independent of telemetry.
- `CLI` and widget crashes have never been visible to anyone but the user.

### Update 2026-11-02 (2): answers, the download question, more signals

Answers: usage levels yes (banded); forecast accuracy reported per account AND per Mac.

**The 2.7 GB download is by design, not a bug.** `ArenaRuntime.start` collects the weights of
every selectable model (`roster.selectable` → `requiredWeights`) and fetches what's missing before
each scorer pass, because a Mac can only pick its best model by grading every candidate on its own
history. The cost: ~2.7 GB of disk and bandwidth per install (Timestral-123M 490 MB, -209M 837 MB,
Chronos 478 MB, TimesFM 925 MB), in `~/Library/Application Support/Pacer/ForecastWeights`, with
nothing in the UI saying so. Already skips expensive/constrained networks. Telemetry item 4
(which models win, per plan and window, across Macs) answers whether the big ones ever win;
if they rarely do, download them only when cheaper models leave room to improve.

**More signals for maintaining the app** (added to the catalog):

10. **Data health** (the bug classes that have bitten before): malformed lines skipped (see "Transcript reads"), models
    with no price (the silent-$0 class), streamed-message supersedes, cursor resets, archive
    integrity results, rollup gaps rebuilt, dedup repairs. Counts per day, alert on spikes.
11. **Format drift from Anthropic**: Claude Code versions seen in transcripts, unknown usage
    fields, new model ids before pricing knows them, usage-endpoint shape changes (new `limits[]`
    kinds, a window that disappears, as `five_hour` did for Ultra). Alerts on first sighting.
12. **Credentials and polling health**: keychain read failures, 401/429 rates, Desktop and cswap
    credential errors, poll lanes stalled.
13. **Environment**: macOS, Mac model and architecture, RAM, free disk, store size and row
    counts, archive size, transcript file count, both config dirs present, `CLAUDE_CONFIG_DIR`
    set, time-zone offset (day-boundary bugs).
    **Settings audit (2026-12-04).** Every `PacerPreferenceKeys` entry and Settings control was compared with
    `AnalyticsSettings.watched`. Added: `open_at_login` (event from the Startup toggle), `desktop_extra_data_dirs`
    (event from the Desktop card's actions: whether any folder is set, never the paths; the key itself is not
    watched), and the sort field and direction of the project and day detail sheets (controls
    `project_detail_*` and `day_detail_*`: identifier-shaped sort names, bool `descending`). `daily_checkin`
    also gains `settings.alert_source`, `settings.time_range` (fixed sets, else `default`),
    `settings.notify_daily_cost_on`, `_reset_on`, `_global_reset_on`, `_burn_rate_on`, `_daily_summary_on`
    and `settings.crash_relaunch_on` (bools; the last is the app's own `crashRelaunch.disabled` default,
    no UI). Left out on purpose: `apiToken`, `oauthTokenOverride` (secrets), `apiBindHost` (a host; even
    "loopback or not" is derived from it), `alertMutes` (window keys), `desktopRememberedInstalls` (paths),
    `installFirstSeen`, price and appcast check times and migration flags (bookkeeping, not choices), and
    the legacy single-threshold and `menuBarStyle` keys (migration only).

    **Storage bands (owner request, 2026-12-04):** `daily_checkin` carries eight `storage.*` fields,
    each a fixed band word, never an exact number (`StorageTelemetry`; computed off the main actor from
    the one stat-only walk `StorageInspector` makes for Settings → Storage; no file is opened):
    - `storage.oldest_transcript_age_band`: age of the oldest transcript (its modification date, against
      the app clock), taken from the same walk: `none` (no transcripts), `lt30d`, `30_90d`, `90_365d`,
      `1_2y`, `gt2y`. There is no retention setting: Pacer never reads Claude Code's settings files (they
      often hold API keys), and the oldest transcript's age is what matters for how far history reaches.
    - `storage.transcript_count_band` (`*.jsonl` files): `lt100`, `100_1k`, `1k_5k`, `5k_20k`, `gt20k`.
    - `storage.transcript_size_band` (their total): `lt1gb`, `1_5gb`, `5_20gb`, `20_50gb`, `gt50gb`.
    - `storage.transcript_avg_size_band` (total over count; absent with no files): `lt100kb`,
      `100kb_1mb`, `1_5mb`, `5_20mb`, `gt20mb`.
    - `storage.transcript_max_size_band` (largest file; absent with no files): `lt1mb`, `1_10mb`,
      `10_50mb`, `50_200mb`, `gt200mb`.
    - `storage.database_size_band` (`pacer.sqlite` + WAL/SHM) and `storage.archive_size_band`
      (`raw-archive.duckdb` + WAL; absent without one): `lt10mb`, `10_100mb`, `100mb_1gb`, `1_5gb`, `gt5gb`.
    - `storage.logs_size_band` (Pacer's logs): `lt1mb`, `1_10mb`, `10_100mb`, `100mb_1gb`, `gt1gb`.

    Sizes are allocated bytes. No paths, project or file names. They sit beside the older power-of-two
    `env.store_mb_bucket`, `env.archive_mb_bucket` and `env.transcript_files_bucket`. Counts and sizes in
    bands are none of the README's "prompts, projects, files, accounts or costs", so Privacy is unchanged.
14. **Lifecycle**: launched at login or by hand, uptime, restarts per day, unclean exits, Sparkle
    check/install failures, time from a release to each Mac running it. `lifecycle.update_result` is one of `no_update`, `found`, `available` (found and left on the server until the install moment, after 0.9.5, #470: see "Install the newest release once"), `download_failed`, `will_install`, `ready_to_install` (downloaded, waiting for a quiet moment), `idle_install` (relaunched to install at one), `error_<domain>_<code>`. `lifecycle.update_result_hours` is how long that result has stood, in whole hours (a `found` or `ready_to_install` days old is an update stuck waiting; with `lifecycle.sparkle_last_check_hours` it separates "checked and found nothing new" from "has not looked"). `lifecycle.update_error` is why it failed, with `download_failed` and with an `error_<domain>_<code>` result whose error has an underlying one: `error_<domain tail>_<code>`, then `:` and the same for the underlying error (e.g. `error_nsurlerrordomain_-1009:error_kcfstreamerrordomain_-2`; `error_sparkle_2001:error_nsurlerrordomain_-1009` is an appcast fetch that found the Mac offline, which Sparkle reports with the same 2001 as a failed download). Through 0.9.2 the separator was `/`, which made the pair one 40+ character token that `TelemetryScrubber` redacts as a likely credential, so a pair arrived as `<redacted>`. Domain tail and code only, never a description; cleared by any later result without an error (#406). `lifecycle.update_delta` (`true`/`false`, only with an install result: `ready_to_install`, `will_install`, `idle_install`) is whether the installed update was a Sparkle delta; Sparkle falls back to the full DMG without reporting a failure, and the item it hands `willInstallUpdate` is the one actually installed, so a fallback reads `false`. Cleared by any later result without one.
15. **Energy**: process CPU seconds per hour and while idle (the 0 % idle invariant, fleet-wide).
16. **Feature errors**: notification permission state, API server port in use, skill install
    failures, widget timeline failures.
17. **Problem reports carry a diagnostics snapshot**: version, settings, store stats and the last
    lines of tag-allow-listed, scrubbed log, shown in the sheet before sending.
18. **Remote switch**: a small JSON beside the appcast (Pacer already fetches price history from
    there) that can lower sample rates or turn a signal off without a release.
19. **Sentry alerts**: new issue, regression, crash-free below a floor, new format-drift sighting,
    data-health spike, idle CPU above a floor.

### Crash-report forwarding test (2026-11-02): route A

A throwaway CLI crashed with `fatalError`; macOS wrote `pacertest-crashy-….ips` (JSON header line
+ JSON body: `usedImages` with uuid/base/size, `threads[faultingThread].frames` with
imageIndex/imageOffset/symbol, `exception` type/signal). Sent two ways:
- **A, hand-built native event** (frames `instruction_addr = base + imageOffset`, oldest first;
  `debug_meta.images` macho uuid/base/size): landed as PACER-3 after ~4 min, system frames
  symbolicated (`_assertionFailure`, `start`), app frames unknown only because no dSYM was
  uploaded. **This is the route.** Also copy the `.ips` frame `symbol` into `function` when present,
  so frames read even before dSYMs.
- **B, `event.applecrashreport` attachment with the JSON `.ips`**: accepted (PACER-2) but not
  parsed: no stack. Ruled out.
- The `fatalError` message is not in the `.ips`; the forwarded event says the signal and where.

### Release-note bullet (for the release that first ships this)

**Crash reports and usage stats.** Pacer now sends crash reports and anonymous
usage stats to Sentry so bugs and slowdowns get found. Turn either off in
Settings → Privacy.
