# The OAuth usage endpoint & adaptive multi-token polling

Pacer's rate-limit numbers come from `GET https://api.anthropic.com/api/oauth/usage`
— the undocumented endpoint Claude Code itself polls for its banner. This
note records what we measured about it (2026-07-08) and why the poller is
shaped the way it is, so nobody has to re-run the experiments.

## Request

```
GET /api/oauth/usage
Authorization: Bearer <oauth access token>   # user:profile scope
anthropic-beta: oauth-2025-04-20
User-Agent: pacer/1.0 (+https://github.com/ericandrechek/pacer)
Accept: application/json
```

Response is `application/json`, `cf-cache-status: DYNAMIC` (computed at
origin per request), carrying `anthropic-organization-id` — the account
the token belongs to. Body includes `five_hour` / `seven_day`
(`utilization` 0–100, `resets_at`), plus a richer `limits[]` array with
per-model **scoped** windows, `severity`, and `is_active` that we don't
yet surface (a future enhancement).

## What we measured

Two experiments (a 20s two-token sampler, then a rate-respecting 90s
round-robin over 4 Desktop tokens):

1. **The value is computed live, not bucketed to 5 minutes.** Utilization
   steps landed *mid-bucket* (e.g. 13:47 and 13:56), not only on `:00`/`:05`
   wall-clock marks, and `resets_at` varies by microseconds per request.
   So polling more often genuinely yields fresher numbers.
2. **…but resolution is integer percent.** At moderate burn the value only
   changes about once every 15–25 min, so extra freshness mostly matters
   during heavy bursts.
3. **Rate limit ≈ 1 request / 5 min / token, and it bites.** At 3 req/min
   the Claude Code token 429'd after 28 requests (~9.5 min); a Desktop
   token after 16 (~5.5 min). Once throttled, recovery was ~1 success per
   5 min, and a single ~28-request burst kept a token throttled for **~35
   minutes**. There are **no rate-limit headers**; 429s carry only
   `Retry-After: 0` (present but useless).
4. **Multiple tokens are independent budgets for the same data.** An
   account often has several tokens (Claude Code + Claude Desktop). They
   return **identical** utilization (same account) but each has its own
   per-token budget — 4 Desktop tokens round-robined at 90s ran clean
   indefinitely.

### The consequence

Because the data is *live* but each token is capped at ~1 poll / 5 min,
spreading polls across N same-account tokens gives a genuinely finer
**effective** cadence (5 min ÷ N) at a sustainable per-token rate. That's
the lever the poller pulls.

## Design (`OAuthPoller` + `OAuthPollScheduler`)

- **Lanes.** One lane per discovered token (`OAuthClient.candidateCredentials()`
  — Claude Code keychain always, opted-in Desktop behind the
  `DesktopReadGate` so it isn't re-read/re-prompted).
- **Scheduler** (`OAuthPollScheduler`, pure/unit-tested) spreads polls:
  - **Per-token invariant:** no lane polled more than once per
    `perTokenMinInterval` (300s) — the hard rail that keeps every lane off
    the ~30-min throttle.
  - **Active** (recent Claude usage): the fastest *even* cadence the
    lanes sustain — `max(activeInterval floor 60s, perTokenMin/lanes)`.
    So 5 tokens → ~1 min, 2 → ~2.5 min, 1 → 5 min.
  - **Idle:** relax to `idleInterval` (600s).
  - **Non-active accounts** (`OAuthPollScheduler.decideSweep`): every lane at the per-token floor, the account's polls kept `perTokenMin / lanes in rotation` apart, so n tokens give a reading every 5/n minutes rather than n readings at once (#350).
  - **Poll-on-wake:** the `ScanCoordinator` calls `notifyActivity()` when
    fresh usage lands, waking the loop to re-evaluate (still bounded by the
    per-token floor, so a nudge can never over-poll).
- **Same-account guard.** The first successful poll sets the pool's primary
  org (`anthropic-organization-id`); a lane resolving to a different org is
  marked *foreign* — never selected, never persisted — so interleaving can
  never mix two accounts into one timeline.
- **Per-lane cooldown.** A 429/transport/5xx cools *that lane* (exponential,
  capped); other lanes keep the timeline fresh. There's no `Retry-After` to
  honor, so cooldown is our own schedule.

With one token this degrades cleanly to single-lane activity-gating. Tuning
constants live in `OAuthPoller.Configuration` / `OAuthPollScheduler.Tuning`.

## What each reading stores

A poll writes one `RateLimitSample` per fixed window and one
`UsageLimitSample` per `limits[]` item, stamped with the account and one
`sampledAt`, in one save (`OAuthPoller.recordPoll`). They are kept forever:
past `liveWindowDays` they move to `AccountUsageArchive`, never deleted.

Each row also says which lane took it (`laneId`, #352): the token's 12-hex
fingerprint (`OAuthPoller.laneId`, the `TokenLaneMeta.id`), never the token.
It survives eviction to the archive and the fold back. That is what lets the
lane stagger (#350) and per-lane freshness be checked from the store after the
`[OAuthPoller]` log has rotated. It is nil on rows from before it was recorded
(never backfilled) and on readings lifted from the switcher's cache, which no
lane of Pacer's took.

In that same save goes one `LiveMeterOutcome` per window the live meter had a
value for (#352): what it showed the moment before the reading landed (built
on the previous reading, as the snapshot built it then), the fit that built it
(`fitDay`), the spend it counted, and what the lag and runaway guards made of
the moment. It is a record for measuring the meter, and nothing in the app
reads it. The poll measures it before the save, on the poller, with the
bounded reads the `[LiveMeter]` drift line used to make after it, so a reading
still costs one save and no read on the main actor.

## Sharing a token with another client

Pacer is not necessarily the only thing on this machine polling these
credentials. `cswap` polls the same tokens to decide when to switch accounts,
and because the budget is **per token**, two clients each politely keeping to
one request per five minutes add up to two — which is over, permanently.

Observed, 2026-09-08, on the account that was signed in: Pacer polled at
14:45:40 (fine), 14:50:52 (429) and 14:55:52 (429), while cswap sat at
`lastError: http-429` for fifty minutes and the reading on screen aged from 0.4
to 12.4 minutes. Neither client was misbehaving on its own. Together they were
double the budget, and every retry from either kept the throttle alive.

The arrangement, in `SwitcherUsageCache` + `OAuthPoller`:

- **Read, don't re-fetch.** cswap writes what it fetched to
  `~/.claude-swap-backup/cache/usage.json`, for every account it manages. A
  reading newer than Pacer's own is recorded as a sample (`source: cswap`), so
  the data arrives without spending any budget.
- **Count its requests, not just its answers.** `lastAttemptAt` moves on a 429;
  `fetchedAt` does not. Reading only the latter made a client retrying every few
  minutes look idle, and Pacer scheduled straight into it. The per-token
  interval now runs from whichever client asked last (`externalLastPollAt`).
- **Keep clear of its next one.** cswap publishes `nextPollAt`; Pacer will not
  poll so close in front of it that the pair breaches the same spacing. An
  *overdue* time counts as imminent — a client that is behind is a client that
  keeps failing, which is when it most needs the room.
- **But never yield forever** (`externalYieldMax`, 15 min). A client that asks
  constantly and never succeeds would otherwise pin a lane, and on an account
  with a single token that means no readings at all. One probe per fifteen
  minutes is well under budget.

Only the tokens cswap may poll with are affected: those a discovery found in
Claude Code's keychain entry or among the parked logins (cswap's own
`claude-swap` copies and the `Claude Code-credentials-<suffix>` items), judged by
the token whatever its lane's label (#494). Desktop tokens for the same account
are separate credentials with separate budgets and are left alone
(`sharesBudgetWithSwitcher`); an early version marked every lane of the account
and collapsed the multi-token stagger that makes the fast cadence possible.

## Limit resets (#594)

Anthropic gives some accounts "limit resets": a grant that refills a limit
now, at a time the owner picks. Pacer shows them in two ways, from two
sources, and neither needs anything stored in SwiftData.

**A reset that was used** comes from readings Pacer already stores. The meter
falls from a real level to about zero from one reading to the next, in the
middle of a cycle, with the window's reset time unchanged (`LimitResetUse`;
the reset time jitters between polls, so the cycle test is
`RateLimitCycle.contains`, never `==`). The pace chart draws a small ring on
the top of the fall, and that window's chip row says "limit reset used Tue 11
AM", for the current cycle. When another account fell within the hour,
Anthropic reset everyone and nobody used anything: the ring stays and the
chip does not. This ships on, for everyone: it is the readings.

Three things follow from the rule. The level before must be at least 10% and
the reading after at most 1%, so a reset that gives back only part of a limit
is not marked on that limit's chart. It is 1% and no looser because a plan
upgrade divides the meter without moving the reset time (100% on Pro is 5% on
Max 20×); the cost is a use missed when the first reading after it is already
at 2% or more. And the reading after the fall has to stay down, so a use shows
one poll late.

**How many are left** comes from the usage endpoint itself, asked the way
Claude Code 2.1.337 asks it:

```
GET /api/oauth/usage?cedar_ember=1&skip_spend=1
```

The answer carries a top-level `cedar_ember` object: `eligible`,
`ineligible_reason` (values include `surface` and `cli_version`), `grants[]`
and `cooldown_until`; each grant has `label`, `resets_total`, `resets_left`,
`ends_at`, `clears[]`, `type` (`session`, `weekly`, `full`),
`gives_back_weekly`, `usable_now` and `paused`. Those names are read from
Claude Code's bundle. **Whether the server answers this for Pacer's client is
not known**, which is why the read ships off (`LimitResetsProbe`):

```sh
defaults write com.ericandrechek.pacer oauth.limitResetsProbe -bool YES   # on
defaults delete com.ericandrechek.pacer oauth.limitResetsProbe            # off
```

The poller reads the switch on every pass, so neither needs a relaunch. On, it
makes one extra read per account at most every six hours, through a lane that
is ready by the scheduler's own rule, and writes one line per read to
`~/Library/Logs/Pacer/Pacer.err.log`:

```
[LimitResets] probe: HTTP 200; top-level keys: [...]; cedar_ember keys: [...]; grant keys: [...]; eligible=true reason=none; grants=2
```

Field names, enum words and counts only: never a date, a label or an id. How
to read it:

| The line says | It means |
| --- | --- |
| `cedar_ember keys: absent` | The server ignored the two query items for this client. |
| `eligible=false reason=surface` (or `cli_version`) | It answered, and will not serve this client. |
| `eligible=true … grants=N` | It answered with N grants; a status is kept and the header chip can show. |
| `HTTP 4xx/5xx` | Refused or failed. The next try is in six hours. |
| `probe: no HTTP answer` | Offline or timed out. The next try is in half an hour. |

What the read may never do is change the normal poll. That poll's URL is the
same. The read's outcome reaches no lane: no cooldown, no failure count, no 403
streak, and a 401 does not reject the token. The two share only the token's
budget, which the server counts per token whoever asks, so the lane the read
went through waits out its floor before its next poll
(`LaneState.auxiliaryRequestAt`), across a relaunch too. An account's reading
can therefore land one slot later, once per six hours, while the switch is on.

An answer with the object becomes a `LimitResetStatus`, parsed as Claude Code
parses it (no boolean `eligible`: no status; a grant without a whole
`resets_left`: dropped; a default for everything else). The latest per account
is kept in the app's own defaults (`LimitResetStatusStore`), not the store,
and reaches views through `LimitResetStatusBoard`, gated like every other
signal of something drawn. An account whose status holds a reset that can
still be used gets one chip in its header on the pace card, "2 limit resets",
with a line per kind on hover ("Weekly limit reset · 1 left · use by Thu 5
PM"). A status is shown for at most a day without being read again, an answer
without the object clears it, and one read before the account's newest used
reset is not shown, so turning the switch off leaves nothing stale. Nothing
about limit resets is sent in telemetry.

To look at all of it without waiting for either: `make render-live SCOPES=all
PAGES=pace,paceResets,resetMarks` (`LiveRenderMode`).

### Two one-shot triggers, in Debug builds only

`LimitResetTriggers` is compiled only under `#if DEBUG`. `make install` builds
Debug and a release builds Release, so a released Pacer has neither trigger and
no code that can use a limit reset. Both are defaults keys in the app's own
domain, removed as they are read:

```sh
# List one account's limit resets now (or every account's: all)
defaults write com.ericandrechek.pacer oauth.limitResetsProbeNow -string <account id>
# Use the grant that listing called <index>. This spends it and cannot be undone.
defaults write com.ericandrechek.pacer oauth.limitResetsRedeem -string <account id>:<index>
```

`<account id>` is the four characters Pacer's log names an account by (the
first or the last four of its id); a fragment that fits two accounts does
nothing.

**Probe now** reads the account through the probe path at its next free lane,
whatever `oauth.limitResetsProbe` says, and logs the answer and each grant:

```
[LimitResets] probe now: account 1a2b → HTTP 200; eligible=true reason=none cooldown_until=none; grants=1
[LimitResets] probe now: account 1a2b grant 0: type=weekly label="…" resets_left=1/1 ends_at=… usable_now=true paused=false gives_back_weekly=false
```

The account's own facts, in its owner's local log: never the token, the
organization's id, an email or a grant's id. "Next free lane" and not "this
instant" because a second request on a token inside its five-minute floor
risks the half-hour throttle.

**Redeem** sends the request Claude Code 2.1.337 sends when a reset is used:

```
POST https://api.anthropic.com/api/organizations/<organization id>/reset_rate_limits
Authorization: Bearer <OAuth access token>
anthropic-beta: oauth-2025-04-20
Content-Type: application/json

{"program":"cedar_ember","grant_id":"<the grant's id>","request_id":"<a random UUID>"}
```

and expects `{"result": "reset" | "already_used" | "not_limited" | "cooldown" |
"ineligible" | "unavailable", "reason", "resets_left", "cleared",
"weekly_resets_at"}`. Pacer sends it under its own User-Agent, as it does every
request; if the server serves only the CLI, the answer says so. The guards, in
the order they apply:

1. The key is removed first, and read back as gone, before anything else.
2. The account must have been listed by a probe-now in this launch, at most
   five minutes ago, and that listing must show the grant `usable_now` with at
   least one reset left, not paused, on an eligible account.
3. The request goes through the token that listed the grant.
4. One redemption per launch, for the whole process; the guard is taken
   before the request leaves.
5. Exactly one request. No outcome is retried: not a timeout, a 401 or a 5xx.

Whatever comes back, the log has one line, and the account's usage is then
polled and its limit resets read again, each at the next free lane:

```
[LimitResets] redeem: account 1a2b grant weekly → HTTP 200; keys [cleared, resets_left, result]; result=reset reason=none resets_left=0
```

A refusal by any guard is a line ending `; nothing sent`.
