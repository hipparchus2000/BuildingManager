#!/usr/bin/env python3
"""
Fetch half-hourly gas/electricity from Bright (Hildebrand Glowmarkt)
and hourly outside temperature from Open-Meteo, merged to one CSV
ready for identify.py-style UA/C fitting.

Prepared 15 Dec 2026 while the occupant was signing up for Bright, so the
only step left is supplying the login (via secure entry / env vars).

Credentials are NEVER stored in this file or on disk by this script.
Optional env overrides: BUILDINGMANAGER_BRIGHT_APPID (see APP_ID note
below), BUILDINGMANAGER_LAT / BUILDINGMANAGER_LON (outside-temp area).
    BRIGHT_USERNAME=... BRIGHT_PASSWORD=... python3 bright_fetch.py \
        --from 2026-11-01 --to 2026-12-14 --out output/bright.csv

Glowmarkt API (Bright individual-user doc v1.6, 2 Jul 2020):
  POST https://api.glowmarkt.com/api/v0-1/auth
       headers: Content-Type: application/json,
                applicationId: <published Bright individual-user applicationId, see APP_ID below>
       body: {"username": ..., "password": ...}  -> {"token": JWT, ...}
       (token expires after ~7 days; this script re-auths each run)
  GET  /api/v0-1/virtualentity            (token + applicationId headers)
  GET  /api/v0-1/virtualentity/{id}       -> resources with classifiers
       e.g. gas.consumption, electricity.consumption (kWh),
            gas.consumption.cost, electricity.consumption.cost (pence)
  GET  /api/v0-1/resource/{id}/readings?from=...&to=...&period=PT30M
       &offset=0&function=sum             -> {"data": [[epoch, value], ...]}

Caveat found in community reports: API access may need Hildebrand to
enable it on the account ("let them know you are wanting to use the
API"). If auth succeeds but no virtual entities/resources appear, or
auth is rejected despite the app working, email Hildebrand support
asking for Glowmarkt API access on the Bright account.

Outside temperature: Open-Meteo archive (ERA5), no key needed.
coastal Wales approx 52.4, -4.1. Archive lags a few days; for the
most recent days use the forecast API instead (not wired here yet).

Output CSV columns:
  timestamp_utc, gas_kwh_30m, elec_kwh_30m, t_out_c (hourly, held)
Gas kWh is metered input energy; delivered heat ~= 0.90 x that for a
condensing boiler (Greenstar 15Ri). identify.py's fit absorbs a
constant efficiency into C and UA scaling, so state the assumption
when quoting absolute UA.
"""
import argparse
import csv
import json
import os
import sys
import urllib.parse
import urllib.request
from datetime import datetime, timedelta, timezone

API = "https://api.glowmarkt.com/api/v0-1"
# Glowmarkt "applicationId" header. This is NOT a personal/account
# identifier and NOT a credential: it is the single applicationId
# Glowmarkt publishes in its Bright individual-user API documentation
# (v1.6, 2 Jul 2020) for every individual Bright user to send, i.e. it
# identifies the client type ("individual user seeking data retrieval"),
# not a person, account, meter or location. Account access still
# requires the user's own username/password (env vars, below) and the
# JWT returned by /auth. Virtual-entity and resource IDs are personal,
# so they are never hard-coded here: discover_resources() looks them up
# at runtime after authentication. Override via the environment only if
# Glowmarkt ever issues a different applicationId.
APP_ID = os.environ.get("BUILDINGMANAGER_BRIGHT_APPID", "b0f1b774-a586-4f72-9edd-27ead8aa7a8d")
# Coarse (town-level, ~0.1 degree) coordinates for outside temperature
# only -- not a precise location. Set BUILDINGMANAGER_LAT /
# BUILDINGMANAGER_LON in the environment for a different area.
LAT = float(os.environ.get("BUILDINGMANAGER_LAT", "52.4"))
LON = float(os.environ.get("BUILDINGMANAGER_LON", "-4.1"))


def http_json(url, headers=None, body=None):
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(url, data=data, headers=headers or {})
    with urllib.request.urlopen(req, timeout=60) as r:
        return json.loads(r.read().decode())


def authenticate(username, password):
    resp = http_json(
        f"{API}/auth",
        headers={"Content-Type": "application/json", "applicationId": APP_ID},
        body={"username": username, "password": password},
    )
    token = resp.get("token")
    if not token:
        raise SystemExit(f"Auth response had no token: keys={list(resp)}")
    return token


def discover_resources(token):
    """Return {classifier: resource_id} across all virtual entities."""
    headers = {"Content-Type": "application/json",
               "applicationId": APP_ID, "token": token}
    entities = http_json(f"{API}/virtualentity", headers=headers)
    found = {}
    for ent in entities:
        detail = http_json(f"{API}/virtualentity/{ent['id']}", headers=headers)
        for res in detail.get("resources", []):
            classifier = res.get("classifier", "")
            if classifier:
                found[classifier] = res["id"]
    return found


def fetch_readings(token, resource_id, start, end):
    """Half-hourly readings, chunked monthly. Returns {epoch: value}."""
    headers = {"Content-Type": "application/json",
               "applicationId": APP_ID, "token": token}
    out = {}
    cur = start
    while cur < end:
        nxt = min(end, cur + timedelta(days=31))
        qs = urllib.parse.urlencode({
            "from": cur.strftime("%Y-%m-%dT%H:%M:%S"),
            "to": nxt.strftime("%Y-%m-%dT%H:%M:%S"),
            "period": "PT30M", "offset": 0, "function": "sum",
        })
        resp = http_json(f"{API}/resource/{resource_id}/readings?{qs}",
                         headers=headers)
        for epoch, value in resp.get("data", []):
            if value is not None:
                out[int(epoch)] = float(value)
        cur = nxt
    return out


def fetch_outside_temp(start, end):
    """Hourly ERA5 temperature for coastal Wales. Returns {epoch: degC}."""
    qs = urllib.parse.urlencode({
        "latitude": LAT, "longitude": LON,
        "start_date": start.strftime("%Y-%m-%d"),
        "end_date": end.strftime("%Y-%m-%d"),
        "hourly": "temperature_2m,wind_speed_10m",
        "timezone": "UTC",
    })
    resp = http_json(f"https://archive-api.open-meteo.com/v1/archive?{qs}")
    hourly = resp.get("hourly", {})
    out = {}
    for t, temp in zip(hourly.get("time", []),
                       hourly.get("temperature_2m", [])):
        if temp is None:
            continue
        epoch = int(datetime.fromisoformat(t)
                    .replace(tzinfo=timezone.utc).timestamp())
        out[epoch] = float(temp)
    return out


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--from", dest="start", required=True,
                    help="start date YYYY-MM-DD (UTC)")
    ap.add_argument("--to", dest="end", required=True,
                    help="end date YYYY-MM-DD (UTC, exclusive-ish)")
    ap.add_argument("--out", default="output/bright.csv")
    ap.add_argument("--discover", action="store_true",
                    help="only list resource classifiers, fetch nothing")
    args = ap.parse_args()

    username = os.environ.get("BRIGHT_USERNAME")
    password = os.environ.get("BRIGHT_PASSWORD")
    if not username or not password:
        raise SystemExit("Set BRIGHT_USERNAME and BRIGHT_PASSWORD in the "
                         "environment (secure entry; never in a file).")

    start = datetime.fromisoformat(args.start).replace(tzinfo=timezone.utc)
    end = datetime.fromisoformat(args.end).replace(tzinfo=timezone.utc)

    token = authenticate(username, password)
    resources = discover_resources(token)
    print("Resources found:", ", ".join(sorted(resources)) or "(none)")
    if not resources:
        raise SystemExit("No resources: meter data may not have landed yet, "
                         "or Hildebrand needs to enable API access.")
    if args.discover:
        return

    gas = (fetch_readings(token, resources["gas.consumption"], start, end)
           if "gas.consumption" in resources else {})
    elec = (fetch_readings(token, resources["electricity.consumption"],
                           start, end)
            if "electricity.consumption" in resources else {})
    t_out = fetch_outside_temp(start, end)

    epochs = sorted(set(gas) | set(elec))
    os.makedirs(os.path.dirname(args.out) or ".", exist_ok=True)
    with open(args.out, "w", newline="") as f:
        w = csv.writer(f)
        w.writerow(["timestamp_utc", "gas_kwh_30m", "elec_kwh_30m", "t_out_c"])
        for e in epochs:
            hour = e - (e % 3600)
            w.writerow([
                datetime.fromtimestamp(e, timezone.utc).isoformat(),
                gas.get(e, ""), elec.get(e, ""), t_out.get(hour, ""),
            ])
    print(f"Wrote {len(epochs)} half-hours to {args.out} "
          f"(gas {len(gas)}, elec {len(elec)}, t_out hours {len(t_out)})")


if __name__ == "__main__":
    main()
