#!/usr/bin/env python3
"""
BuildingManager — small GUI over the simulator scenarios.

Single file, Python standard library only (no pip installs). Serves a
local web page that runs the existing simulator (sim.py) with the
parameters you choose and charts the result against the dumb-timer
baseline.

Usage:
    python3 gui.py                # http://127.0.0.1:8765, opens a browser
    python3 gui.py --port 9000
    python3 gui.py --no-browser   # just serve, don't open a browser

What you can vary:
  * scenario (presence pattern from scenarios/*.json)
  * days, comfort temperature
  * away setbacks (dog home / both out)
  * insulation improvement % — modelled as a longer cooling time
    constant (tau_off scaled by 1/(1-p)): less heat loss, slower cool.
    This is a what-if knob, not a measurement.
  * gas / electricity tariffs (p/kWh, placeholders by default)

Fitted house parameters: if a fit JSON exists (output/fit_report.json
from fit_report.py, or legacy output/gas_model_fit.json, or
--fit-json PATH / env BUILDINGMANAGER_FIT_JSON) the page displays the
fitted UA / tau_fast / tau_slow with its profile interval and
preliminary/fitted status instead of bare guesses. Display only by
default; an opt-in checkbox scales the rooms' cooling time constant
by the fitted slow tau (a what-if mapping, capped), which changes
the scenario numbers. With no fit file it falls back gracefully to
the guessed time constants and says so.

Honest limits, same as sim.py: synthetic December weather, MOCK
rule-based supervisor (not an LLM), tariffs are placeholders.
Advisory only — nothing here talks to a boiler or any real device.
"""
import argparse
import copy
import json
import os
import threading
import webbrowser
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

import sim

HERE = os.path.dirname(os.path.abspath(__file__))
SCEN_DIR = os.path.join(HERE, "scenarios")
RUN_LOCK = threading.Lock()  # sim parameters are patched per-run; serialise
FIT_PATH = None  # set by --fit-json; else env / output/ defaults


def _num(v, lo, hi):
    return isinstance(v, (int, float)) and lo <= v <= hi


def load_fit(path=None):
    """Fitted UA/tau summary for display, or None (graceful fallback).
    Accepts fit_report.py schema and legacy gas_model_fit.json.
    Never raises: a missing/corrupt/implausible file means guesses."""
    candidates = [path, FIT_PATH,
                  os.environ.get("BUILDINGMANAGER_FIT_JSON"),
                  os.path.join(HERE, "output", "fit_report.json"),
                  os.path.join(HERE, "output", "gas_model_fit.json")]
    for cand in candidates:
        if not cand or not os.path.isfile(cand):
            continue
        try:
            with open(cand) as f:
                raw = json.load(f)
            fit = raw.get("fit", raw)  # fit_report nests under "fit"
            ua = fit.get("UA_total_W_per_K")
            tau_f = fit.get("tau_fast_h")
            tau_s = fit.get("tau_slow_days")
            if not (_num(ua, 20, 1500) and _num(tau_f, 0.1, 48)
                    and _num(tau_s, 0.1, 60)):
                continue
            data = raw.get("data", {})
            return {
                "source_file": os.path.basename(cand),
                "status": raw.get("status", "preliminary"),
                "status_reasons": raw.get("status_reasons", []),
                "UA_total_W_per_K": round(ua),
                "UA_interval_W_per_K":
                    fit.get("UA_profile_interval_5pct_W_per_K"),
                "tau_fast_h": round(tau_f, 1),
                "tau_slow_days": round(tau_s, 1),
                "eta_assumed": fit.get("eta_assumed",
                                       raw.get("eta_assumed", 0.9)),
                "gas_rows": data.get("gas_rows"),
                "gas_span_days": data.get("gas_span_days"),
                "tout_min_c": data.get("tout_min_c"),
                "tout_max_c": data.get("tout_max_c"),
                "tin_points": data.get("tin_points",
                                       raw.get("tin_points")),
            }
        except (OSError, ValueError, TypeError, AttributeError):
            continue
    return None

PAGE = """<!DOCTYPE html>
<html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>BuildingManager — scenario GUI</title>
<style>
 body{font-family:system-ui,sans-serif;margin:1rem auto;max-width:1100px;padding:0 1rem;color:#222}
 h1{font-size:1.4rem;margin:.2rem 0} .sub{color:#555;margin:.2rem 0 1rem}
 .grid{display:grid;grid-template-columns:300px 1fr;gap:1rem}
 @media(max-width:760px){.grid{grid-template-columns:1fr}}
 fieldset{border:1px solid #ccc;border-radius:8px;padding:.8rem}
 label{display:block;margin:.55rem 0 .15rem;font-size:.9rem}
 input,select{width:100%;box-sizing:border-box;padding:.35rem}
 .val{color:#555;font-size:.85rem}
 button{margin-top:.9rem;width:100%;padding:.6rem;font-size:1rem;cursor:pointer}
 .cards{display:grid;grid-template-columns:repeat(auto-fit,minmax(150px,1fr));gap:.6rem;margin-bottom:.8rem}
 .card{border:1px solid #ccc;border-radius:8px;padding:.6rem}
 .card b{display:block;font-size:1.25rem} .card span{color:#555;font-size:.85rem}
 table{border-collapse:collapse;width:100%;margin:.6rem 0}
 th,td{border:1px solid #ddd;padding:.35rem .5rem;text-align:right}
 th:first-child,td:first-child{text-align:left}
 canvas{width:100%;height:320px;border:1px solid #ccc;border-radius:8px}
 .note{color:#555;font-size:.85rem} .err{color:#b00}
</style></head><body>
<h1>BuildingManager — scenario GUI</h1>
<p class="sub">Smart control vs dumb timer, same house, same weather.
Synthetic December weather, mock rule-based supervisor (not an LLM).</p>
<div class="card" id="fitpanel" style="margin-bottom:.8rem"></div>
<div class="grid">
 <fieldset><legend>Scenario</legend>
  <label>Presence pattern</label><select id="scenario"></select>
  <p class="note" id="desc"></p>
  <label>Days <span class="val" id="days_v"></span></label>
  <input type="range" id="days" min="1" max="14" step="1">
  <label>Comfort °C <span class="val" id="comfort_v"></span></label>
  <input type="range" id="comfort" min="18" max="22" step="0.5">
  <label>Away setback, dog home °C <span class="val" id="away_dog_v"></span></label>
  <input type="range" id="away_dog" min="12" max="19" step="0.5">
  <label>Away setback, both out °C <span class="val" id="away_both_v"></span></label>
  <input type="range" id="away_both" min="12" max="19" step="0.5">
  <label>Insulation improvement % <span class="val" id="insulation_v"></span></label>
  <input type="range" id="insulation" min="0" max="50" step="5">
  <label><input type="checkbox" id="use_fitted_tau" style="width:auto">
   Scale cooling tau by fitted slow tau (what-if)</label>
  <label>Gas p/kWh</label><input type="number" id="gas" step="0.1" min="0">
  <label>Electricity p/kWh</label><input type="number" id="elec" step="0.5" min="0">
  <button id="run">Run scenario</button>
  <p class="err" id="err"></p>
 </fieldset>
 <div>
  <div class="cards" id="cards"></div>
  <canvas id="chart" width="1000" height="420"></canvas>
  <p class="note">Living / bedroom 1 / kitchen / outside / setpoint.
  Shaded bands = heating demand on.</p>
  <div id="table"></div>
  <p class="note" id="caveat"></p>
 </div>
</div>
<script>
const $=id=>document.getElementById(id);
const sliders=['days','comfort','away_dog','away_both','insulation'];
function sync(){for(const s of sliders)$(s+'_v').textContent='= '+$(s).value;}
for(const s of sliders)$(s).addEventListener('input',sync);
let scenarios={};
async function load(){
 const r=await fetch('/api/scenarios'); const d=await r.json();
 scenarios=d.scenarios; renderFit(d.fit);
 for(const name of Object.keys(scenarios)){
   const o=document.createElement('option');o.value=name;o.textContent=name;
   $('scenario').appendChild(o);}
 const def=d.defaults;
 $('days').value=def.days;$('comfort').value=def.comfort_c;
 $('away_dog').value=def.away_dog_c;$('away_both').value=def.away_both_c;
 $('insulation').value=0;$('gas').value=def.gas_pence;$('elec').value=def.elec_pence;
 $('scenario').addEventListener('change',()=>{
   $('desc').textContent=scenarios[$('scenario').value].description||'';
   $('days').value=scenarios[$('scenario').value].days;sync();});
 $('scenario').dispatchEvent(new Event('change'));sync();run();
}
function renderFit(f){
 const el=$('fitpanel');
 if(!f){el.innerHTML='<b>No fit file found</b> — room time constants '+
  'below are guesses. Run <code>python3 fit_report.py --bright '+
  'merged.csv</code> to fit UA/tau from half-hourly meter data; '+
  'the GUI then displays the fitted values here.';
  $('use_fitted_tau').disabled=true; return;}
 const iv=f.UA_interval_W_per_K?
  ` (5% profile interval ${f.UA_interval_W_per_K[0]}–${f.UA_interval_W_per_K[1]} W/K)`:'';
 const basis=f.gas_rows?
  ` Based on ${f.gas_rows} gas half-hours over ${f.gas_span_days} days, `+
  `outside ${f.tout_min_c}–${f.tout_max_c} °C, ${f.tin_points||0} Tin points.`:'';
 const why=(f.status_reasons&&f.status_reasons.length)?
  ' Preliminary because: '+f.status_reasons.join('; ')+'.':'';
 el.innerHTML=`<b>Fitted house (${f.status})</b> — UA ≈ ${f.UA_total_W_per_K} W/K${iv}, `+
  `tau_fast ≈ ${f.tau_fast_h} h, tau_slow ≈ ${f.tau_slow_days} days, `+
  `boiler efficiency ${f.eta_assumed} assumed.${basis}${why} `+
  `Source: ${f.source_file}. Scenario runs still use the guessed room `+
  `taus unless the fitted-tau what-if is ticked.`;
}
function card(v,l){return `<div class="card"><b>${v}</b><span>${l}</span></div>`;}
async function run(){
 $('err').textContent='';$('run').disabled=true;$('run').textContent='Running…';
 try{
  const body={scenario:$('scenario').value,days:+$('days').value,
   comfort_c:+$('comfort').value,away_dog_c:+$('away_dog').value,
   away_both_c:+$('away_both').value,insulation_pct:+$('insulation').value,
   gas_pence:+$('gas').value,elec_pence:+$('elec').value,
   use_fitted_tau:$('use_fitted_tau').checked};
  const r=await fetch('/api/run',{method:'POST',
   headers:{'Content-Type':'application/json'},body:JSON.stringify(body)});
  const d=await r.json();
  if(!r.ok)throw new Error(d.error||r.status);
  const m=d.smart,b=d.baseline,c=d.comparison;
  $('cards').innerHTML=
   card(m.gas_kwh+' kWh','smart gas ('+m.days+' days)')+
   card('£'+m.total_cost_gbp.toFixed(2),'smart total cost')+
   card(m.comfort_pct_home+'%','comfort when home')+
   card((c.gas_kwh_saved>=0?'−':'+')+Math.abs(c.gas_kwh_saved)+' kWh',
        'gas vs dumb timer ('+c.gas_kwh_saved_pct+'%)')+
   card('£'+c.total_cost_saved_gbp.toFixed(2),'saved vs dumb timer')+
   card(m.cold_returns_below_18c,'cold returns <18 °C');
  const row=(l,a,bb)=>`<tr><td>${l}</td><td>${a}</td><td>${bb}</td></tr>`;
  $('table').innerHTML='<table><tr><th></th><th>Smart</th><th>Dumb timer</th></tr>'+
   row('Comfort when home %',m.comfort_pct_home,b.comfort_pct_home)+
   row('Gas kWh',m.gas_kwh,b.gas_kwh)+
   row('Electricity kWh',m.elec_kwh,b.elec_kwh)+
   row('Total cost £',m.total_cost_gbp.toFixed(2),b.total_cost_gbp.toFixed(2))+
   row('Heating on hours',m.heating_on_hours,b.heating_on_hours)+
   row('Living room min °C',m.min_living_c,b.min_living_c)+
   row('Living room max °C',m.max_living_c,b.max_living_c)+'</table>';
  $('caveat').textContent=d.caveat;
  draw(d.series);
 }catch(e){$('err').textContent='Error: '+e.message;}
 $('run').disabled=false;$('run').textContent='Run scenario';
}
function draw(s){
 const cv=$('chart'),ctx=cv.getContext('2d'),W=cv.width,H=cv.height;
 ctx.clearRect(0,0,W,H);
 const pad=45,xmax=Math.max(...s.map(r=>r.hour),1);
 let lo=Math.min(...s.map(r=>r.outside_c))-1,hi=23;
 const X=h=>pad+(W-pad-10)*h/xmax, Y=t=>H-30-(H-50)*(t-lo)/(hi-lo);
 ctx.fillStyle='rgba(230,140,40,.18)';
 for(let i=0;i<s.length;i++)if(s[i].demand_on)
   ctx.fillRect(X(s[i].hour),10,Math.max(1,X(s[i].hour+0.5)-X(s[i].hour)),H-40);
 ctx.strokeStyle='#ccc';ctx.fillStyle='#555';ctx.font='12px system-ui';
 for(let t=Math.ceil(lo/5)*5;t<=hi;t+=5){ctx.beginPath();
   ctx.moveTo(pad,Y(t));ctx.lineTo(W-10,Y(t));ctx.stroke();
   ctx.fillText(t+'°',8,Y(t)+4);}
 for(let d=0;d<=xmax/24;d++){ctx.fillText('day '+(d+1),X(d*24)+2,H-10);}
 const line=(key,col,dash)=>{ctx.strokeStyle=col;ctx.lineWidth=1.6;
   ctx.setLineDash(dash||[]);ctx.beginPath();
   s.forEach((r,i)=>i?ctx.lineTo(X(r.hour),Y(r[key])):ctx.moveTo(X(r.hour),Y(r[key])));
   ctx.stroke();ctx.setLineDash([]);};
 line('outside_c','#88a');line('bedroom1_c','#7a7');line('kitchen_c','#c80');
 line('setpoint_c','#000',[5,4]);line('living_c','#c22');
 ctx.lineWidth=1;const labels=[['living','#c22'],['kitchen','#c80'],
  ['bedroom 1','#7a7'],['setpoint','#000'],['outside','#88a']];
 labels.forEach((l,i)=>{ctx.fillStyle=l[1];
   ctx.fillText(l[0],pad+10+i*95,22);});
}
$('run').addEventListener('click',run);
load();
</script></body></html>
"""


def list_scenarios():
    out = {}
    for fn in sorted(os.listdir(SCEN_DIR)):
        if fn.endswith(".json"):
            with open(os.path.join(SCEN_DIR, fn)) as f:
                sc = json.load(f)
            out[os.path.splitext(fn)[0]] = {
                "description": sc.get("description", ""),
                "days": sc.get("days", 3),
            }
    return out


def clamp(v, lo, hi, name):
    v = float(v)
    if not lo <= v <= hi:
        raise ValueError(f"{name} must be between {lo} and {hi}")
    return v


def run_scenario(params):
    """Run smart + baseline with GUI parameters. Patches sim globals
    for the duration of the run and always restores them."""
    name = params.get("scenario", "")
    path = os.path.join(SCEN_DIR, name + ".json")
    if name not in list_scenarios() or not os.path.isfile(path):
        raise ValueError(f"unknown scenario: {name!r}")
    sc = sim.load_scenario(path)
    sc["days"] = int(clamp(params.get("days", sc["days"]), 1, 14, "days"))
    sc["comfort_c"] = clamp(params.get("comfort_c", sim.COMFORT_C), 18, 22, "comfort_c")
    away_dog = clamp(params.get("away_dog_c", sim.AWAY_DOG_HOME_C), 12, 19, "away_dog_c")
    away_both = clamp(params.get("away_both_c", sim.AWAY_BOTH_OUT_C), 12, 19, "away_both_c")
    insulation = clamp(params.get("insulation_pct", 0), 0, 50, "insulation_pct")
    fit = load_fit() if params.get("use_fitted_tau") else None
    fitted_tau_factor = 1.0
    if fit:
        # Map fitted fabric slow tau onto the rooms' guessed cooling
        # tau (mean ~28 h): a what-if scaling, capped so a wandering
        # preliminary fit cannot produce absurd scenarios.
        mean_tau_off = sum(v[2] for v in sim.ROOMS.values()) / len(sim.ROOMS)
        fitted_tau_factor = max(0.5, min(3.0,
            fit["tau_slow_days"] * 24.0 / mean_tau_off))
    gas_pence = clamp(params.get("gas_pence", 6.5), 0, 100, "gas_pence")
    elec_pence = clamp(params.get("elec_pence", 25.0), 0, 200, "elec_pence")

    with RUN_LOCK:
        saved_rooms = copy.deepcopy(sim.ROOMS)
        saved = (sim.COMFORT_C, sim.AWAY_DOG_HOME_C, sim.AWAY_BOTH_OUT_C)
        try:
            factor = fitted_tau_factor
            if insulation:
                factor *= 1.0 / (1.0 - insulation / 100.0)
            if factor != 1.0:
                for room, (init, tau_on, tau_off, share) in sim.ROOMS.items():
                    sim.ROOMS[room] = (init, tau_on, tau_off * factor, share)
            sim.COMFORT_C = sc["comfort_c"]
            sim.AWAY_DOG_HOME_C = away_dog
            sim.AWAY_BOTH_OUT_C = away_both
            rows, _hourly, metrics, _decisions = sim.run(
                sc, sim.MockLLM(), weather_mode="synthetic",
                gas_pence=gas_pence, elec_pence=elec_pence)
            baseline = sim.run_baseline(
                sc, weather_mode="synthetic",
                gas_pence=gas_pence, elec_pence=elec_pence)
        finally:
            sim.ROOMS.clear()
            sim.ROOMS.update(saved_rooms)
            sim.COMFORT_C, sim.AWAY_DOG_HOME_C, sim.AWAY_BOTH_OUT_C = saved

    comparison = {
        "gas_kwh_saved": round(baseline["gas_kwh"] - metrics["gas_kwh"], 1),
        "gas_kwh_saved_pct": round(
            100 * (baseline["gas_kwh"] - metrics["gas_kwh"]) / max(1, baseline["gas_kwh"]), 1),
        "total_cost_saved_gbp": round(
            baseline["total_cost_gbp"] - metrics["total_cost_gbp"], 2),
        "comfort_change_pp": round(
            metrics["comfort_pct_home"] - baseline["comfort_pct_home"], 1),
    }
    series = [{k: r[k] for k in ("hour", "living_c", "bedroom1_c", "kitchen_c",
                                  "outside_c", "setpoint_c", "demand_on",
                                  "presence", "gas_kwh_cum")}
              for r in rows[::3]]  # 10-min steps -> 30-min chart points
    return {
        "scenario": name,
        "smart": metrics,
        "baseline": baseline,
        "comparison": comparison,
        "series": series,
        "fit": load_fit(),
        "fitted_tau_factor": round(fitted_tau_factor, 2),
        "caveat": ("Synthetic December weather; mock rule-based supervisor, "
                   "not an LLM; tariffs are the values you entered. "
                   + (f"Cooling taus scaled x{fitted_tau_factor:.2f} from "
                      "the fitted slow tau (what-if mapping). "
                      if fit else
                      "Room time constants are guesses (fitted UA/tau, "
                      "if shown above, are display-only unless ticked). ")
                   + "Insulation % is a what-if (longer cooling time "
                   "constant), not a measurement. Advisory/simulation only."),
    }


class Handler(BaseHTTPRequestHandler):
    def _send(self, code, body, content_type):
        data = body.encode("utf-8")
        self.send_response(code)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        if self.path == "/":
            self._send(200, PAGE, "text/html; charset=utf-8")
        elif self.path == "/api/scenarios":
            self._send(200, json.dumps({
                "scenarios": list_scenarios(),
                "fit": load_fit(),
                "defaults": {"days": 3, "comfort_c": sim.COMFORT_C,
                             "away_dog_c": sim.AWAY_DOG_HOME_C,
                             "away_both_c": sim.AWAY_BOTH_OUT_C,
                             "gas_pence": 6.5, "elec_pence": 25.0},
            }), "application/json")
        else:
            self._send(404, json.dumps({"error": "not found"}), "application/json")

    def do_POST(self):
        if self.path != "/api/run":
            self._send(404, json.dumps({"error": "not found"}), "application/json")
            return
        try:
            length = int(self.headers.get("Content-Length", 0))
            if length > 65536:
                raise ValueError("request too large")
            params = json.loads(self.rfile.read(length) or b"{}")
            self._send(200, json.dumps(run_scenario(params)), "application/json")
        except (ValueError, TypeError, KeyError) as e:
            self._send(400, json.dumps({"error": str(e)}), "application/json")

    def log_message(self, fmt, *args):  # keep the terminal quiet
        pass


def main():
    ap = argparse.ArgumentParser(description="BuildingManager scenario GUI (local only)")
    ap.add_argument("--port", type=int, default=8765)
    ap.add_argument("--no-browser", action="store_true")
    ap.add_argument("--fit-json", default=None,
                    help="fit JSON to display (default: env "
                         "BUILDINGMANAGER_FIT_JSON or "
                         "output/fit_report.json)")
    args = ap.parse_args()
    global FIT_PATH
    FIT_PATH = args.fit_json
    server = ThreadingHTTPServer(("127.0.0.1", args.port), Handler)
    url = f"http://127.0.0.1:{args.port}/"
    print(f"BuildingManager GUI at {url}  (Ctrl-C to stop)")
    if not args.no_browser:
        webbrowser.open(url)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
