# BuildingManager

**[LenaOS Team showcase — everything playable in the browser](https://hipparchus2000.github.io/)**

BuildingManager is a mathematical/software simulator for intelligent building heating control. Each building learns itself: fit heat-loss (UA) and thermal mass from internal temperatures, half-hourly energy use and outside temperature, with honest uncertainty, then use a deterministic controller with hard safety limits. An LLM may suggest; it never drives the boiler.

## Native GUI (bm-gui)

Proper native app (egui/eframe, real OS window — not a web wrapper)
for Windows/macOS/Linux, with GUI onboarding wizard (postcode, house,
walls, heating, people/pets, tariff, optional Bright login, review),
dashboard (live forecast + 7-day advisory), rooms, supervisor
suggestions and settings, all over the same `bm-core` and the same
local settings files as the CLI/web dashboard. Postcode starts empty
and is typed by the user — never a hardcoded default.

Run it from source:

```
git pull
cargo run -p bm-gui
```

Unsigned CI builds for Windows/macOS/Linux are produced by
`.github/workflows/gui.yml` (signing deferred — SmartScreen/Gatekeeper
will warn on downloaded artefacts; running from source avoids that).
Bright is handled entirely in the GUI: connect in onboarding or
Settings, "Fetch latest data & refit" runs in the background and
updates the learned house model, and Disconnect removes the saved
login from the device (with confirmation). Advisory only.

## Product direction (UK first)

Rust desktop app for Windows/Mac/Linux + phone app for iOS and Android,
onboarding wizard (postcode sets the weather), advisory learning first.
See [PLAN.md](PLAN.md). Slice 1 is in: shared zero-dependency Rust core
(`crates/bm-core`), desktop wizard + local web UI / installable phone PWA
(`crates/bm-desktop`, `cargo run -p bm-desktop -- --serve`), phone plan in
`apps/mobile/`. Slice 2 (18 Dec 2026): live weather end to end —
postcode → postcodes.io → Open-Meteo 7-day forecast in the dashboard and
`cargo run -p bm-desktop -- --forecast [postcode]`, with 7-day advisory
predictions (heat-start times, predicted indoor temperatures, fuel/cost
estimates) against a dumb-timer baseline, uncertainty labelled
("still learning — estimates ±30%"). Advisory only; nothing is switched.
Slice 3 (18 Dec 2026): the learning loop — import half-hourly smart-meter
CSV in the Bright/Glowmarkt merged shape
(`timestamp_utc,gas_kwh_30m,elec_kwh_30m,t_out_c`, blank gas = not
reported yet, never zero) via the dashboard import card or
`cargo run -p bm-desktop -- --import-csv <file>`; UA/C are fitted by grid
search + per-heating-window setpoint descent (ported from the retired
Python prototype) with a profile interval and honest status
("preliminary" until ≥14 days, ≥48 cold hours, a narrow interval and an
indoor-temperature series earn "fitted"). The fitted model is saved
locally (parameters only, no meter readings) and feeds the 7-day advisory
in the dashboard and `--forecast`, with uncertainty narrowing from ±30%
only as the data earn it. `--sample-csv` writes synthetic known-truth data to try it.
Slice 4 (18 Dec 2026): Bright onboarding — connect your own Bright
account in the wizard, on the dashboard, or with
`cargo run -p bm-desktop -- --bright-setup`; half-hourly gas/electricity
are fetched from the Glowmarkt API, merged with Open-Meteo archive
outside temperatures for your postcode, and fitted through the same
pipeline as CSV import (`--bright [days]` refetches). Privacy: your
Bright login is stored only on your device
(`buildingmanager-bright.txt`, owner-only permissions on Unix; delete it
to disconnect), sent only to Bright over HTTPS, never logged or
committed. CSV import remains the no-account fallback. Note Hildebrand
may need to enable Glowmarkt API access on the account — the app says
so plainly if sign-in works but no meters appear.
Slice 5 (18 Dec 2026): room-temperature logging — merge a sensor/
thermostat log (`timestamp_utc,room_temp_c`, any cadence) with
`cargo run -p bm-desktop -- --import-csv meter.csv room.csv`; readings
are averaged into meter half-hours, gaps are never interpolated, and
indoor coverage (≥50%, with ≥14 days and cold weather) is what earns
the fit "fitted" status instead of "preliminary". Indoor RMSE is
reported. `--sample-room-csv` writes the synthetic log matching
`--sample-csv` (known house: UA 210 recovered as 220, interval
200–245, fitted, ±10%).
Slice 6 (18 Dec 2026): tariff/cost model — flat or time-of-use
(Economy 7-style cheap overnight) rate bands plus standing charge,
priced per 15-minute step at the band in force, so the 7-day advisory
shows £/week including standing charge (unit/standing split, £ saving
and effective p/kWh vs the dumb timer) in the CLI and dashboard.
Defaults are the dated Ofgem price-cap GB average for
1 Oct–31 Dec 2026 (gas 7.97p/kWh + 29.68p/day, electricity
26.32p/kWh + 54.83p/day, Direct Debit) — edit from your bill in the
wizard/web form; `cargo run -p bm-desktop -- --tariff` shows what is
in use. Older settings files still load.
Slice 7a (18 Dec 2026): notification decision engine — when to alert,
without nagging. Pure and tested in `bm-core`: house-cold and
dog-home ("house cold, dog home") alerts from predicted indoor
temperature at wake/home time on the current timer (default below
17 °C), frost risk from the predicted daily low (at/below 7 °C), and
a heating-failure signature that only fires on observed evidence
(heating expected on, near-zero recent fuel, indoor falling — a
prompt to check, never a diagnosis). Hysteresis + one reminder per
6 hours per condition + quiet hours 22:30–07:00 (frost/failure break
through); every message shows the model uncertainty and the advised
heat-start. Run the check with
`cargo run -p bm-desktop -- --alerts` (records sent alerts so it does
not nag; thresholds/quiet hours in the settings file), see a preview
under `--forecast` and on the dashboard. Phone push delivery is
slice 7b, blocked on native shells/store accounts — see PLAN.md.
Advisory only; an alert suggests starting heat, it never switches
anything.
Slice 8a (18 Dec 2026): read-only observed-series ingestion — the
heating-failure signature now has real evidence to check, with no
vendor account, credential, hardware or control. Export from a
thermostat/sensor/meter as CSV or JSON
(`timestamp_utc,indoor_c,heating_on,fuel_kwh[,setpoint_c]`; aliases
accepted, blank = unknown never zero, fuel also as `fuel_kwh_30m` or
`fuel_kwh_per_hour`), then
`cargo run -p bm-desktop -- --check-observed <file>` validates it and
previews the check, and
`cargo run -p bm-desktop -- --alerts --observed <file>` records alerts
with it (or save it as `buildingmanager-observed.csv`/`.json` next to
the settings and `--alerts`, `--forecast` and the dashboard use it
automatically). Evidence is freshness-gated (latest indoor/heating
within 90 min, trend over ≥1 h, ≥2 recent fuel readings) so a stale or
sparse export makes no claim either way; the wording is a prompt to
check, never a diagnosis. `--sample-observed [file]` writes a fresh
synthetic export ending now to try it; `scenarios/observed_example.csv`
is a committed example. Vendor integrations, opt-in control, signed
installers and auto-update remain slice 8b — see PLAN.md.
Slice 9a (18 Dec 2026): multi-room thermal model — front room
(thermostat), kitchen and two bedrooms as coupled room nodes (own
heat loss/thermal mass, radiator share, internal-wall coupling),
ported in idea from the retired Python prototype. It is an assumed
split of the whole-house model (fitted or prior), preserving total
heat loss and thermal mass; room parameters are not measured and
cannot be fitted from whole-house meter data alone, so outputs carry
the whole-house uncertainty. The whole-house model remains the
default for advice and alerts. Try
`cargo run -p bm-desktop -- --rooms` (synthetic-weather week on the
dumb timer, per-room min/max/end temperatures with an uncertainty
range, frost-risk flagging) and
`cargo run -p bm-desktop -- --sample-rooms [file]` for the scenario
JSON (committed example `scenarios/multi_room_example.json`).
Advisory only; nothing is switched.
Slice 9b (19 Dec 2026): rooms on the dashboard — the multi-room
model is no longer CLI-only. The dashboard home page (and the
estimate/import outlook) shows a rooms card: per-room min/max and
end-of-week temperatures over the live 7-day forecast (labelled
synthetic fallback offline), end range at ±whole-house uncertainty,
frost-risk flagging, and the assumed house/radiator shares, internal
gains and reporting setpoints on the card. Labelling is plain:
room parameters are assumed splits of the whole-house model, not
measured and not fitted per room; the whole-house model remains the
default for advice and alerts. For a saved house the shares are
editable on the card (percentages rescaled to add up to 100%) and
persist in the settings file (`room_shares=…`); `--rooms` uses the
saved split. Older settings files load with the sample-house split,
and a corrupt `room_shares` line falls back to it without blocking
the profile. Internal-wall coupling stays an assumed sample value
(not editable yet). Advisory only; nothing is switched.
Slice 10 (19 Dec 2026): the remaining assumed room parameters are
editable too — the dashboard rooms card form now edits per-room
internal gains (W), reporting setpoints (°C, blank = none, reporting
only) and internal-wall coupling (W/K) between every pair of rooms,
alongside the share percentages, for a saved house, with nonsense
refused saving nothing. Couplings persist in the settings file
(`room_couplings=…`); older settings files load with exactly the
couplings earlier builds applied implicitly (sample house, or a
40 W/K neighbour chain), and a corrupt line falls back to those
defaults without blocking the profile. `--rooms`, the dashboard card
and the estimate/import outlook all use the edited values, still
labelled as assumed splits of the whole-house model — not measured,
not fitted per room; the whole-house model remains the default for
advice and alerts. Advisory only; nothing is switched.
Slice 11 (19 Dec 2026): per-room temperature series and an honestly
gated fit — the assumed split can now be checked against measured
rooms, with no vendor account, credential or hardware. Export one
row per reading as CSV or JSON
(`timestamp_utc,room,temp_c[,t_out_c,heating_w]`; aliases accepted,
blank = gap never zero, Fahrenheit-looking readings dropped and
counted, duplicates merged, unmatched rooms reported), then
`cargo run -p bm-desktop -- --check-rooms <file>` reports per-room
coverage (span, cadence, % coverage, gaps — never interpolated),
residuals (bias/RMSE) against the assumed multi-room model simulated
over the export's outside/heating context, and — only where
coverage/duration/context gates are met (≥7 days, ≥100 readings,
decent coverage, context overlapping, outside varied, heating
sometimes on and sometimes off) — a bounded (±500 W) equivalent
constant-gain correction per room with an approximate interval.
Otherwise it says "not enough data to fit" and why. "Equivalent"
means the correction also absorbs a sensor offset or a
radiator/heat-loss-share error, so it is suggested, never applied
automatically; type a plausible one into the dashboard gains
yourself. Save the export as `buildingmanager-rooms-temp.csv`/`.json`
next to the settings and the dashboard rooms card shows the same
check. `--sample-rooms-temp [file] [days]` writes a synthetic
known-truth export (Kitchen +300 W, Bedroom 1 −150 W vs assumed;
14 days fits, 2 days shows the refusal);
`scenarios/rooms_temp_example.csv` is a committed 2-day example.
The whole-house model remains the default for advice and alerts.
Advisory only; nothing is switched.
Slice 12 (19 Dec 2026): supervisor suggestions, bounded and logged —
the LLM-supervisor item without any LLM: no model call, network,
account or control path. A deterministic rule engine in `bm-core`
decides, from the advisory/alerts/learning/tariff/rooms evidence,
a bounded set (at most 5) of plain-English suggestions — heat-start
timing, cold-room/frost prompt, cheap tariff window, learning and
room-series data gaps, fitted equivalent-gain corrections worth
typing in — each with its evidence, the uncertainty label, a
validity window, setpoints clamped to 12–22 °C, and the boundary
"Suggestion only — nothing is switched, and no setting has been
changed." Quiet hours hold non-urgent suggestions (frost and
heat-start break through); per-kind anti-nag repeat intervals run
against an append-only log. Try
`cargo run -p bm-desktop -- --suggestions` (preview, records
nothing), `--suggestions --record` (append shown suggestions to
`buildingmanager-suggestion-log.txt` next to the settings) and
`--suggestions --log` (view recent entries); the dashboard has a
suggestions card, preview only. A future LLM may only rephrase
suggestions this engine has already decided and bounded. Advisory
only; nothing is switched.
Slice 13 (19 Dec 2026): per-room radiator/house-share fitting beyond
equivalent gains — the assumed split itself can now be fitted, where
the data can honestly separate it. On the same per-room export,
`--check-rooms` (and the dashboard rooms card) also runs a joint
simulation-error fit over all rooms together: house share (heat loss
and thermal mass together, as typed on the dashboard), radiator
share and gains, shares summing to 100%, with whole-house totals
allowed to scale in the fit and reported as a diagnostic only
(totals a few percent off otherwise drive the shares wild — found
live, hence the bounds). Internal-wall coupling stays assumed. The
gates are deliberately stricter than the equivalent-gain fit: every
room measured and fittable, at least 10 days, outside varied at
least 4 °C, heating output varied at least 2000 W (near-constant
heating makes radiator share and gains the same signal), share
standard errors within 2 percentage points, corrections bounded
(shares ±15 points, gains ±500 W; at the bound it refuses and says
a bigger assumption is wrong). Otherwise it says "not identifiable
from this series" and why. Fitted values are suggested typed values
only, never applied; a material fitted split also appears as a
bounded supervisor suggestion, superseding the equivalent-gain one.
Try `cargo run -p bm-desktop -- --sample-room-shares` for a
synthetic export whose truth is a different split (house
28/30/24/18%, radiator 30/28/26/16%, gains 100/250/20/80 W, heating
varied in blocks so the shares are identifiable), then
`--check-rooms` on it. The whole-house model remains the default
for advice and alerts. Advisory only; nothing is switched.
Slice 14 (19 Dec 2026): per-room internal-wall coupling fitting —
the same joint fit can now free the coupling conductances between
rooms, gated harder still because coupling is the weakest signal
(heat flow is conductance × temperature difference, and shares and
gains absorb it readily). Fitted values are bounded around the
assumed coupling, and every pair's rooms must actually have
differed in temperature (one pair at near-equal temperatures
refuses the whole coupling suggestion — a pair held at a wrong
assumed value contaminates the rest), each conductance must be
pinned to ±12 W/K standard error, none may sit at its correction
bound, different optimiser starting points must not converge to
different splits that fit equally well, and freeing coupling must
materially improve the simulated RMSE over the slice-13 fit that
held it assumed. Otherwise `--check-rooms` (and the dashboard
rooms card) says coupling is not identifiable from this series
and why, and the assumed coupling stays an assumption. Fitted
coupling is suggested typed values only, never applied, to be
typed in with the shares/gains fitted alongside it; a material
change also appears in the supervisor suggestion. Try
`cargo run -p bm-desktop -- --sample-room-couplings` for a
synthetic export whose truth is different coupling (10/65/5/55/
40/5 W/K vs assumed 80/40/40/20/20/30 W/K, rooms driven apart,
72-hour heating blocks, 28 days by default — coupling needs
richer, longer evidence than shares), then `--check-rooms` on it.
The whole-house model remains the default for advice and alerts.
Advisory only; nothing is switched.
Slice 15 (19 Dec 2026): heat-loss vs thermal-mass share separation
— a room's share of the house's thermal mass no longer has to equal
its share of heat loss (a stone kitchen holds far more heat than
its outside walls lose; a lightweight front room swings fast). The
assumed split gains a thermal-mass percentage per room, editable on
the dashboard rooms card and in the GUI, persisted in the settings
file (`room_c_shares=…`); it defaults to the heat-loss share, so
older settings files behave exactly as before. On a measured
per-room export, `--check-rooms` (and the dashboard rooms card) can
now also free thermal-mass shares in the joint fit, gated harder
still than coupling because thermal mass is invisible at steady
state — only warm-up/cool-down dynamics identify it. It needs a
longer, dynamically richer series (at least 14 days, outside varied
at least 6 °C, heating actually cycling on and off, room
temperatures swinging at least 3 °C), thermal-mass shares pinned to
±2 percentage points standard error, a material separation, and a
material improvement over the tied fit; internal-wall coupling is
held at its assumed (or previously fitted) values during this fit,
because freeing both weakest separations at once is not
identifiable. Otherwise it says heat-loss vs thermal-mass is not
identifiable from this series and why, and thermal mass stays
following heat-loss share. Fitted percentages are suggested typed
values only, never applied, with each room's time constant (how
slowly it warms/cools) shown; a material separation also appears in
the supervisor suggestion. Try
`cargo run -p bm-desktop -- --sample-room-ua-c` for a synthetic
export whose truth is heat-loss shares 34/22/22/22% with
thermal-mass shares 22/34/26/18% (heavy kitchen, light front room),
heating cycled in 24-hour blocks, 28 days by default, then
`--check-rooms` on it. The whole-house model remains the default
for advice and alerts. Advisory only; nothing is switched.
Slice 16 (19 Dec 2026): separated shares reach every surface.
The rooms forecast already simulated with the separated
thermal-mass shares, but only `--check-rooms` showed what they
mean: each room's time constant (how slowly it cools on its own
heat loss, coupling excluded — the same definition everywhere).
Now `--rooms`, the dashboard rooms card (new column) and the GUI
rooms table show per-room time constants, the 7-day advisory
notes when shares are separated (fastest/slowest room, and
plainly that the whole-house advisory figures do not change
with the room split because its totals are preserved — the
rooms view and cold-room suggestion are where separation
bites), and cold-room suggestion evidence names the room's
time constant and shares. Uncertainty wording now states its
scope: the ±% range covers whole-house heat-loss uncertainty
only, not room heat-loss/thermal-mass share uncertainty
(assumed split, not measured). Advisory only; nothing is
switched.

## Contents
- `PLAN.md` — product plan and roadmap
- `crates/bm-core/` — shared core: UK postcode, house profile/priors, wizard steps, thermal + multi-room models, UA/C fit, meter-CSV learning loop, safety controller, weather, advisory, alerts, observed-series ingestion, per-room series + gated equivalent-gain, joint radiator/house-share, internal-wall coupling and heat-loss/thermal-mass separation fits, bounded supervisor suggestions + append-only log
- `crates/bm-desktop/` — desktop binary: CLI wizard (incl. Bright onboarding, flat/two-rate tariff, alerts on/off), `--serve` web UI/PWA (incl. rooms card with editable assumed heat-loss/thermal-mass/radiator shares/gains/setpoints/coupling, slices 9b/10/15), `--forecast`, `--import-csv [room.csv]`/`--sample-csv`/`--sample-room-csv`, `--bright-setup`/`--bright`, `--tariff`, `--alerts [--observed <file>]`, `--check-observed`, `--sample-observed`, `--rooms`, `--sample-rooms`, `--check-rooms`, `--sample-rooms-temp`, `--sample-room-shares`, `--sample-room-couplings`, `--sample-room-ua-c`, `--suggestions [--record|--log]`, `--demo`
- `apps/mobile/` — iOS + Android plan (PWA now; Tauri config scaffold for slice 7b, unverified on device)
- `scenarios/` — example presence/heating scenarios (JSON), `observed_example.csv` (slice-8a observed-export example) `multi_room_example.json` (slice-9a assumed room split) and `rooms_temp_example.csv` (slice-11 synthetic per-room export)

The original Python research simulator was removed on 17 Dec 2026 now the Rust core exists (it remains in git history). Generated output and private meter data are not committed (gitignored).

## Safety
Advisory/simulation only. Deterministic limits, frost protection and manual override take precedence over any model or LLM suggestion.
