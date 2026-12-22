//! Shared shell I/O for bm-desktop (CLI) and bm-gui (native GUI):
//! local settings/learned/Bright files and system-curl network fetch.
//! One copy, so a security fix cannot land in one shell and miss the
//! other (weekly review 21 Dec 2026). Domain logic stays in bm-core;
//! no TLS library is bundled — HTTPS goes through system curl, with
//! secrets in curl's stdin config, never argv.

use bm_core::*;
use std::process::Command;

pub fn settings_path() -> String {
    std::env::var("BUILDINGMANAGER_SETTINGS")
        .unwrap_or_else(|_| "buildingmanager-settings.txt".to_string())
}
pub fn beside_settings(name: &str) -> String {
    let settings = settings_path();
    // Accept both separators: settings path may come from env on Windows.
    match settings.rfind(['/', '\\']) {
        Some(i) => format!("{}{}", &settings[..=i], name),
        None => name.to_string(),
    }
}
pub fn bright_path() -> String {
    std::env::var("BUILDINGMANAGER_BRIGHT")
        .unwrap_or_else(|_| beside_settings("buildingmanager-bright.txt"))
}
pub fn learned_path() -> String {
    std::env::var("BUILDINGMANAGER_LEARNED")
        .unwrap_or_else(|_| beside_settings("buildingmanager-learned.txt"))
}
pub fn load_saved_profile() -> Option<HouseProfile> {
    std::fs::read_to_string(settings_path())
        .ok()
        .and_then(|t| HouseProfile::from_settings(&t))
}
pub fn save_profile(p: &HouseProfile) -> Result<(), String> {
    std::fs::write(settings_path(), p.to_settings()).map_err(|e| {
        format!("Your settings could not be saved on this device ({e}). Please try again.")
    })
}
pub fn save_learned(learned: &LearnedModel) -> Result<String, String> {
    // Same format bm-desktop writes: fitted parameters only.
    let path = learned_path();
    std::fs::write(&path, learned.to_settings()).map_err(|e| {
        format!("Your updated house model could not be saved on this device ({e}).")
    })?;
    Ok(path)
}
pub fn load_learned() -> Option<LearnedModel> {
    std::fs::read_to_string(learned_path())
        .ok()
        .and_then(|t| LearnedModel::from_settings(&t))
}
pub fn load_bright() -> Option<BrightCredentials> {
    std::fs::read_to_string(bright_path())
        .ok()
        .and_then(|t| BrightCredentials::from_settings(&t))
}
pub fn bright_saved() -> bool {
    load_bright().is_some()
}
/// Disconnect Bright: remove the saved login from this device.
/// Already-absent is success — the user asked for disconnected.
pub fn disconnect_bright() -> Result<(), String> {
    match std::fs::remove_file(bright_path()) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!(
            "Bright could not be disconnected on this device ({e}). Please try again."
        )),
    }
}
pub fn save_bright(creds: &BrightCredentials) -> Result<String, String> {
    let path = bright_path();
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&path)
            .map_err(|e| {
                format!("Your Bright login could not be saved on this device ({e}).")
            })?;
        let _ = f.set_permissions(std::fs::Permissions::from_mode(0o600));
        f.write_all(creds.to_settings().as_bytes()).map_err(|e| {
            format!("Your Bright login could not be saved on this device ({e}).")
        })?;
    }
    #[cfg(not(unix))]
    std::fs::write(&path, creds.to_settings()).map_err(|e| {
        format!("Your Bright login could not be saved on this device ({e}).")
    })?;
    Ok(path)
}

// ------------------------------------------------------------------ network
// Same approach as bm-desktop: system curl (bundled Windows 10+/macOS/
// Linux), parsing in bm-core. Only coordinates go to the weather
// service; the postcode goes only to postcodes.io for lookup.

pub fn curl_get(url: &str) -> Result<String, String> {
    let out = Command::new("curl")
        .args(["-s", "--max-time", "10", url])
        .output()
        .map_err(|_| "no response — check your internet connection".to_string())?;
    let body = String::from_utf8_lossy(&out.stdout).to_string();
    if body.trim().is_empty() {
        Err("no response — check your internet connection".to_string())
    } else {
        Ok(body)
    }
}
pub fn fetch_forecast(pc: &Postcode) -> Result<Forecast, String> {
    let lookup = curl_get(&postcode_lookup_url(pc))
        .map_err(|e| format!("postcode lookup failed for {pc}: {e}"))?;
    let (lat, lon) = parse_postcodes_io_lat_lon(&lookup)
        .ok_or_else(|| format!("postcode {pc} not found"))?;
    let body = curl_get(&open_meteo_forecast_url(lat, lon))
        .map_err(|e| format!("weather fetch failed: {e}"))?;
    parse_open_meteo_forecast(&body)
        .ok_or_else(|| "weather service returned data we could not read".to_string())
}
pub fn lookup_lat_lon(pc: &Postcode) -> Option<(f64, f64)> {
    parse_postcodes_io_lat_lon(&curl_get(&postcode_lookup_url(pc)).ok()?)
}
pub fn fetch_forecast_with_coords(pc: &Postcode) -> Result<(Forecast, (f64, f64)), String> {
    let (lat, lon) = lookup_lat_lon(pc).ok_or_else(|| {
        format!("postcode lookup failed for {pc} (offline, or postcode not found)")
    })?;
    let body = curl_get(&open_meteo_forecast_url(lat, lon))
        .map_err(|e| format!("weather fetch failed: {e}"))?;
    let forecast = parse_open_meteo_forecast(&body)
        .ok_or_else(|| "weather service returned data we could not read".to_string())?;
    Ok((forecast, (lat, lon)))
}
/// Days of Bright history fetched on connect / refit (same as the
/// desktop dashboard default).
pub const BRIGHT_FETCH_DAYS: i64 = 21;

/// Known account state, worded for the user: sign-in worked, but the
/// account exposes no meters to us yet.
pub fn bright_no_meters_message() -> String {
    "Bright sign-in worked, but no gas or electricity meters were found on      your account yet. Meter data can take a while to appear on a new      account, or Hildebrand may need to enable data access for it — their      support team can check. Nothing was changed; your previous house      model still applies. Please try again in a few days."
        .to_string()
}

/// HTTPS request via system curl. Headers/body (which may carry the
/// password or token) go through curl's stdin config, never argv, so
/// secrets never appear in process lists. Returns (status, body).
pub fn curl_request(
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: Option<&str>,
) -> Result<(u32, String), String> {
    use std::io::Write;
    fn cfg_escape(s: &str) -> String {
        s.replace('\\', "\\\\").replace('"', "\\\"")
    }
    let unreachable = || {
        "Bright could not be reached — check your internet connection and          try again. Nothing was changed."
            .to_string()
    };
    let mut config = format!(
        "url = \"{}\"\nrequest = \"{}\"\nsilent\nshow-error\nmax-time = 30\nwrite-out = \"\\n%{{http_code}}\"\n",
        cfg_escape(url),
        method
    );
    for (k, v) in headers {
        config.push_str(&format!(
            "header = \"{}: {}\"\n",
            cfg_escape(k),
            cfg_escape(v)
        ));
    }
    if let Some(b) = body {
        config.push_str(&format!("data = \"{}\"\n", cfg_escape(b)));
    }
    let mut child = Command::new("curl")
        .args(["-K", "-"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|_| unreachable())?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(config.as_bytes()).ok();
    }
    let out = child.wait_with_output().map_err(|_| unreachable())?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let (body, status) = match text.rfind('\n') {
        Some(i) => (
            text[..i].to_string(),
            text[i + 1..].trim().parse::<u32>().unwrap_or(0),
        ),
        None => (text.clone(), 0),
    };
    if status == 0 {
        return Err(unreachable());
    }
    Ok((status, body))
}

pub fn bright_get(token: &str, url: &str) -> Result<String, String> {
    let (status, body) = curl_request(
        "GET",
        url,
        &[
            ("Content-Type", "application/json"),
            ("applicationId", BRIGHT_APPLICATION_ID),
            ("token", token),
        ],
        None,
    )?;
    if status == 200 {
        Ok(body)
    } else {
        Err(bright_http_error(status, &body))
    }
}

/// What a successful Bright fetch hands back to the UI thread.
pub struct BrightOutcome {
    pub learned: LearnedModel,
    pub lines: Vec<String>,
    pub import: MeterImport,
    pub report: FitReport,
}

/// Authenticate, discover meters, fetch recent half-hourly gas +
/// electricity, merge outside temperatures for the postcode, and
/// refit — the same pipeline bm-desktop runs, inside the GUI.
/// Runs on a background thread; errors are worded for the user.
pub fn bright_fetch_and_fit(
    profile: &HouseProfile,
    creds: &BrightCredentials,
    days: i64,
) -> Result<BrightOutcome, String> {
    let (status, body) = curl_request(
        "POST",
        &bright_auth_url(),
        &[
            ("Content-Type", "application/json"),
            ("applicationId", BRIGHT_APPLICATION_ID),
        ],
        Some(&bright_auth_body(&creds.username, &creds.password)),
    )?;
    if status != 200 {
        return Err(bright_http_error(status, &body));
    }
    let token = parse_bright_token(&body)?;
    let entities = parse_bright_entity_ids(&bright_get(&token, &bright_virtual_entities_url())?);
    let mut resources: Vec<BrightResource> = Vec::new();
    for id in &entities {
        let detail = bright_get(&token, &bright_virtual_entity_url(id))?;
        resources.extend(parse_bright_resources(&detail));
    }
    let find = |classifier: &str| resources.iter().find(|r| r.classifier == classifier);
    let gas_res = find("gas.consumption");
    let elec_res = find("electricity.consumption");
    if gas_res.is_none() && elec_res.is_none() {
        return Err(bright_no_meters_message());
    }
    let now_min = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| (d.as_secs() / 60) as i64)
        .unwrap_or(0);
    let start_min = now_min - days.clamp(1, 366) * 1440;
    let fetch = |res: Option<&BrightResource>| -> Result<Vec<(i64, Option<f64>)>, String> {
        let mut out = Vec::new();
        if let Some(res) = res {
            for (from, to) in bright_reading_chunks(start_min, now_min) {
                let json = bright_get(&token, &bright_readings_url(&res.id, &from, &to))?;
                out.extend(parse_bright_readings(&json)?);
            }
        }
        Ok(out)
    };
    let gas = fetch(gas_res)?;
    let elec = fetch(elec_res)?;
    if gas.iter().all(|(_, v)| v.is_none()) && elec.iter().all(|(_, v)| v.is_none()) {
        return Err(format!(
            "Bright returned no meter readings for the last {days} days yet.              New accounts can take a while to populate — please try again in              a few days. Nothing was changed."
        ));
    }
    // Outside temperatures for the same period; only map coordinates
    // for the postcode go to the weather service.
    let lookup = curl_get(&postcode_lookup_url(&profile.postcode)).map_err(|_| {
        "Your postcode could not be looked up for outside temperatures —          check your internet connection and try again. Nothing was changed."
            .to_string()
    })?;
    let (lat, lon) = parse_postcodes_io_lat_lon(&lookup).ok_or_else(|| {
        "Your postcode was not found, so outside temperatures could not be          fetched. Check the postcode in Settings and try again."
            .to_string()
    })?;
    let start_date = epoch_minutes_to_iso(start_min)[..10].to_string();
    let end_date = epoch_minutes_to_iso(now_min)[..10].to_string();
    let archive = curl_get(&open_meteo_archive_utc_url(lat, lon, &start_date, &end_date))
        .map_err(|_| {
            "Outside temperatures could not be fetched — check your internet              connection and try again. Nothing was changed."
                .to_string()
        })?;
    let temps = parse_open_meteo_archive_temps(&archive).ok_or_else(|| {
        "The weather service returned data we could not read. Please try          again later; nothing was changed."
            .to_string()
    })?;
    let import = merge_bright_readings(&gas, &elec, &temps);
    let report = fit_meter_data(profile, &import)?;
    let learned = LearnedModel::from_fit(&report, "Bright account");
    let mut lines = vec![format!(
        "Fetched {} half-hours of meter data from Bright ({} not reported yet, {} duplicates merged) and refitted your house model.",
        import.rows.len(),
        import.blank_fuel_rows,
        import.duplicate_rows
    )];
    lines.extend(report.report_lines().into_iter().map(|l| {
        l.replace(
            "add a room-temperature log to separate heat loss from thermal mass",
            "room-temperature data would help separate heat loss from thermal mass",
        )
    }));
    Ok(BrightOutcome { learned, lines, import, report })
}

/// Word a Bright failure for the GUI: shared core messages mention
/// fallbacks this app does not offer, and parser detail is not the
/// user's problem.
pub fn bright_user_error(e: &str) -> String {
    if e.starts_with("Bright readings") {
        return "Bright returned meter data we could not read. Please try                 again later; nothing was changed."
            .to_string();
    }
    e.replace(" CSV import still works meanwhile.", " Nothing was changed.")
        .replace(" CSV import still works.", " Nothing was changed.")
}

pub fn now_epoch_hours() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64() / 3600.0)
        .unwrap_or(0.0)
}
