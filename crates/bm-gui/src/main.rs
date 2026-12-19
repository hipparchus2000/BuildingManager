//! BuildingManager native GUI (egui/eframe) — Windows, macOS, Linux.
//!
//! A proper native window, not a web wrapper: GUI onboarding wizard
//! (postcode / house / walls / heating / people / tariff / Bright /
//! review, same steps as bm-core's WizardStep), dashboard with live
//! forecast + advisory, rooms, supervisor suggestions and settings.
//! All domain logic lives in bm-core; this shell only renders it and
//! does file/network I/O the same way bm-desktop does (settings in
//! `buildingmanager-settings.txt`, Bright login in
//! `buildingmanager-bright.txt`, forecast via system curl so no TLS
//! library is bundled). Nothing here controls heating: advisory only.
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
fn save_profile(p: &HouseProfile) -> Result<String, String> {
    let path = settings_path();
    std::fs::write(&path, p.to_settings())
        .map(|()| path.clone())
        .map_err(|e| format!("could not save settings to {path} ({e})"))
}
fn load_learned() -> Option<LearnedModel> {
    std::fs::read_to_string(learned_path())
        .ok()
        .and_then(|t| LearnedModel::from_settings(&t))
}
fn bright_saved() -> bool {
    std::fs::read_to_string(bright_path())
        .ok()
        .and_then(|t| BrightCredentials::from_settings(&t))
        .is_some()
}
fn save_bright(creds: &BrightCredentials) -> Result<String, String> {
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
            .map_err(|e| format!("could not save Bright login to {path} ({e})"))?;
        let _ = f.set_permissions(std::fs::Permissions::from_mode(0o600));
        f.write_all(creds.to_settings().as_bytes())
            .map_err(|e| format!("could not save Bright login to {path} ({e})"))?;
    }
    #[cfg(not(unix))]
    std::fs::write(&path, creds.to_settings())
        .map_err(|e| format!("could not save Bright login to {path} ({e})"))?;
    Ok(path)
}

// ------------------------------------------------------------------ network
// Same approach as bm-desktop: system curl (bundled Windows 10+/macOS/
// Linux), parsing in bm-core. Only coordinates go to the weather
// service; the postcode goes only to postcodes.io for lookup.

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
    /// (time-of-use bands remain editable via settings/CLI for now).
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
    fn finish_onboarding(&mut self) {
        match self.draft.to_profile(None) {
            Ok(p) => match save_profile(&p) {
                Ok(path) => {
                    self.status = format!("Saved to {path}. Advisory only for the first 1–2 weeks.");
                    if !self.draft.bright_user.trim().is_empty()
                        && !self.draft.bright_pass.is_empty()
                    {
                        let creds = BrightCredentials {
                            username: self.draft.bright_user.trim().to_string(),
                            password: self.draft.bright_pass.clone(),
                        };
                        match save_bright(&creds) {
                            Ok(bp) => {
                                self.status +=
                                    &format!(" Bright login saved on this device ({bp}).")
                            }
                            Err(e) => self.status += &format!(" {e}"),
                        }
                        self.draft.bright_pass.clear();
                    }
                    self.profile = Some(p);
                    self.tab = Tab::Dashboard;
                }
                Err(e) => self.status = e,
            },
            Err(e) => self.status = e,
        }
    }
}

// ------------------------------------------------------------------ widgets

fn choice<T: Copy + PartialEq>(ui: &mut egui::Ui, label: &str, value: &mut T, options: &[(&str, T)]) {
    ui.horizontal(|ui| {
        ui.label(label);
        for (name, v) in options {
            ui.selectable_value(value, *v, *name);
        }
    });
}

impl App {
    fn wizard_ui(&mut self, ui: &mut egui::Ui) {
        let steps = WizardStep::all();
        let step = steps[self.wizard_step.min(steps.len() - 1)];
        ui.heading("BuildingManager — set up your house");
        ui.label(format!(
            "Step {} of {}: {}",
            self.wizard_step + 1,
            steps.len(),
            step.title()
        ));
        ui.label(step.help());
        ui.separator();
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
                choice(ui, "Type:", &mut d.house_type, &[
                    ("Detached", HouseType::Detached),
                    ("Semi", HouseType::SemiDetached),
                    ("Terraced", HouseType::Terraced),
                    ("Flat", HouseType::Flat),
                    ("Bungalow", HouseType::Bungalow),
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
                ui.label("Flat rate here; time-of-use bands can be edited later (settings file / CLI).");
            }
            WizardStep::SmartMeter => {
                if bright_saved() {
                    ui.label("Bright login already saved on this device. Delete buildingmanager-bright.txt to disconnect.");
                }
                ui.label("Bright username (email):");
                ui.text_edit_singleline(&mut d.bright_user);
                ui.label("Bright password:");
                ui.add(egui::TextEdit::singleline(&mut d.bright_pass).password(true));
                ui.label("Stored only on this device, sent only to Bright over HTTPS. Leave blank to skip — CSV import works instead. Fetching/fitting currently runs via: cargo run -p bm-desktop -- --bright");
            }
            WizardStep::SensorsOptional => {
                ui.label("No sensors needed to start. Room temperature exports can be checked later with the CLI (--check-rooms); learning is slower without them and the app says so.");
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
        ui.separator();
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
                self.finish_onboarding();
            }
        });
        if !self.status.is_empty() {
            ui.label(&self.status);
        }
    }

    fn dashboard_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(p) = self.profile.clone() else { return };
        let (model, learning) = self.model_learning(&p);
        ui.heading(format!("{} — {}", p.house_type_label(), p.postcode));
        ui.label(&learning.label);
        if let Some(l) = &self.learned {
            ui.label(format!("Learned model: {} ({})", l.status, l.source));
        }
        ui.horizontal(|ui| {
            if ui
                .add_enabled(self.forecast_rx.is_none(), egui::Button::new("Fetch live forecast"))
                .clicked()
            {
                self.start_fetch(ctx);
            }
            ui.label(&self.forecast_note);
        });
        let outlook = advisory_outlook_with_learning(&p, &model, &self.forecast, &learning);
        ui.separator();
        ui.label(format!(
            "7-day advisory: {:.0} kWh, £{:.2} (incl. £{:.2} standing charge) vs dumb timer {:.0} kWh, £{:.2} — saving £{:.2} ({:.0}%), uncertainty ±{:.0}%",
            outlook.advisory_fuel_kwh,
            outlook.advisory_cost_gbp,
            outlook.standing_charge_gbp,
            outlook.dumb_fuel_kwh,
            outlook.dumb_cost_gbp,
            outlook.saving_gbp,
            outlook.saving_pct,
            outlook.uncertainty_pct
        ));
        ui.label(format!("Tariff: {}", outlook.tariff_description));
        egui::Grid::new("days").striped(true).show(ui, |ui| {
            for h in ["Date", "Outside °C", "Heat from (am)", "Heat from (pm)", "Indoor at wake °C", "Fuel kWh", "Cost £"] {
                ui.strong(h);
            }
            ui.end_row();
            for day in &outlook.days {
                ui.label(&day.date);
                ui.label(format!("{:.0} to {:.0}", day.outside_min_c, day.outside_max_c));
                ui.label(day.morning_start.as_deref().unwrap_or("—"));
                ui.label(day.evening_start.as_deref().unwrap_or("—"));
                ui.label(format!("{:.1}", day.indoor_at_wake_c));
                ui.label(format!("{:.0}", day.advisory_fuel_kwh));
                ui.label(format!("{:.2}", day.advisory_unit_cost_gbp));
                ui.end_row();
            }
        });
        ui.label("Advisory only — nothing controls your heating.");
    }

    fn rooms_ui(&mut self, ui: &mut egui::Ui) {
        let Some(p) = self.profile.clone() else { return };
        let (model, learning) = self.model_learning(&p);
        ui.heading("Rooms (assumed split)");
        ui.label("Room shares/gains/coupling are assumptions you can edit in Settings file/dashboard — not measurements. Whole-house model remains the default for advice.");
        match run_rooms(&p, &model, &self.forecast) {
            Ok(summaries) => {
                egui::Grid::new("rooms").striped(true).show(ui, |ui| {
                    for h in ["Room", "Min °C", "Max °C", "End °C", "Hours below setpoint", "Frost risk"] {
                        ui.strong(h);
                    }
                    ui.end_row();
                    for s in &summaries {
                        ui.label(&s.name);
                        ui.label(format!("{:.1}", s.min_c));
                        ui.label(format!("{:.1}", s.max_c));
                        ui.label(format!("{:.1}", s.final_c));
                        ui.label(
                            s.hours_below_setpoint
                                .map(|h| format!("{h:.0}"))
                                .unwrap_or_else(|| "—".to_string()),
                        );
                        ui.label(if s.frost_risk { "YES" } else { "no" });
                        ui.end_row();
                    }
                });
                ui.label(format!("Whole-house uncertainty ±{:.0}% applies to every room figure.", learning.uncertainty_pct));
            }
            Err(e) => {
                ui.colored_label(egui::Color32::RED, e);
            }
        }
    }

    fn suggestions_ui(&mut self, ui: &mut egui::Ui) {
        let Some(p) = self.profile.clone() else { return };
        let (model, learning) = self.model_learning(&p);
        ui.heading("Suggestions — bounded, suggestion only");
        ui.label("Deterministic rules over advisory/alerts/learning/tariff/rooms evidence. No LLM or network decides these; preview records nothing.");
        let outlook = advisory_outlook_with_learning(&p, &model, &self.forecast, &learning);
        let inputs_alert = alert_inputs_from_outlook(&p, &outlook, now_epoch_hours());
        let (alerts, _state) = evaluate_alerts(&p.alerts, &inputs_alert, &AlertState::default());
        let firing: Vec<AlertKind> = alerts.iter().map(|a| a.kind).collect();
        let summaries = run_rooms(&p, &model, &self.forecast).unwrap_or_default();
        let inputs = suggestion_inputs_from(
            &p,
            &outlook,
            self.learned.as_ref(),
            &firing,
            &summaries,
            None,
            now_epoch_hours(),
        );
        let (suggestions, _entries) = evaluate_suggestions(&inputs, &SuggestionLog::default());
        if suggestions.is_empty() {
            ui.label("No suggestions right now.");
        }
        for s in &suggestions {
            ui.group(|ui| {
                ui.strong(&s.title);
                ui.label(&s.body);
                ui.small(format!("Evidence: {}", s.evidence));
                ui.small(format!("Uncertainty: {}", s.uncertainty_label));
            });
        }
    }

    fn settings_ui(&mut self, ui: &mut egui::Ui) {
        ui.heading("Settings");
        ui.label(format!("Settings file: {}", settings_path()));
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
        ui.separator();
        ui.label(if bright_saved() {
            "Bright login saved on this device (delete buildingmanager-bright.txt to disconnect). Fetch/fit: cargo run -p bm-desktop -- --bright"
        } else {
            "No Bright login saved. Add one below, or use CSV import."
        });
        ui.label("Bright username (email):");
        ui.text_edit_singleline(&mut self.draft.bright_user);
        ui.label("Bright password:");
        ui.add(egui::TextEdit::singleline(&mut self.draft.bright_pass).password(true));
        ui.horizontal(|ui| {
            if ui.button("Save settings").clicked() {
                match self.draft.to_profile(self.profile.as_ref()) {
                    Ok(p) => match save_profile(&p) {
                        Ok(path) => {
                            self.status = format!("Saved to {path}.");
                            self.profile = Some(p);
                        }
                        Err(e) => self.status = e,
                    },
                    Err(e) => self.status = e,
                }
            }
            if ui.button("Save Bright login").clicked() {
                if self.draft.bright_user.trim().is_empty() || self.draft.bright_pass.is_empty() {
                    self.status = "Enter Bright username and password first.".to_string();
                } else {
                    let creds = BrightCredentials {
                        username: self.draft.bright_user.trim().to_string(),
                        password: self.draft.bright_pass.clone(),
                    };
                    self.status = match save_bright(&creds) {
                        Ok(path) => format!("Bright login saved on this device ({path})."),
                        Err(e) => e,
                    };
                    self.draft.bright_pass.clear();
                }
            }
            if ui.button("Re-run onboarding wizard").clicked() {
                self.profile = None;
                self.wizard_step = 0;
                self.draft = Draft::default();
            }
        });
        if !self.status.is_empty() {
            ui.label(&self.status);
        }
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
        self.poll_fetch();
        egui::CentralPanel::default().show(ctx, |ui| {
            if self.profile.is_none() {
                egui::ScrollArea::vertical().show(ui, |ui| self.wizard_ui(ui));
                return;
            }
            ui.horizontal(|ui| {
                ui.heading("BuildingManager");
                ui.selectable_value(&mut self.tab, Tab::Dashboard, "Dashboard");
                ui.selectable_value(&mut self.tab, Tab::Rooms, "Rooms");
                ui.selectable_value(&mut self.tab, Tab::Suggestions, "Suggestions");
                ui.selectable_value(&mut self.tab, Tab::Settings, "Settings");
            });
            ui.separator();
            egui::ScrollArea::vertical().show(ui, |ui| match self.tab {
                Tab::Dashboard => self.dashboard_ui(ui, ctx),
                Tab::Rooms => self.rooms_ui(ui),
                Tab::Suggestions => self.suggestions_ui(ui),
                Tab::Settings => self.settings_ui(ui),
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
            .with_inner_size([980.0, 720.0])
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
    fn rooms_run_on_synthetic_forecast() {
        let mut d = Draft::default();
        d.postcode = "SW1A 1AA".to_string();
        let p = d.to_profile(None).unwrap();
        let summaries = run_rooms(&p, &ThermalModel::from_profile(&p), &synthetic_forecast())
            .unwrap();
        assert_eq!(summaries.len(), p.rooms.len());
    }
}
