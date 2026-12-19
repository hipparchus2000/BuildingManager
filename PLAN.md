# BuildingManager — product plan (UK first)

Jeff's direction, 17 Dec 2026: make the building simulator easy for ordinary
people to use on their own houses. Rust app for Windows / Mac / Linux, phone
app for **iOS and Android both**, onboarding wizard + settings, UK only
initially, postcode drives the weather.

## The idea in one line

Each house learns itself. A 5-minute wizard gives a rough prior model of the
house; 1–2 weeks of advisory-only learning (temperatures + smart-meter energy
+ outside weather from the postcode) fits its real heat-loss (UA) and thermal
mass (C) with honest uncertainty; only then does it offer control, through a
deterministic controller with hard safety limits. An LLM may suggest; it never
drives the boiler. Manual override and frost protection always win.

## Shape of the product

One shared Rust core, three shells. No logic duplicated per platform.

```
crates/bm-core/      pure Rust, zero dependencies
  postcode           UK postcode parse/normalise/validate
  profile            house/heating/occupancy model + UA/C priors
  tariff             flat + time-of-use bands (whole-day, validated),
                     standing charge, dated UK price-cap defaults
  wizard             onboarding step machine (same steps every shell)
  thermal            single-zone model + UA/C least-squares identification
  multiroom          multi-room model (slices 9a/9b/10): one node
                     per room (own UA/C, radiator share, internal
                     gains, reporting setpoint), inter-room
                     coupling conductance, whole-house split
                     preserving total UA/C, exact steady state,
                     energy accounting, frost-risk summary;
                     assumed splits (sample house by default;
                     heat-loss, thermal-mass (slice 15 — equal
                     to heat-loss share until edited/fitted
                     separately, own settings line, legacy
                     files unchanged), radiator shares, gains,
                     setpoints and coupling all user-editable,
                     persisted in settings, slices 9b/10/15),
                     whole-house stays the default
  suggestions        supervisor suggestions (slice 12): deterministic
                     bounded rule engine over advisory/alerts/
                     learning/tariff/rooms evidence — heat-start
                     timing, cold-room/frost prompt, cheap tariff
                     window, learning/room-series data gaps, fitted
                     equivalent-gain correction worth typing in
                     (superseded by a fitted slice-13 joint share
                     split, with slice-14 fitted coupling and
                     slice-15 separated thermal-mass shares named
                     in the same suggestion, where earned); each with
                     evidence,
                     uncertainty, validity
                     window, setpoints clamped 12–22 °C, explicit
                     "suggestion only — nothing is switched";
                     quiet-hours aware (frost/heat-start break
                     through), anti-nag repeat intervals against an
                     append-only log, max 5 at once; no LLM, model
                     call, network or control path — a future LLM
                     may only rephrase what the engine decided
  roomseries         per-room temperature series + gated fit
                     (slice 11): documented CSV/JSON export
                     (timestamp_utc,room,temp_c[,t_out_c,heating_w];
                     aliases, blank = gap, Fahrenheit/implausible
                     dropped+counted, duplicates merged, unmatched
                     rooms reported), per-room coverage (span,
                     cadence, % expected + % half-hours, gaps, no
                     interpolation), residuals vs the assumed
                     multi-room model over the export's context,
                     bounded (±500 W) equivalent-gain correction
                     with approximate interval only where
                     coverage/duration/context gates are met,
                     else "not enough data to fit" with reasons;
                     corrections suggested, never applied.
                     Slice 13 adds a joint radiator/house-share/
                     gain fit on the same series (simulation-error
                     damped Gauss–Newton, shares sum to 100%,
                     house share moves UA+C together as typed,
                     whole-house UA/C scale fitted jointly and
                     reported as a diagnostic only, coupling held
                     assumed), gated harder for identifiability:
                     every room fittable, ≥10 days, ≥300 compared
                     half-hours/room, outside varied ≥4 °C,
                     heating range ≥2000 W, share standard errors
                     ≤2 points, gain ≤60 W, totals-scale ≤5%,
                     corrections bounded (±15 points, ±500 W —
                     at-bound refused), otherwise "not
                     identifiable from this series" with reasons;
                     typed values suggested, never applied.
                     Slice 14 extends the same joint fit with
                     internal-wall coupling conductances (assumed
                     values as start, bounded assumed
                     ±max(40 W/K, assumed) inside 0–500 W/K),
                     gated harder: every pair's rooms must have
                     differed (RMS ≥0.5 °C, variation ≥0.15 °C —
                     one unexcited pair refuses the whole coupling
                     suggestion, since a pair held at a wrong
                     assumed value contaminates the rest),
                     coupling standard errors ≤12 W/K, coupling
                     correlation ≤0.999, at-bound refused, a
                     material move (≥10 W/K) and a material
                     simulated-RMSE improvement over the slice-13
                     coupling-assumed fit required, deterministic
                     multi-start dispersion (starts converging to
                     different splits fitting almost equally well)
                     refused; otherwise coupling stays assumed and
                     the slice-13 result stands.
                     Slice 15 extends the same joint fit with
                     thermal-mass (C) shares freed from heat-loss
                     (UA) shares (each summing to 100%, bounded
                     ±15 points from assumed), gated harder still
                     because at steady state thermal mass is
                     invisible — only warm-up/cool-down dynamics
                     identify it: ≥14 days, ≥500 compared
                     half-hours/room, outside varied ≥6 °C, real
                     heating cycling (≥12 large changes, ≥48
                     half-hours heating hard and ≥48 effectively
                     off), room temperatures varied ≥3 °C,
                     thermal-mass share standard errors ≤2
                     points, correlation ≤0.999, at-bound
                     refused, multi-start dispersion refused, a
                     material separation (≥5 points from both
                     assumed and heat-loss share) and a material
                     simulated-RMSE improvement over the best
                     simpler tied fit required; coupling held at
                     assumed (or slice-14 fitted) values, since
                     freeing coupling alongside thermal mass is
                     not identifiable (correlation 0.9997 even
                     at 56 days on the fixture — found live);
                     otherwise thermal mass stays following
                     heat-loss share and the slice-13/14 result
                     stands
  controller         deterministic, clamped 12–22 °C, anti-short-cycle
  weather            postcodes.io + Open-Meteo URL builders / parsers,
                     forecast + daily summaries, synthetic fallback
  advisory           7-day predictions vs dumb-timer baseline,
                     uncertainty labelling (prior-only until fitted);
                     slice 16: per-room time constants from the
                     (possibly separated) shares carried on the
                     outlook, separated-shares note stating the
                     whole-house figures are unchanged by the
                     split, cold-room evidence naming the rate,
                     uncertainty scope stated (whole-house heat
                     loss only, not room shares)
  alerts             notification decision engine (slice 7a): house-cold /
                     dog-home / frost / heating-failure-suspected,
                     hysteresis + repeat-interval anti-nag, quiet hours
                     (urgent breaks through), plain-English wording with
                     uncertainty; delivery (push) is slice 7b
  observed           read-only observed-series ingestion (slice 8a):
                     thermostat/sensor/meter export CSV/JSON
                     (timestamp_utc,indoor_c,heating_on,fuel_kwh[,setpoint_c];
                     aliases, blank = unknown, interval/half-hour/rate fuel
                     normalised to kWh/h, duplicates merged, corrupt values
                     counted), freshness/sufficiency-gated evidence
                     (indoor + trend + recent fuel + calling-for-heat, timer
                     fallback stated) feeding the 7a failure signature
  learning           half-hourly meter CSV import (Bright merged shape),
  roomtemp           room-temperature log import + half-hour merge
                     (coverage-gated "fitted" status, no interpolation),
  bright             Glowmarkt API client core: auth/discovery/readings
                     parsers, archive-temperature merge, local-only
                     credential storage format (network in the shell)
                     UA/C grid fit + setpoint descent, profile interval,
                     preliminary/fitted status, learned-model persistence
crates/bm-desktop/   Windows/Mac/Linux binary
  CLI wizard         terminal onboarding, saves settings, first-week outlook
  --forecast         live postcode → forecast + advisory table
  --import-csv       meter CSV [+ room-temp log] → UA/C fit → advisory
  --bright-setup     onboarding Bright login (stored only on device)
  --bright [days]    Glowmarkt fetch + archive merge → fit → advisory
  --tariff           tariff in use + dated price-cap defaults
  --alerts           house-cold/dog-home/frost check; records sent
                     alerts (anti-nag state next to settings);
                     --observed <file> (or buildingmanager-observed
                     .csv/.json next to settings) adds the observed
                     heating-failure check
  --check-observed   validate an observed export + preview the
                     heating-failure check; records nothing
  --sample-observed  fresh synthetic observed export ending now
  --rooms            multi-room view: assumed room split of the
                     whole-house model (saved assumptions),
                     synthetic week, ±uncertainty; dashboard
                     rooms card (slices 9b/10/15) shows the same
                     model on the live forecast with editable
                     heat-loss/thermal-mass/radiator shares,
                     gains/setpoints/coupling
  --sample-rooms     sample multi-room scenario JSON
  --check-rooms      validate a per-room temperature export +
                     coverage/residuals/gated correction report
                     incl. slice-13 joint share fit, slice-14
                     joint coupling fit and slice-15 heat-loss/
                     thermal-mass separation, or their refusal
                     reasons;
                     records/applies nothing;
                     dashboard rooms card shows the same check
                     when buildingmanager-rooms-temp.csv/.json
                     sits next to the settings
  --sample-rooms-temp synthetic per-room export, known truth
                     (Kitchen +300 W, Bedroom 1 −150 W vs assumed)
  --sample-room-shares synthetic per-room export whose truth is a
                     different split (house 28/30/24/18%,
                     radiator 30/28/26/16%, gains
                     100/250/20/80 W), heating varied in blocks
                     so shares are identifiable
  --sample-room-couplings synthetic per-room export whose truth is
                     different internal-wall coupling (10/65/5/
                     55/40/5 W/K vs assumed 80/40/40/20/20/30),
                     rooms driven apart, 72-hour heating blocks,
                     28 days by default so coupling is
                     identifiable
  --sample-room-ua-c synthetic per-room export whose truth
                     separates thermal-mass share (22/34/26/18%)
                     from heat-loss share (34/22/22/22%, heavy
                     kitchen/light front room), heating cycled
                     in 24-hour blocks, 28 days by default so
                     warm-up/cool-down dynamics identify it
  --suggestions      bounded supervisor suggestions (slice 12):
                     preview records nothing; --record appends
                     shown suggestions to the append-only
                     buildingmanager-suggestion-log.txt next to
                     settings (anti-nag); --log [n] views recent
                     entries; dashboard suggestions card previews
                     only, viewing never consumes anti-nag state
  --sample-csv       synthetic known-truth meter data (no account needed)
  --sample-room-csv  matching synthetic room-temperature log
  local web UI       serves the wizard + dashboard on the home LAN;
                     the phone browser is the first phone client
apps/mobile/         iOS + Android (see its README)
scenarios/           example presence/heating scenarios (JSON)
```

Why this shape:

- **Desktop first, always-on.** The house model, learning loop and (later)
  boiler/sensor links want a machine that stays in the house. One static Rust
  binary, no installer dependencies, runs on an old laptop or a Pi-class box.
- **Phone as companion, both platforms from day one.** Slice 1 ships an
  installable PWA (Add to Home Screen on iOS and Android) served by the
  desktop, so both phones work immediately with no app-store gate. Native
  shells (Tauri Mobile, sharing `bm-core`) follow once the wizard/settings
  surface settles — same core, same screens, store builds for both.
- **Zero-dependency core.** Fits the LenaOS lesson: no library bloat, the
  model maths is small, and the core compiles anywhere (desktop, phone,
  WASM, embedded) unchanged.

## Onboarding wizard (the easy part)

Plain-English steps, sensible defaults, every answer editable later in
Settings. Target: under 5 minutes, no jargon (no "UA" on screen — that is
"how fast your house loses heat", learned automatically).

1. **Postcode** — weather location (postcodes.io → lat/lon → Open-Meteo
   forecast/history), tariff region hint. UK validation; full postcode stays
   on the device, only coordinates go to the weather service.
2. **House** — type (detached/semi/terrace/flat/bungalow), age band,
   bedrooms, floor area if known (estimated from bedrooms if not).
3. **Walls & insulation** — solid/cavity/insulated, loft insulation,
   double glazing. Sets the prior heat-loss.
4. **Heating** — gas boiler / oil / heat pump / electric storage / direct
   electric; thermostat type (none/basic timer/smart — Nest/Hive/tado…);
   radiators or underfloor.
5. **People & pets** — usual occupancy pattern, dog/cat home alone,
   comfort temperature, night setback, holiday frost setting.
6. **Tariff** — flat p/kWh or cheap-overnight two-rate (Economy 7 style),
   plus standing charge, or the dated UK price-cap average for now
   (labelled with its period; edit from a bill). £ totals always
   include the standing charge.
7. **Smart meter (optional)** — connect Bright at onboarding: the user's
   own login, stored only on the device (owner-only file), sent only to
   Glowmarkt over HTTPS; half-hourly data then arrive automatically.
   Skip it and CSV import is the no-account fallback.
8. **Sensors (optional)** — room temperature sensors if they have them;
   none is fine, learning just takes longer and says so.
9. **Review** — "here's your house as we understand it", estimated heat
   loss, expected learning period, advisory-only promise. Start learning.

## Learning, then control (the honest part)

- **Days 1–14: advisory only.** The app predicts ("house will be 17 °C when
  you get home; starting heat at 16:20 gets 20 °C by 17:00") and scores
  itself against reality. Fit quality and uncertainty shown in plain words:
  "still learning — estimates ±30%" → "knows your house — ±8%".
- **Control is opt-in**, per house, only via supported thermostat APIs or a
  relay the user fitted; hard limits 12–22 °C, max setback, 30-min
  anti-short-cycle, door-open does not raise setpoint, manual override wins
  for 2 hours, everything logged and explainable ("why did it do that?").
- **Privacy:** data stays in the house by default. Weather fetch sends
  coordinates only. No account needed for local use. Export/delete in
  Settings.

## UK-first specifics

- Postcode → weather + region; °C, p/kWh, £; Europe/London clock changes.
- Housing-stock priors by age band (pre-1930 solid wall → post-2010).
- Gas combi/system boiler, oil (off-gas), heat pump COP curves, storage
  heaters / Economy 7-style tariffs as first-class heating types.
- Smart-meter half-hourly import (Bright/Glowmarkt first, slice 4;
  supplier APIs after; CSV import always available).

## Roadmap

- [x] **Slice 1 (17 Dec 2026):** plan; `bm-core` (postcode, profile+priors,
      wizard machine, thermal model + UA/C fit, safety controller, weather
      URLs/parsers) with tests; `bm-desktop` CLI wizard + LAN web UI/PWA
      (iOS + Android installable); settings saved locally.
- [x] **Slice 2 (18 Dec 2026):** live weather fetch wired end-to-end
      (postcode → postcodes.io coordinates → Open-Meteo 7-day forecast in
      dashboard + `--forecast` CLI; network in desktop shell via system
      curl, parsing pure in `bm-core`; synthetic fallback labelled, never
      passed off as live), 7-day advisory predictions (advised heat-start
      times, predicted indoor temp at 07:00/16:00, fuel/cost estimate)
      vs dumb-timer baseline (06:00–09:00, 15:30–22:30), honest
      uncertainty ("still learning — estimates ±30%", prior-only until
      slice 3 measures the house). Settings now record the full profile
      and load back (slice-1 settings files still load).
- [x] **Slice 3 (18 Dec 2026):** learning loop — half-hourly meter CSV
      import in the Bright/Glowmarkt merged shape (dashboard file/paste
      card + `--import-csv`; blank gas = not reported, duplicates/corrupt
      rows counted, never hidden), UA/C fit by grid search + per-window
      setpoint descent ported from the Python prototype, 5%/10% profile
      intervals (never finer than grid resolution), preliminary/fitted
      status with reasons, uncertainty narrowing from ±30% only as data
      earn it, learned model persisted locally (parameters only) and
      feeding the 7-day advisory in dashboard + `--forecast`.
      `--sample-csv` synthetic known-truth fixture (UA 210 W/K recovered
      as 220, interval 200–245, RMSE 0.14 kWh/30 min); 17 core tests.
      No Bright credentials used — CSV only.
- [x] **Slice 4 (18 Dec 2026):** Bright onboarding (Jeff's decision:
      onboarding route, CSV stays the no-account fallback). Wizard gains
      a Smart meter step; dashboard Bright card; `--bright-setup` /
      `--bright [days]`. Login stored only on the user's device
      (`buildingmanager-bright.txt`, 0600 on Unix, delete to disconnect),
      sent only to Glowmarkt over HTTPS via curl stdin config (never
      argv, never logged). Auth → virtual-entity/resource discovery
      (gas.consumption / electricity.consumption) → half-hourly readings
      in ≤31-day chunks → Open-Meteo archive merge by postcode
      coordinates → same fit/advisory pipeline as CSV. Blank readings =
      not reported yet; archive lag excluded and counted, never guessed;
      auth/rate-limit/no-meters errors in plain English (incl. the
      Hildebrand API-enablement caveat). Verified against API-shaped
      fixtures + synthetic known-truth fit (23 core + 1 desktop tests);
      live verification needs the user's own login — one command:
      `cargo run -p bm-desktop -- --bright-setup`.
- [x] **Slice 5 (18 Dec 2026):** room-temperature logging — the series
      that earns "fitted". Sensor/thermostat CSV (`timestamp_utc,
      room_temp_c`, any cadence, header aliases; blank = gap, implausible
      /Fahrenheit-looking readings skipped and counted) averaged into
      meter half-hours with no interpolation across gaps; coverage
      reported and gated (≥50% indoor coverage, plus ≥14 days, ≥48 cold
      hours, narrow UA interval, before "fitted"; uncertainty floor ±12%
      below that coverage). Indoor RMSE reported; fit objective weights
      it at 0.15 kWh/°C so trajectory offset cannot swamp the fuel
      signal. `--import-csv meter.csv room.csv`, `--sample-room-csv`
      synthetic known-truth log: UA 210 recovered as 220 (interval
      200–245), C 38→40 MJ/K, indoor RMSE 0.92 °C, status fitted, ±10%;
      sparse (2-of-21-day) log stays preliminary. 25 core + 1 desktop
      tests. Advisory only.
- [x] **Slice 6 (18 Dec 2026):** tariff/cost model — brought forward
      ahead of native phone shells because £/week is the advisory
      headline and it was wrong: one flat p/kWh, standing charge left
      out of the 7-day total. Now flat or time-of-use bands covering
      the whole local day (validated: no gaps/overlaps; cheap window
      may wrap midnight; negative unit rates allowed, negative standing
      charge refused), unit cost priced per 15-minute step at the band
      in force, £ totals include standing charge with unit/standing
      split, £ saving and effective p/kWh (advisory vs dumb timer) in
      CLI + dashboard. Defaults are the dated Ofgem price-cap GB
      average (Direct Debit, 1 Oct–31 Dec 2026: gas 7.97p/kWh +
      29.68p/day, electricity 26.32p/kWh + 54.83p/day; oil labelled
      estimate, no cap) — a starting point to edit from a bill, never
      passed off as the user's tariff. Wizard + web form ask flat vs
      two-rate; `--tariff` shows what is in use; settings round-trip
      bands with legacy flat keys kept for older builds, and pre-slice-6
      settings still load. Verified live locally: demo gas week
      £74.08 total incl. £2.08 standing; two-rate storage example
      effective 23.6p/kWh advisory vs 25.7p timer. 29 core + 1 desktop
      tests. Advisory only; cost changes advice, never switches heating.
- [x] **Slice 7a (18 Dec 2026):** notification decision engine — the part
      of slice 7 that needs nobody. Pure in `bm-core`, tested: house-cold
      and dog-home alerts decided on predicted indoor temperature at
      wake/home time on the current timer (default below 17 °C; the
      daily low is the night/away floor the house is meant to sit at, so
      alerting on it would never fire or nag daily), frost risk on the
      predicted daily low (at/below 7 °C), heating-failure signature
      only when observed evidence exists (heating expected on + near-zero
      recent fuel + indoor falling; wording is a prompt to check, never
      a diagnosis — no claim is made from a forecast alone). Anti-nag:
      dog-home supersedes generic cold, 1 °C hysteresis before an
      episode can re-alert, at most one reminder per 6 h per condition,
      quiet hours 22:30–07:00 hold non-urgent alerts without marking
      them sent (frost/failure break through); Europe/London clock incl.
      BST change nights. Every message carries the model uncertainty
      and the advised heat-start. Surfaced as `--alerts` (check-and-
      record; anti-nag state in `buildingmanager-alert-state.txt`), an
      alerts preview under `--forecast`, and a dashboard alerts card
      (preview only — viewing never consumes an alert). Settings
      round-trip; pre-slice-7 settings load with defaults, corrupt
      values clamp. Tauri config scaffold added at
      `apps/mobile/src-tauri/tauri.conf.json` (placeholder identifier,
      inert — no Tauri project yet, unverified on device). 35 core + 1
      desktop tests. Advisory only; an alert suggests starting heat, it
      never switches anything.
- [ ] Slice 7b: native phone shells (Tauri Mobile iOS + Android) over the
      same core; push delivery of the slice-7a decisions ("house cold,
      dog home"). **Blocked on Jeff/store:** no Mac for iOS builds, no
      Apple/Google developer accounts, real identifier + signing +
      store submission are Jeff's decisions/purchases. Nothing to do
      here until he restarts it.
- [x] **Slice 8a (18 Dec 2026):** read-only observed-series ingestion —
      the part of slice 8 that needs nobody (no vendor account,
      credential, hardware or control). Documented export format in
      `bm-core`: CSV or JSON, `timestamp_utc,indoor_c,heating_on,
      fuel_kwh[,setpoint_c]` (header/field aliases; ISO or epoch
      timestamps; heating true/false/1/0/on/off/yes/no; fuel as
      interval kWh ending at the timestamp, `fuel_kwh_30m`, or
      `fuel_kwh_per_hour`, normalised to a rate; blank = unknown never
      zero; Fahrenheit/implausible values dropped and counted;
      duplicates merged field-wise). Evidence derivation is
      freshness/sufficiency-gated so stale/sparse exports cannot
      trigger or clear a prompt: latest indoor/heating within 90 min,
      trend from ≥3 readings spanning ≥1 h in the last 3 h (no gap
      >90 min), recent fuel from ≥2 readings spanning ≥30 min in the
      last 2 h (one reading could be meter lag), future points
      ignored; fresh calling-for-heat wins, else the 06:00–09:00 /
      15:30–22:30 timer schedule is the stated fallback. Wired into
      `--alerts [--observed <file>]` (or `buildingmanager-observed
      .csv/.json` next to settings), the `--forecast` alerts preview
      and the dashboard alerts card (preview only, never consumes);
      `--check-observed <file>` validates an export and previews the
      check recording nothing; `--sample-observed [file]` writes a
      fresh synthetic signature ending now (`.json` for JSON);
      committed example `scenarios/observed_example.csv` (stale by
      design later — the gates say so). Anti-nag/quiet-hours intact
      (failure alert is urgent, breaks quiet hours, one reminder per
      6 h); wording stays a prompt to check, never a diagnosis; no
      settings change, old settings load as before. 40 core + 2
      desktop tests. Verified live: synthetic CSV+JSON check fires,
      `--alerts --observed` on the live forecast recorded it in quiet
      hours and the re-check was anti-nag suppressed, dashboard card
      shows the evidence, committed sample correctly refused as stale.
      Advisory only; nothing is switched.
- [ ] Slice 8b: thermostat vendor integrations (read-only first, over
      the slice-8a observed format), opt-in control, signed desktop
      installers (Windows/macOS/Linux), auto-update. Vendor logins,
      signing certificates/accounts and any real-hardware testing are
      Jeff's decisions/purchases — nothing to do here until he
      restarts it.
- [x] **Slice 9a (18 Dec 2026):** multi-room thermal model — the
      "Later" item that needs nobody, ported in idea from the retired
      Python prototype (`gas_model_multiroom.py`, in git history; not
      resurrected). Pure in `bm-core`: one node per room (own UA/C,
      radiator share of total heat, constant internal gains, setpoint
      as reporting reference only), inter-room coupling conductance,
      `split_whole_house` preserving total UA/C exactly (house shares
      must sum to 1), sample house (front/kitchen/two bedrooms, the
      prototype's assumed shares/couplings), simulation over an
      outdoor + heating series with stability sub-stepping and exact
      energy accounting (stored = heating + gains − external loss;
      coupling only redistributes), exact steady-state solver,
      per-room summaries with frost-risk identification, UA-scaling
      uncertainty lens. Honest scope: one node per room (prototype had
      air+fabric states), room parameters are assumed splits — with
      whole-house meter data alone they are not identifiable, and
      outputs carry the whole-house uncertainty. Whole-house
      single-zone behaviour remains the default everywhere (advisory,
      alerts, learning untouched; one-room model matches it step for
      step in tests). Surfaced as `--rooms` (assumed split of fitted
      or prior model, synthetic-weather week, front-room thermostat
      on the dumb timer, end-temperature range re-running the
      thermostat at ±uncertainty heat loss) and `--sample-rooms`;
      committed example `scenarios/multi_room_example.json`
      (descriptive only, nothing parses it back yet). Known-truth
      tests: two-room analytic steady state (26.67/13.33 °C) reached
      by simulation, unheated room lags, coupling direction, energy
      conservation, frost-risk spare room, validation refusals.
      45 core + 3 desktop tests. Advisory only; nothing is switched,
      no vendor/control code. Per-room fitting waits for per-room
      temperature series (sensors/exports) — a later slice, not
      started here.
- [x] **Slice 9b (19 Dec 2026):** rooms on the dashboard — the 9a
      multi-room model surfaced where people look, with the
      assumptions visible and editable enough to be honest. Dashboard
      home card (live 7-day forecast for the saved/example house,
      labelled synthetic fallback offline; same card under the
      estimate/import outlook): per-room min/max/end-of-week
      temperatures, end range re-running the front-room thermostat at
      ±whole-house-uncertainty heat loss, frost-risk flagging at the
      alert threshold, assumed house/radiator shares + internal gains
      + reporting setpoints shown on the card. Plain-English labelling:
      room parameters are assumed splits of the whole-house model, not
      measured and not fitted per room (whole-house meter data alone
      cannot identify them); the whole-house model remains the default
      for advice and alerts, untouched. Share persistence done cleanly:
      `HouseProfile.rooms` (sample-house split by default) saved as a
      `room_shares=` settings line; dashboard form edits house/radiator
      percentages for a saved house (rescaled to 100% keeping relative
      sizes, radiator-off allowed, nonsense refused saving nothing;
      example house cannot be saved into setup by accident), `--rooms`
      uses the saved split, wizard re-runs and the estimate page carry
      edited shares over instead of resetting them. Backward compatible:
      pre-9b settings load with the sample split; a corrupt
      `room_shares` line falls back to it, never blocks the profile.
      Limits stated: internal-wall coupling is still the assumed sample
      value (four-room split; 40 W/K neighbour chain otherwise), not
      editable yet; gains/setpoints editable only via the settings
      file. 47 core + 6 desktop tests. Verified live locally: legacy
      settings `--rooms`, dashboard card on the real Open-Meteo
      forecast, share edit POST saved + rescaled (50%→45% of 110) and
      reflected in card/CLI/estimate, invalid edit refused unchanged.
      Advisory only; nothing is switched, no vendor/control code.
- [x] **Slice 10 (19 Dec 2026):** the remaining assumed multi-room
      parameters editable — the stated 9b limits, closed. Dashboard
      rooms card form now edits, alongside the share percentages,
      per-room internal gains (W, average cooking/people/appliances),
      per-room reporting setpoints (°C, blank = none, reporting only —
      never drives heating) and internal-wall coupling conductance
      (W/K) for every pair of rooms (0 = shut off/well insulated,
      bigger = doors open/open plan), following the 9b pattern exactly:
      saved house only (example house cannot be saved into setup by
      accident), nonsense refused saving nothing (gains 0–2000 W,
      setpoints 5–30 °C, coupling 0–500 W/K, partial coupling sets
      refused rather than silently zeroing forgotten pairs),
      percentages still rescaled to 100%. Persistence:
      `HouseProfile.room_couplings` saved as a `room_couplings=`
      settings line (gains/setpoints already rode in `room_shares=`);
      backward compatible — pre-slice-10 settings load with exactly
      the couplings earlier builds applied implicitly (sample house
      for four rooms, 40 W/K neighbour chain otherwise), a corrupt
      `room_couplings` line falls back to those defaults and never
      blocks the profile, an explicitly empty line (no coupling
      anywhere) is honoured. `--rooms`, the dashboard card and the
      estimate/import outlook all run on the edited values (the
      thermostat room's reporting setpoint is no longer silently
      overridden by the comfort temperature, so hours-below-setpoint
      is measured against what the user edited); wizard re-runs and
      the estimate page carry couplings over with the shares.
      Labelling stays plain: shares, gains, setpoints and coupling
      are assumed splits of the whole-house model, not measured and
      not fitted per room; whole-house remains the default for advice
      and alerts. 49 core + 7 desktop tests (2 new core:
      coupling settings round-trip/legacy/corrupt/empty, edited
      coupling+gains+setpoint known-truth steady state 30/20 °C vs
      40/10 °C uncoupled + refusals; 1 new desktop: full-form edit
      persists and changes the simulation, eight nonsense variants
      refused). Verified live locally: legacy settings `--rooms`
      unchanged (front 15.8–20.7 °C), dashboard edit POST saved
      (kitchen gains 120→300 W, setpoint cleared, front–kitchen
      coupling 80→10 W/K) and reflected in card, `--rooms` CLI
      (kitchen max 19.6→20.5 °C) and estimate outlook, invalid edit
      refused with settings byte-identical, example-house POST
      refused creating no settings file. Advisory only; nothing is
      switched, no vendor/control code. Per-room fitting still waits
      for per-room temperature series.
- [x] **Slice 11 (19 Dec 2026):** per-room temperature series +
      honestly gated fit/report — the "Later" per-room fitting item,
      in the slice-8a pattern (documented export format, no vendor
      account/credential/hardware/control). Ingestion in `bm-core`:
      CSV or JSON, `timestamp_utc,room,temp_c[,t_out_c,heating_w]`
      (`heating_on` instead of `heating_w` also works; header/field
      aliases, ISO or epoch timestamps, blank temp = gap never zero,
      Fahrenheit/implausible readings dropped and counted, duplicates
      merged later-wins, room names matched ignoring case/punctuation,
      unmatched rooms reported never guessed). Coverage per room:
      span, median cadence, coverage of expected readings at that
      cadence and of half-hour slots, gap count/longest gap; readings
      averaged into their half-hour slot for comparison, gaps never
      interpolated. Fit/report: assumed multi-room model simulated
      over the export's outside/heating context (continuous segments
      only, context gap >90 min restarts from the readings, first 6 h
      of a segment excluded), residuals per room (bias, RMSE); a
      bounded equivalent constant-gain correction (±500 W, coordinate
      search iterated to convergence because rooms are coupled,
      approximate profile interval floored at ±25 W, at-bound flagged)
      is estimated only where gates are met (matched room, ≥7 days,
      ≥100 readings, cadence ≤2 h, coverage ≥50% expected and ≥20%
      half-hours, ≥100 compared half-hours covering ≥half the observed
      slots, outside varied ≥3 °C, heating neither always on nor
      always off) — otherwise "not enough data to fit" with reasons.
      "Equivalent" is stated plainly: the correction also absorbs a
      sensor offset, radiator-share or heat-loss-share error, and on a
      prior-only whole-house model it absorbs whole-house error too
      (the CLI/dashboard say so). Corrections are never applied or
      saved automatically; the user may type a plausible one into the
      dashboard gains (below-0 W totals cannot be typed in — that
      points elsewhere); whole-house remains the default for advice
      and alerts; no settings change, old settings load as before.
      Surfaced as `--check-rooms <file>` (records/applies nothing),
      `--sample-rooms-temp [file] [days]` (`.json` for JSON; 14-day
      known-truth fixture, 2-day shows the refusal), a measured-series
      section on the dashboard rooms card when
      `buildingmanager-rooms-temp.csv`/`.json` sits next to the
      settings (hint otherwise), committed example
      `scenarios/rooms_temp_example.csv` (2-day synthetic). Model now
      allows negative internal gains (constant heat sink / fitted
      equivalent); typed assumptions stay 0–2000 W. 52 core + 8
      desktop tests (3 new core: parse aliases/gaps/duplicates/
      coverage, known-truth recovery Kitchen +300 W / Bedroom 1
      −150 W exact on the fixture with corrected RMSE ~0.04 °C and
      JSON parity, sparse/contextless/unmatched refusal; 1 new
      desktop: explicit load + report recovery + sparse refusal).
      Verified live locally: sample + check on the example prior
      (corrections at the ±500 W bound, flagged, prior-only warning),
      after `--sample-csv`/`--sample-room-csv`/`--import-csv` fitted
      whole-house (UA 220) Kitchen +335 W / Bedroom 1 −120 W (truth
      +300/−150, whole-house fit error absorbed), 2-day sparse refusal
      with reasons, JSON sample/check, usage/missing-file errors,
      dashboard card showing the measured section from a file next to
      the settings, `--rooms` unchanged. Advisory only; nothing is
      switched, no vendor/control code.
- [x] **Slice 12 (19 Dec 2026):** supervisor suggestions, bounded and
      logged — the "Later" LLM-supervisor item, implemented honestly
      without any external LLM/vendor/account/credential: no model
      call, no network, no control path, no settings mutation. Pure
      deterministic rule engine in `bm-core` over the evidence earlier
      slices produce (advisory outlook, firing alert kinds, learning
      status, tariff bands, assumed room split, slice-11 per-room
      fit): heat-start timing (earlier for comfort / later for saving,
      ≥30 min from the timer, suppressed when a cold/dog/frost alert
      already says it, stale checkpoints skipped), cold-room/frost
      prompt (coldest room only, assumed-split evidence, never a
      heating-failure diagnosis), cheap tariff window (only a real
      spread: ≥3p/kWh and cheapest ≤70% of dearest), learning-data
      gaps (prior-only → import meter data; preliminary → earn
      "fitted"), room-series gaps (missing, or too thin with the
      slice-11 gate reason), and fitted equivalent-gain corrections
      worth typing in (material ≥75 W, interval excludes zero, typed
      total inside 0–2000 W; at the ±500 W bound the suggestion is to
      check assumptions instead; never applied). Every suggestion
      carries evidence, the uncertainty label, a validity window
      (48 h weather-driven, 7–14 days tariff/data), any setpoint
      clamped to the controller's 12–22 °C bounds, and the verbatim
      boundary "Suggestion only — nothing is switched, and no setting
      has been changed." Bounded set: at most 5, priority order.
      Anti-nag follows slice 7a: quiet hours hold non-urgent
      suggestions without recording them (frost-risk room and
      time-critical heat-start break through — holding heat-start
      until morning would make it stale), per-kind repeat intervals
      (20 h–14 days) against an append-only log
      (`buildingmanager-suggestion-log.txt` next to settings;
      id/kind/shown/expires/title/evidence per line, corrupt lines
      counted and skipped, never blocking the profile). Surfaced as
      `--suggestions` (preview, records nothing), `--suggestions
      --record` (appends shown suggestions only), `--suggestions
      --log [n]` (recent entries, expired marked), and a dashboard
      suggestions card (home + estimate outlook, preview only).
      Backward compatible: no settings change, old settings load
      unchanged, whole-house model remains default for advice/alerts.
      57 core + 9 desktop tests (5 new core: each rule firing/not
      firing incl. alert suppression, stale checkpoint, thin tariff
      spread, bounds clamp, quiet-hours hold vs frost breakthrough,
      gain gates, anti-nag/log round-trip/corrupt/cap, builder +
      legacy settings; 1 new desktop: preview/card create no log,
      record appends, re-evaluate anti-nag suppressed, corrupt log
      tolerated). Verified live locally: example house on the live
      Open-Meteo forecast (heat-start 14:45, meter/room-series gaps;
      preview created no log, --record appended 3, --log viewed,
      re-run all already-suggested), synthetic fitted path
      (sample-csv/room/import + sample-rooms-temp next to settings:
      Kitchen +335 W correction → "type 460 W", Bedroom 1 below-0 W
      typed total correctly suppressed, fitted ±10% label), corrupt
      log noted not fatal, dashboard card on --serve showing the
      same suggestions with the log byte-unchanged. Advisory only;
      nothing is switched, no vendor/control/LLM code. A future LLM
      may only rephrase suggestions this engine has decided and
      bounded — that rephrasing layer needs Jeff/a vendor and is not
      started.
- [x] **Slice 13 (19 Dec 2026):** per-room radiator/UA-share fitting
      beyond equivalent gains — the "Later" item, gated for
      identifiability. Joint simulation-error fit in `bm-core`
      (damped Gauss–Newton, deterministic, no library) over every
      room together: house share (UA+C together, exactly as typed
      on the dashboard), radiator share and gains, shares summing
      to 100%, plus whole-house UA/C scale factors fitted jointly
      (bounded 0.6–1.5, reported as a diagnostic only, never
      applied — totals a few percent off, which is normal at ±10%
      meter-fit uncertainty, otherwise drive the shares to a wild
      split that still fits the rooms almost perfectly; that failure
      was found live and is why the scales and the correction bounds
      exist). Internal-wall coupling stays assumed, not fitted;
      separating a room's UA share from its C share is not attempted.
      Gates, all required or the report says "not identifiable from
      this series" with reasons: every room slice-11 fittable (a
      joint split needs all rooms), ≥10 days context, ≥300 compared
      half-hours per room, outside varied ≥4 °C, heating range
      ≥2000 W (near-constant heating makes radiator share and gains
      the same signal — collinear, refused in words), room
      temperatures varied ≥2 °C, Jacobian-covariance standard errors
      ≤2 percentage points per share / ≤60 W per gain / ≤5% totals
      scale, parameter correlation ≤0.9998, fitted RMSE ≤0.75 °C and
      no worse than the assumed split, corrections bounded (shares
      ±15 points, gains ±500 W from assumed; at-bound refused — a
      bigger assumption is wrong somewhere). Intervals floored at
      ±3 points / ±50 W, statistical only. Typed values suggested,
      never applied or saved; whole-house remains the default for
      advice/alerts; no settings change, old settings load as
      before. Surfaced in `--check-rooms` and the dashboard rooms
      card (same report), `--sample-room-shares [file] [days]`
      synthetic known-truth split (house 28/30/24/18%, radiator
      30/28/26/16%, gains 100/250/20/80 W, heating varied in blocks
      so shares are identifiable — labelled as such), and a slice-12
      supervisor suggestion naming the typed split when material
      (≥3 points or ≥75 W), superseding the equivalent-gain
      suggestion. 60 core + 9 desktop tests (3 new core:
      known-truth recovery incl. JSON and with whole-house totals
      5% off — shares within 4 points, UA scale 0.95 recovered;
      gain-only truth stays near assumed shares or refuses;
      collinear constant-heating/outside, missing-room subset and
      2-day sparse refusals; suggestion supersession in the
      existing suggestions test; 1 desktop test extended).
      Verified live locally: sample-csv/room/import fitted whole
      house (UA 220) + `--sample-room-shares` + `--check-rooms`
      recovered house 27/33/22/18%, radiator 29/31/24/16%, gains
      91/261/11/77 W (truth above), RMSE 0.04 vs 1.67 °C assumed,
      totals scale 95%/95% labelled diagnostic; 2-day refusal with
      reasons; `--suggestions` preview named the typed split and
      recorded nothing; dashboard card showed the same fit.
      Advisory only; nothing is switched, no vendor/control/LLM
      code.
- [x] **Slice 14 (19 Dec 2026):** per-room internal-wall coupling
      fitting — the "Later" item, gated harder than slice 13 because
      coupling is the weakest signal in the model (heat flow is
      conductance × room temperature difference, and shares/gains
      absorb it readily: with the assumed split's near-equal room
      temperatures, a moderate coupling truth was absorbed to the
      sensor-noise floor by shares/gains alone, which is why the
      gates below exist). The slice-13 joint simulation-error fit
      is extended with coupling conductances for the existing
      assumed pairs (assumed values as start, bounded assumed
      ±max(40 W/K, assumed) inside the 0–500 W/K typed range;
      deterministic multi-start — assumed, coupling quartered,
      coupling raised — because a single start stalls in flat
      valleys/glued-room optima, and starts converging to different
      splits that fit almost equally well is itself a refusal).
      Gates, all required on top of every slice-13 gate or the
      report says coupling is "not identifiable from this series"
      with reasons and the slice-13 share fit stands: every pair's
      rooms actually differed over ≥300 shared half-hours (RMS
      difference ≥0.5 °C, variation ≥0.15 °C, ≥3% of slots at least
      1 °C apart — one unexcited pair refuses the whole coupling
      suggestion, since a pair held at a wrong assumed value
      contaminates the freed couplings/shares while still looking
      precise), coupling standard errors ≤12 W/K, coupling
      parameter correlation ≤0.999, no fitted value at its
      correction bound, at least one conductance moves ≥10 W/K, and
      freeing coupling materially improves simulated RMSE over the
      slice-13 coupling-assumed fit (≥0.01 °C and ≥5%; a share fit
      already at the noise floor refuses coupling without a second
      fit). Intervals floored at ±10 W/K, statistical only. Typed
      coupling values suggested (with the shares/gains fitted
      alongside — type together or not at all), never applied or
      saved; whole-house remains the default; no settings change.
      Surfaced in `--check-rooms` and the dashboard rooms card
      (same report; no report-JSON surface exists — JSON is an
      input format, fitted from identically), a slice-12 suggestion
      naming typed coupling when material (≥15 W/K), and
      `--sample-room-couplings [file] [days]` synthetic known-truth
      coupling (10/65/5/55/40/5 W/K vs assumed 80/40/40/20/20/30,
      split driving rooms apart, 72-hour heating blocks and wide
      outside swings, 28 days by default — coupling needs richer,
      longer evidence than shares, and the fixture says so).
      Optimiser: forward-difference Jacobian in the search
      (central at the optimum for covariance), trajectory-free
      Euler stepper replicating `simulate` arithmetic for the fit
      searches. 62 core + 9 desktop tests (2 new core: 28-day
      known-truth recovery incl. JSON — couplings within 15 W/K,
      intervals covering truth, shares/gains recovered alongside,
      joint RMSE beating coupling-assumed; equal-room-temperatures,
      2-day sparse, no-assumed-couplings and share-fixture
      already-explained refusals; suggestion naming in the existing
      suggestions test; 1 desktop test extended through
      `--check-rooms`). Verified live locally: sample-csv/room/
      import fitted whole house (UA 220) + `--sample-room-couplings`
      + `--check-rooms` recovered coupling 13/61/5/57/40/1 W/K
      (truth above), RMSE 0.04 vs 0.23 °C coupling-assumed, totals
      scale 95%/95% diagnostic; 2-day refusal with reasons;
      `--suggestions` preview named the typed split and coupling
      and recorded nothing; dashboard card showed the same fit.
      Advisory only; nothing is switched, no vendor/control/LLM
      code.
- [x] **Slice 15 (19 Dec 2026):** UA-vs-C share separation — the
      "Later" item, gated harder than slices 13–14 because thermal
      mass is invisible at steady state: only warm-up/cool-down
      dynamics separate a heavy room from a leaky one, and both bend
      the same trajectory as radiator share and gains. Representation
      first, so fitted values can be typed in: `RoomShare` gains a
      thermal-mass share (equal to heat-loss share by default, so
      the sample house and every older settings file behave exactly
      as before), persisted on its own `room_c_shares=` settings line
      (older builds ignore it; absent/corrupt falls back to thermal
      mass following heat loss), editable on the dashboard rooms
      card and in the GUI rooms editor (percentages rescaled to
      100%, nonsense refused saving nothing), shown in `--rooms`
      and the dashboard table. The slice-13/14 joint simulation-error
      fit is extended with thermal-mass shares freed from heat-loss
      shares (each summing to 100%, bounded ±15 points from assumed;
      simpler modes preserve each room's assumed heaviness ratio as
      its heat-loss share moves, so typed separated values are not
      undone). Coupling is held fixed in this fit — at the assumed
      values, or at slice-14 fitted values where earned — because
      freeing coupling alongside thermal mass is not identifiable
      in practice (found live on the fixture: parameter correlation
      0.9997 even at 56 days, a room's time constant trading directly
      against conductance to its neighbours; the two weakest
      separations are earned one at a time and re-checked after
      typing). Gates, all required on top of every slice-13 gate or
      the report says heat-loss vs thermal-mass is "not identifiable
      from this series" with reasons and the best simpler earned fit
      stands: ≥14 days, ≥500 compared half-hours per room, outside
      varied ≥6 °C, heating actually cycling (≥12 large changes,
      ≥48 half-hours heating hard and ≥48 effectively off), room
      temperatures varied ≥3 °C, thermal-mass share standard errors
      ≤2 points, thermal-mass correlation ≤0.999, no value at its
      correction bound, deterministic multi-start dispersion
      (thermal-mass shares perturbed heavy/light) refused, a
      material separation (a thermal-mass share ≥5 points from both
      its assumed value and its heat-loss share), and a material
      simulated-RMSE improvement over the best tied fit (≥0.01 °C
      and ≥5%; a tied fit already at the noise floor refuses
      separation without another joint fit). Intervals floored at
      ±3 points, statistical only; per-room time constants (C/UA)
      reported as the plain-English meaning. Typed heat-loss and
      thermal-mass percentages suggested (with radiator shares/gains
      fitted alongside — type together or not at all), never applied
      or saved automatically; whole-house remains the default.
      Surfaced in `--check-rooms` and the dashboard rooms card (same
      report), a slice-12 suggestion naming typed thermal-mass
      percentages when material (≥3 points), and
      `--sample-room-ua-c [file] [days]` synthetic known-truth
      separation (heat-loss 34/22/22/22%, thermal-mass 22/34/26/18%
      — heavy kitchen, light front room — radiator/gains/coupling
      as assumed, heating cycled in 24-hour blocks with wide
      outside swings, 28 days by default).
      65 core + 9 desktop + 8 GUI tests (3 new core: 28-day
      known-truth recovery incl. JSON — heat-loss/thermal-mass
      shares within 4 points, intervals covering truth, heavy
      kitchen time constant >1.8× light front room, joint RMSE
      beating the tied baseline; 2-day sparse and share-fixture
      already-explained refusals; thermal-mass settings
      round-trip/legacy/corrupt, separated split preserving both
      totals, editing rescale/refusal; suggestion naming in the
      existing suggestions test; 1 desktop test extended through
      `--check-rooms`, dashboard card/form and `--rooms`).
      Verified live locally: sample-csv/room/import fitted whole
      house (UA 220) + `--sample-room-ua-c` + `--check-rooms`
      recovered heat-loss 34/22/22/22%, thermal-mass 22/34/26/18%
      (truth above), RMSE 0.04 vs 0.18 °C tied, totals scale
      95%/95% diagnostic; 2-day refusal with reasons;
      `--suggestions` preview named the typed split and thermal
      mass and recorded nothing; dashboard card showed the same
      fit, thermal-mass form edit POST saved
      (`room_c_shares=0.2200,0.3400,0.2600,0.1800`), zero
      thermal-mass edit refused with settings unchanged.
      Advisory only; nothing is switched, no vendor/control/LLM
      code.
- [x] **Slice 16 (19 Dec 2026):** separated shares reach every
      surface — verification first: the rooms forecast (`--rooms`,
      dashboard card, GUI rooms, cold-room suggestion summaries)
      already simulated with slice-15 thermal-mass shares via
      `split_whole_house`, but per-room time constants were only
      shown in the `--check-rooms` fit report, the 7-day advisory
      said nothing about separated shares (so a typed slice-15
      fit could look like it did nothing), cold-room evidence hid
      the cooling rate behind the prediction, and the ±%
      uncertainty range never stated that it brackets whole-house
      heat loss only. Core: `room_time_constants` /
      `room_time_constants_text` (tau = thermal-mass share × C /
      heat-loss share × UA, coupling excluded — same definition
      as the slice-15 report; no own heat loss = no own time
      constant, said plainly; ≥3 points = separated, the existing
      materiality threshold), carried on `AdvisoryOutlook`;
      advisory note only when separated (fastest/slowest room,
      whole-house totals preserved so advisory figures unchanged,
      rooms view/cold-room suggestion use the separated shares,
      room-share uncertainty not in the ±% figure); cold-room
      suggestion evidence names time constant + shares +
      faster/slower than the house average. Surfaces: `--rooms`
      time-constant line, dashboard rooms card column, GUI rooms
      "Cools in ~" column, GUI dashboard now renders advisory
      notes; uncertainty-scope sentence on all three rooms
      surfaces. 66 core + 9 desktop + 8 GUI tests (1 new core:
      tied = whole-house tau, separated fixture kitchen >2× front
      room and matching model C/UA, no-heat-loss room, advisory
      note present/absent with days/fuel identical tied vs
      separated, cold-room evidence wording; desktop/GUI tests
      extended). Verified live locally with separated settings
      (thermal mass 22/34/26/18%): `--rooms` Front room ~24 h /
      Kitchen ~57 h / Bedroom 1 ~44 h / Bedroom 2 ~30 h with
      uncertainty scope; `--forecast` note named fastest/slowest
      and unchanged whole-house figures; dashboard card showed
      the time-constant column (~57 h kitchen); `--suggestions`
      preview recorded nothing. Advisory only; nothing is
      switched, no vendor/control/LLM code.
- [ ] Later: LLM rephrasing of slice-12 suggestions (needs
      Jeff/a vendor; rules/bounds/log already in place), other
      countries.

## Safety & honesty rules (non-negotiable)

Advisory first; deterministic limits; frost protection; manual override
wins; uncertainty always shown; estimates labelled as estimates; the LLM
never drives the boiler.
