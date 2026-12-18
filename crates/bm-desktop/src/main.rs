//! BuildingManager desktop — Windows / macOS / Linux, one Rust binary.
//!
//!   buildingmanager            onboarding wizard in the terminal
//!   buildingmanager --serve    wizard + dashboard web UI on the home LAN;
//!                              phones (iOS + Android) install it as a PWA
//!   buildingmanager --forecast [postcode]
//!                              live 7-day forecast + advisory predictions
//!                              vs dumb-timer baseline (saved settings if
//!                              present, else an example house)
//!   buildingmanager --demo     advisory demo on synthetic weather, no setup
//!
//! Settings live in `buildingmanager-settings.txt` next to the binary's
//! working directory (override with BUILDINGMANAGER_SETTINGS). Advisory
//! only: this slice never controls heating.

use bm_core::*;
use std::io::{BufRead, Read, Write};
use std::net::TcpListener;
use std::process::Command;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(|s| s.as_str()) {
        Some("--serve") => {
            let port: u16 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(8765);
            serve(port);
        }
        Some("--demo") => demo(),
        Some("--forecast") => forecast_cli(args.get(2).map(|s| s.as_str())),
        Some("--help") | Some("-h") => {
            println!("BuildingManager — each house learns itself (UK first).\n\n  buildingmanager           onboarding wizard\n  buildingmanager --serve [port]   web UI + phone PWA (default 8765)\n  buildingmanager --forecast [postcode]   live 7-day forecast + advisory vs dumb timer\n  buildingmanager --demo    advisory demo, synthetic weather");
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
        let raw = ask("Postcode (for weather)", "SY23 1AA");
        match Postcode::parse(&raw) {
            Ok(pc) => break pc,
            Err(e) => println!("{e} — try again, e.g. SY23 1AA"),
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
    let default_tariff = match heating {
        Heating::GasBoiler => "6.5",
        Heating::OilBoiler => "7.0",
        _ => "25.0",
    };
    let tariff_p_per_kwh: f64 = ask(
        &format!("Tariff p/kWh ({})", heating.fuel_name()),
        default_tariff,
    )
    .parse()
    .unwrap_or(6.5);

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
        tariff_p_per_kwh,
        standing_charge_p_per_day: 30.0,
    };
    println!("\n— Check and start learning —");
    for line in profile.review_lines() {
        println!("• {line}");
    }
    let path = settings_path();
    match std::fs::write(&path, profile.to_settings()) {
        Ok(()) => println!("\nSaved to {path}. Run with --serve for the dashboard and phone app."),
        Err(e) => println!("\nCould not save settings ({e})."),
    }
    println!("\nYour first week (advisory only):");
    match fetch_forecast(&profile.postcode) {
        Ok((forecast, _)) => print_outlook(&profile, &forecast),
        Err(e) => {
            println!("Live forecast unavailable: {e}. Synthetic weather meanwhile — not a real forecast.\n");
            print_outlook(&profile, &synthetic_forecast());
        }
    }
}

fn settings_path() -> String {
    std::env::var("BUILDINGMANAGER_SETTINGS")
        .unwrap_or_else(|_| "buildingmanager-settings.txt".to_string())
}

/// Fetch a URL with the system curl (bundled on Windows 10+, macOS and
/// Linux) so the binary needs no TLS library and bm-core stays
/// zero-dependency: network lives in this shell, parsing in the core.
/// Err is a plain-English reason for the UI; never fake data on failure.
fn curl_get(url: &str) -> Result<String, String> {
    let out = Command::new("curl")
        .args(["-s", "--max-time", "10", url])
        .output()
        .map_err(|e| format!("could not run curl ({e})"))?;
    let body = String::from_utf8_lossy(&out.stdout).to_string();
    if body.trim().is_empty() {
        Err("no response (offline?)".to_string())
    } else {
        Ok(body)
    }
}

/// Postcode → coordinates via postcodes.io. None when offline — the
/// wizard carries on and retries later.
fn lookup_lat_lon(pc: &Postcode) -> Option<(f64, f64)> {
    parse_postcodes_io_lat_lon(&curl_get(&postcode_lookup_url(pc)).ok()?)
}

/// Postcode → live 7-day forecast, end to end: postcodes.io for
/// coordinates (only coordinates go to the weather service), then
/// Open-Meteo hourly forecast parsed by bm-core.
fn fetch_forecast(pc: &Postcode) -> Result<(Forecast, (f64, f64)), String> {
    let (lat, lon) = lookup_lat_lon(pc).ok_or_else(|| {
        format!("postcode lookup failed for {pc} (offline, or postcode not found)")
    })?;
    let body = curl_get(&open_meteo_forecast_url(lat, lon))
        .map_err(|e| format!("weather fetch failed: {e}"))?;
    let forecast = parse_open_meteo_forecast(&body)
        .ok_or_else(|| "weather service returned data we could not read".to_string())?;
    Ok((forecast, (lat, lon)))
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

fn example_profile() -> HouseProfile {
    HouseProfile {
        postcode: Postcode::parse("SY23 1AA").unwrap(),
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
        tariff_p_per_kwh: 6.5,
        standing_charge_p_per_day: 30.0,
    }
}

fn print_outlook(profile: &HouseProfile, forecast: &Forecast) {
    let model = ThermalModel::from_profile(profile);
    let outlook = advisory_outlook(profile, &model, forecast);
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
        "\n{}-day fuel estimate: advisory {:.0} kWh (£{:.2}) vs dumb timer {:.0} kWh (£{:.2}) — {:+.1}% vs timer.",
        outlook.days.len(),
        outlook.advisory_fuel_kwh,
        outlook.advisory_cost_gbp,
        outlook.dumb_fuel_kwh,
        outlook.dumb_cost_gbp,
        -outlook.saving_pct,
    );
    println!("Uncertainty: {}.", outlook.uncertainty_label);
    for note in &outlook.notes {
        println!("Note: {note}");
    }
    for assumption in &outlook.assumptions {
        println!("• {assumption}");
    }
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
    match fetch_forecast(&profile.postcode) {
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

// -------------------------------------------------------------- web / PWA

const MANIFEST: &str = r##"{"name":"BuildingManager","short_name":"BuildingManager","start_url":"/","display":"standalone","background_color":"#10222e","theme_color":"#10222e","icons":[]}"##;

const SERVICE_WORKER: &str = "self.addEventListener('fetch',e=>{e.respondWith(fetch(e.request).catch(()=>caches.match('/')))});self.addEventListener('install',e=>{e.waitUntil(caches.open('bm1').then(c=>c.add('/')))});";

fn page() -> String {
    // One responsive page: desktop browser and both phones (iOS + Android
    // install it to the home screen as a PWA). Wizard steps come from
    // bm-core so every shell asks the same questions in the same order.
    let steps: String = WizardStep::all()
        .iter()
        .map(|s| format!("<li><strong>{}</strong><br>{}</li>", s.title(), s.help()))
        .collect();
    format!(
        r##"<!doctype html><html lang="en-GB"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<meta name="theme-color" content="#10222e">
<link rel="manifest" href="/manifest.json">
<title>BuildingManager</title>
<style>body{{font-family:system-ui,sans-serif;margin:0;background:#10222e;color:#eef4f6}}
main{{max-width:42rem;margin:auto;padding:1.2rem}}h1{{font-size:1.6rem}}
.card{{background:#18303f;border-radius:1rem;padding:1rem;margin:1rem 0}}
label{{display:block;margin:.7rem 0 .2rem}}input,select{{width:100%;padding:.6rem;border-radius:.5rem;border:0;font-size:1rem}}
button{{background:#e8a33d;border:0;padding:.8rem 1.2rem;border-radius:.6rem;font-size:1rem;font-weight:600}}
li{{margin:.6rem 0}}small{{color:#b9cdd6}}</style></head><body><main>
<h1>BuildingManager</h1>
<p>Each house learns itself. Advisory only for the first 1–2 weeks — nothing controls your heating until you switch that on.</p>
<div class="card"><h2>Set up your house</h2>
<form method="get" action="/estimate">
<label>Postcode (sets your weather)</label><input name="postcode" placeholder="SY23 1AA" required>
<label>House type</label><select name="type"><option>detached</option><option>semi</option><option>terraced</option><option>flat</option><option>bungalow</option></select>
<label>Built</label><select name="age"><option value="pre1930">Before 1930</option><option value="1930">1930–1964</option><option value="1965">1965–1980</option><option value="1981">1981–2002</option><option value="post2002">After 2002</option></select>
<label>Bedrooms</label><input name="bedrooms" type="number" value="3" min="1" max="10">
<label>Heating</label><select name="heating"><option value="gas">Gas boiler</option><option value="oil">Oil boiler</option><option value="heatpump">Heat pump</option><option value="storage">Storage heaters</option><option value="electric">Direct electric</option></select>
<label>Comfort temperature °C</label><input name="comfort" type="number" step="0.5" value="20.5">
<p><button>Estimate my house</button></p></form>
<small>On your phone: Share → Add to Home Screen (iPhone) or ⋮ → Install app (Android).</small></div>
<div class="card"><h2>How setup works</h2><ol>{steps}</ol></div>
<script>if('serviceWorker' in navigator){{navigator.serviceWorker.register('/sw.js')}}</script>
</main></body></html>"##
    )
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn param<'a>(query: &'a str, key: &str) -> Option<String> {
    query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        if k == key {
            Some(v.replace('+', " ").replace("%20", " "))
        } else {
            None
        }
    })
}

fn estimate_page(query: &str) -> String {
    let raw_pc = param(query, "postcode").unwrap_or_default();
    let postcode = match Postcode::parse(&raw_pc) {
        Ok(pc) => pc,
        Err(e) => return format!("<!doctype html><meta name=viewport content='width=device-width'><p>{e}. <a href='/'>Back</a></p>"),
    };
    let house_type = match param(query, "type").as_deref() {
        Some("semi") => HouseType::SemiDetached,
        Some("terraced") => HouseType::Terraced,
        Some("flat") => HouseType::Flat,
        Some("bungalow") => HouseType::Bungalow,
        _ => HouseType::Detached,
    };
    let age = match param(query, "age").as_deref() {
        Some("1930") => AgeBand::From1930To1964,
        Some("1965") => AgeBand::From1965To1980,
        Some("1981") => AgeBand::From1981To2002,
        Some("post2002") => AgeBand::Post2002,
        _ => AgeBand::Pre1930,
    };
    let heating = match param(query, "heating").as_deref() {
        Some("oil") => Heating::OilBoiler,
        Some("heatpump") => Heating::HeatPump,
        Some("storage") => Heating::StorageHeaters,
        Some("electric") => Heating::DirectElectric,
        _ => Heating::GasBoiler,
    };
    let bedrooms: u8 = param(query, "bedrooms")
        .and_then(|s| s.parse().ok())
        .unwrap_or(3);
    let comfort_c: f64 = param(query, "comfort")
        .and_then(|s| s.parse().ok())
        .unwrap_or(20.5);
    let profile = HouseProfile {
        postcode: postcode.clone(),
        house_type,
        age,
        bedrooms,
        floor_area_m2: HouseProfile::estimate_floor_area(bedrooms, house_type),
        walls: if age == AgeBand::Pre1930 {
            Walls::SolidUninsulated
        } else {
            Walls::CavityUnfilled
        },
        loft_insulated: true,
        double_glazed: true,
        heating,
        comfort_c,
        night_setback_c: 16.0,
        away_c: 13.0,
        pet_home_alone: false,
        tariff_p_per_kwh: if heating == Heating::GasBoiler {
            6.5
        } else {
            25.0
        },
        standing_charge_p_per_day: 30.0,
    };
    // Live weather end to end: postcode → coordinates → Open-Meteo
    // forecast → advisory outlook. On any failure, synthetic weather is
    // shown and labelled as such — never passed off as live.
    let (forecast, weather_note) = match fetch_forecast(&postcode) {
        Ok((forecast, (lat, lon))) => (
            forecast,
            format!(
                "Weather location {lat:.3}, {lon:.3} — only coordinates were sent to the weather service."
            ),
        ),
        Err(e) => (
            synthetic_forecast(),
            format!("Live forecast unavailable ({e}) — showing synthetic weather, not a real forecast."),
        ),
    };
    let outlook = advisory_outlook(&profile, &ThermalModel::from_profile(&profile), &forecast);
    let rows: String = outlook
        .days
        .iter()
        .map(|d| {
            format!(
                "<tr><td>{}</td><td>{:.1}–{:.1} °C</td><td>{}</td><td>{}</td><td>{:.1} / {:.1} °C</td><td>{:.1} / {:.1} °C</td></tr>",
                esc(&d.date),
                d.outside_min_c,
                d.outside_max_c,
                d.morning_start.as_deref().unwrap_or("no pre-heat"),
                d.evening_start.as_deref().unwrap_or("no pre-heat"),
                d.indoor_at_wake_c,
                d.dumb_indoor_at_wake_c,
                d.indoor_at_home_c,
                d.dumb_indoor_at_home_c,
            )
        })
        .collect();
    let notes: String = outlook
        .notes
        .iter()
        .chain(outlook.assumptions.iter())
        .map(|n| format!("<li>{}</li>", esc(n)))
        .collect();
    let lines: String = profile
        .review_lines()
        .iter()
        .map(|l| format!("<li>{}</li>", esc(l)))
        .collect();
    format!(
        "<!doctype html><html lang=en-GB><head><meta charset=utf-8><meta name=viewport content='width=device-width,initial-scale=1'><title>Your house — BuildingManager</title><style>body{{font-family:system-ui,sans-serif;margin:0;background:#10222e;color:#eef4f6}}main{{max-width:48rem;margin:auto;padding:1.2rem}}a{{color:#e8a33d}}li{{margin:.6rem 0}}.card{{background:#18303f;border-radius:1rem;padding:1rem;margin:1rem 0;overflow-x:auto}}table{{border-collapse:collapse;width:100%;font-size:.92rem}}th,td{{text-align:left;padding:.45rem .5rem;border-bottom:1px solid #2a4757}}small{{color:#b9cdd6}}</style></head><body><main><h1>Your house, first estimate</h1><ul>{lines}</ul><div class=card><h2>Next 7 days — advisory predictions</h2><p>{}</p><p><small>Source: {}. {}</small></p><table><tr><th>Date</th><th>Outside</th><th>Heat from (morning)</th><th>Heat from (evening)</th><th>Indoors 07:00 advisory/timer</th><th>Indoors 16:00 advisory/timer</th></tr>{rows}</table><p>{}-day fuel estimate: advisory {:.0} kWh (£{:.2}) vs dumb timer {:.0} kWh (£{:.2}) — {:+.1}% vs timer.</p><p>Uncertainty: {}.</p><ul>{notes}</ul></div><p>Next: 1–2 weeks of advisory learning to measure the real figures.</p><p><a href='/'>Back</a></p></main></body></html>",
        esc(&weather_note),
        esc(&forecast.source),
        "Advisory only — suggested start times, nothing is switched automatically.",
        outlook.days.len(),
        outlook.advisory_fuel_kwh,
        outlook.advisory_cost_gbp,
        outlook.dumb_fuel_kwh,
        outlook.dumb_cost_gbp,
        -outlook.saving_pct,
        esc(&outlook.uncertainty_label),
    )
}

fn serve(port: u16) {
    let listener = TcpListener::bind(("0.0.0.0", port)).expect("bind");
    println!("BuildingManager web UI: http://127.0.0.1:{port}");
    println!("On your phone (same Wi-Fi): http://<this-computer's-address>:{port} then Add to Home Screen / Install app.");
    for stream in listener.incoming() {
        let Ok(mut s) = stream else { continue };
        let mut buf = [0u8; 4096];
        let n = s.read(&mut buf).unwrap_or(0);
        let req = String::from_utf8_lossy(&buf[..n]).to_string();
        let path = req.split_whitespace().nth(1).unwrap_or("/").to_string();
        let (ctype, body) = if path == "/manifest.json" {
            ("application/json", MANIFEST.to_string())
        } else if path == "/sw.js" {
            ("text/javascript", SERVICE_WORKER.to_string())
        } else if let Some(q) = path.strip_prefix("/estimate?") {
            ("text/html; charset=utf-8", estimate_page(q))
        } else {
            ("text/html; charset=utf-8", page())
        };
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        s.write_all(resp.as_bytes()).ok();
    }
}
