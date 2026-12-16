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

Honest limits, same as sim.py: synthetic December weather, MOCK
rule-based supervisor (not an LLM), room time constants are guesses
until fitted to real data, tariffs are placeholders. Advisory only —
nothing here talks to a boiler or any real device.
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
Synthetic December weather, mock rule-based supervisor (not an LLM),
room time constants are guesses until fitted to real data.</p>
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
 scenarios=d.scenarios;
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
function card(v,l){return `<div class="card"><b>${v}</b><span>${l}</span></div>`;}
async function run(){
 $('err').textContent='';$('run').disabled=true;$('run').textContent='Running…';
 try{
  const body={scenario:$('scenario').value,days:+$('days').value,
   comfort_c:+$('comfort').value,away_dog_c:+$('away_dog').value,
   away_both_c:+$('away_both').value,insulation_pct:+$('insulation').value,
   gas_pence:+$('gas').value,elec_pence:+$('elec').value};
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
    gas_pence = clamp(params.get("gas_pence", 6.5), 0, 100, "gas_pence")
    elec_pence = clamp(params.get("elec_pence", 25.0), 0, 200, "elec_pence")

    with RUN_LOCK:
        saved_rooms = copy.deepcopy(sim.ROOMS)
        saved = (sim.COMFORT_C, sim.AWAY_DOG_HOME_C, sim.AWAY_BOTH_OUT_C)
        try:
            if insulation:
                factor = 1.0 / (1.0 - insulation / 100.0)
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
        "caveat": ("Synthetic December weather; mock rule-based supervisor, "
                   "not an LLM; room time constants are guesses; tariffs are "
                   "the values you entered. Insulation % is a what-if "
                   "(longer cooling time constant), not a measurement. "
                   "Advisory/simulation only."),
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
    args = ap.parse_args()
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
