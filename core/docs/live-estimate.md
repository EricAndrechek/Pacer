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
  something that happened. A new reading is what it is built on from then, at once: what was
  added to the reading before is gone ("Across a reading").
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
read next, so it needs no rule for how a source rounds: the record that picks its rule and the
misses that give its range are that source's own. The carry (below) is kept over every source, as
0.9 kept it. The gate goes on taking a source's `low_by` (a point for the plugin, the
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

0.9's rule: each reading says where the level can be, from it to a point above (a step above,
where a source says finer); what was spent since the reading before it, whoever said either, at
half its points, moves that range on; where the range and the next reading overlap, they narrow
each other, else the range starts again at the reading. The carry is a quarter of the way up the
range. A reset, a fall or a gap of over an hour starts it again.

One range for every source, as 0.9 kept it. The replay tried four ways (a range for each source,
one range started again where the source changes, 0.9's built again over the last hour, and this
one): all four landed within 0.02 points of each other in mean miss, and this one was the one in
which the next reading came within L5's 2 points of the estimate 95 times in 100 from 20 to 40%/h
on October's short window, where a range for each source needed 3 (the gate, below). 0.9's
quarter and half were tuned on the usage endpoint's readings; the plugin's are too few yet to tune
its own. At 15 minutes after a reading, where the estimate stood, the carry takes the mean miss
from 0.46 to 0.34 points on the held-out week and from 0.68 to 0.61 on October's short window; the
number is then above the next reading 5% and 14% of the time, under it 20% and 29%, and over is the
side that is safe for the gate.

### Resets

When the reading's window has reset since, the estimate starts at 0 and adds what was spent after
the reset, for that one window. An estimate of the window that was read ends at its reset, so that
whoever waits for it to stop looks again then: one that ran on to an hour after its reading showed
the old window's number as the new one's when nothing came across the reset (the review of
2026-12-23). The app also shows an estimate past the reset only where it was made after it
(`liveAsOf`). After a window more there is no estimate. A window given back early
(`resetEarlyAt`) was read low, so the newest reading is already the low one, and the estimate starts
from it as from any other.

### Across a reading

Until 2026-12-24 every reading took the estimate off the screens: each showed the whole reading,
and the estimate again with the next request, seconds later. A limit in use is read with every
answer of every session, so with some thirty sessions at work a screen went between the two six
times a minute for each limit of their account (nine to ten, looked at twice a second), showed an
estimate a quarter to a half of the time, and the number that it drew went back each time and
then forward again. Now it goes between them when the estimate starts, and no more.

Now an estimate goes on across a reading, where one stood when the reading came, something was
spent here in the hour before it, and the reading is of the same window (or of the one that the
estimate had already started again in) and under 100:

- **The sum is the new reading's**, as after any reading: its level, the carry as that reading
  moved it, and what was spent since. Its whole points, `liveWholePercentage`, are what the gate
  and the alerts judge, and the range is about them. None of those can tell that the estimate
  went on: the replay's numbers are the same to the last digit.
- **Where the reading agrees with it, what is shown does not go back under the estimate as the
  reading came.** A reading of `p`, said in steps of `step` (a point, where its source says no
  finer), agrees with an estimate that said `e` where `p − step/2 ≤ e < p + step`: `e` floors to
  `p`, or rounds to it. `livePercentage` is then the larger of the sum and what the estimate was
  as the reading came, held inside the reading's step (from `p` to just under `p + step`), cut to
  a tenth as ever. Once the sum has passed that, it is the sum alone, and the next reading holds
  what the estimate is as it comes: never what was shown, which can be what the reading before
  held, so no hold goes on from one reading to the next.
- **Where it says otherwise, it is the reading and its carry**, at once: what the estimate was
  with the first cent spent after that reading, and nothing of what was shown before.
- **`liveIsEstimate` stays true**, and `liveAddedPoints` is 0 until a whole point is added again.
- **It stops as any estimate does:** an hour after that reading (`liveUntil`), or at the reset.
  And with nothing spent here for an hour the next reading is the reading again: a computer that
  does nothing shows readings.

A reading that `/v1/limits` has and the meters have not taken yet (they do within the second) is
gone on from alike where it agrees; where it says otherwise there is no estimate until they have.

Why the hour of spend, and why a hold at all, on the 70 days of the owner's store (2026-12-24):
181,760 readings met an estimate, and 176,542 of them (97%) agreed with it. Of those, 1,209 came
with nothing spent here in the hour before: the estimate of a computer that had stopped, which
would have gone on from reading to reading for as long as another computer kept the limit read.
And at 86,651 of the 175,333 that it went on across (49%), the sum from the new reading was under
what was shown, by 1.6 tenths on average: without the rule the number would have stepped back at
every second reading, which is what a screen showed before, only smaller.

Why not what was shown (the owner's decision, 2026-12-24): the first build held that, and what was
shown carries the hold of the reading before. A hold then went on from reading to reading, and for
as long as the readings said the same point what was shown was the highest that the estimate had
reached since they came to it: 42.9 for hours, where the sum said 42.3. The number is never under
the reading, never at its next step, and never a peak that is past. Held at the estimate as the
reading came, it goes back where the sum went back, a reading later. That costs some redrawing:
side by side on the same store and the same sessions for 9.5 minutes, the number of each limit of
the account in use was drawn anew 4.7 times a minute, against 3.4 with the ratchet, as it stepped
back 16 times by a quarter of a point on average (at most 0.4), against 8; it went between the
estimate and the reading 0.11 times a minute with either. The ratchet's number was the higher a
tenth to a fifth of the time, by 0.1 to 0.2 on average and at most 0.6.

The guard for readings that come in under the estimate ("When it stands down") counts a reading
only against an estimate that had added something: one that only went on across a reading has
said nothing of its own yet.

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
| `livePercentage` | The number to show. With `liveIsEstimate`, the estimate cut (never rounded up) to a tenth, so its whole part is `liveWholePercentage`, at most 100; after a reading that agreed with it, never under what the estimate was as that reading came, until the next one ("Across a reading"). Without, the reading, whole |
| `liveIsEstimate` | Whether it is an estimate rather than the reading. It is the reading where nothing was spent since it and no estimate stood when it came, at 100, and where nothing was spent here in the hour before it |
| `liveWholePercentage` | The whole points the estimate has reached: what the gate and the alerts judge |
| `liveAsOf` | How far what was spent is in it: when the requests were taken in last, less how late they were read (`dataSource.ingestLagSeconds`), as the app had it. The gate's L5 pads from it. Before the review of 2026-12-23 it was when the answer was made, which made an estimate on spend not taken in yet look new |
| `liveAddedPoints` | `liveWholePercentage` less the reading, or less 0 after a reset. 0 with `liveIsEstimate` just after a reading that the estimate went on across |
| `liveBasis` | `own` (this account's rates, on 24 hours with a rise or spend or more), `young` (on fewer), `tier` (borrowed). 0.9's `early`, a fit made in the middle of a day, has no counterpart, as every hour is fitted. There can be new ones; the gate takes any other word as not `own` |
| `liveUntil` | New: when it stops on its own, with nothing new: an hour after its reading, or the reset of the window that was read, whichever comes first; once that window has reset, the end of the new one |
| `liveRule` | New: the rule the record chose, `per-model`, `per-kind` or `pooled`. There can be new ones |
| `liveLowPercent`, `liveHighPercent` | New: where the next reading will likely be: `liveWholePercentage` plus the tenth and the ninetieth of this limit's own last 200 misses at this age of a reading, in whole points. Absent until 40 are known |

`/metrics` gets the six `pacer_rate_limit_live_…` gauges the app had, with the same meanings, and
`pacer report` gives the estimate with the word `est` and the reading beside it, as 0.9's did.

**When it says that something changed.** An estimate moves with every request. The topic `limits`
of `/v1/changes` comes at once when an estimate starts or stops, reaches a new whole point, or a
reading moves it; when only the tenth moved, at most every 15 s (0.9's pace for its screens).

### The widgets' file

`windows[]` gets `livePercentage`, `liveIsEstimate` and `liveUntil`, as in the API. A widget shows
the estimate as a whole percent, rounded to the nearest as its readings are (`43%` of 42.6), since
the file is written again when a whole percent moves and not a tenth; it says `read 42%` beside it
from `usedPercent`, as 0.9's did, and shows only the reading where the two are the same number. The
app's own screens keep the decimal. The file is written at most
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
only `live` then run, and L6 has the forecast's slope once that is there. The replays below check
L5's padding: the prototype's found it a point short from 40 to 60%/h (3 points against 2, on 439
moments of October's short window), so it pads 3 there (question 6); the build's, with one carry
for every source, holds 2 from 20 to 40%/h (question 10).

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
- **Memory:** some 16 kB for each account and limit (the sums, 200 misses for each of four ages of
  a reading for the range), and the ring; and its fitted hours, at most 1,680 of them in 70 days,
  some 170 bytes each, which every copy of the meters shares. The thread keeps up to five copies
  beside the one that answers (below): each is the 16 kB and a pointer for every hour, 30 kB at
  most. With ten limits that is under 5 MB, under 3 MB of it the hours, and the daemon holds
  what it did before there were copies to go on from (a footprint of 52 MB against 53 MB five
  minutes into ten under some thirty sessions, and 44 MB against 42 MB at their end), as the copy
  that answers no longer has hours of its own. Until the review of 2026-12-24 the five could
  become more: where nothing changed for over an hour, the newest copy became the hour's and the
  hour's before it was kept as one further back, and only a copy made the oldest go. Bursts of
  work 70 minutes apart left 65 copies after three days, 2 hours apart 39, 3 hours apart 27, with
  only the 9 days to bound them.
- **Years of history are never walked.** At start, the last 70 days are read once on a thread of
  their own, like the forecasts' history; until then there is no estimate. On the replayed store
  that is 335,819 readings and 1,082,363 requests of all accounts; a Python prototype replayed all
  eight months, and scored 2.1 million moments, in under 20 s on one core.
- **All of it is read once per change that needs it, and never at a go.** Reading the 70 days is
  seconds of a core on a heavy user's store. The thread makes way for what the person works with
  (utility work on macOS, nice elsewhere), works in turns with the forecasts' threads and never
  beside them, 40 ms at a time with twice that of rest (`turns.rs`: a third of a core at most for
  all of them together), and after all was read it is not read again for nine times as long as
  that took; what is stored late or asked otherwise meanwhile goes on from what there is. What
  has it read again is only something stored of days ago, as the store says how far back each
  change reaches (`Reached`): a session saying whose it is, which every session does when it
  starts, reaches nothing unless requests or readings became another account's by it.
- **Each change reads only what came after the meters that it goes on from.** The thread keeps
  the meters as they were at several moments, each fed with all that was stored of before its
  moment and nothing else: of 5 minutes ago (taken on in steps of a minute), of an hour ago (in
  steps of a quarter of an hour), and up to three from before that, each several times as old as
  the next and none older than 9 days. The meters that answer are a copy of the newest that
  still holds, taken on to now. Nearly everything is stored of the last minutes, so a change
  reads the requests and readings of 5 to 6 minutes, or back to a reading said again that holds
  the newest copy back (below), an hour at most; something stored of 20 minutes ago reads an
  hour; of 3 hours ago, the hours since the copy before it, and not the 70 days. Before
  2026-12-24 there was one such copy, of an hour ago, and every change read the requests of 60 to
  75 minutes again: after the first read, 15 s of a core in nine minutes under some thirty
  sessions, most of what the daemon did, against 1 s now.
- **What a session says again goes to the copy that answers, and to none that is kept.** Nobody
  stores a reading that says the same as the one before, so it can be gone, or no longer the
  newest, the next time: a kept copy that took one would answer otherwise than one that read
  everything from the start. The newest kept copy is taken on only as far as the first of them
  that still counts and can keep an estimate going: one of the last hour, of a limit on which
  something was spent here in the hour before it. One that cannot is gone past, and the answer
  goes on from the reading that it said again, minutes before it with nothing spent between.
  Until the review of 2026-12-24 every one held the copy back, and the last that a session said
  of a limit is said again until somebody reads that limit again: after a switch to another
  account, that can be days, and every change read back to it, 54 minutes at 50 minutes after it.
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

`pacer forecast-replay --live` on a copy of the store of 2026-12-24 (603,650 readings, 1,779,824
counted requests, 75 s on one core): the code that ships, not the prototype. A limit that ended
before the last 30 days is scored on its own last 30, in a column of its own. Each estimate is
scored at its own moment, with what was spent by the time the reading that scores it came, as the
gate judges the estimate of the moment it looks; `--spend-at age`, what was spent by the age
scored, reads low by what was spent while that reading was still to come. Mean miss in points, and
how often exactly right:

| Since the reading | Week: reading | estimate | One model's week: reading | estimate | Short window, October: reading | estimate |
| --- | --- | --- | --- | --- | --- | --- |
| 1 min | 0.14, 86% | 0.12, 88% | 0.69, 35% | 0.65, 38% | 0.38, 68% | 0.23, 78% |
| 2 min | 0.26, 76% | 0.18, 82% | 0.43, 63% | 0.40, 66% | 0.66, 53% | 0.25, 77% |
| 5 min | 0.42, 65% | 0.23, 78% | 0.66, 55% | 0.57, 63% | 1.10, 40% | 0.34, 68% |
| 10 min | 0.83, 54% | 0.36, 77% | 1.01, 45% | 0.79, 60% | 2.13, 28% | 0.48, 63% |
| 15 min | 1.08, 45% | 0.35, 74% | 1.09, 41% | 0.76, 63% | 3.14, 22% | 0.61, 57% |
| 30 min | 1.90, 35% | 0.54, 71% | 1.48, 34% | 1.00, 60% | 5.37, 18% | 0.90, 47% |
| 60 min | 3.39, 26% | 0.88, 63% | 1.96, 27% | 1.27, 57% | 8.84, 15% | 1.30, 42% |
| 120 min | 5.82, 19% | 1.32, 56% | 2.56, 22% | 1.61, 57% | 14.37, 11% | 1.97, 35% |
| moments at 15 min (stood down) | 6,967 (106) | | 654 (90) | | 4,043 (1) | |

The estimate is now as near as the prototype's: 0.35 against 0.39 on the week at 15 minutes, 0.61
against 0.62 on October's short window. The gap that the first replay of the build had (0.47 and
0.76, on the store of 2026-12-23) was in how it scored, not in the estimate: it scored the newest
reading of every source, not only the one an estimate is built on (the week: 0.40 without that),
and took what was spent by the age (October: 0.75 so, 0.61 at the reading's own moment). The carry
was not it (above).

The last month's short windows are two. One is the account used elsewhere: 358 moments at 15
minutes, of which 160 stood down; where the estimate stood it was under the next reading 63% of the
time (3.91 against 6.71 for the reading), and all but 13% of it went by `young` rates. The other
ended on 2026-12-13 and stood down at 207 of 346 (2.26 against 2.42).

**The range**, four in five, from 2 to 60 minutes after a reading, held the next reading 82–89% of
the time on the week, 76–88% on one model's week and 78–86% on October's short window: whole points
make it hold more than four in five. It was a fifth of a point wide on the week at 15 minutes and a
point on October's. On the account used elsewhere it held 70–93%, 7 points wide at 15 minutes.

**The gate**, by the burn the gate itself sees (the faster of B1 and B3; the prototype took the
climb of the last half hour), on estimates only and readings at most 15 minutes old: how far the
next reading was over the estimate, 95 times in 100, with the same scored by the age beside it, and
how often it came more than L5's padding over:

| Burn | Week: moments | estimate | reading alone | October's short window: moments | estimate | by the age | reading alone | over L5's pad (by the age) | L5 pads |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| under 20%/h | 20,099 | 1 | 2 | 8,827 | 1 | 1 | 5 | 2.3% (4.4%) | 1 |
| 20–40%/h | 499 | 1 | 7 | 2,124 | 2 | 2 | 8 | 1.9% (4.8%) | 2 |
| 40–60%/h | 12 | 1 | 7 | 698 | 2 | 3 | 12 | 1.3% (3.3%) | 3 |
| 60%/h and more | 2 | 0 | 6 | 225 | 4 | 5 | 17 | | 4 minutes of burn: 4 at 60%/h, 5 from 61 |

On the account used elsewhere every estimate in this table went by `young` rates, which L5 pads a
point more: from 20 to 40%/h, 152 moments, 3 points (4 by the age), and more than its 3 points over
4.6% of the time (7.2% by the age). Account by account, October's short windows took 2 or 3 points
from 20 to 40%/h, 95 times in 100, by the age.

The rule the record chose, where the estimate stood: on the week `per-kind` 58%, `per-model` 11%,
`pooled` 30%; on October's short window 7%, 47% and 45%; on one model's week 62%, 38% and none.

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
    October's short window (2,565 moments): should L5 pad 3 from 20%/h too?** No. With one carry
    for every source and scored at its own moment, the next reading came within 2 points of the
    estimate 98 times in 100 there (2,124 moments; 95 in 100 scored by the age), and within 1 on the
    week ("The build, replayed"). L5 pads 2 from 20%/h and 3 from 40%/h, as question 6 left it.
11. **Should the share of a rise that local spend explains be taken over the last day as well as the
    fitted hours, so that an account whose use moved elsewhere stands down within hours?** No, after
    a replay of it (scored by the age). Over the last day as well, the account used elsewhere stood
    down at 230 of its 357 short-window moments at 15 minutes instead of 160, and at 161 of its 295
    week moments instead of 106, and two other accounts at 11 to 39 moments of their weeks and 14 of
    one's October; but no mean miss moved by more than 0.02 points (the last day alone cost 0.08 on
    one account's model week), and no moment from 20%/h stood down that had not: where this computer
    spends, its spend explains more than half of the last day's rise even on that account. Standing
    down shows the reading, which is further off still; what it changes is only that the gate pads
    the reading for its burn (L3). Where the estimate stands there, it goes by `young` rates, which
    L5 pads a point more (the gate, above). The switch was taken out of the replay and the product.

And two from the work on what it costs (2026-12-24). He took the first, without what it was built
with first; the second is not his yet:

12. **Should an estimate stay on the screens across a reading that agrees with it, for as long as
    this computer spent something in the hour before that reading?** Yes ("Across a reading"). 97
    in 100 of the readings that met an estimate in 70 days agreed with it, and each of them took it
    off every screen for some seconds. It was built showing no less than it showed before the
    reading, which made a ratchet: what was shown carried the hold of the reading before, and
    stayed at the highest the estimate had reached while the readings said that point. **No
    ratchet** (2026-12-24): what is shown is the estimate as the reading came, held inside the
    reading's point, and from the next reading on that one's; never under the reading, never at
    its next step, never a peak that is past.
13. **And across a reading that says otherwise, as the reading and its carry at once, where it was
    the whole reading until the next request?** Yes. It is the number that the next request showed
    in any case. Going on only across readings that agree, the week of the account in use still
    showed the bare reading 6% of the time and went between the two 0.7 times a minute; across
    every reading, never, on five minutes each beside the daemon of before on the same input. To
    go back to the first alone is one line of `Meter::read`.
