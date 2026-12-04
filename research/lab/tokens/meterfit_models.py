"""Token forecasters on the live meter's own conversion: points per API dollar
PER MODEL FAMILY, per account and window, refit daily on the previous 14 days
(`SpendMeterFit` in the app, #317). Everything else is `cost_models.py`'s
`tokc-*`, unchanged, so the difference between the two families is the fit
alone:

  tokm-rate-<H>-cal   now + recent converted burn × in-cycle calibration × remaining
  tokm-decay-<H>      the same burn fading with a time constant learned
                      walk-forward per account and half of the window

"now" is the live meter: the last reading plus the spend since it, converted.

The fit is the app's: non-negative least squares of each interval's rise on
what each family spent in it, no intercept, own account when it has 100
intervals in the 14 days (else every account's), and a weak fit (rise under
20 points or R² under 0.5) is not used. Where the fit is missing or weak, and
for a family that spent nothing in the 14 days, the conversion falls back to
`tokc`'s single pooled factor, so a case is never dropped for want of a fit.
No peeking: a day's fit uses intervals that ended before that day began.
"""
from __future__ import annotations

import sys
from pathlib import Path

import numpy as np
import pandas as pd
from scipy.optimize import nnls

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import lab  # noqa: E402
from meter_from_tokens import family, intervals  # noqa: E402

FAMILIES = ("fable", "opus", "sonnet", "haiku", "other")
TAUS_H = (0.5, 1, 2, 4, 8, 16, 48)
REFIT = 86400
WINDOW_DAYS = 14
MIN_OWN = 100
MIN_RISE, MIN_R2 = 20.0, 0.5


class Ledger:
    """Cumulative API-equivalent spend per account and family, for O(log n) range sums."""

    def __init__(self, tok: pd.DataFrame):
        self.t, self.cum = {}, {}
        col = tok["model"].map(lambda m: FAMILIES.index(family(m))).to_numpy()
        for a, idx in tok.sort_values("t").groupby("account").indices.items():
            g = tok.iloc[idx].sort_values("t")
            jj = col[g.index]
            c = np.zeros((len(g) + 1, len(FAMILIES)))
            np.add.at(c[1:], (np.arange(len(g)), jj), g["cost"].to_numpy())
            self.t[a], self.cum[a] = g["t"].to_numpy(), np.cumsum(c, axis=0)

    def spent(self, a: str, t0, t1) -> np.ndarray:
        """Spend per family over (t0, t1]; rows for array inputs."""
        t0, t1 = np.atleast_1d(np.asarray(t0, float)), np.atleast_1d(np.asarray(t1, float))
        if a not in self.t:
            return np.zeros((len(t1), len(FAMILIES)))
        tt, cc = self.t[a], self.cum[a]
        return cc[np.searchsorted(tt, t1, "right")] - cc[np.searchsorted(tt, t0, "right")]


def load_ledger() -> Ledger:
    tok = pd.read_parquet(lab.DATA / "tokens.parquet").reset_index(drop=True)
    # Pacer's own price per turn (build_tokens.py), not a catalog lookup.
    tok["cost"] = tok["pacer_cost"]
    return Ledger(tok)


def make_conversion(window: str, led: Ledger, strict: bool = False):
    """conversion(account, t) → points per $ per family on the day containing
    t, or None. `strict` is the live meter's rule: no value at all when the
    per-family fit is missing or weak. Otherwise (the forecasters) a weak fit
    falls back to the single pooled factor."""
    iv = intervals(window)
    X = np.zeros((len(iv), len(FAMILIES)))
    for a, g in iv.groupby("account"):
        X[g.index] = led.spent(a, g["t0"].to_numpy(), g["t1"].to_numpy())
    t1, rise, ac = iv["t1"].to_numpy(), iv["rise"].to_numpy(), iv["account"].to_numpy()
    tot = X.sum(axis=1)
    cache: dict = {}

    def conversion(a: str, t: float) -> np.ndarray | None:
        """Points per $ per family for account a on the day containing t."""
        key = (a, int(t // REFIT))
        if key in cache:
            return cache[key]
        hi = key[1] * REFIT
        win = (t1 <= hi) & (t1 > hi - WINDOW_DAYS * 86400)
        own = win & (ac == a)
        use = own if own.sum() >= MIN_OWN else win
        pooled = float(rise[use].sum() / tot[use].sum()) if tot[use].sum() > 1 else np.nan
        if not np.isfinite(pooled):
            cache[key] = None
            return None
        k = None if strict else np.full(len(FAMILIES), pooled)
        A, y = X[use], rise[use]
        if y.sum() >= MIN_RISE:
            coef, _ = nnls(A, y)
            ss = float(((y - y.mean()) ** 2).sum())
            r2 = 1 - float(((y - A @ coef) ** 2).sum()) / ss if ss > 0 else 0.0
            if r2 >= MIN_R2:
                spent_any = A.sum(axis=0) > 1
                k = np.where(spent_any, coef, pooled)
        cache[key] = k
        return k

    return conversion


def live_used(reading: float, converted: float) -> float:
    """Port of LiveMeterValue.shownPercent with no carry: the reading plus the
    converted spend since it, to a tenth, never a full point above the whole
    points it has moved (`percent + 0.9`)."""
    whole = reading + np.floor(converted)
    return float(min(max(round(reading + converted, 1), whole), whole + 0.9))


def main() -> None:
    led = load_ledger()
    c, s = lab.cases(), lab.samples()
    out: dict[str, list] = {}
    stats = {}
    for window in lab.WINDOWS:
        conversion = make_conversion(window, led)
        used_fit = fell_back = 0

        lookbacks = {"30m": 1800, "1h": 3600} if not lab.weekly(window) else {"6h": 6 * 3600, "1d": 86400}
        sw = s[s["window"] == window]
        reads = {a: gg["t"].to_numpy() for a, gg in sw.groupby("account")}
        g = c[c["window"] == window].sort_values("t_cut").reset_index(drop=True)
        rows = []
        for r in g.itertuples(index=False):
            k = conversion(r.account, r.t_cut)
            if k is None:
                continue
            used_fit += int(not np.allclose(k, k[0]))
            fell_back += int(np.allclose(k, k[0]))
            tt = reads[r.account]
            j = np.searchsorted(tt, r.t_cut, "right") - 1
            t_last = tt[j] if j >= 0 else r.cycle_start
            now = min(100.0, r.used_now + float(led.spent(r.account, t_last, r.t_cut)[0] @ k))
            conv = float(led.spent(r.account, r.cycle_start, t_last)[0] @ k)
            ratio = float(np.clip(r.used_now / conv, 0.25, 4.0)) if conv > 1 else 1.0
            remaining = r.resets_at - r.t_cut
            rec = {"case_id": r.case_id, "_acct": r.account, "_half": r.cut >= 0.5, "_reset": r.resets_at,
                   "_tcut": r.t_cut, "_truth": r.truth, "_used": r.used_now}
            for name, h in lookbacks.items():
                span = min(h, r.t_cut - r.cycle_start)
                burn = float(led.spent(r.account, r.t_cut - span, r.t_cut)[0] @ k) / span if span > 0 else 0.0
                rec[f"tokm-rate-{name}-cal"] = now + burn * ratio * remaining
                for tau_h in TAUS_H:
                    tau = tau_h * 3600
                    rec[f"_tau{tau_h}-{name}"] = now + burn * ratio * tau * (1 - np.exp(-remaining / tau))
            rows.append(rec)
        df = pd.DataFrame(rows)
        for name in lookbacks:
            cand = [f"_tau{t}-{name}" for t in TAUS_H]
            V = np.clip(df[cand].to_numpy(), df["_used"].to_numpy()[:, None], 100)
            E = np.abs(V - df["_truth"].to_numpy()[:, None])
            reset, tcut, acct, half = df["_reset"].to_numpy(), df["_tcut"].to_numpy(), df["_acct"].to_numpy(), df["_half"].to_numpy()
            pick = np.full(len(df), np.nan)
            for i in range(len(df)):
                m = (reset <= tcut[i]) & (acct == acct[i]) & (half == half[i])
                if m.sum() < 16:
                    m = (reset <= tcut[i]) & (half == half[i])
                if m.sum() < 16:
                    continue
                e = np.nanmean(E[m], axis=0) if lab.weekly(window) else np.nanmedian(E[m], axis=0)
                pick[i] = V[i, int(np.nanargmin(e))]
            df[f"tokm-decay-{name}"] = pick
        for col in [x for x in df.columns if x.startswith("tokm-")]:
            out.setdefault(col, []).append(df[["case_id", col]].rename(columns={col: "pred"}).dropna())
        stats[window] = (used_fit, fell_back)
    for name, parts in out.items():
        lab.write_preds(name, pd.concat(parts, ignore_index=True))
    for w, (u, f) in stats.items():
        print(f"{w}: per-family fit used on {u} cases, pooled fallback on {f}")


if __name__ == "__main__":
    main()
