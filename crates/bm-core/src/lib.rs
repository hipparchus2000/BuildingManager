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
        if !ib[0].is_ascii_digit() || !ib[1].is_ascii_alphabetic() || !ib[2].is_ascii_alphabetic() {
            return Err(format!("'{raw}' is not a UK postcode"));
        }
        // Outward: 1–2 letters, a digit, optional letter/digit.
        let ob: Vec<char> = outward.chars().collect();
        let letters = ob.iter().take_while(|c| c.is_ascii_alphabetic()).count();
        if letters == 0
            || letters > 2
            || ob.len() <= letters
            || !ob[letters].is_ascii_digit()
            || !ob[letters..].iter().all(|c| c.is_ascii_alphanumeric())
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
    Pre1930, // solid walls, stone/brick — slow, leaky unless retrofitted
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
    /// Typical whole-house output (W) used for pre-heat estimates until
    /// learning measures the real response. Labelled estimate in the UI.
    pub fn typical_output_watts(self) -> f64 {
        match self {
            Heating::GasBoiler | Heating::OilBoiler => 18_000.0,
            Heating::HeatPump => 8_000.0, // slower warm-up: shallow setback
            Heating::StorageHeaters | Heating::DirectElectric => 6_000.0,
        }
    }
    pub fn fuel_name(self) -> &'static str {
        match self {
            Heating::GasBoiler => "gas",
            Heating::OilBoiler => "oil",
            Heating::HeatPump | Heating::StorageHeaters | Heating::DirectElectric => "electricity",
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
             postcode={}\nhouse_type={}\nage={}\nbedrooms={}\nfloor_area_m2={:.0}\n\
             walls={}\nloft_insulated={}\ndouble_glazed={}\nheating={}\ncomfort_c={:.1}\n\
             night_setback_c={:.1}\naway_c={:.1}\npet_home_alone={}\n\
             tariff_p_per_kwh={:.2}\nstanding_charge_p_per_day={:.2}\n\
             prior_ua_w_per_k={:.0}\nprior_tau_hours={:.1}\n",
            self.postcode,
            self.house_type_key(),
            self.age_key(),
            self.bedrooms,
            self.floor_area_m2,
            self.walls_key(),
            self.loft_insulated,
            self.double_glazed,
            self.heating_key(),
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

    fn house_type_key(&self) -> &'static str {
        match self.house_type {
            HouseType::Detached => "detached",
            HouseType::SemiDetached => "semi",
            HouseType::Terraced => "terraced",
            HouseType::Flat => "flat",
            HouseType::Bungalow => "bungalow",
        }
    }
    fn age_key(&self) -> &'static str {
        match self.age {
            AgeBand::Pre1930 => "pre1930",
            AgeBand::From1930To1964 => "1930-1964",
            AgeBand::From1965To1980 => "1965-1980",
            AgeBand::From1981To2002 => "1981-2002",
            AgeBand::Post2002 => "post2002",
        }
    }
    fn walls_key(&self) -> &'static str {
        match self.walls {
            Walls::SolidUninsulated => "solid-uninsulated",
            Walls::SolidInsulated => "solid-insulated",
            Walls::CavityUnfilled => "cavity-unfilled",
            Walls::CavityFilled => "cavity-filled",
            Walls::ModernInsulated => "modern-insulated",
        }
    }
    fn heating_key(&self) -> &'static str {
        match self.heating {
            Heating::GasBoiler => "gas",
            Heating::OilBoiler => "oil",
            Heating::HeatPump => "heatpump",
            Heating::StorageHeaters => "storage",
            Heating::DirectElectric => "electric",
        }
    }

    /// Parse settings text written by `to_settings`. Missing keys fall back
    /// to sensible defaults, so settings files from slice 1 (which did not
    /// record house type/age/walls/heating) still load. Returns None only
    /// when there is no usable postcode.
    pub fn from_settings(text: &str) -> Option<HouseProfile> {
        let get = |key: &str| -> Option<String> {
            text.lines().find_map(|line| {
                let (k, v) = line.split_once('=')?;
                if k.trim() == key {
                    Some(v.trim().to_string())
                } else {
                    None
                }
            })
        };
        let postcode = Postcode::parse(&get("postcode")?).ok()?;
        let num =
            |key: &str, default: f64| get(key).and_then(|v| v.parse().ok()).unwrap_or(default);
        let flag = |key: &str, default: bool| {
            get(key)
                .map(|v| v == "true" || v == "yes" || v == "y")
                .unwrap_or(default)
        };
        Some(HouseProfile {
            postcode,
            house_type: match get("house_type").as_deref() {
                Some("semi") => HouseType::SemiDetached,
                Some("terraced") => HouseType::Terraced,
                Some("flat") => HouseType::Flat,
                Some("bungalow") => HouseType::Bungalow,
                _ => HouseType::Detached,
            },
            age: match get("age").as_deref() {
                Some("1930-1964") => AgeBand::From1930To1964,
                Some("1965-1980") => AgeBand::From1965To1980,
                Some("1981-2002") => AgeBand::From1981To2002,
                Some("post2002") => AgeBand::Post2002,
                _ => AgeBand::Pre1930,
            },
            bedrooms: get("bedrooms").and_then(|v| v.parse().ok()).unwrap_or(3),
            floor_area_m2: num("floor_area_m2", 90.0),
            walls: match get("walls").as_deref() {
                Some("solid-insulated") => Walls::SolidInsulated,
                Some("cavity-unfilled") => Walls::CavityUnfilled,
                Some("cavity-filled") => Walls::CavityFilled,
                Some("modern-insulated") => Walls::ModernInsulated,
                _ => Walls::SolidUninsulated,
            },
            loft_insulated: flag("loft_insulated", true),
            double_glazed: flag("double_glazed", true),
            heating: match get("heating").as_deref() {
                Some("oil") => Heating::OilBoiler,
                Some("heatpump") => Heating::HeatPump,
                Some("storage") => Heating::StorageHeaters,
                Some("electric") => Heating::DirectElectric,
                _ => Heating::GasBoiler,
            },
            comfort_c: num("comfort_c", 20.5),
            night_setback_c: num("night_setback_c", 16.0),
            away_c: num("away_c", 13.0),
            pet_home_alone: flag("pet_home_alone", false),
            tariff_p_per_kwh: num("tariff_p_per_kwh", 6.5),
            standing_charge_p_per_day: num("standing_charge_p_per_day", 30.0),
        })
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
        all.iter()
            .position(|s| *s == self)
            .and_then(|i| all.get(i + 1).copied())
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
pub fn fit_ua_c(
    hours: &[f64],
    t_in: &[f64],
    t_out: &[f64],
    q_w: &[f64],
) -> Option<(ThermalModel, f64)> {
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
    let ss_res: f64 = rows
        .iter()
        .map(|r| (r.2 - (a * r.0 + b * r.1)).powi(2))
        .sum();
    let ss_tot: f64 = rows.iter().map(|r| (r.2 - mean_y).powi(2)).sum();
    let r2 = if ss_tot > 0.0 {
        1.0 - ss_res / ss_tot
    } else {
        0.0
    };
    Some((
        ThermalModel {
            ua_w_per_k: ua,
            c_j_per_k: c,
        },
        r2,
    ))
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
        Controller {
            demand_on: false,
            minutes_since_switch: 1e9,
            override_setpoint_c: None,
        }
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
    pub fn tick(
        &mut self,
        p: &HouseProfile,
        presence: Presence,
        night: bool,
        t_in: f64,
        dt_minutes: f64,
    ) -> bool {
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
        if want != self.demand_on
            && (self.minutes_since_switch >= MIN_SWITCH_MINUTES || (want && frost))
        {
            self.demand_on = want;
            self.minutes_since_switch = 0.0;
        }
        self.demand_on
    }

    /// Gate for LLM/supervisor suggestions: adopted only in bounds and
    /// confident enough; otherwise ignored (and the caller logs it).
    pub fn accept_suggestion(&self, suggested_c: Option<f64>, confidence: f64) -> Option<f64> {
        match suggested_c {
            Some(s) if (MIN_SETPOINT_C..=MAX_SETPOINT_C).contains(&s) && confidence >= 0.5 => {
                Some(s)
            }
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

/// One hour of forecast weather. `time` is local ISO8601 as Open-Meteo
/// returns it with `timezone=Europe/London`, e.g. `2026-12-18T07:00`
/// (synthetic fallback uses `Day 1T07:00`, clearly not a real date).
#[derive(Debug, Clone, PartialEq)]
pub struct HourlyWeather {
    pub time: String,
    pub temp_c: f64,
    pub humidity_pct: Option<f64>,
    pub wind_mph: Option<f64>,
}

impl HourlyWeather {
    pub fn date(&self) -> &str {
        self.time.split('T').next().unwrap_or(&self.time)
    }
    /// Local hour of day as a fraction, e.g. 7.5 for 07:30.
    pub fn hour_of_day(&self) -> f64 {
        let after_t = self.time.split('T').nth(1).unwrap_or("00:00");
        let mut parts = after_t.split(':');
        let h: f64 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0.0);
        let m: f64 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0.0);
        h + m / 60.0
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Forecast {
    pub hourly: Vec<HourlyWeather>,
    /// Where this came from, shown in the UI ("Open-Meteo", synthetic…).
    /// Never claim live data that was not fetched live.
    pub source: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DailyWeather {
    pub date: String,
    pub min_c: f64,
    pub max_c: f64,
    pub mean_c: f64,
    pub max_wind_mph: Option<f64>,
}

impl Forecast {
    pub fn daily_summaries(&self) -> Vec<DailyWeather> {
        let mut days: Vec<DailyWeather> = Vec::new();
        let mut counts: Vec<usize> = Vec::new();
        for h in &self.hourly {
            if days.last().map(|d: &DailyWeather| d.date.as_str()) != Some(h.date()) {
                days.push(DailyWeather {
                    date: h.date().to_string(),
                    min_c: h.temp_c,
                    max_c: h.temp_c,
                    mean_c: 0.0,
                    max_wind_mph: h.wind_mph,
                });
                counts.push(0);
            }
            let d = days.last_mut().unwrap();
            d.min_c = d.min_c.min(h.temp_c);
            d.max_c = d.max_c.max(h.temp_c);
            d.mean_c += h.temp_c;
            if let Some(w) = h.wind_mph {
                d.max_wind_mph = Some(d.max_wind_mph.map_or(w, |m: f64| m.max(w)));
            }
            *counts.last_mut().unwrap() += 1;
        }
        for (d, n) in days.iter_mut().zip(counts) {
            d.mean_c /= n.max(1) as f64;
        }
        days
    }
}

/// Parse an Open-Meteo forecast response without a JSON dependency. Only
/// the `hourly` object is read (the `hourly_units` object reuses the same
/// keys with unit strings — a trap this parser is tested against).
/// Returns None on anything malformed or with mismatched array lengths:
/// no forecast is better than a silently wrong one.
pub fn parse_open_meteo_forecast(json: &str) -> Option<Forecast> {
    let hourly_at = json.find("\"hourly\":{")? + "\"hourly\":{".len();
    let hourly = &json[hourly_at..];
    let times = json_string_array(hourly, "\"time\"")?;
    let temps = json_number_array(hourly, "\"temperature_2m\"")?;
    if times.is_empty() || times.len() != temps.len() || temps.iter().any(|t| t.is_none()) {
        return None;
    }
    // Humidity/wind are nice-to-have: absent or mismatched => None fields,
    // not a failed forecast.
    let humidity =
        json_number_array(hourly, "\"relative_humidity_2m\"").filter(|a| a.len() == times.len());
    let wind = json_number_array(hourly, "\"wind_speed_10m\"").filter(|a| a.len() == times.len());
    let hourly = times
        .into_iter()
        .enumerate()
        .map(|(i, time)| HourlyWeather {
            time,
            temp_c: temps[i].unwrap(),
            humidity_pct: humidity.as_ref().and_then(|a| a[i]),
            wind_mph: wind.as_ref().and_then(|a| a[i]),
        })
        .collect();
    Some(Forecast {
        hourly,
        source: "Open-Meteo live forecast".to_string(),
    })
}

fn json_array_body<'a>(json: &'a str, key: &str) -> Option<&'a str> {
    let at = json.find(key)? + key.len();
    let rest = json[at..].trim_start();
    let rest = rest.strip_prefix(':')?.trim_start().strip_prefix('[')?;
    let end = rest.find(']')?;
    Some(&rest[..end])
}

fn json_string_array(json: &str, key: &str) -> Option<Vec<String>> {
    let body = json_array_body(json, key)?;
    if body.trim().is_empty() {
        return Some(Vec::new());
    }
    body.split(',')
        .map(|item| {
            let item = item.trim();
            item.strip_prefix('"')?
                .strip_suffix('"')
                .map(|s| s.to_string())
        })
        .collect()
}

fn json_number_array(json: &str, key: &str) -> Option<Vec<Option<f64>>> {
    let body = json_array_body(json, key)?;
    if body.trim().is_empty() {
        return Some(Vec::new());
    }
    body.split(',')
        .map(|item| {
            let item = item.trim();
            if item == "null" {
                Some(None)
            } else {
                item.parse::<f64>().ok().map(Some)
            }
        })
        .collect()
}

/// Offline fallback forecast, 7 days of `synthetic_weather`, labelled as
/// synthetic everywhere it is shown. Never presented as a real forecast.
pub fn synthetic_forecast() -> Forecast {
    let hourly = (0..7 * 24)
        .map(|h| {
            let (temp_c, wind, humidity) = synthetic_weather(h as f64);
            HourlyWeather {
                time: format!("Day {}T{:02}:00", h / 24 + 1, h % 24),
                temp_c,
                humidity_pct: Some(humidity),
                wind_mph: Some(wind),
            }
        })
        .collect();
    Forecast {
        hourly,
        source: "synthetic weather (offline fallback — not a real forecast)".to_string(),
    }
}

// ---------------------------------------------------------------- advisory

/// How much the house model can be trusted, in plain words. Slice 2 is
/// prior-only (wizard estimates, nothing measured yet); slice 3's learning
/// loop narrows this. Uncertainty is shown, never hidden.
#[derive(Debug, Clone, PartialEq)]
pub struct LearningState {
    pub uncertainty_pct: f64,
    pub label: String,
}

impl LearningState {
    pub fn prior_only() -> LearningState {
        LearningState {
            uncertainty_pct: 30.0,
            label: "still learning — estimates ±30% (house model is a first estimate from setup, not yet measured)"
                .to_string(),
        }
    }
}

/// One day of advisory prediction, against the dumb-timer baseline.
#[derive(Debug, Clone, PartialEq)]
pub struct DayAdvice {
    pub date: String,
    pub outside_min_c: f64,
    pub outside_max_c: f64,
    /// Advised heating start ("HH:MM") to be at comfort by 07:00 / 16:00.
    /// None means no pre-heat needed — the house is already warm enough.
    pub morning_start: Option<String>,
    pub evening_start: Option<String>,
    /// Predicted indoor temperature at wake/home time, advisory vs timer.
    pub indoor_at_wake_c: f64,
    pub indoor_at_home_c: f64,
    pub dumb_indoor_at_wake_c: f64,
    pub dumb_indoor_at_home_c: f64,
    /// Estimated fuel use for the day (kWh of gas/oil/electricity).
    pub advisory_fuel_kwh: f64,
    pub dumb_fuel_kwh: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AdvisoryOutlook {
    pub days: Vec<DayAdvice>,
    pub advisory_fuel_kwh: f64,
    pub dumb_fuel_kwh: f64,
    pub advisory_cost_gbp: f64,
    pub dumb_cost_gbp: f64,
    /// Positive = advisory uses less fuel than the dumb timer. Can be
    /// negative in cold weather, when the timer simply under-heats and
    /// the house never reaches comfort — reported honestly either way.
    pub saving_pct: f64,
    pub uncertainty_pct: f64,
    pub uncertainty_label: String,
    pub assumptions: Vec<String>,
    pub notes: Vec<String>,
}

// Occupied comfort periods (local time) and the dumb timer they are
// compared against. Fixed, stated in `assumptions`, editable later.
const COMFORT_PERIODS: [(f64, f64); 2] = [(7.0, 9.0), (16.0, 22.5)];
const DUMB_TIMER: [(f64, f64); 2] = [(6.0, 9.0), (15.5, 22.5)];
const STEP_HOURS: f64 = 0.25;
const PREHEAT_LOOKAHEAD_HOURS: f64 = 8.0;

struct SimResult {
    // per forecast date, in order
    fuel_kwh: Vec<f64>,
    indoor_at_wake: Vec<f64>,
    indoor_at_home: Vec<f64>,
    starts: Vec<(Option<String>, Option<String>)>, // (morning, evening)
    longest_preheat_hours: f64,
}

/// 7-day advisory predictions vs a dumb-timer baseline, from a forecast
/// and the house model. Advisory only: this recommends start times, it
/// never switches anything. Deterministic — same inputs, same advice.
pub fn advisory_outlook(
    profile: &HouseProfile,
    model: &ThermalModel,
    forecast: &Forecast,
) -> AdvisoryOutlook {
    let learning = LearningState::prior_only();
    let advisory = simulate(profile, model, forecast, true);
    let dumb = simulate(profile, model, forecast, false);
    let summaries = forecast.daily_summaries();
    let days: Vec<DayAdvice> = summaries
        .iter()
        .enumerate()
        .map(|(i, d)| DayAdvice {
            date: d.date.clone(),
            outside_min_c: d.min_c,
            outside_max_c: d.max_c,
            morning_start: advisory.starts.get(i).and_then(|s| s.0.clone()),
            evening_start: advisory.starts.get(i).and_then(|s| s.1.clone()),
            indoor_at_wake_c: advisory.indoor_at_wake.get(i).copied().unwrap_or(f64::NAN),
            indoor_at_home_c: advisory.indoor_at_home.get(i).copied().unwrap_or(f64::NAN),
            dumb_indoor_at_wake_c: dumb.indoor_at_wake.get(i).copied().unwrap_or(f64::NAN),
            dumb_indoor_at_home_c: dumb.indoor_at_home.get(i).copied().unwrap_or(f64::NAN),
            advisory_fuel_kwh: advisory.fuel_kwh.get(i).copied().unwrap_or(0.0),
            dumb_fuel_kwh: dumb.fuel_kwh.get(i).copied().unwrap_or(0.0),
        })
        .collect();
    let advisory_fuel: f64 = days.iter().map(|d| d.advisory_fuel_kwh).sum();
    let dumb_fuel: f64 = days.iter().map(|d| d.dumb_fuel_kwh).sum();
    let saving_pct = if dumb_fuel > 0.0 {
        (dumb_fuel - advisory_fuel) / dumb_fuel * 100.0
    } else {
        0.0
    };
    let mut notes = Vec::new();
    if advisory.longest_preheat_hours > 3.0 {
        notes.push(format!(
            "Longest advised pre-heat is {:.1} hours. For a slow-cooling house like this, a shallower night/away setback is usually cheaper and more comfortable than letting it go cold and reheating (estimate).",
            advisory.longest_preheat_hours
        ));
    }
    if saving_pct < 0.0 {
        notes.push(
            "Advisory uses more fuel than the dumb timer in this forecast because the timer under-heats: compare the predicted indoor temperatures at wake/home time, not just the fuel.".to_string(),
        );
    }
    AdvisoryOutlook {
        days,
        advisory_fuel_kwh: advisory_fuel,
        dumb_fuel_kwh: dumb_fuel,
        advisory_cost_gbp: advisory_fuel * profile.tariff_p_per_kwh / 100.0,
        dumb_cost_gbp: dumb_fuel * profile.tariff_p_per_kwh / 100.0,
        saving_pct,
        uncertainty_pct: learning.uncertainty_pct,
        uncertainty_label: learning.label,
        assumptions: vec![
            format!(
                "Comfort {:.1} °C wanted 07:00–09:00 and 16:00–22:30; night floor {:.1} °C, daytime away floor {:.1} °C{}.",
                profile.comfort_c,
                profile.night_setback_c,
                away_floor(profile),
                if profile.pet_home_alone { " (pet home alone)" } else { "" }
            ),
            "Dumb-timer baseline: heating on 06:00–09:00 and 15:30–22:30 every day, whatever the weather.".to_string(),
            format!(
                "Heating output assumed ~{:.0} kW; house starts the forecast at the night temperature. All figures are estimates.",
                profile.heating.typical_output_watts() / 1000.0
            ),
            "Advisory only — suggested start times, nothing is switched automatically.".to_string(),
        ],
        notes,
    }
}

fn away_floor(profile: &HouseProfile) -> f64 {
    // Same rule as the controller: a pet home alone gets a shallower setback.
    if profile.pet_home_alone {
        profile.away_c.max(16.0)
    } else {
        profile.away_c
    }
}

fn floor_c(profile: &HouseProfile, hod: f64) -> f64 {
    if hod < COMFORT_PERIODS[0].0 || hod >= COMFORT_PERIODS[1].1 {
        profile.night_setback_c
    } else if hod >= COMFORT_PERIODS[0].1 && hod < COMFORT_PERIODS[1].0 {
        away_floor(profile)
    } else {
        profile.comfort_c // inside a comfort period
    }
}

fn in_period(hod: f64, periods: &[(f64, f64); 2]) -> bool {
    periods.iter().any(|(a, b)| hod >= *a && hod < *b)
}

/// Heat input (W) to move toward / hold `target`: steady loss plus a
/// catch-up term, capped at the heating system's typical output.
fn heat_watts(
    profile: &HouseProfile,
    model: &ThermalModel,
    t_in: f64,
    t_out: f64,
    target: f64,
) -> f64 {
    if t_in > target + 0.1 {
        0.0
    } else {
        let steady = model.ua_w_per_k * (target - t_out);
        // Full output until close, throttling so one simulation step
        // cannot overshoot the target (boiler + thermostat behaviour).
        let step_cap = steady + model.c_j_per_k * (target - t_in).max(0.0) / (STEP_HOURS * 3600.0);
        step_cap.clamp(0.0, profile.heating.typical_output_watts())
    }
}

fn simulate(
    profile: &HouseProfile,
    model: &ThermalModel,
    forecast: &Forecast,
    advisory: bool,
) -> SimResult {
    let n_hours = forecast.hourly.len();
    let total_steps = n_hours * 4;
    let start_hod = forecast
        .hourly
        .first()
        .map(|h| h.hour_of_day())
        .unwrap_or(0.0);
    // Outside temperature at a sub-hour step, linearly interpolated.
    let t_out_at = |step: usize| -> f64 {
        if n_hours == 0 {
            return 5.0;
        }
        let pos = step as f64 * STEP_HOURS;
        let i = (pos.floor() as usize).min(n_hours - 1);
        let frac = pos - i as f64;
        let next = forecast.hourly[(i + 1).min(n_hours - 1)].temp_c;
        forecast.hourly[i].temp_c + (next - forecast.hourly[i].temp_c) * frac
    };
    let hod_at = |step: usize| (start_hod + step as f64 * STEP_HOURS) % 24.0;
    // Day index (daily_summaries order) for each forecast hour.
    let mut day_of_hour: Vec<usize> = Vec::with_capacity(n_hours);
    for h in &forecast.hourly {
        let idx = match day_of_hour.last() {
            None => 0,
            Some(&last) => {
                if forecast.hourly[day_of_hour.len() - 1].date() == h.date() {
                    last
                } else {
                    last + 1
                }
            }
        };
        day_of_hour.push(idx);
    }
    let date_idx_at = |step: usize| -> usize {
        if n_hours == 0 {
            0
        } else {
            day_of_hour[(step / 4).min(n_hours - 1)]
        }
    };
    let n_days = forecast.daily_summaries().len().max(1);
    let mut result = SimResult {
        fuel_kwh: vec![0.0; n_days],
        indoor_at_wake: vec![f64::NAN; n_days],
        indoor_at_home: vec![f64::NAN; n_days],
        starts: vec![(None, None); n_days],
        longest_preheat_hours: 0.0,
    };
    let mut t_in = profile.night_setback_c;
    let mut was_preheating = false;
    for step in 0..total_steps {
        let hod = hod_at(step);
        let day = date_idx_at(step).min(n_days - 1);
        if (hod - COMFORT_PERIODS[0].0).abs() < 1e-9 {
            result.indoor_at_wake[day] = t_in;
        }
        if (hod - COMFORT_PERIODS[1].0).abs() < 1e-9 {
            result.indoor_at_home[day] = t_in;
        }
        let t_out = t_out_at(step);
        let target = if in_period(hod, &COMFORT_PERIODS) {
            profile.comfort_c
        } else if !advisory {
            if in_period(hod, &DUMB_TIMER) {
                profile.comfort_c
            } else {
                floor_c(profile, hod)
            }
        } else {
            // Advisory: heat for comfort only when waiting one more step
            // would miss comfort at the next occupied period.
            match next_comfort_start(hod) {
                Some(hours_until) if hours_until <= PREHEAT_LOOKAHEAD_HOURS => {
                    if must_start_now(profile, model, &t_out_at, step, t_in, hours_until) {
                        profile.comfort_c
                    } else {
                        floor_c(profile, hod)
                    }
                }
                _ => floor_c(profile, hod),
            }
        };
        let preheating =
            advisory && target == profile.comfort_c && !in_period(hod, &COMFORT_PERIODS);
        if preheating && !was_preheating {
            let label = format!(
                "{:02}:{:02}",
                hod as u32,
                ((hod % 1.0) * 60.0).round() as u32
            );
            if let Some(hours_until) = next_comfort_start(hod) {
                result.longest_preheat_hours = result.longest_preheat_hours.max(hours_until);
                // Morning period starts 07:00, evening 16:00.
                let period_start = (hod + hours_until) % 24.0;
                if (period_start - COMFORT_PERIODS[0].0).abs() < 1e-9 {
                    // A morning pre-heat may start the previous evening;
                    // it belongs to the morning's date.
                    let morning_day = if hod > 12.0 { day + 1 } else { day };
                    if morning_day < n_days && result.starts[morning_day].0.is_none() {
                        result.starts[morning_day].0 = Some(label);
                    }
                } else if result.starts[day].1.is_none() {
                    result.starts[day].1 = Some(label);
                }
            }
        }
        was_preheating = preheating;
        let q = heat_watts(profile, model, t_in, t_out, target);
        result.fuel_kwh[day] += q * STEP_HOURS / 1000.0 / profile.heating.efficiency();
        t_in = model.step(t_in, t_out, q, STEP_HOURS);
    }
    result
}

/// Hours from `hod` until the next comfort period starts (today or tomorrow).
fn next_comfort_start(hod: f64) -> Option<f64> {
    COMFORT_PERIODS
        .iter()
        .map(|(start, _)| {
            let d = start - hod;
            if d > 0.0 {
                d
            } else {
                d + 24.0
            }
        })
        .min_by(|a, b| a.partial_cmp(b).unwrap())
}

/// True when delaying the pre-heat by one step would miss comfort
/// (within 0.2 °C) at the occupied period — i.e. start now.
fn must_start_now(
    profile: &HouseProfile,
    model: &ThermalModel,
    t_out_at: &dyn Fn(usize) -> f64,
    step: usize,
    t_in: f64,
    hours_until: f64,
) -> bool {
    let steps_until = (hours_until / STEP_HOURS).round() as usize;
    if steps_until == 0 {
        return true;
    }
    // Simulate: one step holding the floor, then full pre-heat.
    let mut t = t_in;
    for s in 0..steps_until {
        let target = if s == 0 {
            // Holding the floor for one more step: approximate with the
            // current indoor temperature as the floor target.
            t.min(profile.night_setback_c.max(away_floor(profile)))
        } else {
            profile.comfort_c
        };
        let q = heat_watts(profile, model, t, t_out_at(step + s), target);
        t = model.step(t, t_out_at(step + s), q, STEP_HOURS);
    }
    t < profile.comfort_c - 0.2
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
        let m = ThermalModel {
            ua_w_per_k: 250.0,
            c_j_per_k: 30.0e6,
        };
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
        let truth = ThermalModel {
            ua_w_per_k: 250.0,
            c_j_per_k: 30.0e6,
        };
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
        assert!(
            (fit.ua_w_per_k - 250.0).abs() < 25.0,
            "UA {}",
            fit.ua_w_per_k
        );
        assert!(
            (fit.c_j_per_k / 1e6 - 30.0).abs() < 6.0,
            "C {}",
            fit.c_j_per_k / 1e6
        );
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
        assert_eq!(
            postcode_lookup_url(&pc),
            "https://api.postcodes.io/postcodes/SY231AA"
        );
        let json =
            r#"{"status":200,"result":{"postcode":"SY23 1AA","longitude":-4.08,"latitude":52.41}}"#;
        assert_eq!(parse_postcodes_io_lat_lon(json), Some((52.41, -4.08)));
        assert!(open_meteo_forecast_url(52.41, -4.08).contains("Europe%2FLondon"));
        assert!(
            open_meteo_archive_url(52.41, -4.08, "2026-12-01", "2026-12-07")
                .contains("archive-api.open-meteo.com")
        );
        let (t, w, _) = synthetic_weather(60.0);
        assert!(t < 5.0 && w >= 5.0); // cold snap day 3
    }

    // Recorded-shape Open-Meteo fixture (trimmed): note hourly_units
    // reuses the hourly keys with unit strings before the real arrays.
    const OPEN_METEO_FIXTURE: &str = r#"{"latitude":52.41,"longitude":-4.08,"timezone":"Europe/London","hourly_units":{"time":"iso8601","temperature_2m":"°C","relative_humidity_2m":"%","wind_speed_10m":"mp/h"},"hourly":{"time":["2026-12-18T00:00","2026-12-18T01:00","2026-12-18T02:00","2026-12-18T23:00","2026-12-19T00:00"],"temperature_2m":[6.1,5.8,-0.5,4.0,3.5],"relative_humidity_2m":[81,83,null,90,88],"wind_speed_10m":[12.5,14.0,20.1,9.0,8.0]}}"#;

    #[test]
    fn open_meteo_parse_fixture() {
        let f = parse_open_meteo_forecast(OPEN_METEO_FIXTURE).expect("fixture parses");
        assert_eq!(f.hourly.len(), 5);
        assert_eq!(f.hourly[0].temp_c, 6.1);
        assert_eq!(f.hourly[2].temp_c, -0.5);
        assert_eq!(f.hourly[2].humidity_pct, None); // null tolerated
        assert_eq!(f.hourly[2].wind_mph, Some(20.1));
        assert_eq!(f.hourly[3].date(), "2026-12-18");
        assert_eq!(f.hourly[3].hour_of_day(), 23.0);
        assert!(f.source.contains("Open-Meteo"));
        let days = f.daily_summaries();
        assert_eq!(days.len(), 2);
        assert_eq!(days[0].min_c, -0.5);
        assert_eq!(days[0].max_c, 6.1);
        assert_eq!(days[0].max_wind_mph, Some(20.1));
        // Malformed input fails cleanly, never a half-forecast.
        assert!(parse_open_meteo_forecast("not json").is_none());
        assert!(parse_open_meteo_forecast(
            r#"{"hourly":{"time":["2026-12-18T00:00"],"temperature_2m":[1.0,2.0]}}"#
        )
        .is_none());
        assert!(
            parse_open_meteo_forecast(r#"{"hourly":{"time":[],"temperature_2m":[]}}"#).is_none()
        );
    }

    fn constant_forecast(temp_c: f64, days: usize) -> Forecast {
        Forecast {
            hourly: (0..days * 24)
                .map(|h| HourlyWeather {
                    time: format!("2026-12-{:02}T{:02}:00", 18 + h / 24, h % 24),
                    temp_c,
                    humidity_pct: Some(80.0),
                    wind_mph: Some(10.0),
                })
                .collect(),
            source: "test fixture".to_string(),
        }
    }

    #[test]
    fn advisory_outlook_synthetic_week() {
        let p = stone_house();
        let model = ThermalModel::from_profile(&p);
        let outlook = advisory_outlook(&p, &model, &synthetic_forecast());
        assert_eq!(outlook.days.len(), 7);
        assert_eq!(outlook.uncertainty_pct, 30.0);
        assert!(outlook.uncertainty_label.contains("still learning"));
        assert!(outlook.advisory_fuel_kwh > 0.0 && outlook.dumb_fuel_kwh > 0.0);
        assert!(outlook.assumptions.iter().any(|a| a.contains("Dumb-timer")));
        assert!(outlook
            .assumptions
            .iter()
            .any(|a| a.contains("Advisory only")));
        for d in &outlook.days {
            // Advisory aims to be at comfort (within 0.6 °C) at wake/home.
            assert!(
                d.indoor_at_wake_c > p.comfort_c - 0.6,
                "{} wake {}",
                d.date,
                d.indoor_at_wake_c
            );
            assert!(
                d.indoor_at_home_c > p.comfort_c - 0.6,
                "{} home {}",
                d.date,
                d.indoor_at_home_c
            );
        }
    }

    #[test]
    fn advisory_starts_earlier_when_colder_and_beats_timer_comfort() {
        let p = stone_house();
        let model = ThermalModel::from_profile(&p);
        let mild = advisory_outlook(&p, &model, &constant_forecast(10.0, 3));
        let cold = advisory_outlook(&p, &model, &constant_forecast(-2.0, 3));
        let start = |o: &AdvisoryOutlook| o.days[1].morning_start.clone().unwrap();
        assert!(
            start(&cold) < start(&mild),
            "cold {} vs mild {}",
            start(&cold),
            start(&mild)
        );
        // In the cold the dumb timer (1 h pre-heat) leaves the stone house
        // well below comfort at wake; advisory gets there, at a fuel cost
        // that is reported, not hidden.
        assert!(cold.days[1].dumb_indoor_at_wake_c < p.comfort_c - 1.0);
        assert!(cold.days[1].indoor_at_wake_c > cold.days[1].dumb_indoor_at_wake_c + 1.0);
        assert!(cold.advisory_fuel_kwh > cold.dumb_fuel_kwh);
        assert!(cold.saving_pct < 0.0);
        assert!(cold.notes.iter().any(|n| n.contains("under-heats")));
    }

    #[test]
    fn advisory_saves_fuel_for_modern_house_in_mild_weather() {
        let mut p = stone_house();
        p.age = AgeBand::Post2002;
        p.walls = Walls::ModernInsulated;
        p.pet_home_alone = false;
        let model = ThermalModel::from_profile(&p);
        let outlook = advisory_outlook(&p, &model, &constant_forecast(10.0, 7));
        // Fast-responding house: just-in-time pre-heat beats fixed timer.
        assert!(outlook.saving_pct > 0.0, "saving {}%", outlook.saving_pct);
        assert!(outlook.advisory_cost_gbp < outlook.dumb_cost_gbp);
    }

    #[test]
    fn settings_roundtrip_and_old_format() {
        let p = stone_house();
        let back = HouseProfile::from_settings(&p.to_settings()).expect("roundtrip");
        assert_eq!(back.postcode, p.postcode);
        assert_eq!(back.house_type, p.house_type);
        assert_eq!(back.age, p.age);
        assert_eq!(back.walls, p.walls);
        assert_eq!(back.heating, p.heating);
        assert_eq!(back.pet_home_alone, p.pet_home_alone);
        assert!((back.comfort_c - p.comfort_c).abs() < 0.01);
        // Slice-1 settings (no house_type/age/walls/heating) still load.
        let old = "postcode=SY23 1AA\nbedrooms=3\nfloor_area_m2=90\ncomfort_c=20.5\n";
        let loaded = HouseProfile::from_settings(old).expect("old format loads");
        assert_eq!(loaded.bedrooms, 3);
        assert!(HouseProfile::from_settings("bedrooms=3\n").is_none());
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
