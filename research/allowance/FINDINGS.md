# What a point of each window buys, and when it changed (#227, phase 1)

Research only. Nothing here changes what Pacer shows or does. Run 2026-12-04 on a copy of one Mac's store (four accounts, May–Dec 2026), read-only. The dollar and token figures, the per-day data and the charts are private (`research/private/allowance/`); this note keeps the ratios, dates and method.

**Scripts:** `scripts/meter.py` extracts the hourly meter rise and spend; `scripts/analyze.py` runs everything below.
```sh
cd research/allowance/scripts
ALLOWANCE_DATA=<dir with a store copy> uv run analyze.py
```
Accounts are labelled A, B, C… by first-seen order.

## Method
- **Meter rise:** per account, window and UTC hour, computed as `SpendMeterFitter.hourlyRise` does (ported to Python).
- **Spend:** per hour and model, from `AccountHourlyAggregate`. 97–100% of spend fell in watched hours.
- **Clean hours:** only hours where one model did ≥90% of the spend, for per-model figures.
- **The control:** the ratio of the weekly meter's rise to the 5-hour meter's rise over the same hours. It cancels prices and model mix, so a step in it is a change in one window's allowance relative to the other.

## Findings
**What a point buys** varies ±13–15% week to week within a period, and moved by −35% to +95% between periods. The Fable weekly cap is about half the week.

**Weekly ÷ 5-hour ratio:**

| Period | Ratio |
|---|---|
| May 7–13 | 0.253 (one account) |
| May 14–28 | 0.174 (one account) |
| Jun 2 – Sep 13 | 0.198–0.202 |
| Sep 14–22 | 0.237–0.241 |
| Sep 24 – Oct 29 | 0.263–0.273 (all four) |

**Step changes:**
- **Sep 14:** the ratio rose 20% on two accounts. That matches the announced ~17% weekly cut.
- **Sep 23–24:** another 11–13% rise, at the Opus 5.5 launch. An account created Sep 21 was already at the new level, so this is probably a second weekly cut of about 10%, not a model effect.
- **Jul 8:** Opus 4.8 bought 45–50% more per point on both meters with the ratio flat, which looks like the "+50% boost".
- **Oct 21 → Oct 30:** Opus 5.5's cost per weekly point rose 34% in two steps on every account, the second at Oct 30 (the Ultra change). After adjusting for token mix, a week has held about 25% more work since Nov 2.
- **Ruled out:** a Claude Code release around Oct 22 shifted the output share the opposite way, and no price-list change lines up with any step.

**Mid-cycle zeroings:** a meter dropped to 0 within a cycle 9 times, on all windows at once. 4 of them fell on model-launch days. A detector should record these as events, not rate changes.

## How small a change is detectable
**The ratio:** daily noise of about 3% at 25 points a day.
- A 10% step shows in about 4 active days, a 5% step in about 2 weeks.
- Replayed on this history, a CUSUM (k=0.5, h≈8) flags the Sep 14 cut on Sep 15–16.

**A single meter:** about 11% daily noise, with heavy tails. A 25% step takes about 10 active days, and a 10% step isn't caught within a month. Accounts without a 5-hour meter (Ultra, since Oct 31) only have this.

**Noise model:**
- ratio σ² ≈ 0.0002 + 0.49/pts²;
- one meter σ² ≈ 0.0063 + 3.26/pts².

Both give about one false alarm per 250 active days at the thresholds above.

## Proposed next step: a silent detector
**Shape:** log-only, no schema change, no UI.
- Daily, after the spend→meter fit, per account × window.
- It compares yesterday's rise with the rise predicted by the stored fit from 14 days earlier, plus the two-meter ratio where both meters exist, through a CUSUM.
- It skips thin days (under 3 points of rise, or >20% of spend on models the fit doesn't cover), and labels alarms `step` or `new_model`.

**Telemetry:** once a day, banded only: no rates, costs, tokens or exact percentages.
- `allowance.day`
- `allowance.ratio_day`
- `allowance.alarm`
- `allowance.early_reset`

Fleet-wide, a real allowance change appears as every account on one plan shifting on the same day. Which telemetry toggle carries it is the owner's call; the signals go in `docs/telemetry-plan.md` when it's built.
