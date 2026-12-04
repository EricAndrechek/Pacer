"""Replay Pacer's rate-limit prediction pipeline over the real store, walk-forward.

Faithful Python ports of the Swift engine's pieces (BurnTrajectory models,
DiurnalBurnModel, stratified additive conformal, record-driven method
selection), driven by the same raw RateLimitSample rows the app reads. Every
prediction is made using only data that existed at prediction time, then
scored against the realized cycle:

- absolute error of the end-at-reset point (percentage points)
- 80% interval coverage (should be ~0.80 if the bands are honest)
- pinball loss at q10/q90 (the band's quantile quality)
- Brier score for "hits the limit before reset"

Usage:
    uv run pacer_replay.py                 # replay both windows, current params
    uv run pacer_replay.py --window seven_day
    uv run pacer_replay.py --store /path/to/pacer.sqlite

The store is copied to a temp dir first and opened read-only — the live app
is never touched.
"""

from __future__ import annotations

import argparse
import atexit
import json
import math
import shutil
import sqlite3
import subprocess
import tempfile
from dataclasses import dataclass
from datetime import datetime
from pathlib import Path

CORE_DATA_EPOCH = 978307200.0  # 2001-01-01 → unix offset
GROUP_DIR = Path.home() / "Library/Group Containers/YZXWMJ5VBY.com.ericandrechek.pacer"

WINDOW_SECONDS = {"five_hour": 5 * 3600.0, "seven_day": 7 * 24 * 3600.0}

# Segmentation thresholds (BurnTrajectory.resetDropPoints / resetLowMax).
RESET_DROP_POINTS = 15.0
RESET_LOW_MAX = 5.0

# Scoring cuts (EngineSelfEval.rlCutFractions).
RL_CUT_FRACTIONS = [0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9]
# The app's current grading (EngineSelfEval.rlGrading, v3): twelve cuts from
# 0.1. The band's residuals come from its cuts inside 0.2–0.9 (isBandCut).
RL_CUT_FRACTIONS_V3 = [0.1, 0.175, 0.25, 0.325, 0.4, 0.475, 0.55, 0.625, 0.7, 0.775, 0.85, 0.925]


def band_cuts() -> list[float]:
    return [c for c in RL_CUT_FRACTIONS if 0.2 - 1e-9 <= c <= 0.9 + 1e-9]


# Consecutive polls further apart than this leave a gap in coverage
# (ReadingCoverage.maxGap, #421).
MAX_GAP = 30 * 60.0


@dataclass
class GapRules:
    """The reading-gap grading rule (#424), as the app has it by default;
    each knob can be turned to measure it (`gap_rules.py`).

    - grading: a cut whose last reading is more than MAX_GAP before it is not
      graded (Cycle.gradedReadings): no record row, no residual.
    - censor: also treat a cycle whose readings stopped more than MAX_GAP
      before its reset as having no truth. Off in the app: measured worse
      (the meter seldom moves while unread, so the last reading is usually
      the final).
    """
    grading: bool = True
    censor: bool = False


GAPS = GapRules()


# ---------------------------------------------------------------------------
# Parameters (mirror EngineParams — canonical string must match Swift)
# ---------------------------------------------------------------------------

@dataclass(frozen=True)
class Params:
    conformal_min_residuals: int = 8
    rl_stratum_min_scores: int = 10
    pool_tolerance: float = 1.25
    pool_min_periods: int = 10
    pool_recency_window: int = 30
    linear_recent_lookback_fraction: float = 0.3
    recency_half_life_fraction: float = 0.15
    conformal_block_min_cycles: int = 40
    # Rate-limit selection knobs (#305). The relative tie was adopted
    # 2026-10-20 (EngineParams.rlTieRelative); phase selection then too, and
    # replaced on 2026-10-27 by ranking at the live point of the window
    # (EngineParams.rlCutKernelHalfWidth, a triangular weight on each cut).
    # This harness still selects by phase: `rl_select_by_phase` is
    # harness-only now, and only the app's values are in `canonical()`, so
    # the version tag stays pinned to the app's. Recency is harness-only too.
    rl_select_by_phase: bool = True          # select early (<50%) and late cuts separately
    rl_cut_kernel_half_width: float = 0.2    # the app's matched-point ranking (not implemented here)
    rl_selection_recency: int = 0            # rank on the last N scored periods; 0 = all-time
    rl_tie_relative: float = 0.05            # tie band relative to the best; 0 = absolute 1.5 pp
    # The app ranks on the moments where the models' forecasts spread at
    # least this many points (2026-10-29, EngineParams.rlDisagreementPoints;
    # chosen by the app's RankingReplayProbe). Not implemented here.
    rl_disagreement_points: float = 2.0

    def canonical(self) -> str:
        def g(v: float) -> str:
            return f"{v:g}"

        return ";".join([
            f"conformalMinResiduals={self.conformal_min_residuals}",
            f"rlStratumMinScores={self.rl_stratum_min_scores}",
            f"poolTolerance={g(self.pool_tolerance)}",
            f"poolMinPeriods={self.pool_min_periods}",
            f"poolRecencyWindow={self.pool_recency_window}",
            f"linearRecentLookbackFraction={g(self.linear_recent_lookback_fraction)}",
            f"recencyHalfLifeFraction={g(self.recency_half_life_fraction)}",
            f"conformalBlockMinCycles={self.conformal_block_min_cycles}",
            f"rlCutKernelHalfWidth={g(self.rl_cut_kernel_half_width)}",
            f"rlTieRelative={g(self.rl_tie_relative)}",
            f"rlDisagreementPoints={g(self.rl_disagreement_points)}",
        ])

    def version_tag(self) -> str:
        h = 0xCBF29CE484222325
        for b in self.canonical().encode():
            h ^= b
            h = (h * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
        return "v1-" + format(h & 0xFFFFFFFF, "08x")


# ---------------------------------------------------------------------------
# Store access (read-only copy)
# ---------------------------------------------------------------------------

def locate_store(explicit: str | None) -> Path:
    if explicit:
        return Path(explicit).expanduser()
    hits = sorted(GROUP_DIR.rglob("pacer.sqlite"))
    if not hits:
        raise SystemExit(f"no pacer.sqlite under {GROUP_DIR} — pass --store")
    return hits[0]


def open_copy(store: Path) -> sqlite3.Connection:
    """Read-only connection to a private copy of the store, removed at exit.

    The copy is a full store (~1 GB on a real one) and every replay, sweep and
    weekly check makes one, so it must not outlive the process: before this
    cleanup each run left one in $TMPDIR until macOS's temp cleaner got to it
    days later (#274). On APFS `cp -c` clones instead of copying — no extra
    disk, and each file is captured at one instant while the app keeps
    writing; anything else falls back to a byte copy."""
    tmp = Path(tempfile.mkdtemp(prefix="pacer-harness-"))
    for suffix in ("", "-wal", "-shm"):
        src = Path(str(store) + suffix)
        if src.exists():
            if subprocess.run(["cp", "-c", str(src), str(tmp / src.name)],
                              capture_output=True).returncode != 0:
                shutil.copy2(src, tmp / src.name)
    conn = sqlite3.connect(f"file:{tmp / store.name}?mode=ro", uri=True)
    conn.row_factory = sqlite3.Row

    def cleanup() -> None:
        conn.close()
        shutil.rmtree(tmp, ignore_errors=True)

    atexit.register(cleanup)
    return conn


def _cols(conn: sqlite3.Connection, table: str) -> set[str]:
    return {r[1] for r in conn.execute(f"PRAGMA table_info({table})")}


def _tables(conn: sqlite3.Connection) -> set[str]:
    return {r[0] for r in conn.execute("SELECT name FROM sqlite_master WHERE type='table'")}


def load_rate_samples(conn: sqlite3.Connection, window: str) -> list[tuple[float, float, float]]:
    """(at_unix, used_pct, resets_unix) sorted by time, resets non-null only."""
    cols = _cols(conn, "ZRATELIMITSAMPLE")
    need = {"ZSAMPLEDAT", "ZUSEDPERCENTAGE", "ZWINDOW", "ZRESETSAT"}
    if not need <= cols:
        raise SystemExit(f"ZRATELIMITSAMPLE columns {sorted(cols)} missing {sorted(need - cols)}")
    rows = conn.execute(
        "SELECT ZSAMPLEDAT, ZUSEDPERCENTAGE, ZRESETSAT FROM ZRATELIMITSAMPLE "
        "WHERE ZWINDOW = ? AND ZRESETSAT IS NOT NULL ORDER BY ZSAMPLEDAT",
        (window,),
    ).fetchall()
    return [(r[0] + CORE_DATA_EPOCH, float(r[1]), r[2] + CORE_DATA_EPOCH) for r in rows]


def _archived(conn: sqlite3.Connection, kind: str, key_col: str, key: str):
    """Rows of `kind` from AccountUsageArchive, the permanent record. The live
    tables are a 35-day cache (OAuthPoller.liveWindowDays): every hour older
    rows are moved into the archive, never deleted. Reading only the live table
    silently replayed the last 35 days, not the history."""
    if "ZACCOUNTUSAGEARCHIVE" not in _tables(conn):
        return []
    return conn.execute(
        f"SELECT ZSAMPLEDAT, ZUSEDPERCENTAGE, ZRESETSAT, ZACCOUNTID FROM ZACCOUNTUSAGEARCHIVE "
        f"WHERE ZKIND = ? AND {key_col} = ? AND ZRESETSAT IS NOT NULL AND ZUSEDPERCENTAGE IS NOT NULL",
        (kind, key),
    ).fetchall()


def _merge_by_account(*row_sets) -> dict[str, list[tuple[float, float, float]]]:
    """Union of live and archived rows per account, de-duplicated on the
    sample instant (a row caught between its archive insert and its live
    delete must not count twice), time-ordered."""
    out: dict[str, dict[float, tuple[float, float, float]]] = {}
    for rows in row_sets:
        for at, used, reset, acct in rows:
            t = at + CORE_DATA_EPOCH
            out.setdefault(acct or "", {})[round(t, 3)] = (t, float(used), reset + CORE_DATA_EPOCH)
    return {a: sorted(v.values()) for a, v in out.items()}


def rate_samples_by_account(conn: sqlite3.Connection, window: str) -> dict[str, list[tuple[float, float, float]]]:
    """`load_rate_samples`, one series per account ("" for rows with none).
    A rate-limit window belongs to one account, and since #303 the app fits
    and records each account's on its own: the harness used to pool every
    account's cycles into one record, which is what the app's all-accounts
    engine did and no longer does."""
    rows = conn.execute(
        "SELECT ZSAMPLEDAT, ZUSEDPERCENTAGE, ZRESETSAT, ZACCOUNTID FROM ZRATELIMITSAMPLE "
        "WHERE ZWINDOW = ? AND ZRESETSAT IS NOT NULL ORDER BY ZSAMPLEDAT",
        (window,),
    ).fetchall()
    return _merge_by_account(rows, _archived(conn, "rate_limit", "ZWINDOW", window))


def usagelimit_samples_by_account(conn: sqlite3.Connection, identity: str) -> dict[str, list[tuple[float, float, float]]]:
    """`load_usagelimit_samples`, one series per account: two accounts can
    hold a weekly window under the same identity string."""
    if "ZUSAGELIMITSAMPLE" not in _tables(conn) or "ZACCOUNTID" not in _cols(conn, "ZUSAGELIMITSAMPLE"):
        return {"": load_usagelimit_samples(conn, identity)}
    rows = conn.execute(
        "SELECT ZSAMPLEDAT, ZPERCENT, ZRESETSAT, ZACCOUNTID FROM ZUSAGELIMITSAMPLE "
        "WHERE ZIDENTITY = ? AND ZRESETSAT IS NOT NULL ORDER BY ZSAMPLEDAT",
        (identity,),
    ).fetchall()
    return _merge_by_account(rows, _archived(conn, "usage_limit", "ZIDENTITY", identity))


def load_usagelimit_samples(conn: sqlite3.Connection, identity: str) -> list[tuple[float, float, float]]:
    """(at_unix, percent, resets_unix) for one scoped `limits[]` identity — the
    same tuple shape as `load_rate_samples`, read from ZUSAGELIMITSAMPLE. Empty
    if the table/columns are absent (store predates the scoped feature)."""
    if "ZUSAGELIMITSAMPLE" not in _tables(conn):
        return []
    cols = _cols(conn, "ZUSAGELIMITSAMPLE")
    need = {"ZSAMPLEDAT", "ZPERCENT", "ZIDENTITY", "ZRESETSAT"}
    if not need <= cols:
        return []
    rows = conn.execute(
        "SELECT ZSAMPLEDAT, ZPERCENT, ZRESETSAT FROM ZUSAGELIMITSAMPLE "
        "WHERE ZIDENTITY = ? AND ZRESETSAT IS NOT NULL ORDER BY ZSAMPLEDAT",
        (identity,),
    ).fetchall()
    return [(r[0] + CORE_DATA_EPOCH, float(r[1]), r[2] + CORE_DATA_EPOCH) for r in rows]


def scoped_identities(conn: sqlite3.Connection) -> list[tuple[str, str, float]]:
    """Model/surface-scoped identities present in the latest poll (the staleness
    guard), each with a resolved duration (group hint + reset-spacing fallback).
    Returns [(identity, label, duration)] sorted. Account-wide session/weekly_all
    rows are excluded — they're the fixed 5h/7d windows (Decision C)."""
    if "ZUSAGELIMITSAMPLE" not in _tables(conn):
        return []
    cols = _cols(conn, "ZUSAGELIMITSAMPLE")
    if "ZIDENTITY" not in cols:
        return []
    newest = conn.execute("SELECT MAX(ZSAMPLEDAT) FROM ZUSAGELIMITSAMPLE").fetchone()[0]
    if newest is None:
        return []
    has = lambda c: c in cols
    sel = ["ZIDENTITY",
           "ZGROUP" if has("ZGROUP") else "NULL",
           "ZLABEL" if has("ZLABEL") else "ZIDENTITY",
           "ZMODELID" if has("ZMODELID") else "NULL",
           "ZMODELDISPLAYNAME" if has("ZMODELDISPLAYNAME") else "NULL",
           "ZSURFACE" if has("ZSURFACE") else "NULL"]
    rows = conn.execute(
        f"SELECT DISTINCT {', '.join(sel)} FROM ZUSAGELIMITSAMPLE WHERE ZSAMPLEDAT >= ?",
        (newest - 2,),
    ).fetchall()
    out = []
    for identity, group, label, mid, mdn, surface in rows:
        model_scoped = any(v and str(v).strip() for v in (mid, mdn, surface))
        if not model_scoped:
            continue
        resets = [r[0] for r in conn.execute(
            "SELECT DISTINCT ZRESETSAT FROM ZUSAGELIMITSAMPLE "
            "WHERE ZIDENTITY = ? AND ZRESETSAT IS NOT NULL ORDER BY ZRESETSAT",
            (identity,)).fetchall()]
        spacings = [b - a for a, b in zip(resets, resets[1:])]
        out.append((identity, label or identity, scoped_duration(group or "", spacings)))
    return sorted(out)


def load_activity_grid(conn: sqlite3.Connection, account: str | None = None) -> list[list[float]]:
    """P(active)[weekday 0=Sun..6=Sat][hour] from hourly aggregates — the
    diurnal prior. Idle days count in the denominator (gaps are real zeros).
    With `account`, that account's own hourly rollup, as its engine reads.
    A missing/renamed table degrades to a uniform (absent) prior."""
    try:
        if account:
            rows = conn.execute(
                "SELECT ZDATE, ZHOUR, SUM(ZTOTALCOSTUSD) FROM ZACCOUNTHOURLYAGGREGATE "
                "WHERE ZACCOUNTID = ? GROUP BY ZDATE, ZHOUR", (account,)
            ).fetchall()
        else:
            rows = conn.execute(
                "SELECT ZDATE, ZHOUR, SUM(ZTOTALCOSTUSD) FROM ZHOURLYAGGREGATE GROUP BY ZDATE, ZHOUR"
            ).fetchall()
    except sqlite3.OperationalError:
        return [[0.0] * 24 for _ in range(7)]
    active: dict[str, set[int]] = {}
    for date_key, hour, cost in rows:
        if cost and cost > 0:
            active.setdefault(date_key, set()).add(int(hour))
    if not active:
        return [[0.0] * 24 for _ in range(7)]
    days = sorted(active)
    first = datetime.strptime(days[0], "%Y-%m-%d").date()
    last = datetime.strptime(days[-1], "%Y-%m-%d").date()
    num = [[0.0] * 24 for _ in range(7)]
    den = [0.0] * 7
    day = first
    from datetime import timedelta
    while day <= last:
        wd = (day.weekday() + 1) % 7  # python Mon=0 → gregorian Sun=0
        den[wd] += 1
        for h in active.get(day.strftime("%Y-%m-%d"), ()):
            num[wd][h] += 1
        day += timedelta(days=1)
    return [[(num[wd][h] / den[wd]) if den[wd] > 0 else 0.0 for h in range(24)] for wd in range(7)]


# ---------------------------------------------------------------------------
# Cycle segmentation (port of BurnTrajectory.segment)
# ---------------------------------------------------------------------------

@dataclass
class Cycle:
    samples: list[tuple[float, float]]  # (at_unix, used_pct)
    cycle_start: float
    resets_at: float

    @property
    def final(self) -> float:
        return max(p for _, p in self.samples)

    @property
    def duration(self) -> float:
        return self.resets_at - self.cycle_start

    @property
    def end_seen(self) -> bool:
        """The last reading within MAX_GAP of the reset."""
        return bool(self.samples) and self.resets_at - self.samples[-1][0] <= MAX_GAP

    def graded_final(self, rule: bool | None = None) -> float | None:
        """Port of Cycle.gradedFinal: the final, when something was used.
        With GapRules.censor (or `rule`), none when the end was not seen."""
        if (GAPS.grading and GAPS.censor if rule is None else rule) and not self.end_seen:
            return None
        f = self.final
        return f if f > 0 else None

    def graded_readings(self, now: float, rule: bool | None = None):
        """Port of Cycle.gradedReadings (#424): the readings at or before
        `now`, at least three, the last within MAX_GAP of it; `rule`
        overrides GAPS.grading."""
        seen = [s for s in self.samples if s[0] <= now]
        if len(seen) < 3:
            return None
        if (GAPS.grading if rule is None else rule) and now - seen[-1][0] > MAX_GAP:
            return None
        return seen


def _post_reset_start(rows: list[tuple[float, float, float]]) -> int:
    split = 0
    for i in range(1, len(rows)):
        if rows[i - 1][1] - rows[i][1] >= RESET_DROP_POINTS and rows[i][1] <= RESET_LOW_MAX:
            split = i
    return split


def segment(samples: list[tuple[float, float, float]], duration: float) -> list[Cycle]:
    """All cycles (completed = all but the one with the max reset key)."""
    groups: dict[float, list[tuple[float, float, float]]] = {}
    for s in samples:
        key = round(s[2] / 60.0) * 60.0
        groups.setdefault(key, []).append(s)
    cycles: list[Cycle] = []
    for key, rows in groups.items():
        rows = sorted(rows)
        split = _post_reset_start(rows)
        kept = rows[split:]
        if not kept:
            continue
        reset = max(r[2] for r in kept)
        start = rows[split - 1][0] if split > 0 else reset - duration
        cycles.append(Cycle([(r[0], r[1]) for r in kept], start, reset))
    return sorted(cycles, key=lambda c: c.cycle_start)


# ---------------------------------------------------------------------------
# Model ports (BurnTrajectoryModels + DiurnalBurnModel)
# ---------------------------------------------------------------------------

@dataclass
class Partial:
    samples: list[tuple[float, float]]
    now: float
    cycle_start: float
    resets_at: float
    # Port of PartialCycle.liveUsed (#318): the live meter's shown value at
    # `now`, when there is one. Every model and the displayed value then start
    # from it, as the app's forecasts do (`withLive`). None keeps the last
    # reading, which is what every replay did before the live meter.
    live_used: float | None = None

    def __post_init__(self) -> None:
        # Port of PartialCycle.init: a window opens at 0%, a reading, not a
        # guess, so it is counted when the first real reading comes later.
        if self.samples and self.samples[0][0] > self.cycle_start + 1:
            self.samples = [(self.cycle_start, 0.0)] + list(self.samples)

    def hours(self, at: float) -> float:
        return (at - self.cycle_start) / 3600.0

    @property
    def duration_hours(self) -> float:
        return (self.resets_at - self.cycle_start) / 3600.0

    @property
    def used_now(self) -> float:
        if self.live_used is not None:
            return self.live_used
        return self.samples[-1][1] if self.samples else 0.0


def displayed_at_reset(proj, c: Partial) -> float:
    """The end-at-reset value the app shows for a projection — port of
    BurnTrajectory.displayedAtReset. Anchored to the live value (shift up only:
    smoothed fits can sit under a spiking last sample) and clamped to
    [usedNow, 100]. Everything that grades a projection — the record selection
    reads, the conformal residuals, the scored point — goes through this, so a
    model is judged on what the user is shown, not on how far past 100% its raw
    line runs (#300)."""
    anchor = max(0.0, c.used_now - proj(c.now))
    return min(100.0, max(c.used_now, proj(c.resets_at) + anchor))


# Version suffix of the rate-limit record's bucket keys (`cut=0.20|v2`). v1 rows
# scored the raw extrapolation; readers take only the current version.
RL_BUCKET_VERSION = "v2"


def rl_bucket(cut_fraction: float) -> str:
    return f"cut={cut_fraction:.2f}|{RL_BUCKET_VERSION}"


def _ls_line(pts: list[tuple[float, float]]):
    n = float(len(pts))
    sx = sum(p[0] for p in pts)
    sy = sum(p[1] for p in pts)
    sxx = sum(p[0] * p[0] for p in pts)
    sxy = sum(p[0] * p[1] for p in pts)
    det = n * sxx - sx * sx
    if abs(det) <= 1e-9:
        return None
    return (n * sxy - sx * sy) / det, (sy * sxx - sx * sxy) / det


def linear_recent(c: Partial, params: Params):
    cutoff = c.hours(c.now) - c.duration_hours * params.linear_recent_lookback_fraction
    pts = [(c.hours(a), p) for a, p in c.samples if c.hours(a) >= cutoff]
    used = pts if len(pts) >= 2 else [(c.hours(a), p) for a, p in c.samples]
    if len(used) < 2:
        return None
    line = _ls_line(used)
    if line is None:
        return None
    slope, intercept = line
    return lambda t: slope * ((t - c.cycle_start) / 3600.0) + intercept


def recent_rate(c: Partial, params: Params):
    """Port of BurnTrajectory.RecentRate (#272): the meter's rise over the last
    hour (a day on weekly-scale windows), extrapolated from the latest reading."""
    if len(c.samples) < 2:
        return None
    frm = c.now - (24 * 3600.0 if is_weekly_scale(c.resets_at - c.cycle_start) else 3600.0)
    start = None
    if frm > c.cycle_start:
        prior = [s for s in c.samples if s[0] <= frm]
        start = prior[-1] if prior else None
    t0, u0 = start if start else (c.cycle_start, 0.0)
    last_t, last_u = c.samples[-1]
    span = last_t - t0
    if span < 300:
        return None
    rate = max(0.0, (last_u - u0) / span)
    return lambda t: last_u + rate * (t - last_t)


def _trend_fit(c: Partial, params: Params, *, min_samples: int, damping_tau_s: float,
               max_accel_frac: float):
    """TrendEstimator.fit port (weighted LS in half-life units)."""
    half_life_h = c.duration_hours * params.recency_half_life_fraction
    if half_life_h <= 0:
        return None
    min_span = max(300.0, c.duration_hours * 3600.0 * 0.05)
    recent = sorted((a, v) for a, v in c.samples if a <= c.now)
    if len(recent) < min_samples or recent[-1][0] - recent[0][0] < min_span:
        return None
    rows = []
    for a, v in recent:
        u = ((a - c.now) / 3600.0) / half_life_h
        rows.append((u, v, 2.0 ** u))
    s0 = s1 = s2 = s3 = s4 = t0 = t1 = t2 = 0.0
    for u, v, w in rows:
        u2 = u * u
        s0 += w; s1 += w * u; s2 += w * u2; s3 += w * u2 * u; s4 += w * u2 * u2
        t0 += w * v; t1 += w * v * u; t2 += w * v * u2
    det = s0 * s2 - s1 * s1
    if abs(det) <= 1e-12:
        return None
    a_lin = (t0 * s2 - t1 * s1) / det
    b_lin = (s0 * t1 - s1 * t0) / det
    level, slope_ph = a_lin, b_lin / half_life_h
    accel = 0.0
    if len({u for u, _, _ in rows}) >= 3:
        # Cramer's rule for the quadratic normal equations; c is the third
        # unknown, so its numerator replaces the third column with t.
        d = (s0 * (s2 * s4 - s3 * s3) - s1 * (s1 * s4 - s3 * s2) + s2 * (s1 * s3 - s2 * s2))
        if abs(d) > 1e-12:
            cq = (s0 * (s2 * t2 - t1 * s3) - s1 * (s1 * t2 - t1 * s2) + t0 * (s1 * s3 - s2 * s2))
            accel = 2 * (cq / d) / (half_life_h * half_life_h)
    tau_h = damping_tau_s / 3600.0
    max_boost = max_accel_frac * abs(slope_ph)
    if tau_h > 0 and math.isfinite(max_boost):
        cap = max_boost / tau_h
        accel_e = max(-cap, min(cap, accel))
    else:
        accel_e = 0.0 if tau_h <= 0 else accel
    now = c.now

    def project(t: float) -> float:
        h = (t - now) / 3600.0
        linear = level + slope_ph * h
        if tau_h <= 0 or accel_e == 0:
            return linear
        return linear + accel_e * tau_h * (h - tau_h * (1 - math.exp(-h / tau_h)))

    return project


def recency_weighted(c: Partial, params: Params):
    return _trend_fit(c, params, min_samples=3, damping_tau_s=3600.0, max_accel_frac=0.0)


def damped_acceleration(c: Partial, params: Params):
    remaining = max(3600.0, c.resets_at - c.now)
    return _trend_fit(c, params, min_samples=4, damping_tau_s=remaining, max_accel_frac=1.0)


def saturating(c: Partial, params: Params):
    s = [c.hours(a) for a, _ in c.samples]
    y = [p for _, p in c.samples]
    if len(s) < 3 or max(y) <= 0:
        return None
    y_max = max(y)
    best = None
    ceiling = 1.05
    while ceiling <= 2.5:
        big_l = max(y_max * ceiling, y_max + 1)
        sk = ss = 0.0
        for si, yi in zip(s, y):
            if 0 < yi < big_l * 0.999:
                z = -math.log(1 - yi / big_l)
                sk += si * z
                ss += si * si
        if ss > 1e-9:
            k = sk / ss
            if k > 0:
                sse = sum((big_l * (1 - math.exp(-k * si)) - yi) ** 2 for si, yi in zip(s, y))
                if best is None or sse < best[0]:
                    best = (sse, big_l, k)
        ceiling += 0.05
    if best is None:
        return None
    _, big_l, k = best
    start = c.cycle_start
    return lambda t: big_l * (1 - math.exp(-k * ((t - start) / 3600.0)))


def kalman_trend(c: Partial, params: Params):
    samples = c.samples
    if len(samples) < 3:
        return None
    q, r = 0.5 ** 2, 0.5 ** 2
    level, slope = samples[0][1], 0.0
    p00, p01, p11 = 25.0, 0.0, 25.0
    last_t = c.hours(samples[0][0])
    for a, v in samples[1:]:
        t = c.hours(a)
        dt = max(1e-3, t - last_t)
        last_t = t
        level += slope * dt
        np00 = p00 + 2 * dt * p01 + dt * dt * p11 + q * dt ** 3 / 3
        np01 = p01 + dt * p11 + q * dt * dt / 2
        np11 = p11 + q * dt
        innov = v - level
        denom = np00 + r
        if denom <= 1e-12:
            return None
        k0, k1 = np00 / denom, np01 / denom
        level += k0 * innov
        slope += k1 * innov
        p00, p01, p11 = (1 - k0) * np00, (1 - k0) * np01, np11 - k1 * np01
    if not (math.isfinite(level) and math.isfinite(slope)):
        return None
    anchor_h, start = last_t, c.cycle_start
    return lambda t: level + slope * ((t - start) / 3600.0 - anchor_h)


def diurnal_rate_table(cycles: list[Cycle], prior: list[list[float]] | None,
                       pseudocount: float = 6.0) -> list[list[float]]:
    sums = [[0.0] * 24 for _ in range(7)]
    cnt = [[0.0] * 24 for _ in range(7)]
    for cyc in cycles:
        s = sorted(cyc.samples)
        for i in range(1, len(s)):
            dt = s[i][0] - s[i - 1][0]
            if dt <= 0:
                continue
            rate = max(0.0, s[i][1] - s[i - 1][1]) / dt
            mid = datetime.fromtimestamp(s[i - 1][0] + dt / 2)
            wd = (mid.weekday() + 1) % 7
            sums[wd][mid.hour] += rate
            cnt[wd][mid.hour] += 1
    obs = [[0.0] * 24 for _ in range(7)]
    populated = []
    for wd in range(7):
        for h in range(24):
            if cnt[wd][h] > 0:
                obs[wd][h] = sums[wd][h] / cnt[wd][h]
                populated.append(obs[wd][h])
    mean = sum(populated) / len(populated) if populated else 0.0
    if mean > 0:
        obs = [[v / mean for v in row] for row in obs]
    if prior and len(prior) == 7 and all(len(r) == 24 for r in prior):
        flat = [v for row in prior for v in row]
        pm = sum(flat) / len(flat)
        pri = [[v / pm for v in row] for row in prior] if pm > 0 else [[1.0] * 24 for _ in range(7)]
    else:
        pri = [[1.0] * 24 for _ in range(7)]
    table = [[0.0] * 24 for _ in range(7)]
    for wd in range(7):
        for h in range(24):
            n = cnt[wd][h]
            w = n / (n + pseudocount)
            table[wd][h] = w * (obs[wd][h] if n > 0 else 0.0) + (1 - w) * pri[wd][h]
    return table


def diurnal_integrate(table: list[list[float]], a: float, b: float, step: float = 600.0) -> float:
    if b <= a or step <= 0:
        return 0.0
    total, t = 0.0, a
    while t < b:
        dt = min(step, b - t)
        mid = datetime.fromtimestamp(t + dt / 2)
        wd = (mid.weekday() + 1) % 7
        total += table[wd][mid.hour] * dt
        t += step
    return total


def diurnal_fit(table: list[list[float]]):
    def fit(c: Partial, params: Params):
        used = c.used_now
        if used <= 0:
            return None
        observed = diurnal_integrate(table, c.cycle_start, c.now)
        if observed <= 0:
            return None
        level = used / observed
        origin, base = c.now, used
        return lambda t: base + (level * diurnal_integrate(table, origin, t) if t > origin else 0.0)
    return fit


# The fits whose residual on a past cycle does not depend on the history.
_HISTORY_FREE = {linear_recent, recency_weighted, damped_acceleration, saturating, kalman_trend, recent_rate}

MODEL_COMPLEXITY = {
    "linear-recent": 1, "recency-weighted": 2, "saturating": 3,
    "damped-acceleration": 4, "kalman-trend": 5, "diurnal-rate": 3, "recent-rate": 1,
}

# Mirror of Swift's WindowSpec.isWeeklyScale (24h threshold). Windows at least a
# day long are weekly-cadence: cold-start selection defaults to the diurnal
# model and selection ranks on the mean error; shorter ones are session-cadence.
# The fixed 5h/7d windows sit on either side, so their behaviour is unchanged.
WEEKLY_SCALE_THRESHOLD = 24 * 3600.0


def is_weekly_scale(duration: float) -> bool:
    return duration >= WEEKLY_SCALE_THRESHOLD


def headline_key(duration: float) -> str:
    """The `summarize` error a window is judged by (drift alarm, adoption rule).
    Most weekly-cadence cycles end at the cap (57% of 7-day cycles on the
    owner's store), where the clamped point is exactly right, so their MEDIAN
    error is 0.0 for every model and says nothing. The mean keeps the misses
    that matter, such as an early cut undershooting a capped cycle.
    Session-cadence windows keep the median."""
    return "meanAbsErrorPP" if is_weekly_scale(duration) else "medianAbsErrorPP"


def scoped_duration(group: str, reset_spacings: list[float] | None = None) -> float:
    """Mirror of WindowSpec.scopedDuration: group hint, reset-spacing fallback."""
    g = (group or "").lower()
    if g == "session":
        return 5 * 3600.0
    if g == "weekly":
        return 7 * 24 * 3600.0
    valid = sorted(s for s in (reset_spacings or []) if s > 0)
    return valid[len(valid) // 2] if valid else 7 * 24 * 3600.0


def model_roster(diurnal_table):
    return {
        "linear-recent": linear_recent,
        "recency-weighted": recency_weighted,
        "damped-acceleration": damped_acceleration,
        "saturating": saturating,
        "kalman-trend": kalman_trend,
        "recent-rate": recent_rate,
        "diurnal-rate": diurnal_fit(diurnal_table),
    }


# ---------------------------------------------------------------------------
# Conformal (stratified additive) + selection
# ---------------------------------------------------------------------------

def stratum_key(cut_fraction: float, cycle_start: float) -> str:
    phase = "early" if cut_fraction < 0.5 else "late"
    wd = datetime.fromtimestamp(cycle_start).weekday()  # Mon=0
    regime = "weekend" if wd >= 5 else "weekday"
    return f"{phase}|{regime}"


# Weighted residuals: list of (weight, residual). Unweighted modes use w=1.
WeightedResiduals = list[tuple[float, float]]


def kish_n(pairs: WeightedResiduals) -> float:
    """Effective sample size under weights — (Σw)²/Σw²; equals n when w≡1."""
    sw = sum(w for w, _ in pairs)
    sww = sum(w * w for w, _ in pairs)
    return (sw * sw / sww) if sww > 0 else 0.0


def gated_quantile(pairs: WeightedResiduals, p: float, min_residuals: int) -> float | None:
    """Conformal quantile with the (n+1) adjustment, gated on EFFECTIVE sample
    size. Weighted form: target mass p·(Σw + w_test) with w_test = max weight
    (the conservative choice for the unseen case)."""
    if kish_n(pairs) < min_residuals:
        return None
    ordered = sorted(pairs, key=lambda x: x[1])
    w_test = max(w for w, _ in ordered)
    target = p * (sum(w for w, _ in ordered) + w_test)
    acc = 0.0
    for w, r in ordered:
        acc += w
        if acc >= target:
            return r
    return ordered[-1][1]


def mode_stratum(mode: str, cut_fraction: float, cycle_start: float) -> str:
    if mode == "cut-matched":
        return f"cut={cut_fraction:.2f}"
    return stratum_key(cut_fraction, cycle_start)


def collect_residuals(model_fit, params: Params, history: list[Cycle],
                      mode: str = "cuts") -> dict[str, WeightedResiduals]:
    """Walk-forward residuals (truth_final − projection at reset), stratified,
    with the pooled fallback — port of stratifiedRLCalibrators.

    `mode` is the calibration experiment knob (NOT part of Params — it only
    joins EngineParams once a winner ships):
    - "cuts" (shipping behavior): every (cycle, cut) residual is its own
      calibration case. Residuals from one cycle are strongly correlated (a
      heavy week blows all 8 at once), so this OVERSTATES the effective n —
      the suspected cause of the 7d under-coverage.
    - "block": one residual per (cycle, stratum) — the median of that cycle's
      residuals in the stratum. Honest effective n ≈ cycle count.
    - "cut-matched": strata keyed by cut fraction instead of phase×regime
      (each stratum ≈ one residual per cycle, matched to where you are in
      the window).
    - "recency": like "cuts" but residuals decay with cycle age
      (half-life 5 cycles) — weighted conformal, gated on Kish effective n.
    - "auto" (SHIPPING as of conformalBlockMinCycles): "block" while the
      window has fewer than `params.conformal_block_min_cycles` completed
      cycles (scarce cycles ⇒ the inflation actively distorts quantiles —
      measured 0.12 fold coverage on 7d), else "cuts" (plentiful cycles ⇒
      within-cycle spread adds real tail information — 5h holds 0.785).
    """
    raw: dict[str, list[tuple[int, float]]] = {"pooled": []}
    n_cycles = len(history)
    # A curve fit's residual at a past cut depends only on that cycle, so it
    # is computed once per replay (`_RESIDUALS`, cleared by replay_window);
    # the diurnal model's table grows with the history, so it is not.
    memo = _RESIDUALS if model_fit in _HISTORY_FREE else None
    if mode == "auto":
        mode = "block" if n_cycles < params.conformal_block_min_cycles else "cuts"
    for ci, cyc in enumerate(history):
        true_final = cyc.graded_final()
        if true_final is None:
            continue
        for cf in band_cuts():
            key = (model_fit, id(cyc), cf)
            if memo is not None and key in memo:
                residual = memo[key]
            else:
                cut_now = cyc.cycle_start + cyc.duration * cf
                seen = cyc.graded_readings(cut_now)
                proj = None
                if seen is not None:
                    partial = Partial(seen, cut_now, cyc.cycle_start, cyc.resets_at)
                    proj = model_fit(partial, params)
                residual = None if proj is None else true_final - displayed_at_reset(proj, partial)
                if memo is not None:
                    memo[key] = residual
            if residual is None:
                continue
            raw["pooled"].append((ci, residual))
            raw.setdefault(mode_stratum(mode, cf, cyc.cycle_start), []).append((ci, residual))

    def reduce(pairs: list[tuple[int, float]]) -> WeightedResiduals:
        if mode in ("cuts", "cut-matched"):
            return [(1.0, r) for _, r in pairs]
        if mode == "recency":
            return [(0.5 ** ((n_cycles - 1 - ci) / 5.0), r) for ci, r in pairs]
        if mode == "block":
            by_cycle: dict[int, list[float]] = {}
            for ci, r in pairs:
                by_cycle.setdefault(ci, []).append(r)
            out: WeightedResiduals = []
            for rs in by_cycle.values():
                rs.sort()
                n = len(rs)
                out.append((1.0, rs[n // 2] if n % 2 else (rs[n // 2 - 1] + rs[n // 2]) / 2))
            return out
        raise ValueError(f"unknown conformal mode {mode!r}")

    by = {k: reduce(v) for k, v in raw.items()}
    return {k: v for k, v in by.items()
            if k == "pooled" or kish_n(v) >= params.rl_stratum_min_scores}


def resolve_model(roster, chosen: str, partial: Partial, record: dict[str, dict[str, list[tuple[float, float]]]],
                  params: Params, weekly: bool = False, phase: str | None = None):
    """Port of UsageIntelligenceEngine.resolveModel (#301): the chosen model if
    it fits this moment, else the best-recorded model that does — the lowest
    typical error, then the simpler one. Returns (model id, projection), or (None, None) if nothing
    fits. The app used to show nothing when its selection declined (and the
    harness skipped those cases), while the chart drew a stand-in."""
    proj = roster[chosen](partial, params) if chosen in roster else None
    if proj is not None:
        return chosen, proj

    def rank(mid: str):
        per = record.get(mid, {})
        err = typical(method_errors(per, params, phase), weekly)
        return (err, MODEL_COMPLEXITY.get(mid, 3))

    best = None
    for mid, fit in roster.items():          # roster order breaks full ties, as in Swift
        p = fit(partial, params)
        if p is not None and (best is None or rank(mid) < best[0]):
            best = (rank(mid), mid, p)
    return (best[1], best[2]) if best else (None, None)


def phase_of(cut_fraction: float) -> str:
    return "early" if cut_fraction < 0.5 else "late"


def method_errors(per_period: dict[str, list[tuple[float, float]]], params: Params,
                  phase: str | None) -> list[float]:
    """A method's displayed-value errors for selection (#305): only `phase`'s
    cuts when selecting by phase, only the last `rl_selection_recency` scored
    periods when set (period keys are reset instants, so they sort in time)."""
    periods = sorted(per_period, key=float)
    if params.rl_selection_recency:
        periods = periods[-params.rl_selection_recency:]
    return [e for p in periods for cf, e in per_period[p]
            if phase is None or not params.rl_select_by_phase or phase_of(cf) == phase]


def typical(errs: list[float], weekly: bool) -> float:
    if not errs:
        return math.inf
    errs = sorted(errs)
    n = len(errs)
    if weekly:
        return sum(errs) / n
    return errs[n // 2] if n % 2 else (errs[n // 2 - 1] + errs[n // 2]) / 2


CLAIM_USED_FLOOR = 50.0   # BurnRate.warningUsedFloor


def hit_claimable(raw_at_reset: float, used_now: float, q10: float | None) -> bool:
    """Port of BurnOutlook.hitClaimable (#304): the latest-plausible crossing
    (the anchored, unclamped curve shifted by its calibrated q10 still reaches
    100 by the reset; the point crossing when no band is stated) at or above
    the level floor. The app also requires the claim on two consecutive refits,
    which a replay at 10% cuts cannot reproduce."""
    if used_now >= 100.0 or used_now < CLAIM_USED_FLOOR:
        return False
    return raw_at_reset + min(q10, 0.0) >= 100.0 if q10 is not None else raw_at_reset >= 100.0


def best_method(record: dict[str, dict[str, list[tuple[float, float]]]], params: Params,
                weekly: bool = False, phase: str | None = None) -> str | None:
    """Port of EngineSelfEval.bestMethod: lowest typical |err| (the median, the
    mean on weekly-scale windows — EngineSelfEval.typicalError / headline_key),
    over `method_errors` (phase and recency, #305); ties within the band (1.5 pp,
    or `rl_tie_relative` of the best) to the simpler model; one floor for every model."""
    scored = []
    for mid, per_period in record.items():
        if len(per_period) < 2:
            continue
        errs = method_errors(per_period, params, phase)
        if not errs:
            continue
        scored.append((mid, typical(errs, weekly), MODEL_COMPLEXITY.get(mid, 3)))
    if not scored:
        return None
    best = min(scored, key=lambda x: x[1])
    band = best[1] * params.rl_tie_relative if params.rl_tie_relative else 1.5
    near = [x for x in scored if x[1] <= best[1] + band]
    return min(near, key=lambda x: (x[2], x[1]))[0]


# ---------------------------------------------------------------------------
# Scoring
# ---------------------------------------------------------------------------

def pinball(truth: float, pred: float, q: float) -> float:
    d = truth - pred
    return q * d if d >= 0 else (q - 1) * d


@dataclass
class CaseScore:
    cycle_index: int
    cut: float
    method: str
    abs_error: float
    covered80: bool | None       # None when no band was stated
    pinball_q10: float | None
    pinball_q90: float | None
    brier: float
    truth_hit: bool
    band_stated: bool
    cycle_start: float = 0.0      # for ordering cases across accounts (replay_accounts)
    claimed: bool = False         # the red "limit in …" evidence at this cut (hit_claimable)


# Score only the cases the readings show (#424), whatever GAPS says: the
# cycles whose end was seen and the cuts outside a gap. A forecast at a cut
# inside a gap was shown to nobody, and a censored cycle's final is a floor.
EVAL_CLEAN = True

_RESIDUALS: dict = {}


def replay_window(window: str, samples, activity_grid, params: Params,
                  conformal_mode: str = "auto", duration: float | None = None) -> list[CaseScore]:
    # Fixed windows resolve duration by name; scoped identities pass it in.
    if duration is None:
        duration = WINDOW_SECONDS[window]
    weekly = is_weekly_scale(duration)
    cycles = segment(samples, duration)
    completed = cycles[:-1] if cycles else []   # last group = current/live
    _RESIDUALS.clear()   # keyed by the cycles' identity: this call's only
    scores: list[CaseScore] = []
    # record[m][period_key] = [abs errors] — accumulated walk-forward.
    record: dict[str, dict[str, list[float]]] = {}

    for i, cyc in enumerate(completed):
        history = completed[:i]
        table = diurnal_rate_table(history, activity_grid)
        roster = model_roster(table)
        truth = cyc.final
        if truth <= 0:
            continue
        truth_hit = truth >= 99.5
        # What the record learns from (none on a censored cycle, with
        # GapRules.censor), and whether this cycle is scored at all: with
        # EVAL_CLEAN only where the readings show the meter, whatever the
        # pipeline's rules, so a before/after comparison scores the same cases.
        record_truth = cyc.graded_final()
        scored_cycle = not EVAL_CLEAN or cyc.graded_final(rule=True) is not None

        # Selection and the calibrator depend only on the record/history, not
        # the cut — resolve once per cycle (the walk over cuts is the hot loop).
        default = "diurnal-rate" if weekly else "recency-weighted"
        chosen_by_phase = {ph: best_method(record, params, weekly, ph) or default
                           for ph in ("early", "late")}
        chosen = chosen_by_phase["early"]
        # Calibrators for whichever model resolves at a cut, built on demand.
        residual_cache = {chosen: collect_residuals(roster[chosen], params, history, mode=conformal_mode)}

        for cf in (RL_CUT_FRACTIONS if scored_cycle else []):
            cut_now = cyc.cycle_start + cyc.duration * cf
            seen = cyc.graded_readings(cut_now)
            if seen is None or (EVAL_CLEAN and cyc.graded_readings(cut_now, rule=True) is None):
                continue
            partial = Partial(seen, cut_now, cyc.cycle_start, cyc.resets_at)
            ph = phase_of(cf)
            shown, proj = resolve_model(roster, chosen_by_phase[ph], partial, record, params, weekly, ph)
            if proj is None:
                continue
            if shown not in residual_cache:
                residual_cache[shown] = collect_residuals(roster[shown], params, history, mode=conformal_mode)
            residuals = residual_cache[shown]
            # The displayed value is both the point and the band's centre: the
            # residuals it's calibrated on are measured from it too.
            point = displayed_at_reset(proj, partial)

            strat = residuals.get(mode_stratum(conformal_mode, cf, cyc.cycle_start),
                                  residuals.get("pooled", []))
            lo = gated_quantile(strat, 0.1, params.conformal_min_residuals)
            hi = gated_quantile(strat, 0.9, params.conformal_min_residuals)
            band_stated = lo is not None and hi is not None
            # Scored as displayed (UsageIntelligenceEngine.clampPct with the
            # meter as the floor, #273): the band can't start below the usage
            # already recorded or end above 100. Unclamped, the same bands
            # scored 2.2x worse on pinball for mass outside the possible range.
            if band_stated:
                b_lo = min(100.0, max(partial.used_now, point + lo))
                b_hi = max(b_lo, min(100.0, max(partial.used_now, point + hi)))
            covered = (b_lo <= truth <= b_hi) if band_stated else None
            pb10 = pinball(truth, b_lo, 0.1) if band_stated else None
            pb90 = pinball(truth, b_hi, 0.9) if band_stated else None
            # Hit probability: weighted share of residual-shifted outcomes ≥100
            # (conformal predictive), falling back to the deterministic call.
            if kish_n(strat) >= params.conformal_min_residuals:
                total_w = sum(w for w, _ in strat)
                p_hit = sum(w for w, r in strat if point + r >= 100.0) / total_w
            else:
                p_hit = 1.0 if point >= 100.0 else 0.0
            raw_at_reset = proj(cyc.resets_at) + max(0.0, partial.used_now - proj(cut_now))
            claimed = hit_claimable(raw_at_reset, partial.used_now, lo)
            scores.append(CaseScore(i, cf, shown, abs(point - truth), covered,
                                    pb10, pb90, (p_hit - (1.0 if truth_hit else 0.0)) ** 2,
                                    truth_hit, band_stated, cyc.cycle_start, claimed))

        # After the cycle completes, extend every model's record (walk-forward).
        period_key = str(round(cyc.resets_at / 60) * 60)
        for mid, fit in (roster.items() if record_truth is not None else []):
            for cf in RL_CUT_FRACTIONS:
                cut_now = cyc.cycle_start + cyc.duration * cf
                seen = cyc.graded_readings(cut_now)
                if seen is None:
                    continue
                partial = Partial(seen, cut_now, cyc.cycle_start, cyc.resets_at)
                proj = fit(partial, params)
                if proj is None:
                    continue
                record.setdefault(mid, {}).setdefault(period_key, []).append(
                    (cf, abs(displayed_at_reset(proj, partial) - record_truth)))
    return scores


def grid_loader(conn: sqlite3.Connection):
    """`grid_for(account)` for replay_accounts: each account's own activity
    prior, read once ("" falls back to the all-accounts rollup)."""
    cache: dict[str, list[list[float]]] = {}

    def grid_for(acct: str) -> list[list[float]]:
        if acct not in cache:
            cache[acct] = load_activity_grid(conn, acct or None)
        return cache[acct]
    return grid_for


def replay_accounts(window: str, by_account: dict[str, list], grid_for, params: Params,
                    conformal_mode: str = "auto", duration: float | None = None) -> list[CaseScore]:
    """Replay each account on its own record and activity prior, as the app
    fits them (#303), and merge. `cycle_index` is renumbered in time order
    across accounts so the contiguous-fold split (sweep.fold_errors) stays
    chronological rather than interleaving accounts."""
    tagged = []
    for acct, samples in sorted(by_account.items()):
        for sc in replay_window(window, samples, grid_for(acct), params, conformal_mode, duration):
            tagged.append((acct, sc))
    order = {key: n for n, key in enumerate(sorted({(sc.cycle_start, acct, sc.cycle_index) for acct, sc in tagged}))}
    for acct, sc in tagged:
        sc.cycle_index = order[(sc.cycle_start, acct, sc.cycle_index)]
    return [sc for _, sc in tagged]


def summarize(scores: list[CaseScore]) -> dict:
    if not scores:
        return {"cases": 0}
    errs = sorted(s.abs_error for s in scores)
    n = len(errs)
    banded = [s for s in scores if s.covered80 is not None]
    out = {
        "cases": n,
        "medianAbsErrorPP": round(errs[n // 2] if n % 2 else (errs[n // 2 - 1] + errs[n // 2]) / 2, 2),
        "meanAbsErrorPP": round(sum(errs) / n, 2),
        "coverage80": round(sum(1 for s in banded if s.covered80) / len(banded), 3) if banded else None,
        "bandStatedShare": round(len(banded) / n, 3),
        "meanPinball": round(sum((s.pinball_q10 + s.pinball_q90) / 2 for s in banded) / len(banded), 3) if banded else None,
        "brier": round(sum(s.brier for s in scores) / n, 4),
        "capHitBaseRate": round(sum(1 for s in scores if s.truth_hit) / n, 3),
        # The red claim's evidence per cut (#304): how often a claim was right,
        # and how many cap hits were claimed.
        "claimPrecision": round(sum(1 for s in scores if s.claimed and s.truth_hit)
                                / max(1, sum(1 for s in scores if s.claimed)), 3),
        "claimRecall": round(sum(1 for s in scores if s.claimed and s.truth_hit)
                             / max(1, sum(1 for s in scores if s.truth_hit)), 3),
        "methodShare": {},
    }
    for s in scores:
        out["methodShare"][s.method] = out["methodShare"].get(s.method, 0) + 1
    out["methodShare"] = {k: round(v / n, 3) for k, v in
                          sorted(out["methodShare"].items(), key=lambda kv: -kv[1])}
    return out


PARITY_MODELS = ["linear-recent", "recency-weighted", "damped-acceleration", "saturating", "kalman-trend",
                 "recent-rate"]


def parity_fixture() -> dict:
    """Deterministic synthetic 5-hour cycles and the record rows this harness
    scores for them — what `EngineSelfEval.newOutcomesRL` must reproduce
    (RLDisplayedParityTests). The cycles exercise the three cases the display
    function exists for: a plain ramp, a late spike the smoothed fits sit
    under (anchor > 0), and a ramp whose raw line runs past 100 (clamp). And
    the reading gaps (#424): a climb across a 90-minute gap and readings that
    stop an hour before the reset, both graded only where read."""
    duration = WINDOW_SECONDS["five_hour"]
    step = 300.0
    base = 1_752_000_000.0
    shapes = [
        lambda f: 60.0 * f,                                   # plain ramp
        lambda f: 10.0 * f if f < 0.45 else 4.5 + 70.0 * (f - 0.45),  # late spike
        lambda f: min(100.0, 180.0 * f),                      # runs past the cap
        lambda f: 30.0 * f ** 0.5,                            # sparse polls from 4 min in: the 0% anchor
        lambda f: 4.0 * f if f < 0.5 else 40.0 + 20.0 * f,     # a climb across a gap (1 h to 2.5 h unread)
        lambda f: 70.0 * f,                                   # unread for the last hour
    ]
    cycles, rows = [], []
    for ci, shape in enumerate(shapes):
        start = base + ci * duration
        reset = start + duration
        if ci == 3:   # read every 6 minutes, first at +4 min (a background account)
            times = [start + 240 + k * 360 for k in range(int((duration - 240) / 360) + 1)]
        else:
            times = [start + k * step for k in range(int(duration / step) + 1)]
        if ci == 4:
            times = [t for t in times if not (start + 3600 < t < start + 9000)]
        elif ci == 5:
            times = [t for t in times if t <= start + 4 * 3600]
        samples = [(t, round(shape((t - start) / duration), 4)) for t in times]
        cyc = Cycle(samples, start, reset)
        cycles.append({"cycleStart": start, "resetsAt": reset, "samples": samples})
        roster = model_roster(None)
        if cyc.graded_final() is None:
            continue
        for cf in RL_CUT_FRACTIONS:
            now = start + duration * cf
            seen = cyc.graded_readings(now)
            if seen is None:
                continue
            partial = Partial(seen, now, start, reset)
            for mid in PARITY_MODELS:
                proj = roster[mid](partial, Params())
                if proj is None:
                    continue
                rows.append({"cycle": ci, "bucket": rl_bucket(cf), "method": mid,
                             "predicted": displayed_at_reset(proj, partial), "truth": cyc.final})
    return {"_comment": "Generated by `uv run pacer_replay.py --emit-parity-fixture`. "
                        "Regenerate when the record's scoring changes; the Swift test pins it.",
            "bucketVersion": RL_BUCKET_VERSION, "cycles": cycles, "rows": rows}


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--emit-parity-fixture", metavar="PATH",
                    help="write the Swift parity fixture (synthetic cycles; no store needed) and exit")
    ap.add_argument("--store", help="path to pacer.sqlite (default: app group)")
    ap.add_argument("--window", choices=["five_hour", "seven_day"], help="one window only")
    ap.add_argument("--source", default="rate", choices=["rate", "usagelimit"],
                    help="'rate' = fixed 5h/7d (ZRATELIMITSAMPLE); "
                         "'usagelimit' = scoped per-model windows (ZUSAGELIMITSAMPLE)")
    ap.add_argument("--identity", help="one scoped identity only (with --source usagelimit)")
    ap.add_argument("--conformal-mode", default="auto",
                    choices=["auto", "cuts", "block", "cut-matched", "recency"],
                    help="calibration experiment (see collect_residuals; 'auto' = shipping behavior)")
    ap.add_argument("--json", action="store_true", help="machine-readable output")
    args = ap.parse_args()

    if args.emit_parity_fixture:
        Path(args.emit_parity_fixture).write_text(json.dumps(parity_fixture(), indent=1) + "\n")
        return

    conn = open_copy(locate_store(args.store))
    grid_for = grid_loader(conn)
    params = Params()
    report = {"paramsVersion": params.version_tag(), "params": params.canonical(),
              "conformalMode": args.conformal_mode, "source": args.source, "windows": {}}

    if args.source == "usagelimit":
        # Scoped per-model windows through the SAME pipeline as the fixed ones,
        # duration resolved per identity (group hint + reset-spacing fallback).
        idents = scoped_identities(conn)
        if args.identity:
            idents = [t for t in idents if t[0] == args.identity]
        if not idents:
            msg = ("no scoped identities in ZUSAGELIMITSAMPLE — the scoped-window "
                   "feature hasn't populated this store yet")
            print(json.dumps({**report, "note": msg}, indent=2) if args.json else msg)
            return
        for identity, label, dur in idents:
            scores = replay_accounts(identity, usagelimit_samples_by_account(conn, identity), grid_for, params,
                                   conformal_mode=args.conformal_mode, duration=dur)
            report["windows"][f"{label} [{identity}]"] = summarize(scores)
        if args.json:
            print(json.dumps(report, indent=2)); return
        print(f"params {report['paramsVersion']}  ({report['params']})  source=usagelimit\n")
        for w, s in report["windows"].items():
            print(f"[{w}]  cases={s.get('cases', 0)}")
            for k, v in s.items():
                if k != "cases":
                    print(f"  {k:>20}: {v}")
            print()
        return

    for window in ([args.window] if args.window else ["five_hour", "seven_day"]):
        scores = replay_accounts(window, rate_samples_by_account(conn, window), grid_for, params,
                                 conformal_mode=args.conformal_mode)
        report["windows"][window] = summarize(scores)
    if args.json:
        print(json.dumps(report, indent=2))
        return
    print(f"params {report['paramsVersion']}  ({report['params']})\n")
    for window, s in report["windows"].items():
        print(f"[{window}]  cases={s.get('cases', 0)}")
        for k, v in s.items():
            if k != "cases":
                print(f"  {k:>20}: {v}")
        print()


if __name__ == "__main__":
    main()
