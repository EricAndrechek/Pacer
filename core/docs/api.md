# The local API

What the daemon (`pacer daemon`) answers to other programs: the routes and the fields the Mac
app's API has, so that what was written for that one works with this one. Where they differ it
says so below. `crates/api` has the types, `testdata/api` what the app's own code answers from an
invented history, and `crates/pacer/tests/api.rs` checks that the daemon answers the same. After
a change to the app's API, write them again with `PACER_API_VECTORS=write make test
FILTER=APIVectorTests`.

## Where

- **The socket** `pacer.sock` in Pacer's data folder. Its permissions (600, in a folder of 700)
  are the whole protection: whoever can open it is the owner. There is one daemon for each
  folder, and `curl --unix-socket ~/.local/share/pacer/pacer.sock http://localhost/v1/snapshot`
  asks it.
- **A port of this computer**, only with `pacer daemon --port 7223` (the app's port), because
  every program on the computer can reach it. It is never open to the network. `--token-file`
  makes it ask for `Authorization: Bearer …`; only `/` and `/healthz` answer without.
  - A request whose `Host` or `Origin` is not `localhost`, `127.0.0.1` or `[::1]` gets 403: it
    comes from a web page. Programs send neither or the right one. Whoever puts a proxy in
    front has it send `Host: localhost`.

## How

- `GET` and nothing else, one request for each connection, HTTP/1.1. Answers are JSON, fields in
  alphabetical order, moments in ISO 8601, UTC and whole seconds.
- **A field that is not there means "not known".** It is never sent as `null` or as 0 instead.
  Skip fields you do not know; new ones can appear.
- `?account=` takes an id, the first four or more characters of one, or `unattributed`.
  `?config_dir=`, which names an account by its folder, is ignored so far, as the app ignores one
  it does not know.

| Status | When |
| --- | --- |
| 200 | Answered, also when nothing was used. |
| 400 | No such account (the text lists those there are), a session without an id, or no HTTP. |
| 401, 403 | Only on the port: the token is missing or wrong; the request comes from elsewhere. |
| 404 | No such path, or no such session. |
| 405, 408, 431 | Not a `GET`; not sent within 5 s at the socket and 2 s at the port; headers over 64 kB. |
| 503 | The store cannot be read at the moment, or 64 requests are being answered at that door. Connections that have not said all of a request do not count: where all places are taken, the one that waits longest gets 408 and makes room. The socket and the port have 64 places each, so a program that fills the port takes none from the socket. `Retry-After` says when to try again. |

## Routes

"Served" is as the app does it. "Later" is absent until this core can work it out, and the note
says how to tell. "The app's" is about the Mac app, and nothing here will fill it.

### `/` and `/healthz`

`/healthz` says `ok` and the version, as `ok 0.1.0`. `/` says who answers:

| Field | |
| --- | --- |
| `name`, `version`, `schemaVersion`, `endpoints` | Served. `name` is `Pacer` in both. |
| `build` | The app's. |
| `store` | New: which store it keeps. Two daemons never share one. |
| `storeVersion` | New: the version of that store's file. A command that reads another one says that the daemon is another build, and what to do. |
| `upToDate` | New: the sources, as `claude-code/transcript 0123456789abcdef`, of which everything is in the store and which are watched, so that it stays so. A `pacer` command of the same version, with the same store and the same folders (the number stands for them), need not look at these itself. Empty while a history is read for the first time, where nothing can be watched, and while something in it cannot be opened. Asked as `/?fresh`, the daemon first takes in what it was told of, which takes it a few milliseconds and no time when there is nothing, and after 0.1 s says that nothing is up to date. Without it, it can be up to a second behind. |
| `telemetry` | New: there once the daemon listens for what Claude Code sends (`telemetry.md`). Its `port`, `lastReceivedAt`, when something of use came since the daemon runs, `refused`, how many messages were not taken, and `dropped`, how many were thrown away as more came than it can keep until they are stored. |
| `reportsOffBy` | New: the variable that the daemon was started with, as `DO_NOT_TRACK`, and tells Pacer's makers nothing for, whatever `pacer telemetry` has on ([reports](reports.md)). Absent without one. |
| `foldersLeft` | New: how many folders were not looked at yet, so that projects in them go by their paths. |

### `/v1/snapshot?account=`

How things are now. Without an account, use is of all of them and limits are those of the one
that is logged in.

| Field | |
| --- | --- |
| `schemaVersion`, `generatedAt`, `account` | Served. |
| `cost.todayUSD`, `weekUSD`, `monthUSD`, `allTimeUSD` | Served. A week is today and the six days before it. |
| `cost.projected…` (six) | Later: `dataSource.forecastFresh` is false. |
| `tokens.todayInput`, `todayOutput`, `todayCacheRead`, `todayTotal` | Served. The total is input and output without the cache. |
| `pace.percentile`, `pace.status` | Later: `forecastFresh` is false. `pace` is there and empty, as the app has it then. |
| `session` with `project`, `projectPath`, `costUSD`, `tokens`, `lastActiveAt` | Served. |
| `overageUSD` | Always 0: nothing that this core reads says it yet. |
| `dataSource.source`, `lastSampleAt`, `ageSeconds` | Served: the newest reading of a limit, where it came from (`plugin` and `statusline` are new here, beside `oauth`) and its age. |
| `dataSource.forecastFresh` | Always false: there are no forecasts. |
| `dataSource.ingestLagSeconds` | Served: for how long something new has been waiting to be read. |
| `dataSource.allUnderstood`, `notUnderstood` | New: whether this core knew all it ever read, as `allTimeUSD` is about all of it. Below. |
| `limits` | Served: the two windows every plan knows by the names they always had, all others in `scoped`. |

Each window in `limits`:

| Field | |
| --- | --- |
| `identity`, `label`, `group`, `usedPercent`, `resetsAt`, `resetsInSeconds` | Served. |
| `sampledAt`, `sampleAgeSeconds` | Served. |
| `willHitLimit` | Always false until there are forecasts. `forecastFresh` tells the two apart. |
| `projectedEndPercent`, `…Low…`, `…High…`, `limitEtaAt`, `limitEtaInSeconds` | Later: `forecastFresh` is false. |
| `recentBurnPercentPerHour`, `shortBurnPercentPerHour`, `readingCoverageSeconds` | Served: B1 to B4 of [the gate](gate.md). Absent when there are too few readings, as in the app. A rate is rounded to six places, the app's is not. |
| `burnPercentPerHour` | Later: `forecastFresh` is false. It is the slope of the app's forecast, not a measured rate. |
| `livePercentage` and the other five `live…` | The app's: its estimate between two readings. |
| `isActive`, `severity` | Not served. The app passes on what the usage endpoint says of a window in `scoped`: whether it is the one that binds, and the server's own word for how full it is. What the plugin and a statusline are told has neither. |

They are the windows that `pacer report` judges, from one function (`windows::read` in
`crates/engine/src/limits`), so the two cannot disagree. The app shows its last answer from the usage
endpoint. Here several sessions tell, at different times, so:

- The level is the one to believe (`gate::believe`): an answer that came late, or a session that
  says again what it was told an hour ago, does not lower it. A refusal without a number is 100.
- A session that does not say whose its limits are counts for the account whose windows reset
  at the same moments.
- A window is left out once it ended and what reported it names others since, or when it ended
  longer ago than it is long.
- An amount that several accounts share is in neither.
- `identity` is `window`, `window|model|` or `window||group`, here and in `pacer json`. A model
  that the provider only numbers is called by its number there, and by its name in `label` as soon
  as that is known.

### `/v1/accounts`

| Field | |
| --- | --- |
| `schemaVersion`, `generatedAt`, `activeAccountId`, `parallelism` | Served. No `activeAccountId` while somebody is signed in of whom nobody knows who it is; what they use is in the `unattributed` one. |
| `accounts[].id`, `isActive`, `unattributed`, `firstSeenAt`, `lastSeenAt` | Served. |
| `accounts[].label`, `displayName` | Served as `Account ` and the end of the id; `label` is the organization's name where that is known. Names people gave in the app are the app's. |
| `accounts[].usage` (all eight) | Served. |
| `accounts[].limits` with the two windows' `…Percent` and `…ResetsAt`, and `polledAt` | Served. |
| `accounts[].limits.overageUSD` | Absent, as `overageUSD` above. |
| `accounts[].activeSessions`, `recentSessions` | Served. |
| `accounts[].configRoots` | Empty: which account a folder has now is known, and not whether another used it before. |
| `accounts[].clients` | The app's. Empty. |
| `accounts[].organizationName`, `subscriptionType`, `rateLimitTier`, `plan` | Served where a login or an account switcher on this computer says it, and absent for an account that only a session told of. |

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
| `snapshot` | Served: what `/v1/snapshot` says, at once and after each change. A new line of a transcript is told within a second. |
| `account` with `activeAccountId`, `since` | Served: another account is logged in. Not sent when nobody knows any more who is. |
| `clients` | The app's. |
| a comment, every 20 s | Served, so that both ends notice when the other is gone. |

### Not here

`/metrics` and `/v1/predictions/history` (404). The second is about forecasts; the first says what
`/v1/accounts` and `/v1/usage/models` do, for Prometheus.
