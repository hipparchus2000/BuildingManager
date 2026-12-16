#!/usr/bin/env python3
"""
Multi-room house gas model: node per room, thermostat in front room.

Extension (the occupant approved 15 Dec 2026) of gas_model.py, which stays
intact as the single-zone (front-room) model. Here each room has its
own air + stone-fabric states, coupled to neighbouring rooms, with
its own external loss and radiator share. The thermostat loop closes
ONLY on the front (living) room: boiler total heat is driven by
front-room error vs setpoint, then split between radiators by fixed
shares. Kitchen/bedrooms float -- kitchen overshoots on internal
gains, bedrooms undershoot on distribution/losses. GAS remains the
dependent variable; Tin tends to setpoint only eventually (fabric
memory, days-long cooldown tail).

Rooms: front (thermostat), kitchen, bedroom1, bedroom2.

Equations, per room i (Ta air, Tf fabric):
  Ca_i dTa_i/dt = share_i*P_heat + Q_gains_i
                  - H_i*(Ta_i-Tf_i) - UAa_i*(Ta_i-Tout)
                  - sum_j G_ij*(Ta_i-Ta_j)      [walls/doors coupling]
  Cf_i dTf_i/dt = H_i*(Ta_i-Tf_i) - UAf_i*(Tf_i-Tout)
  P_heat = clip(Kp*(Tset-Ta_front) + feedforward, 0, Pmax)
           inside timer windows; 0 outside (house coasts).
  gas_kWh = integral(P_heat/eta dt) + DHW allowance.
Steady state (all Ta=Tset): gas = UA_total*(Tset-Tout)/eta with
UA_total = sum_i [UAa_i + H_i*UAf_i/(H_i+UAf_i)] (coupling cancels
when rooms are equal; with offsets it redistributes heat).

Priors, NOT measurements: per-room UAa/UAf/H/Ca/Cf split the
single-room stored fit (UAa 100, UAf 150, H 800 W/K, Ca 10, Cf 60
MJ/K; UA_total ~226 W/K) by assumed room size/exposure; radiator
shares and coupling conductances G_ij are assumed. The fit only
adjusts a few regularised global/room scales (UA, H, Ca, Cf,
coupling, kitchen gain, bedroom radiator share/UA) plus per-window
setpoints, against gas + spot room temps, with a prior penalty so
scales stay near 1 unless data demand otherwise.

Identifiability (worse than single-room -- read before believing):
  Data on 15 Dec 2026: Bright gas 13-14 Dec (76 half-hours, mild
  Tout 8-13 C), NO per-room Tin series locally (recorder on the Pi,
  gap 9-14 Dec), only spot temps 14 Dec evening: front 20.3,
  kitchen 21.1 (+0.8), bedrooms 16.6 (-3.7). Dozens of room
  parameters cannot be identified from that; fitted scales are
  illustrative and prior-dominated. eta 0.90 assumed (confounded
  with capacitances). Reliable fit needs 2-4 weeks gas+Tout incl.
  cold weather, per-room Tin <=1 h (Tuya export, --tin), real
  timer/setpoint schedule, DHW split, a long cooldown + warm-up.
  Then room offsets over time separate shares/coupling/UA per room.

Tin ingestion (--tin): Tuya export timestamp,device,temp_c with
device names containing front/living, kitchen, bedroom 1/2 (also
bed1/bed2), or generic timestamp_utc,t_front_c,t_kitchen_c,
t_bedroom1_c,t_bedroom2_c. Nearest-neighbour onto the half-hour
grid, >1 h from a reading stays missing (no invention).

Usage:
  python3 gas_model_multiroom.py            # chart, reuse stored fit
  python3 gas_model_multiroom.py --refit    # explicit refit + chart
  python3 gas_model_multiroom.py --tin tuya.csv --refit
  python3 gas_model_multiroom.py --predict-days 7 --tout-const 4
Refit guard mirrors gas_model.py: default reuses
output/gas_model_multiroom_fit.json; refit only on --refit.
Outputs: output/gas_model_multiroom_chart.png/.pdf/.html,
         output/gas_model_multiroom_fit.json
         (+ ..._prediction.csv in predict mode)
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

from gas_model import (DEFAULT_BRIGHT, heating_windows, load_bright,
                       parse_schedule, parse_ts)

HERE = os.path.dirname(os.path.abspath(__file__))
ROOMS = ["front", "kitchen", "bedroom1", "bedroom2"]
LABELS = dict(front="Front (thermostat)", kitchen="Kitchen",
              bedroom1="Bedroom 1", bedroom2="Bedroom 2")
COLORS = dict(front="tab:red", kitchen="tab:orange",
              bedroom1="tab:purple", bedroom2="tab:pink")
# Assumed priors splitting the single-room stored fit. Label: ASSUMED.
PRIORS = {
    #          UAa  UAf   H   Ca_MJ Cf_MJ share
    "front":    dict(UAa=35.0, UAf=50.0, H=280.0, Ca_mj=3.5, Cf_mj=21.0, share=0.38),
    "kitchen":  dict(UAa=25.0, UAf=30.0, H=160.0, Ca_mj=2.0, Cf_mj=12.0, share=0.18),
    "bedroom1": dict(UAa=20.0, UAf=35.0, H=180.0, Ca_mj=2.25, Cf_mj=13.5, share=0.22),
    "bedroom2": dict(UAa=20.0, UAf=35.0, H=180.0, Ca_mj=2.25, Cf_mj=13.5, share=0.22),
}
# Air<->air coupling through internal walls/doors, W/K. ASSUMED.
COUPLING = {("front", "kitchen"): 80.0, ("front", "bedroom1"): 40.0,
            ("front", "bedroom2"): 40.0, ("kitchen", "bedroom1"): 20.0,
            ("kitchen", "bedroom2"): 20.0, ("bedroom1", "bedroom2"): 30.0}
SPOT = (datetime(2026, 12, 14, 21, 0, tzinfo=timezone.utc),
        dict(front=20.3, kitchen=21.1, bedroom1=16.6, bedroom2=16.6))
DEFAULT_SCALES = dict(ua_scale=1.0, h_scale=1.0, ca_scale=1.0, cf_scale=1.0,
                      coupling_scale=1.0, kitchen_gain_w=300.0,
                      bed_share_factor=0.8, bed_ua_factor=1.2,
                      ta0=14.5, tf0=14.5)


def room_params(scales):
    """Apply fitted scales to assumed priors -> per-room params."""
    p = {}
    shares = {}
    for r in ROOMS:
        b = PRIORS[r]
        bed = r.startswith("bedroom")
        ua_f = scales["ua_scale"] * (scales["bed_ua_factor"] if bed else 1.0)
        p[r] = dict(UAa=b["UAa"] * ua_f, UAf=b["UAf"] * ua_f,
                    H=b["H"] * scales["h_scale"],
                    Ca_mj=b["Ca_mj"] * scales["ca_scale"],
                    Cf_mj=b["Cf_mj"] * scales["cf_scale"])
        shares[r] = b["share"] * (scales["bed_share_factor"] if bed else 1.0)
    tot = sum(shares.values())
    for r in ROOMS:
        p[r]["share"] = shares[r] / tot
    return p


def ua_total(p):
    return sum(p[r]["UAa"] + p[r]["H"] * p[r]["UAf"] / (p[r]["H"] + p[r]["UAf"])
               for r in ROOMS)


def kitchen_gain(t, scales):
    """Base internal gains + evening cooking bump. ASSUMED shape,
    fitted magnitude (kitchen_gain_w = evening peak)."""
    h = t.hour + t.minute / 60.0
    cooking = scales["kitchen_gain_w"] if 16.5 <= h <= 20.5 else 0.0
    return 100.0 + cooking


def simulate(rows, win, sets, scales, eta=0.90, kp=2500.0, pmax=14000.0,
             dhw_kwh_day=0.0, sub=6):
    p = room_params(scales)
    ta = {r: scales["ta0"] for r in ROOMS}
    tf = {r: scales["tf0"] for r in ROOMS}
    out = []
    for i, r in enumerate(rows):
        tset = sets[win[i]] if win[i] >= 0 else None
        gas = 0.0
        for _ in range(sub):
            dt = 1800.0 / sub
            if tset is not None:
                ff = 0.3 * ua_total(p) * max(0.0, tset - r["tout"])
                p_heat = max(0.0, min(pmax, ff + kp * (tset - ta["front"])))
            else:
                p_heat = 0.0
            gas += p_heat / eta * dt / 3.6e6
            gains = {x: 0.0 for x in ROOMS}
            gains["kitchen"] = kitchen_gain(r["t"], scales)
            gains["front"] = 0.9 * r["elec"] * 1000.0  # elec gains proxy
            dta, dtf = {}, {}
            for x in ROOMS:
                coup = 0.0
                for (a, b), g in COUPLING.items():
                    gg = g * scales["coupling_scale"]
                    if a == x:
                        coup += gg * (ta[x] - ta[b])
                    elif b == x:
                        coup += gg * (ta[x] - ta[a])
                dta[x] = dt * (p[x]["share"] * p_heat + gains[x]
                               - p[x]["H"] * (ta[x] - tf[x])
                               - p[x]["UAa"] * (ta[x] - r["tout"])
                               - coup) / (p[x]["Ca_mj"] * 1e6)
                dtf[x] = dt * (p[x]["H"] * (ta[x] - tf[x])
                               - p[x]["UAf"] * (tf[x] - r["tout"])) \
                    / (p[x]["Cf_mj"] * 1e6)
            for x in ROOMS:
                ta[x] += dta[x]
                tf[x] += dtf[x]
        out.append(dict(t=r["t"], ta=dict(ta), tf=dict(tf), tset=tset,
                        gas_model=gas + dhw_kwh_day / 48.0,
                        gas=r["gas"], tout=r["tout"],
                        tin=r.get("tin_rooms") or {}))
    return out, ta, tf


def objective(rows, win, sets, scales, eta):
    out, _, _ = simulate(rows, win, sets, scales, eta=eta)
    rmse = math.sqrt(sum((o["gas_model"] - o["gas"]) ** 2
                         for o in out) / len(out))
    pen, n_tin = 0.0, 0
    for o in out:
        for room, val in o["tin"].items():
            pen += (o["ta"][room] - val) ** 2
            n_tin += 1
    if n_tin:
        pen = 0.5 * math.sqrt(pen / n_tin)
    else:  # spot anchor only, weak
        ts, spot = SPOT
        near = min(out, key=lambda o: abs((o["t"] - ts).total_seconds()))
        pen = 0.5 * math.sqrt(sum((near["ta"][r] - spot[r]) ** 2
                                  for r in ROOMS) / len(ROOMS))
    # Prior regularisation: scales near 1 unless data demand otherwise.
    reg = 0.15 * sum(math.log(scales[k]) ** 2 for k in
                     ("ua_scale", "h_scale", "ca_scale", "cf_scale",
                      "coupling_scale", "bed_share_factor", "bed_ua_factor"))
    return rmse + pen + reg, rmse


def fit(rows, win, nw, eta):
    """Coordinate descent over regularised scales + setpoints.
    Deliberately coarse: valley is flat, finer = false precision."""
    scales = dict(DEFAULT_SCALES)
    sets = [18.0] * nw
    grid = dict(ua_scale=(0.7, 0.85, 1.0, 1.15, 1.3),
                h_scale=(0.6, 1.0, 1.5), ca_scale=(0.6, 1.0, 1.5),
                cf_scale=(0.6, 1.0, 1.7, 2.5),
                coupling_scale=(0.4, 1.0, 2.0),
                kitchen_gain_w=(0.0, 200.0, 400.0, 800.0),
                bed_share_factor=(0.5, 0.65, 0.8, 1.0),
                bed_ua_factor=(1.0, 1.2, 1.45))
    cur, _ = objective(rows, win, sets, scales, eta)
    for _ in range(2):
        for k, vals in grid.items():
            for v in vals:
                tr = dict(scales, **{k: v})
                val, _ = objective(rows, win, sets, tr, eta)
                if val < cur:
                    cur, scales = val, tr
        for b in range(nw):
            for s in (15, 16, 17, 18, 19, 20, 21):
                tr = sets[:]
                tr[b] = float(s)
                val, _ = objective(rows, win, tr, scales, eta)
                if val < cur:
                    cur, sets = val, tr
    _, rmse = objective(rows, win, sets, scales, eta)
    return scales, sets, rmse


def load_tin_rooms(path):
    """Per-room Tin: Tuya device export or generic t_<room>_c columns.
    Returns {room: [(datetime, temp_c)]}."""
    series = defaultdict(list)
    keys = {"front": ("front", "living"), "kitchen": ("kitchen",),
            "bedroom1": ("bedroom 1", "bedroom1", "bed1"),
            "bedroom2": ("bedroom 2", "bedroom2", "bed2")}
    with open(path, newline="") as f:
        for r in csv.DictReader(f):
            ts = r.get("timestamp_utc") or r.get("timestamp")
            if not ts:
                continue
            t = parse_ts(ts)
            for room in ROOMS:
                v = r.get(f"t_{room}_c")
                if v not in (None, ""):
                    series[room].append((t, float(v)))
            if r.get("temp_c") not in (None, "", "None"):
                dev = (r.get("device") or "").lower()
                for room, names in keys.items():
                    if any(n in dev for n in names):
                        series[room].append((t, float(r["temp_c"])))
                        break
    return {r: sorted(v) for r, v in series.items() if v}


def attach_tin_rooms(rows, series, max_gap_h=1.0):
    n = 0
    for room, pts in series.items():
        j = 0
        for r in rows:
            while j + 1 < len(pts) and \
                    abs((pts[j + 1][0] - r["t"]).total_seconds()) <= \
                    abs((pts[j][0] - r["t"]).total_seconds()):
                j += 1
            if abs((pts[j][0] - r["t"]).total_seconds()) <= max_gap_h * 3600:
                r.setdefault("tin_rooms", {})[room] = pts[j][1]
                n += 1
    return n


def chart(out, scales, path_png, path_pdf, note):
    p = room_params(scales)
    t = [o["t"] for o in out]
    fig, axes = plt.subplots(4, 1, figsize=(12, 13),
                             gridspec_kw=dict(height_ratios=[3, 2, 2.4, 2]))
    import textwrap
    fig.suptitle("House gas model — multi-room (air + fabric per room), "
                 "thermostat in front room\n"
                 + "\n".join(textwrap.wrap(note, 105)), fontsize=12)

    ax = axes[0]
    ax.plot(t, [o["tout"] for o in out], color="tab:blue", lw=1.2,
            label="Tout (coastal Wales, Open-Meteo)")
    for room in ROOMS:
        ax.plot(t, [o["ta"][room] for o in out], color=COLORS[room], lw=1.6,
                label=f"{LABELS[room]} Ta (model)")
        pts = [(o["t"], o["tin"][room]) for o in out if room in o["tin"]]
        if pts:
            ax.plot([x[0] for x in pts], [x[1] for x in pts],
                    color=COLORS[room], lw=0, marker=".", ms=4,
                    label=f"{LABELS[room]} Tin (measured)")
    tset = [o["tset"] if o["tset"] is not None else float("nan") for o in out]
    ax.plot(t, tset, color="tab:green", lw=1.4, drawstyle="steps-post",
            label="Front-room setpoint (inferred per heating window)")
    if not any(o["tin"] for o in out):
        ts, spot = SPOT
        for room in ROOMS:
            ax.plot([ts], [spot[room]], "o", color=COLORS[room], ms=7,
                    mec="black")
        ax.annotate("spot 14 Dec eve: front 20.3 (control), kitchen 21.1 "
                    "(+0.8),\nbedrooms 16.6 (-3.7)",
                    (ts, spot["front"]), fontsize=8,
                    xytext=(-300, -38), textcoords="offset points",
                    bbox=dict(boxstyle="round,pad=0.3", fc="white",
                              alpha=0.85, ec="none"))
    ax.set_ylabel("degC")
    ax.legend(fontsize=8, loc="upper left", ncol=2)
    ax.grid(alpha=0.3)
    ax.set_title("Per-room air temperatures: front tends to setpoint, "
                 "other rooms float", fontsize=10)

    ax = axes[1]
    for room in ROOMS[1:]:
        ax.plot(t, [o["ta"][room] - o["ta"]["front"] for o in out],
                color=COLORS[room], lw=1.6,
                label=f"{LABELS[room]} - front (model offset)")
    ax.axhline(0, color="black", lw=0.8)
    ax.set_ylabel("degC offset")
    ax.legend(fontsize=8)
    ax.grid(alpha=0.3)
    ax.set_title("Room offsets vs front room (kitchen overshoot, "
                 "bedroom undershoot)", fontsize=10)

    ax = axes[2]
    ax.bar(t, [o["gas"] for o in out], width=0.02, color="tab:orange",
           alpha=0.75, label="Gas actual (kWh / 30 min)")
    ax.plot(t, [o["gas_model"] for o in out], color="tab:purple", lw=1.6,
            label="Gas model (dependent variable)")
    ax.set_ylabel("kWh / 30 min")
    ax.legend(fontsize=8)
    ax.grid(alpha=0.3)
    ax.set_title("Gas: actual vs model", fontsize=10)

    ax = axes[3]
    for room in ROOMS:
        ax.plot(t, [o["tf"][room] for o in out], color=COLORS[room], lw=1.4,
                ls="--", label=f"{LABELS[room]} fabric Tf (model, latent)")
    ax.plot(t, [o["tout"] for o in out], color="tab:blue", lw=1.0,
            label="Tout")
    ax.set_ylabel("degC")
    ax.legend(fontsize=8, ncol=2)
    ax.grid(alpha=0.3)
    ax.set_title("Per-room fabric temperatures (slow states, memory)",
                 fontsize=10)
    for axx in axes:
        axx.xaxis.set_major_formatter(mdates.DateFormatter("%d %b %H:%M"))
        plt.setp(axx.get_xticklabels(), rotation=30, ha="right", fontsize=8)
    fig.tight_layout(rect=[0, 0, 1, 0.96])
    fig.savefig(path_png, dpi=150)
    fig.savefig(path_pdf)
    plt.close(fig)


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[1])
    ap.add_argument("--bright", default=DEFAULT_BRIGHT)
    ap.add_argument("--tin", default=None,
                    help="per-room Tin CSV: Tuya timestamp,device,temp_c "
                         "or timestamp_utc,t_front_c,t_kitchen_c,...")
    ap.add_argument("--eta", type=float, default=0.90)
    ap.add_argument("--dhw-kwh-day", type=float, default=0.0)
    ap.add_argument("--refit", action="store_true",
                    help="explicit refit; default reuses stored fit")
    ap.add_argument("--predict-days", type=int, default=0)
    ap.add_argument("--tout-const", type=float, default=4.0)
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
        n_tin = attach_tin_rooms(rows, load_tin_rooms(args.tin))
    win, nw = heating_windows(rows)

    stored_path = os.path.join(args.out_dir, "gas_model_multiroom_fit.json")
    if not args.refit and os.path.exists(stored_path):
        with open(stored_path) as f:
            stored = json.load(f)
        scales, sets = stored["scales"], list(stored["setpoints"])
        if len(sets) < nw:
            sets += [sets[-1] if sets else 20.0] * (nw - len(sets))
        sets = sets[:nw]
        fit_source = "stored"
        _, rmse = objective(rows, win, sets, scales, args.eta)
        print("Reusing stored multi-room fit (prior-dominated); "
              "pass --refit to refit.")
    else:
        scales, sets, rmse = fit(rows, win, nw, args.eta)
        fit_source = "refit"

    out, ta_end, tf_end = simulate(rows, win, sets, scales, eta=args.eta,
                                   dhw_kwh_day=args.dhw_kwh_day)
    p = room_params(scales)
    ua = ua_total(p)
    daily = defaultdict(lambda: [0.0, 0.0])
    for o in out:
        daily[o["t"].date()][0] += o["gas"]
        daily[o["t"].date()][1] += o["gas_model"]
    ts, spot = SPOT
    near = min(out, key=lambda o: abs((o["t"] - ts).total_seconds()))

    print(f"Bright rows with gas: {len(rows)} ({rows[0]['t']} .. "
          f"{rows[-1]['t']}), per-room Tin points attached: {n_tin}")
    print(f"Heating windows: {nw}, setpoints: {sets}")
    print(f"Fitted scales ({fit_source}, regularised, prior-dominated): "
          + ", ".join(f"{k}={v}" for k, v in scales.items()))
    print("Per-room params (priors ASSUMED, scales fitted):")
    for room in ROOMS:
        q = p[room]
        print(f"  {LABELS[room]}: UAa={q['UAa']:.0f} UAf={q['UAf']:.0f} "
              f"H={q['H']:.0f} W/K, Ca={q['Ca_mj']:.1f} Cf={q['Cf_mj']:.1f} "
              f"MJ/K, radiator share={q['share']:.2f}")
    print(f"UA_total={ua:.0f} W/K, eta={args.eta} ASSUMED; steady hold "
          f"gas {ua*10/args.eta/1000:.2f} kW at Tset-Tout=10K")
    for day in sorted(daily):
        a, m = daily[day]
        print(f"  {day}: gas actual {a:.2f} kWh, model {m:.2f} kWh, "
              f"residual {m-a:+.2f}")
    print(f"Half-hour gas RMSE {rmse:.2f} kWh")
    print(f"Spot {ts} model vs measured: " + ", ".join(
        f"{room} {near['ta'][room]:.1f} vs {spot[room]} "
        f"(offset {near['ta'][room]-near['ta']['front']:+.1f})"
        for room in ROOMS))
    print("End Ta: " + ", ".join(f"{r} {ta_end[r]:.1f}" for r in ROOMS)
          + "; Tf: " + ", ".join(f"{r} {tf_end[r]:.1f}" for r in ROOMS))

    note = (f"UA_total {ua:.0f} W/K, eta {args.eta} assumed, room priors "
            "assumed + regularised scales; "
            + ("per-room Tin measured" if n_tin else
               "NO per-room Tin series - spot temps only, illustrative"))
    png = os.path.join(args.out_dir, "gas_model_multiroom_chart.png")
    pdf = os.path.join(args.out_dir, "gas_model_multiroom_chart.pdf")
    chart(out, scales, png, pdf, note)
    html = os.path.join(args.out_dir, "gas_model_multiroom_chart.html")
    with open(html, "w") as f:
        f.write("<!doctype html><title>House gas model — multi-room</title>"
                f"<h1>House gas model — multi-room</h1><p>{note}</p>"
                '<img src="gas_model_multiroom_chart.png" '
                'style="max-width:100%">')
    print(f"Chart: {png}\n       {pdf}\n       {html}")

    result = dict(scales=scales, setpoints=sets, eta_assumed=args.eta,
                  fit_source=fit_source, UA_total_W_per_K=round(ua, 1),
                  gas_rmse_kwh_30m=round(rmse, 3),
                  rooms={r: {k: round(v, 3) for k, v in p[r].items()}
                         for r in ROOMS},
                  coupling_W_per_K={f"{a}-{b}": g * scales["coupling_scale"]
                                    for (a, b), g in COUPLING.items()},
                  daily={str(d): dict(actual=round(v[0], 2),
                                      model=round(v[1], 2))
                         for d, v in sorted(daily.items())},
                  spot_model={r: round(near["ta"][r], 2) for r in ROOMS},
                  spot_measured=spot, tin_points=n_tin,
                  priors_assumed=PRIORS)
    with open(stored_path, "w") as f:
        json.dump(result, f, indent=2)

    if args.predict_days:
        at = parse_schedule(args.setpoint_schedule)
        start = datetime.now(timezone.utc).replace(hour=0, minute=0,
                                                   second=0, microsecond=0)
        prows, pwin, psets = [], [], []
        for i in range(args.predict_days * 48):
            t = start + timedelta(minutes=30 * i)
            prows.append(dict(t=t, gas=0.0, elec=0.03,
                              tout=args.tout_const, solar=0.0, tin=None))
            s = at(t)
            if s is None:
                pwin.append(-1)
            else:
                pwin.append(len(psets))
                psets.append(s)
        pred, _, _ = simulate(prows, pwin, psets, scales, eta=args.eta)
        path = os.path.join(args.out_dir, "gas_model_multiroom_prediction.csv")
        with open(path, "w", newline="") as f:
            w = csv.writer(f)
            w.writerow(["timestamp_utc", "t_out_c", "setpoint_c"]
                       + [f"ta_{r}_c" for r in ROOMS] + ["gas_kwh_30m"])
            for o in pred:
                w.writerow([o["t"].isoformat(), o["tout"], o["tset"]]
                           + [round(o["ta"][r], 2) for r in ROOMS]
                           + [round(o["gas_model"], 3)])
        pdaily = defaultdict(float)
        for o in pred:
            pdaily[o["t"].date()] += o["gas_model"]
        print(f"Prediction ({args.setpoint_schedule}, "
              f"Tout {args.tout_const}):")
        for d in sorted(pdaily):
            print(f"  {d}: {pdaily[d]:.1f} kWh gas")
        print(f"Wrote {path}")


if __name__ == "__main__":
    main()
