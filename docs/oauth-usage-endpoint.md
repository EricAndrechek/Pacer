# How Anthropic's usage endpoint behaves

Pacer asks `GET https://api.anthropic.com/api/oauth/usage` how full an account's limits are. It is
the undocumented address that Claude Code itself asks. This is what was measured about it, so that
nobody has to do it again. How often Pacer asks, and what it does when it is refused, is in
[`core/docs/online.md`](../core/docs/online.md#how-often).

## The request

```
GET /api/oauth/usage
Authorization: Bearer <OAuth access token>   # with the scope user:profile
anthropic-beta: oauth-2025-04-20
Accept: application/json
```

The answer is JSON. The header `anthropic-organization-id` says whose login it was. The body has
`five_hour` and `seven_day` (`utilization` from 0 to 100, `resets_at`) and the list `limits[]`, which
also has the limits of single models.

## What was measured (2026-07-08)

With two logins asked every 20 seconds, then four in turn every 90 seconds:

1. **The value is worked out at each request,** not every five minutes. It changed at any time of the
   hour, and `resets_at` differs by microseconds from one request to the next.
2. **It is a whole percent.** With ordinary work it changes about every 15 to 25 minutes, so asking
   more often says more only while somebody works hard.
3. **Each login may ask about once in five minutes.** At three requests a minute one was refused (429)
   after 28 requests, another after 16. Then about one request in five minutes got through, and one
   burst of 28 kept a login blocked for **about 35 minutes**. No header says how much is left, and a
   429 says `Retry-After: 0`, which is of no use.
4. **Several logins of one account are asked separately** and all get the same numbers. Four of them
   in turn, every 90 seconds, were never refused.

## Sharing a login with another program

The five minutes are for the login, not for the program. claude-swap asks with the same logins to
decide when to switch. Two programs that each keep to one request in five minutes make two, and that
is too many for good. Seen on 2026-09-08: Pacer was refused twice in a row, claude-swap for fifty
minutes, and the percentage on the screen got twelve minutes old. So:

- **Read what the other one heard.** claude-swap writes it to `cache/usage.json`, for every account it
  has. That costs no request.
- **Count what it asked, not only what it was told.** `lastAttemptAt` moves with a refusal, `fetchedAt`
  does not. By the second one alone, a program that tries again every few minutes looks idle.
- **Stay clear of its next request** (`nextPollAt`). A time that has passed means any moment now: who
  is late is who is being refused.
- **But don't wait for ever.** One that asks all the time and gets no answer would keep the login for
  itself.

## A limit that was reset early (#594)

Claude Code can show how many resets an account has left to use. It asks this address for it
(`?cedar_ember=1&skip_spend=1`), and anybody who is not one of Anthropic's own programs is told
`eligible=false reason=surface` (checked 2026-12-08). Pacer does not pose as one, so it sees an early
reset only by the percentage that falls in the middle of a window. The test is on the branch
`research/limit-resets-count`.
