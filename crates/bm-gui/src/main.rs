//! BuildingManager native GUI (egui/eframe) — Windows, macOS, Linux.
//!
//! A proper native window, not a web wrapper: GUI onboarding wizard
//! (postcode / house / walls / heating / people / tariff / Bright /
//! review, same steps as bm-core's WizardStep), dashboard with live
//! forecast + advisory, rooms, supervisor suggestions and settings.
//! All domain logic lives in bm-core; this shell only renders it and
//! does file/network I/O the same way bm-desktop does (same local
//! settings files, forecast and Bright fetch via system curl so no
//! TLS library is bundled). Bright connect / fetch / refit /
//! disconnect all happen inside the GUI — the user is never sent to
//! a terminal or told to delete a file. Nothing here controls
//! heating: advisory only.
//!
//! Run: `cargo run -p bm-gui`

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use bm_core::*;
use eframe::egui;
use std::process::Command;
use std::sync::mpsc::{channel, Receiver};

// ------------------------------------------------------------- local files
// Same paths/semantics as bm-desktop so CLI, web dashboard and GUI all
// share one profile on a machine.

fn settings_path() -> String {
    std::env::var("BUILDINGMANAGER_SETTINGS")
        .unwrap_or_else(|_| "buildingmanager-settings.txt".to_string())
}
fn beside_settings(name: &str) -> String {
    let settings = settings_path();
    // Accept both separators: settings path may come from env on Windows.
    match settings.rfind(['/', '\\']) {
        Some(i) => format!("{}{}", &settings[..=i], name),
        None => name.to_string(),
    }
}
fn bright_path() -> String {
    std::env::var("BUILDINGMANAGER_BRIGHT")
        .unwrap_or_else(|_| beside_settings("buildingmanager-bright.txt"))
}
fn learned_path() -> String {
    std::env::var("BUILDINGMANAGER_LEARNED")
        .unwrap_or_else(|_| beside_settings("buildingmanager-learned.txt"))
}
fn load_profile() -> Option<HouseProfile> {
    std::fs::read_to_string(settings_path())
        .ok()
        .and_then(|t| HouseProfile::from_settings(&t))
}
fn save_profile(p: &HouseProfile) -> Result<(), String> {
    std::fs::write(settings_path(), p.to_settings()).map_err(|e| {
        format!("Your settings could not be saved on this device ({e}). Please try again.")
    })
}
fn save_learned(learned: &LearnedModel) -> Result<(), String> {
    // Same format bm-desktop writes: fitted parameters only.
    std::fs::write(learned_path(), learned.to_settings()).map_err(|e| {
        format!("Your updated house model could not be saved on this device ({e}).")
    })
}
fn load_learned() -> Option<LearnedModel> {
    std::fs::read_to_string(learned_path())
        .ok()
        .and_then(|t| LearnedModel::from_settings(&t))
}
fn load_bright() -> Option<BrightCredentials> {
    std::fs::read_to_string(bright_path())
        .ok()
        .and_then(|t| BrightCredentials::from_settings(&t))
}
fn bright_saved() -> bool {
    load_bright().is_some()
}
/// Disconnect Bright: remove the saved login from this device.
/// Already-absent is success — the user asked for disconnected.
fn disconnect_bright() -> Result<(), String> {
    match std::fs::remove_file(bright_path()) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!(
            "Bright could not be disconnected on this device ({e}). Please try again."
        )),
    }
}
fn save_bright(creds: &BrightCredentials) -> Result<(), String> {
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
    Ok(())
}

// ------------------------------------------------------------------ network
// Same approach as bm-desktop: system curl (bundled Windows 10+/macOS/
// Linux), parsing in bm-core. Only coordinates go to the weather
// service; the postcode goes only to postcodes.io for lookup.

fn curl_get(url: &str) -> Result<String, String> {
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
fn fetch_forecast(pc: &Postcode) -> Result<Forecast, String> {
    let lookup = curl_get(&postcode_lookup_url(pc))
        .map_err(|e| format!("postcode lookup failed for {pc}: {e}"))?;
    let (lat, lon) = parse_postcodes_io_lat_lon(&lookup)
        .ok_or_else(|| format!("postcode {pc} not found"))?;
    let body = curl_get(&open_meteo_forecast_url(lat, lon))
        .map_err(|e| format!("weather fetch failed: {e}"))?;
    parse_open_meteo_forecast(&body)
        .ok_or_else(|| "weather service returned data we could not read".to_string())
}
/// Days of Bright history fetched on connect / refit (same as the
/// desktop dashboard default).
const BRIGHT_FETCH_DAYS: i64 = 21;

/// Known account state, worded for the user: sign-in worked, but the
/// account exposes no meters to us yet.
fn bright_no_meters_message() -> String {
    "Bright sign-in worked, but no gas or electricity meters were found on      your account yet. Meter data can take a while to appear on a new      account, or Hildebrand may need to enable data access for it — their      support team can check. Nothing was changed; your previous house      model still applies. Please try again in a few days."
        .to_string()
}

/// HTTPS request via system curl. Headers/body (which may carry the
/// password or token) go through curl's stdin config, never argv, so
/// secrets never appear in process lists. Returns (status, body).
fn curl_request(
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

fn bright_get(token: &str, url: &str) -> Result<String, String> {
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
struct BrightOutcome {
    learned: LearnedModel,
    lines: Vec<String>,
}

/// Authenticate, discover meters, fetch recent half-hourly gas +
/// electricity, merge outside temperatures for the postcode, and
/// refit — the same pipeline bm-desktop runs, inside the GUI.
/// Runs on a background thread; errors are worded for the user.
fn bright_fetch_and_fit(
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
    Ok(BrightOutcome { learned, lines })
}

/// Word a Bright failure for the GUI: shared core messages mention
/// fallbacks this app does not offer, and parser detail is not the
/// user's problem.
fn bright_user_error(e: &str) -> String {
    if e.starts_with("Bright readings") {
        return "Bright returned meter data we could not read. Please try                 again later; nothing was changed."
            .to_string();
    }
    e.replace(" CSV import still works meanwhile.", " Nothing was changed.")
        .replace(" CSV import still works.", " Nothing was changed.")
}

fn now_epoch_hours() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64() / 3600.0)
        .unwrap_or(0.0)
}

// -------------------------------------------------------------------- draft
// Editable wizard/settings state. Postcode starts EMPTY — never a
// hardcoded default (the SY23 1AA placeholder bug); the user types
// their own or onboarding cannot finish.

#[derive(Clone)]
struct Draft {
    postcode: String,
    house_type: HouseType,
    age: AgeBand,
    bedrooms: u8,
    floor_area_m2: f64,
    area_known: bool,
    walls: Walls,
    loft_insulated: bool,
    double_glazed: bool,
    heating: Heating,
    comfort_c: f64,
    night_setback_c: f64,
    away_c: f64,
    pet_home_alone: bool,
    tariff_flat_p: f64,
    tariff_standing_p: f64,
    tariff_label: String,
    bright_user: String,
    bright_pass: String,
}

impl Default for Draft {
    fn default() -> Self {
        let cap = Tariff::uk_default_for(Heating::GasBoiler);
        Draft {
            postcode: String::new(),
            house_type: HouseType::SemiDetached,
            age: AgeBand::From1930To1964,
            bedrooms: 3,
            floor_area_m2: 90.0,
            area_known: false,
            walls: Walls::CavityUnfilled,
            loft_insulated: true,
            double_glazed: true,
            heating: Heating::GasBoiler,
            comfort_c: 20.5,
            night_setback_c: 16.0,
            away_c: 13.0,
            pet_home_alone: false,
            tariff_flat_p: cap.average_rate_p_per_kwh(),
            tariff_standing_p: cap.standing_charge_p_per_day,
            tariff_label: cap.label,
            bright_user: String::new(),
            bright_pass: String::new(),
        }
    }
}

impl Draft {
    fn from_profile(p: &HouseProfile) -> Draft {
        Draft {
            postcode: p.postcode.to_string(),
            house_type: p.house_type,
            age: p.age,
            bedrooms: p.bedrooms,
            floor_area_m2: p.floor_area_m2,
            area_known: true,
            walls: p.walls,
            loft_insulated: p.loft_insulated,
            double_glazed: p.double_glazed,
            heating: p.heating,
            comfort_c: p.comfort_c,
            night_setback_c: p.night_setback_c,
            away_c: p.away_c,
            pet_home_alone: p.pet_home_alone,
            tariff_flat_p: p.tariff.average_rate_p_per_kwh(),
            tariff_standing_p: p.tariff.standing_charge_p_per_day,
            tariff_label: p.tariff.label.clone(),
            bright_user: String::new(),
            bright_pass: String::new(),
        }
    }
    /// Build a profile, preserving rooms/couplings/alerts from `base`
    /// when editing an existing house. Flat tariff from the GUI fields
    /// (the GUI edits a flat rate; time-of-use bands are not yet
    /// editable here).
    fn to_profile(&self, base: Option<&HouseProfile>) -> Result<HouseProfile, String> {
        let postcode = Postcode::parse(&self.postcode)?;
        let tariff = Tariff::flat(
            self.tariff_flat_p,
            self.tariff_standing_p,
            &self.tariff_label,
        );
        tariff.validate()?;
        Ok(HouseProfile {
            postcode,
            house_type: self.house_type,
            age: self.age,
            bedrooms: self.bedrooms,
            floor_area_m2: if self.area_known {
                self.floor_area_m2
            } else {
                HouseProfile::estimate_floor_area(self.bedrooms, self.house_type)
            },
            walls: self.walls,
            loft_insulated: self.loft_insulated,
            double_glazed: self.double_glazed,
            heating: self.heating,
            comfort_c: self.comfort_c.clamp(MIN_SETPOINT_C, MAX_SETPOINT_C),
            night_setback_c: self.night_setback_c.clamp(MIN_SETPOINT_C, MAX_SETPOINT_C),
            away_c: self.away_c.clamp(MIN_SETPOINT_C, MAX_SETPOINT_C),
            pet_home_alone: self.pet_home_alone,
            tariff,
            alerts: base.map(|b| b.alerts.clone()).unwrap_or_default(),
            rooms: base.map(|b| b.rooms.clone()).unwrap_or_else(sample_room_shares),
            room_couplings: base
                .map(|b| b.room_couplings.clone())
                .unwrap_or_else(sample_room_couplings),
        })
    }
}

// ---------------------------------------------------------------------- app

#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Dashboard,
    Rooms,
    Suggestions,
    Settings,
}

struct App {
    profile: Option<HouseProfile>,
    learned: Option<LearnedModel>,
    draft: Draft,
    wizard_step: usize,
    tab: Tab,
    forecast: Forecast,
    forecast_note: String,
    forecast_rx: Option<Receiver<Result<Forecast, String>>>,
    status: String,
    bright_connected: bool,
    bright_rx: Option<Receiver<Result<BrightOutcome, String>>>,
    /// (is_error, lines) shown in the Bright card.
    bright_message: Option<(bool, Vec<String>)>,
    confirm_disconnect: bool,
    selected_room: usize,
    room_status: String,
}

impl App {
    fn new() -> App {
        let profile = load_profile();
        let draft = profile
            .as_ref()
            .map(Draft::from_profile)
            .unwrap_or_default();
        App {
            profile,
            learned: load_learned(),
            draft,
            wizard_step: 0,
            tab: Tab::Dashboard,
            forecast: synthetic_forecast(),
            forecast_note: "Synthetic weather — press Fetch live forecast for the real 7-day forecast."
                .to_string(),
            forecast_rx: None,
            status: String::new(),
            bright_connected: bright_saved(),
            bright_rx: None,
            bright_message: None,
            confirm_disconnect: false,
            selected_room: 0,
            room_status: String::new(),
        }
    }
    fn model_learning(&self, p: &HouseProfile) -> (ThermalModel, LearningState) {
        match &self.learned {
            Some(l) => (l.model, l.learning_state()),
            None => (ThermalModel::from_profile(p), LearningState::prior_only()),
        }
    }
    fn start_fetch(&mut self, ctx: &egui::Context) {
        if let Some(p) = &self.profile {
            let pc = p.postcode.clone();
            let (tx, rx) = channel();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let _ = tx.send(fetch_forecast(&pc));
                ctx.request_repaint();
            });
            self.forecast_rx = Some(rx);
            self.forecast_note = "Fetching live forecast…".to_string();
        }
    }
    fn poll_fetch(&mut self) {
        if let Some(rx) = &self.forecast_rx {
            if let Ok(result) = rx.try_recv() {
                match result {
                    Ok(f) => {
                        self.forecast_note = format!("Live forecast: {}", f.source);
                        self.forecast = f;
                    }
                    Err(e) => {
                        self.forecast_note =
                            format!("Live forecast unavailable: {e}. Showing synthetic weather — not a real forecast.");
                    }
                }
                self.forecast_rx = None;
            }
        }
    }
    fn bright_busy(&self) -> bool {
        self.bright_rx.is_some()
    }
    /// Fetch latest Bright data and refit, on a background thread so
    /// the window stays responsive. Result lands in poll_bright.
    fn start_bright_fetch(&mut self, ctx: &egui::Context) {
        if self.bright_busy() {
            return;
        }
        let (Some(profile), Some(creds)) = (self.profile.clone(), load_bright()) else {
            self.bright_connected = false;
            self.bright_message = Some((
                true,
                vec!["Bright is not connected. Connect your account below to fetch meter data.".to_string()],
            ));
            return;
        };
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(bright_fetch_and_fit(&profile, &creds, BRIGHT_FETCH_DAYS));
            ctx.request_repaint();
        });
        self.bright_rx = Some(rx);
        self.bright_message = None;
        self.confirm_disconnect = false;
    }
    fn poll_bright(&mut self) {
        let Some(rx) = &self.bright_rx else { return };
        let Ok(result) = rx.try_recv() else { return };
        self.bright_rx = None;
        match result {
            Ok(outcome) => {
                let mut lines = outcome.lines;
                match save_learned(&outcome.learned) {
                    Ok(()) => lines.push(
                        "Your house model has been updated and saved on this device.".to_string(),
                    ),
                    Err(e) => lines.push(e),
                }
                self.learned = Some(outcome.learned);
                self.bright_message = Some((false, lines));
            }
            Err(e) => {
                self.bright_message = Some((true, vec![bright_user_error(&e)]));
            }
        }
    }
    /// Connect from the Settings card: save the login on this device,
    /// then fetch and refit straight away.
    fn connect_bright(&mut self, ctx: &egui::Context) {
        if self.draft.bright_user.trim().is_empty() || self.draft.bright_pass.is_empty() {
            self.bright_message = Some((
                true,
                vec!["Enter your Bright username and password to connect.".to_string()],
            ));
            return;
        }
        let creds = BrightCredentials {
            username: self.draft.bright_user.trim().to_string(),
            password: self.draft.bright_pass.clone(),
        };
        self.draft.bright_pass.clear();
        match save_bright(&creds) {
            Ok(()) => {
                self.bright_connected = true;
                self.draft.bright_user.clear();
                self.start_bright_fetch(ctx);
            }
            Err(e) => self.bright_message = Some((true, vec![e])),
        }
    }
    fn disconnect_bright(&mut self) {
        match disconnect_bright() {
            Ok(()) => {
                self.bright_connected = false;
                self.confirm_disconnect = false;
                self.bright_message = Some((
                    false,
                    vec![
                        "Bright disconnected. Your saved login has been removed from this device; your house model is unchanged.".to_string(),
                    ],
                ));
            }
            Err(e) => self.bright_message = Some((true, vec![e])),
        }
    }
    fn finish_onboarding(&mut self, ctx: &egui::Context) {
        match self.draft.to_profile(None) {
            Ok(p) => match save_profile(&p) {
                Ok(()) => {
                    self.status =
                        "Setup saved. Advisory only for the first 1–2 weeks.".to_string();
                    if !self.draft.bright_user.trim().is_empty()
                        && !self.draft.bright_pass.is_empty()
                    {
                        let creds = BrightCredentials {
                            username: self.draft.bright_user.trim().to_string(),
                            password: self.draft.bright_pass.clone(),
                        };
                        match save_bright(&creds) {
                            Ok(()) => {
                                self.bright_connected = true;
                                self.status += " Bright connected — fetching your recent meter data now; see Settings for progress.";
                            }
                            Err(e) => self.status += &format!(" {e}"),
                        }
                        self.draft.bright_pass.clear();
                        self.draft.bright_user.clear();
                    }
                    self.profile = Some(p);
                    self.tab = Tab::Dashboard;
                    if self.bright_connected {
                        // Fetch + refit in the background straight away.
                        self.start_bright_fetch(ctx);
                    }
                }
                Err(e) => self.status = e,
            },
            Err(e) => self.status = e,
        }
    }
}


// ------------------------------------------------------------------- theme
// Mockup approved by Jeff 19 Dec 2026: deep teal + amber on warm
// off-white, purpose first, honest uncertainty.
const TEAL_DARK: egui::Color32 = egui::Color32::from_rgb(10, 46, 40);
const TEAL: egui::Color32 = egui::Color32::from_rgb(18, 92, 74);
const AMBER: egui::Color32 = egui::Color32::from_rgb(242, 168, 59);
const AMBER_SOFT: egui::Color32 = egui::Color32::from_rgb(253, 243, 226);
const BG: egui::Color32 = egui::Color32::from_rgb(238, 242, 238);
const CARD: egui::Color32 = egui::Color32::WHITE;
const INK: egui::Color32 = egui::Color32::from_rgb(24, 38, 34);
const MUTED: egui::Color32 = egui::Color32::from_rgb(96, 112, 105);
const SAGE: egui::Color32 = egui::Color32::from_rgb(168, 190, 175);
const BORDER: egui::Color32 = egui::Color32::from_rgb(214, 224, 216);

fn apply_theme(ctx: &egui::Context) {
    let mut v = egui::Visuals::light();
    v.panel_fill = BG;
    v.window_fill = CARD;
    v.extreme_bg_color = CARD;
    v.faint_bg_color = BG;
    v.override_text_color = Some(INK);
    v.widgets.noninteractive.bg_fill = CARD;
    v.widgets.noninteractive.fg_stroke.color = INK;
    v.widgets.inactive.bg_fill = CARD;
    v.widgets.inactive.weak_bg_fill = CARD;
    v.widgets.inactive.fg_stroke.color = INK;
    v.widgets.hovered.bg_fill = AMBER_SOFT;
    v.widgets.hovered.fg_stroke.color = INK;
    v.widgets.active.bg_fill = AMBER;
    v.widgets.active.fg_stroke.color = INK;
    v.selection.bg_fill = AMBER;
    v.selection.stroke.color = INK;
    for w in [&mut v.widgets.noninteractive, &mut v.widgets.inactive,
              &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.rounding = egui::Rounding::same(10.0);
        w.bg_stroke = egui::Stroke::new(1.0, BORDER);
    }
    v.window_rounding = egui::Rounding::same(14.0);
    ctx.set_visuals(v);
    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = egui::vec2(10.0, 8.0);
    style.spacing.button_padding = egui::vec2(14.0, 8.0);
    use egui::{FontFamily::Proportional, FontId, TextStyle::*};
    style.text_styles = [
        (Heading, FontId::new(28.0, Proportional)),
        (Body, FontId::new(15.0, Proportional)),
        (Button, FontId::new(15.0, Proportional)),
        (Small, FontId::new(12.5, Proportional)),
        (Monospace, FontId::new(14.0, egui::FontFamily::Monospace)),
    ].into();
    ctx.set_style(style);
}

fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::none().fill(CARD).stroke(egui::Stroke::new(1.0, BORDER))
        .rounding(16.0).inner_margin(18.0).show(ui, add).inner
}
fn muted(ui: &mut egui::Ui, text: impl Into<String>) {
    ui.label(egui::RichText::new(text.into()).color(MUTED));
}
fn page_header(ui: &mut egui::Ui, title: &str, subtitle: String) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.heading(title);
            muted(ui, subtitle);
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            egui::Frame::none().fill(CARD).stroke(egui::Stroke::new(1.0, BORDER))
                .rounding(20.0).inner_margin(egui::Margin::symmetric(14.0, 7.0))
                .show(ui, |ui| ui.label("Advisory only — nothing controls your heating"));
        });
    });
}
fn hero(ui: &mut egui::Ui, headline: &str, body: &str, big: String, big_label: &str) {
    egui::Frame::none().fill(TEAL).rounding(18.0).inner_margin(22.0).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_max_width(560.0);
                ui.label(egui::RichText::new(headline).size(26.0).strong().color(egui::Color32::WHITE));
                ui.label(egui::RichText::new(body).color(egui::Color32::from_rgb(205, 226, 216)));
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new(big).size(40.0).strong().color(AMBER));
                    ui.label(egui::RichText::new(big_label).color(egui::Color32::WHITE));
                });
            });
        });
    });
}
fn section_title(ui: &mut egui::Ui, text: &str) {
    ui.label(egui::RichText::new(text).size(18.0).strong());
}
fn logo(ui: &mut egui::Ui, size: f32) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.label(egui::RichText::new("Building").size(size).strong().color(egui::Color32::WHITE));
        ui.label(egui::RichText::new("Manager").size(size).strong().color(AMBER));
    });
}
fn choice_cards<T: Copy + PartialEq>(ui: &mut egui::Ui, label: &str, value: &mut T, options: &[(&str, &str, T)]) {
    ui.label(egui::RichText::new(label).strong());
    // Equal-width grid, fixed height. The old horizontal_wrapped made
    // each card inherit a horizontal layout, so title/description ran
    // inline and cards drifted wider/taller across the row.
    let gap = 10.0;
    let (cols, card_w) = choice_card_grid(ui.available_width(), options.len(), gap);
    for row in options.chunks(cols) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for (name, desc, v) in row {
                let selected = *value == *v;
                let fill = if selected { AMBER_SOFT } else { CARD };
                let stroke = if selected { egui::Stroke::new(2.0, AMBER) } else { egui::Stroke::new(1.0, BORDER) };
                let resp = ui.allocate_ui_with_layout(
                    egui::vec2(card_w, 92.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        egui::Frame::none().fill(fill).stroke(stroke).rounding(12.0)
                            .inner_margin(12.0).show(ui, |ui| {
                                ui.set_min_size(egui::vec2(card_w - 24.0, 68.0));
                                ui.set_max_width(card_w - 24.0);
                                ui.vertical(|ui| {
                                    ui.label(egui::RichText::new(*name).strong());
                                    if !desc.is_empty() { muted(ui, *desc); }
                                });
                            });
                    },
                ).response.interact(egui::Sense::click());
                if resp.clicked() { *value = *v; }
            }
        });
    }
}

// ------------------------------------------------------------------ widgets

fn choice_card_grid(avail: f32, count: usize, gap: f32) -> (usize, f32) {
    let cols = ((avail + gap) / (170.0 + gap)).floor().max(1.0) as usize;
    let cols = cols.min(count.max(1));
    (cols, (avail - gap * (cols as f32 - 1.0)) / cols as f32)
}
fn choice<T: Copy + PartialEq>(ui: &mut egui::Ui, label: &str, value: &mut T, options: &[(&str, T)]) {
    ui.horizontal_wrapped(|ui| {
        ui.label(label);
        for (name, v) in options {
            ui.selectable_value(value, *v, *name);
        }
    });
}

impl App {
    fn wizard_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let steps = WizardStep::all();
        let step = steps[self.wizard_step.min(steps.len() - 1)];
        muted(ui, format!("SETUP · STEP {} OF {}", self.wizard_step + 1, steps.len()));
        ui.add(egui::ProgressBar::new((self.wizard_step + 1) as f32 / steps.len() as f32)
            .fill(AMBER).desired_height(8.0));
        ui.add_space(10.0);
        ui.heading(step.title());
        // The shared step help mentions fallbacks this app does not
        // offer; word the Bright step for the GUI.
        muted(ui, if step == WizardStep::SmartMeter {
            "Connect your Bright account and half-hourly meter data arrive automatically — that is how the house learns itself. No Bright account? Skip this step; you can connect later in Settings.".to_string()
        } else {
            step.help().to_string()
        });
        ui.add_space(8.0);
        let d = &mut self.draft;
        match step {
            WizardStep::Postcode => {
                ui.label("Your postcode (e.g. SW1A 1AA):");
                ui.text_edit_singleline(&mut d.postcode);
                if !d.postcode.trim().is_empty() {
                    match Postcode::parse(&d.postcode) {
                        Ok(pc) => ui.label(format!("✓ {pc}")),
                        Err(e) => ui.colored_label(egui::Color32::RED, e),
                    };
                }
                ui.label("Stays on this device; only map coordinates go to the weather service.");
            }
            WizardStep::House => {
                choice_cards(ui, "House type", &mut d.house_type, &[
                    ("Detached", "All walls exposed to outside air", HouseType::Detached),
                    ("Semi-detached", "One shared wall", HouseType::SemiDetached),
                    ("Terraced", "Neighbours on both sides", HouseType::Terraced),
                    ("Flat", "Neighbours above/below too", HouseType::Flat),
                    ("Bungalow", "All rooms on one floor", HouseType::Bungalow),
                ]);
                choice(ui, "Built:", &mut d.age, &[
                    ("Before 1930", AgeBand::Pre1930),
                    ("1930–64", AgeBand::From1930To1964),
                    ("1965–80", AgeBand::From1965To1980),
                    ("1981–2002", AgeBand::From1981To2002),
                    ("After 2002", AgeBand::Post2002),
                ]);
                ui.add(egui::Slider::new(&mut d.bedrooms, 0..=8).text("Bedrooms"));
                ui.checkbox(&mut d.area_known, "I know the floor area");
                if d.area_known {
                    ui.add(egui::Slider::new(&mut d.floor_area_m2, 25.0..=400.0).text("Floor area m²"));
                } else {
                    ui.label(format!(
                        "Estimated floor area: {:.0} m²",
                        HouseProfile::estimate_floor_area(d.bedrooms, d.house_type)
                    ));
                }
            }
            WizardStep::WallsInsulation => {
                choice(ui, "Walls:", &mut d.walls, &[
                    ("Solid, uninsulated", Walls::SolidUninsulated),
                    ("Solid, insulated", Walls::SolidInsulated),
                    ("Cavity, unfilled", Walls::CavityUnfilled),
                    ("Cavity, filled", Walls::CavityFilled),
                    ("Modern insulated", Walls::ModernInsulated),
                ]);
                ui.checkbox(&mut d.loft_insulated, "Loft insulated");
                ui.checkbox(&mut d.double_glazed, "Double glazed");
            }
            WizardStep::Heating => {
                choice(ui, "Heating:", &mut d.heating, &[
                    ("Gas boiler", Heating::GasBoiler),
                    ("Oil boiler", Heating::OilBoiler),
                    ("Heat pump", Heating::HeatPump),
                    ("Storage heaters", Heating::StorageHeaters),
                    ("Direct electric", Heating::DirectElectric),
                ]);
            }
            WizardStep::PeoplePets => {
                ui.add(egui::Slider::new(&mut d.comfort_c, MIN_SETPOINT_C..=MAX_SETPOINT_C).text("Comfort °C"));
                ui.add(egui::Slider::new(&mut d.night_setback_c, MIN_SETPOINT_C..=MAX_SETPOINT_C).text("Night °C"));
                ui.add(egui::Slider::new(&mut d.away_c, MIN_SETPOINT_C..=MAX_SETPOINT_C).text("Away °C"));
                ui.checkbox(&mut d.pet_home_alone, "Pet home alone (shallower setback)");
            }
            WizardStep::Tariff => {
                if ui.button("Use UK price-cap average for my heating").clicked() {
                    let cap = Tariff::uk_default_for(d.heating);
                    d.tariff_flat_p = cap.average_rate_p_per_kwh();
                    d.tariff_standing_p = cap.standing_charge_p_per_day;
                    d.tariff_label = cap.label;
                }
                ui.add(egui::Slider::new(&mut d.tariff_flat_p, 0.0..=60.0).text("Unit rate p/kWh"));
                ui.add(egui::Slider::new(&mut d.tariff_standing_p, 0.0..=120.0).text("Standing charge p/day"));
                ui.label(&d.tariff_label);
                muted(ui, "Flat rate here. On a time-of-use tariff, enter your average unit rate for now.");
            }
            WizardStep::SmartMeter => {
                if self.bright_connected {
                    egui::Frame::none().fill(AMBER_SOFT).stroke(egui::Stroke::new(1.0, AMBER))
                        .rounding(12.0).inner_margin(12.0).show(ui, |ui| {
                            ui.label(egui::RichText::new("Bright connected").strong().color(TEAL));
                            muted(ui, "Your Bright account is already connected on this device. Leave the fields below blank to keep using it, or enter a different login to replace it. You can disconnect any time in Settings.");
                        });
                }
                ui.label("Bright username (email):");
                ui.text_edit_singleline(&mut d.bright_user);
                ui.label("Bright password:");
                ui.add(egui::TextEdit::singleline(&mut d.bright_pass).password(true));
                muted(ui, "Your login is stored only on this device and sent only to Bright over a secure connection. Leave blank to skip — you can connect later in Settings. When setup finishes, BuildingManager fetches your recent meter data and fits your house model automatically.");
            }
            WizardStep::SensorsOptional => {
                ui.label("No sensors needed to start. Learning is slower without room temperatures, and the app says so plainly until the model earns better.");
            }
            WizardStep::Review => match d.to_profile(None) {
                Ok(p) => {
                    for line in p.review_lines() {
                        ui.label(format!("• {line}"));
                    }
                }
                Err(e) => {
                    ui.colored_label(egui::Color32::RED, e);
                }
            },
        }
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            if self.wizard_step > 0 && ui.button("← Back").clicked() {
                self.wizard_step -= 1;
            }
            let postcode_ok = Postcode::parse(&self.draft.postcode).is_ok();
            if self.wizard_step + 1 < steps.len() {
                let next = ui.add_enabled(
                    step != WizardStep::Postcode || postcode_ok,
                    egui::Button::new("Next →"),
                );
                if next.clicked() {
                    self.wizard_step += 1;
                }
                if step == WizardStep::Postcode && !postcode_ok {
                    ui.label("Enter your postcode to continue.");
                }
            } else if ui
                .add_enabled(postcode_ok, egui::Button::new("Save and start learning"))
                .clicked()
            {
                self.finish_onboarding(ctx);
            }
        });
        if !self.status.is_empty() {
            ui.label(&self.status);
        }
        ui.add_space(14.0);
        card(ui, |ui| muted(ui, "What happens next? A few questions about walls, heating and tariff, then a two-week learning period. Early estimates carry ±30% uncertainty, shown plainly until the model earns better."));
    }

    fn dashboard_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(p) = self.profile.clone() else { return };
        let (model, learning) = self.model_learning(&p);
        let outlook = advisory_outlook_with_learning(&p, &model, &self.forecast, &learning);
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.heading("Your heating, advised");
                muted(ui, format!("{} · {} · {}", p.house_type_label(), p.postcode,
                    if self.forecast_note.starts_with("Live") { "Live forecast" } else { "Synthetic weather" }));
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                egui::Frame::none().fill(CARD).stroke(egui::Stroke::new(1.0, BORDER))
                    .rounding(20.0).inner_margin(egui::Margin::symmetric(14.0, 7.0))
                    .show(ui, |ui| ui.label("Advisory only — nothing controls your heating"));
            });
        });
        // Hero
        egui::Frame::none().fill(TEAL).rounding(18.0).inner_margin(22.0).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_max_width(560.0);
                    ui.label(egui::RichText::new("Warm when you wake, without heating the house all night.")
                        .size(26.0).strong().color(egui::Color32::WHITE));
                    ui.label(egui::RichText::new("BuildingManager fits a thermal model to your home, checks the forecast, and works backwards from the temperature you want.")
                        .color(egui::Color32::from_rgb(205, 226, 216)));
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.vertical(|ui| {
                        ui.label(egui::RichText::new(format!("£{:.2}", outlook.advisory_cost_gbp))
                            .size(40.0).strong().color(AMBER));
                        ui.label(egui::RichText::new("advised heating this week").color(egui::Color32::WHITE));
                        ui.label(egui::RichText::new(format!("{:.0} kWh · dumb timer £{:.2}",
                            outlook.advisory_fuel_kwh, outlook.dumb_cost_gbp))
                            .color(egui::Color32::from_rgb(205, 226, 216)));
                    });
                });
            });
        });
        ui.horizontal(|ui| {
            if ui.add_enabled(self.forecast_rx.is_none(), egui::Button::new("Fetch live forecast")).clicked() {
                self.start_fetch(ctx);
            }
            muted(ui, self.forecast_note.clone());
        });
        if self.bright_busy() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Fetching your latest Bright meter data and refitting your house model…");
            });
        }
        if let Some(l) = &self.learned {
            muted(ui, format!("Learned model: {} ({})", l.status, l.source));
        }
        // Chart + timeline
        ui.columns(2, |cols| {
            card(&mut cols[0], |ui| {
                ui.label(egui::RichText::new("Next 7 days: advised plan vs dumb timer").size(18.0).strong());
                let saving_line = if outlook.saving_gbp >= 0.0 {
                    format!("Daily heating cost. This week the advised plan saves £{:.2} ({:.0}%).", outlook.saving_gbp, outlook.saving_pct)
                } else {
                    format!("Daily heating cost. This week the advised plan is £{:.2} more — the model is still learning, so we show that honestly rather than invent a saving.", -outlook.saving_gbp)
                };
                muted(ui, saving_line);
                let max_cost = outlook.days.iter().map(|d| d.advisory_unit_cost_gbp.max(d.dumb_unit_cost_gbp))
                    .fold(0.01f64, f64::max);
                let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 190.0), egui::Sense::hover());
                let painter = ui.painter_at(rect);
                let baseline = rect.bottom() - 34.0;
                painter.line_segment([egui::pos2(rect.left(), baseline), egui::pos2(rect.right(), baseline)],
                    egui::Stroke::new(1.0, BORDER));
                let n = outlook.days.len().max(1) as f32;
                let slot = rect.width() / n;
                for (i, day) in outlook.days.iter().enumerate() {
                    let cx = rect.left() + slot * (i as f32 + 0.5);
                    for (j, (cost, colour)) in [(day.advisory_unit_cost_gbp, AMBER), (day.dumb_unit_cost_gbp, SAGE)].iter().enumerate() {
                        let h = ((cost / max_cost) as f32) * (baseline - rect.top() - 8.0);
                        let x = cx - 22.0 + j as f32 * 24.0;
                        painter.rect_filled(egui::Rect::from_min_max(
                            egui::pos2(x, baseline - h), egui::pos2(x + 20.0, baseline)),
                            egui::Rounding { nw: 5.0, ne: 5.0, sw: 0.0, se: 0.0 }, *colour);
                    }
                    painter.text(egui::pos2(cx, baseline + 8.0), egui::Align2::CENTER_TOP,
                        day.date.get(5..).unwrap_or(&day.date),
                        egui::FontId::proportional(11.0), MUTED);
                    painter.text(egui::pos2(cx, baseline + 22.0), egui::Align2::CENTER_TOP,
                        format!("£{:.2}", day.advisory_unit_cost_gbp),
                        egui::FontId::proportional(11.0), INK);
                }
                ui.horizontal(|ui| {
                    ui.colored_label(AMBER, "■"); ui.label("Advised");
                    ui.colored_label(SAGE, "■"); ui.label("Dumb timer");
                });
            });
            card(&mut cols[1], |ui| {
                ui.label(egui::RichText::new("Today's heating plan").size(18.0).strong());
                if let Some(day) = outlook.days.first() {
                    muted(ui, format!("Outside {:.0}–{:.0}°C · target {:.1}°C at wake-up",
                        day.outside_min_c, day.outside_max_c, day.indoor_at_wake_c));
                    let rows: Vec<(String, String, String)> = vec![
                        (day.morning_start.clone().unwrap_or_else(|| "—".into()),
                         "Heating on".into(),
                         "Walls warm slowly — early, gentle start.".into()),
                        ("07:00".into(), format!("Wake to {:.1}°C", day.indoor_at_wake_c),
                         "Thermostat room at target; other rooms may differ.".into()),
                        (day.evening_start.clone().unwrap_or_else(|| "—".into()),
                         "Afternoon top-up".into(),
                         "Before the evening temperature drop.".into()),
                    ];
                    for (time, title, desc) in rows {
                        egui::Frame::none().fill(BG).rounding(12.0).inner_margin(12.0).show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new(time).strong().color(TEAL));
                                ui.vertical(|ui| {
                                    ui.label(egui::RichText::new(title).strong());
                                    muted(ui, desc);
                                });
                            });
                        });
                    }
                    egui::Frame::none().fill(AMBER_SOFT).stroke(egui::Stroke::new(1.0, AMBER))
                        .rounding(12.0).inner_margin(12.0).show(ui, |ui| {
                            ui.label("Why so early? Starting later would need a hotter, longer burn to catch up.");
                        });
                }
            });
        });
        // Week table
        card(ui, |ui| {
            ui.label(egui::RichText::new("The week ahead").size(18.0).strong());
            egui::Grid::new("days").striped(true).spacing([28.0, 8.0]).show(ui, |ui| {
                for h in ["Day", "Outside", "Heat from", "Indoor at wake", "Fuel", "Cost"] {
                    ui.label(egui::RichText::new(h).strong().color(MUTED));
                }
                ui.end_row();
                for day in &outlook.days {
                    ui.label(&day.date);
                    ui.label(format!("{:.0}–{:.0}°C", day.outside_min_c, day.outside_max_c));
                    ui.label(format!("{} · {}",
                        day.morning_start.as_deref().unwrap_or("—"),
                        day.evening_start.as_deref().unwrap_or("—")));
                    ui.label(format!("{:.1}°C", day.indoor_at_wake_c));
                    ui.label(format!("{:.0} kWh", day.advisory_fuel_kwh));
                    ui.label(egui::RichText::new(format!("£{:.2}", day.advisory_unit_cost_gbp)).strong());
                    ui.end_row();
                }
            });
            muted(ui, format!("Tariff: {} · Estimates ±{:.0}% while learning · Edit tariff from your bill in Settings",
                outlook.tariff_description, outlook.uncertainty_pct));
            for note in &outlook.notes {
                muted(ui, note.clone());
            }
        });
    }

    fn rooms_ui(&mut self, ui: &mut egui::Ui) {
        let Some(p) = self.profile.clone() else { return };
        let (model, learning) = self.model_learning(&p);
        page_header(ui, "Rooms, room by room",
            format!("{} · {} · assumed split, not measurements", p.house_type_label(), p.postcode));
        match run_rooms(&p, &model, &self.forecast) {
            Ok(summaries) => {
                let coldest = summaries.iter().map(|r| r.min_c).fold(f64::MAX, f64::min);
                let frost = summaries.iter().filter(|r| r.frost_risk).count();
                hero(ui, "Which rooms run cold?",
                    "The whole-house model split by assumed room shares, gains and coupling — useful for spotting cold corners, honest that these are assumptions until room sensors say otherwise.",
                    format!("{coldest:.1}°C"), "coldest room this week (assumed)");
                ui.columns(2, |cols| {
                    card(&mut cols[0], |ui| {
                        section_title(ui, "Room temperatures this week");
                        muted(ui, "Simulated on the dumb timer, thermostat in the first room.");
                        egui::Grid::new("rooms").striped(true).spacing([22.0, 8.0]).show(ui, |ui| {
                            for h in ["Room", "Min", "Max", "End", "Below setpoint", "Cools in ~"] {
                                ui.label(egui::RichText::new(h).strong().color(MUTED));
                            }
                            ui.end_row();
                            // Slice 16: per-room time constants from
                            // the (possibly separated) shares.
                            let taus = room_time_constants(&model, &p.rooms);
                            for r in &summaries {
                                ui.label(egui::RichText::new(&r.name).strong());
                                ui.label(format!("{:.1}°C", r.min_c));
                                ui.label(format!("{:.1}°C", r.max_c));
                                ui.label(format!("{:.1}°C", r.final_c));
                                ui.label(r.hours_below_setpoint.map(|h| format!("{h:.0} h")).unwrap_or_else(|| "—".into()));
                                ui.label(taus.iter().find(|t| t.name == r.name)
                                    .and_then(|t| t.tau_hours)
                                    .map(|tau| format!("{tau:.0} h"))
                                    .unwrap_or_else(|| "—".into()));
                                ui.end_row();
                            }
                        });
                    });
                    card(&mut cols[1], |ui| {
                        section_title(ui, "What to watch");
                        if frost > 0 {
                            egui::Frame::none().fill(AMBER_SOFT).stroke(egui::Stroke::new(1.0, AMBER))
                                .rounding(12.0).inner_margin(12.0).show(ui, |ui| {
                                    ui.label(egui::RichText::new(format!("Frost risk in {frost} room(s)")).strong());
                                    muted(ui, "Assumed split — check pipes and plants in the coldest rooms on the coldest night.");
                                });
                        } else {
                            egui::Frame::none().fill(BG).rounding(12.0).inner_margin(12.0).show(ui, |ui| {
                                ui.label(egui::RichText::new("No frost risk this week").strong());
                                muted(ui, "On the assumed split. Real rooms may differ.");
                            });
                        }
                        for r in &summaries {
                            egui::Frame::none().fill(BG).rounding(12.0).inner_margin(12.0).show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(egui::RichText::new(&r.name).strong().color(TEAL));
                                    muted(ui, format!("{:.1}–{:.1}°C{}", r.min_c, r.max_c,
                                        if r.frost_risk { " · frost risk" } else { "" }));
                                });
                            });
                        }
                    });
                });
                // Editable room selection: radio picks the room, sliders
                // edit its assumed shares/gain, Save normalises shares
                // to sum to 1 and persists to the local profile.
                card(ui, |ui| {
                    section_title(ui, "Edit a room (assumed split)");
                    muted(ui, "Select a room, adjust its share of heat loss, thermal mass and radiators, then save. Shares are normalised to add up to 100%. Thermal mass usually follows heat loss; heavy stone/brick rooms hold more.");
                    if let Some(profile) = self.profile.as_mut() {
                        if self.selected_room >= profile.rooms.len() { self.selected_room = 0; }
                        ui.horizontal_wrapped(|ui| {
                            for (i, room) in profile.rooms.iter().enumerate() {
                                if ui.radio(self.selected_room == i, &room.name).clicked() {
                                    self.selected_room = i;
                                }
                            }
                        });
                        if let Some(room) = profile.rooms.get_mut(self.selected_room) {
                            ui.horizontal(|ui| {
                                ui.label("Room name:");
                                ui.text_edit_singleline(&mut room.name);
                            });
                            let mut house_pct = room.house_share * 100.0;
                            if ui.add(egui::Slider::new(&mut house_pct, 1.0..=80.0).text("Share of heat loss %")).changed() {
                                room.house_share = house_pct / 100.0;
                            }
                            let mut mass_pct = room.thermal_mass_share * 100.0;
                            if ui.add(egui::Slider::new(&mut mass_pct, 1.0..=80.0).text("Share of thermal mass %")).changed() {
                                room.thermal_mass_share = mass_pct / 100.0;
                            }
                            let mut heat_pct = room.heating_share * 100.0;
                            if ui.add(egui::Slider::new(&mut heat_pct, 0.0..=80.0).text("Share of radiators %")).changed() {
                                room.heating_share = heat_pct / 100.0;
                            }
                            ui.add(egui::Slider::new(&mut room.internal_gain_w, -500.0..=1000.0).text("Internal gain W"));
                            let mut has_setpoint = room.setpoint_c.is_some();
                            if ui.checkbox(&mut has_setpoint, "Reporting setpoint").changed() {
                                room.setpoint_c = if has_setpoint { Some(19.0) } else { None };
                            }
                            if let Some(sp) = room.setpoint_c.as_mut() {
                                ui.add(egui::Slider::new(sp, 10.0..=25.0).text("Setpoint °C"));
                            }
                        }
                        if ui.button("Save room shares").clicked() {
                            match normalise_room_shares(&profile.rooms) {
                                Ok(rooms) => {
                                    profile.rooms = rooms;
                                    match save_profile(profile) {
                                        Ok(()) => self.room_status = "Room shares saved.".to_string(),
                                        Err(e) => self.room_status = e,
                                    }
                                }
                                Err(e) => self.room_status = e,
                            }
                        }
                        if !self.room_status.is_empty() { ui.label(&self.room_status); }
                    }
                });
                card(ui, |ui| muted(ui, format!(
                    "Honest labels: room shares, gains and coupling are assumptions, not measurements. Whole-house uncertainty ±{:.0}% applies to every room figure, but it does not include room heat-loss/thermal-mass share uncertainty. 'Cools in' is each room's assumed time constant on its own heat loss (coupling excluded) — a thermal-mass share above the heat-loss share means a slower, heavier room. Whole-house advice remains the default.",
                    learning.uncertainty_pct)));
            }
            Err(e) => { ui.colored_label(egui::Color32::RED, e); }
        }
    }

    fn suggestions_ui(&mut self, ui: &mut egui::Ui) {
        let Some(p) = self.profile.clone() else { return };
        let (model, learning) = self.model_learning(&p);
        page_header(ui, "Suggestions",
            format!("{} · {} · bounded, suggestion only", p.house_type_label(), p.postcode));
        let outlook = advisory_outlook_with_learning(&p, &model, &self.forecast, &learning);
        let inputs_alert = alert_inputs_from_outlook(&p, &outlook, now_epoch_hours());
        let (alerts, _state) = evaluate_alerts(&p.alerts, &inputs_alert, &AlertState::default());
        let firing: Vec<AlertKind> = alerts.iter().map(|a| a.kind).collect();
        let summaries = run_rooms(&p, &model, &self.forecast).unwrap_or_default();
        let inputs = suggestion_inputs_from(&p, &outlook, self.learned.as_ref(), &firing, &summaries, None, now_epoch_hours());
        let (suggestions, _entries) = evaluate_suggestions(&inputs, &SuggestionLog::default());
        hero(ui, "Small changes, with the evidence shown.",
            "Deterministic rules over advisory, alerts, learning, tariff and rooms. No LLM or network decides these, and previewing records nothing.",
            format!("{}", suggestions.len()), if suggestions.len() == 1 { "suggestion right now" } else { "suggestions right now" });
        if suggestions.is_empty() {
            card(ui, |ui| {
                section_title(ui, "No suggestions right now");
                muted(ui, "Nothing crosses a rule threshold this week. That is a result, not a gap — check back as the forecast and learning change.");
            });
        }
        for s in &suggestions {
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.colored_label(AMBER, "●");
                    ui.label(egui::RichText::new(&s.title).size(18.0).strong());
                });
                ui.label(&s.body);
                egui::Frame::none().fill(BG).rounding(12.0).inner_margin(12.0).show(ui, |ui| {
                    ui.label(egui::RichText::new("Evidence").strong().color(TEAL));
                    muted(ui, s.evidence.clone());
                    ui.label(egui::RichText::new("Uncertainty").strong().color(TEAL));
                    muted(ui, s.uncertainty_label.clone());
                });
            });
        }
        card(ui, |ui| muted(ui, "Advisory only — suggestions never control your heating, and ignoring one carries no penalty in the app."));
    }

    fn settings_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        page_header(ui, "Settings", "Saved on this device".to_string());
        hero(ui, "Your house, your numbers.",
            "Postcode, comfort temperatures and tariff drive every estimate. Edit them from your bill and your own comfort — nothing here is a hidden default.",
            format!("{:.1}°C", self.draft.comfort_c), "comfort temperature");
        card(ui, |ui| {
        section_title(ui, "House and comfort");
        ui.label("Postcode (your own — never a default):");
        ui.text_edit_singleline(&mut self.draft.postcode);
        let d = &mut self.draft;
        choice(ui, "Type:", &mut d.house_type, &[
            ("Detached", HouseType::Detached),
            ("Semi", HouseType::SemiDetached),
            ("Terraced", HouseType::Terraced),
            ("Flat", HouseType::Flat),
            ("Bungalow", HouseType::Bungalow),
        ]);
        choice(ui, "Heating:", &mut d.heating, &[
            ("Gas boiler", Heating::GasBoiler),
            ("Oil boiler", Heating::OilBoiler),
            ("Heat pump", Heating::HeatPump),
            ("Storage heaters", Heating::StorageHeaters),
            ("Direct electric", Heating::DirectElectric),
        ]);
        ui.add(egui::Slider::new(&mut d.comfort_c, MIN_SETPOINT_C..=MAX_SETPOINT_C).text("Comfort °C"));
        ui.add(egui::Slider::new(&mut d.night_setback_c, MIN_SETPOINT_C..=MAX_SETPOINT_C).text("Night °C"));
        ui.add(egui::Slider::new(&mut d.away_c, MIN_SETPOINT_C..=MAX_SETPOINT_C).text("Away °C"));
        ui.checkbox(&mut d.pet_home_alone, "Pet home alone");
        ui.add(egui::Slider::new(&mut d.tariff_flat_p, 0.0..=60.0).text("Unit rate p/kWh"));
        ui.add(egui::Slider::new(&mut d.tariff_standing_p, 0.0..=120.0).text("Standing charge p/day"));
        ui.label(&d.tariff_label);
        muted(ui, "Flat rate here. On a time-of-use tariff, enter your average unit rate for now.");
        ui.horizontal(|ui| {
            if ui.button("Save settings").clicked() {
                match self.draft.to_profile(self.profile.as_ref()) {
                    Ok(p) => match save_profile(&p) {
                        Ok(()) => {
                            self.status = "Settings saved.".to_string();
                            self.profile = Some(p);
                        }
                        Err(e) => self.status = e,
                    },
                    Err(e) => self.status = e,
                }
            }
            if ui.button("Re-run onboarding wizard").clicked() {
                self.profile = None;
                self.wizard_step = 0;
                self.draft = Draft::default();
                self.bright_message = None;
                self.confirm_disconnect = false;
            }
        });
        if !self.status.is_empty() {
            ui.label(&self.status);
        }
        });
        self.bright_card_ui(ui, ctx);
    }

    /// Smart meter (Bright) card: connect, fetch latest data and
    /// refit, or disconnect — all inside the app.
    fn bright_card_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let busy = self.bright_busy();
        card(ui, |ui| {
            ui.horizontal(|ui| {
                section_title(ui, "Smart meter (Bright)");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if self.bright_connected {
                        ui.label(egui::RichText::new("● Bright connected").strong().color(TEAL));
                    } else {
                        ui.label(egui::RichText::new("○ Not connected").color(MUTED));
                    }
                });
            });
            if self.bright_connected {
                muted(ui, "Your Bright login is stored only on this device and sent only to Bright over a secure connection. Fetching brings in your recent half-hourly meter data and refits your house model.");
                ui.horizontal(|ui| {
                    if ui.add_enabled(!busy, egui::Button::new("Fetch latest data & refit")).clicked() {
                        self.start_bright_fetch(ctx);
                    }
                    if !self.confirm_disconnect
                        && ui.add_enabled(!busy, egui::Button::new("Disconnect")).clicked()
                    {
                        self.confirm_disconnect = true;
                    }
                });
                if self.confirm_disconnect && !busy {
                    egui::Frame::none().fill(AMBER_SOFT).stroke(egui::Stroke::new(1.0, AMBER))
                        .rounding(12.0).inner_margin(12.0).show(ui, |ui| {
                            ui.label(egui::RichText::new("Disconnect Bright?").strong());
                            muted(ui, "Your saved login will be removed from this device and meter data will stop arriving. Your house model stays as it is, and you can reconnect any time.");
                            ui.horizontal(|ui| {
                                if ui.button("Yes, disconnect").clicked() {
                                    self.disconnect_bright();
                                }
                                if ui.button("Cancel").clicked() {
                                    self.confirm_disconnect = false;
                                }
                            });
                        });
                }
            } else {
                muted(ui, "Connect your Bright account and half-hourly meter data arrive automatically — that is how the house learns itself. Your login is stored only on this device and sent only to Bright over a secure connection.");
                ui.label("Bright username (email):");
                ui.add_enabled(!busy, egui::TextEdit::singleline(&mut self.draft.bright_user));
                ui.label("Bright password:");
                ui.add_enabled(!busy, egui::TextEdit::singleline(&mut self.draft.bright_pass).password(true));
                let can_connect = !busy
                    && !self.draft.bright_user.trim().is_empty()
                    && !self.draft.bright_pass.is_empty();
                if ui.add_enabled(can_connect, egui::Button::new("Connect Bright")).clicked() {
                    self.connect_bright(ctx);
                }
                if !can_connect && !busy {
                    muted(ui, "Enter your Bright username and password to connect.");
                }
            }
            if busy {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(format!(
                        "Fetching the last {BRIGHT_FETCH_DAYS} days from Bright and refitting your house model…"
                    ));
                });
            }
            if let Some((is_error, lines)) = &self.bright_message {
                let (fill, stroke) = if *is_error {
                    (egui::Color32::from_rgb(253, 236, 232), egui::Color32::from_rgb(214, 120, 100))
                } else {
                    (AMBER_SOFT, AMBER)
                };
                egui::Frame::none().fill(fill).stroke(egui::Stroke::new(1.0, stroke))
                    .rounding(12.0).inner_margin(12.0).show(ui, |ui| {
                        ui.label(egui::RichText::new(if *is_error {
                            "Bright fetch did not complete"
                        } else {
                            "Bright"
                        }).strong().color(if *is_error {
                            egui::Color32::from_rgb(150, 50, 35)
                        } else {
                            TEAL
                        }));
                        for line in lines {
                            ui.label(line);
                        }
                    });
            }
        });
    }
}

/// Multi-room run over the forecast week, same thermostat logic as
/// bm-desktop's rooms card: dumb timer, thermostat in first room.
fn run_rooms(
    profile: &HouseProfile,
    whole: &ThermalModel,
    forecast: &Forecast,
) -> Result<Vec<RoomSummary>, String> {
    let model = MultiRoomModel::from_room_shares_and_couplings(
        whole,
        &profile.rooms,
        &profile.room_couplings,
    )?;
    let outdoor: Vec<f64> = forecast.hourly.iter().map(|h| h.temp_c).collect();
    let initial = vec![profile.night_setback_c; model.rooms.len()];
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
            (model.total_ua_w_per_k() * (target - t_out)
                + whole.c_j_per_k * (target - front).max(0.0) / 3600.0)
                .clamp(0.0, profile.heating.typical_output_watts())
        };
        heating_w.push(q);
        temps = model.step(&temps, *t_out, q, 1.0)?;
    }
    let sim = model.simulate(&initial, &outdoor, &heating_w, 1.0)?;
    Ok(model.summarise(&sim, profile.alerts.frost_threshold_c))
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        apply_theme(ctx);
        self.poll_fetch();
        self.poll_bright();
        if self.profile.is_none() {
            egui::SidePanel::left("onboarding-brand").exact_width(380.0)
                .frame(egui::Frame::none().fill(TEAL_DARK).inner_margin(36.0))
                .show(ctx, |ui| {
                    logo(ui, 26.0);
                    ui.add_space(60.0);
                    ui.label(egui::RichText::new("Your house,
learning to heat
itself well.")
                        .size(38.0).strong().color(egui::Color32::WHITE));
                    ui.add_space(12.0);
                    ui.label(egui::RichText::new("BuildingManager learns how quickly your home warms and cools, then advises heating times that hit your comfort target without waste.")
                        .size(16.0).color(egui::Color32::from_rgb(190, 212, 201)));
                    ui.add_space(50.0);
                    for line in ["Advisory only — it never controls your boiler",
                                 "Honest uncertainty while it learns",
                                 "Your data stays on this device"] {
                        ui.horizontal(|ui| {
                            ui.colored_label(AMBER, "●");
                            ui.label(egui::RichText::new(line).color(egui::Color32::WHITE));
                        });
                        ui.add_space(8.0);
                    }
                });
            egui::CentralPanel::default().show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.set_max_width(760.0);
                    self.wizard_ui(ui, ctx);
                });
            });
            return;
        }
        egui::SidePanel::left("sidebar").exact_width(230.0)
            .frame(egui::Frame::none().fill(TEAL_DARK).inner_margin(20.0))
            .show(ctx, |ui| {
                logo(ui, 22.0);
                ui.add_space(6.0);
                ui.label(egui::RichText::new("Learns how your house heats and cools, then advises when to run the heating.")
                    .color(egui::Color32::from_rgb(190, 212, 201)));
                ui.add_space(24.0);
                for (tab, name) in [(Tab::Dashboard, "Dashboard"), (Tab::Rooms, "Rooms"),
                                    (Tab::Suggestions, "Suggestions"), (Tab::Settings, "Settings")] {
                    let selected = self.tab == tab;
                    let btn = egui::Button::new(egui::RichText::new(name)
                        .color(if selected { INK } else { egui::Color32::WHITE }).strong())
                        .fill(if selected { AMBER } else { TEAL_DARK })
                        .stroke(egui::Stroke::NONE).rounding(10.0)
                        .min_size(egui::vec2(ui.available_width(), 40.0));
                    if ui.add(btn).clicked() { self.tab = tab; }
                    ui.add_space(6.0);
                }
                ui.add_space(30.0);
                if let Some(p) = self.profile.clone() {
                    let (_, learning) = self.model_learning(&p);
                    egui::Frame::none().fill(egui::Color32::from_rgb(16, 66, 56))
                        .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(38, 96, 82)))
                        .rounding(14.0).inner_margin(14.0).show(ui, |ui| {
                            ui.label(egui::RichText::new("Learning your house").strong().color(egui::Color32::WHITE));
                            let frac = (1.0 - learning.uncertainty_pct / 40.0).clamp(0.05, 1.0) as f32;
                            ui.add(egui::ProgressBar::new(frac).fill(AMBER).desired_height(8.0));
                            ui.label(egui::RichText::new(format!("Estimates ±{:.0}%. Accuracy improves as meter and temperature data arrive.", learning.uncertainty_pct))
                                .color(egui::Color32::from_rgb(190, 212, 201)));
                        });
                }
            });
        egui::CentralPanel::default().show(ctx, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| match self.tab {
                Tab::Dashboard => self.dashboard_ui(ui, ctx),
                Tab::Rooms => self.rooms_ui(ui),
                Tab::Suggestions => self.suggestions_ui(ui),
                Tab::Settings => self.settings_ui(ui, ctx),
            });
        });
    }
}

fn main() -> eframe::Result<()> {
    // Headless smoke path for CI/screenshot checks: build the app state
    // and run the core computations without opening a window.
    if std::env::args().any(|a| a == "--headless-check") {
        let app = App::new();
        let draft_ok = Draft::default().postcode.is_empty();
        println!(
            "bm-gui headless check: profile={}, postcode-starts-empty={}, forecast-hours={}",
            app.profile.is_some(),
            draft_ok,
            app.forecast.hourly.len()
        );
        return Ok(());
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 840.0])
            .with_title("BuildingManager"),
        ..Default::default()
    };
    eframe::run_native(
        "BuildingManager",
        options,
        Box::new(|_cc| Ok(Box::new(App::new()))),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choice_cards_equal_width_grid() {
        let (cols, w) = choice_card_grid(1000.0, 5, 10.0);
        assert_eq!(cols, 5);
        assert!((w * 5.0 + 40.0 - 1000.0).abs() < 0.01);
        let (cols, w) = choice_card_grid(400.0, 5, 10.0);
        assert_eq!(cols, 2);
        assert!((w - 195.0).abs() < 0.01);
    }
    #[test]
    fn room_editor_shares_normalise() {
        let mut rooms = sample_room_shares();
        rooms[0].house_share = 0.9;
        rooms[0].heating_share = 0.9;
        let n = normalise_room_shares(&rooms).unwrap();
        assert!((n.iter().map(|r| r.house_share).sum::<f64>() - 1.0).abs() < 1e-9);
        assert!((n.iter().map(|r| r.heating_share).sum::<f64>() - 1.0).abs() < 1e-9);
    }
    #[test]
    fn postcode_starts_empty_never_hardcoded() {
        assert!(Draft::default().postcode.is_empty());
        assert!(Draft::default().to_profile(None).is_err());
    }

    #[test]
    fn draft_round_trips_through_settings() {
        let mut d = Draft::default();
        d.postcode = "sw1a1aa".to_string(); // neutral example only
        let p = d.to_profile(None).unwrap();
        let back = HouseProfile::from_settings(&p.to_settings()).unwrap();
        assert_eq!(back.postcode.to_string(), "SW1A 1AA");
        assert_eq!(back.comfort_c, p.comfort_c);
    }

    #[test]
    fn ui_strings_have_no_cli_or_file_leakage() {
        // Everything before the test module is what can reach the
        // screen (plus comments/path helpers, which are not UI).
        let src = include_str!("main.rs");
        let ui_src = src.split("#[cfg(test)]").next().unwrap();
        for forbidden in [
            concat!("cargo run -p bm-", "desktop"),
            concat!("--", "bright"),
            concat!("--check-", "rooms"),
            concat!("delete buildingmanager-", "bright.txt"),
            concat!("settings ", "file / CLI"),
            concat!("Saved to {", "path}"),
            concat!("CSV import works ", "instead"),
        ] {
            assert!(
                !ui_src.contains(forbidden),
                "GUI source leaks {forbidden:?} towards the UI"
            );
        }
        // The professional Bright card is present.
        for expected in [
            "Bright connected",
            "Fetch latest data & refit",
            "Connect Bright",
            "Yes, disconnect",
        ] {
            assert!(ui_src.contains(expected), "missing {expected:?}");
        }
    }

    #[test]
    fn bright_messages_are_professional() {
        let msg = bright_no_meters_message();
        assert!(msg.contains("no gas or electricity meters"));
        assert!(msg.contains("Hildebrand"));
        for bad in ["cargo", ".txt", "CSV", "--"] {
            assert!(!msg.contains(bad), "{bad} in {msg}");
        }
        let scrubbed = bright_user_error(
            "Bright rejected the sign-in. CSV import still works meanwhile.",
        );
        assert!(!scrubbed.contains("CSV"), "{scrubbed}");
        assert!(scrubbed.contains("Nothing was changed."));
    }

    #[test]
    fn disconnect_removes_saved_bright_login() {
        let dir = std::env::temp_dir().join(format!("bm-gui-bright-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("bright-login.txt");
        std::env::set_var("BUILDINGMANAGER_BRIGHT", &path);
        let creds = BrightCredentials {
            username: "person@example.invalid".to_string(),
            password: "not-a-real-password".to_string(),
        };
        save_bright(&creds).unwrap();
        assert!(bright_saved());
        disconnect_bright().unwrap();
        assert!(!bright_saved());
        assert!(!path.exists());
        // Disconnecting again is still success.
        disconnect_bright().unwrap();
        std::env::remove_var("BUILDINGMANAGER_BRIGHT");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn rooms_run_on_synthetic_forecast() {
        let mut d = Draft::default();
        d.postcode = "SW1A 1AA".to_string();
        let p = d.to_profile(None).unwrap();
        let summaries = run_rooms(&p, &ThermalModel::from_profile(&p), &synthetic_forecast())
            .unwrap();
        assert_eq!(summaries.len(), p.rooms.len());
        // Slice 16: separated shares give separated time constants
        // for the rooms table.
        let mut separated = p.clone();
        separated.rooms[0].thermal_mass_share = 0.22;
        separated.rooms[1].thermal_mass_share = 0.34;
        separated.rooms[2].thermal_mass_share = 0.26;
        separated.rooms[3].thermal_mass_share = 0.18;
        let taus = room_time_constants(&ThermalModel::from_profile(&separated), &separated.rooms);
        assert!(taus[1].tau_hours.unwrap() > taus[0].tau_hours.unwrap() * 2.0);
        assert!(taus.iter().all(|t| t.separated()));
    }
}
