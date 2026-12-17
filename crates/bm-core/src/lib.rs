//! BuildingManager shared core — pure Rust, zero dependencies.
//!
//! One core for the Windows/macOS/Linux desktop app and the iOS/Android
//! phone apps. UK first: postcode drives the weather location, housing
//! priors follow UK age bands, money is p/kWh.
//!
//! Safety rules live here so no shell can bypass them: setpoints are
//! clamped to 12–22 °C, frost protection is a floor, anti-short-cycle
//! timing is enforced, and an LLM suggestion is only ever advisory input
//! to the deterministic controller.

use std::fmt;

// ---------------------------------------------------------------- postcode

/// A validated, normalised UK postcode, e.g. `SY23 1AA`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Postcode {
    pub outward: String, // e.g. "SY23"
    pub inward: String,  // e.g. "1AA"
}

impl Postcode {
    /// Parse and normalise. Accepts any case, with or without the space.
    /// Validates the shape (not existence — that is postcodes.io's job).
    pub fn parse(raw: &str) -> Result<Postcode, String> {
        let compact: String = raw
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
            .to_ascii_uppercase();
        if compact.len() < 5 || compact.len() > 7 {
            return Err(format!("'{raw}' is not a UK postcode"));
        }
        let (outward, inward) = compact.split_at(compact.len() - 3);
        // Inward: digit + two letters (excluding C,I,K,M,O,V in practice;
        // shape check is enough for the wizard).
        let ib: Vec<char> = inward.chars().collect();
        if !ib[0].is_ascii_digit() || !ib[1].is_ascii_alphabetic() || !ib[2].is_ascii_alphabetic()
        {
            return Err(format!("'{raw}' is not a UK postcode"));
        }
        // Outward: 1–2 letters, a digit, optional letter/digit.
        let ob: Vec<char> = outward.chars().collect();
        let letters = ob.iter().take_while(|c| c.is_ascii_alphabetic()).count();
        if letters == 0
            || letters > 2
            || ob.len() <= letters
            || !ob[letters].is_ascii_digit()
            || !ob[letters..]
                .iter()
                .all(|c| c.is_ascii_alphanumeric())
        {
            return Err(format!("'{raw}' is not a UK postcode"));
        }
        Ok(Postcode {
            outward: outward.to_string(),
            inward: inward.to_string(),
        })
    }

    /// Area letters only, e.g. "SY" — coarse region for tariff/weather hints.
    pub fn area(&self) -> &str {
        let n = self
            .outward
            .chars()
            .take_while(|c| c.is_ascii_alphabetic())
            .count();
        &self.outward[..n]
    }
}

impl fmt::Display for Postcode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.outward, self.inward)
    }
}

// ----------------------------------------------------------------- profile

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HouseType {
    Detached,
    SemiDetached,
    Terraced,
    Flat,
    Bungalow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgeBand {
    Pre1930,   // solid walls, stone/brick — slow, leaky unless retrofitted
    From1930To1964,
    From1965To1980,
    From1981To2002,
    Post2002,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Walls {
    SolidUninsulated,
    SolidInsulated,
    CavityUnfilled,
    CavityFilled,
    ModernInsulated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Heating {
    GasBoiler,
    OilBoiler,
    HeatPump,
    StorageHeaters,
    DirectElectric,
}

impl Heating {
    /// Seasonal efficiency / COP used for cost estimates (labelled estimate).
    pub fn efficiency(self) -> f64 {
        match self {
            Heating::GasBoiler => 0.90,
            Heating::OilBoiler => 0.88,
            Heating::HeatPump => 3.0, // COP
            Heating::StorageHeaters => 0.95,
            Heating::DirectElectric => 1.0,
        }
    }
    pub fn fuel_name(self) -> &'static str {
        match self {
            Heating::GasBoiler => "gas",
            Heating::OilBoiler => "oil",
            Heating::HeatPump | Heating::StorageHeaters | Heating::DirectElectric => {
                "electricity"
            }
        }
    }
}

/// Everything the wizard asks, in one struct every shell shares.
#[derive(Debug, Clone, PartialEq)]
pub struct HouseProfile {
    pub postcode: Postcode,
    pub house_type: HouseType,
    pub age: AgeBand,
    pub bedrooms: u8,
    /// m²; estimated from bedrooms when the user does not know.
    pub floor_area_m2: f64,
    pub walls: Walls,
    pub loft_insulated: bool,
    pub double_glazed: bool,
    pub heating: Heating,
    pub comfort_c: f64,
    pub night_setback_c: f64,
    pub away_c: f64,
    pub pet_home_alone: bool,
    /// pence per kWh of fuel/electricity; UK-average placeholder default.
    pub tariff_p_per_kwh: f64,
    pub standing_charge_p_per_day: f64,
}

impl HouseProfile {
    /// Rough floor area from bedrooms (UK averages), used when unknown.
    pub fn estimate_floor_area(bedrooms: u8, house_type: HouseType) -> f64 {
        let base = match bedrooms {
            0 | 1 => 45.0,
            2 => 65.0,
            3 => 90.0,
            4 => 120.0,
            5 => 150.0,
            n => 150.0 + 25.0 * (n as f64 - 5.0),
        };
        match house_type {
            HouseType::Flat => base * 0.8,
            HouseType::Bungalow => base * 1.1,
            _ => base,
        }
    }

    /// Prior heat-loss coefficient UA (W/K) before learning starts.
    /// Specific heat loss (W/m²K of floor area) by age/walls, scaled by
    /// exposed-surface factor for house type. Deliberately rough: the
    /// learning loop replaces it with a measured fit and says so.
    pub fn prior_ua_w_per_k(&self) -> f64 {
        let specific = match (self.age, self.walls) {
            (_, Walls::ModernInsulated) => 1.1,
            (AgeBand::Post2002, _) => 1.3,
            (_, Walls::CavityFilled) | (_, Walls::SolidInsulated) => 1.9,
            (AgeBand::From1981To2002, _) => 2.2,
            (_, Walls::CavityUnfilled) => 2.7,
            (AgeBand::Pre1930, Walls::SolidUninsulated) => 3.4,
            _ => 3.0,
        };
        let exposed = match self.house_type {
            HouseType::Detached => 1.15,
            HouseType::Bungalow => 1.2, // big roof per m²
            HouseType::SemiDetached => 1.0,
            HouseType::Terraced => 0.85,
            HouseType::Flat => 0.65, // neighbours heat you
        };
        let mut ua = specific * self.floor_area_m2 * exposed;
        if self.loft_insulated {
            ua *= 0.92;
        }
        if self.double_glazed {
            ua *= 0.94;
        }
        ua
    }

    /// Prior thermal mass C (MJ/K). Stone/solid-wall houses are heat
    /// batteries; modern lightweight builds respond fast.
    pub fn prior_c_mj_per_k(&self) -> f64 {
        let per_m2 = match self.age {
            AgeBand::Pre1930 => 0.45,
            AgeBand::From1930To1964 => 0.32,
            AgeBand::From1965To1980 => 0.24,
            AgeBand::From1981To2002 => 0.18,
            AgeBand::Post2002 => 0.14,
        };
        per_m2 * self.floor_area_m2
    }

    /// Prior time constant tau = C/UA, hours. How slowly the house cools.
    pub fn prior_tau_hours(&self) -> f64 {
        self.prior_c_mj_per_k() * 1.0e6 / self.prior_ua_w_per_k() / 3600.0
    }

    /// Estimated annual heating energy (kWh of fuel) at ~2,200 UK degree
    /// days. An estimate for the review screen, labelled as such.
    pub fn estimated_annual_fuel_kwh(&self) -> f64 {
        let heat_kwh = self.prior_ua_w_per_k() * 2200.0 * 24.0 / 1000.0;
        heat_kwh / self.heating.efficiency()
    }

    pub fn estimated_annual_cost_gbp(&self) -> f64 {
        self.estimated_annual_fuel_kwh() * self.tariff_p_per_kwh / 100.0
            + self.standing_charge_p_per_day * 365.0 / 100.0
    }

    /// Plain-English review lines for the wizard's final screen.
    pub fn review_lines(&self) -> Vec<String> {
        vec![
            format!("House: {} in {}", self.house_type_label(), self.postcode),
            format!(
                "Heat loss (first estimate): {:.0} W per °C — the app will measure the real figure over the first 1–2 weeks.",
                self.prior_ua_w_per_k()
            ),
            format!(
                "Cooling speed: this kind of house takes roughly {:.0} hours to lose most of a temperature difference with the heating off.",
                self.prior_tau_hours()
            ),
            format!(
                "Heating estimate: ~{:.0} kWh of {} a year, about £{:.0} at your tariff. Estimate only — learning replaces it.",
                self.estimated_annual_fuel_kwh(),
                self.heating.fuel_name(),
                self.estimated_annual_cost_gbp()
            ),
            "First 1–2 weeks are advisory only: predictions and suggestions, no control of your heating.".to_string(),
        ]
    }

    pub fn house_type_label(&self) -> &'static str {
        match self.house_type {
            HouseType::Detached => "detached house",
            HouseType::SemiDetached => "semi-detached house",
            HouseType::Terraced => "terraced house",
            HouseType::Flat => "flat",
            HouseType::Bungalow => "bungalow",
        }
    }

    // Settings persistence: simple key=value text, human-readable, no
    // dependency, same file on every platform.
    pub fn to_settings(&self) -> String {
        format!(
            "# BuildingManager settings — edit in the app, or here.\n\
             postcode={}\nbedrooms={}\nfloor_area_m2={:.0}\ncomfort_c={:.1}\n\
             night_setback_c={:.1}\naway_c={:.1}\npet_home_alone={}\n\
             tariff_p_per_kwh={:.2}\nstanding_charge_p_per_day={:.2}\n\
             prior_ua_w_per_k={:.0}\nprior_tau_hours={:.1}\n",
            self.postcode,
            self.bedrooms,
            self.floor_area_m2,
            self.comfort_c,
            self.night_setback_c,
            self.away_c,
            self.pet_home_alone,
            self.tariff_p_per_kwh,
            self.standing_charge_p_per_day,
            self.prior_ua_w_per_k(),
            self.prior_tau_hours(),
        )
    }
}

// ------------------------------------------------------------------ wizard

/// Onboarding steps, identical in the desktop CLI, the web/PWA wizard and
/// the native phone shells. Order is the order Jeff specified: postcode
/// (weather) first, then house, heating, people, tariff, review.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WizardStep {
    Postcode,
    House,
    WallsInsulation,
    Heating,
    PeoplePets,
    Tariff,
    SensorsOptional,
    Review,
}

impl WizardStep {
    pub fn all() -> [WizardStep; 8] {
        [
            WizardStep::Postcode,
            WizardStep::House,
            WizardStep::WallsInsulation,
            WizardStep::Heating,
            WizardStep::PeoplePets,
            WizardStep::Tariff,
            WizardStep::SensorsOptional,
            WizardStep::Review,
        ]
    }
    pub fn title(self) -> &'static str {
        match self {
            WizardStep::Postcode => "Where is the house?",
            WizardStep::House => "The house",
            WizardStep::WallsInsulation => "Walls and insulation",
            WizardStep::Heating => "Heating",
            WizardStep::PeoplePets => "People and pets",
            WizardStep::Tariff => "Energy tariff",
            WizardStep::SensorsOptional => "Temperature sensors (optional)",
            WizardStep::Review => "Check and start learning",
        }
    }
    pub fn help(self) -> &'static str {
        match self {
            WizardStep::Postcode => {
                "Your postcode sets the weather forecast for your house. It stays on this device; only map coordinates go to the weather service."
            }
            WizardStep::House => "Type, age and size give a first estimate of heat loss.",
            WizardStep::WallsInsulation => {
                "Solid walls, cavity walls and insulation change heat loss a lot. Best guess is fine — the app measures the real figure."
            }
            WizardStep::Heating => "What heats the house, and how is it controlled now?",
            WizardStep::PeoplePets => {
                "Comfort temperature, night and away settings, and whether a pet is home alone (shallower setback)."
            }
            WizardStep::Tariff => {
                "From a recent bill, or use the UK average for now and edit later in Settings."
            }
            WizardStep::SensorsOptional => {
                "Room sensors speed up learning. None is fine — it just takes longer, and the app says so."
            }
            WizardStep::Review => {
                "Advisory only for the first 1–2 weeks. Nothing controls your heating until you switch that on."
            }
        }
    }
    pub fn next(self) -> Option<WizardStep> {
        let all = Self::all();
        all.iter().position(|s| *s == self).and_then(|i| all.get(i + 1).copied())
    }
}

// ----------------------------------------------------------------- thermal

/// Single-zone grey-box model: dT/dt = (Q − UA·(T_in − T_out)) / C.
/// Same equations as simulator/identify.py, ported to the shared core.
#[derive(Debug, Clone, Copy)]
pub struct ThermalModel {
    pub ua_w_per_k: f64,
    pub c_j_per_k: f64,
}

impl ThermalModel {
    pub fn from_profile(p: &HouseProfile) -> ThermalModel {
        ThermalModel {
            ua_w_per_k: p.prior_ua_w_per_k(),
            c_j_per_k: p.prior_c_mj_per_k() * 1.0e6,
        }
    }
    pub fn tau_hours(&self) -> f64 {
        self.c_j_per_k / self.ua_w_per_k / 3600.0
    }
    /// Advance inside temperature by dt_hours with heat input q_watts.
    pub fn step(&self, t_in: f64, t_out: f64, q_watts: f64, dt_hours: f64) -> f64 {
        t_in + dt_hours * 3600.0 * (q_watts - self.ua_w_per_k * (t_in - t_out)) / self.c_j_per_k
    }
    /// Hours of pre-heat to reach `target` from `t_in` at constant outside
    /// temperature and boiler output — the advisory headline number.
    pub fn preheat_hours(&self, t_in: f64, target: f64, t_out: f64, q_watts: f64) -> Option<f64> {
        if t_in >= target {
            return Some(0.0);
        }
        // Steady state with heating on; unreachable target => None.
        let t_ss = t_out + q_watts / self.ua_w_per_k;
        if t_ss <= target {
            return None;
        }
        let tau = self.tau_hours();
        Some(-tau * ((t_ss - target) / (t_ss - t_in)).ln())
    }
}

/// Least-squares identification of UA and C from observed series
/// (hours, t_in, t_out, heat watts). Port of identify.py `fit_ua_c`.
/// Returns (model, R²) or None if the data cannot identify the house yet.
pub fn fit_ua_c(hours: &[f64], t_in: &[f64], t_out: &[f64], q_w: &[f64]) -> Option<(ThermalModel, f64)> {
    let n = hours.len();
    if n < 8 || t_in.len() != n || t_out.len() != n || q_w.len() != n {
        return None;
    }
    // y = dT, x1 = Q·dt, x2 = −(T_in−T_out)·dt ; fit y = a·x1 + b·x2
    let (mut s11, mut s12, mut s22, mut s1y, mut s2y) = (0.0, 0.0, 0.0, 0.0, 0.0);
    let mut rows = Vec::with_capacity(n - 1);
    for i in 0..n - 1 {
        let dt_s = (hours[i + 1] - hours[i]) * 3600.0;
        if dt_s <= 0.0 {
            continue;
        }
        let y = t_in[i + 1] - t_in[i];
        let x1 = q_w[i] * dt_s;
        let x2 = -(t_in[i] - t_out[i]) * dt_s;
        rows.push((x1, x2, y));
        s11 += x1 * x1;
        s12 += x1 * x2;
        s22 += x2 * x2;
        s1y += x1 * y;
        s2y += x2 * y;
    }
    let det = s11 * s22 - s12 * s12;
    if det.abs() < 1e-12 {
        return None;
    }
    let a = (s1y * s22 - s2y * s12) / det; // 1/C
    let b = (s11 * s2y - s12 * s1y) / det; // UA/C
    if a <= 0.0 || b <= 0.0 {
        return None;
    }
    let c = 1.0 / a;
    let ua = b / a;
    let mean_y = rows.iter().map(|r| r.2).sum::<f64>() / rows.len() as f64;
    let ss_res: f64 = rows.iter().map(|r| (r.2 - (a * r.0 + b * r.1)).powi(2)).sum();
    let ss_tot: f64 = rows.iter().map(|r| (r.2 - mean_y).powi(2)).sum();
    let r2 = if ss_tot > 0.0 { 1.0 - ss_res / ss_tot } else { 0.0 };
    Some((ThermalModel { ua_w_per_k: ua, c_j_per_k: c }, r2))
}

// -------------------------------------------------------------- controller

pub const MIN_SETPOINT_C: f64 = 12.0; // frost protection floor
pub const MAX_SETPOINT_C: f64 = 22.0;
pub const MIN_SWITCH_MINUTES: f64 = 30.0; // anti-short-cycle

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    Home,
    AwayPetHome,
    AwayEmpty,
    Holiday,
}

/// Deterministic controller. Every suggestion — human, schedule or LLM —
/// passes through here and is clamped. Manual override always wins.
#[derive(Debug, Clone)]
pub struct Controller {
    pub demand_on: bool,
    pub minutes_since_switch: f64,
    pub override_setpoint_c: Option<f64>,
}

impl Controller {
    pub fn new() -> Controller {
        Controller { demand_on: false, minutes_since_switch: 1e9, override_setpoint_c: None }
    }

    pub fn setpoint(&self, p: &HouseProfile, presence: Presence, night: bool) -> f64 {
        let raw = if let Some(o) = self.override_setpoint_c {
            o
        } else {
            match presence {
                Presence::Home if night => p.night_setback_c,
                Presence::Home => p.comfort_c,
                // Pet home alone: shallower setback than empty house.
                Presence::AwayPetHome => p.away_c.max(16.0),
                Presence::AwayEmpty => p.away_c,
                Presence::Holiday => MIN_SETPOINT_C,
            }
        };
        raw.clamp(MIN_SETPOINT_C, MAX_SETPOINT_C)
    }

    /// One control tick. Returns heating demand. Hysteresis ±0.3 °C and
    /// anti-short-cycle; frost floor overrides anti-short-cycle.
    pub fn tick(&mut self, p: &HouseProfile, presence: Presence, night: bool, t_in: f64, dt_minutes: f64) -> bool {
        self.minutes_since_switch += dt_minutes;
        let sp = self.setpoint(p, presence, night);
        let want = if t_in < sp - 0.3 {
            true
        } else if t_in > sp + 0.3 {
            false
        } else {
            self.demand_on
        };
        let frost = t_in < MIN_SETPOINT_C + 0.5;
        if want != self.demand_on && (self.minutes_since_switch >= MIN_SWITCH_MINUTES || (want && frost)) {
            self.demand_on = want;
            self.minutes_since_switch = 0.0;
        }
        self.demand_on
    }

    /// Gate for LLM/supervisor suggestions: adopted only in bounds and
    /// confident enough; otherwise ignored (and the caller logs it).
    pub fn accept_suggestion(&self, suggested_c: Option<f64>, confidence: f64) -> Option<f64> {
        match suggested_c {
            Some(s) if (MIN_SETPOINT_C..=MAX_SETPOINT_C).contains(&s) && confidence >= 0.5 => Some(s),
            _ => None,
        }
    }
}

impl Default for Controller {
    fn default() -> Self {
        Self::new()
    }
}

// ----------------------------------------------------------------- weather

/// postcodes.io lookup (free, no key): postcode → coordinates.
/// The full postcode goes to postcodes.io only; weather gets coordinates.
pub fn postcode_lookup_url(pc: &Postcode) -> String {
    format!(
        "https://api.postcodes.io/postcodes/{}{}",
        pc.outward, pc.inward
    )
}

/// Extract latitude/longitude from a postcodes.io JSON response without a
/// JSON dependency (the fields are unique keys in that response).
pub fn parse_postcodes_io_lat_lon(json: &str) -> Option<(f64, f64)> {
    fn field(json: &str, key: &str) -> Option<f64> {
        let at = json.find(key)? + key.len();
        let rest = json[at..].trim_start_matches([':', ' ', '"']);
        let end = rest
            .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-'))
            .unwrap_or(rest.len());
        rest[..end].parse().ok()
    }
    Some((field(json, "\"latitude\"")?, field(json, "\"longitude\"")?))
}

/// Open-Meteo forecast (free, no key), Europe/London, hourly, 7 days.
pub fn open_meteo_forecast_url(lat: f64, lon: f64) -> String {
    format!(
        "https://api.open-meteo.com/v1/forecast?latitude={lat:.4}&longitude={lon:.4}\
         &hourly=temperature_2m,relative_humidity_2m,wind_speed_10m\
         &wind_speed_unit=mph&forecast_days=7&timezone=Europe%2FLondon"
    )
}

/// Open-Meteo archive for the learning loop (past outside temperatures).
pub fn open_meteo_archive_url(lat: f64, lon: f64, start: &str, end: &str) -> String {
    format!(
        "https://archive-api.open-meteo.com/v1/archive?latitude={lat:.4}&longitude={lon:.4}\
         &start_date={start}&end_date={end}\
         &hourly=temperature_2m,relative_humidity_2m,wind_speed_10m\
         &wind_speed_unit=mph&timezone=Europe%2FLondon"
    )
}

/// Deterministic synthetic UK winter weather (offline fallback, labelled):
/// (temp °C, wind mph, humidity %) at a given hour offset.
pub fn synthetic_weather(hour: f64) -> (f64, f64, f64) {
    let mut temp = 5.0 + 2.0 * ((hour - 9.0) / 24.0 * 2.0 * std::f64::consts::PI).sin();
    if (48.0..72.0).contains(&hour) {
        temp -= 3.0; // cold snap, day 3
    }
    let wind = (25.0 + 12.0 * (hour / 7.3).sin() + 5.0 * (hour / 3.1).sin()).max(5.0);
    let humidity = 82.0 + 5.0 * (hour / 11.0).sin();
    (temp, wind, humidity)
}

// ------------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;

    fn stone_house() -> HouseProfile {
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

    #[test]
    fn postcode_normalises_and_validates() {
        assert_eq!(Postcode::parse("sy231aa").unwrap().to_string(), "SY23 1AA");
        assert_eq!(Postcode::parse(" SW1A 1AA ").unwrap().area(), "SW");
        assert_eq!(Postcode::parse("M1 1AA").unwrap().outward, "M1");
        assert!(Postcode::parse("12345").is_err());
        assert!(Postcode::parse("SY23").is_err());
        assert!(Postcode::parse("").is_err());
    }

    #[test]
    fn priors_are_sane_and_ordered() {
        let stone = stone_house();
        let ua = stone.prior_ua_w_per_k();
        assert!((200.0..400.0).contains(&ua), "stone UA {ua}");
        assert!(stone.prior_tau_hours() > 24.0, "stone house cools slowly");
        let mut modern = stone.clone();
        modern.age = AgeBand::Post2002;
        modern.walls = Walls::ModernInsulated;
        assert!(modern.prior_ua_w_per_k() < ua / 2.0);
        assert!(modern.prior_tau_hours() < stone.prior_tau_hours());
        let mut flat = stone.clone();
        flat.house_type = HouseType::Flat;
        assert!(flat.prior_ua_w_per_k() < ua);
    }

    #[test]
    fn wizard_steps_in_order() {
        let all = WizardStep::all();
        assert_eq!(all[0], WizardStep::Postcode);
        assert_eq!(all[7], WizardStep::Review);
        assert_eq!(WizardStep::Postcode.next(), Some(WizardStep::House));
        assert_eq!(WizardStep::Review.next(), None);
        for s in all {
            assert!(!s.title().is_empty() && !s.help().is_empty());
        }
    }

    #[test]
    fn thermal_step_and_preheat() {
        let m = ThermalModel { ua_w_per_k: 250.0, c_j_per_k: 30.0e6 };
        // No heat: cools toward outside, never past it in one step.
        let t = m.step(20.0, 5.0, 0.0, 1.0);
        assert!(t < 20.0 && t > 19.0, "{t}");
        // Full boiler warms it.
        assert!(m.step(15.0, 5.0, 15_000.0, 1.0) > 15.5);
        let h = m.preheat_hours(15.0, 20.5, 5.0, 12_000.0).unwrap();
        assert!((1.0..12.0).contains(&h), "preheat {h}h");
        assert_eq!(m.preheat_hours(21.0, 20.5, 5.0, 12_000.0), Some(0.0));
        assert_eq!(m.preheat_hours(15.0, 20.5, 5.0, 1_000.0), None); // too weak
    }

    #[test]
    fn fit_recovers_known_house() {
        // Known truth UA=250, C=30 MJ/K, timer heating, December weather.
        let truth = ThermalModel { ua_w_per_k: 250.0, c_j_per_k: 30.0e6 };
        let (mut hours, mut tin, mut tout, mut qw) = (vec![], vec![], vec![], vec![]);
        let mut t_in: f64 = 18.0;
        for step in 0..(7 * 24 * 6) {
            let h = step as f64 / 6.0;
            let (outside, _, _) = synthetic_weather(h);
            let hod = h % 24.0;
            let q = if (7.0..9.0).contains(&hod) || (16.0..22.5).contains(&hod) {
                (5.0 + 10.0 * ((20.5 - t_in).max(0.0) / 3.0)).clamp(5.0, 15.0) * 1000.0
            } else {
                0.0
            };
            hours.push(h);
            tin.push(t_in);
            tout.push(outside);
            qw.push(q);
            t_in = truth.step(t_in, outside, q, 1.0 / 6.0);
        }
        let (fit, r2) = fit_ua_c(&hours, &tin, &tout, &qw).expect("identifiable");
        assert!((fit.ua_w_per_k - 250.0).abs() < 25.0, "UA {}", fit.ua_w_per_k);
        assert!((fit.c_j_per_k / 1e6 - 30.0).abs() < 6.0, "C {}", fit.c_j_per_k / 1e6);
        assert!(r2 > 0.9, "R2 {r2}");
        assert!(fit_ua_c(&[0.0], &[1.0], &[0.0], &[0.0]).is_none());
    }

    #[test]
    fn controller_clamps_and_protects() {
        let p = stone_house();
        let mut c = Controller::new();
        assert_eq!(c.setpoint(&p, Presence::Holiday, false), MIN_SETPOINT_C);
        assert_eq!(c.setpoint(&p, Presence::AwayPetHome, false), 16.0); // dog floor
        c.override_setpoint_c = Some(30.0);
        assert_eq!(c.setpoint(&p, Presence::Home, false), MAX_SETPOINT_C);
        c.override_setpoint_c = None;
        // Cold house: demand on; anti-short-cycle holds it on briefly.
        assert!(c.tick(&p, Presence::Home, false, 15.0, 5.0));
        assert!(c.tick(&p, Presence::Home, false, 21.5, 5.0)); // held by timer
        assert!(!c.tick(&p, Presence::Home, false, 21.5, 40.0)); // now may switch
        // LLM gate: out of bounds or low confidence is ignored.
        assert_eq!(c.accept_suggestion(Some(19.0), 0.9), Some(19.0));
        assert_eq!(c.accept_suggestion(Some(25.0), 0.9), None);
        assert_eq!(c.accept_suggestion(Some(19.0), 0.2), None);
        assert_eq!(c.accept_suggestion(None, 0.9), None);
    }

    #[test]
    fn weather_urls_and_parse() {
        let pc = Postcode::parse("SY23 1AA").unwrap();
        assert_eq!(postcode_lookup_url(&pc), "https://api.postcodes.io/postcodes/SY231AA");
        let json = r#"{"status":200,"result":{"postcode":"SY23 1AA","longitude":-4.08,"latitude":52.41}}"#;
        assert_eq!(parse_postcodes_io_lat_lon(json), Some((52.41, -4.08)));
        assert!(open_meteo_forecast_url(52.41, -4.08).contains("Europe%2FLondon"));
        assert!(open_meteo_archive_url(52.41, -4.08, "2026-12-01", "2026-12-07")
            .contains("archive-api.open-meteo.com"));
        let (t, w, _) = synthetic_weather(60.0);
        assert!(t < 5.0 && w >= 5.0); // cold snap day 3
    }

    #[test]
    fn settings_and_review_render() {
        let p = stone_house();
        let s = p.to_settings();
        assert!(s.contains("postcode=SY23 1AA"));
        assert!(s.contains("prior_ua_w_per_k="));
        assert!(p.review_lines().iter().any(|l| l.contains("advisory only")));
        assert!(p.estimated_annual_fuel_kwh() > 5_000.0);
    }
}
