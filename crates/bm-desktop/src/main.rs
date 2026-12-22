//! BuildingManager desktop — Windows / macOS / Linux, one Rust binary.
//!
//!   buildingmanager            onboarding wizard in the terminal
//!   buildingmanager --forecast [postcode]
//!                              live 7-day forecast + advisory predictions
//!                              vs dumb-timer baseline (saved settings if
//!                              present, else an example house)
//!   buildingmanager --import-csv <file> [room-temp.csv]
//!                              import half-hourly meter CSV (Bright merged
//!                              shape), optionally merge a room-temperature
//!                              log (timestamp_utc,room_temp_c), fit UA/C,
//!                              save the learned model
//!   buildingmanager --sample-csv [file]
//!                              write synthetic sample meter data to try it
//!   buildingmanager --sample-room-csv [file]
//!                              write the matching synthetic room log
//!   buildingmanager --bright-setup
//!                              connect a Bright account at onboarding
//!                              (login stored only on this device)
//!   buildingmanager --bright [days]
//!                              fetch half-hourly Bright data, merge
//!                              weather archive, fit UA/C
//!   buildingmanager --tariff   show the tariff in use (flat/time-of-use,
//!                              standing charge) and the dated UK price-cap
//!                              defaults it starts from
//!   buildingmanager --alerts [postcode] [--observed <file>]
//!                              house-cold / dog-home / frost alert check
//!                              (slice 7a decision engine): prints alerts
//!                              due now and records them so it does not
//!                              nag; quiet hours hold non-urgent alerts.
//!                              With an observed export (slice 8a,
//!                              --observed, or buildingmanager-observed
//!                              .csv/.json next to the settings) the
//!                              heating-failure signature is checked on
//!                              real indoor/heating/fuel evidence
//!   buildingmanager --check-observed <file>
//!                              validate a read-only observed export
//!                              (CSV/JSON: timestamp_utc,indoor_c,
//!                              heating_on,fuel_kwh) and preview the
//!                              heating-failure check; records nothing
//!   buildingmanager --sample-observed [file]
//!                              write a fresh synthetic observed export
//!                              (.json for JSON) ending now
//!   buildingmanager --demo     advisory demo on synthetic weather, no setup
//!   buildingmanager --rooms    multi-room view (slices 9a/9b/10): rooms
//!                              as an assumed split of the whole-house
//!                              model (shares, internal gains, reporting
//!                              setpoints and internal-wall coupling
//!                              editable on the dashboard, saved in
//!                              settings), synthetic week; advisory
//!                              only, uncertainty shown
//!   buildingmanager --sample-rooms [file]
//!                              write the sample multi-room scenario JSON
//!   buildingmanager --check-rooms <file>
//!                              validate a per-room temperature export
//!                              (slice 11, CSV/JSON:
//!                              timestamp_utc,room,temp_c[,t_out_c,
//!                              heating_w]) and report coverage,
//!                              residuals vs the assumed room split and,
//!                              only where gates are met, a bounded
//!                              equivalent-gain correction per room
//!                              and, only where the stricter
//!                              identifiability gates are met, a joint
//!                              radiator/house-share/gain fit (slice
//!                              13) and, only where rooms differed
//!                              enough and stricter gates again are
//!                              met, internal-wall coupling fitted
//!                              jointly with it (slice 14);
//!                              records/applies nothing
//!   buildingmanager --sample-rooms-temp [file] [days]
//!                              write a synthetic per-room export with
//!                              known truth (.json for JSON)
//!   buildingmanager --sample-room-shares [file] [days]
//!                              write a synthetic per-room export whose
//!                              truth is a different room split, with
//!                              heating varied so shares are
//!                              identifiable (.json for JSON)
//!   buildingmanager --sample-room-couplings [file] [days]
//!                              write a synthetic per-room export whose
//!                              truth is different internal-wall
//!                              coupling, rooms driven apart so
//!                              coupling is identifiable (.json for
//!                              JSON)
//!   buildingmanager --suggestions [--record] [postcode]
//!                              bounded supervisor suggestions (slice
//!                              12): deterministic rules over the
//!                              advisory/alerts/learning/tariff/rooms
//!                              evidence, no LLM/network/control;
//!                              preview records nothing, --record
//!                              appends shown suggestions to the
//!                              append-only log (anti-nag)
//!   buildingmanager --suggestions --log [n]
//!                              view recent recorded suggestions
//!
//! Settings live in `buildingmanager-settings.txt` next to the binary's
//! working directory (override with BUILDINGMANAGER_SETTINGS). Advisory
//! only: this slice never controls heating.

use bm_core::*;
use bm_shell::*;
use std::io::{BufRead, Write};
use std::process::Command;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(|s| s.as_str()) {
        Some("--demo") => demo(),
        Some("--rooms") => rooms_cli(),
        Some("--sample-rooms") => sample_rooms_cli(args.get(2).map(|s| s.as_str())),
        Some("--check-rooms") => check_rooms_cli(args.get(2).map(|s| s.as_str())),
        Some("--sample-rooms-temp") => sample_rooms_temp_cli(
            args.get(2).map(|s| s.as_str()),
            args.get(3).map(|s| s.as_str()),
        ),
        Some("--sample-room-shares") => sample_room_shares_cli(
            args.get(2).map(|s| s.as_str()),
            args.get(3).map(|s| s.as_str()),
        ),
        Some("--sample-room-couplings") => sample_room_couplings_cli(
            args.get(2).map(|s| s.as_str()),
            args.get(3).map(|s| s.as_str()),
        ),
        Some("--tariff") => tariff_cli(),
        Some("--alerts") => alerts_cli(&args[2..]),
        Some("--suggestions") => suggestions_cli(&args[2..]),
        Some("--check-observed") => check_observed_cli(args.get(2).map(|s| s.as_str())),
        Some("--sample-observed") => sample_observed_cli(args.get(2).map(|s| s.as_str())),
        Some("--import-csv") => import_csv_cli(
            args.get(2).map(|s| s.as_str()),
            args.get(3).map(|s| s.as_str()),
        ),
        Some("--sample-csv") => sample_csv_cli(args.get(2).map(|s| s.as_str())),
        Some("--sample-room-csv") => sample_room_csv_cli(args.get(2).map(|s| s.as_str())),
        Some("--forecast") => forecast_cli(args.get(2).map(|s| s.as_str())),
        Some("--bright-setup") => {
            let profile = ensure_saved_profile();
            bright_onboarding(&profile, true);
        }
        Some("--bright") => {
            let profile = ensure_saved_profile();
            let days: i64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(21);
            bright_fetch_cli(&profile, days.clamp(1, 366));
        }
        Some("--help") | Some("-h") => {
            println!("BuildingManager — each house learns itself (UK first).\n\n  buildingmanager           onboarding wizard\n  buildingmanager --forecast [postcode]   live 7-day forecast + advisory vs dumb timer\n  buildingmanager --import-csv <file> [room-temp.csv]   import half-hourly meter CSV (Bright merged shape), optionally merge a room-temperature log, fit your house\n  buildingmanager --sample-csv [file]   write synthetic sample meter data\n  buildingmanager --sample-room-csv [file]   write matching synthetic room-temperature log\n  buildingmanager --bright-setup   connect your Bright account (login stays on this device)\n  buildingmanager --bright [days]   fetch half-hourly data from Bright and fit your house\n  buildingmanager --tariff   tariff in use + dated UK price-cap defaults\n  buildingmanager --alerts [postcode] [--observed <file>]   house-cold/dog-home/frost alert check (records sent alerts, anti-nag); observed export adds the heating-failure check\n  buildingmanager --check-observed <file>   validate a read-only observed CSV/JSON export (timestamp_utc,indoor_c,heating_on,fuel_kwh) and preview the heating-failure check\n  buildingmanager --sample-observed [file]   write a fresh synthetic observed export ending now (.json for JSON)\n  buildingmanager --demo    advisory demo, synthetic weather\n  buildingmanager --rooms    multi-room view (assumed room split — edit shares/gains/setpoints/coupling in settings — synthetic week, advisory only)\n  buildingmanager --sample-rooms [file]   write sample multi-room scenario JSON\n  buildingmanager --check-rooms <file>   validate a per-room temperature CSV/JSON export (timestamp_utc,room,temp_c[,t_out_c,heating_w]): coverage, residuals vs the assumed room split, bounded equivalent-gain correction and, only where stricter identifiability gates are met, a joint radiator/house-share fit and internal-wall coupling fitted jointly with it; records/applies nothing\n  buildingmanager --sample-rooms-temp [file] [days]   write synthetic per-room export with known truth (.json for JSON)\n  buildingmanager --sample-room-shares [file] [days]   write synthetic per-room export whose truth is a different room split (heating varied so shares are identifiable; .json for JSON)\n  buildingmanager --sample-room-couplings [file] [days]   write synthetic per-room export whose truth is different internal-wall coupling (rooms driven apart so coupling is identifiable; .json for JSON)\n  buildingmanager --suggestions [--record] [postcode]   bounded supervisor suggestions from advisory/alerts/learning/tariff/rooms evidence (deterministic rules, no LLM/network; suggestion only — nothing is switched); preview records nothing, --record appends shown suggestions to the append-only log (anti-nag)\n  buildingmanager --suggestions --log [n]   view recent recorded suggestions");
        }
        _ => wizard_cli(),
    }
}

// ------------------------------------------------------------- CLI wizard

fn ask(prompt: &str, default: &str) -> String {
    print!("{prompt} [{default}]: ");
    std::io::stdout().flush().ok();
    let mut line = String::new();
    if std::io::stdin().lock().read_line(&mut line).is_err() || line.trim().is_empty() {
        return default.to_string();
    }
    line.trim().to_string()
}

fn ask_choice<T: Copy>(prompt: &str, options: &[(&str, T)], default_idx: usize) -> T {
    println!("{prompt}");
    for (i, (label, _)) in options.iter().enumerate() {
        println!("  {}. {label}", i + 1);
    }
    let raw = ask("Choose", &(default_idx + 1).to_string());
    let idx: usize = raw.parse().unwrap_or(default_idx + 1);
    options[idx.saturating_sub(1).min(options.len() - 1)].1
}

fn wizard_cli() {
    println!("BuildingManager — let's learn your house.\nAdvisory only for the first 1–2 weeks; nothing controls your heating.\n");
    for step in WizardStep::all() {
        println!("— {} —\n{}", step.title(), step.help());
        if step == WizardStep::Review {
            break;
        }
        println!();
        // Questions are asked below in step order; headings print first so
        // the flow matches the phone wizard exactly.
        match step {
            WizardStep::Postcode => {}
            _ => {}
        }
    }
    println!();
    let postcode = loop {
        let raw = ask("Postcode (for weather, e.g. SW1A 1AA)", "");
        match Postcode::parse(&raw) {
            Ok(pc) => break pc,
            Err(e) => println!("{e} — try again, e.g. SW1A 1AA"),
        }
    };
    if let Some((lat, lon)) = lookup_lat_lon(&postcode) {
        println!("Weather location: {lat:.3}, {lon:.3} (via postcodes.io)");
    } else {
        println!("Weather lookup unavailable offline — will retry when online; synthetic weather meanwhile.");
    }
    let house_type = ask_choice(
        "House type",
        &[
            ("Detached", HouseType::Detached),
            ("Semi-detached", HouseType::SemiDetached),
            ("Terraced", HouseType::Terraced),
            ("Flat", HouseType::Flat),
            ("Bungalow", HouseType::Bungalow),
        ],
        0,
    );
    let age = ask_choice(
        "When was it built?",
        &[
            ("Before 1930 (solid walls / stone)", AgeBand::Pre1930),
            ("1930–1964", AgeBand::From1930To1964),
            ("1965–1980", AgeBand::From1965To1980),
            ("1981–2002", AgeBand::From1981To2002),
            ("After 2002", AgeBand::Post2002),
        ],
        0,
    );
    let bedrooms: u8 = ask("Bedrooms", "3").parse().unwrap_or(3);
    let est_area = HouseProfile::estimate_floor_area(bedrooms, house_type);
    let floor_area_m2: f64 = ask("Floor area m² (guess is fine)", &format!("{est_area:.0}"))
        .parse()
        .unwrap_or(est_area);
    let walls = ask_choice(
        "Walls",
        &[
            ("Solid, uninsulated", Walls::SolidUninsulated),
            ("Solid, insulated", Walls::SolidInsulated),
            ("Cavity, unfilled", Walls::CavityUnfilled),
            ("Cavity, filled", Walls::CavityFilled),
            ("Modern insulated", Walls::ModernInsulated),
        ],
        0,
    );
    let loft_insulated = ask("Loft insulated? y/n", "y").starts_with(['y', 'Y']);
    let double_glazed = ask("Double glazing? y/n", "y").starts_with(['y', 'Y']);
    let heating = ask_choice(
        "Heating",
        &[
            ("Gas boiler", Heating::GasBoiler),
            ("Oil boiler", Heating::OilBoiler),
            ("Heat pump", Heating::HeatPump),
            ("Storage heaters", Heating::StorageHeaters),
            ("Direct electric", Heating::DirectElectric),
        ],
        0,
    );
    let comfort_c: f64 = ask("Comfort temperature °C", "20.5")
        .parse()
        .unwrap_or(20.5);
    let night_setback_c: f64 = ask("Night temperature °C", "16").parse().unwrap_or(16.0);
    let pet_home_alone = ask("Pet home alone in the day? y/n", "n").starts_with(['y', 'Y']);
    // Alerts (slice 7a): decision engine now, phone push in slice 7b.
    // Thresholds/quiet hours default sensibly and live in the settings
    // file; the wizard only asks on/off so setup stays under 5 minutes.
    let alerts_enabled = ask(
        "House-cold alerts (incl. dog-home and frost risk, quiet 22:30-07:00)? y/n",
        "y",
    )
    .starts_with(['y', 'Y']);
    // Tariff (slice 6): flat or cheap-overnight time-of-use, standing
    // charge included. Defaults are the dated UK price-cap average for
    // the fuel — a starting point to edit from a bill, labelled as such.
    let cap = Tariff::uk_default_for(heating);
    println!("Tariff default: {}", cap.describe());
    let two_rate = ask_choice(
        "Tariff type",
        &[
            ("Flat rate (same price all day)", false),
            ("Two-rate: cheap overnight hours (Economy 7 style)", true),
        ],
        0,
    );
    let day_rate: f64 = ask(
        &format!(
            "{} {} p/kWh",
            if two_rate { "Day rate" } else { "Tariff" },
            heating.fuel_name()
        ),
        &format!("{:.2}", cap.average_rate_p_per_kwh()),
    )
    .parse()
    .unwrap_or_else(|_| cap.average_rate_p_per_kwh());
    let standing: f64 = ask(
        "Standing charge p/day",
        &format!("{:.2}", cap.standing_charge_p_per_day),
    )
    .parse()
    .unwrap_or(cap.standing_charge_p_per_day);
    let tariff = if two_rate {
        let night_rate: f64 = ask("Cheap overnight rate p/kWh", "12.00")
            .parse()
            .unwrap_or(12.0);
        let night_end: f64 = ask("Cheap hours end (hour, e.g. 7 for 00:00-07:00)", "7")
            .parse()
            .unwrap_or(7.0);
        Tariff::two_rate(
            day_rate,
            night_rate,
            0.0,
            night_end,
            standing,
            "your two-rate tariff (check cheap hours on your bill — they vary by meter)",
        )
        .unwrap_or_else(|e| {
            println!("{e} — using the flat rate instead.");
            Tariff::flat(day_rate, standing, "your tariff")
        })
    } else {
        Tariff::flat(day_rate, standing, "your tariff")
    };

    let existing = load_profile(None).0;
    let existing_rooms = (existing.rooms, existing.room_couplings);
    let profile = HouseProfile {
        postcode,
        house_type,
        age,
        bedrooms,
        floor_area_m2,
        walls,
        loft_insulated,
        double_glazed,
        heating,
        comfort_c,
        night_setback_c,
        away_c: 13.0,
        pet_home_alone,
        tariff,
        alerts: AlertSettings {
            enabled: alerts_enabled,
            ..AlertSettings::default()
        },
        // Re-running setup must not silently wipe room assumptions
        // edited on the dashboard (slices 9b/10); first run gets the
        // sample split and its assumed couplings.
        rooms: existing_rooms.0,
        room_couplings: existing_rooms.1,
    };
    println!("\n— Check and start learning —");
    for line in profile.review_lines() {
        println!("• {line}");
    }
    let path = settings_path();
    match std::fs::write(&path, profile.to_settings()) {
        Ok(()) => println!("\nSaved to {path}. Run the native GUI (bm-gui) for the dashboard."),
        Err(e) => println!("\nCould not save settings ({e})."),
    }
    bright_onboarding(&profile, true);
    println!("\nYour first week (advisory only):");
    match fetch_forecast_with_coords(&profile.postcode) {
        Ok((forecast, _)) => print_outlook(&profile, &forecast),
        Err(e) => {
            println!("Live forecast unavailable: {e}. Synthetic weather meanwhile — not a real forecast.\n");
            print_outlook(&profile, &synthetic_forecast());
        }
    }
}

/// Saved profile if settings exist, else a clearly-labelled example house.
fn load_profile(postcode_override: Option<&str>) -> (HouseProfile, bool) {
    let saved = std::fs::read_to_string(settings_path())
        .ok()
        .and_then(|text| HouseProfile::from_settings(&text));
    let (mut profile, is_saved) = match saved {
        Some(p) => (p, true),
        None => (example_profile(), false),
    };
    if let Some(raw) = postcode_override {
        if let Ok(pc) = Postcode::parse(raw) {
            profile.postcode = pc;
        }
    }
    (profile, is_saved)
}

/// Bright needs the user's real postcode for weather. Never silently
/// use the example profile: ask once and save to the local settings
/// file (gitignored, stays on this device).
fn ensure_saved_profile() -> HouseProfile {
    let (mut profile, is_saved) = load_profile(None);
    if is_saved {
        return profile;
    }
    println!("No saved house profile yet — your postcode sets the weather for the Bright fit.");
    loop {
        let raw = ask("Your postcode (e.g. SW1A 1AA)", "");
        match Postcode::parse(&raw) {
            Ok(pc) => {
                profile.postcode = pc;
                break;
            }
            Err(e) => println!("{e} — try again"),
        }
    }
    let path = settings_path();
    match std::fs::write(&path, profile.to_settings()) {
        Ok(()) => println!(
            "Saved to {path} (local only). Run without arguments for the full onboarding wizard."
        ),
        Err(e) => println!("Could not save settings ({e}); using postcode for this run only."),
    }
    profile
}

fn example_profile() -> HouseProfile {
    HouseProfile {
        postcode: Postcode::parse("SW1A 1AA").unwrap(), // neutral example, never a real user
        house_type: HouseType::Detached,
        age: AgeBand::Pre1930,
        bedrooms: 3,
        floor_area_m2: 90.0,
        walls: Walls::SolidUninsulated,
        loft_insulated: true,
        double_glazed: true,
        heating: Heating::GasBoiler,
        comfort_c: 20.5,
        night_setback_c: 16.0,
        away_c: 13.0,
        pet_home_alone: true,
        tariff: Tariff::uk_default_for(Heating::GasBoiler),
        alerts: AlertSettings::default(),
        rooms: sample_room_shares(),
        room_couplings: sample_room_couplings(),
    }
}

/// `--tariff`: what pricing is actually in use, and where the defaults
/// came from. No account, no network — just the saved/example profile.
fn tariff_cli() {
    let (profile, is_saved) = load_profile(None);
    println!(
        "Tariff in use ({}): {}",
        if is_saved {
            "your saved house"
        } else {
            "example house — run the wizard to set up yours"
        },
        profile.tariff.describe()
    );
    println!(
        "Built-in defaults are the Ofgem price-cap GB average (Direct Debit) for {}: gas {:.2}p/kWh + {:.2}p/day, electricity {:.2}p/kWh + {:.2}p/day. Cap rates change quarterly and vary by region — edit yours from a bill in the wizard or in {}.",
        PRICE_CAP_DEFAULT_PERIOD,
        PRICE_CAP_GAS.0,
        PRICE_CAP_GAS.1,
        PRICE_CAP_ELECTRICITY.0,
        PRICE_CAP_ELECTRICITY.1,
        settings_path()
    );
    println!("Advisory £ totals include the standing charge; time-of-use unit cost is priced at the band in force when the heat runs. Advisory only — nothing is switched.");
}

// ------------------------------------------------------------- alerts (7a)
//
// Slice 7a: the decision engine is pure in bm-core; this shell supplies
// epoch time, persists anti-nag state next to the settings, and renders
// decisions. `--alerts` is the check-and-record entry point a scheduler
// (and, in slice 7b, push delivery) calls: SendNow alerts are printed
// and recorded so the next check does not nag. The dashboard and
// `--forecast` only preview — looking at them never consumes an alert.

fn alert_state_path() -> String {
    if let Ok(p) = std::env::var("BUILDINGMANAGER_ALERT_STATE") {
        return p;
    }
    let settings = settings_path();
    match settings.rfind('/') {
        Some(i) => format!("{}/buildingmanager-alert-state.txt", &settings[..i]),
        None => "buildingmanager-alert-state.txt".to_string(),
    }
}

fn load_alert_state() -> AlertState {
    std::fs::read_to_string(alert_state_path())
        .map(|text| AlertState::from_settings(&text))
        .unwrap_or_default()
}

/// Slice 8a: a loaded observed export (path, import, current evidence),
/// a plain-English load error, or None when no file was supplied/found.
type ObservedLoad = Option<Result<(String, ObservedImport, ObservedEvidence), String>>;

fn observed_path_next_to_settings(name: &str) -> String {
    let settings = settings_path();
    match settings.rfind('/') {
        Some(i) => format!("{}/{name}", &settings[..i]),
        None => name.to_string(),
    }
}

/// Load observed evidence: an explicit `--observed <file>` always, else
/// `BUILDINGMANAGER_OBSERVED`, else `buildingmanager-observed.csv` /
/// `.json` next to the settings if present (drop a thermostat/sensor
/// export there and `--alerts`, `--forecast` and the dashboard check
/// the heating-failure signature on it). Read-only; the file stays
/// where the user put it and nothing is copied or uploaded.
fn load_observed(explicit: Option<&str>) -> ObservedLoad {
    let path = match explicit {
        Some(p) => p.to_string(),
        None => {
            if let Ok(p) = std::env::var("BUILDINGMANAGER_OBSERVED") {
                p
            } else if std::path::Path::new(&observed_path_next_to_settings(
                "buildingmanager-observed.csv",
            ))
            .exists()
            {
                observed_path_next_to_settings("buildingmanager-observed.csv")
            } else if std::path::Path::new(&observed_path_next_to_settings(
                "buildingmanager-observed.json",
            ))
            .exists()
            {
                observed_path_next_to_settings("buildingmanager-observed.json")
            } else {
                return None;
            }
        }
    };
    Some(match std::fs::read_to_string(&path) {
        Ok(text) => parse_observed(&text)
            .map(|import| {
                let evidence = observed_evidence(&import, (now_epoch_hours() * 60.0) as i64);
                (path.clone(), import, evidence)
            })
            .map_err(|e| format!("Observed file {path}: {e}")),
        Err(e) => Err(format!("Could not read observed file {path} ({e}).")),
    })
}

fn observed_evidence_of(load: &ObservedLoad) -> Option<&ObservedEvidence> {
    match load {
        Some(Ok((_, _, evidence))) => Some(evidence),
        _ => None,
    }
}

fn print_observed_block(load: &ObservedLoad) {
    match load {
        None => println!(
            "Observed evidence: none supplied, so the heating-failure check cannot run (no claim from a forecast alone). Supply a thermostat/sensor export with --observed <file>, or save one as {} — columns timestamp_utc,indoor_c,heating_on,fuel_kwh. Try it: buildingmanager --sample-observed, then buildingmanager --check-observed buildingmanager-sample-observed.csv",
            observed_path_next_to_settings("buildingmanager-observed.csv")
        ),
        Some(Err(e)) => println!("{e} The heating-failure check cannot run on it; forecast alerts still apply."),
        Some(Ok((path, import, evidence))) => {
            println!(
                "Observed evidence from {path} ({}): {}.",
                import.source_format,
                import.summary_line()
            );
            for w in &import.warnings {
                println!("Warning: {w}");
            }
            for line in evidence.summary_lines() {
                println!("{line}");
            }
        }
    }
}

/// Evaluate alerts for a profile+forecast against saved anti-nag state.
/// Returns decisions and the next state; the caller decides whether to
/// persist (only `--alerts` does, after printing SendNow alerts).
fn evaluate_profile_alerts(
    profile: &HouseProfile,
    forecast: &Forecast,
    learned: Option<&LearnedModel>,
    observed: Option<&ObservedEvidence>,
) -> (Vec<Alert>, AlertState) {
    let (model, learning) = match learned {
        Some(l) => (l.model, l.learning_state()),
        None => (
            ThermalModel::from_profile(profile),
            LearningState::prior_only(),
        ),
    };
    let outlook = advisory_outlook_with_learning(profile, &model, forecast, &learning);
    let mut inputs = alert_inputs_from_outlook(profile, &outlook, now_epoch_hours());
    if let Some(evidence) = observed {
        // Slice 8a: real observed indoor/trend/fuel evidence for the
        // heating-failure signature (freshness-gated in bm-core).
        apply_observed_evidence(&mut inputs, evidence);
    }
    evaluate_alerts(&profile.alerts, &inputs, &load_alert_state())
}

fn delivery_label(delivery: AlertDelivery) -> &'static str {
    match delivery {
        AlertDelivery::SendNow => "ALERT NOW",
        AlertDelivery::HeldQuietHours => "held for quiet hours",
        AlertDelivery::AlreadyAlerted => "already alerted (anti-nag)",
    }
}

/// Print the alerts block (preview) under a forecast outlook.
fn print_alerts_preview(
    profile: &HouseProfile,
    forecast: &Forecast,
    learned: Option<&LearnedModel>,
    observed_load: &ObservedLoad,
) {
    println!("\nAlerts: {}.", profile.alerts.describe());
    if !profile.alerts.enabled {
        return;
    }
    print_observed_block(observed_load);
    let (alerts, _next_state) = evaluate_profile_alerts(
        profile,
        forecast,
        learned,
        observed_evidence_of(observed_load),
    );
    if alerts.is_empty() {
        println!("No house-cold, dog-home, frost or heating-failure alerts from the forecast and observed evidence above.");
    }
    for a in &alerts {
        println!("[{}] {} — {}", delivery_label(a.delivery), a.title, a.body);
    }
    println!("Preview only — run --alerts to record sent alerts; phone push arrives with the native shells (slice 7b).");
}

/// `--alerts [postcode] [--observed <file>]`: the alert check. Fetches
/// the live forecast (synthetic fallback labelled, as everywhere),
/// evaluates (with observed evidence when an export is supplied/found,
/// slice 8a), prints, and records SendNow alerts in the anti-nag state
/// file. Held/already-alerted decisions are shown but not recorded.
fn alerts_cli(rest: &[String]) {
    let mut postcode_arg: Option<&str> = None;
    let mut observed_arg: Option<&str> = None;
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--observed" => {
                observed_arg = rest.get(i + 1).map(|s| s.as_str());
                i += 2;
            }
            s if s.starts_with("--observed=") => {
                observed_arg = Some(&s["--observed=".len()..]);
                i += 1;
            }
            s => {
                if postcode_arg.is_none() {
                    postcode_arg = Some(s);
                }
                i += 1;
            }
        }
    }
    let (profile, is_saved) = load_profile(postcode_arg);
    println!(
        "BuildingManager alerts for {} ({}, advisory only)",
        profile.postcode,
        if is_saved {
            "your saved house"
        } else {
            "example house — run the wizard to set up yours"
        }
    );
    println!("Settings: {}.", profile.alerts.describe());
    let forecast = match fetch_forecast_with_coords(&profile.postcode) {
        Ok((forecast, (lat, lon))) => {
            println!("Weather location {lat:.3}, {lon:.3} (coordinates only sent to Open-Meteo).");
            forecast
        }
        Err(e) => {
            println!("Live forecast unavailable: {e}.");
            println!("Checking against synthetic weather instead — this is not a real forecast.\n");
            synthetic_forecast()
        }
    };
    println!("Forecast source: {}", forecast.source);
    if !profile.alerts.enabled {
        println!("Alerts are off in settings — nothing checked, nothing recorded.");
        return;
    }
    let observed_load = load_observed(observed_arg);
    print_observed_block(&observed_load);
    let learned = load_learned();
    let (alerts, next_state) = evaluate_profile_alerts(
        &profile,
        &forecast,
        learned.as_ref(),
        observed_evidence_of(&observed_load),
    );
    if alerts.is_empty() {
        println!("No house-cold, dog-home, frost or heating-failure alerts from the forecast and observed evidence above. Nothing recorded.");
        return;
    }
    let mut sent = 0;
    for a in &alerts {
        println!("[{}] {} — {}", delivery_label(a.delivery), a.title, a.body);
        if a.delivery == AlertDelivery::SendNow {
            sent += 1;
        }
    }
    if sent > 0 {
        let path = alert_state_path();
        match std::fs::write(&path, next_state.to_settings()) {
            Ok(()) => println!(
                "Recorded {sent} sent alert(s) in {path} so the next check does not nag (one reminder per {:.0} h per condition). Phone push arrives with the native shells (slice 7b); until then this check is the alert.",
                profile.alerts.repeat_after_hours
            ),
            Err(e) => println!(
                "Could not record alert state in {path} ({e}) — the next check may repeat these alerts."
            ),
        }
    } else {
        println!("No new alerts sent (held or already alerted) — state unchanged.");
    }
}

// ------------------------------------------------- suggestions (12)
//
// Slice 12: supervisor suggestions — deterministic rules in bm-core
// over the advisory/alerts/learning/tariff/rooms evidence, bounded,
// logged, suggestion-only. No LLM, vendor, account, network or
// control path: a future LLM may only rephrase what the engine has
// already decided. `--suggestions` previews and records nothing;
// `--suggestions --record` appends the shown suggestions to the
// append-only log next to the settings (anti-nag); `--suggestions
// --log` views recent entries. The dashboard card previews only —
// viewing never consumes anti-nag state, as with alerts.

fn suggestion_log_path() -> String {
    if let Ok(p) = std::env::var("BUILDINGMANAGER_SUGGESTION_LOG") {
        return p;
    }
    observed_path_next_to_settings("buildingmanager-suggestion-log.txt")
}

/// Tolerant load: missing/corrupt log is an empty log (corrupt lines
/// counted by bm-core), never a reason to block the profile.
fn load_suggestion_log_from(path: &str) -> SuggestionLog {
    std::fs::read_to_string(path)
        .map(|text| SuggestionLog::from_text(&text))
        .unwrap_or_default()
}

fn load_suggestion_log() -> SuggestionLog {
    load_suggestion_log_from(&suggestion_log_path())
}

/// Append recorded entries to the log (creating it with its header).
/// Append-only: existing entries are never rewritten.
fn record_suggestion_entries_to(
    path: &str,
    entries: &[SuggestionLogEntry],
) -> Result<usize, String> {
    if entries.is_empty() {
        return Ok(0);
    }
    let needs_header = std::fs::metadata(path)
        .map(|m| m.len() == 0)
        .unwrap_or(true);
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| format!("could not open suggestion log {path} ({e})"))?;
    if needs_header {
        file.write_all(suggestion_log_header().as_bytes())
            .map_err(|e| format!("could not write suggestion log {path} ({e})"))?;
    }
    file.write_all(format_suggestion_log_entries(entries).as_bytes())
        .map_err(|e| format!("could not write suggestion log {path} ({e})"))?;
    Ok(entries.len())
}

fn fmt_epoch_hours(epoch_hours: f64) -> String {
    epoch_minutes_to_iso((epoch_hours * 60.0) as i64)
        .replace('T', " ")
        .replace("+00:00", " UTC")
}

/// Evaluate suggestions for a profile+forecast against a log. Gathers
/// the existing evidence: advisory outlook, firing alert kinds (so a
/// cold/frost alert suppresses the duplicate heat-start suggestion),
/// assumed-split room summaries, and the slice-11 per-room report
/// when an export sits next to the settings. Returns suggestions,
/// entries to append *only* on explicit record, and plain-English
/// notes about evidence that could not be loaded.
fn evaluate_suggestions_for(
    profile: &HouseProfile,
    forecast: &Forecast,
    learned: Option<&LearnedModel>,
    log: &SuggestionLog,
) -> (Vec<Suggestion>, Vec<SuggestionLogEntry>, Vec<String>) {
    let mut notes = Vec::new();
    let (model, learning) = match learned {
        Some(l) => (l.model, l.learning_state()),
        None => (
            ThermalModel::from_profile(profile),
            LearningState::prior_only(),
        ),
    };
    let outlook = advisory_outlook_with_learning(profile, &model, forecast, &learning);
    let (alerts, _next_state) = evaluate_profile_alerts(profile, forecast, learned, None);
    let firing: Vec<AlertKind> = alerts.iter().map(|a| a.kind).collect();
    let summaries = match run_rooms(profile, &model, learning.uncertainty_pct, forecast) {
        Ok(run) => run.summaries,
        Err(e) => {
            notes.push(format!(
                "Room evidence unavailable ({e}); whole-house suggestions still apply."
            ));
            Vec::new()
        }
    };
    let report = match load_room_series(None) {
        None => None,
        Some(Err(e)) => {
            notes.push(format!(
                "{e} Per-room suggestions cannot use it; other suggestions still apply."
            ));
            None
        }
        Some(Ok((_path, import))) => {
            match MultiRoomModel::from_room_shares_and_couplings(
                &model,
                &profile.rooms,
                &profile.room_couplings,
            ) {
                Ok(room_model) => Some(assess_room_series(
                    &import,
                    &room_model,
                    profile.heating.typical_output_watts(),
                )),
                Err(e) => {
                    notes.push(format!(
                        "Per-room evidence unavailable ({e}); other suggestions still apply."
                    ));
                    None
                }
            }
        }
    };
    let inputs = suggestion_inputs_from(
        profile,
        &outlook,
        learned,
        &firing,
        &summaries,
        report.as_ref(),
        now_epoch_hours(),
    );
    let (suggestions, entries) = evaluate_suggestions(&inputs, log);
    (suggestions, entries, notes)
}

fn suggestion_delivery_label(delivery: SuggestionDelivery) -> &'static str {
    match delivery {
        SuggestionDelivery::ShowNow => "SUGGESTION",
        SuggestionDelivery::HeldQuietHours => "held for quiet hours",
        SuggestionDelivery::AlreadySuggested => "already suggested (anti-nag)",
    }
}

/// `--suggestions [--record] [postcode]` / `--suggestions --log [n]`:
/// bounded supervisor suggestions from the existing evidence.
/// Preview by default (records nothing, anti-nag untouched);
/// `--record` appends shown suggestions to the log; `--log` views
/// recent log entries without fetching a forecast.
fn suggestions_cli(rest: &[String]) {
    let mut record = false;
    let mut log_count: Option<usize> = None;
    let mut postcode_arg: Option<&str> = None;
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--record" => {
                record = true;
                i += 1;
            }
            "--log" => {
                log_count = Some(
                    rest.get(i + 1)
                        .and_then(|s| s.parse::<usize>().ok())
                        .unwrap_or(10),
                );
                i += if rest
                    .get(i + 1)
                    .map(|s| s.parse::<usize>().is_ok())
                    .unwrap_or(false)
                {
                    2
                } else {
                    1
                };
            }
            s => {
                if postcode_arg.is_none() {
                    postcode_arg = Some(s);
                }
                i += 1;
            }
        }
    }
    let log_path = suggestion_log_path();
    if let Some(count) = log_count {
        let log = load_suggestion_log();
        println!("Suggestion log {log_path} (append-only; viewing records nothing).");
        if log.entries.is_empty() {
            println!("No suggestions recorded yet. Run buildingmanager --suggestions to preview, --suggestions --record to record what is shown.");
        }
        let now = now_epoch_hours();
        for entry in log.recent(count) {
            println!(
                "{} [{}] {} — evidence: {}{}",
                fmt_epoch_hours(entry.shown_epoch_hours),
                entry.id,
                entry.title,
                entry.evidence,
                if entry.is_expired(now) {
                    " (expired)"
                } else {
                    ""
                }
            );
        }
        if log.skipped_lines > 0 {
            println!(
                "Note: {} corrupt log line(s) skipped — the log never blocks the profile; delete the file to reset anti-nag.",
                log.skipped_lines
            );
        }
        println!("{SUGGESTION_BOUNDARY}");
        return;
    }
    let (profile, is_saved) = load_profile(postcode_arg);
    println!(
        "BuildingManager suggestions for {} ({}, advisory only)",
        profile.postcode,
        if is_saved {
            "your saved house"
        } else {
            "example house — run the wizard to set up yours"
        }
    );
    println!(
        "Deterministic rules over the advisory, alerts, learning, tariff and rooms evidence — no LLM or network decides these, and {SUGGESTION_BOUNDARY}"
    );
    let forecast = match fetch_forecast_with_coords(&profile.postcode) {
        Ok((forecast, (lat, lon))) => {
            println!("Weather location {lat:.3}, {lon:.3} (coordinates only sent to Open-Meteo).");
            forecast
        }
        Err(e) => {
            println!("Live forecast unavailable: {e}.");
            println!("Checking against synthetic weather instead — this is not a real forecast.\n");
            synthetic_forecast()
        }
    };
    println!("Forecast source: {}", forecast.source);
    let log = load_suggestion_log();
    if log.skipped_lines > 0 {
        println!(
            "Note: {} corrupt suggestion-log line(s) skipped in {log_path} — never fatal.",
            log.skipped_lines
        );
    }
    let learned = load_learned();
    let (suggestions, entries, notes) =
        evaluate_suggestions_for(&profile, &forecast, learned.as_ref(), &log);
    for note in &notes {
        println!("Note: {note}");
    }
    if suggestions.is_empty() {
        println!("No suggestions from the current evidence. Nothing recorded.");
        return;
    }
    for s in &suggestions {
        println!(
            "[{}] {} — {}",
            suggestion_delivery_label(s.delivery),
            s.title,
            s.body
        );
        println!(
            "  Evidence: {}. Uncertainty: {}. Valid until {}.",
            s.evidence,
            s.uncertainty_label,
            fmt_epoch_hours(s.expires_epoch_hours)
        );
    }
    if record {
        match record_suggestion_entries_to(&log_path, &entries) {
            Ok(0) => println!(
                "Record mode: no new suggestions to record (held or already suggested) — log unchanged."
            ),
            Ok(n) => println!(
                "Recorded {n} shown suggestion(s) in {log_path} (append-only) so they do not nag; held/already-suggested ones were not recorded. View with buildingmanager --suggestions --log."
            ),
            Err(e) => println!(
                "Could not record suggestions: {e}. They were shown above but anti-nag state was not updated, so they may repeat."
            ),
        }
    } else {
        println!(
            "Preview only — nothing recorded and anti-nag state untouched. Run buildingmanager --suggestions --record to append shown suggestions to {log_path}."
        );
    }
}

/// `--check-observed <file>`: validate a read-only observed export and
/// preview the heating-failure check on it. Records nothing (anti-nag
/// state untouched); `--alerts --observed <file>` is the recording
/// check. No forecast, account or network needed.
fn check_observed_cli(path: Option<&str>) {
    let Some(path) = path else {
        println!("Usage: buildingmanager --check-observed <observed.csv|observed.json>");
        println!(
            "Expected columns/fields: timestamp_utc,indoor_c,heating_on,fuel_kwh[,setpoint_c]"
        );
        println!("fuel_kwh = kWh in the interval ending at the timestamp (or fuel_kwh_30m / fuel_kwh_per_hour). Blank = unknown, never zero.");
        println!("No export handy? buildingmanager --sample-observed");
        return;
    };
    let load = load_observed(Some(path));
    print_observed_block(&load);
    let Some(Ok((_, _, evidence))) = &load else {
        return;
    };
    let (profile, _) = load_profile(None);
    let learning = load_learned()
        .map(|l| l.learning_state())
        .unwrap_or_else(LearningState::prior_only);
    let mut inputs = AlertInputs {
        now_hour_of_day: uk_local_hour_of_day(now_epoch_hours()),
        now_epoch_hours: now_epoch_hours(),
        predicted_min_indoor_c: None,
        predicted_min_when: String::new(),
        predicted_occupied_min_c: None,
        predicted_occupied_when: String::new(),
        outside_min_c: None,
        dog_home: false,
        advisory_start: None,
        observed_indoor_c: None,
        indoor_trend_c_per_hour: None,
        recent_fuel_kwh_per_hour: None,
        heating_expected_on: false,
        uncertainty_pct: learning.uncertainty_pct,
        uncertainty_label: learning.label,
    };
    apply_observed_evidence(&mut inputs, evidence);
    // Preview against a fresh state: looking never consumes an alert.
    let (alerts, _) = evaluate_alerts(&profile.alerts, &inputs, &AlertState::default());
    if alerts.is_empty() {
        if evidence.sufficient_for_failure_check() {
            println!("Heating-failure check: evidence is fresh and complete, and the signature is not present (fuel flowing, temperature holding, or heating not expected on) — no prompt. This is a check, not a guarantee the heating is healthy.");
        } else {
            println!("Heating-failure check: not enough fresh evidence above, so no prompt and no claim either way.");
        }
    }
    for a in &alerts {
        println!("[{}] {} — {}", delivery_label(a.delivery), a.title, a.body);
    }
    println!("Preview only — nothing recorded. Run buildingmanager --alerts --observed {path} for the recording check (anti-nag, quiet hours; frost/heating-failure break through). Advisory only; nothing is switched.");
}

fn sample_observed_cli(path: Option<&str>) {
    let path = path.unwrap_or("buildingmanager-sample-observed.csv");
    let now_minutes = (now_epoch_hours() * 60.0) as i64;
    let text = if path.to_ascii_lowercase().ends_with(".json") {
        synthetic_observed_json(now_minutes)
    } else {
        synthetic_observed_csv(now_minutes)
    };
    match std::fs::write(path, text) {
        Ok(()) => println!(
            "Wrote synthetic observed export to {path}: thermostat calling for heat for 3 h ending now, indoors falling 17.0 to 15.2 °C, near-zero fuel — the heating-failure prompt-to-check signature. It is not a real house.\nTry it: buildingmanager --check-observed {path}"
        ),
        Err(e) => println!("Could not write {path} ({e})."),
    }
}

/// Load a per-room temperature export (slice 11): an explicit path
/// always, else `BUILDINGMANAGER_ROOMS_TEMP`, else
/// `buildingmanager-rooms-temp.csv` / `.json` next to the settings if
/// present (drop a sensor export there and the dashboard rooms card
/// checks the assumed split against it). Read-only; the file stays
/// where the user put it and nothing is copied or uploaded.
type RoomSeriesLoad = Option<Result<(String, RoomSeriesImport), String>>;

fn load_room_series(explicit: Option<&str>) -> RoomSeriesLoad {
    let path = match explicit {
        Some(p) => p.to_string(),
        None => {
            if let Ok(p) = std::env::var("BUILDINGMANAGER_ROOMS_TEMP") {
                p
            } else if std::path::Path::new(&observed_path_next_to_settings(
                "buildingmanager-rooms-temp.csv",
            ))
            .exists()
            {
                observed_path_next_to_settings("buildingmanager-rooms-temp.csv")
            } else if std::path::Path::new(&observed_path_next_to_settings(
                "buildingmanager-rooms-temp.json",
            ))
            .exists()
            {
                observed_path_next_to_settings("buildingmanager-rooms-temp.json")
            } else {
                return None;
            }
        }
    };
    Some(match std::fs::read_to_string(&path) {
        Ok(text) => parse_room_series(&text)
            .map(|import| (path.clone(), import))
            .map_err(|e| format!("Per-room file {path}: {e}")),
        Err(e) => Err(format!("Could not read per-room file {path} ({e}).")),
    })
}

/// Assess a loaded per-room import against the profile's assumed
/// room split of the whole-house model (fitted if learned, else
/// prior). Returns plain-English lines; nothing is applied or saved.
fn room_series_report_lines(
    profile: &HouseProfile,
    whole: &ThermalModel,
    import: &RoomSeriesImport,
) -> Result<Vec<String>, String> {
    let model = MultiRoomModel::from_room_shares_and_couplings(
        whole,
        &profile.rooms,
        &profile.room_couplings,
    )?;
    let report = assess_room_series(import, &model, profile.heating.typical_output_watts());
    Ok(report.summary_lines())
}

/// `--check-rooms <file>`: validate a per-room temperature export
/// (slice 11) and report coverage, residuals against the assumed
/// room split, and — only where the gates are met — a bounded
/// equivalent-gain correction per room, a joint radiator/house-share
/// fit (slice 13) and internal-wall coupling fitted jointly with it
/// (slice 14). Records nothing, applies nothing; the whole-house
/// model remains the default for advice and alerts. No account,
/// network or hardware needed.
fn check_rooms_cli(path: Option<&str>) {
    let Some(path) = path else {
        println!("Usage: buildingmanager --check-rooms <rooms-temp.csv|rooms-temp.json>");
        println!(
            "Expected columns/fields: timestamp_utc,room,temp_c[,t_out_c,heating_w] (heating_on instead of heating_w also works)"
        );
        println!("One row per reading, any cadence; blank temp_c = gap, never zero. Without t_out_c/heating context, coverage is reported but no correction can be fitted.");
        println!("No export handy? buildingmanager --sample-rooms-temp");
        return;
    };
    let load = load_room_series(Some(path));
    let Some(result) = &load else {
        return;
    };
    let (path, import) = match result {
        Ok(pair) => pair,
        Err(e) => {
            println!("{e}");
            return;
        }
    };
    let (profile, is_saved) = load_profile(None);
    let learned = load_learned();
    let (whole, learning) = match &learned {
        Some(l) => (l.model, l.learning_state()),
        None => (
            ThermalModel::from_profile(&profile),
            LearningState::prior_only(),
        ),
    };
    println!(
        "Per-room temperature check ({}) against the {} assumed room split of the whole-house model (heat loss {:.0} W/K, {}).",
        if is_saved {
            "your saved house"
        } else {
            "example house — run the wizard to set up yours"
        },
        if profile.rooms == sample_room_shares() {
            "sample-house"
        } else {
            "edited"
        },
        whole.ua_w_per_k,
        learning.label
    );
    if learned.is_none() {
        println!("Note: no fitted whole-house model yet (prior only), so any correction also absorbs whole-house error — fit meter data first (--import-csv, or --sample-csv + --sample-room-csv to try the synthetic path) for corrections that mean room differences.");
    }
    println!(
        "File {path} ({}): {}.",
        import.source_format,
        import.summary_line()
    );
    for w in &import.warnings {
        println!("Warning: {w}");
    }
    match room_series_report_lines(&profile, &whole, import) {
        Ok(lines) => {
            for line in lines {
                println!("{line}");
            }
        }
        Err(e) => println!("Room model refused: {e}"),
    }
    println!("Check only — nothing recorded, nothing applied, nothing switched. Assumed splits and coupling stay assumptions until measured series like this earn a correction, and even then you decide whether to type the suggested gains, room split or coupling into the dashboard.");
}

/// `--sample-rooms-temp [file] [days]`: write the synthetic per-room
/// export with known truth (Kitchen gains +300 W vs assumed, Bedroom
/// 1 −150 W; `.json` for JSON), so `--check-rooms` can be tried with
/// no sensors. Default 14 days — long enough to pass the fit gates;
/// try 2 days to see the honest refusal.
fn sample_rooms_temp_cli(path: Option<&str>, days: Option<&str>) {
    let path = path.unwrap_or("buildingmanager-sample-rooms-temp.csv");
    let days: usize = days
        .and_then(|d| d.parse().ok())
        .unwrap_or(14)
        .clamp(1, 366);
    let text = if path.to_ascii_lowercase().ends_with(".json") {
        synthetic_room_series_json(days)
    } else {
        synthetic_room_series_csv(days)
    };
    match std::fs::write(path, text) {
        Ok(()) => println!(
            "Wrote synthetic per-room export to {path}: {days} days half-hourly, front room/kitchen/two bedrooms, with outside/heating context. Known truth: Kitchen gains +300 W vs the assumed split, Bedroom 1 −150 W. It is not a real house.\nTry it: buildingmanager --check-rooms {path} (closest to the known truth once a whole-house model is fitted — e.g. --sample-csv + --sample-room-csv, then --import-csv, first; on a prior-only model the corrections also absorb whole-house error and say so)"
        ),
        Err(e) => println!("Could not write {path} ({e})."),
    }
}

/// `--sample-room-shares [file] [days]`: write the slice-13 synthetic
/// per-room export whose truth is a different room split (house
/// 28/30/24/18%, radiator 30/28/26/16%, gains 100/250/20/80 W vs the
/// assumed 34/22/22/22%, 38/18/22/22%, 60/120/20/20 W), heating
/// varied in blocks so the joint share fit is identifiable. Default
/// 14 days; try 2 days to see the honest refusal.
fn sample_room_shares_cli(path: Option<&str>, days: Option<&str>) {
    let path = path.unwrap_or("buildingmanager-sample-room-shares.csv");
    let days: usize = days
        .and_then(|d| d.parse().ok())
        .unwrap_or(14)
        .clamp(1, 366);
    let text = if path.to_ascii_lowercase().ends_with(".json") {
        synthetic_room_share_series_json(days)
    } else {
        synthetic_room_share_series_csv(days)
    };
    match std::fs::write(path, text) {
        Ok(()) => println!(
            "Wrote synthetic per-room share export to {path}: {days} days half-hourly, front room/kitchen/two bedrooms, with outside/heating context. Known truth: house shares 28/30/24/18%, radiator shares 30/28/26/16%, gains 100/250/20/80 W, vs assumed 34/22/22/22%, 38/18/22/22%, 60/120/20/20 W. Heating is varied in blocks so the shares are identifiable — a real series with near-constant heating is refused instead. It is not a real house.\nTry it: buildingmanager --check-rooms {path} (closest to the known truth once a whole-house model is fitted — e.g. --sample-csv + --sample-room-csv, then --import-csv, first; on a prior-only model the fit also absorbs whole-house error and says so)"
        ),
        Err(e) => println!("Could not write {path} ({e})."),
    }
}

/// `--sample-room-couplings [file] [days]`: write the slice-14
/// synthetic per-room export whose truth is different internal-wall
/// coupling (front–kitchen 10, front–bedroom 1 65, front–bedroom 2
/// 5, kitchen–bedroom 1 55, kitchen–bedroom 2 40, bedroom 1–bedroom
/// 2 5 W/K vs assumed 80/40/40/20/20/30 W/K), with a split that
/// drives rooms apart and heating varied in long blocks so coupling
/// is identifiable. Default 28 days (coupling needs richer, longer
/// evidence than shares); try 2 days to see the refusal.
fn sample_room_couplings_cli(path: Option<&str>, days: Option<&str>) {
    let path = path.unwrap_or("buildingmanager-sample-room-couplings.csv");
    let days: usize = days
        .and_then(|d| d.parse().ok())
        .unwrap_or(28)
        .clamp(1, 366);
    let text = if path.to_ascii_lowercase().ends_with(".json") {
        synthetic_room_coupling_series_json(days)
    } else {
        synthetic_room_coupling_series_csv(days)
    };
    match std::fs::write(path, text) {
        Ok(()) => println!(
            "Wrote synthetic per-room coupling export to {path}: {days} days half-hourly, front room/kitchen/two bedrooms, with outside/heating context. Known truth: coupling front–kitchen 10, front–bedroom 1 65, front–bedroom 2 5, kitchen–bedroom 1 55, kitchen–bedroom 2 40, bedroom 1–bedroom 2 5 W/K, vs assumed 80/40/40/20/20/30 W/K, with house shares 32/24/23/21%, radiator shares 48/18/18/16%, gains 150/150/0/0 W. Rooms are driven apart and heating varied in 72-hour blocks so coupling is identifiable over about four weeks — a real series whose rooms stay at near-equal temperatures is refused instead. It is not a real house.\nTry it: buildingmanager --check-rooms {path} (closest to the known truth once a whole-house model is fitted — e.g. --sample-csv + --sample-room-csv, then --import-csv, first; on a prior-only model the fit also absorbs whole-house error and says so)"
        ),
        Err(e) => println!("Could not write {path} ({e})."),
    }
}

/// `--rooms` (slices 9a/9b/10): multi-room view of the house — the
/// profile's assumed room split (sample house until the assumptions
/// are edited on the dashboard) of the whole-house model (fitted if a learned
/// model exists, else the wizard prior), over a synthetic-weather
/// week on the dumb timer.
/// Advisory only; room setpoints are reporting references, nothing is
/// switched, and per-room figures carry the whole-house uncertainty
/// because no per-room data have been measured.
fn rooms_cli() {
    let (profile, is_saved) = load_profile(None);
    let learned = load_learned();
    let (model, learning) = match &learned {
        Some(l) => (l.model, l.learning_state()),
        None => (
            ThermalModel::from_profile(&profile),
            LearningState::prior_only(),
        ),
    };
    println!(
        "Multi-room view ({}) — synthetic weather week, dumb timer 06:00–09:00 / 15:30–22:30.",
        if is_saved {
            "your saved house"
        } else {
            "example house — run the wizard to set up yours"
        }
    );
    print!(
        "{}",
        rooms_demo_text(&profile, &model, learning.uncertainty_pct, &learning.label)
    );
}

/// One multi-room run over a forecast week, shared by `--rooms`
/// (synthetic weather) and the dashboard rooms card (slice 9b, live
/// forecast with labelled synthetic fallback). The room split is the
/// profile's assumed shares, gains, reporting setpoints and
/// internal-wall coupling (sample house until edited on the
/// dashboard, slice 10); the thermostat sits in the first room on the dumb
/// timer, and the end-temperature range re-runs that thermostat at
/// ±whole-house-uncertainty heat loss — a real thermostat throttles,
/// so holding heat input fixed at the bounds would overstate the
/// spread.
struct RoomsRun {
    summaries: Vec<RoomSummary>,
    /// End temperatures at (1 + u) heat loss: the colder end.
    end_cold_c: Vec<f64>,
    /// End temperatures at (1 - u) heat loss: the warmer end.
    end_warm_c: Vec<f64>,
    heating_kwh: f64,
}

fn run_rooms(
    profile: &HouseProfile,
    whole: &ThermalModel,
    uncertainty_pct: f64,
    forecast: &Forecast,
) -> Result<RoomsRun, String> {
    let model = MultiRoomModel::from_room_shares_and_couplings(
        whole,
        &profile.rooms,
        &profile.room_couplings,
    )?;
    // Reporting setpoints are the profile's assumed per-room values
    // (editable since slice 10), including the thermostat room's —
    // no silent override with the comfort temperature, so what the
    // user edited is what "hours below setpoint" is measured against.
    // They report; they never drive the heating.
    let outdoor: Vec<f64> = forecast.hourly.iter().map(|h| h.temp_c).collect();
    let initial = vec![profile.night_setback_c; model.rooms.len()];
    let run = |variant: &MultiRoomModel| -> Result<MultiRoomSimulation, String> {
        let mut heating_w = Vec::with_capacity(outdoor.len());
        let mut temps = initial.clone();
        for (h, t_out) in forecast.hourly.iter().zip(&outdoor) {
            let target = if dumb_timer_heating_expected(h.hour_of_day()) {
                profile.comfort_c
            } else {
                profile.night_setback_c
            };
            let front = temps[0];
            let q = if front > target + 0.1 {
                0.0
            } else {
                (variant.total_ua_w_per_k() * (target - t_out)
                    + whole.c_j_per_k * (target - front).max(0.0) / 3600.0)
                    .clamp(0.0, profile.heating.typical_output_watts())
            };
            heating_w.push(q);
            temps = variant.step(&temps, *t_out, q, 1.0)?;
        }
        variant.simulate(&initial, &outdoor, &heating_w, 1.0)
    };
    let sim = run(&model)?;
    let u = (uncertainty_pct / 100.0).clamp(0.0, 0.95);
    let end_at = |factor: f64| -> Vec<f64> {
        run(&model.with_ua_scale(factor))
            .map(|s| s.temps_c.last().cloned().unwrap_or_default())
            .unwrap_or_default()
    };
    Ok(RoomsRun {
        summaries: model.summarise(&sim, profile.alerts.frost_threshold_c),
        end_cold_c: end_at(1.0 + u),
        end_warm_c: end_at(1.0 - u),
        heating_kwh: sim.heating_kwh,
    })
}

/// Plain-English list of the assumed internal-wall couplings, shared
/// by `--rooms` and the dashboard card: "Front room–Kitchen 80 W/K;
/// ...", or an explicit none. Assumed, not measured — the wording
/// around it says so.
fn coupling_detail_text(profile: &HouseProfile) -> String {
    if profile.room_couplings.is_empty() {
        return "none assumed between any rooms (0 W/K everywhere)".to_string();
    }
    profile
        .room_couplings
        .iter()
        .map(|c| {
            format!(
                "{}–{} {:.0} W/K",
                profile.rooms[c.a].name, profile.rooms[c.b].name, c.conductance_w_per_k
            )
        })
        .collect::<Vec<_>>()
        .join("; ")
}

fn rooms_demo_text(
    profile: &HouseProfile,
    whole: &ThermalModel,
    uncertainty_pct: f64,
    uncertainty_label: &str,
) -> String {
    let run = match run_rooms(profile, whole, uncertainty_pct, &synthetic_forecast()) {
        Ok(r) => r,
        Err(e) => return format!("Multi-room simulation refused: {e}\n"),
    };
    let mut out = format!(
        "Whole-house model split into rooms (heat loss {:.0} W/K, thermal mass {:.0} MJ/K):\n",
        whole.ua_w_per_k,
        whole.c_j_per_k / 1.0e6
    );
    out.push_str(&format!(
        "{:<12} {:>7} {:>7} {:>7} {:>16} {:>14} {}\n",
        "room", "min °C", "max °C", "end °C", "end range °C", "h below setpt", ""
    ));
    for (i, s) in run.summaries.iter().enumerate() {
        out.push_str(&format!(
            "{:<12} {:>7.1} {:>7.1} {:>7.1} {:>7.1}–{:<8.1} {:>14} {}\n",
            s.name,
            s.min_c,
            s.max_c,
            s.final_c,
            run.end_cold_c.get(i).copied().unwrap_or(f64::NAN),
            run.end_warm_c.get(i).copied().unwrap_or(f64::NAN),
            s.hours_below_setpoint
                .map(|h| format!("{h:.0}"))
                .unwrap_or_else(|| "—".to_string()),
            if s.frost_risk {
                format!(
                    "FROST RISK (at/below {:.0} °C for {:.0} h)",
                    profile.alerts.frost_threshold_c, s.hours_at_or_below_frost_c
                )
            } else {
                String::new()
            }
        ));
    }
    let shares: Vec<String> = profile
        .rooms
        .iter()
        .map(|r| {
            format!(
                "{} {:.0}% of house / {:.0}% of radiators",
                r.name,
                r.house_share * 100.0,
                r.heating_share * 100.0
            )
        })
        .collect();
    out.push_str(&format!("Assumed shares: {}.\n", shares.join("; ")));
    let gains: Vec<String> = profile
        .rooms
        .iter()
        .map(|r| {
            format!(
                "{} {:.0} W{}",
                r.name,
                r.internal_gain_w,
                r.setpoint_c
                    .map(|sp| format!(", reporting setpoint {sp:.1} °C"))
                    .unwrap_or_default()
            )
        })
        .collect();
    out.push_str(&format!(
        "Assumed internal gains and reporting setpoints: {}.\n",
        gains.join("; ")
    ));
    out.push_str(&format!(
        "Assumed internal-wall coupling: {}.\n",
        coupling_detail_text(profile)
    ));
    out.push_str(&format!(
        "Heat delivered over the week: {:.0} kWh of heat (~{:.0} kWh of {} at assumed efficiency). Estimate.\n",
        run.heating_kwh,
        run.heating_kwh / profile.heating.efficiency(),
        profile.heating.fuel_name()
    ));
    out.push_str(&format!(
        "Uncertainty: {uncertainty_label}; end range re-runs the front-room thermostat with whole-house heat loss ±{uncertainty_pct:.0}%.\n"
    ));
    out.push_str(
        "Room shares, radiator shares, internal gains, reporting setpoints and internal-wall \
         coupling are assumed, not measured — fitting rooms separately needs per-room \
         temperature series (--check-rooms <file> checks them: equivalent-gain correction, and a joint radiator/house-share fit with internal-wall coupling fitted jointly only where identifiability gates are met; --sample-rooms-temp / --sample-room-shares / --sample-room-couplings write synthetic known-truth data). Edit them in the native GUI settings; they are saved in the \
         settings file. The whole-house model remains the default for advice and alerts. \
         Advisory only: nothing is switched.\n",
    );
    out
}

/// `--sample-rooms [file]`: write the sample multi-room scenario JSON
/// (assumed split of the current whole-house model) to inspect/edit.
fn sample_rooms_cli(path: Option<&str>) {
    let path = path.unwrap_or("buildingmanager-sample-rooms.json");
    let (profile, _) = load_profile(None);
    let model = match load_learned() {
        Some(l) => l.model,
        None => ThermalModel::from_profile(&profile),
    };
    match std::fs::write(path, sample_multi_room_scenario_json(&model)) {
        Ok(()) => println!(
            "Wrote sample multi-room scenario to {path}: front room, kitchen, two bedrooms as an assumed split of the whole-house model (not measured per room). Descriptive example — nothing parses it back yet.\nSee the simulation: buildingmanager --rooms"
        ),
        Err(e) => println!("Could not write {path} ({e})."),
    }
}

fn print_outlook(profile: &HouseProfile, forecast: &Forecast) {
    let learned = load_learned();
    print_outlook_with(profile, forecast, learned.as_ref());
}

fn print_outlook_with(profile: &HouseProfile, forecast: &Forecast, learned: Option<&LearnedModel>) {
    let (model, learning) = match learned {
        Some(l) => (l.model, l.learning_state()),
        None => (
            ThermalModel::from_profile(profile),
            LearningState::prior_only(),
        ),
    };
    if let Some(l) = learned {
        println!(
            "House model: fitted heat loss {:.0} W/K (interval {:.0}–{:.0}), {} — from {} ({:.0} days).",
            l.model.ua_w_per_k, l.ua_interval_5pct.0, l.ua_interval_5pct.1, l.status, l.source, l.span_days
        );
    }
    let outlook = advisory_outlook_with_learning(profile, &model, forecast, &learning);
    println!("Forecast source: {}", forecast.source);
    println!(
        "{:<12} {:>12} {:>14} {:>14} {:>18} {:>18}",
        "date", "outside °C", "heat from", "heat from", "indoors 07:00", "indoors 16:00"
    );
    println!(
        "{:<12} {:>12} {:>14} {:>14} {:>18} {:>18}",
        "", "min–max", "(morning)", "(evening)", "advisory/timer", "advisory/timer"
    );
    for d in &outlook.days {
        println!(
            "{:<12} {:>5.1}–{:<6.1} {:>14} {:>14} {:>8.1}/{:<8.1} {:>8.1}/{:<8.1}",
            d.date,
            d.outside_min_c,
            d.outside_max_c,
            d.morning_start.as_deref().unwrap_or("no pre-heat"),
            d.evening_start.as_deref().unwrap_or("no pre-heat"),
            d.indoor_at_wake_c,
            d.dumb_indoor_at_wake_c,
            d.indoor_at_home_c,
            d.dumb_indoor_at_home_c,
        );
    }
    println!(
        "\n{}-day estimate: advisory {:.0} kWh, £{:.2} total (unit £{:.2} at effective {:.1}p/kWh + standing £{:.2}) vs dumb timer {:.0} kWh, £{:.2} total (unit £{:.2} at effective {:.1}p/kWh + standing £{:.2}).",
        outlook.days.len(),
        outlook.advisory_fuel_kwh,
        outlook.advisory_cost_gbp,
        outlook.advisory_unit_cost_gbp,
        outlook.advisory_effective_p_per_kwh,
        outlook.standing_charge_gbp,
        outlook.dumb_fuel_kwh,
        outlook.dumb_cost_gbp,
        outlook.dumb_unit_cost_gbp,
        outlook.dumb_effective_p_per_kwh,
        outlook.standing_charge_gbp,
    );
    println!(
        "Advisory vs timer: {:+.1}% fuel, £{:+.2} over {} days (positive £ = advisory cheaper; standing charge is the same either way). Tariff: {}",
        -outlook.saving_pct,
        outlook.saving_gbp,
        outlook.days.len(),
        outlook.tariff_description,
    );
    println!("Uncertainty: {}.", outlook.uncertainty_label);
    for note in &outlook.notes {
        println!("Note: {note}");
    }
    for assumption in &outlook.assumptions {
        println!("• {assumption}");
    }
    print_alerts_preview(profile, forecast, learned, &load_observed(None));
}

fn forecast_cli(postcode_arg: Option<&str>) {
    let (profile, is_saved) = load_profile(postcode_arg);
    println!(
        "BuildingManager forecast for {} ({}, advisory only)",
        profile.postcode,
        if is_saved {
            "your saved house"
        } else {
            "example house — run the wizard to set up yours"
        }
    );
    match fetch_forecast_with_coords(&profile.postcode) {
        Ok((forecast, (lat, lon))) => {
            println!("Weather location {lat:.3}, {lon:.3} (coordinates only sent to Open-Meteo).");
            print_outlook(&profile, &forecast);
        }
        Err(e) => {
            println!("Live forecast unavailable: {e}.");
            println!("Showing synthetic weather instead — this is not a real forecast.\n");
            print_outlook(&profile, &synthetic_forecast());
        }
    }
}

// ---------------------------------------------------------- learning loop

/// Import a half-hourly meter CSV (Bright merged shape), fit UA/C, save
/// the learned model, and show the 7-day advisory it now feeds. The CSV
/// itself is never copied or uploaded — it stays where the user put it,
/// and only fitted parameters are saved.
fn import_csv_cli(path: Option<&str>, room_path: Option<&str>) {
    let Some(path) = path else {
        println!("Usage: buildingmanager --import-csv <path-to-bright-merged.csv> [room-temp.csv]");
        println!("Expected columns: timestamp_utc,gas_kwh_30m,elec_kwh_30m,t_out_c");
        println!("Optional room-temperature log: timestamp_utc,room_temp_c (any cadence; gaps stay unknown).");
        println!("No Bright export handy? buildingmanager --sample-csv sample.csv");
        println!("Synthetic room log to match: buildingmanager --sample-room-csv room.csv");
        return;
    };
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) => {
            println!("Could not read {path} ({e}).");
            return;
        }
    };
    let room_text = match room_path {
        Some(rp) => match std::fs::read_to_string(rp) {
            Ok(t) => Some(t),
            Err(e) => {
                println!("Could not read room-temperature log {rp} ({e}).");
                return;
            }
        },
        None => None,
    };
    let (profile, is_saved) = load_profile(None);
    match import_and_fit(&profile, &text, path, room_text.as_deref()) {
        Ok((import, report, learned)) => {
            println!(
                "Imported {path} for {} ({}).",
                profile.postcode,
                if is_saved {
                    "your saved house"
                } else {
                    "example house — run the wizard to set up yours"
                }
            );
            print_import_summary(&import);
            for line in report.report_lines() {
                println!("• {line}");
            }
            println!("\nDaily {}: actual vs model (kWh)", report.fuel_name);
            for (date, actual, model) in &report.daily {
                println!("  {date}: {actual:.2} vs {model:.2}");
            }
            match save_learned(&learned) {
                Ok(saved) => println!(
                    "\nLearned model saved to {saved} (fitted parameters only, no meter readings). \
                     The forecast and dashboard now use it."
                ),
                Err(e) => println!("\n{e} — the fit above still applies to this run."),
            }
            println!("\nYour next 7 days with the fitted house (advisory only):");
            match fetch_forecast_with_coords(&profile.postcode) {
                Ok((forecast, _)) => print_outlook_with(&profile, &forecast, Some(&learned)),
                Err(e) => {
                    println!("Live forecast unavailable: {e}. Synthetic weather meanwhile — not a real forecast.\n");
                    print_outlook_with(&profile, &synthetic_forecast(), Some(&learned));
                }
            }
        }
        Err(e) => println!("Import failed: {e}"),
    }
}

fn print_import_summary(import: &MeterImport) {
    println!(
        "Rows: {} in file, {} parsed, {} blank-fuel (not reported yet, not zero), {} duplicates merged, {} skipped as corrupt.",
        import.total_rows,
        import.rows.len(),
        import.blank_fuel_rows,
        import.duplicate_rows,
        import.skipped_rows
    );
    for w in &import.warnings {
        println!("Warning: {w}");
    }
}

fn import_and_fit(
    profile: &HouseProfile,
    text: &str,
    source: &str,
    room_text: Option<&str>,
) -> Result<(MeterImport, FitReport, LearnedModel), String> {
    let mut import = parse_meter_csv(text)?;
    if let Some(room_text) = room_text {
        let room = parse_room_temp_csv(room_text)?;
        let merge = merge_room_temps(&mut import, &room);
        import.warnings.push(format!(
            "room-temperature log: {} readings ({} blank, {} duplicates, {} skipped),              covering {:.0}% of meter half-hours ({} of {}), {} readings outside the meter span; gaps not interpolated",
            room.points.len(), room.blank_rows, room.duplicate_rows, room.skipped_rows,
            merge.coverage_pct, merge.matched_rows, merge.total_rows, merge.unmatched_points
        ));
        import.warnings.extend(room.warnings.iter().cloned());
    }
    let report = fit_meter_data(profile, &import)?;
    let learned = LearnedModel::from_fit(&report, source);
    Ok((import, report, learned))
}

fn sample_csv_cli(path: Option<&str>) {
    let path = path.unwrap_or("buildingmanager-sample.csv");
    match std::fs::write(path, synthetic_meter_csv(21)) {
        Ok(()) => println!(
            "Wrote synthetic sample meter data to {path}: 21 days, half-hourly, \
             Bright merged shape, from a known house (heat loss {:.0} W/K, \
             thermal mass {:.0} MJ/K). It is not a real house.\n\
             Try the learning loop: buildingmanager --import-csv {path}",
            SYNTHETIC_METER_UA_W_PER_K, SYNTHETIC_METER_C_MJ_PER_K
        ),
        Err(e) => println!("Could not write {path} ({e})."),
    }
}

fn sample_room_csv_cli(path: Option<&str>) {
    let path = path.unwrap_or("buildingmanager-sample-room.csv");
    match std::fs::write(path, synthetic_room_temp_csv(21)) {
        Ok(()) => println!(
            "Wrote synthetic room-temperature log to {path}: 21 days, half-hourly,              timestamp_utc,room_temp_c, for the same known house as --sample-csv.              It is not a real house.\n\
             Try both together: buildingmanager --import-csv <sample.csv> {path}"
        ),
        Err(e) => println!("Could not write {path} ({e})."),
    }
}

// ------------------------------------------------------------------- demo

fn demo() {
    let profile = example_profile();
    let model = ThermalModel::from_profile(&profile);
    println!(
        "Demo (synthetic weather, advisory only) — {}",
        profile.postcode
    );
    for line in profile.review_lines() {
        println!("• {line}");
    }
    // Out 09:00–17:00, dog home, heating off; what pre-heat is needed?
    let mut t_in = 20.5;
    for h in 9..17 {
        let (t_out, _, _) = synthetic_weather(h as f64);
        t_in = model.step(t_in, t_out, 0.0, 1.0);
    }
    let (t_out, wind, _) = synthetic_weather(17.0);
    println!(
        "\nOut all day (dog home), outside {t_out:.1} °C, wind {wind:.0} mph: house drifts to {t_in:.1} °C by 17:00 with heating off."
    );
    match model.preheat_hours(
        t_in,
        profile.comfort_c,
        t_out,
        profile.heating.typical_output_watts(),
    ) {
        Some(h) => println!(
            "Advisory: start heating {:.0} minutes before home to be back at {:.1} °C.",
            h * 60.0,
            profile.comfort_c
        ),
        None => println!(
            "Advisory: boiler cannot reach comfort from there — shallower setback advised."
        ),
    }
    println!("\n7-day advisory outlook vs dumb timer (synthetic weather):");
    print_outlook(&profile, &synthetic_forecast());
}

// ------------------------------------------------------- Bright onboarding
//
// Slice 4: connect the user's own Bright account at onboarding. The
// login is stored only in a local file next to the settings (owner-only
// permissions on Unix), sent only to the Glowmarkt API over HTTPS via
// system curl with the secret in curl's stdin config — never in argv
// (visible in process lists), never logged. CSV import remains the
// no-account fallback everywhere Bright is offered.

/// Read a password from the terminal, echo off on Unix (stty), plain on
/// Windows with a warning. Never stored anywhere except the local file.
fn ask_password(prompt: &str) -> String {
    #[cfg(unix)]
    {
        let _ = Command::new("stty").arg("-echo").status();
        print!("{prompt}: ");
        std::io::stdout().flush().ok();
        let mut line = String::new();
        let _ = std::io::stdin().lock().read_line(&mut line);
        let _ = Command::new("stty").arg("echo").status();
        println!();
        line.trim().to_string()
    }
    #[cfg(not(unix))]
    {
        println!("(typing will be visible on this platform — mind who can see the screen)");
        ask(prompt, "")
    }
}

/// Onboarding Bright step (also `--bright-setup`): offer the connection,
/// store the login locally only, optionally fetch + fit straight away.
/// Skipping is always fine — CSV import is the fallback.
fn bright_onboarding(profile: &HouseProfile, offer_fetch: bool) {
    println!("\n— Smart meter (optional) —");
    println!("{}", WizardStep::SmartMeter.help());
    let choice = ask_choice(
        "Connect Bright now?",
        &[
            ("Yes — enter my Bright login", 1),
            ("Skip — I'll import a CSV later", 0),
        ],
        1,
    );
    if choice == 0 {
        println!("Skipped. Import half-hourly CSV any time: buildingmanager --import-csv <file>");
        return;
    }
    let username = ask("Bright username (email)", "");
    if username.is_empty() {
        println!("No username entered — skipped. CSV import still works.");
        return;
    }
    let password = ask_password("Bright password");
    if password.is_empty() {
        println!("No password entered — skipped. CSV import still works.");
        return;
    }
    let creds = BrightCredentials { username, password };
    match save_bright(&creds) {
        Ok(path) => {
            println!(
            "Bright login saved only on this device ({path}{}). Delete that file to disconnect.",
            if cfg!(unix) { ", owner-only permissions" } else { "" }
        )
        }
        Err(e) => {
            println!("{e}. Not saved — CSV import still works.");
            return;
        }
    }
    if offer_fetch {
        bright_fetch_cli(profile, 21);
    }
}

fn bright_fetch_cli(profile: &HouseProfile, days: i64) {
    let Some(creds) = load_bright() else {
        println!("No Bright login saved yet. Run: buildingmanager --bright-setup");
        println!("Or import a CSV instead: buildingmanager --import-csv <file>");
        return;
    };
    println!(
        "Fetching the last {days} days from Bright for {} (advisory only)…",
        profile.postcode
    );
    match bright_fetch_and_fit(profile, &creds, days) {
        Ok(BrightOutcome { import, report, learned, .. }) => {
            print_import_summary(&import);
            for line in report.report_lines() {
                println!("• {line}");
            }
            match save_learned(&learned) {
                Ok(saved) => println!(
                    "\nLearned model saved to {saved} (fitted parameters only, no meter readings)."
                ),
                Err(e) => println!("\n{e}"),
            }
            println!("\nYour next 7 days with the fitted house (advisory only):");
            match fetch_forecast_with_coords(&profile.postcode) {
                Ok((forecast, _)) => print_outlook_with(profile, &forecast, Some(&learned)),
                Err(e) => {
                    println!("Live forecast unavailable: {e}. Synthetic weather meanwhile — not a real forecast.\n");
                    print_outlook_with(profile, &synthetic_forecast(), Some(&learned));
                }
            }
        }
        Err(e) => println!("Bright fetch failed: {e}"),
    }
}

#[cfg(test)]
mod observed_tests {
    use super::*;

    #[test]
    fn load_observed_explicit_file_and_missing_file() {
        let dir = std::env::temp_dir().join(format!("bm-observed-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("observed.csv");
        let now_minutes = (now_epoch_hours() * 60.0) as i64;
        std::fs::write(&path, synthetic_observed_csv(now_minutes)).unwrap();
        match load_observed(Some(path.to_str().unwrap())) {
            Some(Ok((loaded_path, import, evidence))) => {
                assert_eq!(loaded_path, path.to_str().unwrap());
                assert_eq!(import.points.len(), 7);
                assert!(evidence.sufficient_for_failure_check(), "{evidence:?}");
                assert!(evidence.heating_expected_on);
            }
            other => panic!("expected loaded evidence, got {other:?}"),
        }
        // Missing explicit file is a plain error, never silent absence.
        match load_observed(Some(dir.join("nope.csv").to_str().unwrap())) {
            Some(Err(e)) => assert!(e.contains("Could not read observed file"), "{e}"),
            other => panic!("expected error, got {other:?}"),
        }
        std::fs::remove_dir_all(&dir).ok();
    }
}

#[cfg(test)]
mod bright_tests {
    use super::*;

    #[test]
    fn credential_file_roundtrip_and_permissions() {
        let dir = std::env::temp_dir().join(format!("bm-bright-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("buildingmanager-bright.txt");
        std::env::set_var("BUILDINGMANAGER_BRIGHT", &path);
        let creds = BrightCredentials {
            username: "user@example.com".to_string(),
            password: "test-only-password".to_string(),
        };
        save_bright(&creds).unwrap();
        assert_eq!(load_bright(), Some(creds));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "mode {mode:o}");
            // Saving over a world-readable file tightens it back.
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
            save_bright(&load_bright().unwrap()).unwrap();
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "mode {mode:o}");
        }
        std::env::remove_var("BUILDINGMANAGER_BRIGHT");
        std::fs::remove_dir_all(&dir).ok();
    }
}

#[cfg(test)]
mod rooms_tests {
    use super::*;

    #[test]
    fn check_rooms_report_recovers_truth_and_labels_honestly() {
        // Slice 11 desktop surface: explicit file load, report lines
        // against the known-truth house, sparse refusal, and the
        // dashboard block hint when no export is supplied.
        let dir = std::env::temp_dir().join(format!("bm-rooms-temp-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("rooms-temp.csv");
        std::fs::write(&path, synthetic_room_series_csv(14)).unwrap();
        let load = load_room_series(Some(path.to_str().unwrap()));
        let (_, import) = match load {
            Some(Ok(pair)) => pair,
            other => panic!(
                "explicit per-room file loads: {:?}",
                other.map(|r| r.map(|_| ()))
            ),
        };
        assert_eq!(import.series.len(), 4);
        // Missing explicit file is an error, never a silent fallback.
        assert!(matches!(
            load_room_series(Some("/nonexistent/rooms-temp.csv")),
            Some(Err(_))
        ));
        let profile = example_profile();
        let whole = ThermalModel {
            ua_w_per_k: 210.0,
            c_j_per_k: 38.0e6,
        };
        let lines = room_series_report_lines(&profile, &whole, &import).unwrap();
        let text = lines.join("\n");
        assert!(text.contains("Kitchen: 672 readings"), "{text}");
        assert!(
            text.contains("fitted equivalent gain correction +300 W"),
            "{text}"
        );
        assert!(text.contains("Not applied"), "{text}");
        assert!(
            text.contains("whole-house model remains the default"),
            "{text}"
        );
        // Sparse (2-day) export: honest refusal through the same path.
        let sparse = parse_room_series_csv(&synthetic_room_series_csv(2)).unwrap();
        let text = room_series_report_lines(&profile, &whole, &sparse)
            .unwrap()
            .join("\n");
        assert!(text.contains("not enough data to fit"), "{text}");
        assert!(
            !text.contains("fitted equivalent gain correction"),
            "{text}"
        );
        assert!(
            text.contains("Joint radiator/house-share fit: not identifiable"),
            "{text}"
        );
        // Slice 13: the share fixture through the same path recovers
        // a split near the truth (kitchen house share 30% vs assumed
        // 22%) and labels it suggested-only.
        let shares = parse_room_series_csv(&synthetic_room_share_series_csv(14)).unwrap();
        let text = room_series_report_lines(&profile, &whole, &shares)
            .unwrap()
            .join("\n");
        assert!(
            text.contains("Joint radiator/house-share fit: fitted"),
            "{text}"
        );
        assert!(text.contains("Kitchen: house share 3"), "{text}");
        assert!(text.contains("Suggested only — nothing applied"), "{text}");
        assert!(text.contains("coupling stays assumed"), "{text}");
        // Slice 14: the coupling fixture (28 days, rooms driven
        // apart, long heating blocks) recovers fitted coupling
        // through the same path, labelled suggested-only. The
        // share fixture above correctly refused coupling: its
        // assumed coupling already explained the rooms.
        let couplings = parse_room_series_csv(&synthetic_room_coupling_series_csv(28)).unwrap();
        let text = room_series_report_lines(&profile, &whole, &couplings)
            .unwrap()
            .join("\n");
        assert!(
            text.contains("Internal-wall coupling fit: fitted jointly"),
            "{text}"
        );
        assert!(text.contains("Front room–Kitchen:"), "{text}");
        assert!(text.contains("assumed 80 W/K"), "{text}");
        assert!(
            text.contains("type the coupling values into the dashboard"),
            "{text}"
        );
        assert!(text.contains("nothing applied"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rooms_demo_text_labels_assumptions_and_uncertainty() {
        let profile = example_profile();
        let model = ThermalModel::from_profile(&profile);
        let text = rooms_demo_text(&profile, &model, 30.0, &LearningState::prior_only().label);
        for name in ["Front room", "Kitchen", "Bedroom 1", "Bedroom 2"] {
            assert!(text.contains(name), "{text}");
        }
        assert!(text.contains("assumed, not measured"), "{text}");
        assert!(text.contains("±30%"), "{text}");
        assert!(text.contains("nothing is switched"), "{text}");
        assert!(sample_multi_room_scenario_json(&model).contains("multi_room_example"));
        assert!(text.contains("Assumed shares:"), "{text}");
        assert!(
            text.contains("Assumed internal gains and reporting setpoints:"),
            "{text}"
        );
        assert!(text.contains("Kitchen 120 W"), "{text}");
        assert!(
            text.contains("Assumed internal-wall coupling: Front room–Kitchen 80 W/K"),
            "{text}"
        );
        assert!(text.contains("whole-house model"), "{text}");
    }

}

#[cfg(test)]
mod suggestions_tests {
    use super::*;

    #[test]
    fn suggestions_preview_records_nothing_record_appends_and_anti_nag() {
        // Slice 12 desktop surface: card/CLI evaluation on synthetic
        // weather (labelled synthetic), preview never creates the
        // log, explicit record appends, re-evaluation is anti-nag
        // suppressed, corrupt log tolerated.
        let dir = std::env::temp_dir().join(format!("bm-suggestions-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log_path = dir.join("buildingmanager-suggestion-log.txt");
        let log_path = log_path.to_str().unwrap();
        let profile = example_profile();
        let forecast = synthetic_forecast();
        assert!(forecast.source.contains("synthetic"), "{}", forecast.source);

        // Preview: suggestions from prior-only/no-series evidence,
        // boundary stated, and no log file created by looking.
        let empty = load_suggestion_log_from(log_path);
        assert_eq!(empty, SuggestionLog::default());
        let (suggestions, entries, _notes) =
            evaluate_suggestions_for(&profile, &forecast, None, &empty);
        assert!(!suggestions.is_empty(), "prior-only house earns gaps");
        assert!(suggestions.len() <= MAX_SUGGESTIONS);
        for s in &suggestions {
            assert!(
                s.full_text().contains(SUGGESTION_BOUNDARY),
                "{}",
                s.full_text()
            );
            if let Some(c) = s.suggested_setpoint_c {
                assert!((MIN_SETPOINT_C..=MAX_SETPOINT_C).contains(&c));
            }
        }
        assert!(
            !std::path::Path::new(log_path).exists(),
            "preview must not create the log"
        );

        // Explicit record appends exactly the ShowNow entries.
        let recorded = record_suggestion_entries_to(log_path, &entries).unwrap();
        assert_eq!(recorded, entries.len());
        let log = load_suggestion_log_from(log_path);
        // Log timestamps are stored to 3dp epoch hours, so compare
        // identity/wording exactly and times approximately.
        assert_eq!(log.entries.len(), entries.len());
        for (loaded, written) in log.entries.iter().zip(&entries) {
            assert_eq!(loaded.id, written.id);
            assert_eq!(loaded.title, written.title);
            assert_eq!(loaded.evidence, written.evidence);
            assert!((loaded.shown_epoch_hours - written.shown_epoch_hours).abs() < 0.001);
        }
        assert_eq!(log.skipped_lines, 0);
        let text = std::fs::read_to_string(log_path).unwrap();
        assert!(
            text.starts_with("# BuildingManager suggestion log"),
            "{text}"
        );

        // Re-evaluating against the recorded log: the same ids are
        // already-suggested (or held), and nothing new is recordable
        // for them.
        let (again, entries_again, _notes) =
            evaluate_suggestions_for(&profile, &forecast, None, &log);
        for s in &again {
            if entries.iter().any(|e| e.id == s.id) {
                assert_eq!(s.delivery, SuggestionDelivery::AlreadySuggested, "{}", s.id);
            }
        }
        assert!(
            entries_again
                .iter()
                .all(|e| !entries.iter().any(|old| old.id == e.id)),
            "recorded ids must not be recordable again inside the repeat interval"
        );
        // Recording nothing appends nothing (file unchanged).
        let before = std::fs::read_to_string(log_path).unwrap();
        assert_eq!(record_suggestion_entries_to(log_path, &[]).unwrap(), 0);
        assert_eq!(std::fs::read_to_string(log_path).unwrap(), before);

        // Corrupt log: counted, tolerated, profile still evaluates.
        std::fs::write(log_path, "not a log line\nanother\tbad\n").unwrap();
        let corrupt = load_suggestion_log_from(log_path);
        assert!(corrupt.entries.is_empty());
        assert_eq!(corrupt.skipped_lines, 2);
        let (suggestions, _entries, _notes) =
            evaluate_suggestions_for(&profile, &forecast, None, &corrupt);
        assert!(!suggestions.is_empty());
        // Missing log file is simply empty.
        assert_eq!(
            load_suggestion_log_from(dir.join("nope.txt").to_str().unwrap()),
            SuggestionLog::default()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
