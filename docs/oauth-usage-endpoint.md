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

The Rust core has the same rules in `core/crates/source-claude/src/logins/` and says where it
differs in `core/docs/online.md`.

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

A limit reset an account's owner spends is detected from the readings, never
asked for (`LimitResetUse`): the meter falls from at least 10% to at most 1%
from one reading to the next, mid-cycle, with the window's reset time unchanged
(the same cycle by `RateLimitCycle.contains`, never `==`) and the next reading
still down. The pace chart rings the top of the fall and that window says
"reset early Tue 11 AM". The chip does not say whose reset it was: Pacer can't
tell one the owner used from one Anthropic made, so a fall another account
shared gets the same ring and chip. The early-reset alert does use that: when
another account fell within the hour it was Anthropic resetting everyone, and
the alert says Anthropic reset limits. When another account was read
across the fall and did not move, the owner used a reset and no banner is
posted; when no account can tell (a single-account Mac), a plain "limit reset"
banner states the fall and names no cause. How many resets an account holds is not
readable. Claude Code reads that from this endpoint
(`?cedar_ember=1&skip_spend=1`), and to a client that is not one of
Anthropic's own the server answers `eligible=false reason=surface` (checked
2026-12-08); Pacer does not pose as one. The probe that established this is
parked on the branch `research/limit-resets-count`.
