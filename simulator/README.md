# Intelligent building control — simulator (no hardware)

Tests the *brain* of the design in `../DESIGN.md` without touching the
boiler, the Pi, or any sensor. Pure Python, simulated house, simulated
weather, simulated presence, simulated energy. Nothing here talks to
the occupant's house, his energy supplier account, or any real device.

## What it is

- **House model** (`sim.py`): 4 rooms (Living, Bedroom 1, Bedroom 2,
  Kitchen), each with thermal mass — exponential approach to a target
  temperature, slow to warm and slow to cool (stone house, DESIGN.md §2).
  Initial temps are the occupant's real 7 Dec readings (Living 20.3 °C, Kitchen
  19.9 °C, Bedroom 2 17.2 °C, Bedroom 1 16.0 °C). Wind shortens the
  cooling time constant; a door left open doubles the living-room
  draught loss while it is open.
- **Weather**: synthetic coastal Wales December by default (5 ± 2 °C,
  wind 25 ± 12 mph, cold snap on day 3). `--weather open-meteo` uses
  the free Open-Meteo 7-day forecast; `--weather historical` uses
  real past weather from the Open-Meteo archive (last 7 days), and
  falls back to a synthetic winter week if offline.
- **Presence**: scriptable scenarios in `scenarios/*.json` — home /
  away / approaching (with ETA) / holiday, dog home or with the occupant.
  No phone/GPS in the simulator; presence is an input file.
- **Controller**: deterministic, every 10 min, exactly as in DESIGN.md
  §4.3 — hard limits 12–22 °C, setback 16 °C (dog home) / 13 °C
  (both out) / 12 °C (holiday), 30-min anti-short-cycle, manual
  override wins for 2 h, door open >15 min does NOT raise the setpoint,
  unknown presence holds the last safe state.
- **LLM supervisor**: hourly / on presence change. By default a
  **MOCK LLM** — a rule-based lead-time estimator, clearly labelled
  as NOT Qwen. It computes how long the comfort gap will take to
  close at the measured rise rate and starts pre-heat accordingly.
  With `--llm llama` it talks to a real Qwen2.5-1.5B via llama-server
  on `http://localhost:8080` (same server as the occupant's voice assistant);
  if the server is not there it falls back to the mock and logs it.
  The controller adopts a recommendation only if it is in bounds
  (12–22 °C) and confidence ≥ 0.5; anything else is ignored and logged.
- **Baseline**: the same house, same weather, same presence, run
  under a dumb thermostat (fixed timer 07:00–09:00 and 16:00–22:30
  at 20.5 °C, 15 °C otherwise) — so the comparison is apples-to-apples.
- **System identification** (`identify.py`): see "Learning the house"
  below.

## Energy (the occupant asked for this — he has smart meters with energy supplier)

Gas and electricity are modelled and logged per step, per day, and
in total, and costed — and compared against the dumb baseline.

**Gas model (stated assumption, not a measurement).** Worcester Bosch
Greenstar 15Ri ErP datasheet: rated heat output **15 kW**, seasonal
space-heating efficiency **91–92%**, useful efficiency 87.7% at full
load / high temp and 97% at 30% load / low temp. The sim assumes the
boiler modulates 5–15 kW of heat output (scaling with how far the
living room is below setpoint) at **90% useful efficiency**, so
`gas kWh = heat kWh / 0.90`. Aux electricity is the datasheet's
0.044 kW full load / 0.018 kW part load / ~0.004 kW standby.

**Electricity model.** Baseline household load **0.12 kW** (fridge,
Pi 5 ~6 W, router, standby — a placeholder, NOT measured) plus the
boiler aux load above.

**Tariffs are placeholders** — gas 6.5p/kWh, electricity 25p/kWh
by default. They are NOT the occupant's real energy supplier tariff. Change them with
`--gas-pence` / `--elec-pence`.

**Sanity check.** The day-out run uses ~117 kWh gas/day, ~£7.60/day
at 6.5p — about £230/month if every day were like that, vs the occupant's
~£153/month in cold months. The sim days are colder (outside 0–7 °C)
and the house starts from a cold-ish state, so being in the same
ballpark is the check; it is not a calibration. If the real house
uses less, the model's heat-loss rate is too high — which is exactly
what the system-identification step below is for.

### Feeding in real energy supplier smart-meter data later

No account access here, and nothing below has been signed up for.
Realistic routes for the occupant's energy supplier smart meters (SMETS, via the DCC —
the national smart-meter network), cheapest first:

1. **energy supplier online account / app** — energy supplier shows usage history; check
   whether it offers a CSV download of half-hourly gas/electricity.
   Supplier portals vary; Octopus is the gold standard here, energy supplier's
   export is more limited. Free, no hardware.
2. **Bright app (Hildebrand, free)** — pulls half-hourly electricity
   and gas from the DCC after verification (MPAN + meter details),
   no hardware needed, data usually a day behind. This is the
   recommended first route: free, supplier-independent, works with
   SMETS2 (and some SMETS1).
3. **n3rgy (free consumer API)** — direct DCC access, half-hourly
   data via an API keyed to the MPAN. Same data as Bright, but
   programmatic — the route to automate feeding the simulator /
   the Pi. Free for consumers.
4. **Glow CAD / Glow Display (~£70–£98, Hildebrand)** — a Consumer
   Access Device that joins the meter's Zigbee HAN and gives
   near-real-time readings (electricity ~10 s, gas ~30 min) over
   local MQTT + the Bright app. The only route that is fast enough
   for *control* (half-hourly is fine for learning UA/C, too slow
   for a 10-min control loop). Costs money and hardware.
5. **Subject access request (UK GDPR)** — the occupant can ask energy supplier for all
   half-hourly consumption data held for his MPAN; they have one
   calendar month to supply it, free. Slow, but it gets the full
   history.
6. **In-home display (IHD)** — the display energy supplier supplied shows live
   usage and cost, but does not export data; useful as a cross-check,
   not as a feed.

What the sim would need from any of these: a CSV with timestamp,
gas kWh and electricity kWh per half hour, plus the Tuya temps for
the same period and outside temp (Open-Meteo archive). Feed that
CSV to `identify.py --csv` (with the heat column replaced by the
boiler's heat output — see the caveat in "Learning the house":
gas kWh is fuel in, not heat out; divide by ~0.90 efficiency).

## Learning the house — system identification (`identify.py`)

the occupant's idea: the AI should determine the house's thermal properties
("thermal porosity" — heat-loss coefficient / U-value / thermal mass,
i.e. how leaky and how slow the house is) from energy in, outside
temp and inside temp, then simulate from historical temperatures.

Grey-box model (single zone):
```
dT_in/dt = ( Q_heat - UA * (T_in - T_out) ) / C
```
- **UA** (W/K) — heat-loss coefficient: how leaky the house is.
- **C** (J/K) — effective thermal mass: how much heat the stone stores.
- **tau = C / UA** — the house time constant (hours to respond).

Fitted by linear least squares on `dT = (dt/C)·Q − (dt·UA/C)·(T_in − T_out)`.

**Known-truth test** — a single-zone house generated with known
UA/C, sensor noise added, then fitted blind:
| True | Recovered (10-min steps) | Recovered (hourly) |
|---|---|---|
| UA 250 W/K, C 30 MJ/K, tau 33.3 h | UA 254 (+1.6%), C 32.6 (+8.5%), tau 35.6 h, R² 0.58 | UA 253 (+1.2%), C 33.2 (+10.6%), tau 36.4 h, R² 0.96 |
| UA 350 W/K, C 45 MJ/K, tau 35.7 h | UA 358 (+2.4%), C 48.5 (+7.7%), tau 37.6 h, R² 0.23 | UA 353 (+0.9%), C 49.4 (+9.8%), tau 38.9 h, R² 0.90 |

So the method works: UA recovers to ~1–2%, C to ~8–11%. The low R²
on 10-min steps is expected — a 10-min temperature step is tiny
next to ±0.05 °C sensor noise. Aggregating to hourly bins
(`--step-hours 1`, using bin-start temperatures — bin *means* bias
C upwards, which was caught and fixed during testing) raises R² to
~0.9. For real Tuya data (2-hourly, ±0.1 °C) aggregation is essential,
and a week or two of data is needed, not a day.

**Fit to the simulated 4-room house** (living room, day-out scenario):
effective UA ~271 W/K, C ~30 MJ/K, tau ~31 h, R² 0.67 (10-min) /
0.84 (hourly). There is no single "true" value here — the sim is
4 rooms, not 1 zone — so this is an *effective* value, and the
agreement with the known-truth tau (~33 h) is reassuring.

**In the real house, this is how the LLM would learn:** start with
a rough UA/C (e.g. UA ~250–350 W/K, C ~30 MJ/K from the sim), refine
it weekly from real Tuya temps + energy supplier smart-meter gas (÷0.90 for
heat out) + Open-Meteo outside temp, then use the learned model —
not a guess — to predict pre-heat lead time: `hours needed =
(comfort − current) / rise rate`, where the rise rate comes from
the fitted model at today's outside temperature. The LLM's job then
becomes explaining and handling exceptions ("door's been open 40
min, don't just turn the boiler up"), not doing the arithmetic.

## GUI

```bash
python3 gui.py            # http://127.0.0.1:8765, opens a browser
python3 gui.py --port 9000 --no-browser
```

Single file, standard library only. Pick a scenario, vary days, comfort
temperature, away setbacks, insulation improvement % (a what-if: longer
cooling time constant, not a measurement) and tariffs; it runs the smart
controller and the dumb-timer baseline and charts room temperatures,
setpoint, outside temperature and heating demand, with a comparison
table. Same caveats as below: synthetic weather, mock supervisor,
placeholder tariffs.

If a fit JSON exists (`output/fit_report.json` from `fit_report.py`,
legacy `output/gas_model_fit.json`, or `--fit-json PATH` / env
`BUILDINGMANAGER_FIT_JSON`) the GUI displays the fitted UA, tau_fast
and tau_slow with the 5% profile interval and preliminary/fitted
status instead of bare guesses. Display only by default — scenario
numbers are unchanged (week-away smart 558.7 vs dumb 868.2 kWh).
An opt-in checkbox scales the rooms' cooling tau by the fitted slow
tau (capped x0.5-x3): a crude what-if mapping between two different
model shapes, not a calibration. With no fit file the GUI falls back
to the guessed taus and says so; a corrupt/implausible fit file is
ignored the same way.

## How to run it

```bash
cd simulator
python3 sim.py --list-scenarios
python3 sim.py --scenario scenarios/day_out_dog_home.json
python3 sim.py --scenario scenarios/week_london.json
python3 sim.py --scenario scenarios/day_out_dog_home.json --weather historical
python3 sim.py --scenario scenarios/day_out_dog_home.json --gas-pence 7.2 --elec-pence 27.5
python3 sim.py --scenario scenarios/day_out_dog_home.json --llm llama   # real Qwen, if llama-server is running
python3 identify.py --known-truth
python3 identify.py --known-truth --step-hours 1
python3 identify.py --csv output/day_out_dog_home_timeseries.csv --step-hours 1
```

Needs Python 3 + matplotlib + numpy (both present in this
environment). No network needed except `--weather open-meteo` /
`--weather historical` and `--llm llama`.

## Outputs (`output/`)

Per scenario `<name>`:
- `<name>_timeseries.csv` — 10-min rows: room temps, humidity,
  setpoint, demand, presence, ETA, door state, heat kW, gas/elec
  kWh per step and cumulative.
- `<name>_energy.csv` — per-day gas/electricity kWh and cost.
- `<name>_summary.json` — comfort + energy metrics, LLM vs baseline.
- `<name>_chart.png` — temps/setpoint, demand/presence, cumulative energy.
- `<name>_log.txt` — every LLM recommendation and controller decision.

## Results (mock LLM — NOT Qwen; synthetic December weather unless noted)

| Scenario | LLM comfort* | Gas | Cost | Baseline comfort | Baseline gas | Gas saved |
|---|---|---|---|---|---|---|
| day out, dog home (3 d) | 82.8% | 349.5 kWh | £25.16 | 25.9% | 377.6 kWh | 7.4% (£1.84) |
| day out, both out (3 d) | 89.8% | 329.3 kWh | £23.83 | 22.5% | 377.6 kWh | 12.8% (£3.17) |
| week away, London (7 d) | 68.6% | 558.7 kWh | £41.86 | 32.4% | 868.2 kWh | 35.6% (£20.29) |
| day out, dog home — real historical weather 5–7 Dec 2026 (6–12 °C) | 91.6% | 255.0 kWh | £18.96 | 45.5% | 266.3 kWh | 4.2% (£0.75) |

\* Comfort = % of time at home with the living room at 19–21.5 °C.

Read these as *directional*, not as a savings promise:
- The big win is comfort, not energy. The dumb timer leaves the
  house cold most of the time it is occupied (22–32% comfort) because
  a stone house cannot warm up in a 2-hour morning burst. The
  LLM-controlled version is at 83–90% comfort on day-out scenarios.
- Energy saving is modest on day-out runs (7–13%) and large only on
  the week away (36%) — because the dumb baseline heats an empty
  house all week. That is the honest shape of it: setback saves
  money mainly when you are away for days, not hours.
- **The headline finding: a 30-minute approach ETA is too late.**
  In the day-out runs the house still fell to ~16 °C and all 3
  returns (dog-home run) / 2 returns (both-out run) were below
  18 °C on arrival, even though the LLM started pre-heat the moment
  "approaching" was signalled. At ~1 °C/h rise, closing a 4–5 °C
  gap needs 4–5 hours, not 30 minutes. So the approach ring in
  DESIGN.md (2–5 km, ~10–30 min drive) will NOT deliver a warm
  house. The fix is either a much earlier trigger (leaving work /
  leaving London, hours ahead) or a shallower daytime setback
  (hold 17–18 °C instead of 16 °C) so the gap is smaller. The
  simulator is the right place to test that trade-off before
  buying any hardware.
- Heating on-time is *longer* under LLM control (43.7 h vs 30.3 h
  over 3 days) but gas use is *lower* — because it fires at lower
  modulation (smaller gap to setpoint) for longer, instead of the
  baseline's short, hard bursts. On-time alone is a misleading
  metric; kWh is the one that matters.
- Week-away minimum living-room temp was 11.6 °C — just under the
  12 °C frost floor, because of the ±0.3 °C hysteresis. In the real
  controller the floor should be set a little higher (e.g. demand
  on at 12.3 °C) so the room never actually drops below 12 °C.

## Caveats — read before believing any number here

- The room time constants (tau_on ~5 h, tau_off ~26–30 h) are
  **guesses**, not measurements. They are the single biggest
  uncertainty. Measure the real fall/rise rates first (DESIGN.md §7
  Phase 1 / "Learning the house" above) and re-run with fitted values.
- The mock LLM is a rule, not a model. The real Qwen may do better
  (it can weigh wind, door events, forecast) or worse (it can
  hallucinate a setpoint). `--llm llama` exists to test that on the
  Pi; it has not been run here.
- Gas/electricity tariffs are placeholders. The boiler model
  (5–15 kW modulation, 90% efficiency) is a datasheet-based
  assumption, not a measurement of the occupant's boiler.
- The dumb baseline is deliberately dumb (fixed timer). A well-tuned
  conventional programmer would do better than 22–32% comfort —
  the comparison shows what the LLM adds over a *bad* timer, not
  over the best possible dumb control.
- Door calibration is unconfirmed in real life; in the sim the
  front door is simply open 13:00–13:30 on day 1 of the dog-home run.

## Files

- `sim.py` — the simulator (house + weather + presence + controller
  + LLM interface + energy + baseline + charts).
- `identify.py` — system identification: fit UA/C from energy +
  inside/outside temps; known-truth validation.
- `scenarios/*.json` — presence/door/manual-override scenarios.
- `output/` — generated CSVs, summaries, charts, logs.

## House gas model — two-state, thermostat-controlled (`gas_model.py`, 15 Dec 2026)

Built from the occupant's proposal: external coastal Wales weather (Open-Meteo) +
Bright half-hourly gas + internal Tuya temperatures. Electricity is used
only as a small internal-gains proxy, not reported/charted.

the occupant's corrections are the design: **Tin tends to the setpoint** (Tin is
the controlled variable, **gas is the dependent variable**), and internal
temp **took days to drop to setpoint** while away (14.5–17 °C unheated),
so the model is **two-state**, not single-tau. The thermostat is in the
**front (living) room**, so front-room Tin is the control variable Ta
tracks; other rooms are offsets, not a whole-house mean — 14 Dec evening
spot: front room 20.3 °C (control point), kitchen 21.1 °C (**+0.8
overshoot**, cooking/internal gains), bedrooms 16.6 °C (**−3.7
undershoot**, distribution/losses). Fit Tin series should be the
front-room sensor (`--tin-device`), not a room average.

```
Ca dTa/dt = eta*P_gas + Q_gains - H*(Ta-Tf) - UAa*(Ta-Tout)
Cf dTf/dt =                     H*(Ta-Tf) - UAf*(Tf-Tout)
UA_total  = UAa + H*UAf/(H+UAf);  steady hold gas = UA_total*(Tset-Tout)/eta
```

Air/fast tau ~hours, fabric/slow tau ~days; the fabric state carries
memory, so warm-up gas stays high long after Ta nears setpoint and
cooldown tails over days. A single-node UA/C misfits both transients.
Heating runs in timer windows; inside a window the boiler modulates Ta
toward Tset, outside it gas ~0 and the house coasts. Setpoints are taken
from a supplied schedule, inferred from Tin plateaus, or (default, no Tin
series locally yet) inferred per gas-burst window — that identifies the
house, it does not forecast the timer.

First fit (13–14 Dec 2026 Bright data, Tout 8–13 °C, no local Tin series,
spot readings only): UA_total ~226 W/K, tau_fast ~3.1 h, tau_slow
~2.9 days, eta 0.90 **assumed**; 13 Dec model 10.4 vs actual 10.18 kWh,
14 Dec model 42.9 vs actual 50.55 kWh, half-hour RMSE 0.96 kWh. The
profile over UA_total is flat (~50–250 W/K within ~10% objective):
**parameters are not identifiable from 2 mild days without Tin** — treat
as illustrative. Reliable fit needs 2–4 weeks incl. cold weather, Tin
at ≤1 h, the real timer/setpoint schedule, and a long cooldown + warm-up.

```bash
python3 gas_model.py                     # chart, reusing stored fit
python3 gas_model.py --refit             # explicit refit (see guard below)
python3 gas_model.py --tin tuya.csv --refit  # Tuya export or timestamp_utc,t_in_c
python3 gas_model.py --predict-days 7 --tout-const 4 \
    --setpoint-schedule "07:00=20,09:00=off,16:00=20,22:30=15"
```

Chart (`output/gas_model_chart.png`): front-room Ta/Tf/Tout/setpoint
(spot control point 20.3 °C with kitchen/bedroom offsets annotated), gas
actual vs model, cumulative, residuals, and the 10-day cooldown tail.
Chart regenerated 15 Dec with the front-room control point; the
preliminary fit numbers above are unchanged (no refit). **Refit guard:**
a default run reuses `output/gas_model_fit.json` — in the flat valley a
casual refit wanders (test: UA 226→~129 W/K, tau_slow 2.9→~19 d) without
fitting better. Refit only with `--refit`, once 2–4 weeks of Bright data
and ideally front-room Tin have landed.

## House gas model — multi-room (`gas_model_multiroom.py`, 15 Dec 2026)

the occupant approved a multi-room version. Single-room `gas_model.py` stays
intact. Rooms: front/living (**thermostat control**), kitchen, bedroom 1,
bedroom 2 — each with air + stone-fabric states, coupled through
walls/doors, own external UA and radiator share; boiler total heat is
driven only by front-room error vs setpoint and split by radiator
shares, so kitchen/bedrooms float (kitchen overshoot on internal gains,
bedrooms undershoot). Gas remains the dependent variable.

```
Ca_i dTa_i/dt = share_i*P_heat + Q_gains_i - H_i*(Ta_i-Tf_i)
                - UAa_i*(Ta_i-Tout) - sum_j G_ij*(Ta_i-Ta_j)
Cf_i dTf_i/dt = H_i*(Ta_i-Tf_i) - UAf_i*(Tf_i-Tout)
P_heat = clip(Kp*(Tset-Ta_front)+feedforward, 0, Pmax) in timer windows
```

Per-room priors are **assumed**, splitting the single-room stored fit
(UAa 100, UAf 150, H 800 W/K, Ca 10, Cf 60 MJ/K) by room; radiator
shares/coupling assumed. Fit adjusts only a few regularised scales
(UA/H/Ca/Cf/coupling, kitchen gain, bedroom share/UA) + per-window
setpoints, prior penalty keeping scales near 1. Bedrooms share priors,
so they model identically until per-room data separate them.

Preliminary fit (Bright 13–14 Dec, spot temps only, no per-room Tin
series): UA_total ~244 W/K, eta 0.90 assumed, setpoints 18/16/16/21 °C
inferred; 13 Dec model 12.2 vs actual 10.18 kWh, 14 Dec 44.4 vs
50.55 kWh, half-hour RMSE 0.97 kWh. Spot 14 Dec evening model front
19.4 / kitchen 20.7 (+1.3) / bedrooms 17.1 (−2.3) vs measured
20.3 / 21.1 (+0.8) / 16.6 (−3.7): offset signs right, magnitudes not
yet. **Not identifiable** from 2 mild days + spots — prior-dominated,
illustrative. Needs 2–4 weeks incl. cold weather, per-room Tin ≤1 h
from the Pi, real timer/setpoint schedule, DHW split, cooldown+warm-up.

```bash
python3 gas_model_multiroom.py            # chart, reuse stored fit
python3 gas_model_multiroom.py --refit    # explicit refit (guard as above)
python3 gas_model_multiroom.py --tin tuya.csv --refit  # per-room Tuya export
python3 gas_model_multiroom.py --predict-days 7 --tout-const 4
```

Tin formats: Tuya `timestamp,device,temp_c` (device names containing
front/living, kitchen, bedroom 1/2) or generic
`timestamp_utc,t_front_c,t_kitchen_c,t_bedroom1_c,t_bedroom2_c`.
Chart `output/gas_model_multiroom_chart.png`: per-room Ta vs spots/
setpoint/Tout, offsets vs front, gas actual vs model, per-room fabric.


## Fitted-data pipeline (`fit_report.py`) — the refit, one command

Stdlib-only fast profile fit of the same two-state model as
`gas_model.py`, for when enough half-hourly data has accumulated
(the full `gas_model.py --refit` grid takes minutes; this takes
seconds and reports a profile interval instead of a wandering point):

```bash
python3 fit_report.py --bright /path/to/bright_merged.csv
python3 fit_report.py --bright merged.csv --tin tuya.csv --tin-device front
python3 fit_report.py --self-test        # synthetic known-truth check
python3 fit_report.py --sample-data /tmp/sample_merged.csv
```

Input: merged CSV `timestamp_utc,gas_kwh_30m,elec_kwh_30m,t_out_c`
(blank gas = not yet reported, dropped, never zero). Output:
`output/fit_report.json` (gitignored; contains daily meter totals —
private, never commit it or the input CSV), consumed by `gui.py`.

Method: the prior shape (UAa 100, UAf 150, H 800 W/K) scaled by one
factor, crossed with Ca/Cf/initial-temperature grids; the best few
combinations at each scale get per-window setpoint coordinate
descent (scored on the window + 24 h tail; final objective is the
exact full-series simulation). Uncertainty is the profile: every UA
whose best objective is within 5% / 10% of the overall best. Status
stays **preliminary** until >=14 days of gas, >=48 h below 5 C
outside, a 5% UA interval narrower than 60% of the estimate, and a
front-room Tin series — the reasons are listed in the JSON and GUI.
eta 0.90 is always assumed (confounded with capacitances).

Known-truth self-test (21 synthetic cold days, true UA 202 W/K,
tau_slow 3.8 d, no Tin): recovered UA ~195 W/K with 10% interval
163-257 W/K, but tau_slow point estimate ~1.1 d with a 5% interval
spanning ~1-16 d — UA is recoverable from gas+Tout alone, the slow
tau is not; that needs Tin. Honest intervals, not false precision.

Diagnostic note: on a short, mild, no-Tin dataset the point
estimate wanders in the flat valley exactly as the refit guard
predicts, even though the profile starts to exclude very high UA.
Do not overwrite a stored preliminary fit with such a run, and do
not install its JSON for the GUI. Refit when the criteria above are
met — that is the one command at the top of this section. Keep any
numbers from a real house's meter data out of this repo.
