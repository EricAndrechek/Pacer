# The live estimate: how full a limit is between readings

**Status: built**, in `crates/forecast` (`now`, the model) and `crates/pacer` (`live.rs`, the
thread that keeps it; `replay/live.rs`, `pacer forecast-replay --live`), as below, with the owner's
answers to the questions at the end. The replay at the end ran on a copy of a real store with the
prototype the design was made with; "The build, replayed" has the same on the code that ships.

0.9 had it (#318, the live meter): between two readings of a limit, the last reading plus what the
requests made since then have added. It showed `42.6%` where the provider last said `42%`, decimals
in the menu bar, a lighter tail on the menu's bars, `read 42% 3m ago` beside the number, and it could
alert. The [gate](gate.md) judged it (L5). This is the same thing in the core: worked out once, by
the daemon, for every screen and for `pacer`.

## What it is not

- **Never a reading.** It is not stored, not in `/v1/limits/readings`, not in the burn (B1 to B4),
  not in what the forecasts or the alerts learn from, and nothing that it said is ever read back as
  something that happened. A new reading replaces it at once.
- **Never under the reading** it is built on (0 after a reset), and never over 100.
- **Never a guess about other computers.** It adds only what this computer's requests cost. Use
  elsewhere shows when the next reading comes.

## What goes in

| | From | |
| --- | --- | --- |
| The level | the readings of the limit, as `gate::believe` has them, per account | with the source of each, as each source rounds in its own way |
| What was used since | the requests of that account, the counted copy of each (`used`), priced as every cost is, at the rate in effect when it was made, in its five parts | `<synthetic>` adds nothing; a limit of one model counts that model's requests (`Counts::Models`) |
| Whose | the account a request is linked to | a request linked to no account counts for none |

Requests that only telemetry knows of count like any other: they are in `request` with `used`.

**Rounding.** No source says more than whole points, and they do not round alike. An estimate is
built on the newest reading that `gate::believe` keeps and says what that reading's source will
read next, so it needs no rule for how a source rounds: its carry (below) is learnt in that
source's own terms. The gate goes on taking a source's `low_by` (a point for the plugin, the
statusline and `stream-json`; none for the usage endpoint) for how far the truth can be above it.

One measurement for whoever next looks at `low_by`. The research note found Claude Code's figure
a point under the endpoint's when the level is not whole, and left open whether the endpoint rounds
or rounds up. Of 431 times that the plugin and claude-swap (which reads the endpoint) read the week
within 30 s of each other on the replayed store, the plugin was a point under in 51% and level in
49%, never over. With the plugin flooring, rounding up would put the endpoint a point over nearly
every time, and rounding to the nearest about half the time, which is what was seen: then the truth
can be up to half a point above an endpoint reading. The plugin was reading for only a few days of
the copy, so the sample is small. The usage endpoint and claude-swap agreed 98–100% of the time on
every limit.

**Lag.** A reading tells of use from before the answer that carried it. Counting each request a few
seconds later or earlier changed nothing measurable (spend shifted 15 s: the same; 45 s: worse), so
nothing is shifted.

## The model

Per account and limit:

    estimate = level + carry + Σ rate_j × spent_j

- `spent_j` is what this account's requests cost since the reading, in column `j`, at the price
  list's rates. A column is a part of the spend: a family of models, a kind of token, or all of it.
- `rate_j` is points of the limit per dollar of that column, never negative, learned from earlier
  readings.
- `carry` is where inside its point the level sat at the reading, from 0 to just under 1.

### Rates

Three rules, each a non-negative least squares fit on **hours**: per hour, how far the limit rose
between readings of one window, under an hour apart, what was spent between them by column, and how
much of the hour was watched. The hours count half as much every 7 days, and none older than 70
days is looked at, so years of history cost nothing. The per-model and per-kind fits have a column
for the watched share of the hour as well: it takes up what rose while nothing was spent here, use
elsewhere, and is never added to an estimate.

| Rule | Columns |
| --- | --- |
| `per-model` | each family of models with at least 1% of the spend, the rest at the pooled rate. 0.9's rule |
| `per-kind` | cache reads, writes (input and both cache writes), output |
| `pooled` | all of it |

**Chosen by record, as the forecasts are.** Each reading is a free test: every rule's estimate just
before it is compared with it, in whole points. The rule whose recent misses are smallest is used,
for each limit of each account and source; a miss counts half as much 200 misses later, and only
readings with spend or a move before them count. Until 20 are known, `per-model`. No rule wins
everywhere: `per-kind` was best before October, 0.9's own and `pooled` in October, and the weights
the fit gave each kind of token, against their list prices, moved by a factor of two and more
between those periods and between accounts. So which rule fits is the record's to say, not this
page's (the replay, below, has the numbers).

A rule's hour is fitted once it is an hour old, so that late requests are in it; the replay fitted
once a day, at its start, so this can only be fresher. Until an account has 4 hours with a rise or
spend, 2 points of rise and $5 spent in its 70 days (0.9's bar), its rates are borrowed from
another account's same limit on the same plan, as 0.9 did for a new login (#613), and its basis is
`tier`; with nothing to borrow there is no estimate.

**Use elsewhere.** If local spend at the fitted rates explains less than half of what the limit
rose in the fitted hours, there is no estimate: the readings are the only thing that knows. On the
replayed store one account rose 93–100% in hours with nothing spent on this computer, and on the
busiest account local spend on one model explained only a third of that model's week in the
held-out month (use elsewhere, or a limit that counts more than its model: a record cannot tell
which). Their estimates stood down there. On the busiest account's other limits, 1–2% of the rise
came in hours with nothing spent here.

### Carry

0.9's rule, kept, for each source: each reading says where the level can be (0.9 took up to a
point above the reading, for every source, and the replay did the same); what was spent
between two readings, at half its points, moves that range on; where the range and the next reading
overlap, they narrow each other, else the range starts again at the reading. The carry is a quarter
of the way up the range. A reset, a fall, a gap of over an hour or a source that changes starts it
again. 0.9's quarter and half were tuned on the usage endpoint's readings; the plugin's are too
few yet to tune its own. Up to 15 minutes after a reading, the carry made the whole number exact on
the next reading 75% of the time on the held-out week against 69% without it, and 64% against 57%
on October's short window; the number is then above the next reading more often (4% against 1% on
the week, 10% against 5% on the short window), which is the side that is safe for the gate.

### Resets

When the reading's window has reset since, the estimate starts at 0 and adds what was spent after
the reset, for that one window. An estimate of the window that was read ends at its reset, so that
whoever waits for it to stop looks again then: one that ran on to an hour after its reading showed
the old window's number as the new one's when nothing came across the reset (the review of
2026-12-23). The app also shows an estimate past the reset only where it was made after it
(`liveAsOf`). After a window more there is no estimate. A window given back early
(`resetEarlyAt`) was read low, so the newest reading is already the low one, and the estimate starts
from it as from any other.

## When it stands down

Then there is no estimate, and every screen shows the reading.

| When | Why |
| --- | --- |
| The reading is more than an hour old | In the replay the estimate was still nearer than the reading at two hours, but its whole number was 2 points or more over the next reading in 5% of the busy moments on the week at an hour and 8% at two, and 12% and 18% on the short window. An hour old while this computer spends means nothing reads the limit any more. 0.9 had the same hour |
| No rates, or local spend explains less than half of the rise | above |
| Three readings in a row came 2 points or more under it | 0.9's runaway guard: requests counted for the wrong account, or rates that no longer fit. Until 24 more hours were fitted |
| Reading the requests is more than a minute behind | it would read low; `dataSource.ingestLagSeconds` of `/v1/snapshot` says it |
| The window reset more than one window ago | nothing tells where the open one began |

Not carried over from 0.9: the daily fitting job and its stored rows (`SpendMeterFit`) and the
record of what the meter showed before each reading (`LiveMeterOutcome`), which become state that
is worked out from the store again at start; and the guard for a reading that holds while spend says
it should have moved (`heldTick`), which the replay did without. A reading that has not caught up
only makes the estimate low, and the next one puts it right; if the record shows readings holding
often, it can come back.

## What it answers

### `/v1/snapshot`, `/v1/limits` and `pacer json`

Each window of `limits` gets the six fields the Mac app had, with the meanings they had there
([api](api.md) lists them as the app's), and some new ones. All are absent when there is no
estimate, so whoever reads none of them reads what they read before. `usedPercent` stays the
reading.

| Field | |
| --- | --- |
| `livePercentage` | The number to show. With `liveIsEstimate`, the estimate cut (never rounded up) to a tenth, so its whole part is `liveWholePercentage`, at most 100. Without, the reading, whole: nothing counted was spent since |
| `liveIsEstimate` | Whether it is an estimate rather than the reading |
| `liveWholePercentage` | The whole points the estimate has reached: what the gate and the alerts judge |
| `liveAsOf` | How far what was spent is in it: when the requests were taken in last, less how late they were read (`dataSource.ingestLagSeconds`), as the app had it. The gate's L5 pads from it. Before the review of 2026-12-23 it was when the answer was made, which made an estimate on spend not taken in yet look new |
| `liveAddedPoints` | `liveWholePercentage` less the reading, or less 0 after a reset |
| `liveBasis` | `own` (this account's rates, on 24 hours with a rise or spend or more), `young` (on fewer), `tier` (borrowed). 0.9's `early`, a fit made in the middle of a day, has no counterpart, as every hour is fitted. There can be new ones; the gate takes any other word as not `own` |
| `liveUntil` | New: when it stops on its own, with nothing new: an hour after its reading, or the reset of the window that was read, whichever comes first; once that window has reset, the end of the new one |
| `liveRule` | New: the rule the record chose, `per-model`, `per-kind` or `pooled`. There can be new ones |
| `liveLowPercent`, `liveHighPercent` | New: where the next reading will likely be: `liveWholePercentage` plus the tenth and the ninetieth of this limit's own last 200 misses at this age of a reading, in whole points. Absent until 40 are known |

`/metrics` gets the six `pacer_rate_limit_live_…` gauges the app had, with the same meanings, and
`pacer report` gives the estimate with the word `est` and the reading beside it, as 0.9's did.

**When it says that something changed.** An estimate moves with every request. The topic `limits`
of `/v1/changes` comes at once when an estimate starts or stops, reaches a new whole point, or a
reading replaces it; when only the tenth moved, at most every 15 s (0.9's pace for its screens).

### The widgets' file

`windows[]` gets `livePercentage`, `liveIsEstimate` and `liveUntil`, as in the API, and a widget
says `read 42%` beside the estimate from `usedPercent`, as 0.9's did. The file is written at most
every 15 s, so a widget draws the reading once `liveUntil` has passed, as it draws a window whose
`resetsAt` has passed as empty: no file is written only because an estimate stopped.

### The menu bar label

Per window it shows: `livePercentage` when there is one, else `usedPercent`; with a decimal when
`liveIsEstimate`. The colour is the band of the number shown. Its tooltip needs `usedPercent` and
`sampledAt`. It redraws on `limits` and at `liveUntil`, and never otherwise.

## How the app shows it

0.9's look, from the fields above, worked out nowhere in the app:

- **The decimal is the mark.** Readings are whole, so `42.6%` can only be Pacer's. Every digit is
  set alike, and an estimate keeps its decimal on a whole number (`43.0%`). Not `≈`, which says a
  forecast, nor `~`, which reads the same.
- **Pace card:** the estimate as the big number, and under it `estimate · Anthropic read 42% 3m
  ago`. At 100% the reading.
- **Menu:** each bar solid to the reading and a lighter tail of the same colour to the estimate;
  `read 42%` beside the number.
- **Menu bar:** `5h 42.6%`; the tooltip `5h: 42.6% (read 42% 3m ago)`.
- **The range, one step in:** the pace card's hover is 0.9's, `read 42% 3m ago · estimate
  42.6%`, and adds `likely 42–44%` from `liveLowPercent` and `liveHighPercent` when they are not
  the same point; so do its details. Never on the card, the menu bar or a widget.

## Alerts

Threshold alerts may come from estimates, as in 0.9, where someone asks for it: a new setting
`alert.estimates` (`{"on":true}`, everywhere, off where nothing was said), which the import takes
from 0.9's "Readings and live estimates" (today it is left out as `estimate_alerts`). Then:

- Only `alert.limit`'s thresholds, judged on `liveWholePercentage`, once per threshold and window
  as for readings: a line crossed by an estimate and then by the reading is said once. The notice
  says that it is an estimate.
- Never a reset, an early reset or anything else: those wait for readings.
- What estimates crossed is kept apart from what readings crossed, so an estimate that the next
  reading puts lower never looks like a window that fell.
- An estimate that turns out wrong does not keep the line from the readings: a line an estimate
  told of and no reading reached is doubted once the estimate stands down (for a reason of its
  own, not only because the live thread has not caught up yet) or a reading comes in 2 points or
  more under it. A reading that reaches a doubted line is told of, once; an estimate never tells of
  it again in that window. So a line is told of at most twice in a window: once by an estimate,
  and once by the reading that came to it after the estimate was shown wrong.
- Not while it stands down, and not on a `tier` basis.

## The gate

L5 as [the gate](gate.md) has it, and O1's estimates, on `liveWholePercentage`, `liveBasis` and
`liveAsOf`, on a reading at most 900 s old; the 15 cases of `testdata/gate/live.json` that need
only `live` then run, and L6 has the forecast's slope once that is there. The replay below checks
L5's padding on the new estimate: it held under 40%/h and from 60%/h, and was a point short from
40 to 60%/h, 95 times in 100 (3 points against 2, on 439 moments of October's short window). That
is a question for the owner, below.

## What it costs

- **Each request** that is taken in adds its five parts to its account's running sums, by column,
  and goes into a ring of the last two hours: some ten additions. The busiest account had 8,696
  requests in its busiest two hours: half a megabyte.
- **Each reading** closes a pair into the open hour, scores the three rules' estimates just before
  it, and moves the carry: some fifty operations. Readings came at most 21 a minute on the replayed
  store, all limits of all accounts together.
- **Each hour** of each account and limit folds into the weighted sums and the three rules are
  fitted again: least squares of at most six columns, microseconds.
- **Each answer** is a sum of at most six products per window: `/v1/limits` costs what it did.
- **Memory:** some 10 kB for each account and limit (the sums, 200 misses for each of four ages of
  a reading for the range), and the ring.
- **Years of history are never walked.** At start, the last 70 days are read once on a thread of
  their own, like the forecasts' history; until then there is no estimate. On the replayed store
  that is 335,819 readings and 1,082,363 requests of all accounts; a Python prototype replayed all
  eight months, and scored 2.1 million moments, in under 20 s on one core.
- **Nothing is stored.** The state is worked out from facts and can be thrown away.

## Where it lives

A pure module in `crates/forecast` (`now`): priced requests and believed readings go in, the state
above is kept, and an estimate comes out for an instant. No clock, no store. `pacer_ports::Forecasts`
gets a method for it beside `at_reset`, answered by `crates/pacer/src/foresight.rs` from the store's
changes, as the forecasts are. `cargo xtask check` needs no new edge.

## The replay

On a copy of the owner's store of 2026-12-23: 601,919 readings of three limits (the short window,
the week, the week of one model) of six accounts from three sources, since May; 1,754,843 counted
requests.
The prototype is not in the product.

**How.** A reading is taken as the last one, and it is pretended that nothing came after it for a
while (1 to 120 minutes): the estimate then is scored against the first real reading of the same
source and window that came at that age (within a fifth more and a minute). Moments are every five
minutes. Rates and the record use only what came before each moment. Scores are in whole points:
the estimate's whole number against that reading, beside the last reading itself. Only moments when
something was spent here since, or the reading moved, are counted: when neither, both are right.

**Held out.** The settings were 0.9's, or chosen on readings before 2026-10-01 (a half-life of 3, 7
or 14 days did the same; no lag did best). The last 30 days (from 2026-11-23) were held out. Most
accounts lost their short window on 2026-10-31, so the last 30 days of short-window history,
October, are a second hold-out; 0.9's carry was chosen on a stretch that overlaps it.

Mean miss in points, and how often exactly right:

| Since the reading | Week: reading | Week: estimate | One model's week: reading | estimate | Short window, October: reading | estimate |
| --- | --- | --- | --- | --- | --- | --- |
| 1 min | 0.23, 85% | 0.22, 86% | 0.90, 37% | 0.87, 40% | 0.35, 71% | 0.20, 81% |
| 2 min | 0.29, 75% | 0.22, 81% | 0.59, 54% | 0.56, 57% | 0.72, 50% | 0.28, 74% |
| 5 min | 0.46, 64% | 0.26, 77% | 0.75, 51% | 0.68, 56% | 1.10, 40% | 0.36, 67% |
| 10 min | 0.79, 52% | 0.33, 75% | 1.12, 43% | 0.97, 53% | 2.16, 28% | 0.48, 63% |
| 15 min | 1.13, 43% | 0.39, 71% | 1.26, 40% | 1.05, 54% | 3.10, 22% | 0.62, 56% |
| 30 min | 1.92, 34% | 0.58, 67% | 1.67, 33% | 1.37, 50% | 5.26, 18% | 0.92, 48% |
| 60 min | 3.32, 27% | 0.92, 59% | 2.23, 28% | 1.79, 49% | 8.71, 15% | 1.36, 42% |
| 120 min | 5.70, 20% | 1.46, 50% | 2.88, 23% | 2.25, 49% | 14.20, 10% | 2.06, 35% |
| moments at 15 min | 7,899 | | 768 | | 4,276 | |

The short window of the held-out month is mostly the account used elsewhere, where the
estimate stood down: 5.06 against 4.79 at 15 minutes (738 moments). On the other account with a
short window that month it was 2.52 against 1.91 (330 moments). The one model's week gains
little because the estimate stood down on the busiest account for most of the month (above).

At the real pace of the readings, mostly a minute apart, the gain is smaller, as there is less
to add: on the held-out week 0.33 against 0.21 between readings 2 to 5 minutes apart, and on
October's short window 1.21 against 0.45 (2 to 5 minutes) and 2.25 against 0.47 (10 to 15).

**Choosing the rule.** Mean miss in points. `per-model` is 0.9's columns with the 7-day weights;
0.9 is its own rule, on 14 days and with its bar for a strong fit:

| | Moments | Reading | `pooled` | `per-model` | 0.9 | `per-kind` | Chosen |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Short window before October, at 1, 5 and 15 min | 27,918 | 1.56 | 0.74 | 0.72 | 0.74 | 0.62 | 0.60 |
| Short window, October, at 15 min | 4,276 | 3.10 | 0.64 | 0.68 | 0.62 | 0.68 | 0.62 |
| The week, held out, at 15 min | 7,899 | 1.13 | 0.41 | 0.43 | 0.43 | 0.41 | 0.39 |
| One model's week, held out, at 15 min | 768 | 1.26 | 1.10 | 1.04 | 1.18 | 1.09 | 1.06 |

Most of the gain is having an estimate at all. The chosen rule was never worse than 0.9's on these,
and up to 0.14 better.

**The range.** The tenth and ninetieth of each limit's own last 200 misses at that age, in whole
points, held the next reading 91–97% of the time on the held-out week and 87–93% on October's
short window, from 2 to 60 minutes after a reading: whole points make it wider than four in five.
It was a point wide at the median on the week, and 1 to 4 on the short window. A band that holds
four times in five needs more than whole misses; that is for the build.

The gate, on estimates only and readings at most 15 minutes old: how far the next reading was over
the estimate, 95 times in 100, by the burn (October's short window):

| Burn | Moments | Estimate | Reading alone | L5 pads |
| --- | --- | --- | --- | --- |
| under 20%/h | 11,003 | 1 | 6 | 1 |
| 20–40%/h | 1,665 | 2 | 9 | 2 |
| 40–60%/h | 439 | 3 | 14 | 2 |
| 60%/h and more | 39 | 6 | 17 | 4 minutes of burn: 4 at 60%/h |

On the held-out week it was 1 in both bands with enough moments (under 20 and 20–40%/h).

## The build, replayed

`pacer forecast-replay --live` on the same copy of the store (602,051 readings, 1,758,928 counted
requests, 133 s on one core): the code that ships, not the prototype. A limit that ended before
the last 30 days is scored on its own last 30, in a column of its own. Mean miss in points, and how
often exactly right:

| Since the reading | Week: reading | estimate | One model's week: reading | estimate | Short window, October: reading | estimate |
| --- | --- | --- | --- | --- | --- | --- |
| 1 min | 0.16, 85% | 0.15, 85% | 0.83, 21% | 0.79, 25% | 0.41, 66% | 0.29, 73% |
| 2 min | 0.28, 74% | 0.24, 76% | 0.56, 53% | 0.54, 55% | 0.72, 51% | 0.39, 65% |
| 5 min | 0.43, 64% | 0.27, 74% | 0.74, 51% | 0.67, 57% | 1.14, 39% | 0.40, 65% |
| 10 min | 0.80, 54% | 0.38, 71% | 1.18, 41% | 0.99, 54% | 2.10, 29% | 0.58, 59% |
| 15 min | 1.17, 43% | 0.47, 67% | 1.32, 38% | 1.02, 58% | 3.16, 22% | 0.76, 52% |
| 30 min | 1.97, 35% | 0.69, 63% | 1.80, 31% | 1.38, 54% | 5.33, 18% | 1.05, 46% |
| 60 min | 3.37, 29% | 1.01, 58% | 2.37, 25% | 1.74, 53% | 9.01, 14% | 1.52, 41% |
| 120 min | 5.78, 22% | 1.55, 52% | 3.07, 21% | 2.24, 52% | 15.29, 9% | 2.21, 34% |
| moments at 15 min (stood down) | 8,260 (152) | | 756 (151) | | 5,303 (4) | |

The readings' columns are the prototype's to a few hundredths from 5 minutes on, and so is the one
model's week. On the week and October's short window the estimate is 0.06 to 0.15 points further
off from 10 minutes on (0.47 against 0.39 on the week at 15 minutes, 0.76 against 0.62 on
October's), because it is under the next reading more often: where it stood, at 15 minutes, 28% of
the week's moments (and over it 4%) and 38% of October's (over it 10%). Each rule alone is as low
(0.44 to 0.47 on the week, 0.77 to 0.81 on October), so it is in what they share, not in the record;
the prototype was not kept, and what differs is not found yet. Without the carry it would be 0.58
and 0.86.

The held-out month's short window is mostly the account used elsewhere: 461 moments at 15 minutes,
of which 211 stood down. Where it stood the estimate was under the next reading 82% of the time
(4.76 against 6.80 for the reading). How much of the rise local spend explains is taken over the
fitted hours, which count half as much every 7 days, so it stands down only days after the use
moved elsewhere.

**The range**, four in five, from 2 to 60 minutes after a reading, held the next reading 79–86% of
the time on the week, 76–84% on one model's week and 77–81% on October's short window, a fifth of a
point wide on the week at 15 minutes and a point on October's. On the account used elsewhere it held
62–75%, 7 points wide at 15 minutes.

**The gate**, by the burn the gate itself sees (the faster of B1 and B3; the prototype took the
climb of the last half hour), on estimates only and readings at most 15 minutes old: how far the
next reading was over the estimate, 95 times in 100.

| Burn | Week: moments | estimate | reading alone | October's short window: moments | estimate | reading alone | L5 pads |
| --- | --- | --- | --- | --- | --- | --- | --- |
| under 20%/h | 23,351 | 1 | 2 | 10,659 | 1 | 5 | 1 |
| 20–40%/h | 583 | 2 | 7 | 2,565 | 3 | 9 | 2 |
| 40–60%/h | 12 | 1 | 7 | 870 | 3 | 12 | 3 (2 before) |
| 60%/h and more | 2 | 1 | 6 | 287 | 5 | 17 | 4 minutes of burn: 4 at 60%/h, 5 from 61 |

The 3 points from 40%/h hold. From 20 to 40%/h the estimate that ships is a point short on
October's short window, where the prototype was not: question 10.

The rule the record chose, where the estimate stood: on the week `per-kind` 46%, `per-model` 27%,
`pooled` 27%; on October's short window 10%, 42% and 48%; on one model's week 52%, 48% and none.

## Open questions for the owner

Each with the answer this design takes until he says otherwise.

1. **Should the estimate come back everywhere 0.9 had it: the pace card, the menu bar label with
   its decimal, the menu's lighter tail and the widgets?** Yes, in 0.9's look, unchanged.
2. **Should alerts from estimates come back as they were: asked for, off until then, only for how
   full a limit is, never for a reset, with 0.9's choice carried over by the import?** Yes.
3. **Should the estimate stop an hour after its reading, as 0.9's did?** Yes. It is still nearer
   than the reading after that, but it comes in 2 points or more too high in 5% (the week) to 12%
   (the short window) of busy moments.
4. **When this computer's use explains less than half of how a limit rose, should Pacer show only
   the reading, with no estimate?** Yes. Its estimate would read low, which looks like room that is
   not there.
5. **Should the rates be chosen by record among three rules (per model, per kind of token, all
   together), as the forecasts are, instead of 0.9's per-model rule alone?** Yes. In the replay
   it was never worse and up to 0.14 points better.
6. **The gate's padding for an estimate was a point short from 40 to 60%/h in the replay: should
   L5 pad 3 points there instead of 2?** Yes, from 40%/h. It is one account's month, but the gate is
   a stop signal and a point more costs little. It changed four recorded cases, all of them from 40
   to 60%/h, and 0.9's `PaceRules.livePadding` with them.
7. **Should the core's API use the app's six `live…` names, with the meanings they had, and add
   `liveUntil`, `liveRule`, `liveLowPercent` and `liveHighPercent`?** Yes, so that 0.9's clients
   keep working.
8. **Should a new login borrow the rates of another account on the same plan until it has its
   own, as 0.9 did?** Yes, marked `tier`, padded a point more by the gate, and with no alerts from
   it.
9. **Should the range show only on hover and in the details, as `likely 42–44%`?** Yes, never on
   the card, the menu bar or a widget.

The owner took each answer above (2026-12-23). Two more came from the build:

10. **From 20 to 40%/h the estimate that ships was a point short of L5's 2, 95 times in 100, on
    October's short window (2,565 moments): should L5 pad 3 from 20%/h too?** Until the build's
    estimate is as near as the prototype's, yes: the reasoning of question 6. It changes the
    recorded cases from 20 to 40%/h.
11. **Should the share of a rise that local spend explains be taken over the last day as well as
    the fitted hours, so that an account whose use moved elsewhere stands down within hours?**
    Yes, after a replay of it; until then its estimate reads low there, which question 4 was
    meant to stop.
