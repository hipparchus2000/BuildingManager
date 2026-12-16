#!/usr/bin/env python3
"""
BuildingManager — fitted-data pipeline: merged meter CSV -> fit JSON.

Standard library only (no matplotlib/numpy). This is the one-command
refit path for when enough half-hourly data has accumulated:

    python3 fit_report.py --bright /path/to/bright_merged.csv
    python3 fit_report.py --bright merged.csv --tin tuya.csv \
        --tin-device front --out output/fit_report.json

Input CSV (Bright/Glowmarkt merged export):
    timestamp_utc,gas_kwh_30m,elec_kwh_30m,t_out_c
Blank gas = not yet reported, NOT zero; those rows are dropped.
Optional Tin CSV: generic timestamp_utc,t_in_c, or a Tuya recorder
export timestamp,device,temp_c (pick the thermostat/front room with
--tin-device; other rooms are offsets, never a house mean).

Model: the same two-state (air + stone fabric) thermostat model as
gas_model.py — gas is the dependent variable, front-room Tin tends to
the setpoint:

    Ca dTa/dt = eta*P_gas + Q_gains - H*(Ta-Tf) - UAa*(Ta-Tout)
    Cf dTf/dt =                     H*(Ta-Tf) - UAf*(Tf-Tout)
    UA_total  = UAa + H*UAf/(H+UAf)

gas_model.py searches the full (UAa, UAf, H, Ca, Cf) grid with
per-window setpoint descent for every combination, which takes
minutes and, in the flat valley of a short/mild dataset, wanders.
This script instead profiles a constrained family: the prior shape
(UAa 100, UAf 150, H 800 W/K) scaled by one factor, crossed with
Ca/Cf/initial-temperature grids. The best few combinations at each
scale then get per-window setpoint coordinate descent. That is fast
(seconds), and the profile of objective vs UA_total is the honest
uncertainty statement: the reported interval is every UA whose best
objective is within 5% (and 10%) of the overall best. A flat profile
= not identifiable, whatever the point estimate says.

Status labelling: the fit is "preliminary" until the data span at
least 14 days of gas, include at least 48 hours below 5 C outside,
and the 5% UA profile interval is narrower than 60% of the estimate.
eta (boiler efficiency, 0.90) is always ASSUMED — it is confounded
with the capacitances. DHW/cooking gas is assumed 0 unless
--dhw-kwh-day is set.

Output JSON (default output/fit_report.json, gitignored) is what
gui.py consumes to display fitted UA/tau instead of guesses. It
contains daily meter totals, so treat it as private local data:
never commit it or the input CSV.

Self-test with synthetic known-truth data (no private data needed):
    python3 fit_report.py --self-test
    python3 fit_report.py --sample-data /tmp/sample_merged.csv
"""
import argparse
import csv
import json
import math
import os
import sys
from collections import defaultdict
from datetime import datetime, timedelta, timezone

HERE = os.path.dirname(os.path.abspath(__file__))
# Prior shape from the preliminary stored fit; scaled as a family.
PRIOR = dict(UAa=100.0, UAf=150.0, H=800.0)
SCALES = (0.25, 0.35, 0.5, 0.7, 0.85, 1.0, 1.15, 1.3, 1.5, 1.75, 2.0, 2.4)
CA_GRID = (3.0, 6.0, 10.0, 16.0)          # MJ/K, fast/air
CF_GRID = (20.0, 40.0, 60.0, 100.0, 160.0, 240.0)  # MJ/K, slow/fabric
TA0_GRID = (14.5, 16.5, 19.0)
SETPOINT_CANDIDATES = (14.0, 15.0, 16.0, 17.0, 18.0, 19.0, 20.0, 21.0)


def parse_ts(s):
    s = s.strip().replace("Z", "+00:00")
    dt = datetime.fromisoformat(s)
    return dt if dt.tzinfo else dt.replace(tzinfo=timezone.utc)


def load_merged(path):
    rows = []
    with open(path, newline="") as f:
        for r in csv.DictReader(f):
            if r.get("gas_kwh_30m") in (None, ""):
                continue  # not reported yet, not zero
            rows.append(dict(
                t=parse_ts(r["timestamp_utc"]),
                gas=float(r["gas_kwh_30m"]),
                elec=float(r.get("elec_kwh_30m") or 0.0),
                tout=float(r["t_out_c"]),
                solar=float(r["solar_w"]) if r.get("solar_w") else 0.0,
                tin=None))
    rows.sort(key=lambda r: r["t"])
    return rows


def load_all_rows(path):
    """Every row incl. blank-gas, for the data-accumulation summary."""
    n = elec_n = 0
    elec_total = 0.0
    first = last = None
    with open(path, newline="") as f:
        for r in csv.DictReader(f):
            n += 1
            first = first or r["timestamp_utc"]
            last = r["timestamp_utc"]
            if r.get("elec_kwh_30m") not in (None, ""):
                elec_n += 1
                elec_total += float(r["elec_kwh_30m"])
    return dict(rows=n, first=first, last=last,
                elec_rows=elec_n, elec_kwh_total=round(elec_total, 2))


def load_tin(path, device=None):
    by_t = defaultdict(list)
    with open(path, newline="") as f:
        for r in csv.DictReader(f):
            ts = r.get("timestamp_utc") or r.get("timestamp")
            if not ts:
                continue
            if r.get("t_in_c") not in (None, ""):
                by_t[parse_ts(ts)].append(float(r["t_in_c"]))
            elif r.get("temp_c") not in (None, "", "None"):
                if device and device.lower() not in (r.get("device") or "").lower():
                    continue
                by_t[parse_ts(ts)].append(float(r["temp_c"]))
    return sorted((t, sum(v) / len(v)) for t, v in by_t.items())


def attach_tin(rows, tin_series, max_gap_h=1.0):
    if not tin_series:
        return 0
    n = j = 0
    for r in rows:
        while j + 1 < len(tin_series) and \
                abs((tin_series[j + 1][0] - r["t"]).total_seconds()) <= \
                abs((tin_series[j][0] - r["t"]).total_seconds()):
            j += 1
        if abs((tin_series[j][0] - r["t"]).total_seconds()) <= max_gap_h * 3600:
            r["tin"] = tin_series[j][1]
            n += 1
    return n


def heating_windows(rows, thresh=0.05):
    """Contiguous gas-burst windows (allow one zero half-hour inside)."""
    win, w, gap = [-1] * len(rows), -1, 99
    for i, r in enumerate(rows):
        if r["gas"] > thresh:
            if gap > 1:
                w += 1
            win[i], gap = w, 0
        else:
            gap += 1
            if gap <= 1 and w >= 0:
                win[i] = w
    return win, w + 1


def derived(p):
    ua_tot = p["UAa"] + p["H"] * p["UAf"] / (p["H"] + p["UAf"])
    tau_fast_h = p["Ca_mj"] * 1e6 / (p["H"] + p["UAa"]) / 3600
    tau_slow_d = p["Cf_mj"] * 1e6 / (p["UAf"] + p["H"] * p["UAa"]
                                     / (p["H"] + p["UAa"])) / 86400
    return ua_tot, tau_fast_h, tau_slow_d


class Model:
    """Precomputed arrays + fast two-state simulation (15-min Euler)."""

    def __init__(self, rows, win, eta=0.90, dhw_kwh_day=0.0, spots=()):
        self.rows, self.win, self.eta = rows, win, eta
        self.dhw = dhw_kwh_day / 48.0
        self.tout = [r["tout"] for r in rows]
        self.gas = [r["gas"] for r in rows]
        self.gains = [0.9 * r["elec"] * 2000.0 + r.get("solar", 0.0)
                      for r in rows]
        self.tin = [r["tin"] for r in rows]
        self.has_tin = any(v is not None for v in self.tin)
        # spot anchors: (row index, measured front-room Tin)
        self.spots = [(min(range(len(rows)),
                            key=lambda i: abs((rows[i]["t"] - ts).total_seconds())),
                       val) for ts, val in spots]

    def simulate(self, p, sets, want_series=False, want_states=False):
        UAa, UAf, H = p["UAa"], p["UAf"], p["H"]
        Ca, Cf = p["Ca_mj"] * 1e6, p["Cf_mj"] * 1e6
        ta, tf = p["ta0"], p["tf0"]
        eta, dhw = self.eta, self.dhw
        sse = tin_sse = 0.0
        tin_n = 0
        series = [] if want_series else None
        states = [] if want_states else None
        spot_ta = {}
        spot_idx = {i for i, _ in self.spots}
        for i in range(len(self.rows)):
            if want_states:
                states.append((ta, tf))
            tout, gains = self.tout[i], self.gains[i]
            w = self.win[i]
            tset = sets[w] if w >= 0 else None
            gas = 0.0
            for _ in range(2):  # 2 x 15-min substeps per half hour
                if tset is not None:
                    ff = 0.3 * (UAa + H) * max(0.0, tset - tout)
                    ph = ff + 2500.0 * (tset - ta)
                    ph = 0.0 if ph < 0.0 else (14000.0 if ph > 14000.0 else ph)
                else:
                    ph = 0.0
                gas += ph / eta * 900.0 / 3.6e6
                dta = 900.0 * (ph + gains - H * (ta - tf)
                               - UAa * (ta - tout)) / Ca
                dtf = 900.0 * (H * (ta - tf) - UAf * (tf - tout)) / Cf
                ta += dta
                tf += dtf
            gas += dhw
            sse += (gas - self.gas[i]) ** 2
            if self.tin[i] is not None:
                tin_sse += (ta - self.tin[i]) ** 2
                tin_n += 1
            if i in spot_idx:
                spot_ta[i] = ta
            if want_series:
                series.append(dict(t=self.rows[i]["t"], ta=ta, tf=tf,
                                   tset=tset, gas_model=gas,
                                   gas=self.gas[i], tout=tout))
        rmse = math.sqrt(sse / len(self.rows))
        objective = rmse
        if tin_n:
            objective += 0.5 * math.sqrt(tin_sse / tin_n)
        elif self.spots:
            objective += sum(0.2 * abs(spot_ta[i] - v)
                             for i, v in self.spots)
        if want_states:
            return objective, rmse, series, states
        return objective, rmse, series

    def segment_sse(self, p, sets, start, end, ta, tf):
        """Gas SSE over rows[start:end] from a cached state. Used for
        setpoint descent: a window's setpoint mostly affects that
        window plus the following day, so trial setpoints are scored
        locally instead of re-simulating the whole series. The final
        objective for the chosen setpoints is always the exact
        full-series simulation."""
        UAa, UAf, H = p["UAa"], p["UAf"], p["H"]
        Ca, Cf = p["Ca_mj"] * 1e6, p["Cf_mj"] * 1e6
        sse = 0.0
        for i in range(start, end):
            tout, gains = self.tout[i], self.gains[i]
            w = self.win[i]
            tset = sets[w] if w >= 0 else None
            gas = 0.0
            for _ in range(2):
                if tset is not None:
                    ff = 0.3 * (UAa + H) * max(0.0, tset - tout)
                    ph = ff + 2500.0 * (tset - ta)
                    ph = 0.0 if ph < 0.0 else (14000.0 if ph > 14000.0 else ph)
                else:
                    ph = 0.0
                gas += ph / self.eta * 900.0 / 3.6e6
                dta = 900.0 * (ph + gains - H * (ta - tf)
                               - UAa * (ta - tout)) / Ca
                dtf = 900.0 * (H * (ta - tf) - UAf * (tf - tout)) / Cf
                ta += dta
                tf += dtf
            sse += (gas + self.dhw - self.gas[i]) ** 2
        return sse


def descend_setpoints(model, p, nw, rounds=2):
    """Per-window setpoint coordinate descent, scored on the window
    plus a 24 h tail from the cached state at the window start
    (exact full objective recomputed after each accepted change)."""
    sets = [19.0] * nw
    spans = []
    for b in range(nw):
        idx = [i for i, w in enumerate(model.win) if w == b]
        spans.append((idx[0], min(len(model.rows), idx[-1] + 1 + 48)))
    cur, rmse, series, states = model.simulate(
        p, sets, want_series=True, want_states=True)
    for _ in range(rounds):
        improved = False
        for b, (start, end) in enumerate(spans):
            base = sum((series[i]["gas_model"] - model.gas[i]) ** 2
                       for i in range(start, end))
            best_s, best_sse = sets[b], base
            for cand in SETPOINT_CANDIDATES:
                if cand == sets[b]:
                    continue
                trial = sets[:]
                trial[b] = cand
                sse = model.segment_sse(p, trial, start, end,
                                        *states[start])
                if sse < best_sse - 1e-9:
                    best_s, best_sse = cand, sse
            if best_s != sets[b]:
                sets[b] = best_s
                improved = True
                cur, rmse, series, states = model.simulate(
                    p, sets, want_series=True, want_states=True)
        if not improved:
            break
    return cur, rmse, sets


def fit(model, nw, keep_per_scale=5):
    """Stage A: full constrained grid, setpoints fixed at 19 C.
    Stage B: setpoint descent for the best few at each UA scale, so
    the UA profile is compared like-for-like."""
    stage_a = defaultdict(list)
    for scale in SCALES:
        for ca in CA_GRID:
            for cf in CF_GRID:
                for ta0 in TA0_GRID:
                    p = dict(UAa=PRIOR["UAa"] * scale,
                             UAf=PRIOR["UAf"] * scale, H=PRIOR["H"],
                             Ca_mj=ca, Cf_mj=cf, ta0=ta0, tf0=ta0)
                    obj, _, _ = model.simulate(p, [19.0] * nw)
                    stage_a[scale].append((obj, p))
    candidates = []
    for scale, lst in stage_a.items():
        lst.sort(key=lambda x: x[0])
        candidates.extend(p for _, p in lst[:keep_per_scale])
    results = []
    for p in candidates:
        obj, rmse, sets = descend_setpoints(model, p, nw)
        ua_tot, tau_f, tau_s = derived(p)
        results.append(dict(objective=obj, rmse=rmse, params=p, sets=sets,
                            ua_total=ua_tot, tau_fast_h=tau_f,
                            tau_slow_days=tau_s))
    results.sort(key=lambda r: r["objective"])
    return results


def profile_interval(results, frac):
    """UA / tau_slow ranges whose best objective is within frac of best."""
    best = results[0]["objective"]
    near = [r for r in results if r["objective"] <= best * (1 + frac)]
    return ([round(min(r["ua_total"] for r in near)),
             round(max(r["ua_total"] for r in near))],
            [round(min(r["tau_slow_days"] for r in near), 2),
             round(max(r["tau_slow_days"] for r in near), 2)])


def summarise_data(rows, all_rows, n_tin, nw):
    touts = [r["tout"] for r in rows]
    span_days = (rows[-1]["t"] - rows[0]["t"]).total_seconds() / 86400
    daily = defaultdict(float)
    for r in rows:
        daily[r["t"].date()] += r["gas"]
    return dict(
        merged_rows=all_rows["rows"],
        merged_first=all_rows["first"], merged_last=all_rows["last"],
        gas_rows=len(rows),
        gas_first=rows[0]["t"].isoformat(), gas_last=rows[-1]["t"].isoformat(),
        gas_span_days=round(span_days, 2),
        gas_kwh_total=round(sum(r["gas"] for r in rows), 2),
        elec_rows=all_rows["elec_rows"],
        elec_kwh_total=all_rows["elec_kwh_total"],
        tout_min_c=min(touts), tout_max_c=max(touts),
        tout_mean_c=round(sum(touts) / len(touts), 2),
        cold_hours_below_5c=sum(1 for t in touts if t < 5.0) / 2.0,
        cold_hours_below_0c=sum(1 for t in touts if t < 0.0) / 2.0,
        tin_points=n_tin, heating_windows=nw,
        gas_days_present=len(daily))


def status_and_reasons(data, ua_interval_5, ua_total):
    reasons = []
    if data["gas_span_days"] < 14:
        reasons.append(f"only {data['gas_span_days']:.1f} days of gas "
                       "(want >=14)")
    if data["cold_hours_below_5c"] < 48:
        reasons.append(f"only {data['cold_hours_below_5c']:.0f} h below "
                       "5 C outside (want >=48 h cold weather)")
    width = (ua_interval_5[1] - ua_interval_5[0]) / max(ua_total, 1)
    if width > 0.6:
        reasons.append(f"UA profile interval is wide "
                       f"({ua_interval_5[0]}-{ua_interval_5[1]} W/K, "
                       f"{width:.0%} of estimate) — flat valley")
    if not data["tin_points"]:
        reasons.append("no internal-temperature series (front-room Tin "
                       "is what separates fast/slow taus)")
    return ("preliminary" if reasons else "fitted"), reasons


def build_report(bright_path, tin_path=None, tin_device=None, eta=0.90,
                 dhw_kwh_day=0.0, spots=()):
    rows = load_merged(bright_path)
    if len(rows) < 48:
        raise SystemExit(f"only {len(rows)} gas rows in {bright_path}; "
                         "not enough to fit")
    n_tin = attach_tin(rows, load_tin(tin_path, tin_device)) if tin_path else 0
    win, nw = heating_windows(rows)
    model = Model(rows, win, eta=eta, dhw_kwh_day=dhw_kwh_day, spots=spots)
    results = fit(model, nw)
    best = results[0]
    ua5, tau5 = profile_interval(results, 0.05)
    ua10, tau10 = profile_interval(results, 0.10)
    profile = {}
    for r in results:  # best objective per rounded UA_total
        key = str(round(r["ua_total"] / 25) * 25)
        profile[key] = min(profile.get(key, 9e9), round(r["objective"], 4))
    _, _, series = model.simulate(best["params"], best["sets"],
                                  want_series=True)
    daily = defaultdict(lambda: [0.0, 0.0])
    for o in series:
        daily[o["t"].date()][0] += o["gas"]
        daily[o["t"].date()][1] += o["gas_model"]
    data = summarise_data(rows, load_all_rows(bright_path), n_tin, nw)
    status, reasons = status_and_reasons(data, ua5, best["ua_total"])
    return dict(
        schema_version=1,
        generated_at=datetime.now(timezone.utc).isoformat(),
        status=status, status_reasons=reasons,
        data=data,
        fit=dict(
            UA_total_W_per_K=round(best["ua_total"], 1),
            UA_profile_interval_5pct_W_per_K=ua5,
            UA_profile_interval_10pct_W_per_K=ua10,
            tau_fast_h=round(best["tau_fast_h"], 2),
            tau_slow_days=round(best["tau_slow_days"], 2),
            tau_slow_profile_interval_5pct_days=tau5,
            tau_slow_profile_interval_10pct_days=tau10,
            params={k: round(v, 3) for k, v in best["params"].items()},
            eta_assumed=eta, dhw_kwh_day_assumed=dhw_kwh_day,
            setpoints_c=best["sets"],
            gas_rmse_kwh_30m=round(best["rmse"], 3),
            objective=round(best["objective"], 4),
            profile_by_UA_total=dict(sorted(profile.items(),
                                            key=lambda kv: int(kv[0]))),
            daily={str(d): dict(actual=round(v[0], 2),
                                model=round(v[1], 2))
                   for d, v in sorted(daily.items())}),
        notes=["eta assumed, confounded with capacitances",
               "setpoints inferred per gas-burst window; supply the real "
               "timer schedule for forecasting",
               "contains daily meter totals: private, do not commit"])


def print_report(rep):
    d, f = rep["data"], rep["fit"]
    print(f"Data: {d['gas_rows']} gas rows {d['gas_first']} .. "
          f"{d['gas_last']} ({d['gas_span_days']:.1f} days, "
          f"{d['gas_kwh_total']:.1f} kWh gas; elec {d['elec_rows']} rows, "
          f"{d['elec_kwh_total']:.1f} kWh)")
    print(f"Tout {d['tout_min_c']:.1f}..{d['tout_max_c']:.1f} C "
          f"(mean {d['tout_mean_c']:.1f}), "
          f"{d['cold_hours_below_5c']:.0f} h below 5 C, "
          f"Tin points {d['tin_points']}, "
          f"heating windows {d['heating_windows']}")
    print(f"Fit ({rep['status']}): UA_total {f['UA_total_W_per_K']:.0f} W/K "
          f"(5% profile {f['UA_profile_interval_5pct_W_per_K'][0]}-"
          f"{f['UA_profile_interval_5pct_W_per_K'][1]}, 10% "
          f"{f['UA_profile_interval_10pct_W_per_K'][0]}-"
          f"{f['UA_profile_interval_10pct_W_per_K'][1]}), "
          f"tau_fast {f['tau_fast_h']:.1f} h, "
          f"tau_slow {f['tau_slow_days']:.1f} days "
          f"(5% {f['tau_slow_profile_interval_5pct_days'][0]}-"
          f"{f['tau_slow_profile_interval_5pct_days'][1]} d), "
          f"eta {f['eta_assumed']} assumed")
    print(f"Gas RMSE {f['gas_rmse_kwh_30m']:.2f} kWh/30min; "
          f"setpoints {f['setpoints_c']}")
    for day, v in f["daily"].items():
        print(f"  {day}: actual {v['actual']:.2f} kWh, "
              f"model {v['model']:.2f} kWh")
    print("Profile objective by UA_total: " + ", ".join(
        f"~{k} W/K:{v:.3f}" for k, v in f["profile_by_UA_total"].items()))
    if rep["status_reasons"]:
        print("Preliminary because: " + "; ".join(rep["status_reasons"]))


# ---------------------------------------------------------- synthetic data
SAMPLE_PARAMS = dict(UAa=90.0, UAf=130.0, H=800.0, Ca_mj=8.0, Cf_mj=70.0,
                     ta0=15.0, tf0=15.0)


def write_sample_data(path, days=21):
    """Synthetic merged CSV from known params: cold weather, daily
    timer 07:00-09:00 + 16:00-22:30 at 20 C, deterministic noise.
    Known truth: UA_total = 90 + 800*130/930 = 201.8 W/K."""
    start = datetime(2026, 1, 5, tzinfo=timezone.utc)
    rows, win, sets = [], [], []
    for i in range(days * 48):
        t = start + timedelta(minutes=30 * i)
        tout = 2.5 + 2.5 * math.sin(i / 48 * 2 * math.pi - 1.0) \
            + 1.5 * math.sin(i / 173.0)
        rows.append(dict(t=t, gas=0.0, elec=0.03, tout=round(tout, 2),
                         solar=0.0, tin=None))
        mins = t.hour * 60 + t.minute
        on = (7 * 60 <= mins < 9 * 60) or (16 * 60 <= mins < 22 * 60 + 30)
        if on and (not win or win[-1] < 0):
            sets.append(20.0)
        win.append(len(sets) - 1 if on else -1)
    model = Model(rows, win)
    _, _, series = model.simulate(SAMPLE_PARAMS, sets, want_series=True)
    with open(path, "w", newline="") as f:
        w = csv.writer(f)
        w.writerow(["timestamp_utc", "gas_kwh_30m", "elec_kwh_30m",
                    "t_out_c"])
        for i, (r, o) in enumerate(zip(rows, series)):
            noise = 1.0 + 0.05 * math.sin(i * 12.9898)  # deterministic
            w.writerow([r["t"].isoformat(),
                        round(o["gas_model"] * noise, 3), 0.03, r["tout"]])
    ua, tau_f, tau_s = derived(SAMPLE_PARAMS)
    return ua, tau_f, tau_s


def self_test():
    import tempfile
    with tempfile.TemporaryDirectory() as td:
        sample = os.path.join(td, "sample_merged.csv")
        ua_true, tau_f_true, tau_s_true = write_sample_data(sample)
        rep = build_report(sample)
        print_report(rep)
        ua = rep["fit"]["UA_total_W_per_K"]
        lo, hi = rep["fit"]["UA_profile_interval_10pct_W_per_K"]
        print(f"Known truth: UA {ua_true:.0f} W/K, tau_fast "
              f"{tau_f_true:.1f} h, tau_slow {tau_s_true:.1f} d")
        ok = abs(ua - ua_true) / ua_true < 0.35 and lo <= ua_true <= hi
        print("SELF-TEST " + ("PASS" if ok else "FAIL")
              + f": recovered UA {ua:.0f} W/K, 10% interval {lo}-{hi}")
        return 0 if ok else 1


def main(argv=None):
    ap = argparse.ArgumentParser(
        description="Fit UA/tau from merged half-hourly meter CSV; "
                    "write GUI-consumable JSON (stdlib only)")
    ap.add_argument("--bright", default=os.environ.get(
        "BUILDINGMANAGER_BRIGHT_CSV"),
        help="merged CSV path (or env BUILDINGMANAGER_BRIGHT_CSV)")
    ap.add_argument("--tin", default=None)
    ap.add_argument("--tin-device", default=None,
                    help="substring of thermostat/front-room device name")
    ap.add_argument("--eta", type=float, default=0.90)
    ap.add_argument("--dhw-kwh-day", type=float, default=0.0)
    ap.add_argument("--spot", action="append", default=[],
                    metavar="ISO_TS=TIN_C",
                    help="measured front-room Tin anchor, repeatable")
    ap.add_argument("--out", default=os.path.join(HERE, "output",
                                                  "fit_report.json"))
    ap.add_argument("--sample-data", metavar="PATH",
                    help="write synthetic known-truth merged CSV and exit")
    ap.add_argument("--self-test", action="store_true")
    args = ap.parse_args(argv)
    if args.sample_data:
        ua, tau_f, tau_s = write_sample_data(args.sample_data)
        print(f"Wrote {args.sample_data} (known truth UA {ua:.0f} W/K, "
              f"tau_fast {tau_f:.1f} h, tau_slow {tau_s:.1f} d)")
        return 0
    if args.self_test:
        return self_test()
    if not args.bright:
        ap.error("--bright PATH required (or BUILDINGMANAGER_BRIGHT_CSV)")
    spots = []
    for s in args.spot:
        ts, val = s.rsplit("=", 1)
        spots.append((parse_ts(ts), float(val)))
    rep = build_report(args.bright, args.tin, args.tin_device,
                       eta=args.eta, dhw_kwh_day=args.dhw_kwh_day,
                       spots=spots)
    print_report(rep)
    os.makedirs(os.path.dirname(os.path.abspath(args.out)), exist_ok=True)
    with open(args.out, "w") as f:
        json.dump(rep, f, indent=2)
    print(f"Wrote {args.out} (private daily totals inside — do not commit)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
