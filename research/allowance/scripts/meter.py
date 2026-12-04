"""Shared pieces: read a store copy, bucket meter rise into local hours the way
`SpendMeterFitter.hourlyRise` does, and join it with the hourly spend rollup.

Nothing here writes to a store. `extract()` opens the copy read-only.
"""
from __future__ import annotations

import pathlib
import sqlite3

import numpy as np
import pandas as pd

EPOCH = 978_307_200  # Core Data reference date, in Unix seconds
DUR = {"five_hour": 5 * 3600, "seven_day": 7 * 86400, "fable_weekly": 7 * 86400}
MAX_GAP = 3600       # SpendMeterFitter.maxPairGap

# Reference price sheet: one base input price per family and Anthropic's
# standard token ratios (cache write 5m 1.25x, 1h 2x, cache read 0.1x,
# output 5x). Fixed for all time, so a list-price change never moves it.
# "IET" below = input-equivalent tokens under these ratios.
FAMILY_BASE = {"opus": 5.0, "sonnet": 3.0, "haiku": 1.0, "fable": 10.0}


def family(model: str) -> str:
    return next((f for f in FAMILY_BASE if f in model), "other")


def extract(store: pathlib.Path, out: pathlib.Path) -> None:
    """Readings (archive + live tables) and hourly spend, accounts renamed
    A, B, C… by first-seen order."""
    con = sqlite3.connect(f"file:{store}?mode=ro", uri=True)
    acct = pd.read_sql("select zid id from zaccount order by zfirstseenat", con)
    alias = {a: chr(ord("A") + i) for i, a in enumerate(acct.id)}
    q = f"""
    select zaccountid acct, zwindow win, zsampledat+{EPOCH} at, zusedpercentage pct, zresetsat+{EPOCH} resets
      from zaccountusagearchive where zkind = 'rate_limit'
    union all
    select zaccountid, zwindow, zsampledat+{EPOCH}, zusedpercentage, zresetsat+{EPOCH} from zratelimitsample
    union all
    select zaccountid, zidentity, zsampledat+{EPOCH}, zusedpercentage, zresetsat+{EPOCH}
      from zaccountusagearchive where zkind = 'usage_limit' and zidentity like 'weekly_scoped|%'
    union all
    select zaccountid, zidentity, zsampledat+{EPOCH}, zpercent, zresetsat+{EPOCH}
      from zusagelimitsample where zidentity like 'weekly_scoped|%'
    """
    r = pd.read_sql(q, con)
    r["win"] = r.win.replace({"weekly_scoped|Fable|": "fable_weekly"})
    r["acct"] = r.acct.map(alias)
    r = r.dropna(subset=["acct"]).drop_duplicates(["acct", "win", "at", "pct", "resets"])
    r.to_parquet(out / "readings.parquet")
    s = pd.read_sql("""
        select zaccountid acct, zdate date, zhour hour, zmodel model, ztotalcostusd cost,
               zinputtokens inp, zoutputtokens outp, zcachereadtokens cr,
               zcachecreation5mtokens cw5, zcachecreation1htokens cw1
          from zaccounthourlyaggregate where zmodel != '<synthetic>'""", con)
    s["acct"] = s.acct.map(alias)
    s.dropna(subset=["acct"]).to_parquet(out / "spend.parquet")
    con.close()


def load_spend(data: pathlib.Path, tz: str) -> pd.DataFrame:
    s = pd.read_parquet(data / "spend.parquet")
    local = pd.to_datetime(s.date) + pd.to_timedelta(s.hour, unit="h")
    utc = local.dt.tz_localize(tz, ambiguous=True, nonexistent="shift_forward").dt.tz_convert("UTC")
    s["h"] = ((utc - pd.Timestamp("1970-01-01", tz="UTC")) // pd.Timedelta(hours=1)).astype("int64") * 3600
    s["fam"] = s.model.map(family)
    s["iet"] = s.inp + 1.25 * s.cw5 + 2 * s.cw1 + 0.1 * s.cr + 5 * s.outp
    s["ref"] = s.iet * s.fam.map(FAMILY_BASE).fillna(5.0) / 1e6
    return s


def hourly_rise(r: pd.DataFrame, win: str) -> pd.DataFrame:
    """Per (acct, UTC hour): meter rise and watched seconds. A port of
    `SpendMeterFitter.hourlyRise`: consecutive readings of one cycle
    (`RateLimitCycle.contains`, nil reset in-cycle), under an hour apart,
    non-negative; a pair crossing an hour boundary is split by time. Assumes a
    time zone whose offset is whole hours, so a local hour is a UTC hour."""
    out = []
    for acct, g in r[r.win == win].groupby("acct"):
        g = g.sort_values(["at", "pct", "resets"], na_position="first")
        at, pct, rs = g["at"].to_numpy(), g.pct.to_numpy(), g.resets.to_numpy()
        a_at, b_at, ra, rb = at[:-1], at[1:], rs[:-1], rs[1:]
        gap, delta = b_at - a_at, pct[1:] - pct[:-1]
        with np.errstate(invalid="ignore"):
            same = np.isnan(ra) | np.isnan(rb) | (np.abs(rb - ra) < DUR[win] / 2)
        ok = (gap < MAX_GAP) & same & (delta >= 0)
        a_at, b_at, gap, delta = a_at[ok], b_at[ok], gap[ok], delta[ok]
        later = np.floor(b_at / 3600) * 3600
        split = (gap > 0) & (a_at < later)
        in_later = np.where(split, b_at - later, gap)
        frac = np.where(split, in_later / np.where(gap > 0, gap, 1), 1.0)
        rows = pd.DataFrame({
            "h": np.concatenate([later, later[split] - 3600]),
            "rise": np.concatenate([delta * frac, (delta * (1 - frac))[split]]),
            "sec": np.concatenate([in_later, (gap - in_later)[split]]),
        })
        rows = rows[(rows.sec > 0) | (rows.rise > 0)]
        agg = rows.groupby("h").agg(rise=("rise", "sum"), sec=("sec", "sum")).reset_index()
        agg["acct"] = acct
        out.append(agg)
    df = pd.concat(out, ignore_index=True)
    df["h"] = df.h.astype("int64")
    df["watched"] = np.minimum(1.0, df.sec / 3600)
    return df


def hourly_table(r, s, win: str, tz: str) -> pd.DataFrame:
    """Observed hours of one window with spend per model, API $, reference $
    and IET. A model-scoped cap only counts its own family's spend."""
    hr = hourly_rise(r, win)
    ss = s[s.fam == "fable"] if win == "fable_weekly" else s
    cost = ss.pivot_table(index=["acct", "h"], columns="model", values="cost", aggfunc="sum", fill_value=0)
    tok = ss.groupby(["acct", "h"])[["ref", "iet", "outp", "cr"]].sum()
    df = hr.merge(cost, left_on=["acct", "h"], right_index=True, how="left") \
           .merge(tok, left_on=["acct", "h"], right_index=True, how="left").fillna(0)
    df["cost"] = df[list(cost.columns)].sum(axis=1)
    t = pd.to_datetime(df.h, unit="s", utc=True).dt.tz_convert(tz)
    df["day"] = t.dt.strftime("%Y-%m-%d")
    df["win"] = win
    return df


def models_in(df: pd.DataFrame) -> list[str]:
    return [c for c in df.columns if c.startswith("claude-")]
