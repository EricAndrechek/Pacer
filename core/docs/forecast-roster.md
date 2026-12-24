# Pacer 0.9's forecast models in the core

Pacer 0.9 graded 36 ways of forecasting a limit: the seven curve fits of its engine and 29
models of its arena, some of them on one of six pretrained networks. The core
(`crates/forecast`) started with eight rules of its own. This page says which of 0.9's models
are in the core now, which are held, which are not coming, and why. Numbers are aggregates of
the owner's history, never of one account or window.

## In the core: the seven curve fits

Each is a rule, scored like the others at every moment of every window that is over, listed by
`/v1/limits/forecast/compare` under 0.9's name, and given a range of its own. None of them is
shown: `chosen by record` picks only among the rules in `CHOSEN_FROM`, and on the owner's
history none of the fits made that pick better (below).

| Rule | In 0.9 | What it says |
| --- | --- | --- |
| `linear-recent` | Straight line, recent stretch | A straight line through the most recent readings, extended to the reset. |
| `recent-rate` | Latest pace, held | The most recent rise, held at the same pace until the reset. |
| `recency-weighted` | Trend, weighted to recent | One straight line through the whole window, recent readings weighted most. |
| `saturating` | Slowing toward a ceiling | A curve that rises and flattens toward a ceiling it fits. |
| `diurnal-rate` | Your daily rhythm | The usual pace at each hour of each weekday, added up to the reset. |
| `damped-acceleration` | Trend with a fading speed-up | The weighted trend, plus a speed-up term that fades before the reset. |
| `kalman-trend` | Smoothed trend (Kalman filter) | A filter that tracks the level and pace through noisy readings. |

They are ported line for line from `BurnTrajectory.swift`, `TrendEstimator.swift` and
`DiurnalBurnModel.swift`, and shown the way 0.9 showed them: anchored at the level now, never
under it, never over the whole limit. 0.9's parity fixture (`testdata/forecast/0.9/`) checks
the six non-diurnal fits to 1e-9, and `fits/tests.rs` has 0.9's own test cases and worked
ones.

Where the core reads a window differently from 0.9:

- **Readings.** A window here keeps only the readings that changed its level. 0.9 fit on every
  poll, most of them a minute apart, so a poll every five minutes is put back between the
  changes, at the level then, but none in a stretch of more than 30 minutes that nobody read
  (0.9's `ReadingCoverage.maxGap`): 0.9 had no readings there either. A poll a minute came no
  closer to 0.9. `diurnal-rate` learns from the same polls, each counted as the minutes of
  0.9's it stands for. And a reading under the level by no more than its rounding (two points
  for a session's, one for a poll's, as the gate has it) is taken as the same level here and
  left out; 0.9 fit it.
- **After a fall.** A limit given back early starts again where the fall was believed (at
  once from a poll or far enough under, else ten minutes after the first lower reading: [the
  gate](gate.md), "A limit given back"), with no zero before it; 0.9 started at the last
  reading before the fall, at zero.
- **`diurnal-rate`** learns its shape from every reading of the windows over before the
  moment, as 0.9 did, and its prior (how often the account used anything at each hour) only
  from the days before it. 0.9's prior was of the same account too, but as of the day it
  graded: for most of these windows, of days after them as well.
- A rule with nothing to say at a moment (too few readings, too little of the window seen) is
  left out of its misses, its claims and the pick there, where 0.9 left it out of its record.

### Parity with 0.9

`tools/parity/forecast-0.9.py`, for the owner only, joins what the core's fits say at 0.9's
twelve cuts (`pacer forecast-replay --at-cuts`) with what 0.9 recorded of the same windows, and
scores both against the same ends. The bar: a median gap of half a point at most, and a mean
miss within 5% of 0.9's.

On the owner's history (2026-12-23): 8,257 moments of 725 windows that both scored. "Gap" is
between what the core and 0.9 said at the same moment; the misses are against the same ends,
which agree within half a point at 98 to 100% of moments.

| Fit | 5-hour: median gap | mean miss, core / 0.9 | Weekly | | Per-model weekly | |
| --- | --- | --- | --- | --- | --- | --- |
| `linear-recent` | 0.18 | 10.07 / 10.09 | 0.00 | 15.87 / 15.37 | 0.00 | **11.05 / 10.37** |
| `recent-rate` | 0.02 | 9.54 / 9.53 | 0.00 | 15.57 / 15.16 | 0.00 | **10.22 / 9.29** |
| `recency-weighted` | 0.21 | 10.51 / 10.52 | 0.00 | 15.95 / 15.57 | 0.03 | 11.35 / 10.88 |
| `saturating` | 0.04 | 9.87 / 9.92 | 0.00 | **14.19 / 13.21** | 0.01 | 6.13 / 6.02 |
| `diurnal-rate` | **1.13** | 11.20 / 10.80 | 0.08 | **12.17 / 10.91** | 0.31 | 6.82 / 7.05 |
| `damped-acceleration` | 0.24 | 9.83 / 9.72 | 0.00 | 16.17 / 15.70 | 0.04 | 11.05 / 10.70 |
| `kalman-trend` | 0.32 | 9.86 / 9.85 | 0.00 | 18.61 / 17.94 | 0.00 | **9.03 / 8.59** |

In bold, what misses the bar. Every median gap of the six fits but `diurnal-rate` is under a
third of a point, and 14 of their 18 mean misses are within 5% of 0.9's. The four that are
not are weekly, where the core misses 5 to 10% more: the gaps are a point on average, nine
moments in ten under three points, and they come from a few windows, at moments where both
saw the same level but not the same readings before it. Leaving out every reading but Pacer's
own polls made them larger, not smaller.

`diurnal-rate` meets the bar on per-model weekly limits. On 5-hour limits its mean miss is
within 5% of 0.9's but its median gap is 1.13 points, and on weekly limits it misses 12% more.
It used to learn from the polls put back between the changes as if each rise had taken no
time, from about a fifth of the pairs 0.9 had, and only from what came after a window's last
fall: the median gap on 5-hour limits was 2.74 and the per-model weekly bar was missed too.

Most of what is left is the prior. 0.9 graded 97% of its record of 5-hour `diurnal-rate` in
one backfill, on 2026-11-04, with a prior of every day up to then, days after the window
included; the core's is of the days before the moment, so that nothing that came after a
moment changes its answer.
Given 0.9's prior instead (in a build for this measurement only), it declines at 135 of the
5-hour moments 0.9 answered at instead of 635, the median gap there is 0.72, and on weekly
limits it misses 8% more. The core keeps its own.

## In the chooser

`chosen by record` picks among `CHOSEN_FROM`: `past + recent pace`, `past moments`,
`last eight`, `stays` and the average pace. Each fit was added to it on its own, and the
chooser's mean miss measured on `pacer forecast-replay --split 2026-11-20` (windows from
2026-10-25; "apart", those from 2026-11-20):

| Added | 5-hour | apart | Weekly | apart | Per-model weekly | apart |
| --- | --- | --- | --- | --- | --- | --- |
| none | 4.303 | 5.058 | 3.670 | 2.868 | 4.053 | 5.947 |
| `linear-recent` | 4.323 | 5.055 | 3.670 | 2.868 | 4.053 | 5.947 |
| `recent-rate` | 4.358 | 5.101 | 3.670 | 2.868 | 4.059 | 5.947 |
| `recency-weighted` | 4.327 | 5.058 | 3.670 | 2.868 | 4.053 | 5.947 |
| `saturating` | 4.307 | 5.102 | 3.670 | 2.868 | 4.072 | 5.955 |
| `diurnal-rate` | 4.309 | 5.111 | 3.670 | 2.868 | 4.055 | 5.949 |
| `damped-acceleration` | 4.320 | 5.057 | 3.670 | 2.868 | 4.290 | 5.947 |
| `kalman-trend` | 4.320 | 5.058 | 3.663 | 2.863 | 4.405 | 6.140 |

Each made it miss more on 5-hour limits, and none made it miss less by more than a hundredth
of a point anywhere, so none is in it. At 1,056 moments of 5-hour limits the fits on their
own missed 6.0 (`saturating`, at the 91% it answered at) to 9.8 points (`diurnal-rate`, at
77%), against the chooser's 4.3. On per-model weekly limits after 2026-11-20, `saturating`
(3.0) and `diurnal-rate` (1.7) missed less than the chooser's 5.9 at the moments they
answered at, about half of them, and the chooser could not make use of it. The record after
the core's `FROZEN` mark will say whether that holds.

## Held

From the measurement behind this work (2026-12-23), every model at 0.9's twelve cuts of the
same windows:

- **`g2-07-opus-limit`**, a block-bootstrap of the meter's own burn by time of day: next to be
  built. On per-model weekly limits it was 0.9's second best, and it is half of
  `g2-07-opus-pool`, the best.
- **Timestral 5M on the meter** and **`g2-07-opus-pool`**: after it. The network is in
  `crates/forecast-nets` now, held to PyTorch's numbers, and nothing runs it yet; its values
  will come in through `Foreign`, which the core has now and nothing fills yet.
- **`struct-timestral-209m`** (837 MB) and the spend-to-meter conversion it needs, with
  **`spend-decay-*`**: held until windows after the core's `FROZEN` mark show weekly misses the
  chooser leaves. What was spent is in the core now (`Spend`), per account, model family and
  quarter hour.
- **`ml-gbm-quantile`**: held, likely for good. It was behind the chooser on 5-hour and weekly
  limits, and it would be the largest port and the only one that trains.
- **`g2-08-fable-burst`** and **`-mix`**: held. Better than the chooser on 5-hour limits over
  September to December, worse after October 27.

## Not ported

- `g1-10-fable-analog` and `-mix`: `past moments` is the same idea, rewritten, and ahead.
- `calib-*`: they move only the range, which the core's conformal ranges already do.
- `naive-flat`: that is `stays`.
- `g1-05-opus-ens-meter-big`: never in 0.9's top ten on 5-hour limits.
- Timestral 28M and 123M, and the 123M children (`g1-08-opus-fm`, `g2-06-opus-fmgate2`,
  `g2-05-sonnet-final`): none beat the better of Timestral 5M and the chooser by more than 5%
  on any kind of limit, and the children were behind the chooser after October 27.
- Chronos-2 and TimesFM 2.5: they missed more than Timestral 5M at 25 to 45 times its size.
