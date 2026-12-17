# BuildingManager

BuildingManager is a mathematical/software simulator for intelligent building heating control. Each building learns itself: fit heat-loss (UA) and thermal mass from internal temperatures, half-hourly energy use and outside temperature, with honest uncertainty, then use a deterministic controller with hard safety limits. An LLM may suggest; it never drives the boiler.

![BuildingManager scenario GUI](docs/buildingmanager-gui.svg)

*The scenario GUI (`python3 simulator/gui.py`): smart control vs dumb timer, same house, same synthetic weather.*

## Product direction (UK first)

Rust desktop app for Windows/Mac/Linux + phone app for iOS and Android,
onboarding wizard (postcode sets the weather), advisory learning first.
See [PLAN.md](PLAN.md). Slice 1 is in: shared zero-dependency Rust core
(`crates/bm-core`), desktop wizard + local web UI / installable phone PWA
(`crates/bm-desktop`, `cargo run -p bm-desktop -- --serve`), phone plan in
`apps/mobile/`.

## Contents
- `PLAN.md` — product plan and roadmap
- `crates/bm-core/` — shared core: UK postcode, house profile/priors, wizard steps, thermal model + UA/C fit, safety controller, weather
- `crates/bm-desktop/` — desktop binary: CLI wizard, `--serve` web UI/PWA, `--demo`
- `apps/mobile/` — iOS + Android plan (PWA now, native shells later)
- `simulator/gui.py` — small local GUI over the scenarios (stdlib only): `python3 simulator/gui.py`, then http://127.0.0.1:8765
- `simulator/sim.py` — multi-room thermal simulator and control scenarios
- `simulator/identify.py` — thermal parameter identification
- `simulator/fit_report.py` — one-command fitted-data pipeline (stdlib only): merged half-hourly meter CSV -> UA/tau fit with profile uncertainty -> `output/fit_report.json` for the GUI
- `simulator/gas_model.py` — single/front-room gas model fitted to smart-meter data
- `simulator/gas_model_multiroom.py` — multi-room extension
- `simulator/bright_fetch.py` — Bright/Glowmarkt half-hourly data fetch (credentials via environment variables only: `BRIGHT_USERNAME` / `BRIGHT_PASSWORD`; no account, meter, virtual-entity, resource or location IDs are stored in this repo — those are discovered at runtime after authentication. The one `applicationId` in the script is Glowmarkt's published generic Bright individual-user applicationId, the same for every individual user, not a personal identifier or credential; it can be overridden with `BUILDINGMANAGER_BRIGHT_APPID`, and the coarse outside-temperature coordinates with `BUILDINGMANAGER_LAT` / `BUILDINGMANAGER_LON`)
- `simulator/scenarios/` — example presence/heating scenarios
- `simulator/README.md` — detailed model notes, equations, limits and usage
- `docs/buildingmanager-gui.svg` — GUI screenshot above

Generated charts/output, fit JSON (it contains daily meter totals) and private meter data are not committed (gitignored). Run the scripts to regenerate them locally.

## Safety
Advisory/simulation only. Deterministic limits, frost protection and manual override take precedence over any model or LLM suggestion.
