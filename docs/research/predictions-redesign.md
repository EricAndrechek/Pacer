# Slope and acceleration against a person's own rhythm

*What was measured in June 2026 when Pacer 0.9's first projections were replaced, for whoever writes
forecasts in Rust. The Swift code is in git, up to 0.9.23; the plan that came before these results is
in this file's history.*

The idea was that projections went wrong because they carry on the *current slope*, and that the
second derivative (how fast the slope changes) would put that right.

## What came of it (2026-06-10)

**Key finding — the original premise was wrong.** Checked on one real
store (April to June 2026), the damped 2nd-derivative estimator
does **not** beat Pacer's naive displayed projections, and the acceleration
term actively *hurts* on this data:

- End-of-day: naive median error 20%; the estimator (any knob setting) 27–31%.
  Acceleration raised both error and the overshoot tail. Spend is
  session-based and tapers in the evening — no derivative knows the day ends.
- Monthly: a wash (~60% mid-month error either way; bursty weekday/weekend).
- 5-hour burn: only ~1 in 17 climbing windows ever hits 100% — rarely actionable.
- 7-day burn: the estimator beats the shipped 90-min-lookback linear
  (precision 25%→30%, ETA less-early), but mostly because 90 min is absurd
  for a weekly trajectory; a longer lookback gets most of it.

What **does** beat naive is the user's own empirical rhythm (how much of a day or a week has
usually gone by now), so that's what shipped for the displayed numbers:

| Piece | What shipped | PR |
|---|---|---|
| **Shared estimator** | `TrendEstimator` — recency-weighted slope + damped *and clamped* acceleration (a least-squares parabola's endpoint slope reverses on "ramp-then-flat", so slope comes from a linear fit; curvature is fed forward only as a bounded, saturating bend). Pure, 15 tests. | #46 |
| **7-day burn warning** | `BurnRate.projectRecencyWeighted` (estimator, weekly lookback, **acceleration off** — it didn't help and added false alarms) returns the same `Projection` shape so 5h+7d share one warning path. The shipped 5h **linear** path is unchanged. | #47 |
| **End-of-day projection** | `ActivityProfile` hour-of-day shape: scale spend-so-far by "you've usually done X% by now", blended with naive early in the day. p90 error 89%→68%. | #48 |
| **Monthly projection** | `ActivityProfile` day-of-week weights reshape the remaining-days projection. Mean error 59%→48%. | #48 |
