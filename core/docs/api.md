# The local API

What the daemon (`pacer daemon`) answers to other programs: the routes and the fields the Mac
app's API has, so that what was written for that one works with this one. Where they differ it
says so below. `crates/api` has the types, `testdata/api` what Pacer 0.9's own code answered from an
invented history, and `crates/pacer/tests/api.rs` checks that the daemon answers the same. The
app's client is tested against the same files (`PacerClientTests`).

## Where

- **The socket** `pacer.sock` in Pacer's data folder. Its permissions (600, in a folder of 700)
  are the whole protection: whoever can open it is the owner. There is one daemon for each
  folder, and `curl --unix-socket ~/.local/share/pacer/pacer.sock http://localhost/v1/snapshot`
  asks it.
- **An address and a port**, for the programs that people have beside Pacer. Off until somebody
  turns it on: `pacer config set api.port on`, or with
  [the setting `api.port`](settings.md#the-local-api) from anywhere else. Then it is
  `http://127.0.0.1:7223`, as the app's is, if nothing else was said. A change is followed at
  once: the old port closes, with every stream there, and the new one opens.
  - **The token** is the person's choice. With one, every request has to have the header
    `Authorization: Bearer …`, but for `/` and `/healthz`, which say no more than how the daemon
    is. `pacer config token make` makes one, and `set` and `remove` do what they say. It is the
    file `api-token` in Pacer's data folder, which only its owner can read, and in no setting, no
    answer, no log and nothing that is copied elsewhere. It counts from the next request on,
    and within 20 s for a stream that was there already.
  - **Without a token, whoever can reach the address can read what you used, when, in which
    projects and with which accounts.** Not what your sessions are called, what you set up
    and what Pacer keeps ([`/v1/store`](#v1store)), which that port does not tell. At `127.0.0.1` that is every program on this computer. At
    another address it is also others on that network. Pacer says so, and refuses nothing.
  - Where a request comes from is not looked at: a proxy in front, another name of this computer
    or the address of a private network work as they are. A browser shows a web page no
    answer from here, as none allows it, unless the page's own name was made to lead to this
    address. Against that a token helps.
  - A port that another program has, or an address that this computer does not have at the moment,
    is said once in the log, by `pacer doctor`, at `/` and in the setting's answer (`port`), and
    tried again every ten seconds.

## How

- `GET`, and `PUT` and `DELETE` for [a setting](#what-people-set-up), [the token](#v1api-token),
  `POST` and `DELETE` for [the tokens of logins](#v1tokens), `PUT` for [the app's switches](#v1reportscarried),
  `POST` for [a command of the gate](#post-v1run), and nothing else. One request for each connection, HTTP/1.1. Answers are JSON (but for
  `/healthz` and `/metrics`), fields in alphabetical order, moments in ISO 8601, UTC and whole
  seconds. [What screens are drawn from](#what-screens-are-drawn-from) is written while it is
  read: in one line, fields in the order of the tables, and without a length.
- **A field that is not there means "not known".** It is never sent as `null` or as 0 instead.
  Skip fields you do not know; new ones can appear.
- `?account=` takes an id, the first four or more characters of one, or `unattributed`.
  `?config_dir=`, which names an account by its folder, is ignored so far, as the app ignores one
  it does not know.

| Status | When |
| --- | --- |
| 200 | Answered, also when nothing was used. |
| 400 | No such account (the text lists those there are), a session without an id, a setting's value that makes no sense (the text says why), or no HTTP. |
| 401, 403 | Only at a port: the token is missing or wrong; the request is about what people set up, or is for `/v1/store` or `/v1/tokens`, and the port asks for no token; or it is about the token itself, adds or takes away a login's token, or is [a command's look](#v1looknowsessionbeganswitchedfolderonlysincefor) or [a command](#post-v1run). |
| 404 | No such path, no such session, or no setting has that name. |
| 405, 408, 431 | Not a method of that path; not sent within 5 s at the socket and 2 s at the port; headers over 64 kB. |
| 411, 413 | The value of a setting has no length, or is over 1 MB, and a token over 8 kB. |
| 503 | The store cannot be read or written at the moment (then nothing was changed), or 64 requests are being answered at that door. Connections that have not said all of a request do not count: where all places are taken, the one that waits longest gets 408 and makes room. The socket and the port have 64 places each, so a program that fills the port takes none from the socket. `Retry-After` says when to try again. At a port also while there is a token that cannot be read, which lets nobody in. |

## Routes

"Served" is as the app does it. "Later" is absent until this core can work it out, and the note
says how to tell. "The app's" is about the Mac app, and nothing here will fill it.

### `/` and `/healthz`

`/healthz` says `ok` and the version, as `ok 0.1.0`. `/` says who answers:

| Field | |
| --- | --- |
| `name`, `version`, `schemaVersion`, `endpoints` | Served. `name` is `Pacer` in both. |
| `build` | Served by the program that comes in the Mac app: a number that is larger in a later build, for who has to tell two of one `version` apart. Absent in every other, so nothing can be said of one without it. `pacer --version` has it too, in a second line. |
| `store` | New: which store it keeps. Two daemons never share one. |
| `storeVersion` | New: the version of that store's file. A command that reads another one says that the daemon is another build, and what to do. |
| `upToDate` | New: the sources, as `claude-code/transcript 0123456789abcdef`, of which everything is in the store and which are watched, so that it stays so. A `pacer` command of the same version, with the same store and the same folders (the number stands for them), need not look at these itself. Empty while a history is read for the first time, where nothing can be watched, and while something in it cannot be opened. Asked as `/?fresh`, the daemon first takes in what it was told of, which takes it a few milliseconds and no time when there is nothing, and after 0.1 s says that nothing is up to date. Without it, it can be up to five seconds behind. |
| `telemetry` | New: there once the daemon listens for what Claude Code sends (`telemetry.md`). Its `port`, `lastReceivedAt`, when something of use came since the daemon runs, `refused`, how many messages were not taken, and `dropped`, how many were thrown away as more came than it can keep until they are stored. |
| `port` | New: how it stands with the setting `api.port`. `at`, as `http://127.0.0.1:7223`, where it answers now; `trouble`, why it does not though it is on, or lets nobody in, in a sentence without the address; `asksForToken`, whether there is a token. Only the last where nobody turned it on. |
| `reportsOffBy` | New: the variable that the daemon was started with, as `DO_NOT_TRACK`, and tells Pacer's makers nothing for, whatever `pacer telemetry` has on ([reports](reports.md)). Absent without one. |
| `notices` | New: where [alerts](settings.md#alerts) are on, whether the system shows them, as the daemon last found it: `shown`, `refused`, `not_asked` (only `pacer setup --alerts` and the app ask) or `nowhere`. |
| `roomFile` | New: the path of the file that paused sessions wait on ([gate](gate.md), "A wait with no process"), while the daemon keeps it as it should be: written since it began, and neither its last look at the limits nor its last write failed. A gate that pauses hands it on. At the socket only. |
| `foldersLeft` | New: how many folders were not looked at yet, so that projects in them go by their paths. |
| `requests` | New: how many requests were read whole since the daemon started, by door (`socket`, `port`, `telemetry`) and then by route: a path of `endpoints`, `/`, `/v1/settings/` for every setting, `/v1/logs` at the door for telemetry, and `other` for any other path, whatever its question. A connection that said no whole request, or was turned away as every place was taken, is not one. Doors and routes that nobody came to are left out. At a port with a token, only for whoever has it. |

### `/v1/snapshot?account=`

How things are now. Without an account, use is of all of them and limits are those of the one
that is logged in. While nobody knows who that is, they are those of the account that most sessions of
the last hour are of, by what they said since.

| Field | |
| --- | --- |
| `schemaVersion`, `generatedAt`, `account` | Served. |
| `cost.todayUSD`, `weekUSD`, `monthUSD`, `allTimeUSD` | Served. A week is today and the six days before it. |
| `cost.projected…` (six) | Later: `dataSource.forecastFresh` is false. |
| `tokens.todayInput`, `todayOutput`, `todayCacheRead`, `todayTotal` | Served. The total is input and output without the cache. |
| `pace.percentile`, `pace.status` | Later: `forecastFresh` is false. `pace` is there and empty, as the app has it then. |
| `session` with `project`, `projectPath`, `costUSD`, `tokens`, `lastActiveAt` | Served. |
| `overageUSD` | Served: what the account whose limits these are spent beyond its plan this month, as `accounts[].overageUsd` of `/v1/accounts` says it. 0 where nothing says it. |
| `dataSource.source`, `lastSampleAt`, `ageSeconds` | Served: the newest reading of a limit, where it came from (`plugin` and `statusline` are new here, beside `oauth`) and its age. |
| `dataSource.trouble` | New: why the provider's server says nothing newer. Below. Absent when nothing is in the way, and where no daemon asks. |
| `dataSource.forecastFresh` | Always false: there are no forecasts. |
| `dataSource.ingestLagSeconds` | Served: for how long something new has been waiting to be read. |
| `dataSource.allUnderstood`, `notUnderstood` | New: whether this core knew all it ever read, as `allTimeUSD` is about all of it. Below. |
| `limits` | Served: the two windows every plan knows by the names they always had, all others in `scoped`. |

`dataSource.trouble` is about the account asked for, else the one that is logged in. Sessions on
this computer tell of limits too, so it matters only once `lastSampleAt` is old. It has `why`, and
where the server is left alone for a while, `nextTryAt`, before which it is not asked again. Of an
account with several logins it is there when none of them gets an answer.

| `why` | |
| --- | --- |
| `off` | Somebody turned `online.limits` off, or this Pacer cannot go online. |
| `no-login` | No login of this account is on this computer, or only one that is good for requests alone. |
| `login-ended` | The login ran out. The next session of the agent renews it. |
| `signed-out` | The server does not take the login any more. |
| `refused` | The server does not say it, as where an organization does not allow that. |
| `too-often` | The server wants to be asked less often. |
| `no-network` | No server was reached. |
| `not-understood` | The answer has a form that this version does not know. |

Each window in `limits`:

| Field | |
| --- | --- |
| `identity`, `label`, `group`, `usedPercent`, `resetsAt`, `resetsInSeconds` | Served. |
| `lengthSeconds` | New: from one reset to the next. Absent when nobody said it, as in `/v1/limits/readings`. |
| `sampledAt`, `sampleAgeSeconds` | Served: when the limit was read last, also where it had not moved since the time before. That alone is no change: `/v1/changes` and the stream say nothing of it. |
| `willHitLimit` | Always false until there are forecasts. `forecastFresh` tells the two apart. |
| `projectedEndPercent`, `…Low…`, `…High…`, `limitEtaAt`, `limitEtaInSeconds` | Later: `forecastFresh` is false. |
| `recentBurnPercentPerHour`, `shortBurnPercentPerHour`, `readingCoverageSeconds` | Served: B1 to B4 of [the gate](gate.md). Absent when there are too few readings, as in the app. A rate is rounded to six places, the app's is not. |
| `burnPercentPerHour` | Later: `forecastFresh` is false. It is the slope of the app's forecast, not a measured rate. |
| `livePercentage`, `liveIsEstimate`, `liveWholePercentage`, `liveAsOf`, `liveAddedPoints`, `liveBasis` | Served: the estimate between two readings ([live-estimate](live-estimate.md)), with the app's meanings. `livePercentage` is the number to show: with `liveIsEstimate`, the estimate cut (never rounded up) to a tenth, at most 100 and never under `usedPercent`; without, the reading, whole, as nothing counted was spent since. `liveWholePercentage` is the whole points it reached, what the gate and the alerts judge; `liveAddedPoints` that less the reading, or less 0 after a reset. `liveAsOf` is how far what was spent is in it: when the requests were taken in last, less how late they were read, as the app had it. `liveBasis` is `own` (this account's rates, on 24 fitted hours or more), `young` (on fewer) or `tier` (borrowed from another account on the same plan); there can be new ones, and the gate takes any other word as not `own`. All six are absent where there is no estimate: the reading is more than an hour old, nothing spent here explains half of how the limit rose, three readings came 2 points or more under it, the requests are read more than a minute late, or the window reset more than one window ago. |
| `liveUntil`, `liveRule` | New: when the estimate stops with nothing new, an hour after its reading or at the reset; and the rule its rates go by, `per-model`, `per-kind` or `pooled`, which can have new ones. With the six. |
| `liveLowPercent`, `liveHighPercent` | New: where the next reading will likely be, four times in five, by this limit's own last 200 misses at this age of a reading. To a tenth, and `liveWholePercentage`'s point is in it. Absent until 40 are known, and absent with the six. For a detail; a glance shows `livePercentage` alone. |
| `isActive`, `severity` | Served, as the usage endpoint last said it of this window since its last reset: whether it is the one of all of them that binds, and the server's own word for how full it is. Absent where only the plugin or a statusline told of the window, as they are told neither. The app has them of the windows in `scoped` alone. |
| `resetEarlyAt` | New: the window was reset before its time, and this is when it was first read low. It fell to almost nothing in the middle of the window and stayed there for some minutes, while `resetsAt` stayed where it was. The rule is the one of the `early_reset` alert (`pacer_domain::early`), of the levels that `usedPercent` goes by. There until `resetsAt`, and absent for every other window. |

They are the windows that `pacer report` judges, from one function (`windows::read` in
`crates/engine/src/limits`), so the two cannot disagree. The app shows its last answer from the usage
endpoint. Here several sessions tell, at different times, so:

- The level is the one to believe (`gate::believe`): an answer that came late, or a session that
  says again what it was told an hour ago, does not lower it; a poll that says it is lower does,
  at once ([the gate](gate.md), "A limit given back"). A refusal without a number is 100.
- A session that does not say whose its limits are counts for the account whose windows reset
  at the same moments.
- A window is left out once it ended and what reported it names others since, or when it ended
  longer ago than it is long.
- An amount that several accounts share is in neither.
- `identity` is `window`, `window|model|` or `window||group`, here and in `pacer json`. A model
  that the provider only numbers is called by its number there, and by its name in `label` as soon
  as that is known. If another source has the name, or lists only one that it can be
  ([the gate](gate.md#where-the-core-differs)), they are one window, and `identity` has the name.

### `/v1/accounts`

| Field | |
| --- | --- |
| `schemaVersion`, `generatedAt`, `activeAccountId`, `parallelism` | Served. No `activeAccountId` while somebody is signed in of whom nobody knows who it is; what they use is in the `unattributed` one. `parallelism` is `concurrent` also while nothing runs, where an account switcher has given sessions a config folder of their own. |
| `accounts[]` | In the order of an account switcher's numbers, so that the one that it calls 2 is the second. Those without a number come after, the one that is signed in first, then by id. |
| `accounts[].id`, `isActive`, `unattributed`, `firstSeenAt`, `lastSeenAt` | Served. |
| `accounts[].label`, `displayName` | Served: what the person calls it ([`account.name`](settings.md#accounts)). Without that, `displayName` is `Account ` and the end of the id, and `label` the organization's name where that is known. One that only says whose it is, `<address>'s Organization`, is the address. |
| `accounts[].usage` (all eight) | Served. |
| `accounts[].limits` with the two windows' `…Percent` and `…ResetsAt`, and `polledAt` | Served. |
| `accounts[].limits.overageUSD` | Absent: it is `overageUsd`, beside `limits`. |
| `accounts[].overageUsd`, `overageAt` | New: what was spent this month beyond the plan, in dollars, and when the provider said it. From the newest answer of its usage endpoint about the account (its `extra_usage`, which counts in cents), or what the app before this core kept of it. Absent where nobody asked, where extra usage is off, and where the newest answer is of a month before this one. |
| `accounts[].activeSessions`, `recentSessions` | Served. A session counts for the account of its last request. One that was used in the last five minutes counts for the login that its next one would be on, so it moves as soon as the login changes. |
| `accounts[].configRoots` | Empty: which account a folder has now is known, and not whether another used it before. |
| `accounts[].clients` with `app`, `lastAt` | New here: the programs that used the account in the last 30 minutes, and when each did last, the last first. `app` is `claude-code`, or `claude-desktop` for a session of Claude Desktop, which signs in by itself. The app also had a CLI that is signed in as one, which is `isActive`, and the profiles of an account switcher, whose sessions are not read here. `accounts` at `/v1/changes` says when these change, the clock included. |
| `accounts[].organizationName`, `subscriptionType`, `rateLimitTier`, `plan` | Served where a login or an account switcher on this computer says it, and absent for an account that only a session told of. |
| `accounts[].loginEndsAt` | New: when the account's freshest login ends, of Claude Code's and claude-swap's, which only signing in again renews ([online](online.md#when-a-login-ends)). Of an account that claude-swap parked in a Mac's keychain it is what `cswap list --json` says, asked while one of its accounts is near its end and after its commands, so a `cswap login 2` shows here before that account is in use. After it the account's sessions go on until the last token of that login ends. Absent where no such login of it was read, for one that only Claude Desktop or an added token has, and while limits are off. |
| `accounts[].renewWith` | New, with `loginEndsAt`: where that login is signed in again. `{"kind": "claude-swap", "slot": 2}` for claude-swap's account 2 (`cswap login 2`), or `{"kind": "claude-code"}` (`/login` in Claude Code). `kind` is a word of a closed list. |
| `accounts[].signedOut` | New, with `loginEndsAt`: `true` where every login of it was refused, or its end passed and no token of it is still good. Claude Desktop answering for it does not count. `accounts` at `/v1/changes` says when one of the three changes, by the clock too. |

### `/v1/sessions?within=<seconds>&account=` and `/v1/session?id=`

| Field | |
| --- | --- |
| `sessionId`, `accountId`, `currentAccountId`, `model`, `project`, `projectPath`, `lastActiveAt` | Served. |
| `activity`, `repository` (the list) | Served. `repository` is the address without a password. |
| `models`, `currentAccountSince` (the one) | Served. |
| `mayStillBillAccountIds`, `mayStillBillSince` | Not served: what the app works out from a change of login it saw happen. |

### `/v1/usage/daily?days=<30>&account=` and `/v1/usage/models?account=`

| Field | |
| --- | --- |
| `schemaVersion`, `generatedAt`, `account`, `today` | Served. |
| `rows[]` with `date`, `model`, `input`, `output`, `cacheRead`, `cacheCreation5m`, `cacheCreation1h`, `costUSD`, `inProgress` | Served. Days are those of this computer's time zone. |
| `models[]` with the same counts, `firstDate` and `lastDate` | Served. |
| `allUnderstood`, `notUnderstood` | New: the same as in `/v1/snapshot`, of the days that the answer is about. |

`allUnderstood` is `all_understood` of [`pacer usage --json`](usage-json.md): `false` when an agent
says what it uses in a way that this version does not know, so that more was used than is shown.
It does not say that everything was read; `ingestLagSeconds` does. `notUnderstood` is there only
then, a list with at most two entries for each agent, one about whole lines and one about numbers
of requests that are counted otherwise:

| Field | |
| --- | --- |
| `agent` | Its id, as `claude-code`. |
| `lines`, `since`, `until` | How many, and when the first and the last were written, to the quarter of an hour. |
| `clients` | The versions of the agent that wrote them, the oldest first. Empty when they do not say. |
| `numbers` | What the numbers are called that are not counted. Empty for whole lines. |
| `nothingSince` | Since when nearly every line is one of them, so that nothing since then is counted. Absent otherwise. |
| `deleted` | Nothing of it can be read again, so a newer Pacer cannot read it either: the agent deleted it since, or told it once, as by telemetry. |

### `/v1/limits/history?hours=<24>&bucket=<15m>&account=`

| Field | |
| --- | --- |
| `schemaVersion`, `generatedAt`, `account`, `bucketSeconds` | Served. |
| `windows[]` with `identity`, `label`, `group`, `points[]` of `at`, `usedPercent`, `cycle`, `resetsAt` | Served. |

### `/v1/stream`

Server-sent events, one connection for as long as it is wanted.

| Event | |
| --- | --- |
| `snapshot` | Served: what `/v1/snapshot` says, at once and after each change. A new line of a transcript is told within a second, or five while agents write all the time. |
| `account` with `activeAccountId`, `since` | Served: another account is logged in. Not sent when nobody knows any more who is. |
| `clients` | The app's. |
| a comment, every 20 s | Served, so that both ends notice when the other is gone. |

### `/metrics?account=`

The same numbers for Prometheus, in its text format: the app's names, labels, units and words. All
are levels (gauges), and one that is not known is not there. With an account, the limits are only
that one's, for a client that knows its own; everything else is of all.

| Metric | |
| --- | --- |
| `pacer_rate_limit_used_ratio`, `…_reset_seconds`, `…_sample_age_seconds` by `account` and `window` | Served, for every account. `window` is the `identity` above. No `account` where none is known. |
| `pacer_rate_limit_recent_burn_percent_per_hour`, `…_short_burn_percent_per_hour`, `…_coverage_seconds` | Served, where `/v1/snapshot` has them. |
| `pacer_rate_limit_projected_end_ratio`, `…_will_hit`, `…_hit_eta_seconds`, `…_burn_percent_per_hour`, `pacer_cost_projected_usd`, `pacer_pace_ratio` | Later. `pacer_forecast_fresh` is 0 until then. |
| `pacer_rate_limit_live_used_ratio`, `…_live_whole_ratio`, `…_live_estimate`, `…_live_age_seconds`, `…_live_basis_info` with `basis` | Served, with the app's meanings, of the live fields of `/v1/limits`: `…_live_estimate` is 1 or 0, `…_live_age_seconds` how long ago `liveAsOf` was. Absent where those are. |
| `pacer_cost_usd` by `period` (`today`, `week`, `month`, `all_time`), `pacer_tokens` by `kind` (`input`, `output`, `cache_read`) | Served: `cost` and `tokens` of `/v1/snapshot`. |
| `pacer_model_cost_usd`, `pacer_model_tokens` by `model` | Served, of today. |
| `pacer_account_cost_usd`, `pacer_account_tokens`, `pacer_account_active_sessions` by `account` | Served, of today, where there are several. |
| `pacer_account_info` with `name`, `plan`, `tier`, `active` | Served, where there are several. `name` is what the person calls it, else the organization's, and never an address: these numbers are sent to servers of others as a rule. |
| `pacer_account_client_active`, `pacer_api_data_age_seconds` | The app's. Nothing here is made ahead, so it has no age. |
| `pacer_overage_usd`, `pacer_data_age_seconds`, `pacer_forecast_fresh`, `pacer_ingest_lag_seconds` | Served: `overageUSD` and `dataSource` of `/v1/snapshot`. |
| `pacer_up`, `pacer_build_info` | Served. The second has the `version`, and no `build`, which is the app's. |

## What screens are drawn from

Not in the app's API: what its windows read from its own store, and any other program that shows
more than the routes above say. They are general on purpose. `/v1/usage` is the one question about
use, `/v1/limits/readings` the one about limits, and `/v1/changes` says when to ask again. How
things are now stays with `/v1/snapshot` and `/v1/accounts`, and `/v1/limits` has it of the limits of
all accounts at once.

`crates/pacer/tests/screens` has questions and what is answered to them, of an invented history, for
the tests of whoever writes a client.

They refuse with 400 what they do not know, a misspelt parameter too, and the text says what there
is. A parameter without a value is as one that is not there. **A long answer can break off**, when
the store or the connection does: it has no length, and what came is then no JSON.

### `/v1/usage?from=&to=&grain=&by=&agent=&account=&project=&model=&session=&folder=`

What was used, in stretches of time and by whatever is asked for. Without a parameter it is one row
with all there ever was.

| Parameter | |
| --- | --- |
| `from`, `to` | A day of this computer's time zone, `2026-12-18`, and both are in it. Or a moment, `2026-12-18T09:00:00Z`, and `to` is the first one that is not. Use is kept by the quarter of an hour, so a moment within one means all of it; `from` and `to` of the answer say what it is about. |
| `grain` | `all` (the usual), `month`, `day`, `hour` or `quarter`. Hours are those on the clock here, which can begin in the middle of one of UTC. |
| `by` | Any of `agent`, `account`, `project`, `model`, `session` and `folder`, with commas. Or `subfolder` in the place of `folder`: where in its project an agent ran, which is one in all worktrees of a repository. |
| the same six names | Only what is of that one. Several of one add up: `model=a&model=b`. `account` as everywhere here; the others are whole ids, as the rows have them. A `folder` is one that an agent ran in, exactly, and not what is in it. |

Claude Code's use of two days by model, `?from=2026-12-17&to=2026-12-18&grain=day&by=model`
(shortened to one row and laid out to be read):

```json
{ "schemaVersion": 1, "generatedAt": "2026-12-18T15:04:05Z", "revision": 48213,
  "from": "2026-12-17T05:00:00Z", "to": "2026-12-19T05:00:00Z", "grain": "day", "by": ["model"],
  "rows": [
    { "date": "2026-12-17", "model": "claude-opus-5", "requests": 412, "sessions": 9,
      "firstAt": "2026-12-17T13:02:11Z", "lastAt": "2026-12-18T01:40:59Z",
      "input": 51200, "output": 402113, "cacheRead": 61200345, "cacheCreation5m": 1804220,
      "cacheCreation1h": 0, "thinking": 120034,
      "costUSD": 52.1853725, "cost": { "input": 0.256, "output": 10.052825,
        "cacheRead": 30.6001725, "cacheCreation5m": 11.276375, "cacheCreation1h": 0 },
      "unpriced": 0 } ],
  "allUnderstood": true }
```

| Field | |
| --- | --- |
| `revision` | Nothing that came to the store until then is missing. For `/v1/changes`. |
| `rows[]` | The oldest first. A stretch in which nothing was used has none. |
| `month`, `date` or `at` | The stretch, by `grain`: `2026-12`, `2026-12-18`, or when the hour or the quarter began. |
| `agent`, `account`, `project`, `model`, `session`, `folder` | The id of each in `by`, absent where nobody knows it. `account` is then `unattributed`, as in `/v1/accounts`. |
| `subfolder` | The folder below the top of its repository, as `web/api`, and `""` for the top itself and for a folder in no repository. |
| `requests`, `firstAt`, `lastAt` | How many, and when the first and the last were. |
| `sessions` | How many sessions made them. One can be in several rows, so these do not add up: ask with a wider `grain` or less in `by`. |
| `input`, `output`, `cacheRead`, `cacheCreation5m`, `cacheCreation1h` | Tokens, as in `/v1/usage/daily`. |
| `thinking` | How much of `output` it is, where the agent says it. |
| `inputMixed` | Input of an agent that does not tell whether it came from a cache, which is in none of the others. |
| `costUSD` | By the price at the time of each request. Absent when none of them has a known price. |
| `cost` | What each kind of token cost. Together they are `costUSD`, to the last digit (add them as decimals, or rounded to nine places). |
| `unpriced` | How many requests are in no cost, because nobody knows their price. |
| `projects[]` with `id`, `name`, `path`, `repository` | There with `by=project` or `by=session`: what to show for the ids. `path` is the folder on this computer. A project that has several folders, or had another address, is one. |
| `sessions[]` with `id`, `name`, `client`, `model`, `project` | There with `by=session`. `name` is what a person called it, or else the title that Claude Code made itself from what was written in it. So it says what a conversation is about, and is left out at a port without a token. `client` the version of the agent that it ended with, `model` the one that it used most, `project` the id of the one it was in last; the last two of all it ever did. |
| `subfolders[]` with `id`, `path`, `worktrees` | There with `by=subfolder`. `path` is that folder in the repository itself, on this computer. `worktrees` is in how many other worktrees of it an agent ran there, absent without any. |
| `allUnderstood`, `notUnderstood` | As above, of that time. |

Those are answers to: a chart of the days (`grain=day`), a heat map with a count of sessions
(`grain=day`), the hours of one day (`grain=hour&from=<day>&to=<day>`), what a project's sessions
cost (`by=session&project=`), the parts of a project (`by=subfolder&project=`), which accounts were
used today (`by=account&from=<day>`), an export (`grain=day&by=model`).

### `/v1/limits`

How full the limits of every account are. A snapshot of each account says the same, and each takes as
long as this one.

| Field | |
| --- | --- |
| `generatedAt`, `revision` | As everywhere. |
| `accounts[].account` | The id, in the order of `/v1/accounts`. The last one is without it where limits are known and nobody knows whose, and where no account is known. |
| `accounts[].limits` | `limits` of `/v1/snapshot?account=`. |
| `accounts[].trouble` | `dataSource.trouble` of the same. |

### `/v1/limits/cycles?account=`

How often each limit was nearly or fully used, over all that is known. Without `account` it is of all of
them.

```json
{ "schemaVersion": 1, "generatedAt": "2026-12-18T15:04:05Z", "revision": 48213,
  "cycles": [
    { "account": "0a1b2c3d-0000-4000-8000-000000000000", "window": "week",
      "finished": 32, "over90": 22, "full": 6 } ] }
```

| Field | |
| --- | --- |
| `cycles[]` | One for each limit that a window of is over, in the order of `/v1/accounts` and then by `window`. None for an amount that several share, which nothing gives back. |
| `account` | Absent where nobody knows whose it is. |
| `window` | Its `identity` in `/v1/limits`. Here are also limits that are not there any more. |
| `finished` | How many of its windows are over. One that was given back early is over when it would have been. One in which nothing was read is not known of, and not counted. |
| `over90`, `full` | In how many of them the highest that anybody read was 90% or more, and 100% or more. |

### `/v1/limits/forecast?account=`

Where each limit of `/v1/limits` will likely stand when it resets, from the windows of the same
limit of every account there ever was, its own counting most. Without `account` it is of all of
them. The Mac app's pace card and menu show it (`docs/mac-app-design.md`, "Forecasts").

```json
{ "schemaVersion": 1, "generatedAt": "2026-12-18T15:04:05Z", "revision": 48213,
  "forecasts": [
    { "account": "0a1b2c3d-0000-4000-8000-000000000000", "window": "session",
      "usedPercent": 62, "resetsAt": "2026-12-18T17:30:00Z", "atResetPercent": 100,
      "lowPercent": 91.4, "highPercent": 100, "rule": "past-recent-pace", "mayHit": true,
      "mayHitInSeconds": 4980 },
    { "account": "0a1b2c3d-0000-4000-8000-000000000000", "window": "week",
      "usedPercent": 39.7, "resetsAt": "2026-12-21T17:00:00Z", "atResetPercent": 67.2,
      "lowPercent": 58, "highPercent": 81.5, "rule": "past-recent-pace", "mayHit": false },
    { "account": "4e5f6a7b-0000-4000-8000-000000000000", "window": "week",
      "usedPercent": 12, "resetsAt": "2026-12-23T09:00:00Z", "why": "building",
      "mayHit": false } ] }
```

| Field | |
| --- | --- |
| `forecasts[]` | One for each limit in `/v1/limits`, in the order of `/v1/accounts` and then by `window`. None for an amount that several share, which nothing gives back. |
| `account`, `window`, `usedPercent`, `resetsAt` | As in `/v1/limits`: whose, its `identity`, how full it is now and when it resets. |
| `atResetPercent` | Where it will likely be at `resetsAt`, to a tenth of a percent: never under `usedPercent`, rounded as well, and not over 100 unless it is there already. Only where what was said of this limit near this share of a window so far missed less than the average pace, and where 100 only with `mayHit` or once it is reached; `why` says which it is not. |
| `lowPercent`, `highPercent` | Four in five of the earlier forecasts at this share of a window ended within theirs. Absent until there are enough of them. Neither is under `usedPercent`, and `atResetPercent` is between them. |
| `rule` | Which way of saying it was chosen, by how well each did at this share of a window so far, as `past-recent-pace` or `average-pace`. There can be new ones. |
| `why` | There instead of `atResetPercent`, `lowPercent`, `highPercent` and `rule`. `building`: it is being worked out, which can take seconds; a change of `limits` comes once it is there. `notRead`: nothing was read of the window that is open now. `early`: the window is in its first tenth. `noReset`: the limit has no reset to stand at. `firstWindow`: no window of it, or of the same limit of another account, is over yet. `failed`: working it out went wrong, which the daemon's log says; it is tried again when the limits change. `noBetterThanPace`: near this share of a window, what it said of this limit so far missed no less than the average pace, carried on to the reset, by a tenth of what that missed, or too little of it is over to tell, two or three windows: a line at the average pace says as much. `unsure`: it would be 100 at a tenth, of a limit not reached yet, which says that the limit will be reached: such a claim is made only with `mayHit`, and was not right often enough so far. There can be new ones. |
| `mayHit` | `true` where the limit may be reached before `resetsAt`: what is said of it is 100 at a tenth, and of the claims that it would be, of this limit near this share of a window, at least two in three were right so far, with at least six claims' worth. Right is where a reading of that window said afterwards that the limit was reached: 100% used, or requests refused. Each claim counts half as much for every 24 windows of the limit that ended after it. It can be `true` with `why` `noBetterThanPace`: the claim has a record of its own. `false` says nothing either way, also of a limit that is reached already. |
| `mayHitInSeconds` | With `mayHit`: in how long, at the pace of the last tenth of its window, of a limit of any length. Only where, of the claims of this limit near this share of a window that were right, at least two in three were reached within a quarter of the time said, or ten minutes, counted as the claims are (at least six right claims' worth). Absent otherwise, and then "may hit" has no time. |

Once the engine has taken in what was stored, a forecast depends only on those readings and
the time asked, never on when anybody asked before: it is what one worked out then from all
the readings there are would say. Until then it says what it said last, or `building`. It is worked out from all of history the first time it is asked
for, and taken on with what was read since when the limits change, both where nobody waits; a
reading stored more than an hour after it was heard has all of it worked out again. Meanwhile
the one from before is answered where it still holds: of the window that is open now, and not under
`usedPercent`. Where it does not, it is `building`, and whoever heard that hears a change of
`limits` once it is there. Nobody else does: a forecast that is merely newer is no change.

### `/v1/limits/forecast/compare?window=&account=`

Of one limit of `/v1/limits`, what every rule of the forecast says of where it ends, how each
did so far, and which of them `/v1/limits/forecast` gives. `window` is its identity there;
`account` is needed where more than one account has it (400 without it), and no such limit is
404. `core/testdata/api/limits-forecast-compare.json` is a whole answer, recorded by the
daemon's tests (the app has no such route). Of it, in short:

```json
{ "schemaVersion": 1, "generatedAt": "2026-03-07T12:00:00Z", "revision": 4,
  "account": "acme", "window": "week", "usedPercent": 41, "resetsAt": "2026-03-08T12:00:00Z",
  "chosen": "past-recent-pace", "ownWindows": 6, "otherWindows": 12,
  "rules": [
    { "rule": "chosen-by-record", "atResetPercent": 87.3, "lowPercent": 80, "highPercent": 96,
      "typicalMissPercent": 4, "beatsPace": true, "shown": true },
    { "rule": "past-recent-pace", "atResetPercent": 87.3, "lowPercent": 80, "highPercent": 96,
      "typicalMissPercent": 4.1, "beatsPace": true, "shown": false },
    { "rule": "average-pace", "atResetPercent": 70, "lowPercent": 60, "highPercent": 85,
      "typicalMissPercent": 12, "beatsPace": false, "shown": false },
    { "rule": "stays", "atResetPercent": 41, "typicalMissPercent": 30.2, "beatsPace": false,
      "shown": false } ] }
```

| Field | |
| --- | --- |
| `account`, `window`, `usedPercent`, `resetsAt`, `why` | As of this limit in `/v1/limits/forecast`. |
| `chosen` | Which rule `chosen-by-record` took now, of `past-recent-pace`, `past-moments`, `last-eight`, `stays` and `average-pace`: the `rule` of `/v1/limits/forecast`. Absent, with `ownWindows`, `otherWindows` and every rule, where nothing is worked out: `why` is `building`, `notRead`, `early`, `noReset`, `firstWindow` or `failed`. |
| `ownWindows`, `otherWindows` | How many windows of this limit were over, and of the same limit of the person's other accounts: what the rules go by. |
| `rules[]` | Every rule that has anything to say now, those with a record first, the least `typicalMissPercent` first; those with none after them. Pacer 0.9's curve fits are among them, by 0.9's names (`linear-recent`, `recent-rate`, `recency-weighted`, `saturating`, `diurnal-rate`, `damped-acceleration`, `kalman-trend`), where they have readings enough to go by. `chosen-by-record` is the one `/v1/limits/forecast` gives: what `picked-by-likeness` says where that did better than `past-recent-pace` at this share of a window, and `past-recent-pace` elsewhere. There can be new ones. |
| `rules[].rule` | As `rule` of `/v1/limits/forecast`. |
| `rules[].atResetPercent`, `lowPercent`, `highPercent` | What it says, rounded as `/v1/limits/forecast` rounds them, also where that withholds it; its range where it has one. |
| `rules[].typicalMissPercent` | How far what it said was from where the window ended, in points of the limit, on average: over the moments of this limit's own windows that are over, at the shares of a window within a quarter of a window of now's (twelve moments to a window), each counting half as much for every 24 windows of the limit that ended after it. Moments before the limit was given back early are not counted, nor those at which it had nothing to say. To a tenth; absent until one of those moments is over. |
| `rules[].beatsPace` | Over those same moments, it missed less than `average-pace` did at them by a tenth of what that missed, with at least two windows' worth of them: what `/v1/limits/forecast` asks of `chosen-by-record` before it gives a point. Never `average-pace`. |
| `rules[].shown` | It is what `/v1/limits/forecast` gives of this limit: `chosen-by-record`, and its numbers are those. `false` of every rule where that gives none, with its `why`. |

### `/v1/usage/compared?account=`

Today and yesterday beside one's own days, in dollars. Each part is left out where too little is known
to say it.

```json
{ "schemaVersion": 1, "generatedAt": "2026-12-20T15:04:05Z", "revision": 48213,
  "today": { "date": "2026-12-20", "costUsd": 489.1, "usualByNowUsd": 305.2, "ratio": 1.6,
    "percentile": 0.9167, "days": 12 },
  "yesterday": { "date": "2026-12-19", "costUsd": 2701.3, "rank": 16, "of": 265 } }
```

| Field | |
| --- | --- |
| `today.usualByNowUsd` | The median of what other days had cost by the end of this hour. These are days like today, on weekends or from Monday to Friday, of the last 60 on which anything was used; and all of those 60 as long as fewer than five are like it. |
| `today.ratio`, `days` | `costUsd`, which is what today has cost so far, by that; and how many days it is the median of. |
| `today.percentile` | Where today stands among those same days so far: the share of them that had cost less by the end of this hour, from 0 to 1, to four places. A day that had cost as much is not less, so today is at 0 while nothing is spent. The Mac app's pace chip, Outlook row and spending-pace Shortcut say it as "Busier than 90% of weekdays" (or weekend days) with ten or more `days`; with fewer they keep Pacer 0.9's ladder words. |
| `today` | Absent with fewer than seven such days, and where `usualByNowUsd` is below a dollar or a fiftieth of the median of whole days: in the early morning anything at all would be many times the usual. |
| `yesterday.rank`, `of` | Its place among all days since the first on which anything was used, with those on which nothing was: 1 for the one that cost most. Two that cost the same have the same. |
| `yesterday` | Absent in the first week. |

### `/v1/usage/forecast?account=`

Where today's spend will likely stand at midnight, in dollars, from one's own earlier days. Without
`account` it is of all of them. It is said only where, near this hour on earlier days, it missed
at least a fifth less than the simple rule did, today's spend so far carried on at the same pace to
midnight; elsewhere `why` says why not, and there is nothing to show. The Mac app shows it as
"≈$700 by tonight" under its Today tile and in its menu.

```json
{ "schemaVersion": 1, "generatedAt": "2026-12-20T15:04:05Z", "revision": 48213,
  "date": "2026-12-20", "endsAt": "2026-12-21T00:00:00Z", "costUSD": 489.1,
  "atMidnightUSD": 702.4, "lowUSD": 610, "highUSD": 905.25, "rule": "past-same-kind-of-day",
  "typicalMissPercent": 12.3, "days": 84 }
```

| Field | |
| --- | --- |
| `account` | Whose, as in `/v1/usage`, when one was asked for. |
| `date`, `endsAt` | Today in the zone the daemon is in, and the midnight that ends it. |
| `costUSD` | What today has cost so far, as `/v1/usage` has it. |
| `unpriced` | How many of today's requests have no known price. Absent when none. |
| `atMidnightUSD` | Where today will likely stand at `endsAt`, to the cent: never under `costUSD`, rounded as well. |
| `lowUSD`, `highUSD` | Four in five of the rule's earlier forecasts near this hour ended within theirs: as wide as its own misses were, never the spread between rules. Absent until there are enough of them. Neither is under `costUSD`, and `atMidnightUSD` is between them. For a detail view: a glance shows `atMidnightUSD`. |
| `rule` | Which way of saying it was chosen, by how well each did near this hour on earlier days, as `past-same-kind-of-day` or `shaped-by-the-hour`. There can be new ones. |
| `typicalMissPercent` | Its record: how far what was chosen said near this hour on earlier days was from where those days ended, as a share of what they cost, on average, each day counting half as much for every 30 days of spend after it. In percent, to a tenth. The same moments that decide whether it is said at all. With `atMidnightUSD`, and absent until one of them was scored. For a detail view, beside the range. |
| `days` | How many earlier days it goes by. With `atMidnightUSD`. |
| `why` | There instead of `atMidnightUSD`. `building`: earlier days are being read: the first time about 2 s for two years of an account, at midnight 90 ms; a change of `usage` comes once it is done. `unpriced`: a request of today has no known price, so today costs more than anyone can say, and a forecast would take it as free. `early`: less than a twentieth of a usual day is spent yet, too little to tell today from another day. `firstDays`: there are too few earlier days to go by, or to have a record near this hour. `noBetterThanPace`: near this hour, the rule with the best record on earlier days is the pace so far carried on to midnight, or its forecasts did not miss a fifth less than that pace would have. `failed`: working it out went wrong, which the daemon's log says. A store that could not be read is read again a minute later, and a change of `usage` comes once that works; anything else is tried again when the days before change. There can be new ones. |

It goes by the days on which anything was spent, of whose it is: an earlier day of which a request
has no known price is not one of them. It depends only on those, what today cost so far and the
time asked: it is what working it out from all of them would say, as far as the daemon heard
what changed, and never depends on when anybody asked before for longer than to the next
midnight. Earlier days are worked out once, where nobody waits. After that, on news of yesterday
(in the first hour of a day a copy of one of its requests can still come), only yesterday is read
again, and added again if it changed. At midnight the days before yesterday are read again too,
about 85 ms for two years, and held against what they were; where they are as they were, only yesterday is
added. All of them are worked out again, about 2 s for two years, where something before
yesterday was stored late, became somebody else's, or is counted at other prices; where another
process wrote to the store; where the days read at midnight were not what they were, which is how
a change nobody heard of is found (a copy of a request that wins over one of another day more
than an hour later); and where there is nothing to go on from: after the zone changed, after two
midnights with nobody asking, or with the clock set back over midnight. A zone read further
ahead, as the daemon reads it two days ahead, is the same zone to the days before. Meanwhile what
was worked out of the same day is answered. A day on which the clocks change is taken by the clock on the
wall. An earlier day's record is scored on that day as it ended up, with what came late of it;
today is only what came so far, so where much of a day comes late, the record is a little
kinder than what is seen live. `pacer forecast-replay --spend` shows how it did on one's own days: how far each rule's
forecast at each hour was from where those days ended, as a share of what they cost.

### `/v1/usage/forecast/month?account=`

Where this month's spend will likely stand at its end, in dollars, from one's own earlier days.
Without `account` it is of all of them. It is said only where, near this share of a month, it
missed at least a fifth less than the simple rule did, this month's spend so far carried on at the
same pace to its end, and missed less than that at two in three of those moments; elsewhere `why`
says why not, and there is no forecast to show. Nothing shows it yet.

```json
{ "schemaVersion": 1, "generatedAt": "2026-12-04T15:04:05Z", "revision": 48213,
  "month": "2026-12", "endsAt": "2027-01-01T00:00:00Z", "costUSD": 1489.1, "paceUSD": 10947.35,
  "atMonthEndUSD": 7020.4, "lowUSD": 5100, "highUSD": 10450.25, "rule": "last-four-weeks",
  "typicalMissPercent": 24.6 }
```

| Field | |
| --- | --- |
| `account` | Whose, as in `/v1/usage`, when one was asked for. |
| `month`, `endsAt` | This month in the zone the daemon is in, and the midnight that ends it. |
| `costUSD` | What this month has cost so far, today with it, as `/v1/usage` has it. |
| `unpriced` | How many of this month's requests have no known price. Absent when none. |
| `paceUSD` | `costUSD` carried on at the same pace to `endsAt`, by the clock from midnight on the first, to the cent. Arithmetic, not a forecast, and always there: what the forecast is held against. |
| `atMonthEndUSD` | Where this month will likely stand at `endsAt`, to the cent: never under `costUSD`, rounded as well. |
| `lowUSD`, `highUSD` | Of all accounts together only, without `account`. Four in five of the rule's earlier forecasts near this share of a month ended within theirs, of those that were said: as wide as its own misses were, never the spread between rules. Absent until there are enough of them. Neither is under `costUSD`, and `atMonthEndUSD` is between them. Of one account there are none: its month ends where its use is taken, which its own days cannot say, and on one person's history its ranges held 70% where said; a range that is shown is a calibrated one. |
| `rule` | Which way of saying it was chosen, by how well each did near this share of a month: `last-four-weeks`, `last-two-weeks` or `by-kind-of-day`, what is left of the month at what such days cost lately. There can be new ones. |
| `typicalMissPercent` | Its record: how far what was chosen said near this share of a month was from where those thirty days ended, as a share of what they cost, on average, each counting half as much for every 60 thirty days after it. In percent, to a tenth. The same moments that decide whether it is said at all. With `atMonthEndUSD`. |
| `why` | There instead of `atMonthEndUSD`. `building`, `unpriced` and `failed` as for the day, of this month: `building` is worked out with the day's, from the same days. `firstMonths`: there are too few earlier days to go by, or to have a record near this share of a month, which takes about three months of them. `noBetterThanPace`: near this share of a month, the rule with the best record is the pace so far, or its forecasts did not miss a fifth less than `paceUSD` would have, or not less than it at two in three of those moments. There can be new ones. |

**For a card** (Pacer 0.9's Month outlook): at a glance `atMonthEndUSD`, as "≈$7,020" by the
month's end, and nothing more. One step in, on hover or in a detail view: the cents, `lowUSD` to
`highUSD` where there are, how it stands to `paceUSD` ("↑ 18% above pace", "↓ 12% below pace", "on pace" within
5%), and its record, "typically off by 25%". Where `why` is there, there is no forecast of the month's end: the month so far,
`costUSD`, and a word of why (`firstMonths`: "Not enough months yet to project"; `noBetterThanPace`:
"No better than the pace so far" with `paceUSD` one step in, as what it costs "if the rate holds").
Where it is said it is early in a month, when a forecast misses most: say "likely", never a
point that sounds exact.

A person has had few calendar months, so it learns from every thirty days in a row that are over,
from any day on: at noon of each of their days, what each rule would have said with only the days
before, against what the thirty days cost. On one person's history (eight calendar months,
`pacer forecast-replay --month`) it was said in the first week of a month alone, where the pace
so far knows least: of all accounts together at 6% of the moments, missing 29% of what the month
cost where the pace missed 44%; of each account on its own at 6%, 34% against 86%. From then on
the pace was as good as any rule, and nothing is said. Those months were also what its constants
were chosen on, so only months from 2027 on prove anything, and nothing is to show it until one
has. Its range held 87% of the months of all accounts together where said; of each account's it
would have held 70%, and is not given. A day of which a request has no known
price is in no rate and no record, and of a month with one nothing is said. It depends only on the
days, what today cost so far and the time asked, and is worked out and kept as the day's is.

### `/v1/limits/readings?from=&to=&account=&window=&stretch=`

Every reading there is, as it came and not one for each bucket. Of the last 24 hours without
`from`, up to now without `to`; both as above, to the second. Without `account` they are of the
one whose limits `/v1/snapshot` shows. `window` takes the `identity` of one, and several add up.

**For a line, ask with `stretch`**, so many seconds: of each such stretch of time what is between two
other readings of the same window, in height too, can be left out. The line has every jump, fall and
gap of all of them then, as long as a stretch is shorter than what counts as a gap. Where several
programs ask about one login there are 20 000 readings in a week, 3 MB, of which a line 400 dots wide
shows nothing more than it does with `stretch=1500`.

`?from=2026-12-18T09:00:00Z&window=week`:

```json
{ "schemaVersion": 1, "generatedAt": "2026-12-18T15:04:05Z", "revision": 48213,
  "account": "0a1b2c3d-0000-4000-8000-000000000000", "from": "2026-12-18T09:00:00Z",
  "readings": [
    { "window": "week", "at": "2026-12-18T09:00:41Z", "usedPercent": 41,
      "resetsAt": "2026-12-21T17:00:00Z", "source": "plugin" } ],
  "windows": [
    { "identity": "week", "label": "Week", "group": "weekly", "lengthSeconds": 604800 } ] }
```

| Field | |
| --- | --- |
| `readings[]` | The oldest first, of all windows. One that says no number is left out. |
| `window`, `at`, `usedPercent`, `resetsAt` | `resetsAt` is as the server said it, which differs by some seconds from one reading to the next of the same window. |
| `source` | Who told: `plugin`, `plugin-usage`, `statusline`, `usage-endpoint` or `claude-swap`. There can be new ones. |
| `undated` | `true` when nobody said of when it is, as with some of a statusline's: it was heard at `at` and can be an older one. Absent otherwise. |
| `windows[]` with `identity`, `label`, `group`, `lengthSeconds` | Those that were read in that time, with the names that `/v1/snapshot` has for them. |

What comes next can be asked for with the last `at` as `from`: the readings of that second come
once more, and one that was told late, with an earlier time, does not come. Several sessions tell of one limit, at different times, and what one says can be older
than what another just said. The level to believe is the snapshot's.

### `/v1/changes?since=<revision>`

Server-sent events, each with what answers can be wrong about since the one before. The first one
comes at once: what changed since `since`, the `revision` of an earlier event or answer, and
everything without it or when that is not known, as after the daemon began anew.

```
event: changes
data: {"revision":48217,"topics":["usage","sessions"]}

: keepalive
```

| Topic | Ask again |
| --- | --- |
| `usage` | `/v1/usage`, `/v1/usage/compared`, `/v1/usage/forecast`, `/v1/usage/forecast/month`, `/v1/usage/daily`, `/v1/usage/models`, `/v1/accounts`, `/v1/snapshot`. Also when a forecast of today's spend or this month's that was `building` is there, which is in no store |
| `sessions` | `/v1/sessions`, `/v1/session`, `/v1/usage?by=session` (names), `/v1/snapshot` |
| `limits` | `/v1/limits`, `/v1/limits/cycles`, `/v1/limits/forecast`, `/v1/limits/forecast/compare`, `/v1/limits/readings`, `/v1/limits/history`, `/v1/accounts`, `/v1/snapshot`. Also when something else is in the way of them, or nothing is now, and when a forecast that was `building` is there, which are in no store: the first event of a daemon that asks for limits always has it. And of the live estimate: at once when one starts, stops or reaches a new whole point, else at most every 15 seconds while its tenths move |
| `accounts` | `/v1/accounts`, `/v1/limits`, `/v1/sessions`, `/v1/session`, `/v1/snapshot`, and what has `account` in it. Also when a program begins to use an account or has not used it for 30 minutes (`clients`), which is in no store: whoever comes back with `since` hears it once |
| `projects` | What has names of projects in it: they can be called something else, or be one. `/v1/projects`, `/v1/collections` |
| `settings` | `/v1/settings`, `/v1/projects`, `/v1/collections`. Also when something is wrong with [the settings file](settings.md#the-file), or no more, which is in no store: whoever comes while something is hears it once |
| `gaps` | `allUnderstood` and `notUnderstood`, wherever they are |
| `widgets` | No answer, but [the file that the widgets are drawn from](widget-file.md): it was written again. Only where the daemon keeps one, and then always in the first event |

An event says no more than that, so that whoever shows one thing asks for one thing. While an agent
works there is one every five seconds or so. **The clock changes answers too, and nothing here tells of
it:** that a day ended, a window reset, or how long ago something was. Topics that you do not know
are for a newer Pacer's answers: skip them.

## What people set up

Joined projects, colours, budgets, collections, alerts and switches. [What people set
up](settings.md) has every name and value there is, and what each means; here is how a program
reads and changes them. None of it is in the app's API.

**These routes answer at the socket, and at a port only if that asks for a token** (403 otherwise):
they say where things are on this computer, and change what Pacer does.

### `/v1/settings` and `/v1/settings/<name>/<about>/…`

`GET` the first for all of them, and the second for one. `PUT` a value to the second to set it, and
`DELETE` it to take back what was said. A change is one request and one setting. **200 means that
it is stored**, is in every answer from then on, and was told to everybody at `/v1/changes`; after
anything else nothing was changed, but for one thing: a `PUT` of `false` to `telemetry.crashes` or
`telemetry.usage` holds at once, also when the store cannot take it and the answer is 503. Nothing
more is sent under it from then on, and its next start stores it ([reports.md](reports.md)). While
a long history is read for the first time, the daemon lets go of that for a change.

Each part of what a setting is about is one part of the path, with what is special in a URL
written as `%2F`:

```sh
curl --unix-socket … -X PUT -d '{"day_usd": 20}' \
  http://localhost/v1/settings/project.budget/git%3Agithub.com%2Facme%2Fapp
```

```json
{ "schemaVersion": 1, "generatedAt": "2026-12-18T15:04:05Z", "revision": 48214,
  "name": "project.budget", "about": ["git:github.com/acme/app"], "here": false,
  "value": { "day_usd": 20, "on": true }, "saidAt": "2026-12-18T15:04:05Z" }
```

| Field | |
| --- | --- |
| `name`, `about` | Which one it is. `about` is absent where there is one for everything. |
| `here` | `true` for one that is of this computer alone. |
| `value` | What holds, with the fields that [settings.md](settings.md) has. Absent where nothing was said and no rule is the same for everybody. |
| `saidAt` | When somebody said it. Absent where nobody did, and `value` is then what holds without. |
| `problem` | Why what was said cannot be used, as when a newer Pacer wrote it. `value` is then what holds without. |
| `port` | Only of `api.port`: what became of it, as at `/`. The answer to a change of it comes when the port was opened or closed, or could not be, so it says which. Whoever listens at `/v1/changes` is told `settings` when that changes later, as when the port is free at last. |

`settings[]` of the first has everything that was said, and those of which there is one
(`alert.day_cost`, `online.limits` and so on) also where nothing was. What holds of a limit that
nobody said anything of, one has to ask for: `/v1/settings/alert.limit/claude-code/<identity>`.

The first also has `file`, [the settings file](settings.md#the-file) as the daemon last read it,
once it has:

```json
"file": { "path": "/home/acme/.config/pacer/settings.toml",
  "problems": [ { "line": 12, "name": "alert.day_cost", "problem": "usd is not a number" } ] }
```

| Field | |
| --- | --- |
| `path` | Where it is. |
| `problems` | Each line that is not taken in, and why: `line` counts from 1, and `name` is the setting's where the line is one. Absent where there is none. What the store had of that setting holds. |
| `trouble` | Why the file could not be read or written at all, in a sentence, as when it is read-only. Absent where nothing is wrong. |

Whoever listens at `/v1/changes` is told `settings` when `problems` or `trouble` changes.

- **A value is replaced whole.** To change one field, send back the value as it came with that one
  changed. So a field that you do not know stays.
- **Accounts** are called here as everywhere in this API, in `account` of a rule and of a chip of
  `menubar`, and in the second part of `alerts.muted_until`. One that this computer does not know is written as it is stored,
  `anthropic/…`, and that is understood as well.
- A name that a newer Pacer has and this one does not is left out.

### `/v1/api-token`

The token of the API's port. **At the socket alone** (403 at a port, also with the token), and no
answer ever has it. `GET` says whether there is one, `PUT` `{"token": "…"}` sets it, and `DELETE`
takes it away. Each answers with how it is then:

```json
{ "schemaVersion": 1, "isSet": true }
```

Spaces around it are left out. One that is empty, has more than one line or is longer than 4096
bytes gets 400, with a sentence that does not repeat it.

### `/v1/tokens`

The tokens of Claude logins that the daemon asks for limits with ([online](online.md#the-tokens-pacer-keeps)),
for a screen like the Mac app's Tokens card. **No answer ever has a token**: each is named by its
fingerprint. `GET` lists them, at the socket and at a port that asks for a token. **`POST` adds one
and `DELETE` takes one away at the socket alone** (403 at a port, also with the token): a login's
token is somebody's credential, the port can be reached by every program on this computer, and its
token is optional and can be in another program's settings. The Mac app talks to the daemon at the
socket.

`GET /v1/tokens`:

```json
{ "schemaVersion": 1, "generatedAt": "2026-12-24T09:30:05Z", "canAdd": true,
  "tokens": [
    { "fingerprint": "3f2a9c1b04de", "account": "8c1e…", "plan": "Ultra", "source": "keychain",
      "isKept": true, "isRemovable": false, "endsAt": "2026-12-24T17:00:00Z",
      "lastAnswer": "answered", "lastAskedAt": "2026-12-24T09:28:41Z",
      "nextAskAt": "2026-12-24T09:31:11Z" },
    { "fingerprint": "77aa00bb11cc", "source": "desktop", "isKept": true, "isRemovable": true,
      "lastAnswer": "too-often", "lastAskedAt": "2026-12-24T09:26:11Z" } ] }
```

| Field | |
| --- | --- |
| `generatedAt` | When the daemon last looked at them: every five seconds while limits are asked for. |
| `canAdd` | Whether `POST` can add one now: limits are asked for, and this daemon has the code that asks. |
| `tokens` | Those of one account together, in the order they are asked with. |
| `fingerprint` | Twelve hex digits of the token's SHA-256. What `DELETE` takes, or the beginning of it. |
| `account` | The public id of the account it answered for, as in `/v1/accounts`. Absent until it answered. |
| `plan` | As Claude Code or Desktop say it, as `Ultra` or `Max 5x`. Absent where nothing says. |
| `source` | `claude-code` (a file), `keychain` (Claude Code's item in a Mac's keychain), `claude-swap`, `desktop` (Claude Desktop), `added` (by somebody), `imported` (kept by the Mac app before 0.10, which did not say from where: asked with only while `online.keychain` is on), `unknown` (kept by a later version of Pacer, from a place that this one does not know: never asked with). A word of a closed list, as below. |
| `isKept` | Pacer keeps a copy, so it is asked with while it works, wherever else it is gone from. Every token that Pacer keeps is listed, also while limits are off and while its place may not be read (`online.desktop`, `online.keychain`), so that it can be taken away. |
| `isRemovable` | Whether `DELETE` takes it. Not Claude Code's or claude-swap's while they have it: it goes when they have it no more. |
| `endsAt` | When it ends, where that is known. |
| `lastAnswer` | What came of the last question with it: `answered`, `refused`, `too-often`, `signed-out`, `no-network` or `not-understood`. With `lastAskedAt`. Absent before the first. |
| `nextAskAt` | When it is asked with next, if nothing changes. Absent when it is not asked with again: it ended, the server does not accept it, or it is for requests only; and while it is not asked with now: limits are off, its place may not be read, or it is `unknown`. In the past where it is due. |
| `switcherAnsweredAt` | When an account switcher (claude-swap) last got an answer with this same token, where it says so. Pacer leaves a token to it while it is being answered, so this can be later than `lastAskedAt`. Absent where there is none. |

`POST /v1/tokens` with `{"token": "sk-ant-oat01-…"}` asks the server once with it, at once, and keeps
it if that answered for an account. It takes up to about half a minute.

```json
{ "schemaVersion": 1, "isKept": true, "token": { "fingerprint": "5d0e…", "account": "…", … } }
```

| Status | When |
| --- | --- |
| 200 | Kept, and asked with from now on, every five minutes like every token. One that is there already gets 200 too, and nobody is asked. |
| 202 | It answered, and the daemon keeps it at its next look at the tokens, within seconds. `isKept` is `false`. |
| 400 | No token of a Claude login: empty, an API key (`sk-ant-api…`), a cookie of claude.ai, or not of the form. Or no JSON. The text says which, without any of it. |
| 409 | Limits are not asked for, or this Pacer was built without the code that asks. |
| 422 | The server refused it: for requests only (from `claude setup-token`, without the scope `user:profile`), so it cannot give readings; or not accepted (ended, signed out). Not kept. |
| 429 | Asked with in the last five minutes (also here: one try in five minutes for each token), or the server says it was asked too often. Not kept. |
| 502 | The server could not be reached, answered with another status, or with what is not understood. Not kept. |

`DELETE /v1/tokens/<fingerprint>` takes away one that Pacer keeps, by up to twelve hex digits of the
beginning of its fingerprint, also while limits are off: nobody is asked for it. It is not kept
again from where it was found while it could still be good ([online](online.md#the-tokens-pacer-keeps)). 200 with `{"schemaVersion": 1, "fingerprint": "…", "isDone": true}`;
202 with `"isDone": false` when the daemon does it at its next look. 400 for what is not a
fingerprint, or one that more than one begins with; 404 where none does; 409 for one that is not
removable. Other methods get 405 with `Allow`.

What a card needs beyond this: an account's name is at `/v1/accounts`, by the same id, and whether
limits are on at `/v1/settings/online.limits`. Whoever listens at `/v1/changes` is not told of
tokens: ask again, every few seconds while the card is shown.

### `/v1/reports/carried`

For the Mac app (`core/docs/reports.md`, "In the Mac app"): whether it has carried its own
switches of what Pacer tells its makers into the settings. Until it has, the program in the app
sends nothing, and `telemetry.crashes` and `telemetry.usage` are shown off, here and at
`/v1/settings`, also where somebody turned one on: a no that only the app knows may be the later
word. **At the socket alone** (403 at a port). `GET` says, and `PUT`, with nothing in it, says
that it has: once each switch that was off in the app is stored, or there was none. Outside an
app it is always so.

```json
{ "schemaVersion": 1, "carried": true }
```

### `/v1/look?now=&session=&began=&switched=&folder=&only=&since=&for=`

For Pacer's own commands, [`gate`, `status` and `wait`](gate.md): all that one look at the limits
needs, in one answer, so that the command opens no store. There is such a command waiting in every
session, and each of them read the store itself for every look. **At the socket alone** (403 at a
port): it tells whose each session is. It is no API for others: its fields are the gate's own, they
change with the program, and a command takes an answer only from a daemon that is the very file
it was started from, and that keeps the store in its own data folder (`program`, `file`). Every
build of one version says that version, and a branch's beside the one installed, or the one from
before an update, may read the store otherwise. In Pacer.app `pacer` is a link to the daemon's
`pacerd`, and on Linux the service starts the one program there is. From any other daemon, from
one without this route (404), and from one that does not answer within 400 ms, it reads the store
as before.

A `wait` that has been running since before an update asks the new daemon one thing all the same:
`only=mark`, of whose answer it reads `program` and `file` and nothing else, to go on as that
program ([gate](gate.md#where-the-core-differs), "A wait and an update"). It is an older build that
asks this of every later one, so the question and those two fields stay what they are.

| Asked with | |
| --- | --- |
| `now` | The moment the command means, in milliseconds: its own clock's, taken where it is within 2 s of the daemon's. Everything in the answer is about that moment, as if the command had read the store then. |
| `session`, `began` | The session to tell of (`CLAUDE_CODE_SESSION_ID`), and when the program that asks began (`PACE_BEGAN`), for one that has a login of its own. With `only=logins` it is asked for `spare` alone. |
| `own` | `1` where that program says that it has a login of its own (`PACE_OWN_LOGIN`). A change of the computer's login then takes the session nowhere. |
| `switched` | The login that an account switcher's heartbeat says the machine is going to. |
| `folder` | Where this session's login is, unless that is `~/.claude`: `profile` is the login of that folder. |
| `by` | Which command asks (its process, and when it began to ask). Whose the limits are is worked out for the moment it asks about, and kept for what that command asks within the second after, as it keeps it where it reads the store itself; another command is told of its own moment. |
| `only=logins` | Only `defaultLogin` and `profile`: what `status` asks, to see whether the verdict on file is still about this login. Nothing of the limits is read. With `with=waiting`, by what waits in the inbox too. |
| `only=mark` | Only `mark`. |
| `since`, `for` | **Waits.** `since` is the `mark` of the answer before, and `for` a number of milliseconds. While the mark stays as it was, nothing is answered: the connection is held, by one thread for all of them, until something is stored that the limits or the logins are read from (a reading, a link to an account; not a request), or the time is up. Then the answer is a whole look about that moment, the same moment for all who are answered together: the limits and the logins are read once for them, and what is stored meanwhile is news past the `mark` they are told (`at` is that moment, and can be up to a quarter of a second before the answer for one that asked just after the others). At most five minutes, and at most 512 at once, fewer where the daemon may not have that many files open (it asks for 1,536 as it starts; a service that launchd starts has 256 unless it asks, and 256 of them are left for the rest): one more is answered at once, as is one whose mark is another, and one whose time is up by a clock that was set back past when it asked. One that closes its end while it waits is let go within 2 s, without an answer. When the daemon ends, the connection closes without an answer. |

| Field | |
| --- | --- |
| `version`, `program`, `file` | The program that answers: its version, and its own file and that of its store as the system numbers them (device and inode). |
| `at` | The moment it is about, in milliseconds. |
| `mark` | Moves with every change to what limits and logins are read from: for `since`. A word, and nothing to read anything from. |
| `limits` with `windows[]`, `logins[]` | Every limit that stands and every login, as the gate judges them: how full, when it resets, how fast it fills, when it was read last and what is estimated since. |
| `session` | Of the session asked about, where anything is known: its login, since when, its models (`lastModel` where its own thread asked none of now: the one that asked last; `ownModel`, the one that this thread asked last, whenever that was, where the transcripts tell), and what may still be counted for another login. |
| `defaultLogin` with `account`, `changed` | The login that the machine is on, and since when. |
| `profile` | The login of `folder`. |
| `spare` with `folders[]`, `beganIn` | The folders whose work waits for spare capacity ([`spare.folders`](settings.md#sparefolders-work-that-waits-for-spare-capacity)), and the one that the session's first request was made in. Absent where none is named. |
| `complaint` | A sentence for whoever runs the command, as that the plugin is newer than Pacer. |
| `roomFile` | With the limits: where the daemon keeps the file that paused sessions wait on, while it keeps it as it should be, as `/` says it ([`gate.md`](gate.md), "A wait with no process"). A gate that pauses writes it into its verdict. |

### `POST /v1/run`

For [`pacer-gate`](gate.md#the-small-program) alone: it runs a `gate` or a `status` in the daemon,
as the program file it was started beside would have run it, and says what that wrote and how it
ended. **At the socket alone**, also with a token (403 at a port), and **for the user the daemon
runs as**, by what the system says of the other end (`getpeereid`, `SO_PEERCRED`; 403 for anybody
else, and for root). It is no API for others: what is asked and answered changes with the program.

**Who may use it is no more than who could run the command.** The same user can be in a sandbox
that the daemon is not in. So the daemon runs a command only where every file it would read or
write is one that the daemon picks itself, from its own variables: its places and its folder of
Claude's, the verdict file `state.json` or `state-….json` in its own pace folder, its own heartbeat
of a switcher.
Anything else is 409, and the small program runs the whole one with the asker's own rights
([gate](gate.md#the-small-program) has every case).

What is asked is records, each ended by a NUL byte: first `pacer-run 1`, then `program DEV INO`
(the whole program's file), `pid N`, `parent N` (where there is one), `folder PATH` (where it was
started), `names A B …` (the variables that it looked for), a `word W` for each word after the
program's name, a `set NAME=VALUE` for each of those that is set, and a `real NAME=PATH` for
`PACE_FOLDER` and `CLAUDE_PROJECT_DIR` where the folder they name is elsewhere once its links are
followed. The daemon compares those paths and opens none of them. At most 256 kB, with a
`Content-Length`.

| Status | |
| --- | --- |
| 200 | It runs. The head comes before it does, so that the small program knows that nothing else will; the rest comes when it has ended. |
| 400 | Not such records, or the connection ended before it began. |
| 403 | At a port, or from somebody else. |
| 404 | This daemon runs no commands. |
| 405 | Not `POST`. |
| 409 | It would not come out the same here, or would read or write a file that the daemon would not pick: another program file, other places, folder of Claude's, zone (or one the computer left since the daemon read it) or test variables, a verdict file that is not `state.json` or a plain `state-….json` in the daemon's pace folder, another heartbeat, tries that could sleep for more than 20 s, or another command or option ([gate](gate.md#the-small-program)). The small program runs the whole one. |
| 503 | 16 run at the moment, the daemon is ending, or the command went wrong in it. |

After a 200 come frames: `out LEN` and a newline and that many bytes, written to stdout; `err LEN`
the same for stderr; at the end `exit CODE` and a newline, and then the connection closes. Where
it closes before that, the command ran and its answer is lost, and the small program runs the
whole one. An answer longer than the small program reads (1 MiB with its head) is not sent. A
command whose asker has closed its end writes no verdict, as the small program runs it again by
itself.

### `/v1/store`

How large what Pacer keeps is, and how far it is with reading: what a window shows while a long
history is read for the first time, and while an older app's is taken in. It is looked at when you
ask, and nobody is told of it at `/v1/changes`; whoever shows it asks again after a second, until
`isRead`. It can name folders, so a port without a token does not tell it.

```json
{ "schemaVersion": 1, "generatedAt": "2026-12-19T15:04:05Z",
  "folder": "/Users/someone/Library/Application Support/pacer-core", "bytes": 191322832,
  "isRead": false, "reading": { "files": 35, "of": 980 } }
```

| Field | |
| --- | --- |
| `folder` | Pacer's data folder, where the store is, as a whole path: what "Show Database in Finder" shows. Absent where its name is no text. |
| `bytes` | What the store takes on the disk, with the files that belong to it. |
| `transcripts` with `files`, `bytes` | What agents wrote themselves, and Pacer reads and never changes. Once `isRead`: every one is looked at for it, which takes some milliseconds for a thousand. |
| `isRead` | Everything that was there when the daemon began was looked at. Until then numbers are still growing. |
| `reading` with `files`, `of` | Before that: how many files had something new, and how many of those are read. Absent until the first of it is stored, and again afterwards. |
| `import` | The last `pacer import`, or the one that runs. Absent where there was none. |
| `import.version`, `.build`, `.beganAt` | The program that did it, as it is at `/`, and when it was started. |
| `import.doing` | While it runs: what it is at, as `Copying your requests…`. A sentence for a person, and no promise of its words. |
| `import.share` | And how much of all that there is to do is done, from 0 to 1: by how long each part takes, so about that. It only grows. |
| `import.endedAt` | Absent while it runs. Absent together with `doing` when it was cut off; it goes on from there when it is started again. |
| `import.isWhole` | Everything that should be here is, by the comparison at its end. Only then can the old store go. |
| `import.hasSettings` | What somebody had set up in the old app is here, but for `left`. That can be so where something else is missing. |
| `import.trouble` | Otherwise: why not, in a sentence. Also where nothing is wrong and some of it has to wait, as for a transcript that could not be opened. |
| `import.left[]` | What somebody had set up in the old app and is not here. Absent where that is nothing, and until it has ended. `kind` is one of the words below, and one that you do not know is of a newer Pacer. `name` is what it was called there, or the folder that it is about, where it has one. |

| `kind` | |
| --- | --- |
| `account_alert` | An alert for a limit of one account. Here a limit has one for every account. |
| `pace_alerts` | Alerts that a limit will be full before it resets, if somebody had them on. Nothing here says that yet. |
| `estimate_alerts` | Alerts by estimates between two readings, if somebody had them on: only from an import before they came back. Now they are `alert.estimates` ([settings](settings.md)). |
| `muted_alerts` | Alerts that were muted until a reset that was still to come. They are said again. |
| `kept_apart` | A folder that somebody kept apart from another one of the same repository. They are one project here. |
| `in_another_project` | A project of which a part is in another one of the app's, where it stays. |
| `switcher_name` | A name that an account switcher gave an account. |
| `api` | The local API: here it cannot be at such an address or have such a token. |
| `api_token` | Its token. The API is open here without one. |
| `desktop_transcripts` | A folder in which the Claude Code of a Claude Desktop keeps its transcripts. It is read only where `CLAUDE_CONFIG_DIR` names it. |
| `unreadable` | Something that does not say enough, or what cannot be, such as a budget below 0. |

### `/v1/projects?inside=`

Every project, also one that nothing was used in for long, with what was set for it. What was used
in them is `/v1/usage?by=project`. With `inside`, only the projects whose own folder is this one or
in it, or is like it where it has a `*` or `?`: what `collection.folders` would hold if it had
that. The other lists are whole.

| Field | |
| --- | --- |
| `projects[]` with `id`, `name`, `path`, `repository` | As in `/v1/usage`. By `id`. `name` is the name of its folder here, or the repository's where it has none here; where two would be called the same, as much more of the path or the address as tells them apart. |
| `state` | What was at `path` when Pacer looked last, which is once a day and when a session begins there: `repository` for one of git's, `plain` for a folder in none, `gone`. Absent where nobody could look. |
| `also` | Other ids that count for it: other addresses and folders of it, and what somebody joined with it. Absent without any. |
| `hex` | Its colour, if somebody chose one. |
| `worktrees` | In how many worktrees of its repository an agent ran, besides the repository itself, of all time: those of all its subfolders in `/v1/usage?by=subfolder`, each once. Absent without any. |
| `colorSeed` | What the Mac app before this core made its colour of, as 16 hexadecimal digits, where [that was brought along](import-mac.md): whoever makes up colours in the same way gives it the one that people know. `hex` goes before it. |
| `budget` with `on`, `dayUSD`, `weekUSD`, `usedTodayUSD`, `usedInWeekUSD` | There once one was set. A week is today and the six days before it. It is used up when as much as it was used. |
| `others[]` with `id`, `name`, `path`, `repository` | What to show for the ids in `also`, `pairs` and `suggestions` that are no project of their own: those that count for another one, and those that nobody used. |
| `pairs[]` with `project`, `other`, `one`, `saidAt` | What people said of two: with `one`, `project` is part of `other`; without, they stay two. `DELETE` the setting `project.pair/<project>/<other>` to take it back. |
| `suggestions[]` with `project`, `other`, `why` | Two that may be one, which only a person can say. `why` is a sentence for them. Setting the pair, either way, ends it. |

### `/v1/collections`

As they are listed: by their `order`, the largest first, then by name, as the app lists them (a new
one gets the next number, so it comes first). `pacer config` and `/v1/settings` list them so too.

| Field | |
| --- | --- |
| `id`, `name`, `hex`, `order`, `projects`, `inside`, `except` | As they were set (`collection/<id>`). |
| `folders` | Those of this computer (`collection.folders/<id>`). |
| `holds` | The id of every project in it, all of the above taken together. `/v1/usage?project=…&project=…` with them is what was used in the collection. |

### Not here

`/v1/predictions/history` (404): it is about forecasts.
