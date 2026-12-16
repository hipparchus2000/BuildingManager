#!/usr/bin/env python3
"""
House gas-usage model: thermostat-controlled, two-state (air + stone fabric).

the occupant's corrections (15 Dec 2026) that shape this model:
  * Internal temperature tends to the SET POINT. The thermostat is in
    the FRONT (living) room, so front-room Tin is the controlled
    variable Ta tracks (with lag); other rooms are offsets from it
    (kitchen overshoots on cooking/internal gains, bedrooms undershoot
    on distribution/losses) -- do not fit a whole-house mean Tin.
    GAS is the dependent variable. Fit gas = f(setpoint trajectory,
    Tout, thermal-mass state), including the warm-up transient when the
    setpoint steps up, steady UA*(Tset-Tout)/eta at hold, and gas ~ 0
    on cooldown when heating is off / setpoint dropped.
  * Internal temp took DAYS to drop to setpoint while away
    (house held 14.5-17 C unheated). So ONE time constant is wrong:
    a single-node UA/C model misfits transients. Use two states.

Two-state grey-box model (air/fast + fabric/slow):
    Ca dTa/dt = eta*P_gas + Q_gains - H*(Ta-Tf) - UAa*(Ta-Tout)
    Cf dTf/dt =                     H*(Ta-Tf) - UAf*(Tf-Tout)
  Ta  front-room air temperature (what the thermostat sees; control
      variable), degC. Other rooms = Ta + offset, not modelled states.
  Tf  stone-fabric temperature (latent state, carries memory), degC
  Ca  fast capacitance (air, furniture, inner leaf surface), J/K
  Cf  slow capacitance (stone walls), J/K  -- Cf >> Ca
  H   air<->fabric coupling, W/K
  UAa direct air loss (ventilation, windows, draughts), W/K
  UAf fabric->outside loss (through stone), W/K
  eta boiler efficiency (gas kWh in -> heat kWh out), assumed 0.90
  Q_gains internal gains; electricity use is used ONLY as a small
          gains proxy (x0.9) and is not reported/charted as a focus.
          Solar gain can be added via an optional solar_w column.
  Steady-state heat-loss coefficient:
    UA_total = UAa + H*UAf/(H+UAf)      [W/K]
    steady gas at hold = UA_total*(Tset-Tout)/eta   [W of gas]
  Fast tau ~ Ca/(H+UAa)  (hours);  slow tau ~ Cf/(UAf + H*UAa/(H+UAa))
  (days). Cooldown after heating off: Ta drops fast toward Tf, then
  both crawl down together over days -- the observed tail.

Thermostat / timer: heating is ENABLED in windows (timer schedule);
inside a window the boiler modulates to drive Ta to Tset:
    P_heat = clip(Kp*(Tset-Ta) + feedforward, 0, Pmax)
outside windows P_heat = 0 and the house coasts. Setpoint schedule is
taken from --setpoint-schedule if given, inferred from Tin plateaus if
a Tin series is supplied, otherwise inferred per heating window from
the gas bursts themselves (windows = contiguous gas > threshold).
That last inference is circular for prediction -- it identifies the
house, it does not forecast the timer. For forecasting, supply the
schedule.

Data:
  Bright merged CSV: timestamp_utc,gas_kwh_30m,elec_kwh_30m,t_out_c
    (blank gas = not yet reported, NOT zero; those rows are dropped)
  Optional Tin CSV, either generic:  timestamp_utc,t_in_c[,solar_w]
    or Tuya recorder export:         timestamp,device,temp_c,...
    (the Pi's sensors.db export; device temps are averaged, or pick
    one with --tin-device). No local Tin series existed on 15 Dec 2026
    (recorder lives on the Pi, gap 9-14 Dec), so the default run fits
    gas + Tout + spot readings only (front-room 20.3 C control point,
    kitchen/bedrooms as offsets) -- see identifiability below.

Identifiability (read before believing any fitted number):
  With ~2 days of gas, mild Tout (8-13 C), no Tin series, unknown
  setpoint/timer/DHW split, UAa/UAf/H/Ca/Cf/setpoints are NOT jointly
  identifiable: many parameter sets fit gas about equally well (the
  script prints a profile to show the flat valley). eta and the
  capacitances are confounded (only eta/Ca, eta/Cf enter the dynamics
  for a given gas input), so eta is ASSUMED (0.90, datasheet) and Ca/Cf
  are conditional on it. DHW/cooking gas is assumed 0 unless
  --dhw-kwh-day is set; timer bursts while away may partly be DHW.
  A reliable fit needs: 2-4 weeks of half-hourly gas + Tout spanning
  cold weather, a Tin series at <=1 h (front/living room -- the
  thermostat room -- at minimum; use --tin-device, not a room average), the
  actual timer/setpoint schedule, and ideally one long cooldown and
  one warm-up from cold. Then fast/slow taus separate cleanly.

Usage:
  python3 gas_model.py                     # chart, reusing stored fit
  python3 gas_model.py --refit             # refit Bright data + chart
  python3 gas_model.py --tin tuya.csv --refit   # refit with internal temps
  python3 gas_model.py --predict-days 7 --tout-const 4 \
      --setpoint-schedule "07:00=20,09:00=off,16:00=20,22:30=15"
  python3 gas_model.py --no-fit            # chart with default params

Refit guard (15 Dec 2026): the preliminary fit sits in a flat valley,
so a casual rerun on ~2 days of data wanders (a test refit moved
UA_total 226 -> ~129 W/K and tau_slow 2.9 -> ~19 days) without fitting
any better. A default run therefore REUSES output/gas_model_fit.json
and only refits on explicit --refit, once 2-4 weeks of Bright data
(and ideally a front-room Tin series) have landed.
Outputs: output/gas_model_chart.png/.pdf/.html, output/gas_model_fit.json
         (+ output/gas_model_prediction.csv in predict mode)
"""
import argparse
import csv
import json
import math
import os
from collections import defaultdict
from datetime import datetime, timedelta, timezone

import matplotlib
matplotlib.use("Agg")
import matplotlib.dates as mdates
import matplotlib.pyplot as plt

HERE = os.path.dirname(os.path.abspath(__file__))
DEFAULT_BRIGHT = os.path.expanduser(
    "data/"
    "hidden_files/bright_merged.csv")
# Spot internal readings, evening 14 Dec 2026 (the occupant's sensor screenshot).
# Thermostat is in the front (living) room, so front-room Tin is the
# control variable Ta tracks; other rooms are offsets from it, NOT a
# whole-house mean: kitchen 21.1 = +0.8 overshoot (cooking/internal
# gains), bedrooms 16.6 = -3.7 undershoot (distribution/losses).
SPOT_TIN = [(datetime(2026, 12, 14, 21, 0, tzinfo=timezone.utc), 20.3,
             "front room 20.3C 14 Dec eve (thermostat/control)\n"
             "kitchen 21.1 (+0.8 overshoot), bedrooms 16.6 (-3.7 undershoot)")]

# Fallback parameters for --no-fit only: illustrative, NOT a
# measurement. Default runs reuse the stored fit; see --refit guard.
DEFAULT_PARAMS = dict(UAa=60.0, UAf=90.0, H=400.0, Ca_mj=5.0, Cf_mj=90.0,
                      ta0=15.0, tf0=15.0)


def parse_ts(s):
    s = s.strip().replace("Z", "+00:00")
    dt = datetime.fromisoformat(s)
    return dt if dt.tzinfo else dt.replace(tzinfo=timezone.utc)


def load_bright(path):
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


def load_tin(path, device=None):
    """Generic t_in_c CSV or Tuya export (timestamp,device,temp_c).
    Returns sorted [(datetime, tin_c)] with devices averaged per stamp."""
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
    """Nearest-neighbour Tin onto the half-hour grid (no invention:
    stamps farther than max_gap_h from a reading stay None)."""
    if not tin_series:
        return 0
    n = 0
    j = 0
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
    """Contiguous gas-burst windows (allow one zero half-hour inside).
    Returns per-row window index or -1 (heating off / coasting)."""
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


def infer_setpoints_from_tin(rows, win, nw):
    """Plateau inference: within a heating window, if Tin is flat
    (2 h rolling std < 0.2 C) it is sitting at setpoint; take the
    plateau mean rounded to 0.5 C. Returns list or None."""
    sets = []
    for k in range(nw):
        vals = [r["tin"] for i, r in enumerate(rows)
                if win[i] == k and r["tin"] is not None]
        if len(vals) < 4:
            return None
        tail = vals[-4:]
        mean = sum(tail) / len(tail)
        std = math.sqrt(sum((v - mean) ** 2 for v in tail) / len(tail))
        if std > 0.35:
            return None
        sets.append(round(mean * 2) / 2)
    return sets


def simulate(rows, win, sets, p, eta=0.90, kp=2500.0, pmax=14000.0,
             dhw_kwh_day=0.0, sub=6):
    """Two-state thermostat simulation. sets[k] = setpoint in window k
    (None = heating off). Returns per-row dicts + final (Ta, Tf)."""
    ta, tf = p["ta0"], p["tf0"]
    Ca, Cf = p["Ca_mj"] * 1e6, p["Cf_mj"] * 1e6
    out = []
    for i, r in enumerate(rows):
        tset = sets[win[i]] if win[i] >= 0 else None
        gas = 0.0
        for _ in range(sub):
            dt = 1800.0 / sub
            if tset is not None:
                ff = 0.3 * (p["UAa"] + p["H"]) * max(0.0, tset - r["tout"])
                ph = max(0.0, min(pmax, ff + kp * (tset - ta)))
            else:
                ph = 0.0
            gas += ph / eta * dt / 3.6e6
            gains = 0.9 * r["elec"] * 2000.0 + r.get("solar", 0.0)
            dta = dt * (ph + gains - p["H"] * (ta - tf)
                        - p["UAa"] * (ta - r["tout"])) / Ca
            dtf = dt * (p["H"] * (ta - tf)
                        - p["UAf"] * (tf - r["tout"])) / Cf
            ta, tf = ta + dta, tf + dtf
        out.append(dict(t=r["t"], ta=ta, tf=tf, tset=tset,
                        gas_model=gas + dhw_kwh_day / 48.0,
                        gas=r["gas"], tout=r["tout"], tin=r["tin"]))
    return out, ta, tf


def objective(rows, win, sets, p, eta):
    out, ta, _ = simulate(rows, win, sets, p, eta=eta)
    rmse = math.sqrt(sum((o["gas_model"] - o["gas"]) ** 2
                         for o in out) / len(out))
    pen = 0.0
    tin_rows = [o for o in out if o["tin"] is not None]
    if tin_rows:
        pen += 0.5 * math.sqrt(sum((o["ta"] - o["tin"]) ** 2
                                   for o in tin_rows) / len(tin_rows))
    else:
        for ts, val, _ in SPOT_TIN:  # weak anchor only
            near = min(out, key=lambda o: abs((o["t"] - ts).total_seconds()))
            pen += 0.2 * abs(near["ta"] - val)
    return rmse + pen, rmse


def fit(rows, win, nw, eta):
    """Coarse grid + per-window setpoint coordinate descent.
    Deliberately coarse: the valley is flat, finer search = false
    precision. Returns (params, sets, rmse, profile)."""
    best = None
    profile = {}
    for UAa in (30, 60, 100):
        for UAf in (30, 60, 100, 150):
            for H in (200, 400, 800):
                for Ca in (2, 5, 10):
                    for Cf in (30, 60, 120, 200):
                        for ta0 in (14.5, 15.5):
                            p = dict(UAa=UAa, UAf=UAf, H=H, Ca_mj=Ca,
                                     Cf_mj=Cf, ta0=ta0, tf0=ta0)
                            sets = [18.0] * nw
                            cur, _ = objective(rows, win, sets, p, eta)
                            for _ in range(2):
                                for b in range(nw):
                                    for s in (15, 16, 17, 18, 19, 20, 21):
                                        tr = sets[:]
                                        tr[b] = float(s)
                                        v, _ = objective(rows, win, tr, p, eta)
                                        if v < cur:
                                            cur, sets = v, tr
                            _, rmse = objective(rows, win, sets, p, eta)
                            ua_tot = UAa + H * UAf / (H + UAf)
                            key = round(ua_tot / 50) * 50
                            profile[key] = min(profile.get(key, 9e9), cur)
                            if best is None or cur < best[0]:
                                best = (cur, p, sets[:], rmse)
    _, p, sets, rmse = best
    return p, sets, rmse, profile


def derived(p):
    ua_tot = p["UAa"] + p["H"] * p["UAf"] / (p["H"] + p["UAf"])
    tau_fast_h = p["Ca_mj"] * 1e6 / (p["H"] + p["UAa"]) / 3600
    tau_slow_d = p["Cf_mj"] * 1e6 / (p["UAf"] + p["H"] * p["UAa"]
                                     / (p["H"] + p["UAa"])) / 86400
    return ua_tot, tau_fast_h, tau_slow_d


def cooldown(p, days=10, tout=5.0, ta0=20.0, tf0=19.0):
    """Heating-off tail: Ta falls fast to Tf, then days-long crawl."""
    rows = [dict(t=datetime(2026, 1, 1, tzinfo=timezone.utc)
                 + timedelta(minutes=30 * i), gas=0.0, elec=0.03,
                 tout=tout, solar=0.0, tin=None)
            for i in range(days * 48)]
    pp = dict(p, ta0=ta0, tf0=tf0)
    out, _, _ = simulate(rows, [-1] * len(rows), [], pp)
    return [(o["t"] - rows[0]["t"]).total_seconds() / 86400
            for o in out], out


def parse_schedule(spec):
    """'07:00=20,09:00=off,16:00=20,22:30=15' -> step function.
    'off' = heating disabled (coast); a number = setpoint, enabled."""
    steps = []
    for part in spec.split(","):
        hm, val = part.strip().split("=")
        h, m = hm.split(":")
        steps.append((int(h) * 60 + int(m),
                      None if val.strip().lower() == "off"
                      else float(val)))
    steps.sort()

    def at(dt):
        mins = dt.hour * 60 + dt.minute
        cur = steps[-1][1]
        for start, val in steps:
            if mins >= start:
                cur = val
        return cur
    return at


def predict(p, eta, days, tout_const, forecast, schedule_spec, ta0, tf0):
    at = parse_schedule(schedule_spec)
    start = datetime.now(timezone.utc).replace(hour=0, minute=0,
                                               second=0, microsecond=0)
    rows, win, sets = [], [], []
    for i in range(days * 48):
        t = start + timedelta(minutes=30 * i)
        tout = tout_const
        if forecast:
            tout = min(forecast,
                       key=lambda f: abs((f[0] - t).total_seconds()))[1]
        rows.append(dict(t=t, gas=0.0, elec=0.03, tout=tout,
                         solar=0.0, tin=None))
        s = at(t)
        if s is None:
            win.append(-1)
        else:
            win.append(len(sets))
            sets.append(s)
    pp = dict(p, ta0=ta0, tf0=tf0)
    out, _, _ = simulate(rows, win, sets, pp, eta=eta)
    return out


def chart(out, p, sets, win, path_png, path_pdf, title_note):
    ua_tot, tau_f, tau_s = derived(p)
    t = [o["t"] for o in out]
    fig, axes = plt.subplots(5, 1, figsize=(12, 14), sharex=False,
                             gridspec_kw=dict(height_ratios=[3, 2.4, 2, 1.6, 2.2]))
    import textwrap
    fig.suptitle("House gas model — two-state (air + stone fabric), "
                 "thermostat-controlled\n"
                 + "\n".join(textwrap.wrap(title_note, 105)), fontsize=12)

    ax = axes[0]
    ax.plot(t, [o["tout"] for o in out], color="tab:blue", lw=1.2,
            label="Tout (coastal Wales, Open-Meteo)")
    ax.plot(t, [o["ta"] for o in out], color="tab:red", lw=1.6,
            label="Front-room Tin Ta (model, control variable)")
    ax.plot(t, [o["tf"] for o in out], color="tab:brown", lw=1.4, ls="--",
            label="Fabric Tf (model, latent)")
    tset = [o["tset"] if o["tset"] is not None else float("nan")
            for o in out]
    ax.plot(t, tset, color="tab:green", lw=1.4, drawstyle="steps-post",
            label="Front-room setpoint (inferred per heating window)")
    tin_pts = [(o["t"], o["tin"]) for o in out if o["tin"] is not None]
    if tin_pts:
        ax.plot([x[0] for x in tin_pts], [x[1] for x in tin_pts],
                color="black", lw=1.0, marker=".", ms=3,
                label="Tin (measured, thermostat room)")
    else:
        for ts, val, lab in SPOT_TIN:
            ax.plot([ts], [val], "ko", ms=6)
            ax.annotate(lab, (ts, val), fontsize=7,
                        xytext=(-330, -34), textcoords="offset points",
                        bbox=dict(boxstyle="round,pad=0.3", fc="white",
                                  alpha=0.85, ec="none"))
    ax.set_ylabel("degC")
    ax.legend(fontsize=8, loc="upper left")
    ax.grid(alpha=0.3)
    ax.set_title("Temperatures: front-room Tin (thermostat) tends to "
                 "setpoint only eventually (fabric memory)", fontsize=10)

    ax = axes[1]
    width = 0.02
    ax.bar(t, [o["gas"] for o in out], width=width, color="tab:orange",
           alpha=0.75, label="Gas actual (kWh / 30 min)")
    ax.plot(t, [o["gas_model"] for o in out], color="tab:purple", lw=1.6,
            label="Gas model (dependent variable)")
    ax.set_ylabel("kWh / 30 min")
    ax.legend(fontsize=8)
    ax.grid(alpha=0.3)
    ax.set_title("Gas: actual vs model", fontsize=10)

    ax = axes[2]
    ca, cm = [], []
    sa = sm = 0.0
    for o in out:
        sa += o["gas"]
        sm += o["gas_model"]
        ca.append(sa)
        cm.append(sm)
    ax.plot(t, ca, color="tab:orange", lw=1.8, label="Cumulative actual")
    ax.plot(t, cm, color="tab:purple", lw=1.6, label="Cumulative model")
    ax.set_ylabel("kWh")
    ax.legend(fontsize=8)
    ax.grid(alpha=0.3)
    ax.set_title(f"Cumulative gas (actual {sa:.1f} kWh, model {sm:.1f} kWh)",
                 fontsize=10)

    ax = axes[3]
    res = [o["gas_model"] - o["gas"] for o in out]
    ax.bar(t, res, width=width, color="tab:grey")
    ax.axhline(0, color="black", lw=0.8)
    ax.set_ylabel("kWh / 30 min")
    ax.grid(alpha=0.3)
    rmse = math.sqrt(sum(r * r for r in res) / len(res))
    ax.set_title(f"Residuals model-actual (RMSE {rmse:.2f} kWh/30min; "
                 "timer/DHW timing dominates)", fontsize=10)
    for axx in axes[:4]:
        axx.xaxis.set_major_formatter(mdates.DateFormatter("%d %b %H:%M"))
        plt.setp(axx.get_xticklabels(), rotation=30, ha="right", fontsize=8)

    ax = axes[4]
    days_x, cd = cooldown(p)
    ax.plot(days_x, [o["ta"] for o in cd], color="tab:red", lw=1.6,
            label="Ta air (heating off)")
    ax.plot(days_x, [o["tf"] for o in cd], color="tab:brown", lw=1.4,
            ls="--", label="Tf fabric")
    ax.axhline(5.0, color="tab:blue", lw=1.0, label="Tout = 5 C")
    ax.set_xlabel("days after heating off (from Ta 20 C, Tf 19 C)")
    ax.set_ylabel("degC")
    ax.legend(fontsize=8)
    ax.grid(alpha=0.3)
    ax.set_title(f"Cooldown tail: fast tau ~{tau_f:.1f} h, slow tau "
                 f"~{tau_s:.1f} days — days to reach setpoint, "
                 "single-tau model cannot do this", fontsize=10)

    fig.tight_layout(rect=[0, 0, 1, 0.96])
    fig.savefig(path_png, dpi=150)
    fig.savefig(path_pdf)
    plt.close(fig)
    return ua_tot, tau_f, tau_s


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[1])
    ap.add_argument("--bright", default=DEFAULT_BRIGHT)
    ap.add_argument("--tin", default=None,
                    help="Tin CSV: generic timestamp_utc,t_in_c or "
                         "Tuya export timestamp,device,temp_c")
    ap.add_argument("--tin-device", default=None)
    ap.add_argument("--eta", type=float, default=0.90,
                    help="boiler efficiency, ASSUMED (confounded with C)")
    ap.add_argument("--dhw-kwh-day", type=float, default=0.0)
    ap.add_argument("--no-fit", action="store_true",
                    help="chart with fallback DEFAULT_PARAMS")
    ap.add_argument("--refit", action="store_true",
                    help="explicitly refit; default reuses the stored "
                         "fit so preliminary numbers cannot wander "
                         "in the flat valley on a casual rerun")
    ap.add_argument("--predict-days", type=int, default=0)
    ap.add_argument("--tout-const", type=float, default=4.0)
    ap.add_argument("--forecast", default=None,
                    help="CSV timestamp_utc,t_out_c")
    ap.add_argument("--setpoint-schedule",
                    default="07:00=20,09:00=off,16:00=20,22:30=15")
    ap.add_argument("--out-dir", default=os.path.join(HERE, "output"))
    args = ap.parse_args()
    os.makedirs(args.out_dir, exist_ok=True)

    rows = load_bright(args.bright)
    if not rows:
        raise SystemExit("no gas rows in Bright CSV")
    n_tin = 0
    if args.tin:
        n_tin = attach_tin(rows, load_tin(args.tin, args.tin_device))
    win, nw = heating_windows(rows)

    profile = {}
    fit_source = "refit"
    stored_path = os.path.join(args.out_dir, "gas_model_fit.json")
    stored = None
    if not args.no_fit and not args.refit and os.path.exists(stored_path):
        with open(stored_path) as f:
            stored = json.load(f)
    if args.no_fit:
        fit_source = "default-params"
        p, sets = dict(DEFAULT_PARAMS), [18.0] * nw
        _, rmse = objective(rows, win, sets, p, args.eta)
    elif stored is not None:
        fit_source = "stored"
        p = stored["params"]
        sets = list(stored["setpoints"])
        if len(sets) < nw:  # new heating windows since the stored fit
            sets += [sets[-1] if sets else 20.0] * (nw - len(sets))
        sets = sets[:nw]
        profile = {int(k): v for k, v in
                   stored.get("profile_by_UA_total", {}).items()}
        _, rmse = objective(rows, win, sets, p, args.eta)
        print("Reusing stored fit (preliminary, flat valley); "
              "pass --refit to refit on current data.")
    else:
        p, sets, rmse, profile = fit(rows, win, nw, args.eta)
    tin_sets = infer_setpoints_from_tin(rows, win, nw) if n_tin else None
    if tin_sets:
        sets = tin_sets

    out, ta_end, tf_end = simulate(rows, win, sets, p, eta=args.eta,
                                   dhw_kwh_day=args.dhw_kwh_day)
    ua_tot, tau_f, tau_s = derived(p)

    daily = defaultdict(lambda: [0.0, 0.0, []])
    for o in out:
        d = daily[o["t"].date()]
        d[0] += o["gas"]
        d[1] += o["gas_model"]
        d[2].append(o["tout"])
    print(f"Bright rows with gas: {len(rows)} "
          f"({rows[0]['t']} .. {rows[-1]['t']}), Tin points attached: {n_tin}")
    print(f"Heating windows inferred from gas bursts: {nw}, "
          f"setpoints per window: {sets}")
    print(f"Params ({fit_source}, flat valley, illustrative): "
          f"UAa={p['UAa']} UAf={p['UAf']} "
          f"H={p['H']} W/K, Ca={p['Ca_mj']} Cf={p['Cf_mj']} MJ/K, "
          f"Ta0={p['ta0']} C")
    print(f"Derived: UA_total={ua_tot:.0f} W/K, tau_fast={tau_f:.1f} h, "
          f"tau_slow={tau_s:.1f} days, eta={args.eta} ASSUMED")
    print(f"Steady hold gas: {ua_tot*10/args.eta/1000:.2f} kW at "
          f"Tset-Tout=10K; {24*ua_tot*15/args.eta/1000:.0f} kWh/day at 15K")
    for day in sorted(daily):
        a, m, touts = daily[day]
        print(f"  {day}: gas actual {a:.2f} kWh, model {m:.2f} kWh, "
              f"residual {m-a:+.2f}, Tout mean (gas rows) {sum(touts)/len(touts):.1f} C")
    print(f"Half-hour gas RMSE {rmse:.2f} kWh; end Ta {ta_end:.1f} C, "
          f"Tf {tf_end:.1f} C")
    if profile:
        print("Profile objective by UA_total (flat = unidentifiable): "
              + ", ".join(f"~{k} W/K:{v:.2f}" for k, v in sorted(profile.items())))

    note = (f"UA_total {ua_tot:.0f} W/K, tau_fast {tau_f:.1f} h, "
            f"tau_slow {tau_s:.1f} d, eta {args.eta} assumed; "
            + ("Tin measured" if n_tin else
               "NO Tin series locally - spot readings only, fit illustrative"))
    png = os.path.join(args.out_dir, "gas_model_chart.png")
    pdf = os.path.join(args.out_dir, "gas_model_chart.pdf")
    chart(out, p, sets, win, png, pdf, note)
    html = os.path.join(args.out_dir, "gas_model_chart.html")
    with open(html, "w") as f:
        f.write("<!doctype html><title>House gas model</title>"
                f"<h1>House gas model</h1><p>{note}</p>"
                '<img src="gas_model_chart.png" style="max-width:100%">')
    print(f"Chart: {png}\n       {pdf}\n       {html}")

    result = dict(params=p, setpoints=sets, eta_assumed=args.eta,
                  fit_source=fit_source,
                  UA_total_W_per_K=round(ua_tot, 1),
                  tau_fast_h=round(tau_f, 2), tau_slow_days=round(tau_s, 2),
                  gas_rmse_kwh_30m=round(rmse, 3),
                  daily={str(d): dict(actual=round(v[0], 2),
                                      model=round(v[1], 2))
                         for d, v in sorted(daily.items())},
                  profile_by_UA_total={str(k): round(v, 3)
                                       for k, v in sorted(profile.items())},
                  tin_points=n_tin)
    with open(os.path.join(args.out_dir, "gas_model_fit.json"), "w") as f:
        json.dump(result, f, indent=2)

    if args.predict_days:
        forecast = None
        if args.forecast:
            forecast = []
            with open(args.forecast, newline="") as f:
                for r in csv.DictReader(f):
                    forecast.append((parse_ts(r["timestamp_utc"]),
                                     float(r["t_out_c"])))
        pred = predict(p, args.eta, args.predict_days, args.tout_const,
                       forecast, args.setpoint_schedule, ta_end, tf_end)
        path = os.path.join(args.out_dir, "gas_model_prediction.csv")
        with open(path, "w", newline="") as f:
            w = csv.writer(f)
            w.writerow(["timestamp_utc", "t_out_c", "setpoint_c",
                        "tin_air_c", "fabric_c", "gas_kwh_30m"])
            for o in pred:
                w.writerow([o["t"].isoformat(), round(o["tout"], 2),
                            o["tset"], round(o["ta"], 2),
                            round(o["tf"], 2), round(o["gas_model"], 3)])
        pdaily = defaultdict(float)
        for o in pred:
            pdaily[o["t"].date()] += o["gas_model"]
        print(f"Prediction ({args.setpoint_schedule}, "
              f"Tout {'forecast' if forecast else args.tout_const}):")
        for d in sorted(pdaily):
            print(f"  {d}: {pdaily[d]:.1f} kWh gas")
        print(f"Wrote {path}")


if __name__ == "__main__":
    main()
