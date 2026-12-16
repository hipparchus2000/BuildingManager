#!/usr/bin/env python3
"""
System identification for the stone house — "thermal porosity".

the occupant's phrase was "thermal porosity"; what this actually estimates is
the house's heat-loss coefficient UA (W/K — how leaky it is) and its
effective thermal mass C (J/K — how much heat the stone stores),
from energy in, inside temp and outside temp.

Grey-box model (single zone):
    dT_in/dt = ( Q_heat - UA * (T_in - T_out) ) / C
where Q_heat is the heat delivered by the boiler (W), T_in / T_out in C.

Discretised over one step dt:
    dT = dt * (Q - UA*dT_out) / C
       = (dt/C) * Q  -  (dt*UA/C) * (T_in - T_out)
so with y = dT, x1 = Q*dt, x2 = -(T_in - T_out)*dt, a linear least
squares fit y = a*x1 + b*x2 gives:
    C  = 1/a          (J/K)
    UA = b/a          (W/K)
    tau = C/UA        (seconds; the house time constant)

Two uses:
  1. --known-truth : generate a single-zone house with KNOWN UA and C,
     simulate it (with sensor noise), fit it, and show how well the
     fit recovers the known values. This validates the method before
     trusting it on real data.
  2. --csv <timeseries.csv> : fit the living-room series from a sim.py
     run. That gives the *effective* single-zone UA/C of the 4-room
     simulated house (there is no single "true" value to compare with
     — the sim is 4 rooms, not 1 zone — so this reports fit quality
     R^2 and the effective tau, not a recovery error).

Usage:
    python3 identify.py --known-truth
    python3 identify.py --csv output/day_out_dog_home_timeseries.csv
    python3 identify.py --known-truth --ua 350 --c-mj 45 --noise 0.05

In the real house this is how the LLM would learn the house (see
README § "Learning the house"): start with a rough UA/C, refine it
from real Tuya temps + energy supplier smart-meter energy + outside temp, then
use the learned model to predict pre-heat lead time instead of
guessing it. No hardware, no account access here — simulated data only.
"""
import argparse
import csv
import json
import math
import os
import random

import numpy as np


def fit_ua_c(hours, t_in, t_out, q_w):
    """Least-squares fit of UA (W/K) and C (J/K). Returns dict."""
    hours = np.asarray(hours, float)
    t_in = np.asarray(t_in, float)
    t_out = np.asarray(t_out, float)
    q_w = np.asarray(q_w, float)
    dt_s = np.diff(hours) * 3600.0
    y = np.diff(t_in)                       # dT over the step
    x1 = q_w[:-1] * dt_s                    # Q * dt
    x2 = -(t_in[:-1] - t_out[:-1]) * dt_s   # -(T_in - T_out) * dt
    X = np.column_stack([x1, x2])
    coef, *_ = np.linalg.lstsq(X, y, rcond=None)
    a, b = coef
    y_hat = X @ coef
    ss_res = float(np.sum((y - y_hat) ** 2))
    ss_tot = float(np.sum((y - np.mean(y)) ** 2))
    r2 = 1 - ss_res / ss_tot if ss_tot > 0 else float("nan")
    C = 1.0 / a if a > 0 else float("nan")
    UA = b / a if a > 0 else float("nan")
    return {"UA_W_per_K": round(float(UA), 1),
            "C_MJ_per_K": round(float(C) / 1e6, 2),
            "tau_hours": round(float(C / UA) / 3600.0, 1) if UA > 0 else float("nan"),
            "R2": round(float(r2), 4),
            "n_steps": int(len(y)),
            "a_1_over_C": float(a), "b_UA_over_C": float(b)}


def generate_known_truth(ua=250.0, c_mj=30.0, days=7, noise=0.05, seed=7):
    """Single-zone house with KNOWN UA/C, heated on a timer, December
    weather. Returns (hours, t_in, t_out, q_w)."""
    rng = random.Random(seed)
    C = c_mj * 1e6
    dt_h, steps = 10 / 60.0, int(days * 24 * 6)
    t_in, t_out = 18.0, 0.0
    hours, tin, tout, qw = [], [], [], []
    for step in range(steps):
        h = step * dt_h
        # outside: coastal Wales December, 5 +/- 2 C diurnal, cold snap day 4
        outside = 5.0 + 2.0 * math.sin((h - 9.0) / 24.0 * 2 * math.pi)
        if 72 <= h < 96:
            outside -= 3.0
        hod = h % 24
        demand = 7 <= hod < 9 or 16 <= hod < 22.5
        # boiler modulates 5-15 kW heat, like sim.py
        q = 0.0
        if demand:
            gap = max(0.0, 20.5 - t_in)
            q = min(15.0, max(5.0, 5.0 + 10.0 * gap / 3.0)) * 1000.0
        dt_s = dt_h * 3600.0
        t_in += dt_s * (q - ua * (t_in - outside)) / C
        hours.append(h)
        tin.append(t_in + rng.gauss(0, noise))   # sensor noise, like a Tuya sensor
        tout.append(outside)
        qw.append(q)
    return hours, tin, tout, qw


def aggregate(hours, t_in, t_out, q_w, step_hours=1.0):
    """Average the series into step_hours bins. 10-min temperature steps
    are tiny next to sensor noise, so the raw fit has a low R² even
    when UA/C recover well; hourly aggregation raises R² a lot
    (0.58 -> 0.94 in the known-truth test) at the cost of a somewhat
    larger UA/C error (~10% instead of ~2%). For real Tuya data
    (2-hourly, +/-0.1 C) aggregation is essential."""
    if step_hours <= 0:
        return hours, t_in, t_out, q_w
    n = max(1, int(round(step_hours * 6)))  # data are 10-min steps
    # Bin START temperatures (not bin means — averaging T_in smooths
    # the step and biases C upwards), mean Q and mean T_out per bin.
    out = ([], [], [], [])
    for i in range(0, len(hours) - n + 1, n):
        out[0].append(float(hours[i]))
        out[1].append(float(t_in[i]))
        out[2].append(float(np.mean(t_out[i:i + n])))
        out[3].append(float(np.mean(q_w[i:i + n])))
    return out


def fit_csv(path):
    with open(path, newline="") as f:
        rows = list(csv.DictReader(f))
    hours = [float(r["hour"]) for r in rows]
    t_in = [float(r["living_c"]) for r in rows]
    t_out = [float(r["outside_c"]) for r in rows]
    # heat delivered (kW) — the sim logs heat_kw per step
    q_w = [float(r["heat_kw"]) * 1000.0 for r in rows]
    return fit_ua_c(hours, t_in, t_out, q_w)


def main():
    ap = argparse.ArgumentParser(description="House thermal identification (UA and C)")
    ap.add_argument("--known-truth", action="store_true")
    ap.add_argument("--csv", default=None, help="sim.py timeseries CSV to fit")
    ap.add_argument("--ua", type=float, default=250.0, help="true UA for known-truth test, W/K")
    ap.add_argument("--c-mj", type=float, default=30.0, help="true C for known-truth test, MJ/K")
    ap.add_argument("--noise", type=float, default=0.05, help="sensor noise sigma, C")
    ap.add_argument("--days", type=int, default=7)
    ap.add_argument("--step-hours", type=float, default=0.0,
                    help="aggregate into bins of this many hours before fitting (0 = raw 10-min steps; 1 = hourly, recommended for noisy real data)")
    ap.add_argument("--out", default=None, help="write result JSON here")
    args = ap.parse_args()

    results = {}
    if args.known_truth:
        hours, tin, tout, qw = generate_known_truth(ua=args.ua, c_mj=args.c_mj,
                                                    days=args.days, noise=args.noise)
        hours, tin, tout, qw = aggregate(hours, tin, tout, qw, args.step_hours)
        fit = fit_ua_c(hours, tin, tout, qw)
        true_tau_h = (args.c_mj * 1e6 / args.ua) / 3600.0
        fit["true_UA_W_per_K"] = args.ua
        fit["true_C_MJ_per_K"] = args.c_mj
        fit["true_tau_hours"] = round(true_tau_h, 1)
        fit["UA_error_pct"] = round(100 * (fit["UA_W_per_K"] - args.ua) / args.ua, 1)
        fit["C_error_pct"] = round(100 * (fit["C_MJ_per_K"] - args.c_mj) / args.c_mj, 1)
        fit["tau_error_pct"] = round(100 * (fit["tau_hours"] - true_tau_h) / true_tau_h, 1)
        results["known_truth_test"] = fit
        print("KNOWN-TRUTH TEST")
        print(f"  true:      UA {args.ua} W/K, C {args.c_mj} MJ/K, tau {true_tau_h:.1f} h")
        print(f"  recovered: UA {fit['UA_W_per_K']} W/K ({fit['UA_error_pct']:+.1f}%), "
              f"C {fit['C_MJ_per_K']} MJ/K ({fit['C_error_pct']:+.1f}%), "
              f"tau {fit['tau_hours']} h ({fit['tau_error_pct']:+.1f}%), R² {fit['R2']}")
    if args.csv:
        if args.step_hours:
            import csv as _csv
            with open(args.csv, newline="") as f:
                rows = list(_csv.DictReader(f))
            h = [float(r["hour"]) for r in rows]; ti = [float(r["living_c"]) for r in rows]
            to = [float(r["outside_c"]) for r in rows]; q = [float(r["heat_kw"]) * 1000.0 for r in rows]
            h, ti, to, q = aggregate(h, ti, to, q, args.step_hours)
            fit = fit_ua_c(h, ti, to, q)
            fit["n_steps"] = len(h) - 1
        else:
            fit = fit_csv(args.csv)
        results["csv_fit"] = {"file": args.csv, **fit}
        print(f"FIT: {args.csv}")
        print(f"  effective UA {fit['UA_W_per_K']} W/K, C {fit['C_MJ_per_K']} MJ/K, "
              f"tau {fit['tau_hours']} h, R² {fit['R2']} ({fit['n_steps']} steps)")
        print("  (4-room sim, so this is an *effective* single-zone value — "
              "no single true value to compare with.)")
    if args.out:
        with open(args.out, "w") as f:
            json.dump(results, f, indent=2)
        print(f"Wrote {args.out}")
    if not args.known_truth and not args.csv:
        ap.print_help()


if __name__ == "__main__":
    main()
