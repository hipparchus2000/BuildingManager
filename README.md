# BuildingManager

BuildingManager is a mathematical/software simulator for intelligent building heating control. Each building learns itself: fit heat-loss (UA) and thermal mass from internal temperatures, half-hourly energy use and outside temperature, with honest uncertainty, then use a deterministic controller with hard safety limits. An LLM may suggest; it never drives the boiler.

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

## Contents
- `PLAN.md` — product plan and roadmap
- `crates/bm-core/` — shared core: UK postcode, house profile/priors, wizard steps, thermal model + UA/C fit, safety controller, weather
- `crates/bm-desktop/` — desktop binary: CLI wizard, `--serve` web UI/PWA, `--demo`
- `apps/mobile/` — iOS + Android plan (PWA now, native shells later)
- `scenarios/` — example presence/heating scenarios (JSON, for the Rust simulator)

The original Python research simulator was removed on 17 Dec 2026 now the Rust core exists (it remains in git history). Generated output and private meter data are not committed (gitignored).

## Safety
Advisory/simulation only. Deterministic limits, frost protection and manual override take precedence over any model or LLM suggestion.
