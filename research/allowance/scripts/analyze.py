"""Issue #227, phase 1: what 1% of each window buys over time, step changes,
noise, and how fast a silent detector could see a change.

    uv run analyze.py extract --store <copy of pacer.sqlite>   # once
    uv run analyze.py run [--tz America/New_York]

Reads and writes only under the data directory (default
research/private/allowance/data): real usage, never committed.
"""
from __future__ import annotations

import argparse
import json
import os
import pathlib

import numpy as np
import pandas as pd
from scipy.optimize import nnls

import meter

ROOT = pathlib.Path(__file__).resolve().parents[1]
DATA = pathlib.Path(os.environ.get("ALLOWANCE_DATA", ROOT / "private" / "allowance" / "data"))
WINDOWS = ["five_hour", "seven_day", "fable_weekly"]
rng = np.random.default_rng(227)

# Era boundaries used for the tables: the steps the segmentation finds plus
# model launches seen in the data. Each era is [start, next start).
ERAS = ["2026-05-01", "2026-05-14", "2026-06-01", "2026-07-08", "2026-07-27",
        "2026-09-14", "2026-09-23", "2026-10-26", "2026-11-02", "2026-12-31"]


def era_of(day: pd.Series) -> pd.Series:
    labels = [f"{a[5:]}..{b[5:]}" for a, b in zip(ERAS[:-1], ERAS[1:])]
    return pd.cut(pd.to_datetime(day), pd.to_datetime(ERAS), right=False, labels=labels)


def robust_sd(x) -> float:
    x = np.asarray(x, float); x = x[np.isfinite(x)]
    return float(1.4826 * np.median(np.abs(x - np.median(x)))) if len(x) else float("nan")


# ---------------------------------------------------------------- segmentation
def segment(y, w, min_len=3, pen_scale=3.0):
    """Optimal partition of a weighted series into constant-mean segments
    (exact DP), penalty pen_scale * sigma^2 * log n with sigma from the
    median absolute first difference."""
    n = len(y)
    w = w / w.mean()
    cw = np.concatenate([[0], np.cumsum(w)])
    cy = np.concatenate([[0], np.cumsum(w * y)])
    cy2 = np.concatenate([[0], np.cumsum(w * y * y)])
    d = np.diff(y)
    pen = pen_scale * (1.4826 * np.median(np.abs(d - np.median(d)))) ** 2 / 2 * np.log(max(n, 2))
    F = np.full(n + 1, np.inf); F[0] = -pen
    last = np.zeros(n + 1, int)
    for j in range(min_len, n + 1):
        for i in [0] + list(range(min_len, j - min_len + 1)):
            W = cw[j] - cw[i]
            c = cy2[j] - cy2[i] - (cy[j] - cy[i]) ** 2 / W
            v = F[i] + c + pen
            if v < F[j]:
                F[j], last[j] = v, i
    segs, j = [], n
    while j > 0:
        segs.append((last[j], j)); j = last[j]
    return sorted(segs)


def segments_table(df, ycol, wcol, label):
    df = df.sort_values("day").reset_index(drop=True)
    y, w = df[ycol].to_numpy(float), df[wcol].to_numpy(float)
    rows = []
    for i, j in segment(y, w):
        mu = np.sum(w[i:j] * y[i:j]) / w[i:j].sum()
        rows.append(dict(series=label, start=df.day[i], end=df.day[j - 1], days=j - i,
                         level=float(np.exp(mu)), res=y[i:j] - mu, vol=w[i:j]))
    return rows


# ---------------------------------------------------------------- noise + CUSUM
def fit_sigma(res, vol):
    """sigma^2 = a + c / vol^p (p = 1 or 2), on robust per-bin variances."""
    df = pd.DataFrame({"r": res, "v": vol})
    df["bin"] = pd.qcut(df.v, 6, duplicates="drop")
    b = df.groupby("bin", observed=True).agg(v=("v", "median"), s2=("r", lambda x: robust_sd(x) ** 2))
    best = None
    for p in (1, 2):
        X = np.column_stack([np.ones(len(b)), 1 / b.v.to_numpy() ** p])
        coef = np.maximum(np.linalg.lstsq(X, b.s2.to_numpy(), rcond=None)[0], 1e-6)
        err = float(np.sum((X @ coef - b.s2.to_numpy()) ** 2))
        if best is None or err < best[0]:
            best = (err, p, coef)
    _, p, (a, c) = best
    return (lambda v: np.sqrt(a + c / np.asarray(v, float) ** p)), dict(a=a, c=c, p=p)


def cusum_run(z_pool, sigma, step, h, k=0.5, n_base=21, n_mon=250):
    y = rng.choice(z_pool, n_base + n_mon) * sigma
    y[n_base:] += np.log(1 + step)
    base = y[:n_base].mean()
    sp = sn = 0.0
    for i in range(n_base, len(y)):
        z = (y[i] - base) / sigma
        sp, sn = max(0, sp + z - k), max(0, sn - z - k)
        if sp > h or sn > h:
            return i - n_base + 1
    return np.inf


def calibrate_h(z_pool, sigma, runs=500):
    """Threshold for about one false alarm per 250 active days."""
    lo, hi = 2.0, 30.0
    for _ in range(12):
        h = (lo + hi) / 2
        p = np.mean([np.isfinite(cusum_run(z_pool, sigma, 0.0, h)) for _ in range(runs)])
        lo, hi = (h, hi) if p > 0.63 else (lo, h)
    return (lo + hi) / 2


def cusum_replay(y, sig, h, k=0.5, n_base=7):
    """Online replay on a real series: baseline = mean of the first n_base
    points after the start or after each alarm."""
    alarms, sp, sn, base, start = [], 0.0, 0.0, None, 0
    for i in range(len(y)):
        if base is None:
            if i - start + 1 >= n_base:
                base = y[start:i + 1].mean()
            continue
        z = (y[i] - base) / sig[i]
        sp, sn = max(0, sp + z - k), max(0, sn - z - k)
        if sp > h or sn > h:
            alarms.append((i, "+" if sp > h else "-", float(np.exp(base))))
            sp = sn = 0.0; base = None; start = i
    return alarms


# ---------------------------------------------------------------- main
def build(tz):
    r = pd.read_parquet(DATA / "readings.parquet")
    s = meter.load_spend(DATA, tz)
    H = {w: meter.hourly_table(r, s, w, tz) for w in WINDOWS}
    for w, df in H.items():
        df.to_parquet(DATA / f"hourly_{w}.parquet")
    return r, s, H


def daily(H):
    rows = []
    for w, df in H.items():
        ms = meter.models_in(df)
        d = df.groupby(["acct", "day"])[ms + ["rise", "watched", "cost", "ref", "iet", "outp", "cr"]].sum().reset_index()
        d["win"] = w
        rows.append(d)
    return pd.concat(rows, ignore_index=True).fillna(0)


def main(tz):
    out = {}
    r, s, H = build(tz)
    D = daily(H)
    MODELS = [c for c in D.columns if c.startswith("claude-")]
    D["era"] = era_of(D.day)

    # coverage: share of spend that falls in watched hours of the 7-day meter
    obs = set(zip(H["seven_day"].acct, H["seven_day"].h))
    s["watched"] = [(a, h) in obs for a, h in zip(s.acct, s.h)]
    s["month"] = s.date.str[:7]
    cov = s.groupby(["acct", "month"]).apply(lambda g: g.cost[g.watched].sum() / g.cost.sum(), include_groups=False)
    out["coverage"] = cov.round(3).unstack().to_dict(orient="index")

    # ---- Q1: what one point buys, per window, account and era (all models pooled)
    pooled = D[D.cost > 0].groupby(["win", "acct", "era"], observed=True).agg(
        days=("day", "nunique"), rise=("rise", "sum"), cost=("cost", "sum"), ref=("ref", "sum"), iet=("iet", "sum")).reset_index()
    pooled["usd_per_pt"] = pooled.cost / pooled.rise
    pooled["ref_usd_per_pt"] = pooled.ref / pooled.rise
    pooled["Miet_per_pt"] = pooled.iet / 1e6 / pooled.rise
    pooled = pooled[pooled.rise >= 10]
    pooled.to_csv(DATA / "pooled_by_era.csv", index=False)

    # per model, hours where it is >=90% of the hour's spend, every account pooled
    rows = []
    for w, df in H.items():
        ms = meter.models_in(df)
        tok = s.pivot_table(index=["acct", "h"], columns="model", values="iet", aggfunc="sum", fill_value=0)
        outp = s.pivot_table(index=["acct", "h"], columns="model", values="outp", aggfunc="sum", fill_value=0)
        df = df.copy(); df["era"] = era_of(df.day)
        for m in ms:
            x = df[(df[m] >= 0.9 * df.cost) & (df.cost > 1)]
            for era, g in x.groupby("era", observed=True):
                if len(g) < 8 or g.rise.sum() <= 0:
                    continue
                key = list(zip(g.acct, g.h))
                rows.append(dict(win=w, model=m[7:], era=era, hours=len(g), accts=g.acct.nunique(),
                                 cost=g.cost.sum(), rise=g.rise.sum(),
                                 usd_per_pt=g.cost.sum() / g.rise.sum(),
                                 Miet_per_pt=tok.loc[key, m].sum() / 1e6 / g.rise.sum(),
                                 Mout_per_pt=outp.loc[key, m].sum() / 1e6 / g.rise.sum()))
    by_model = pd.DataFrame(rows)
    by_model.to_csv(DATA / "by_model_era.csv", index=False)

    # Opus 5.5 per account and week, 7-day meter (the late-October step)
    x = H["seven_day"]; x = x[(x["claude-opus-5-5"] >= 0.85 * x.cost) & (x.cost > 1)].copy()
    x["wk"] = pd.to_datetime(x.day).dt.to_period("W-SUN").dt.start_time.dt.strftime("%Y-%m-%d")
    o55 = x.groupby(["wk", "acct"]).agg(cost=("cost", "sum"), rise=("rise", "sum"), iet=("iet", "sum")).reset_index()
    o55["usd_per_pt"] = o55.cost / o55.rise
    o55["Miet_per_pt"] = o55.iet / 1e6 / o55.rise
    o55.to_csv(DATA / "opus55_weekly.csv", index=False)

    # token-mix adjustment: NNLS of daily rise on Opus 5.5 token categories over
    # a base period, then actual / predicted per week
    ad = x.groupby(["acct", "day"]).agg(rise=("rise", "sum"), cost=("cost", "sum")).reset_index()
    cat = s[s.model == "claude-opus-5-5"].copy()
    cat["day"] = pd.to_datetime(cat.h, unit="s", utc=True).dt.tz_convert(tz).dt.strftime("%Y-%m-%d")
    keep = set(zip(x.acct, x.h))
    cat = cat[[(a, h) in keep for a, h in zip(cat.acct, cat.h)]]
    cats = cat.groupby(["acct", "day"])[["cr", "cw5", "cw1", "outp", "inp"]].sum().reset_index()
    ad = ad.merge(cats, on=["acct", "day"])
    ad = ad[ad.rise >= 3]
    cols = ["cr", "cw5", "cw1", "outp"]
    base = ad[(ad.day >= "2026-09-23") & (ad.day < "2026-10-26")]
    coef, _ = nnls(base[cols].to_numpy() / 1e6, base.rise.to_numpy())
    ad["pred"] = (ad[cols].to_numpy() / 1e6) @ coef
    ad["wk"] = pd.to_datetime(ad.day).dt.to_period("W-SUN").dt.start_time.dt.strftime("%Y-%m-%d")
    mix = ad.groupby("wk").agg(rise=("rise", "sum"), pred=("pred", "sum"))
    mix["actual_over_pred"] = mix.rise / mix.pred
    out["opus55_token_weights_pts_per_Mtok"] = dict(zip(cols, coef.round(5)))
    out["opus55_mix_adjusted_weekly"] = mix.actual_over_pred.round(3).to_dict()

    # ---- Q2: steps. 7d/5h ratio per account-day (both meters watched)
    J = H["seven_day"][["acct", "h", "rise", "day"]].merge(H["five_hour"][["acct", "h", "rise"]], on=["acct", "h"], suffixes=("7", "5"))
    R = J.groupby(["acct", "day"]).agg(r7=("rise7", "sum"), r5=("rise5", "sum")).reset_index()
    R = R[(R.r5 >= 20) & (R.r7 > 0)]
    R["y"] = np.log(R.r7 / R.r5)
    R.to_parquet(DATA / "ratio_daily.parquet")
    seg_rows = []
    for a, g in R.groupby("acct"):
        seg_rows += segments_table(g, "y", "r7", f"ratio:{a}")
    # one-model days on the 7-day meter: log $ per point, per account and model
    one = []
    for m in ["claude-opus-4-8", "claude-opus-5", "claude-opus-5-5"]:
        d7 = D[(D.win == "seven_day") & (D.cost > 0) & (D.rise >= 3)]
        d7 = d7[d7[m] >= 0.85 * d7.cost].copy()
        d7["y"] = np.log(d7.cost / d7.rise)
        d7["model"] = m
        one.append(d7)
        if len(d7) >= 10:
            g = d7.groupby("day").agg(cost=("cost", "sum"), rise=("rise", "sum")).reset_index()
            g["y"] = np.log(g.cost / g.rise)
            seg_rows += segments_table(g, "y", "rise", f"7d $/pt {m[7:]} days, all accounts")
    one = pd.concat(one)
    for a, g in D[(D.win == "seven_day") & (D.ref > 0) & (D.rise >= 3)].groupby("acct"):
        g = g.copy(); g["y"] = np.log(g.ref / g.rise)
        seg_rows += segments_table(g, "y", "rise", f"7d ref$/pt:{a}")
    S = pd.DataFrame(seg_rows)
    S.drop(columns=["res", "vol"]).to_csv(DATA / "segments.csv", index=False)

    # within-cycle zeroing: same reset instant, meter falls by >= 2 points
    ev = []
    for (a, w), g in r.groupby(["acct", "win"]):
        g = g.sort_values(["at", "pct"])
        at, pct, rs = g["at"].to_numpy(), g.pct.to_numpy(), g.resets.to_numpy()
        for i in range(1, len(g)):
            if np.isnan(rs[i]) or np.isnan(rs[i - 1]) or abs(rs[i] - rs[i - 1]) >= meter.DUR[w] / 2:
                continue
            if pct[i] - pct[i - 1] <= -2 and at[i] - at[i - 1] < 7200:
                ev.append(dict(acct=a, win=w, at=pd.Timestamp(at[i], unit="s", tz="UTC").tz_convert(tz).strftime("%Y-%m-%d %H:%M"),
                               frm=pct[i - 1], to=pct[i]))
    pd.DataFrame(ev).sort_values("at").to_csv(DATA / "early_resets.csv", index=False)

    # ---- Q3: noise models, detection power, replay
    rr = S[S.series.str.startswith("ratio:")]
    res = np.concatenate(rr.res.to_list()); vol = np.concatenate(rr.vol.to_list())
    sig_r, par_r = fit_sigma(res, vol)
    z_r = res / sig_r(vol)
    one_res, one_vol = [], []
    for (a, m), g in one.groupby(["acct", "model"]):
        for row in segments_table(g, "y", "rise", "x"):
            one_res.append(row["res"]); one_vol.append(row["vol"])
    res1, vol1 = np.concatenate(one_res), np.concatenate(one_vol)
    sig_1, par_1 = fit_sigma(res1, vol1)
    z_1 = res1 / sig_1(vol1)
    out["noise"] = {
        "ratio_daily": dict(model=par_r, sd_at_10pts=float(sig_r(10)), sd_at_25pts=float(sig_r(25)), sd_at_50pts=float(sig_r(50)),
                            z_sd=float(np.std(z_r)), z_tail3=float(np.mean(np.abs(z_r) > 3))),
        "one_model_7d_daily": dict(model=par_1, sd_at_10pts=float(sig_1(10)), sd_at_25pts=float(sig_1(25)), sd_at_50pts=float(sig_1(50)),
                                   z_sd=float(np.std(z_1)), z_tail3=float(np.mean(np.abs(z_1) > 3))),
    }
    # weekly noise: sd of week-to-week log differences (same account, same top model)
    def wk_sd(df, num, den, min_den):
        df = df.copy(); df["wk"] = pd.to_datetime(df.day).dt.to_period("W-SUN")
        w = df.groupby(["acct", "wk"]).agg(a=(num, "sum"), b=(den, "sum")).reset_index()
        w = w[w.b >= min_den]
        diffs = []
        for _, g in w.sort_values("wk").groupby("acct"):
            v = np.log(g.a / g.b).to_numpy(); k = g.wk.astype("int64").to_numpy()
            diffs += list(np.diff(v)[np.diff(k) == 1])
        return robust_sd(diffs) / np.sqrt(2), len(diffs)
    one_w = one.copy(); one_w["acct"] = one_w.acct + one_w.model
    out["noise"]["ratio_weekly"] = wk_sd(R, "r7", "r5", 100)
    out["noise"]["one_model_7d_weekly"] = wk_sd(one_w, "cost", "rise", 25)
    out["noise"]["all_models_7d_weekly"] = wk_sd(D[(D.win == "seven_day") & (D.cost > 0)], "cost", "rise", 25)

    det = []
    for label, zp, sig, vols, steps in [
        ("ratio 7d/5h", z_r, sig_r, [10, 25], [0.05, 0.10, 0.17, 0.25]),
        ("7d $/pt, one model", z_1, sig_1, [10, 25, 50], [0.10, 0.17, 0.25, 0.35]),
    ]:
        for v in vols:
            h = calibrate_h(zp, float(sig(v)))
            for st in steps:
                d = np.array([cusum_run(zp, float(sig(v)), st, h) for _ in range(800)])
                det.append(dict(signal=label, pts_per_day=v, sigma=float(sig(v)), h=h, step=st,
                                within_7=float(np.mean(d <= 7)), within_14=float(np.mean(d <= 14)),
                                within_28=float(np.mean(d <= 28)), median_delay=float(np.median(d))))
    DET = pd.DataFrame(det)
    DET.to_csv(DATA / "detection.csv", index=False)

    # replay on the real series with the calibrated thresholds
    h_r = DET[DET.signal == "ratio 7d/5h"].h.median(); h_1 = DET[DET.signal != "ratio 7d/5h"].h.median()
    rep = []
    for a, g in R.sort_values("day").groupby("acct"):
        g = g.reset_index(drop=True)
        for i, sign, lvl in cusum_replay(g.y.to_numpy(), sig_r(g.r7.to_numpy()), h_r):
            rep.append(dict(series="ratio", acct=a, alarm=g.day[i], dir=sign, before=lvl,
                            after=float(np.exp(g.y[i:i + 5].mean()))))
    for (a, m), g in one[one.model == "claude-opus-5-5"].sort_values("day").groupby(["acct", "model"]):
        g = g.reset_index(drop=True)
        for i, sign, lvl in cusum_replay(g.y.to_numpy(), sig_1(g.rise.to_numpy()), h_1):
            rep.append(dict(series="7d $/pt opus-5-5", acct=a, alarm=g.day[i], dir=sign, before=lvl,
                            after=float(np.exp(g.y[i:i + 5].mean()))))
    pd.DataFrame(rep).to_csv(DATA / "replay.csv", index=False)

    (DATA / "results.json").write_text(json.dumps(out, indent=1, default=str))
    charts(R, S, o55, by_model)
    pd.set_option("display.width", 220); pd.set_option("display.max_rows", 500)
    print(S.drop(columns=["res", "vol"]).round(3).to_string())
    print(DET.round(2).to_string())
    print(pd.DataFrame(rep).round(3).to_string())
    print(json.dumps(out["noise"], indent=1, default=str))


def charts(R, S, o55, by_model):
    import matplotlib
    matplotlib.use("Agg")
    import matplotlib.pyplot as plt
    import matplotlib.dates as mdates
    COL = {"A": "#257de0", "B": "#f47230", "C": "#00b894", "D": "#f2a600"}
    INK, INK2, GRID = "#191919", "#666666", "#e6e6e6"
    EVENTS = [("2026-05-14", "weekly +50%\nvs 5h"), ("2026-07-27", "Opus 5"), ("2026-09-14", "weekly cut"),
              ("2026-09-23", "Opus 5.5"), ("2026-10-30", "Ultra, no 5h")]
    plt.rcParams.update({"font.size": 9, "axes.edgecolor": GRID, "axes.labelcolor": INK2,
                         "xtick.color": INK2, "ytick.color": INK2, "axes.titlecolor": INK})

    def style(ax):
        ax.grid(axis="y", color=GRID, lw=0.8); ax.set_axisbelow(True)
        for sp in ("top", "right"):
            ax.spines[sp].set_visible(False)
        ax.xaxis.set_major_locator(mdates.MonthLocator()); ax.xaxis.set_major_formatter(mdates.DateFormatter("%b"))

    def events(ax, ymax, since="2026-01-01"):
        prev = None
        for d, lab in EVENTS:
            if d < since:
                continue
            # stagger a label that would collide with the previous one
            y = ymax * (0.93 if prev and (pd.Timestamp(d) - pd.Timestamp(prev)).days < 14 else 1)
            ax.axvline(pd.Timestamp(d), color="#9c9c9c", lw=0.8, ls=(0, (3, 3)), zorder=0)
            ax.text(pd.Timestamp(d), y, " " + lab, color=INK2, fontsize=7.5, va="top")
            prev = d

    # 1) 7-day / 5-hour ratio, daily, with segment levels
    fig, ax = plt.subplots(figsize=(9, 4), dpi=160)
    for a, g in R.groupby("acct"):
        t = pd.to_datetime(g.day)
        ax.scatter(t, np.exp(g.y), s=np.clip(g.r7, 4, 60), color=COL[a], alpha=0.55, lw=0, label=f"account {a}")
        for _, sg in S[S.series == f"ratio:{a}"].iterrows():
            ax.plot([pd.Timestamp(sg.start), pd.Timestamp(sg.end)], [sg.level] * 2, color=COL[a], lw=2)
    events(ax, 0.335)
    ax.set_ylim(0.10, 0.34); style(ax)
    ax.set_ylabel("7-day points per 5-hour point")
    ax.set_title("Weekly vs 5-hour meter, per day (dot size = 7-day points that day; lines = fitted levels)", loc="left", fontsize=10)
    ax.legend(frameon=False, loc="lower right", ncol=4, fontsize=8)
    fig.tight_layout(); fig.savefig(DATA.parent / "ratio_7d_5h.png"); plt.close(fig)

    # 2) Opus 5.5, 7-day meter: $ per point per week and account
    fig, ax = plt.subplots(figsize=(9, 3.6), dpi=160)
    o = o55[o55.rise >= 15]
    for a, g in o.groupby("acct"):
        t = pd.to_datetime(g.wk) + pd.Timedelta(days=3)
        ax.plot(t, g.usd_per_pt, color=COL[a], lw=2, marker="o", ms=4, label=f"account {a}")
    events(ax, o.usd_per_pt.max() * 1.12, since="2026-09-01")
    ax.set_xlim(pd.Timestamp("2026-09-10"), pd.to_datetime(o.wk).max() + pd.Timedelta(days=7))
    ax.set_ylim(0, o.usd_per_pt.max() * 1.15); style(ax)
    ax.xaxis.set_major_locator(mdates.WeekdayLocator(byweekday=0, interval=2)); ax.xaxis.set_major_formatter(mdates.DateFormatter("%b %d"))
    ax.set_ylabel("API $ per 1% of the week")
    ax.set_title("Opus 5.5 hours only: what 1% of the weekly meter bought, per week", loc="left", fontsize=10)
    ax.legend(frameon=False, loc="lower right", ncol=4, fontsize=8)
    fig.tight_layout(); fig.savefig(DATA.parent / "opus55_usd_per_pt.png"); plt.close(fig)


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    ap.add_argument("cmd", choices=["extract", "run"])
    ap.add_argument("--store", type=pathlib.Path)
    # The rollups key spend by the Mac's local day and hour, so use its zone.
    ap.add_argument("--tz", default=os.path.realpath("/etc/localtime").split("zoneinfo/")[-1])
    a = ap.parse_args()
    DATA.mkdir(parents=True, exist_ok=True)
    if a.cmd == "extract":
        meter.extract(a.store, DATA)
    else:
        main(a.tz)
