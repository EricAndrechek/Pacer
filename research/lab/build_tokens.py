"""Freeze every Claude Code turn's token usage into data/tokens.parquet:
t, account, session, model, input, output, cache_read, cache_create_5m,
cache_create_1h, cost (the transcript's own cost when it has one), and
pacer_cost (what Pacer prices the turn at).

The rate-limit meter is driven by these tokens, and Pacer records each turn
from the local transcripts as it happens, minutes before the next meter poll.
Read through the same read-only clone as build_cases.py.

`pacer_cost` is Pacer's own price, not a catalog lookup: the rate in effect
when the request was made, tiers, residency, an unmatched model left unpriced
(the pricing epic, #279). The store keeps no per-turn price — Pacer prices at
read time from its ledger — but its hourly rollups carry the priced cost of
each token part per account, local date, hour and model. Each part's rate in
that bucket (cost ÷ tokens) prices the turn's tokens of that part, so a
bucket's turns sum to exactly Pacer's figure for it. A turn whose account has
no bucket uses the all-accounts hourly rollup; a model Pacer leaves unpriced
stays at 0, as it does in the app (the live meter's fit cannot use it either).
"""
from __future__ import annotations

import numpy as np
import pandas as pd

import lab
from pacer_replay import locate_store, open_copy

EPOCH_2001 = 978_307_200
# Token column in tokens.parquet → (tokens, cost) columns in the hourly rollups.
PARTS = {
    "input": ("ZINPUTTOKENS", "ZCOSTINPUT"),
    "output": ("ZOUTPUTTOKENS", "ZCOSTOUTPUT"),
    "cache_read": ("ZCACHEREADTOKENS", "ZCOSTCACHEREAD"),
    "cache_create_5m": ("ZCACHECREATION5MTOKENS", "ZCOSTCACHEWRITE5M"),
    "cache_create_1h": ("ZCACHECREATION1HTOKENS", "ZCOSTCACHEWRITE1H"),
}


def bucket_rates(conn, table: str, keys: list[str]) -> pd.DataFrame:
    """Per-token rate of each part, per bucket of `table`."""
    cols = ", ".join(f"{t}, {c}" for t, c in PARTS.values())
    df = pd.read_sql_query(f"SELECT {', '.join(keys)}, {cols} FROM {table}", conn)
    for part, (t, c) in PARTS.items():
        tokens = df[t].astype(float)
        df[f"rate_{part}"] = np.where(tokens > 0, df[c] / tokens.where(tokens > 0, 1), 0.0)
    return df[keys + [f"rate_{p}" for p in PARTS]]


def main() -> None:
    conn = open_copy(locate_store(None))
    df = pd.read_sql_query(
        "SELECT ZSAMPLEDAT AS t, ZACCOUNTID AS account, ZSESSIONID AS session, ZMODEL AS model, "
        "ZINPUTTOKENS AS input, ZOUTPUTTOKENS AS output, ZCACHEREADTOKENS AS cache_read, "
        "ZCACHECREATION5MTOKENS AS cache_create_5m, ZCACHECREATION1HTOKENS AS cache_create_1h, "
        "ZSOURCECOSTUSD AS cost, ZDATE AS date, ZLOCALHOUR AS hour "
        "FROM ZTOKENSAMPLE WHERE ZMODEL != '<synthetic>'", conn)
    df["t"] = df["t"] + EPOCH_2001
    df["account"] = df["account"].fillna("")

    acct = bucket_rates(conn, "ZACCOUNTHOURLYAGGREGATE", ["ZACCOUNTID", "ZDATE", "ZHOUR", "ZMODEL"]).rename(
        columns={"ZACCOUNTID": "account", "ZDATE": "date", "ZHOUR": "hour", "ZMODEL": "model"})
    glob = bucket_rates(conn, "ZHOURLYAGGREGATE", ["ZDATE", "ZHOUR", "ZMODEL"]).rename(
        columns={"ZDATE": "date", "ZHOUR": "hour", "ZMODEL": "model"})
    rate_cols = [f"rate_{p}" for p in PARTS]
    df = df.merge(acct, on=["account", "date", "hour", "model"], how="left")
    by_account = df[rate_cols[0]].notna()
    fill = df[["date", "hour", "model"]].merge(glob, on=["date", "hour", "model"], how="left")
    for col in rate_cols:
        df[col] = df[col].fillna(fill[col])
    by_global = ~by_account & df[rate_cols[0]].notna()
    df[rate_cols] = df[rate_cols].fillna(0.0)
    df["pacer_cost"] = sum(df[p].fillna(0).to_numpy() * df[f"rate_{p}"].to_numpy() for p in PARTS)
    df = df.drop(columns=rate_cols + ["date", "hour"])

    df = df.sort_values("t").reset_index(drop=True)
    df.to_parquet(lab.DATA / "tokens.parquet", index=False)
    print(f"{len(df):,} turns, {df['t'].min():.0f}–{df['t'].max():.0f}")
    print(f"priced from the account's hourly rollup: {by_account.mean():.1%}, "
          f"from the all-accounts one: {by_global.mean():.1%}, "
          f"unpriced (0): {(df['pacer_cost'] == 0).mean():.1%}")
    print(f"total Pacer-priced ${df['pacer_cost'].sum():,.0f}")
    print(df.groupby("model").size().sort_values(ascending=False).head(12).to_string())


if __name__ == "__main__":
    main()
