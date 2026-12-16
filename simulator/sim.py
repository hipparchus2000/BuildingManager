#!/usr/bin/env python3
"""
Intelligent building control — simulator (no hardware).

Simulates the occupant's 300-year-old stone house in coastal Wales, with:
  * 4 rooms (Living, Bedroom 1, Bedroom 2, Kitchen) with thermal mass
    (slow to warm, slow to cool — stone house, see DESIGN.md §2)
  * synthetic outside weather (coastal Wales, December) — or Open-Meteo
    if --weather open-meteo is given and the network works, else synthetic
  * scriptable presence scenarios (home / away / approaching, dog home or not)
  * a deterministic controller (5-15 min loop, hard limits 12-22 C,
    max setback, 30-min anti-short-cycle, manual override wins,
    door-open >15 min does NOT raise the setpoint)
  * an LLM supervisor (hourly / on events) — real Qwen2.5-1.5B via
    llama-server if --llm llama is given and it answers, otherwise a
    clearly-labelled MOCK LLM (rule-based lead-time estimator).
    The controller adopts a recommendation only if it is in bounds
    and confidence >= 0.5; anything else is ignored and logged.
  * ENERGY: gas kWh from boiler on-time (15Ri, 15 kW max, ~91% seasonal
    efficiency — see README/ENERGY.md) + electricity baseline + boiler
    auxiliary load. Costed at configurable tariffs (placeholders by
    default — edit them, they are NOT the occupant's real energy supplier tariff).
  * a dumb-thermostat baseline (fixed timer) run on the same house,
    for comparison on comfort AND energy.

Usage:
    python3 sim.py --scenario scenarios/day_out_dog_home.json
    python3 sim.py --scenario scenarios/week_london.json --days 7
    python3 sim.py --scenario scenarios/day_out_dog_home.json --llm llama
    python3 sim.py --scenario scenarios/day_out_dog_home.json --weather open-meteo
    python3 sim.py --scenario scenarios/day_out_dog_home.json --gas-pence 6.5 --elec-pence 25.0
    python3 sim.py --list-scenarios

Outputs (in output/):
    <scenario>_timeseries.csv   — 10-min rows: temps, setpoint, demand, presence,
                                  outside temp/wind, gas/electricity kWh
    <scenario>_energy.csv       — hourly gas/electricity kWh + cost
    <scenario>_summary.json     — comfort + energy metrics, LLM vs baseline
    <scenario>_chart.png        — temps/setpoint/presence + energy
    <scenario>_log.txt          — controller + LLM decisions

No hardware, no Pi, no boiler, no account access. Simulated data only.
"""
import argparse
import csv
import json
import math
import os
import random
import sys
import time
import urllib.request
from datetime import datetime, timedelta

HERE = os.path.dirname(os.path.abspath(__file__))
SCEN_DIR = os.path.join(HERE, "scenarios")
OUT_DIR = os.path.join(HERE, "output")

# ---------------------------------------------------------------- house model
# Room thermal model: exponential approach to a target temperature.
#   heating on : target = setpoint + 1.5, tau_on  ~5 h  (radiators warm the air)
#   heating off: target = outside temp,  tau_off ~28 h (stone walls = heat battery)
# Wind shortens tau_off (more heat loss off the sea) and lowers the
# effective outside temperature a little. Door open halves tau_off for
# the living room while it is open (extra draught loss).
# These taus are GUESSES to be measured on the real house (DESIGN.md §2,
# §7 Phase 1) — they are the single biggest uncertainty in the sim.
ROOMS = {
    # name: (initial temp C, tau_on h, tau_off h, heater share)
    "living":   (20.3, 4.5, 26.0, 0.40),
    "bedroom1": (16.0, 5.5, 30.0, 0.20),
    "bedroom2": (17.2, 5.5, 30.0, 0.20),
    "kitchen":  (19.9, 5.0, 28.0, 0.20),
}
# Humidity: drifts toward outside humidity; door open pulls it faster.
ROOM_HUMIDITY = {"living": 62.0, "bedroom1": 62.0, "bedroom2": 56.0, "kitchen": 56.0}

# ---------------------------------------------------------------- energy model
# Worcester Bosch Greenstar 15Ri (ErP datasheet):
#   rated heat output 15 kW, seasonal space-heating efficiency 91-92%,
#   useful efficiency 87.7% at full load / high temp, 97% at 30% load /
#   low temp, aux electricity 0.044 kW full load, 0.018 kW part load,
#   0.003-0.006 kW standby.
# Model (stated assumption, not a measurement): when demand is on, the
# boiler modulates between 5 kW (min, ~30% load) and 15 kW (max),
# scaling with how far the living room is below setpoint, and the
# useful efficiency is 0.90 (between the 87.7% and 97% datasheet points).
#   gas_kWh = heat_kWh / 0.90
# Sanity check: 8 h/day on at ~9 kW heat => ~80 kWh gas/day
#   => ~£5.20/day at 6.5p/kWh => ~£156/month, close to the occupant's
#   ~£153/month in cold months. That is a check, not a calibration.
BOILER_MAX_KW = 15.0
BOILER_MIN_KW = 5.0
BOILER_EFFICIENCY = 0.90
BOILER_AUX_FULL_KW = 0.044
BOILER_AUX_PART_KW = 0.018
BOILER_AUX_STANDBY_KW = 0.004
# Household electricity baseline (fridge, Pi 5 ~6 W, router, standby...).
# Placeholder: 0.12 kW average. NOT measured — edit in the scenario/config.
BASE_ELEC_KW = 0.12

# ---------------------------------------------------------------- controller
COMFORT_C = 20.5
MIN_SETPOINT_C = 12.0   # frost protection — never below, by automation
MAX_SETPOINT_C = 22.0   # never above, by automation
AWAY_DOG_HOME_C = 16.0  # shallow setback, dog home alone
AWAY_BOTH_OUT_C = 13.0  # deeper setback, both out
HOLIDAY_C = 12.0
MIN_SWITCH_MIN = 30     # anti-short-cycle: no demand change more often
OVERRIDE_HOURS = 2.0
DOOR_OPEN_LIMIT_MIN = 15
LLM_MIN_CONFIDENCE = 0.5


def clamp(v, lo, hi):
    return max(lo, min(hi, v))


# ---------------------------------------------------------------- weather
def synthetic_weather(hour):
    """coastal Wales in December: cold, windy, diurnal swing. Deterministic."""
    # base 5 C, +/- 2 C diurnal (coldest ~05:00, warmest ~14:00)
    temp = 5.0 + 2.0 * math.sin((hour - 9.0) / 24.0 * 2 * math.pi)
    # cold snap on day 3 (hours 48-72): -3 C
    if 48 <= hour < 72:
        temp -= 3.0
    wind_mph = 25.0 + 12.0 * math.sin(hour / 7.3) + 5.0 * math.sin(hour / 3.1)
    wind_mph = max(5.0, wind_mph)
    humidity = 82.0 + 5.0 * math.sin(hour / 11.0)
    return temp, wind_mph, humidity


def open_meteo_archive(lat=52.4, lon=-4.1, days=7):
    """Historical outside temps from the Open-Meteo archive (free, no key)
    for the last `days` days in coastal Wales; None on any failure (offline)."""
    end = datetime.now().date() - timedelta(days=1)
    start = end - timedelta(days=days - 1)
    url = ("https://archive-api.open-meteo.com/v1/archive?latitude=%s&longitude=%s"
           "&start_date=%s&end_date=%s&hourly=temperature_2m,relative_humidity_2m,wind_speed_10m"
           "&wind_speed_unit=mph&timezone=Europe%%2FLondon" % (lat, lon, start, end))
    try:
        with urllib.request.urlopen(url, timeout=10) as r:
            data = json.load(r)
        h = data["hourly"]
        out = []
        for i in range(len(h["time"])):
            out.append((h["temperature_2m"][i],
                        h["wind_speed_10m"][i] if h.get("wind_speed_10m") else 20.0,
                        h["relative_humidity_2m"][i] if h.get("relative_humidity_2m") else 82.0))
        print(f"[weather] Open-Meteo archive: {start} to {end} ({len(out)} hours, real historical data).",
              file=sys.stderr)
        return out
    except Exception as e:  # noqa: BLE001 - offline is expected; fall back
        print(f"[weather] Open-Meteo archive unavailable ({e}); using synthetic winter week.", file=sys.stderr)
        return None


def open_meteo_weather(lat=52.4, lon=-4.1):
    """Try Open-Meteo (free, no key) for coastal Wales; return None on any failure."""
    url = ("https://api.open-meteo.com/v1/forecast?latitude=%s&longitude=%s"
           "&hourly=temperature_2m,relative_humidity_2m,wind_speed_10m"
           "&wind_speed_unit=mph&forecast_days=7&timezone=Europe%%2FLondon" % (lat, lon))
    try:
        with urllib.request.urlopen(url, timeout=10) as r:
            data = json.load(r)
        h = data["hourly"]
        out = []
        for i in range(len(h["time"])):
            out.append((h["temperature_2m"][i],
                        h["wind_speed_10m"][i],
                        h["relative_humidity_2m"][i]))
        return out
    except Exception as e:  # noqa: BLE001 - offline is expected; fall back
        print(f"[weather] Open-Meteo unavailable ({e}); using synthetic weather.", file=sys.stderr)
        return None


# ---------------------------------------------------------------- LLM
LLM_PROMPT_TEMPLATE = """You are the heating supervisor for a 300-year-old stone house in coastal Wales.
Current room temps: {temps}. 24h trend: {trend}. Outside: {outside:.1f} C, wind {wind:.0f} mph, forecast low {fcast_low:.1f} C.
the occupant is {presence} (ETA {eta}); dog is {dog}. Heating is currently {demand}, setpoint {setpoint:.1f} C.
The house falls {fall:.2f} C/h when off and rises {rise:.2f} C/h when on at this outside temperature.
Recommend a setpoint and a pre-heat start time, or "no change", with one sentence of reasoning and a confidence 0-1.
Never recommend below 12 C or above 22 C. If a door has been open >15 min, say so instead of raising the setpoint.
Reply ONLY as JSON: {{"recommended_setpoint": <number|null>, "preheat_start_minutes": <number|null>, "reasoning": "<one sentence>", "confidence": <0-1>}}"""


class MockLLM:
    """Rule-based stand-in, CLEARLY labelled. Computes a lead time from
    measured fall/rise rates, ETA and the comfort gap — the arithmetic
    the real LLM is supposed to do, without pretending to be an LLM."""

    def __init__(self):
        self.name = "MOCK (rule-based lead-time estimator — NOT Qwen)"

    def recommend(self, ctx):
        gap = COMFORT_C - ctx["living_temp"]
        eta = ctx.get("eta_min")
        if ctx["presence"] == "home":
            sp = COMFORT_C if gap > 0.3 else None
            return {"recommended_setpoint": sp, "preheat_start_minutes": None,
                    "reasoning": "the occupant is home; hold comfort." if sp else "Already at comfort; no change.",
                    "confidence": 0.9}
        if ctx["presence"] == "approaching" and eta is not None:
            # time needed to close the gap at the measured rise rate
            need_min = (gap / max(ctx["rise_rate"], 0.2)) * 60.0 if gap > 0.3 else 0.0
            start_in = max(0.0, eta - need_min)
            sp = COMFORT_C if gap > 0.3 else None
            return {"recommended_setpoint": sp,
                    "preheat_start_minutes": round(start_in),
                    "reasoning": f"Gap {gap:.1f} C needs ~{need_min:.0f} min at {ctx['rise_rate']:.2f} C/h; ETA {eta:.0f} min, so start in ~{start_in:.0f} min.",
                    "confidence": 0.85}
        if ctx["presence"] == "away":
            sp = AWAY_DOG_HOME_C if ctx["dog_home"] else AWAY_BOTH_OUT_C
            return {"recommended_setpoint": sp, "preheat_start_minutes": None,
                    "reasoning": "the occupant away; hold setback (%s)." % ("dog home" if ctx["dog_home"] else "both out"),
                    "confidence": 0.9}
        if ctx["presence"] == "holiday":
            return {"recommended_setpoint": HOLIDAY_C, "preheat_start_minutes": None,
                    "reasoning": "Holiday mode; hold frost protection 12 C, no pre-heat until return.",
                    "confidence": 0.9}
        return {"recommended_setpoint": None, "preheat_start_minutes": None,
                "reasoning": "Presence unknown; hold last safe state.", "confidence": 0.4}


class LlamaLLM:
    """Real Qwen2.5-1.5B via llama-server (same server as the voice
    assistant). Only used with --llm llama; any failure falls back
    to the mock and is logged as such."""

    def __init__(self, url="http://localhost:8080"):
        self.name = f"Qwen2.5-1.5B via llama-server ({url})"
        self.url = url.rstrip("/")

    def recommend(self, ctx):
        import requests  # local import: only needed for the real LLM path
        prompt = LLM_PROMPT_TEMPLATE.format(
            temps=", ".join(f"{k} {v:.1f}C" for k, v in ctx["temps"].items()),
            trend=ctx["trend"], outside=ctx["outside"], wind=ctx["wind"],
            fcast_low=ctx["forecast_low"], presence=ctx["presence"],
            eta=ctx.get("eta_min") if ctx.get("eta_min") is not None else "n/a",
            dog="home" if ctx["dog_home"] else "with the occupant",
            demand="on" if ctx["demand"] else "off", setpoint=ctx["setpoint"],
            fall=ctx["fall_rate"], rise=ctx["rise_rate"])
        body = {"model": "qwen2.5-1.5b-instruct",
                "messages": [{"role": "user", "content": prompt}],
                "temperature": 0.2, "max_tokens": 200}
        r = requests.post(self.url + "/v1/chat/completions", json=body, timeout=30)
        r.raise_for_status()
        text = r.json()["choices"][0]["message"]["content"]
        # the model may wrap the JSON in prose; take the first {...} block
        start, end = text.find("{"), text.rfind("}")
        if start < 0 or end <= start:
            raise ValueError(f"no JSON in LLM reply: {text[:200]!r}")
        return json.loads(text[start:end + 1])


# ---------------------------------------------------------------- scenarios
def load_scenario(path):
    with open(path) as f:
        sc = json.load(f)
    sc.setdefault("days", 3)
    sc.setdefault("comfort_c", COMFORT_C)
    sc.setdefault("events", [])
    sc.setdefault("door_events", [])
    sc.setdefault("manual_overrides", [])
    return sc


def presence_at(sc, hour):
    """Return (state, dog_home, eta_min) at sim hour `hour`."""
    state, dog_home, eta = "home", True, None
    for ev in sc["events"]:
        if hour >= ev["at_hour"]:
            state = ev["state"]
            dog_home = ev.get("dog_home", dog_home)
            eta = ev.get("eta_min")
    return state, dog_home, eta


def door_open_at(sc, hour, door="front"):
    for ev in sc.get("door_events", []):
        if ev.get("door", "front") == door and ev["from_hour"] <= hour < ev["to_hour"]:
            return True
    return False


# ---------------------------------------------------------------- simulation
def run(sc, llm, weather_mode="synthetic", gas_pence=6.5, elec_pence=25.0,
        dt_min=10, log=None):
    days = sc["days"]
    total_h = days * 24
    steps = int(total_h * 60 / dt_min)
    dt_h = dt_min / 60.0

    temps = {k: v[0] for k, v in ROOMS.items()}
    hum = dict(ROOM_HUMIDITY)
    setpoint = COMFORT_C
    demand = False
    last_switch_h = -10.0
    override_until_h = -1.0
    door_open_since = None

    # history for fall/rise rates (living room, last 24 h of readings)
    hist = []  # (hour, living temp, demand)
    rows, hourly_energy = [], []
    llm_calls, llm_adopted, llm_rejected = 0, 0, 0
    decisions = []
    gas_kwh_total = elec_kwh_total = 0.0
    gas_day = elec_day = 0.0
    current_day = 0

    if weather_mode == "open-meteo":
        om = open_meteo_weather()
    elif weather_mode == "historical":
        om = open_meteo_archive(days=days)
    else:
        om = None

    for step in range(steps):
        hour = step * dt_h
        day = int(hour // 24)
        if day != current_day:
            hourly_energy.append({"day": current_day + 1, "gas_kwh": round(gas_day, 2),
                                  "elec_kwh": round(elec_day, 2),
                                  "gas_cost_gbp": round(gas_day * gas_pence / 100, 2),
                                  "elec_cost_gbp": round(elec_day * elec_pence / 100, 2)})
            gas_day = elec_day = 0.0
            current_day = day

        if om and int(hour) < len(om):
            outside, wind, out_hum = om[int(hour)][0], om[int(hour)][1], om[int(hour)][2]
        else:
            outside, wind, out_hum = synthetic_weather(hour)
        fcast_low = min(synthetic_weather(h)[0] for h in range(int(hour), int(hour) + 24))

        state, dog_home, eta = presence_at(sc, hour)
        front_open = door_open_at(sc, hour, "front")
        back_open = door_open_at(sc, hour, "back")
        door_open = front_open or back_open
        if door_open and door_open_since is None:
            door_open_since = hour
        if not door_open:
            door_open_since = None
        door_open_min = (hour - door_open_since) * 60 if door_open_since is not None else 0

        # manual overrides from the scenario
        for ov in sc.get("manual_overrides", []):
            if abs(hour - ov["at_hour"]) < dt_h / 2:
                override_until_h = hour + OVERRIDE_HOURS
                setpoint = clamp(ov["setpoint_c"], MIN_SETPOINT_C, MAX_SETPOINT_C)
                decisions.append((hour, f"MANUAL OVERRIDE to {setpoint:.1f} C for {OVERRIDE_HOURS}h"))
                if log:
                    log.append(f"[{hour:6.1f}h] MANUAL OVERRIDE to {setpoint:.1f} C")

        # ---- LLM supervisor: hourly, and on presence change ----
        llm_rec = None
        if step % int(60 / dt_min) == 0 or (step > 0 and presence_at(sc, hour - dt_h)[0] != state):
            # fall/rise rates from history (living room, last 6 h)
            recent = [h for h in hist if h[0] >= hour - 6]
            off = [h for h in recent if not h[2]]
            on = [h for h in recent if h[2]]
            fall = (off[0][1] - off[-1][1]) / max(0.1, (off[-1][0] - off[0][0])) if len(off) >= 2 else 0.5
            rise = (on[-1][1] - on[0][1]) / max(0.1, (on[-1][0] - on[0][0])) if len(on) >= 2 else 1.0
            fall, rise = clamp(fall, 0.05, 2.0), clamp(rise, 0.2, 3.0)
            trend = f"living {temps['living']:.1f} C, {'falling' if fall > 0 else 'rising'} {abs(fall):.2f} C/h when off"
            ctx = {"temps": dict(temps), "living_temp": temps["living"], "trend": trend,
                   "outside": outside, "wind": wind, "forecast_low": fcast_low,
                   "presence": state, "eta_min": eta, "dog_home": dog_home,
                   "demand": demand, "setpoint": setpoint,
                   "fall_rate": fall, "rise_rate": rise}
            llm_calls += 1
            try:
                llm_rec = llm.recommend(ctx)
            except Exception as e:  # noqa: BLE001 - LLM failure must not stop the sim
                llm_rec = {"recommended_setpoint": None, "preheat_start_minutes": None,
                           "reasoning": f"LLM call failed ({e}); holding last state.",
                           "confidence": 0.0}
                decisions.append((hour, f"LLM ERROR: {e}; ignored"))
            sp = llm_rec.get("recommended_setpoint")
            conf = llm_rec.get("confidence", 0.0)
            if sp is None:
                llm_rejected += 1
                decisions.append((hour, f"LLM: no change ({llm_rec.get('reasoning','')})"))
            elif conf < LLM_MIN_CONFIDENCE:
                llm_rejected += 1
                decisions.append((hour, f"LLM REJECTED low confidence {conf}: {llm_rec.get('reasoning','')}"))
            elif not (MIN_SETPOINT_C <= sp <= MAX_SETPOINT_C):
                llm_rejected += 1
                decisions.append((hour, f"LLM REJECTED out of bounds {sp}: {llm_rec.get('reasoning','')}"))
            elif door_open_min > DOOR_OPEN_LIMIT_MIN and sp > setpoint:
                llm_rejected += 1
                decisions.append((hour, f"LLM REJECTED: door open {door_open_min:.0f} min, not raising setpoint"))
            else:
                llm_adopted += 1
                # pre-heat start: if the LLM says start in N minutes, hold
                # the setback until then (only relevant when approaching)
                if llm_rec.get("preheat_start_minutes") and llm_rec["preheat_start_minutes"] > 0:
                    decisions.append((hour, f"LLM: pre-heat in {llm_rec['preheat_start_minutes']} min, "
                                            f"hold {setpoint:.1f} C (rec {sp:.1f} C, conf {conf})"))
                else:
                    setpoint = float(sp)
                    decisions.append((hour, f"LLM ADOPTED setpoint {setpoint:.1f} C "
                                            f"(conf {conf}): {llm_rec.get('reasoning','')}"))
            if log:
                log.append(f"[{hour:6.1f}h] LLM ({llm.name}): {json.dumps(llm_rec)}")

        # ---- deterministic controller (every step) ----
        # target setpoint from presence, unless a manual override is active
        if hour < override_until_h:
            target = setpoint  # manual wins
        elif state == "home":
            target = sc["comfort_c"]
        elif state == "approaching":
            target = setpoint  # LLM owns the pre-heat decision; hold its setpoint
        elif state == "away":
            target = AWAY_DOG_HOME_C if dog_home else AWAY_BOTH_OUT_C
        elif state == "holiday":
            target = HOLIDAY_C
        else:  # unknown — hold last safe state
            target = setpoint
        target = clamp(target, MIN_SETPOINT_C, MAX_SETPOINT_C)
        # controller only moves the setpoint toward the target when the LLM
        # has not just set it (approaching/home handled above); for
        # home/away/holiday the target IS the rule, so adopt it directly.
        if state in ("home", "away", "holiday") and hour >= override_until_h:
            setpoint = target
        # demand: on if living room is below setpoint - 0.3 (hysteresis),
        # off if above setpoint + 0.3; anti-short-cycle 30 min.
        want_on = temps["living"] < setpoint - 0.3
        want_off = temps["living"] > setpoint + 0.3
        if demand and want_off and (hour - last_switch_h) * 60 >= MIN_SWITCH_MIN:
            demand, last_switch_h = False, hour
        elif not demand and want_on and (hour - last_switch_h) * 60 >= MIN_SWITCH_MIN:
            demand, last_switch_h = True, hour

        # ---- house physics ----
        wind_factor = 1.0 + wind / 80.0
        for name, (_init, tau_on, tau_off, _share) in ROOMS.items():
            tau = tau_on if demand else tau_off / wind_factor
            if door_open and name == "living":
                tau = tau / 2.0  # draught
            tgt = (setpoint + 1.5) if demand else outside
            temps[name] += (tgt - temps[name]) * (1 - math.exp(-dt_h / tau))
            # humidity drifts toward outside humidity
            hum[name] += (out_hum - hum[name]) * (1 - math.exp(-dt_h / 12.0))

        # ---- energy (this step) ----
        if demand:
            gap = max(0.0, setpoint - temps["living"])
            heat_kw = clamp(BOILER_MIN_KW + (BOILER_MAX_KW - BOILER_MIN_KW) * (gap / 3.0),
                            BOILER_MIN_KW, BOILER_MAX_KW)
            gas_kw = heat_kw / BOILER_EFFICIENCY
            aux_kw = BOILER_AUX_FULL_KW if heat_kw > 10 else BOILER_AUX_PART_KW
        else:
            heat_kw = 0.0
            gas_kw = 0.0
            aux_kw = BOILER_AUX_STANDBY_KW
        gas_kwh = gas_kw * dt_h
        elec_kwh = (BASE_ELEC_KW + aux_kw) * dt_h
        gas_kwh_total += gas_kwh
        elec_kwh_total += elec_kwh
        gas_day += gas_kwh
        elec_day += elec_kwh

        hist.append((hour, temps["living"], demand))
        rows.append({"hour": round(hour, 2), "day": day + 1,
                     "outside_c": round(outside, 2), "wind_mph": round(wind, 1),
                     "living_c": round(temps["living"], 2), "bedroom1_c": round(temps["bedroom1"], 2),
                     "bedroom2_c": round(temps["bedroom2"], 2), "kitchen_c": round(temps["kitchen"], 2),
                     "living_humidity": round(hum["living"], 1),
                     "setpoint_c": round(setpoint, 2), "demand_on": int(demand),
                     "presence": state, "dog_home": int(dog_home),
                     "eta_min": eta if eta is not None else "",
                     "door_open": int(door_open), "door_open_min": round(door_open_min, 1),
                     "heat_kw": round(heat_kw, 2), "gas_kwh_step": round(gas_kwh, 4),
                     "elec_kwh_step": round(elec_kwh, 4),
                     "gas_kwh_cum": round(gas_kwh_total, 2), "elec_kwh_cum": round(elec_kwh_total, 2)})

    hourly_energy.append({"day": current_day + 1, "gas_kwh": round(gas_day, 2),
                          "elec_kwh": round(elec_day, 2),
                          "gas_cost_gbp": round(gas_day * gas_pence / 100, 2),
                          "elec_cost_gbp": round(elec_day * elec_pence / 100, 2)})

    # ---- metrics ----
    home_rows = [r for r in rows if r["presence"] in ("home", "approaching")]
    comfort_rows = [r for r in home_rows if 19.0 <= r["living_c"] <= 21.5]
    comfort_pct = 100.0 * len(comfort_rows) / max(1, len(home_rows))
    cold_returns = 0
    prev_state = None
    for r in rows:
        if r["presence"] == "home" and prev_state in ("away", "approaching", "holiday") and r["living_c"] < 18.0:
            cold_returns += 1
        prev_state = r["presence"]
    on_hours = sum(r["demand_on"] for r in rows) * dt_h
    metrics = {"days": days, "comfort_pct_home": round(comfort_pct, 1),
               "cold_returns_below_18c": cold_returns,
               "heating_on_hours": round(on_hours, 1),
               "heating_on_pct": round(100 * on_hours / total_h, 1),
               "gas_kwh": round(gas_kwh_total, 1), "elec_kwh": round(elec_kwh_total, 1),
               "gas_cost_gbp": round(gas_kwh_total * gas_pence / 100, 2),
               "elec_cost_gbp": round(elec_kwh_total * elec_pence / 100, 2),
               "total_cost_gbp": round(gas_kwh_total * gas_pence / 100 + elec_kwh_total * elec_pence / 100, 2),
               "min_living_c": round(min(r["living_c"] for r in rows), 1),
               "max_living_c": round(max(r["living_c"] for r in rows), 1),
               "llm_calls": llm_calls, "llm_adopted": llm_adopted, "llm_rejected": llm_rejected,
               "llm_name": llm.name}
    return rows, hourly_energy, metrics, decisions


# ---------------------------------------------------------------- baseline
def run_baseline(sc, weather_mode="synthetic", gas_pence=6.5, elec_pence=25.0, dt_min=10):
    """Dumb thermostat: fixed timer, 20.5 C 07:00-09:00 and 16:00-22:30,
    15 C otherwise. Same house, same weather, same presence — only the
    control differs, so the comparison is apples-to-apples."""
    days = sc["days"]
    total_h = days * 24
    steps = int(total_h * 60 / dt_min)
    dt_h = dt_min / 60.0
    temps = {k: v[0] for k, v in ROOMS.items()}
    gas_kwh_total = elec_kwh_total = 0.0
    rows = []
    if weather_mode == "open-meteo":
        om = open_meteo_weather()
    elif weather_mode == "historical":
        om = open_meteo_archive(days=days)
    else:
        om = None
    for step in range(steps):
        hour = step * dt_h
        hod = hour % 24
        if om:
            outside, wind, _ = om[int(hour)][0], om[int(hour)][1], om[int(hour)][2]
        else:
            outside, wind, _ = synthetic_weather(hour)
        setpoint = COMFORT_C if (7 <= hod < 9 or 16 <= hod < 22.5) else 15.0
        demand = temps["living"] < setpoint - 0.3
        wind_factor = 1.0 + wind / 80.0
        for name, (_i, tau_on, tau_off, _s) in ROOMS.items():
            tau = tau_on if demand else tau_off / wind_factor
            tgt = (setpoint + 1.5) if demand else outside
            temps[name] += (tgt - temps[name]) * (1 - math.exp(-dt_h / tau))
        if demand:
            gap = max(0.0, setpoint - temps["living"])
            heat_kw = clamp(BOILER_MIN_KW + (BOILER_MAX_KW - BOILER_MIN_KW) * (gap / 3.0),
                            BOILER_MIN_KW, BOILER_MAX_KW)
            gas_kw, aux_kw = heat_kw / BOILER_EFFICIENCY, BOILER_AUX_FULL_KW if heat_kw > 10 else BOILER_AUX_PART_KW
        else:
            gas_kw, aux_kw = 0.0, BOILER_AUX_STANDBY_KW
        gas_kwh_total += gas_kw * dt_h
        elec_kwh_total += (BASE_ELEC_KW + aux_kw) * dt_h
        state, _dog, _eta = presence_at(sc, hour)
        rows.append({"hour": round(hour, 2), "living_c": round(temps["living"], 2),
                     "setpoint_c": setpoint, "demand_on": int(demand), "presence": state})
    home_rows = [r for r in rows if r["presence"] in ("home", "approaching")]
    comfort = 100.0 * len([r for r in home_rows if 19.0 <= r["living_c"] <= 21.5]) / max(1, len(home_rows))
    on_hours = sum(r["demand_on"] for r in rows) * dt_h
    return {"days": days, "comfort_pct_home": round(comfort, 1),
            "heating_on_hours": round(on_hours, 1),
            "gas_kwh": round(gas_kwh_total, 1), "elec_kwh": round(elec_kwh_total, 1),
            "gas_cost_gbp": round(gas_kwh_total * gas_pence / 100, 2),
            "elec_cost_gbp": round(elec_kwh_total * elec_pence / 100, 2),
            "total_cost_gbp": round(gas_kwh_total * gas_pence / 100 + elec_kwh_total * elec_pence / 100, 2),
            "min_living_c": round(min(r["living_c"] for r in rows), 1),
            "max_living_c": round(max(r["living_c"] for r in rows), 1)}


# ---------------------------------------------------------------- chart + outputs
def write_outputs(name, rows, hourly_energy, metrics, baseline, decisions, log_lines):
    os.makedirs(OUT_DIR, exist_ok=True)
    base = os.path.join(OUT_DIR, name)
    with open(base + "_timeseries.csv", "w", newline="") as f:
        w = csv.DictWriter(f, fieldnames=list(rows[0].keys()))
        w.writeheader()
        w.writerows(rows)
    with open(base + "_energy.csv", "w", newline="") as f:
        w = csv.DictWriter(f, fieldnames=["day", "gas_kwh", "elec_kwh", "gas_cost_gbp", "elec_cost_gbp"])
        w.writeheader()
        w.writerows(hourly_energy)
    summary = {"scenario": name, "llm_controlled": metrics, "dumb_baseline": baseline}
    if baseline:
        summary["comparison"] = {
            "gas_kwh_saved": round(baseline["gas_kwh"] - metrics["gas_kwh"], 1),
            "gas_kwh_saved_pct": round(100 * (baseline["gas_kwh"] - metrics["gas_kwh"]) / max(1, baseline["gas_kwh"]), 1),
            "total_cost_saved_gbp": round(baseline["total_cost_gbp"] - metrics["total_cost_gbp"], 2),
            "comfort_change_pp": round(metrics["comfort_pct_home"] - baseline["comfort_pct_home"], 1),
            "heating_hours_saved": round(baseline["heating_on_hours"] - metrics["heating_on_hours"], 1)}
    with open(base + "_summary.json", "w") as f:
        json.dump(summary, f, indent=2)
    with open(base + "_log.txt", "w") as f:
        f.write("\n".join(log_lines) + "\n\nDECISIONS\n" +
                "\n".join(f"[{h:6.1f}h] {d}" for h, d in decisions) + "\n")
    # chart
    try:
        import matplotlib
        matplotlib.use("Agg")
        import matplotlib.pyplot as plt
        hours = [r["hour"] for r in rows]
        fig, axes = plt.subplots(3, 1, figsize=(12, 9), sharex=True)
        ax = axes[0]
        ax.plot(hours, [r["living_c"] for r in rows], label="Living")
        ax.plot(hours, [r["bedroom1_c"] for r in rows], label="Bedroom 1", alpha=0.7)
        ax.plot(hours, [r["kitchen_c"] for r in rows], label="Kitchen", alpha=0.7)
        ax.plot(hours, [r["setpoint_c"] for r in rows], label="Setpoint", ls="--", color="black")
        ax.plot(hours, [r["outside_c"] for r in rows], label="Outside", alpha=0.7)
        ax.set_ylabel("°C")
        ax.set_title(f"{name} — temperatures & setpoint (LLM: {metrics['llm_name']})")
        ax.legend(ncol=3, fontsize=8)
        ax.grid(alpha=0.3)
        ax = axes[1]
        ax.fill_between(hours, [r["demand_on"] for r in rows], step="mid", alpha=0.4, label="Heating demand")
        ax.set_ylabel("demand on/off")
        ax.set_yticks([0, 1])
        # presence as text bands
        ax2 = ax.twinx()
        pres = {"home": 1, "approaching": 0.7, "away": 0.3, "holiday": 0.0, "unknown": 0.5}
        ax2.plot(hours, [pres.get(r["presence"], 0.5) for r in rows], color="green", alpha=0.6, label="Presence")
        ax2.set_ylabel("presence")
        ax2.set_yticks([0, 0.3, 0.7, 1.0])
        ax2.set_yticklabels(["holiday", "away", "approach", "home"], fontsize=8)
        ax.set_title("Heating demand & presence")
        ax.grid(alpha=0.3)
        ax = axes[2]
        ax.plot(hours, [r["gas_kwh_cum"] for r in rows], label="Gas (cum kWh)")
        ax.plot(hours, [r["elec_kwh_cum"] for r in rows], label="Electricity (cum kWh)")
        ax.set_ylabel("kWh (cumulative)")
        ax.set_xlabel("Simulated hour")
        ax.set_title(f"Energy — gas {metrics['gas_kwh']} kWh (£{metrics['gas_cost_gbp']}), "
                     f"elec {metrics['elec_kwh']} kWh (£{metrics['elec_cost_gbp']})")
        ax.legend(fontsize=8)
        ax.grid(alpha=0.3)
        fig.tight_layout()
        fig.savefig(base + "_chart.png", dpi=120)
        plt.close(fig)
    except Exception as e:  # noqa: BLE001
        print(f"[chart] could not draw chart: {e}", file=sys.stderr)
    return summary


def main():
    ap = argparse.ArgumentParser(description="Intelligent building control simulator (no hardware)")
    ap.add_argument("--scenario", default="scenarios/day_out_dog_home.json")
    ap.add_argument("--days", type=int, default=None)
    ap.add_argument("--llm", choices=["mock", "llama"], default="mock",
                    help="mock = rule-based stand-in (default); llama = real Qwen via llama-server on localhost:8080")
    ap.add_argument("--llama-url", default="http://localhost:8080")
    ap.add_argument("--weather", choices=["synthetic", "open-meteo", "historical"], default="synthetic",
                    help="synthetic = December model; open-meteo = 7-day forecast; historical = last 7 days from the Open-Meteo archive (falls back to a synthetic winter week offline)")
    ap.add_argument("--gas-pence", type=float, default=6.5, help="gas tariff, p/kWh (placeholder — edit me)")
    ap.add_argument("--elec-pence", type=float, default=25.0, help="electricity tariff, p/kWh (placeholder — edit me)")
    ap.add_argument("--no-baseline", action="store_true")
    ap.add_argument("--list-scenarios", action="store_true")
    args = ap.parse_args()

    if args.list_scenarios:
        for f in sorted(os.listdir(SCEN_DIR)):
            if f.endswith(".json"):
                print(f)
        return

    sc = load_scenario(args.scenario)
    if args.days:
        sc["days"] = args.days
    name = os.path.splitext(os.path.basename(args.scenario))[0]

    if args.llm == "llama":
        llm = LlamaLLM(args.llama_url)
        # probe once; fall back to mock if the server is not there
        try:
            import requests
            requests.get(args.llama_url + "/health", timeout=3)
        except Exception as e:  # noqa: BLE001
            print(f"[llm] llama-server not reachable ({e}); using MOCK LLM.", file=sys.stderr)
            llm = MockLLM()
    else:
        llm = MockLLM()

    print(f"Scenario: {name} ({sc['days']} days)  LLM: {llm.name}  weather: {args.weather}")
    print(f"Tariffs (placeholders): gas {args.gas_pence}p/kWh, elec {args.elec_pence}p/kWh")
    log_lines = [f"Scenario {name}, {sc['days']} days, LLM: {llm.name}, weather: {args.weather}"]
    t0 = time.time()
    rows, hourly_energy, metrics, decisions = run(
        sc, llm, weather_mode=args.weather,
        gas_pence=args.gas_pence, elec_pence=args.elec_pence, log=log_lines)
    baseline = {} if args.no_baseline else run_baseline(
        sc, weather_mode=args.weather, gas_pence=args.gas_pence, elec_pence=args.elec_pence)
    summary = write_outputs(name, rows, hourly_energy, metrics, baseline, decisions, log_lines)
    print(f"Done in {time.time() - t0:.1f}s. Outputs in {OUT_DIR}/")
    print(json.dumps(summary, indent=2))


if __name__ == "__main__":
    main()
