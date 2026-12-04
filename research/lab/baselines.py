"""The engine's own candidates, as predictions over the case table.

preds/engine-<model>.parquet   each shipping model's displayed value at reset
preds/rule-current.parquet     the shipping selection (by half, 5% tie), walk-forward
preds/rule-old.parquet         the rule before #305 (all cuts, 1.5 pp tie)

With --live, the same with the live meter as the cycle's "used now" (#318),
written as engine-<model>-live and rule-current-live: what the app has shipped
since the live meter, where `withLive` starts every forecast from the shown
live value. The value is the last reading plus the spend since it, converted
by the meter's own per-family fit (tokens/meterfit_models.py, strict: no live
value when the fit is weak, as in the app). Not ported: the app's runaway and
server-lag guards, which withhold the value in rare stretches.

Walk-forward per account, as the app's record grows: a cycle's selection reads
only cycles that reset before it. Uses the harness's model ports, so the
numbers match `pacer_replay` (the current rule: 5h median ≈ 3.57 pp).
"""
from __future__ import annotations

import argparse
import sys
from dataclasses import replace
from pathlib import Path

import pandas as pd

import lab
from pacer_replay import (
    MODEL_COMPLEXITY, Params, Partial, best_method, diurnal_rate_table, displayed_at_reset,
    method_errors, model_roster, segment, typical,
)

BASE = Params()
RULES = {"rule-current": BASE,
         "rule-old": replace(BASE, rl_select_by_phase=False, rl_tie_relative=0.0)}


def shown_for(record, params, is_weekly, ph, chosen, row):
    if chosen in row:
        return chosen
    ranked = sorted(row, key=lambda m: (typical(method_errors(record.get(m, {}), params, ph), is_weekly),
                                        MODEL_COMPLEXITY.get(m, 3)))
    return ranked[0] if ranked else None


def live_values(c: pd.DataFrame, s: pd.DataFrame) -> dict[str, float]:
    """case_id → the live meter's shown value at the cut, where it has one."""
    sys.path.insert(0, str(Path(__file__).resolve().parent / "tokens"))
    from meterfit_models import live_used, load_ledger, make_conversion
    led = load_ledger()
    out: dict[str, float] = {}
    for window in lab.WINDOWS:
        conversion = make_conversion(window, led, strict=True)
        sw = s[s["window"] == window]
        reads = {a: (g["t"].to_numpy(), g["pct"].to_numpy()) for a, g in sw.sort_values("t").groupby("account")}
        for r in c[c["window"] == window].itertuples(index=False):
            k = conversion(r.account, r.t_cut)
            if k is None or r.account not in reads:
                continue
            tt, pp = reads[r.account]
            j = int((tt <= r.t_cut).sum()) - 1
            if j < 0 or tt[j] < r.cycle_start:
                continue
            converted = float(led.spent(r.account, tt[j], r.t_cut)[0] @ k)
            if converted > 0:
                out[r.case_id] = live_used(float(pp[j]), converted)
    return out


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--live", action="store_true", help="start every forecast from the live meter")
    live_mode = ap.parse_args().live
    c = lab.cases()
    s = lab.samples()
    g = lab.grids()
    by_case = c.set_index("case_id")
    live = live_values(c, s) if live_mode else {}
    suffix = "-live" if live_mode else ""
    model_rows: dict[str, list] = {}
    rule_rows: dict[str, list] = {r: [] for r in RULES}
    for window, duration in lab.WINDOWS.items():
        is_weekly = lab.weekly(window)
        default = "diurnal-rate" if is_weekly else "recency-weighted"
        for account, ss in s[s["window"] == window].groupby("account"):
            rows = list(ss.sort_values("t")[["t", "pct", "resets_at"]].itertuples(index=False, name=None))
            completed = segment(rows, duration)[:-1]
            record: dict = {}
            for i, cyc in enumerate(completed):
                truth = cyc.final
                if truth <= 0:
                    continue
                roster = model_roster(diurnal_rate_table(completed[:i], g.get(account, g[""])))
                chosen = {name: {ph: best_method(record, p, is_weekly, ph) or default for ph in ("early", "late")}
                          for name, p in RULES.items()}
                period_key = str(round(cyc.resets_at / 60) * 60)
                for cut in lab.CUTS:
                    case_id = f"{window}|{account}|{int(round(cyc.resets_at))}|{cut:.1f}"
                    if case_id not in by_case.index:
                        continue
                    t_cut = cyc.cycle_start + cyc.duration * cut
                    seen = [x for x in cyc.samples if x[0] <= t_cut]
                    partial = Partial(seen, t_cut, cyc.cycle_start, cyc.resets_at,
                                      live_used=live.get(case_id))
                    row = {}
                    for mid, fit in roster.items():
                        proj = fit(partial, BASE)
                        if proj is not None:
                            row[mid] = displayed_at_reset(proj, partial)
                    for mid, v in row.items():
                        model_rows.setdefault(mid, []).append((case_id, v))
                    ph = "early" if cut < 0.5 else "late"
                    for name, p in RULES.items():
                        m = shown_for(record, p, is_weekly, ph, chosen[name][ph], row)
                        if m is not None:
                            rule_rows[name].append((case_id, row[m], m))
                    for mid, v in row.items():
                        record.setdefault(mid, {}).setdefault(period_key, []).append((cut, abs(v - truth)))
    for mid, rows in model_rows.items():
        lab.write_preds(f"engine-{mid}{suffix}", pd.DataFrame(rows, columns=["case_id", "pred"]))
    for name, rows in rule_rows.items():
        df = pd.DataFrame(rows, columns=["case_id", "pred", "model"])
        lab.write_preds(f"{name}{suffix}", df)
        df.to_parquet(lab.PREDS / f"{name}{suffix}.choices.parquet", index=False)
    if live_mode:
        print(f"live value on {len(live)} of {len(c)} cases")
    print("wrote", sorted(f"engine-{m}{suffix}" for m in model_rows), [f"{r}{suffix}" for r in RULES])


if __name__ == "__main__":
    main()
