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

/// A validated, normalised UK postcode, e.g. `SW1A 1AA`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Postcode {
    pub outward: String, // e.g. "SW1A"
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

// ------------------------------------------------------------------ tariff
//
// Slice 6: a real tariff model. Until now cost was one flat p/kWh and the
// standing charge was silently left out of the 7-day advisory total, which
// understated £/week and made Economy 7 / time-of-use houses (storage
// heaters, heat pumps on a cheap overnight rate) impossible to price.
// A tariff is a standing charge plus rate bands covering the whole local
// day. Bands are local clock times (Europe/London); the advisory prices
// each 15-minute step at the band in force then. Negative unit rates are
// allowed (wholesale-linked tariffs can pay you to use electricity);
// a negative standing charge is not a thing and is rejected.

/// Ofgem price-cap period the built-in defaults come from. Dated on
/// purpose: cap rates change quarterly and vary by region/payment method,
/// so these are a labelled starting point the user edits from a bill,
/// never presented as their actual tariff.
pub const PRICE_CAP_DEFAULT_PERIOD: &str = "1 Oct–31 Dec 2026";
/// GB-average Direct Debit cap, gas: unit rate p/kWh, standing p/day.
pub const PRICE_CAP_GAS: (f64, f64) = (7.97, 29.68);
/// GB-average Direct Debit cap, electricity: unit rate p/kWh, standing p/day.
pub const PRICE_CAP_ELECTRICITY: (f64, f64) = (26.32, 54.83);

#[derive(Debug, Clone, PartialEq)]
pub struct TariffBand {
    /// Local clock hours, `start_hour <= hour < end_hour`, within 0..24.
    pub start_hour: f64,
    pub end_hour: f64,
    pub p_per_kwh: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Tariff {
    /// Where these numbers came from, shown wherever a cost is shown.
    pub label: String,
    pub standing_charge_p_per_day: f64,
    /// Sorted, contiguous, covering 0..24 exactly (see `validate`).
    pub bands: Vec<TariffBand>,
}

impl Tariff {
    pub fn flat(p_per_kwh: f64, standing_charge_p_per_day: f64, label: &str) -> Tariff {
        Tariff {
            label: label.to_string(),
            standing_charge_p_per_day,
            bands: vec![TariffBand {
                start_hour: 0.0,
                end_hour: 24.0,
                p_per_kwh,
            }],
        }
    }

    /// Two-rate tariff with a cheap window that may wrap past midnight
    /// (e.g. Economy 7 style 00:00–07:00, or 23:00–06:00). The window is
    /// the user's to set — actual off-peak hours vary by meter/region.
    pub fn two_rate(
        day_p_per_kwh: f64,
        cheap_p_per_kwh: f64,
        cheap_start_hour: f64,
        cheap_end_hour: f64,
        standing_charge_p_per_day: f64,
        label: &str,
    ) -> Result<Tariff, String> {
        if !(0.0..24.0).contains(&cheap_start_hour)
            || !(0.0..=24.0).contains(&cheap_end_hour)
            || (cheap_start_hour - cheap_end_hour).abs() < 1e-9
        {
            return Err(
                "cheap-rate window must start and end at different times in the day".into(),
            );
        }
        let band = |start_hour: f64, end_hour: f64, p_per_kwh: f64| TariffBand {
            start_hour,
            end_hour,
            p_per_kwh,
        };
        let bands = if cheap_start_hour < cheap_end_hour {
            let mut v = Vec::new();
            if cheap_start_hour > 0.0 {
                v.push(band(0.0, cheap_start_hour, day_p_per_kwh));
            }
            v.push(band(cheap_start_hour, cheap_end_hour, cheap_p_per_kwh));
            if cheap_end_hour < 24.0 {
                v.push(band(cheap_end_hour, 24.0, day_p_per_kwh));
            }
            v
        } else {
            // Wraps midnight: cheap late evening and early morning.
            vec![
                band(0.0, cheap_end_hour, cheap_p_per_kwh),
                band(cheap_end_hour, cheap_start_hour, day_p_per_kwh),
                band(cheap_start_hour, 24.0, cheap_p_per_kwh),
            ]
        };
        let t = Tariff {
            label: label.to_string(),
            standing_charge_p_per_day,
            bands,
        };
        t.validate()?;
        Ok(t)
    }

    /// Built-in starting point by heating fuel: the dated Ofgem cap
    /// average for gas/electricity. Oil has no price cap, so it stays a
    /// plainly-labelled estimate with no standing charge.
    pub fn uk_default_for(heating: Heating) -> Tariff {
        match heating {
            Heating::GasBoiler => Tariff::flat(
                PRICE_CAP_GAS.0,
                PRICE_CAP_GAS.1,
                &format!(
                    "UK price-cap average for gas ({PRICE_CAP_DEFAULT_PERIOD}, Direct Debit) — edit from your bill"
                ),
            ),
            Heating::OilBoiler => Tariff::flat(
                7.0,
                0.0,
                "oil estimate (no price cap) — edit from your last delivery",
            ),
            Heating::HeatPump | Heating::StorageHeaters | Heating::DirectElectric => {
                Tariff::flat(
                    PRICE_CAP_ELECTRICITY.0,
                    PRICE_CAP_ELECTRICITY.1,
                    &format!(
                        "UK price-cap average for electricity ({PRICE_CAP_DEFAULT_PERIOD}, Direct Debit) — edit from your bill"
                    ),
                )
            }
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if !self.standing_charge_p_per_day.is_finite()
            || self.standing_charge_p_per_day < 0.0
            || self.standing_charge_p_per_day > 500.0
        {
            return Err("standing charge must be between 0 and 500p/day".into());
        }
        if self.bands.is_empty() {
            return Err("tariff has no rate bands".into());
        }
        let mut expect_start = 0.0;
        for b in &self.bands {
            if !b.start_hour.is_finite()
                || !b.end_hour.is_finite()
                || !b.p_per_kwh.is_finite()
                || b.end_hour <= b.start_hour
                || b.p_per_kwh < -100.0
                || b.p_per_kwh > 200.0
            {
                return Err("tariff band has an implausible time or rate".into());
            }
            if (b.start_hour - expect_start).abs() > 1e-9 {
                return Err(
                    "tariff bands must cover the whole day with no gaps or overlaps".into(),
                );
            }
            expect_start = b.end_hour;
        }
        if (expect_start - 24.0).abs() > 1e-9 {
            return Err("tariff bands must cover the whole day with no gaps or overlaps".into());
        }
        Ok(())
    }

    /// Unit rate (p/kWh) at a local hour of day. Hours wrap, so 24.0 and
    /// -1.0 mean midnight and 23:00 — simulation steps can run past the
    /// forecast end without a special case.
    pub fn rate_at(&self, hour_of_day: f64) -> f64 {
        let hod = hour_of_day.rem_euclid(24.0);
        self.bands
            .iter()
            .find(|b| hod >= b.start_hour && hod < b.end_hour)
            .map(|b| b.p_per_kwh)
            .unwrap_or_else(|| self.bands.last().map(|b| b.p_per_kwh).unwrap_or(0.0))
    }

    pub fn is_time_of_use(&self) -> bool {
        self.bands
            .iter()
            .any(|b| (b.p_per_kwh - self.bands[0].p_per_kwh).abs() > 1e-9)
    }

    /// Time-weighted mean unit rate — only for rough annual estimates
    /// where the timing of use is unknown. The 7-day advisory prices
    /// each step at its actual band instead.
    pub fn average_rate_p_per_kwh(&self) -> f64 {
        if self.bands.len() == 1 {
            return self.bands[0].p_per_kwh;
        }
        self.bands
            .iter()
            .map(|b| (b.end_hour - b.start_hour) * b.p_per_kwh)
            .sum::<f64>()
            / 24.0
    }

    /// Unit cost in £ for `kwh` used at `hour_of_day` (standing charge
    /// is separate — it is owed whether the heating runs or not).
    pub fn unit_cost_gbp(&self, kwh: f64, hour_of_day: f64) -> f64 {
        kwh.max(0.0) * self.rate_at(hour_of_day) / 100.0
    }

    pub fn standing_charge_gbp(&self, days: f64) -> f64 {
        days.max(0.0) * self.standing_charge_p_per_day / 100.0
    }

    fn fmt_hour(h: f64) -> String {
        let mins = (h * 60.0).round() as i64;
        format!("{:02}:{:02}", (mins / 60) % 24, mins % 60)
    }

    /// Plain-English one-liner shown next to every cost figure.
    pub fn describe(&self) -> String {
        let rates = if self.is_time_of_use() {
            self.bands
                .iter()
                .map(|b| {
                    format!(
                        "{}–{} {:.2}p/kWh",
                        Self::fmt_hour(b.start_hour),
                        Self::fmt_hour(b.end_hour),
                        b.p_per_kwh
                    )
                })
                .collect::<Vec<_>>()
                .join(", ")
        } else {
            format!("{:.2}p/kWh flat", self.bands[0].p_per_kwh)
        };
        format!(
            "{rates} + {:.2}p/day standing charge ({})",
            self.standing_charge_p_per_day, self.label
        )
    }

    /// Settings encoding: `0-7:12.00,7-24:30.00` (start-end:rate).
    pub fn bands_to_settings(&self) -> String {
        self.bands
            .iter()
            .map(|b| format!("{}-{}:{:.4}", b.start_hour, b.end_hour, b.p_per_kwh))
            .collect::<Vec<_>>()
            .join(",")
    }

    pub fn from_settings_bands(
        text: &str,
        standing_charge_p_per_day: f64,
        label: &str,
    ) -> Option<Tariff> {
        let mut bands = Vec::new();
        for part in text.split(',') {
            let (span, rate) = part.trim().split_once(':')?;
            let (start, end) = span.split_once('-')?;
            bands.push(TariffBand {
                start_hour: start.trim().parse().ok()?,
                end_hour: end.trim().parse().ok()?,
                p_per_kwh: rate.trim().parse().ok()?,
            });
        }
        let t = Tariff {
            label: label.to_string(),
            standing_charge_p_per_day,
            bands,
        };
        t.validate().ok()?;
        Some(t)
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
    /// Flat or time-of-use tariff incl. standing charge (slice 6).
    pub tariff: Tariff,
    /// Notification decision settings (slice 7a): thresholds, quiet
    /// hours, anti-nag repeat interval. Delivery (push) is slice 7b.
    pub alerts: AlertSettings,
    /// Assumed room split of the whole-house model (slices 9a/9b):
    /// each room's share of heat loss, of thermal mass (slice 15 —
    /// equal to the heat-loss share until edited/fitted separately)
    /// and of radiator
    /// output. Assumed, never measured or fitted — whole-house meter
    /// data alone cannot identify room parameters — so the dashboard
    /// shows and lets the user edit the shares, and every room figure
    /// carries the whole-house uncertainty. The whole-house model
    /// remains the default for advice and alerts. Defaults to the
    /// sample house (front room, kitchen, two bedrooms).
    pub rooms: Vec<RoomShare>,
    /// Assumed internal-wall coupling between rooms (slice 10):
    /// conductance in W/K for each pair that exchanges heat. Like the
    /// room split itself this is an assumption the user can edit on
    /// the dashboard — not measured, not fitted per room. Defaults to
    /// the sample house's assumed couplings (four rooms) or a 40 W/K
    /// neighbour chain (any other room count); a pair absent from the
    /// list, or present at 0 W/K, exchanges no heat.
    pub room_couplings: Vec<RoomCoupling>,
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
        // Annual timing of use is unknown, so a time-of-use tariff is
        // priced at its time-weighted average rate here; the 7-day
        // advisory prices each step at its real band.
        self.estimated_annual_fuel_kwh() * self.tariff.average_rate_p_per_kwh() / 100.0
            + self.tariff.standing_charge_gbp(365.0)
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
                "Heating estimate: ~{:.0} kWh of {} a year, about £{:.0} at your tariff ({}). Estimate only — learning replaces it.",
                self.estimated_annual_fuel_kwh(),
                self.heating.fuel_name(),
                self.estimated_annual_cost_gbp(),
                self.tariff.describe()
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
             tariff_label={}\ntariff_bands={}\n\
             tariff_standing_charge_p_per_day={:.2}\n\
             tariff_p_per_kwh={:.2}\nstanding_charge_p_per_day={:.2}\n\
             alerts_enabled={}\nalert_cold_threshold_c={:.1}\n\
             alert_dog_home_threshold_c={:.1}\nalert_frost_threshold_c={:.1}\n\
             alert_quiet_start_hour={:.2}\nalert_quiet_end_hour={:.2}\n\
             alert_repeat_after_hours={:.1}\nalert_hysteresis_c={:.1}\n\
             room_shares={}\nroom_c_shares={}\nroom_couplings={}\n\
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
            self.tariff.label.replace(['\n', '='], " "),
            self.tariff.bands_to_settings(),
            self.tariff.standing_charge_p_per_day,
            // Legacy flat-rate keys kept so older builds still load the
            // file (at the time-weighted average rate).
            self.tariff.average_rate_p_per_kwh(),
            self.tariff.standing_charge_p_per_day,
            self.alerts.enabled,
            self.alerts.cold_threshold_c,
            self.alerts.dog_home_threshold_c,
            self.alerts.frost_threshold_c,
            self.alerts.quiet_start_hour,
            self.alerts.quiet_end_hour,
            self.alerts.repeat_after_hours,
            self.alerts.hysteresis_c,
            room_shares_to_settings(&self.rooms),
            room_c_shares_to_settings(&self.rooms),
            room_couplings_to_settings(&self.room_couplings),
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
        let heating = match get("heating").as_deref() {
            Some("oil") => Heating::OilBoiler,
            Some("heatpump") => Heating::HeatPump,
            Some("storage") => Heating::StorageHeaters,
            Some("electric") => Heating::DirectElectric,
            _ => Heating::GasBoiler,
        };
        // Slice-6 tariff bands if present and valid; otherwise the
        // legacy flat keys; otherwise the dated price-cap default for
        // the fuel. A corrupt bands line falls back, never blocks load.
        let cap = Tariff::uk_default_for(heating);
        let standing = num(
            "tariff_standing_charge_p_per_day",
            num("standing_charge_p_per_day", cap.standing_charge_p_per_day),
        );
        let tariff = get("tariff_bands")
            .and_then(|bands| {
                Tariff::from_settings_bands(
                    &bands,
                    standing,
                    get("tariff_label").as_deref().unwrap_or("your tariff"),
                )
            })
            .unwrap_or_else(|| {
                Tariff::flat(
                    num("tariff_p_per_kwh", cap.average_rate_p_per_kwh()),
                    standing,
                    get("tariff_label").as_deref().unwrap_or(&cap.label),
                )
            });
        // Slice-7a alert settings. Absent in every older settings file:
        // defaults apply. Corrupt/out-of-range values are clamped to
        // sane bounds, never a reason to refuse the whole profile.
        let alert_defaults = AlertSettings::default();
        let alerts = AlertSettings {
            enabled: flag("alerts_enabled", alert_defaults.enabled),
            cold_threshold_c: num("alert_cold_threshold_c", alert_defaults.cold_threshold_c),
            dog_home_threshold_c: num(
                "alert_dog_home_threshold_c",
                alert_defaults.dog_home_threshold_c,
            ),
            frost_threshold_c: num("alert_frost_threshold_c", alert_defaults.frost_threshold_c),
            quiet_start_hour: num("alert_quiet_start_hour", alert_defaults.quiet_start_hour),
            quiet_end_hour: num("alert_quiet_end_hour", alert_defaults.quiet_end_hour),
            repeat_after_hours: num(
                "alert_repeat_after_hours",
                alert_defaults.repeat_after_hours,
            ),
            hysteresis_c: num("alert_hysteresis_c", alert_defaults.hysteresis_c),
        }
        .sanitised();
        // Slice-9b assumed room split. Absent in every older settings
        // file: the sample-house split applies. A corrupt line falls
        // back to the sample split, never blocks loading the profile.
        let rooms = get("room_shares")
            .and_then(|line| room_shares_from_settings(&line))
            .unwrap_or_else(sample_room_shares);
        // Slice-15 assumed thermal-mass shares. Absent in every
        // pre-slice-15 settings file: thermal mass follows heat-loss
        // share, exactly as those builds split the house. A corrupt
        // line falls back to the same, never blocks the profile.
        let rooms = get("room_c_shares")
            .and_then(|line| room_c_shares_from_settings(&line, &rooms))
            .unwrap_or(rooms);
        // Slice-10 assumed internal-wall coupling. Absent in every
        // pre-slice-10 settings file: the couplings those builds used
        // implicitly apply (sample house for four rooms, 40 W/K
        // neighbour chain otherwise), so old files behave exactly as
        // before. A corrupt line falls back to the same defaults,
        // never blocks loading the profile. An explicitly empty line
        // is honoured: no coupling between any rooms.
        let room_couplings = get("room_couplings")
            .and_then(|line| room_couplings_from_settings(&line, rooms.len()))
            .unwrap_or_else(|| default_room_couplings(rooms.len()));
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
            heating,
            comfort_c: num("comfort_c", 20.5),
            night_setback_c: num("night_setback_c", 16.0),
            away_c: num("away_c", 13.0),
            pet_home_alone: flag("pet_home_alone", false),
            tariff,
            alerts,
            rooms,
            room_couplings,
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
    SmartMeter,
    SensorsOptional,
    Review,
}

impl WizardStep {
    pub fn all() -> [WizardStep; 9] {
        [
            WizardStep::Postcode,
            WizardStep::House,
            WizardStep::WallsInsulation,
            WizardStep::Heating,
            WizardStep::PeoplePets,
            WizardStep::Tariff,
            WizardStep::SmartMeter,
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
            WizardStep::SmartMeter => "Smart meter (optional)",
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
                "From a recent bill — flat rate or cheap overnight hours (Economy 7 style) — or use the UK price-cap average for now and edit later in Settings. The standing charge is included in every £ figure."
            }
            WizardStep::SmartMeter => {
                "Connect your Bright account and half-hourly meter data arrive automatically — that is how the house learns itself. Your login stays on this device and is sent only to Bright over HTTPS. No Bright account? Skip this and import a CSV later instead."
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
#[derive(Debug, Clone, Copy, PartialEq)]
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

// ------------------------------------------------------------- multi-room
//
// Slices 9a/9b/10: the multi-room model, ported in idea (not code) from the
// retired Python prototype (`gas_model_multiroom.py`, removed 17 Dec
// 2026, in git history). The whole-house single-zone model above stays
// the default everywhere — advisory, alerts and the learning loop are
// untouched. This is an additional, opt-in lens: one thermal node per
// room, each with its own external heat loss (UA) and thermal mass
// (C), coupled to neighbouring rooms by a conductance (internal
// walls/doors), heated by a fixed radiator share of the total heat
// input, plus optional constant internal gains (cooking, people).
//
// Honest simplifications vs the Python prototype, stated rather than
// hidden: one node per room (the prototype had separate air + fabric
// states per room), and per-room parameters are *assumed splits* of
// the whole-house fit/prior — nothing here is measured per room yet,
// and with only whole-house meter data the room split is not
// identifiable. Per-room temperature series would be needed to fit
// room parameters; until then every output is an estimate carrying
// the whole-house uncertainty. Advisory only: a room setpoint here is
// a reporting reference (hours below it), never a control output —
// nothing is switched, and the deterministic controller above is
// unchanged.

/// One room as a single thermal node.
#[derive(Debug, Clone, PartialEq)]
pub struct Room {
    pub name: String,
    /// External heat-loss coefficient to outside, W/K. May be 0 for a
    /// purely internal room (it then only exchanges heat with neighbours).
    pub ua_w_per_k: f64,
    /// Thermal mass, J/K. Must be positive.
    pub c_j_per_k: f64,
    /// Share of total heating output delivered to this room (radiator
    /// share). Shares are normalised in simulation, so they need not
    /// sum to exactly 1; 0 means no radiator / radiator off.
    pub heating_share: f64,
    /// Constant internal gains, W (cooking, occupants, appliances).
    /// An assumed average, not a measurement. May be negative in the
    /// model (constant heat sink / fitted equivalent correction);
    /// assumed values a person edits are kept at 0-2000 W.
    pub internal_gain_w: f64,
    /// Reporting reference only: hours below this are summarised.
    /// Never drives heating in this slice.
    pub setpoint_c: Option<f64>,
}

/// Heat exchange between two rooms through internal walls/doors.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RoomCoupling {
    pub a: usize,
    pub b: usize,
    /// Conductance, W/K. Heat flows from the warmer room to the colder.
    pub conductance_w_per_k: f64,
}

/// A house as coupled room nodes. Construct, then `validate` (every
/// simulation entry point validates first and refuses bad input with a
/// plain-English reason rather than producing silent nonsense).
#[derive(Debug, Clone, PartialEq)]
pub struct MultiRoomModel {
    pub rooms: Vec<Room>,
    pub couplings: Vec<RoomCoupling>,
}

/// How one room takes its share of a whole-house model. `house_share`
/// splits heat loss (UA) and `thermal_mass_share` splits thermal
/// mass (C); they start equal (room time constants equal to the
/// whole house's) and slice 15 can separate them where a measured
/// series earns it. Heating share and setpoint are separate because
/// radiators are rarely sized exactly to room losses — that mismatch
/// is precisely why bedrooms undershoot and kitchens overshoot.
#[derive(Debug, Clone, PartialEq)]
pub struct RoomShare {
    pub name: String,
    /// Share of whole-house heat loss (UA). Historically also the
    /// thermal-mass share; since slice 15 the two can differ (a
    /// stone kitchen can hold far more heat than its share of the
    /// outside walls loses), so this is heat loss only.
    pub house_share: f64,
    /// Share of whole-house thermal mass (C). Defaults to
    /// `house_share` everywhere a split is first assumed, so older
    /// settings and the sample house behave exactly as before;
    /// edited separately on the dashboard or suggested by the
    /// slice-15 gated fit. Shares sum to 1 across rooms.
    pub thermal_mass_share: f64,
    pub heating_share: f64,
    pub internal_gain_w: f64,
    pub setpoint_c: Option<f64>,
}

/// Result of a multi-room simulation over a step series.
#[derive(Debug, Clone, PartialEq)]
pub struct MultiRoomSimulation {
    /// Room temperatures at each step boundary: `temps_c[0]` is the
    /// initial state, `temps_c[k + 1]` after step `k`. Inner vectors
    /// are in room order.
    pub temps_c: Vec<Vec<f64>>,
    pub dt_hours: f64,
    /// Energy accounting over the whole run, kWh of heat. Conservation:
    /// `stored_change_kwh ≈ heating_kwh + gains_kwh − external_loss_kwh`
    /// (coupling moves heat between rooms; it creates/destroys none).
    pub heating_kwh: f64,
    pub gains_kwh: f64,
    /// Heat lost to outside; negative if outside was warmer than inside.
    pub external_loss_kwh: f64,
    pub stored_change_kwh: f64,
}

/// Per-room summary of a simulation, for display and frost checks.
#[derive(Debug, Clone, PartialEq)]
pub struct RoomSummary {
    pub name: String,
    pub initial_c: f64,
    pub final_c: f64,
    pub min_c: f64,
    pub max_c: f64,
    /// Hours (step-end samples × dt) below the room's setpoint, if set.
    pub hours_below_setpoint: Option<f64>,
    /// Hours at or below the frost threshold used for the summary.
    pub hours_at_or_below_frost_c: f64,
    /// True if the room reached the frost threshold at any sample.
    pub frost_risk: bool,
}

/// One room's time constant under the assumed split (slice 16):
/// how slowly the room cools on its own heat loss,
/// tau = (thermal-mass share × whole-house C) /
/// (heat-loss share × whole-house UA). Internal-wall coupling is
/// excluded, matching the slice-15 fit report's definition, so the
/// forecast/advisory/suggestion surfaces and `--check-rooms` quote
/// the same number for the same split. Equal heat-loss and
/// thermal-mass shares give the whole-house time constant; a
/// separated thermal-mass share (slice 15) makes the room slower
/// (heavy) or faster (light) than the house average. Assumed, not
/// measured, wherever it is shown.
#[derive(Debug, Clone, PartialEq)]
pub struct RoomTimeConstant {
    pub name: String,
    pub house_share: f64,
    pub thermal_mass_share: f64,
    /// None when the room has no own heat loss (or the whole-house
    /// model is unusable): it then has no own time constant, only
    /// coupling to its neighbours.
    pub tau_hours: Option<f64>,
}

impl RoomTimeConstant {
    /// Thermal-mass share materially different from heat-loss share
    /// (the ≥3-point materiality threshold the slice-15 suggestion
    /// already uses).
    pub fn separated(&self) -> bool {
        (self.thermal_mass_share - self.house_share).abs() >= 0.03
    }
}

/// Per-room time constants for an assumed split of a whole-house
/// model (slice 16). Pure arithmetic on the shares — the split
/// preserves whole-house UA and C totals, so separating shares
/// moves room time constants apart without changing the
/// whole-house model the 7-day advisory runs on.
pub fn room_time_constants(
    whole: &ThermalModel,
    shares: &[RoomShare],
) -> Vec<RoomTimeConstant> {
    let whole_tau = if whole.ua_w_per_k.is_finite()
        && whole.ua_w_per_k > 0.0
        && whole.c_j_per_k.is_finite()
        && whole.c_j_per_k > 0.0
    {
        Some(whole.tau_hours())
    } else {
        None
    };
    shares
        .iter()
        .map(|s| RoomTimeConstant {
            name: s.name.clone(),
            house_share: s.house_share,
            thermal_mass_share: s.thermal_mass_share,
            tau_hours: match whole_tau {
                Some(tau)
                    if s.house_share.is_finite()
                        && s.house_share > 0.0
                        && s.thermal_mass_share.is_finite()
                        && s.thermal_mass_share > 0.0 =>
                {
                    Some(tau * s.thermal_mass_share / s.house_share)
                }
                _ => None,
            },
        })
        .collect()
}

/// Plain-English room time constants, shared by every shell so the
/// wording (and its honesty labels) cannot drift between surfaces.
pub fn room_time_constants_text(whole: &ThermalModel, shares: &[RoomShare]) -> String {
    let taus = room_time_constants(whole, shares);
    if taus.is_empty() {
        return String::new();
    }
    let parts: Vec<String> = taus
        .iter()
        .map(|t| match t.tau_hours {
            Some(tau) => format!("{} ~{tau:.0} h", t.name),
            None => format!("{} no own heat loss, so no own time constant", t.name),
        })
        .collect();
    format!(
        "Room time constants (assumed split, not measured; how slowly each room cools on its own heat loss, internal-wall coupling excluded): {}. A thermal-mass share bigger than the heat-loss share means a slower, heavier room; equal shares cool at the whole-house rate.",
        parts.join("; ")
    )
}

impl MultiRoomModel {
    pub fn total_ua_w_per_k(&self) -> f64 {
        self.rooms.iter().map(|r| r.ua_w_per_k).sum()
    }
    pub fn total_c_j_per_k(&self) -> f64 {
        self.rooms.iter().map(|r| r.c_j_per_k).sum()
    }

    /// Split a whole-house model (prior or fitted) into rooms. The
    /// split preserves total UA and total C exactly; heat-loss shares
    /// and thermal-mass shares must each sum to 1 (within 1e-6) so
    /// nothing is silently invented or lost. They may differ per
    /// room (slice 15): a heavy room warms and cools more slowly
    /// than its heat-loss share alone would suggest.
    pub fn split_whole_house(
        whole: &ThermalModel,
        shares: &[RoomShare],
        couplings: Vec<RoomCoupling>,
    ) -> Result<MultiRoomModel, String> {
        if !whole.ua_w_per_k.is_finite()
            || !whole.c_j_per_k.is_finite()
            || whole.ua_w_per_k < 0.0
            || whole.c_j_per_k <= 0.0
        {
            return Err("whole-house model has invalid UA/C".to_string());
        }
        let total_share: f64 = shares.iter().map(|s| s.house_share).sum();
        if shares.is_empty() || (total_share - 1.0).abs() > 1e-6 {
            return Err(format!(
                "room house shares must sum to 1 (got {total_share:.4})"
            ));
        }
        let total_c_share: f64 = shares.iter().map(|s| s.thermal_mass_share).sum();
        if (total_c_share - 1.0).abs() > 1e-6 {
            return Err(format!(
                "room thermal-mass shares must sum to 1 (got {total_c_share:.4})"
            ));
        }
        let rooms = shares
            .iter()
            .map(|s| Room {
                name: s.name.clone(),
                ua_w_per_k: whole.ua_w_per_k * s.house_share,
                c_j_per_k: whole.c_j_per_k * s.thermal_mass_share,
                heating_share: s.heating_share,
                internal_gain_w: s.internal_gain_w,
                setpoint_c: s.setpoint_c,
            })
            .collect();
        let model = MultiRoomModel { rooms, couplings };
        model.validate()?;
        Ok(model)
    }

    /// Synthetic sample house: front room (thermostat), kitchen and two
    /// bedrooms — the retired prototype's room set and assumed radiator
    /// shares/couplings, as a split of whatever whole-house model is
    /// passed in. Assumed, not measured; labelled as such wherever shown.
    pub fn sample_house(whole: &ThermalModel) -> MultiRoomModel {
        MultiRoomModel::split_whole_house(whole, &sample_room_shares(), sample_room_couplings())
            .expect("sample house shares sum to 1")
    }

    /// Build the multi-room model from a (possibly user-edited) assumed
    /// room split of the whole-house model (slice 9b), with the
    /// default assumed internal-wall couplings for the room count
    /// (see `default_room_couplings`). Room shares are validated and
    /// must sum to 1 (see `normalise_room_shares` for the editing
    /// path).
    pub fn from_room_shares(
        whole: &ThermalModel,
        shares: &[RoomShare],
    ) -> Result<MultiRoomModel, String> {
        let couplings = default_room_couplings(shares.len());
        MultiRoomModel::from_room_shares_and_couplings(whole, shares, &couplings)
    }

    /// As `from_room_shares`, with explicit (possibly user-edited,
    /// slice 10) assumed internal-wall couplings. Shares, gains,
    /// reporting setpoints and couplings are all validated in plain
    /// English; every one of them remains an assumption, labelled as
    /// such wherever shown — editing a guess does not make it a
    /// measurement.
    pub fn from_room_shares_and_couplings(
        whole: &ThermalModel,
        shares: &[RoomShare],
        couplings: &[RoomCoupling],
    ) -> Result<MultiRoomModel, String> {
        validate_room_shares(shares)?;
        validate_room_couplings(couplings, shares.len())?;
        MultiRoomModel::split_whole_house(whole, shares, couplings.to_vec())
    }

    /// Same rooms with every external UA scaled — the uncertainty lens:
    /// run at (1 − u) and (1 + u) to bracket room temperatures at the
    /// whole-house uncertainty u. Coupling is left unscaled (internal
    /// walls are not what the meter fit is uncertain about).
    pub fn with_ua_scale(&self, factor: f64) -> MultiRoomModel {
        let mut m = self.clone();
        for room in &mut m.rooms {
            room.ua_w_per_k *= factor;
        }
        m
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.rooms.is_empty() {
            return Err("multi-room model has no rooms".to_string());
        }
        for (i, room) in self.rooms.iter().enumerate() {
            if room.name.trim().is_empty() {
                return Err(format!("room {i} has no name"));
            }
            if self.rooms[..i].iter().any(|r| r.name == room.name) {
                return Err(format!("duplicate room name '{}'", room.name));
            }
            if !room.ua_w_per_k.is_finite() || room.ua_w_per_k < 0.0 {
                return Err(format!("room '{}' has invalid UA", room.name));
            }
            if !room.c_j_per_k.is_finite() || room.c_j_per_k <= 0.0 {
                return Err(format!("room '{}' has invalid thermal mass", room.name));
            }
            if !room.heating_share.is_finite() || room.heating_share < 0.0 {
                return Err(format!("room '{}' has invalid heating share", room.name));
            }
            // Negative gains are allowed in the model: a constant
            // heat sink (open window, slice-11 fitted equivalent
            // correction). Assumed gains a person types stay
            // 0-2000 W via `validate_room_shares`.
            if !room.internal_gain_w.is_finite() {
                return Err(format!("room '{}' has invalid internal gains", room.name));
            }
            if let Some(sp) = room.setpoint_c {
                if !sp.is_finite() {
                    return Err(format!("room '{}' has invalid setpoint", room.name));
                }
            }
        }
        for (i, c) in self.couplings.iter().enumerate() {
            if c.a >= self.rooms.len() || c.b >= self.rooms.len() {
                return Err("coupling refers to a room that does not exist".to_string());
            }
            if c.a == c.b {
                return Err(format!(
                    "room '{}' cannot be coupled to itself",
                    self.rooms[c.a].name
                ));
            }
            if !c.conductance_w_per_k.is_finite() || c.conductance_w_per_k < 0.0 {
                return Err("coupling conductance must be zero or more".to_string());
            }
            let dup = self.couplings[..i]
                .iter()
                .any(|o| (o.a == c.a && o.b == c.b) || (o.a == c.b && o.b == c.a));
            if dup {
                return Err(format!(
                    "duplicate coupling between '{}' and '{}'",
                    self.rooms[c.a].name, self.rooms[c.b].name
                ));
            }
        }
        Ok(())
    }

    /// Advance all rooms by `dt_hours` at constant outside temperature
    /// and total heating output (split by normalised radiator shares).
    /// Explicit Euler with internal sub-stepping so a coarse caller
    /// step (e.g. hourly forecast) stays stable for small/fast rooms.
    pub fn step(
        &self,
        temps_c: &[f64],
        t_out_c: f64,
        total_heating_w: f64,
        dt_hours: f64,
    ) -> Result<Vec<f64>, String> {
        let sim = self.simulate(temps_c, &[t_out_c], &[total_heating_w], dt_hours)?;
        Ok(sim.temps_c.into_iter().nth(1).unwrap_or_default())
    }

    /// Simulate over a forecast horizon: one outside temperature and
    /// one total heating output per step, each step `dt_hours` long.
    pub fn simulate(
        &self,
        initial_c: &[f64],
        outdoor_c: &[f64],
        heating_w: &[f64],
        dt_hours: f64,
    ) -> Result<MultiRoomSimulation, String> {
        self.validate()?;
        if initial_c.len() != self.rooms.len() {
            return Err(format!(
                "expected {} initial room temperatures, got {}",
                self.rooms.len(),
                initial_c.len()
            ));
        }
        if outdoor_c.len() != heating_w.len() {
            return Err(format!(
                "outside series ({} steps) and heating series ({} steps) differ in length",
                outdoor_c.len(),
                heating_w.len()
            ));
        }
        if !dt_hours.is_finite() || dt_hours <= 0.0 {
            return Err("step length must be a positive number of hours".to_string());
        }
        if initial_c
            .iter()
            .chain(outdoor_c)
            .chain(heating_w)
            .any(|v| !v.is_finite())
        {
            return Err("temperatures and heating must be finite numbers".to_string());
        }
        if heating_w.iter().any(|q| *q < 0.0) {
            return Err("heating output cannot be negative".to_string());
        }
        let share_total: f64 = self.rooms.iter().map(|r| r.heating_share).sum();
        if share_total <= 0.0 && heating_w.iter().any(|q| *q > 0.0) {
            return Err("heating is on but no room has a radiator share to receive it".to_string());
        }
        // Sub-step so dt <= 0.2 * fastest room time constant (external
        // loss + all couplings), keeping explicit Euler stable/accurate.
        let mut min_tau_h = f64::INFINITY;
        for (i, room) in self.rooms.iter().enumerate() {
            let g: f64 = room.ua_w_per_k
                + self
                    .couplings
                    .iter()
                    .filter(|c| c.a == i || c.b == i)
                    .map(|c| c.conductance_w_per_k)
                    .sum::<f64>();
            if g > 0.0 {
                min_tau_h = min_tau_h.min(room.c_j_per_k / g / 3600.0);
            }
        }
        let substeps = if min_tau_h.is_finite() {
            ((dt_hours / (0.2 * min_tau_h)).ceil() as usize).clamp(1, 100_000)
        } else {
            1
        };
        let sub_dt_h = dt_hours / substeps as f64;
        let mut temps: Vec<f64> = initial_c.to_vec();
        let mut trajectory = vec![temps.clone()];
        let (mut heating_kwh, mut gains_kwh, mut external_loss_kwh) = (0.0, 0.0, 0.0);
        for step in 0..outdoor_c.len() {
            let t_out = outdoor_c[step];
            let q_total = heating_w[step];
            for _ in 0..substeps {
                // Energy accounting at sub-step start temperatures makes
                // conservation exact for the Euler update below.
                heating_kwh += q_total * sub_dt_h / 1000.0;
                let mut next = temps.clone();
                for (i, room) in self.rooms.iter().enumerate() {
                    let q_room = if share_total > 0.0 {
                        q_total * room.heating_share / share_total
                    } else {
                        0.0
                    };
                    let external_w = room.ua_w_per_k * (temps[i] - t_out);
                    let mut coupling_w = 0.0;
                    for c in &self.couplings {
                        if c.a == i {
                            coupling_w += c.conductance_w_per_k * (temps[i] - temps[c.b]);
                        } else if c.b == i {
                            coupling_w += c.conductance_w_per_k * (temps[i] - temps[c.a]);
                        }
                    }
                    gains_kwh += room.internal_gain_w * sub_dt_h / 1000.0;
                    external_loss_kwh += external_w * sub_dt_h / 1000.0;
                    next[i] = temps[i]
                        + sub_dt_h
                            * 3600.0
                            * (q_room + room.internal_gain_w - external_w - coupling_w)
                            / room.c_j_per_k;
                }
                temps = next;
            }
            trajectory.push(temps.clone());
        }
        let stored_change_kwh: f64 = self
            .rooms
            .iter()
            .zip(&temps)
            .zip(initial_c)
            .map(|((room, end), start)| room.c_j_per_k * (end - start) / 3.6e6)
            .sum();
        Ok(MultiRoomSimulation {
            temps_c: trajectory,
            dt_hours,
            heating_kwh,
            gains_kwh,
            external_loss_kwh,
            stored_change_kwh,
        })
    }

    /// Steady-state room temperatures at constant outside temperature
    /// and heating output — solves the linear balance exactly
    /// (Gaussian elimination; room counts are small). Errors if the
    /// system is singular, e.g. no room loses heat to outside.
    pub fn steady_state_c(&self, t_out_c: f64, total_heating_w: f64) -> Result<Vec<f64>, String> {
        self.validate()?;
        if !t_out_c.is_finite() || !total_heating_w.is_finite() || total_heating_w < 0.0 {
            return Err(
                "steady state needs a finite outside temperature and heating >= 0".to_string(),
            );
        }
        let n = self.rooms.len();
        let share_total: f64 = self.rooms.iter().map(|r| r.heating_share).sum();
        if share_total <= 0.0 && total_heating_w > 0.0 {
            return Err("heating is on but no room has a radiator share to receive it".to_string());
        }
        // (UA_i + sum_j G_ij) T_i - sum_j G_ij T_j
        //     = UA_i * T_out + share_i * Q + gains_i
        let mut a: Vec<Vec<f64>> = vec![vec![0.0; n + 1]; n];
        for (i, room) in self.rooms.iter().enumerate() {
            a[i][i] = room.ua_w_per_k;
            let q_room = if share_total > 0.0 {
                total_heating_w * room.heating_share / share_total
            } else {
                0.0
            };
            a[i][n] = room.ua_w_per_k * t_out_c + q_room + room.internal_gain_w;
        }
        for c in &self.couplings {
            a[c.a][c.a] += c.conductance_w_per_k;
            a[c.b][c.b] += c.conductance_w_per_k;
            a[c.a][c.b] -= c.conductance_w_per_k;
            a[c.b][c.a] -= c.conductance_w_per_k;
        }
        for col in 0..n {
            let pivot = (col..n)
                .max_by(|&x, &y| a[x][col].abs().partial_cmp(&a[y][col].abs()).unwrap())
                .unwrap();
            if a[pivot][col].abs() < 1e-12 {
                return Err(
                    "no steady state: heat has no path out of the house (all room UA zero?)"
                        .to_string(),
                );
            }
            a.swap(col, pivot);
            for row in 0..n {
                if row != col && a[row][col] != 0.0 {
                    let factor = a[row][col] / a[col][col];
                    for k in col..=n {
                        a[row][k] -= factor * a[col][k];
                    }
                }
            }
        }
        Ok((0..n).map(|i| a[i][n] / a[i][i]).collect())
    }

    /// Per-room summaries of a simulation. `frost_threshold_c` matches
    /// the slice-7a alert default (7 °C) unless the caller says else.
    pub fn summarise(&self, sim: &MultiRoomSimulation, frost_threshold_c: f64) -> Vec<RoomSummary> {
        self.rooms
            .iter()
            .enumerate()
            .map(|(i, room)| {
                let series: Vec<f64> = sim.temps_c.iter().map(|t| t[i]).collect();
                let step_ends = &series[1.min(series.len())..];
                RoomSummary {
                    name: room.name.clone(),
                    initial_c: series.first().copied().unwrap_or(f64::NAN),
                    final_c: series.last().copied().unwrap_or(f64::NAN),
                    min_c: series.iter().copied().fold(f64::INFINITY, f64::min),
                    max_c: series.iter().copied().fold(f64::NEG_INFINITY, f64::max),
                    hours_below_setpoint: room.setpoint_c.map(|sp| {
                        step_ends.iter().filter(|t| **t < sp).count() as f64 * sim.dt_hours
                    }),
                    hours_at_or_below_frost_c: step_ends
                        .iter()
                        .filter(|t| **t <= frost_threshold_c)
                        .count() as f64
                        * sim.dt_hours,
                    frost_risk: series.iter().any(|t| *t <= frost_threshold_c),
                }
            })
            .collect()
    }
}

/// The sample house's assumed room split (slice 9a): front room
/// (thermostat), kitchen and two bedrooms — the retired prototype's
/// room set and assumed shares. This is the default until the user
/// edits the assumptions on the dashboard (slices 9b/10); assumed, not
/// measured, and labelled as such wherever shown.
pub fn sample_room_shares() -> Vec<RoomShare> {
    let share = |name: &str, house: f64, heating: f64, gain: f64, setpoint: f64| RoomShare {
        name: name.to_string(),
        house_share: house,
        thermal_mass_share: house,
        heating_share: heating,
        internal_gain_w: gain,
        setpoint_c: Some(setpoint),
    };
    vec![
        share("Front room", 0.34, 0.38, 60.0, 20.5),
        share("Kitchen", 0.22, 0.18, 120.0, 20.0),
        share("Bedroom 1", 0.22, 0.22, 20.0, 18.0),
        share("Bedroom 2", 0.22, 0.22, 20.0, 18.0),
    ]
}

/// The sample house's assumed internal-wall couplings, W/K.
/// Indices: 0 front, 1 kitchen, 2 bedroom 1, 3 bedroom 2.
pub fn sample_room_couplings() -> Vec<RoomCoupling> {
    let coupling = |a: usize, b: usize, g: f64| RoomCoupling {
        a,
        b,
        conductance_w_per_k: g,
    };
    vec![
        coupling(0, 1, 80.0),
        coupling(0, 2, 40.0),
        coupling(0, 3, 40.0),
        coupling(1, 2, 20.0),
        coupling(1, 3, 20.0),
        coupling(2, 3, 30.0),
    ]
}

/// The assumed internal-wall couplings used until the user edits them
/// (slice 10): the sample house's couplings for a four-room split (by
/// position — front room to kitchen strongest), and a simple 40 W/K
/// chain between neighbouring rooms for any other room count. These
/// are exactly the couplings pre-slice-10 builds applied implicitly,
/// so older settings files behave as before. Assumed, not measured.
pub fn default_room_couplings(room_count: usize) -> Vec<RoomCoupling> {
    if room_count == 4 {
        sample_room_couplings()
    } else {
        (0..room_count.saturating_sub(1))
            .map(|i| RoomCoupling {
                a: i,
                b: i + 1,
                conductance_w_per_k: 40.0,
            })
            .collect()
    }
}

/// Largest internal-wall conductance the editing path accepts, W/K.
/// The sample house's strongest coupling (front room to kitchen,
/// effectively open-plan) is 80 W/K; 500 W/K would be a very large
/// opening between rooms. Beyond that is a typing error, not a house
/// — refused rather than simulated. (The thermal model itself
/// accepts any non-negative conductance; this cap is for assumed
/// parameters a person types, like the gains/setpoint bounds in
/// `validate_room_shares`.)
pub const MAX_ROOM_COUPLING_W_PER_K: f64 = 500.0;

/// Check assumed internal-wall couplings are usable, in plain
/// English. Zero is allowed (well-insulated internal wall, doors
/// kept shut — or simply "no heat exchange assumed"); a pair may
/// also be absent entirely, which means the same.
pub fn validate_room_couplings(
    couplings: &[RoomCoupling],
    room_count: usize,
) -> Result<(), String> {
    for (i, c) in couplings.iter().enumerate() {
        if c.a >= room_count || c.b >= room_count {
            return Err("internal-wall coupling refers to a room that does not exist".to_string());
        }
        if c.a == c.b {
            return Err("a room cannot be coupled to itself".to_string());
        }
        if !c.conductance_w_per_k.is_finite()
            || !(0.0..=MAX_ROOM_COUPLING_W_PER_K).contains(&c.conductance_w_per_k)
        {
            return Err(format!(
                "internal-wall coupling must be between 0 and {MAX_ROOM_COUPLING_W_PER_K:.0} W/K"
            ));
        }
        let dup = couplings[..i]
            .iter()
            .any(|o| (o.a == c.a && o.b == c.b) || (o.a == c.b && o.b == c.a));
        if dup {
            return Err("duplicate internal-wall coupling between the same two rooms".to_string());
        }
    }
    Ok(())
}

/// Settings-file encoding of the assumed internal-wall couplings
/// (slice 10), one line: `a-b:conductance_w_per_k` per pair (room
/// indices into the `room_shares` order), pairs separated by `;`.
/// An empty list encodes as an empty line, meaning no coupling.
pub fn room_couplings_to_settings(couplings: &[RoomCoupling]) -> String {
    couplings
        .iter()
        .map(|c| format!("{}-{}:{:.1}", c.a, c.b, c.conductance_w_per_k))
        .collect::<Vec<_>>()
        .join(";")
}

/// Parse the settings line back. `None` on anything unusable — the
/// caller falls back to `default_room_couplings`, so a corrupt or
/// hand-edited line never blocks loading the profile (same rule as
/// `room_shares`). An empty line is usable and means no coupling.
pub fn room_couplings_from_settings(line: &str, room_count: usize) -> Option<Vec<RoomCoupling>> {
    if line.trim().is_empty() {
        return Some(Vec::new());
    }
    let mut couplings = Vec::new();
    for part in line.split(';') {
        let (pair, conductance) = part.split_once(':')?;
        let (a, b) = pair.split_once('-')?;
        couplings.push(RoomCoupling {
            a: a.trim().parse().ok()?,
            b: b.trim().parse().ok()?,
            conductance_w_per_k: conductance.trim().parse().ok()?,
        });
    }
    validate_room_couplings(&couplings, room_count).ok()?;
    Some(couplings)
}

/// Check an assumed room split is usable, in plain English. Heat-loss
/// and thermal-mass shares must be positive (a room with no thermal
/// mass would swing instantly) and each sum to 1; radiator shares may
/// be zero (radiator off / no radiator) but at least one room must
/// receive heat.
pub fn validate_room_shares(shares: &[RoomShare]) -> Result<(), String> {
    if shares.is_empty() || shares.len() > 12 {
        return Err("room split needs between 1 and 12 rooms".to_string());
    }
    for (i, room) in shares.iter().enumerate() {
        if room.name.trim().is_empty() {
            return Err(format!("room {} has no name", i + 1));
        }
        if shares[..i].iter().any(|r| r.name == room.name) {
            return Err(format!("duplicate room name '{}'", room.name));
        }
        if !room.house_share.is_finite() || room.house_share <= 0.0 {
            return Err(format!(
                "room '{}' needs a positive share of the house",
                room.name
            ));
        }
        if !room.thermal_mass_share.is_finite() || room.thermal_mass_share <= 0.0 {
            return Err(format!(
                "room '{}' needs a positive share of the thermal mass",
                room.name
            ));
        }
        if !room.heating_share.is_finite() || room.heating_share < 0.0 {
            return Err(format!(
                "room '{}' has an invalid radiator share",
                room.name
            ));
        }
        if !room.internal_gain_w.is_finite() || !(0.0..=2000.0).contains(&room.internal_gain_w) {
            return Err(format!(
                "room '{}' has implausible internal gains",
                room.name
            ));
        }
        if let Some(sp) = room.setpoint_c {
            if !sp.is_finite() || !(5.0..=30.0).contains(&sp) {
                return Err(format!("room '{}' has an implausible setpoint", room.name));
            }
        }
    }
    let house_total: f64 = shares.iter().map(|r| r.house_share).sum();
    if (house_total - 1.0).abs() > 1e-6 {
        return Err(format!(
            "room house shares must sum to 1 (got {house_total:.4})"
        ));
    }
    let c_total: f64 = shares.iter().map(|r| r.thermal_mass_share).sum();
    if (c_total - 1.0).abs() > 1e-6 {
        return Err(format!(
            "room thermal-mass shares must sum to 1 (got {c_total:.4})"
        ));
    }
    if shares.iter().map(|r| r.heating_share).sum::<f64>() <= 0.0 {
        return Err("at least one room needs a radiator share above zero".to_string());
    }
    Ok(())
}

/// The editing path (slice 9b dashboard form): percentages a person
/// typed rarely sum to exactly 100, so rescale heat-loss, thermal-mass
/// and radiator shares proportionally to sum to 1 — the relative sizes
/// the user asked for are kept, and the dashboard shows the rescaled
/// values. Refuses nonsense (non-positive shares, no radiator
/// anywhere) rather than silently inventing a split.
pub fn normalise_room_shares(shares: &[RoomShare]) -> Result<Vec<RoomShare>, String> {
    let house_total: f64 = shares.iter().map(|r| r.house_share).sum();
    let c_total: f64 = shares.iter().map(|r| r.thermal_mass_share).sum();
    let heating_total: f64 = shares.iter().map(|r| r.heating_share).sum();
    if !house_total.is_finite() || house_total <= 0.0 {
        return Err("room house shares must add up to more than zero".to_string());
    }
    if !c_total.is_finite() || c_total <= 0.0 {
        return Err("room thermal-mass shares must add up to more than zero".to_string());
    }
    if !heating_total.is_finite() || heating_total <= 0.0 {
        return Err("at least one room needs a radiator share above zero".to_string());
    }
    let normalised: Vec<RoomShare> = shares
        .iter()
        .map(|r| RoomShare {
            house_share: r.house_share / house_total,
            thermal_mass_share: r.thermal_mass_share / c_total,
            heating_share: r.heating_share / heating_total,
            ..r.clone()
        })
        .collect();
    validate_room_shares(&normalised)?;
    Ok(normalised)
}

/// Settings-file encoding of the assumed room split (slice 9b), one
/// line: `Name|house_share|heating_share|gain_w|setpoint_c` per room,
/// rooms separated by `;`, empty setpoint = none. Names are sanitised
/// of the separators so the line always parses back.
pub fn room_shares_to_settings(shares: &[RoomShare]) -> String {
    shares
        .iter()
        .map(|r| {
            format!(
                "{}|{:.4}|{:.4}|{:.0}|{}",
                r.name.replace(['|', ';', '=', '\n'], " "),
                r.house_share,
                r.heating_share,
                r.internal_gain_w,
                r.setpoint_c
                    .map(|sp| format!("{sp:.1}"))
                    .unwrap_or_default()
            )
        })
        .collect::<Vec<_>>()
        .join(";")
}

/// Parse the settings line back. `None` on anything unusable — the
/// caller falls back to the sample split, so a corrupt or hand-edited
/// line never blocks loading the profile (same rule as tariff bands).
/// Shares are renormalised, so rounding in the file cannot break the
/// sum-to-1 requirement.
pub fn room_shares_from_settings(line: &str) -> Option<Vec<RoomShare>> {
    let mut shares = Vec::new();
    for part in line.split(';') {
        let fields: Vec<&str> = part.split('|').collect();
        if fields.len() != 5 {
            return None;
        }
        let house_share: f64 = fields[1].trim().parse().ok()?;
        shares.push(RoomShare {
            name: fields[0].trim().to_string(),
            house_share,
            // Thermal-mass share rides in its own settings line
            // (slice 15, `room_c_shares=`); until that line is
            // applied it follows the heat-loss share, exactly as
            // every pre-slice-15 build split the house.
            thermal_mass_share: house_share,
            heating_share: fields[2].trim().parse().ok()?,
            internal_gain_w: fields[3].trim().parse().ok()?,
            setpoint_c: if fields[4].trim().is_empty() {
                None
            } else {
                Some(fields[4].trim().parse().ok()?)
            },
        });
    }
    normalise_room_shares(&shares).ok()
}

/// Settings-file encoding of the assumed thermal-mass shares
/// (slice 15), one line: comma-separated shares in `room_shares`
/// room order. Its own line, like couplings (slice 10), so older
/// builds ignore it and keep splitting thermal mass by heat-loss
/// share, and pre-slice-15 files (no line) behave exactly as before.
pub fn room_c_shares_to_settings(shares: &[RoomShare]) -> String {
    shares
        .iter()
        .map(|r| format!("{:.4}", r.thermal_mass_share))
        .collect::<Vec<_>>()
        .join(",")
}

/// Apply a `room_c_shares=` settings line to a parsed room split.
/// `None` on anything unusable (wrong count, non-positive, not a
/// number) — the caller keeps thermal mass following heat-loss
/// share, so a corrupt line never blocks loading the profile.
/// Shares are renormalised, so rounding cannot break sum-to-1.
pub fn room_c_shares_from_settings(line: &str, shares: &[RoomShare]) -> Option<Vec<RoomShare>> {
    let values: Vec<f64> = line
        .split(',')
        .map(|v| v.trim().parse::<f64>().ok())
        .collect::<Option<Vec<_>>>()?;
    if values.len() != shares.len() {
        return None;
    }
    let mut out = shares.to_vec();
    for (room, value) in out.iter_mut().zip(values) {
        room.thermal_mass_share = value;
    }
    normalise_room_shares(&out).ok()
}

/// The sample multi-room scenario as JSON (slice 9a): the assumed room
/// split of a whole-house model, for inspection/editing. Committed
/// example: `scenarios/multi_room_example.json`. Descriptive only —
/// nothing parses it back yet, and it says so in the file.
pub fn sample_multi_room_scenario_json(whole: &ThermalModel) -> String {
    let model = MultiRoomModel::sample_house(whole);
    let mut out = String::from(
        "{\n  \"name\": \"multi_room_example\",\n  \"description\": \"Slice 9a sample: front room (thermostat), kitchen, two bedrooms as an assumed split of the whole-house model. Room shares, radiator shares and couplings are assumed, not measured; per-room fitting needs per-room temperature series. Descriptive example only - nothing parses this file back yet.\",\n",
    );
    out.push_str(&format!(
        "  \"whole_house\": {{ \"ua_w_per_k\": {:.1}, \"c_mj_per_k\": {:.2} }},\n  \"rooms\": [\n",
        whole.ua_w_per_k,
        whole.c_j_per_k / 1.0e6
    ));
    for (i, room) in model.rooms.iter().enumerate() {
        out.push_str(&format!(
            "    {{ \"name\": \"{}\", \"ua_w_per_k\": {:.1}, \"c_mj_per_k\": {:.2}, \"heating_share\": {:.2}, \"internal_gain_w\": {:.0}, \"setpoint_c\": {} }}{}\n",
            room.name,
            room.ua_w_per_k,
            room.c_j_per_k / 1.0e6,
            room.heating_share,
            room.internal_gain_w,
            room.setpoint_c
                .map(|sp| format!("{sp:.1}"))
                .unwrap_or_else(|| "null".to_string()),
            if i + 1 < model.rooms.len() { "," } else { "" }
        ));
    }
    out.push_str("  ],\n  \"couplings\": [\n");
    for (i, c) in model.couplings.iter().enumerate() {
        out.push_str(&format!(
            "    {{ \"between\": [\"{}\", \"{}\"], \"conductance_w_per_k\": {:.0} }}{}\n",
            model.rooms[c.a].name,
            model.rooms[c.b].name,
            c.conductance_w_per_k,
            if i + 1 < model.couplings.len() {
                ","
            } else {
                ""
            }
        ));
    }
    out.push_str("  ]\n}\n");
    out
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

/// How much the house model can be trusted, in plain words. Before any
/// meter import this is prior-only (wizard estimates, ±30%); the slice-3
/// learning loop narrows it as data earn that. Uncertainty is shown,
/// never hidden.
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
    /// Lowest predicted indoor temperature that day, advisory vs timer,
    /// and when the timer low point falls (slice 7a: this is what the
    /// house-cold / dog-home / frost alerts are decided on).
    pub advisory_min_indoor_c: f64,
    pub dumb_min_indoor_c: f64,
    pub dumb_min_when: String,
    /// Estimated fuel use for the day (kWh of gas/oil/electricity).
    pub advisory_fuel_kwh: f64,
    pub dumb_fuel_kwh: f64,
    /// Unit cost for the day in £, priced step-by-step at the tariff
    /// band in force (standing charge excluded — same for both).
    pub advisory_unit_cost_gbp: f64,
    pub dumb_unit_cost_gbp: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AdvisoryOutlook {
    pub days: Vec<DayAdvice>,
    pub advisory_fuel_kwh: f64,
    pub dumb_fuel_kwh: f64,
    /// Total £ for the period including standing charge (slice 6 —
    /// before that the standing charge was left out and £/week read low).
    pub advisory_cost_gbp: f64,
    pub dumb_cost_gbp: f64,
    /// Unit-cost part only, priced at the band in force each step.
    pub advisory_unit_cost_gbp: f64,
    pub dumb_unit_cost_gbp: f64,
    /// Standing charge for the period — identical for both, so it does
    /// not change the saving, but it is part of the bill.
    pub standing_charge_gbp: f64,
    /// £ saved by advisory vs dumb timer (positive = advisory cheaper).
    pub saving_gbp: f64,
    /// Effective unit rate actually paid (unit £ / kWh, in pence) —
    /// where a time-of-use tariff shows up. 0 when no fuel is used.
    pub advisory_effective_p_per_kwh: f64,
    pub dumb_effective_p_per_kwh: f64,
    pub tariff_description: String,
    /// Positive = advisory uses less fuel than the dumb timer. Can be
    /// negative in cold weather, when the timer simply under-heats and
    /// the house never reaches comfort — reported honestly either way.
    pub saving_pct: f64,
    pub uncertainty_pct: f64,
    pub uncertainty_label: String,
    /// Per-room time constants under the profile's assumed split
    /// (slice 16), so advisory/suggestion surfaces can name how
    /// fast each room cools. The outlook itself stays whole-house:
    /// the split preserves UA/C totals, so separated thermal-mass
    /// shares do not change these 7-day figures — the rooms view
    /// and cold-room suggestion are where they bite.
    pub room_time_constants: Vec<RoomTimeConstant>,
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
    unit_cost_gbp: Vec<f64>,
    indoor_at_wake: Vec<f64>,
    indoor_at_home: Vec<f64>,
    min_indoor: Vec<f64>,
    min_when: Vec<String>,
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
    advisory_outlook_with_learning(profile, model, forecast, &LearningState::prior_only())
}

/// Advisory outlook with an explicit learning state — the fitted model
/// and its honest uncertainty once meter data have been imported
/// (slice 3), or the prior-only state before that.
pub fn advisory_outlook_with_learning(
    profile: &HouseProfile,
    model: &ThermalModel,
    forecast: &Forecast,
    learning: &LearningState,
) -> AdvisoryOutlook {
    let learning = learning.clone();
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
            advisory_min_indoor_c: advisory.min_indoor.get(i).copied().unwrap_or(f64::NAN),
            dumb_min_indoor_c: dumb.min_indoor.get(i).copied().unwrap_or(f64::NAN),
            dumb_min_when: dumb.min_when.get(i).cloned().unwrap_or_default(),
            advisory_fuel_kwh: advisory.fuel_kwh.get(i).copied().unwrap_or(0.0),
            dumb_fuel_kwh: dumb.fuel_kwh.get(i).copied().unwrap_or(0.0),
            advisory_unit_cost_gbp: advisory.unit_cost_gbp.get(i).copied().unwrap_or(0.0),
            dumb_unit_cost_gbp: dumb.unit_cost_gbp.get(i).copied().unwrap_or(0.0),
        })
        .collect();
    let advisory_fuel: f64 = days.iter().map(|d| d.advisory_fuel_kwh).sum();
    let dumb_fuel: f64 = days.iter().map(|d| d.dumb_fuel_kwh).sum();
    let advisory_unit: f64 = days.iter().map(|d| d.advisory_unit_cost_gbp).sum();
    let dumb_unit: f64 = days.iter().map(|d| d.dumb_unit_cost_gbp).sum();
    let standing = profile.tariff.standing_charge_gbp(days.len() as f64);
    let effective = |unit_gbp: f64, kwh: f64| {
        if kwh > 0.0 {
            unit_gbp * 100.0 / kwh
        } else {
            0.0
        }
    };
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
    if profile.tariff.is_time_of_use() && advisory_fuel > 0.0 && dumb_fuel > 0.0 {
        notes.push(format!(
            "Time-of-use tariff: advisory heating pays an effective {:.1}p/kWh vs the timer's {:.1}p/kWh, because of when the heat runs (estimate).",
            effective(advisory_unit, advisory_fuel),
            effective(dumb_unit, dumb_fuel)
        ));
    }
    // Slice 16: say plainly what separated thermal-mass shares do
    // and do not change. This outlook is whole-house and the split
    // preserves UA/C totals, so it is identical tied or separated;
    // the rooms forecast and cold-room suggestion run the split and
    // do move. Naming the fastest/slowest room stops a typed
    // slice-15 fit looking like it did nothing.
    let room_taus = room_time_constants(model, &profile.rooms);
    if room_taus.iter().any(|t| t.separated()) {
        let mut with_tau: Vec<&RoomTimeConstant> =
            room_taus.iter().filter(|t| t.tau_hours.is_some()).collect();
        with_tau.sort_by(|a, b| {
            a.tau_hours
                .unwrap()
                .partial_cmp(&b.tau_hours.unwrap())
                .unwrap()
        });
        if let (Some(fastest), Some(slowest)) = (with_tau.first(), with_tau.last()) {
            notes.push(format!(
                "Room thermal-mass shares differ from heat-loss shares (assumed split, not measured): {} cools fastest (~{:.0} h time constant), {} slowest (~{:.0} h), whole house ~{:.0} h. This 7-day advisory is whole-house and the split preserves its totals, so these figures do not change with the room split; the rooms view and cold-room suggestion use the separated shares. Whole-house uncertainty ±{:.0}% applies; room-share uncertainty is not included in that figure.",
                fastest.name,
                fastest.tau_hours.unwrap(),
                slowest.name,
                slowest.tau_hours.unwrap(),
                model.tau_hours(),
                learning.uncertainty_pct
            ));
        }
    }
    AdvisoryOutlook {
        days,
        advisory_fuel_kwh: advisory_fuel,
        dumb_fuel_kwh: dumb_fuel,
        advisory_cost_gbp: advisory_unit + standing,
        dumb_cost_gbp: dumb_unit + standing,
        advisory_unit_cost_gbp: advisory_unit,
        dumb_unit_cost_gbp: dumb_unit,
        standing_charge_gbp: standing,
        saving_gbp: dumb_unit - advisory_unit,
        advisory_effective_p_per_kwh: effective(advisory_unit, advisory_fuel),
        dumb_effective_p_per_kwh: effective(dumb_unit, dumb_fuel),
        tariff_description: profile.tariff.describe(),
        saving_pct,
        uncertainty_pct: learning.uncertainty_pct,
        uncertainty_label: learning.label,
        room_time_constants: room_taus,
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
            format!(
                "Tariff: {}. Unit cost is priced in 15-minute steps at the band in force (local clock); £ totals include the standing charge for the period.",
                profile.tariff.describe()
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
        unit_cost_gbp: vec![0.0; n_days],
        indoor_at_wake: vec![f64::NAN; n_days],
        indoor_at_home: vec![f64::NAN; n_days],
        min_indoor: vec![f64::INFINITY; n_days],
        min_when: vec![String::new(); n_days],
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
        if t_in < result.min_indoor[day] {
            result.min_indoor[day] = t_in;
            let date = if n_hours == 0 {
                String::new()
            } else {
                forecast.hourly[(step / 4).min(n_hours - 1)]
                    .date()
                    .to_string()
            };
            result.min_when[day] = format!(
                "{date} {:02}:{:02}",
                hod as u32,
                ((hod % 1.0) * 60.0).round() as u32
            );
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
        let step_fuel_kwh = q * STEP_HOURS / 1000.0 / profile.heating.efficiency();
        result.fuel_kwh[day] += step_fuel_kwh;
        result.unit_cost_gbp[day] += profile.tariff.unit_cost_gbp(step_fuel_kwh, hod);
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

// ---------------------------------------------------------------- alerts
//
// Slice 7a: the notification decision engine — the part of slice 7 that
// needs nobody. Native phone shells and push delivery (7b) need store
// accounts / a Mac / Jeff, but *when* to alert, how not to nag, quiet
// hours, and the plain-English wording are pure decisions, so they live
// here, tested, and every shell (desktop CLI, dashboard/PWA today, Tauri
// Mobile later) renders the same decisions. Advisory only: an alert
// suggests starting heat; it never switches anything, and the
// deterministic controller limits are untouched.
//
// Anti-nag rules, in order:
// - one alert kind at a time per condition; dog-home-cold supersedes
//   generic house-cold (same cold house, more specific reason);
// - hysteresis: once sent, a condition must recover past
//   threshold + hysteresis before it can alert again as a new episode;
// - debounce/cooldown: while a condition persists, at most one reminder
//   per `repeat_after_hours`;
// - quiet hours hold non-urgent alerts (they are not marked sent, so
//   they can still go out after quiet hours if the house is still
//   cold); frost risk and a suspected heating failure are urgent and
//   break through quiet hours.
// Uncertainty is in every message: the model percentage, in words.

/// When to alert, editable in Settings / the settings file. Defaults:
/// house cold / dog home below 17 °C predicted at wake/home time on
/// the current timer (well below comfort, above the night/away floors
/// the house is *meant* to sit at — alerting on the daily low would
/// either never fire or nag every winter day), frost risk at/below
/// 7 °C predicted indoors at any hour (early enough to act before
/// pipes are at risk), quiet 22:30–07:00, one reminder per 6 hours,
/// 1 °C hysteresis.
#[derive(Debug, Clone, PartialEq)]
pub struct AlertSettings {
    pub enabled: bool,
    pub cold_threshold_c: f64,
    pub dog_home_threshold_c: f64,
    pub frost_threshold_c: f64,
    /// Local clock hours (Europe/London); may wrap midnight. Equal
    /// start/end means no quiet hours.
    pub quiet_start_hour: f64,
    pub quiet_end_hour: f64,
    pub repeat_after_hours: f64,
    pub hysteresis_c: f64,
}

impl Default for AlertSettings {
    fn default() -> AlertSettings {
        AlertSettings {
            enabled: true,
            cold_threshold_c: 17.0,
            dog_home_threshold_c: 17.0,
            frost_threshold_c: 7.0,
            quiet_start_hour: 22.5,
            quiet_end_hour: 7.0,
            repeat_after_hours: 6.0,
            hysteresis_c: 1.0,
        }
    }
}

impl AlertSettings {
    /// Clamp hand-edited/corrupt values to sane bounds. NaN falls back
    /// to the default for that field (f64::clamp propagates NaN, so it
    /// is handled explicitly). Never refuses: alerts must not be the
    /// reason a profile fails to load.
    pub fn sanitised(self) -> AlertSettings {
        let d = AlertSettings::default();
        let clamp_or = |v: f64, lo: f64, hi: f64, fallback: f64| {
            if v.is_finite() {
                v.clamp(lo, hi)
            } else {
                fallback
            }
        };
        let hour = |v: f64, fallback: f64| {
            if v.is_finite() {
                v.rem_euclid(24.0)
            } else {
                fallback
            }
        };
        AlertSettings {
            enabled: self.enabled,
            cold_threshold_c: clamp_or(self.cold_threshold_c, 3.0, 22.0, d.cold_threshold_c),
            dog_home_threshold_c: clamp_or(
                self.dog_home_threshold_c,
                3.0,
                22.0,
                d.dog_home_threshold_c,
            ),
            frost_threshold_c: clamp_or(self.frost_threshold_c, 0.0, 15.0, d.frost_threshold_c),
            quiet_start_hour: hour(self.quiet_start_hour, d.quiet_start_hour),
            quiet_end_hour: hour(self.quiet_end_hour, d.quiet_end_hour),
            repeat_after_hours: clamp_or(self.repeat_after_hours, 0.5, 48.0, d.repeat_after_hours),
            hysteresis_c: clamp_or(self.hysteresis_c, 0.0, 3.0, d.hysteresis_c),
        }
    }

    /// Is `hour` (local, 0–24) inside quiet hours? Wraps midnight;
    /// start == end means quiet hours are off.
    pub fn in_quiet_hours(&self, hour: f64) -> bool {
        let h = hour.rem_euclid(24.0);
        if (self.quiet_start_hour - self.quiet_end_hour).abs() < 1e-9 {
            false
        } else if self.quiet_start_hour < self.quiet_end_hour {
            h >= self.quiet_start_hour && h < self.quiet_end_hour
        } else {
            h >= self.quiet_start_hour || h < self.quiet_end_hour
        }
    }

    /// One plain-English line for CLI/dashboard/settings screens.
    pub fn describe(&self) -> String {
        if !self.enabled {
            return "alerts off".to_string();
        }
        format!(
            "alerts on: house cold below {:.0} °C predicted, dog home below {:.0} °C, frost risk at/below {:.0} °C indoors; quiet {:02}:{:02}–{:02}:{:02} (frost/heating-failure alerts still come through); at most one reminder per {:.0} h per condition",
            self.cold_threshold_c,
            self.dog_home_threshold_c,
            self.frost_threshold_c,
            self.quiet_start_hour as u32,
            ((self.quiet_start_hour % 1.0) * 60.0).round() as u32,
            self.quiet_end_hour as u32,
            ((self.quiet_end_hour % 1.0) * 60.0).round() as u32,
            self.repeat_after_hours,
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlertKind {
    HouseCold,
    DogHomeCold,
    FrostRisk,
    HeatingFailureSuspected,
}

impl AlertKind {
    pub fn key(self) -> &'static str {
        match self {
            AlertKind::HouseCold => "house_cold",
            AlertKind::DogHomeCold => "dog_home_cold",
            AlertKind::FrostRisk => "frost_risk",
            AlertKind::HeatingFailureSuspected => "heating_failure_suspected",
        }
    }
    /// Urgent alerts break through quiet hours.
    pub fn urgent(self) -> bool {
        matches!(
            self,
            AlertKind::FrostRisk | AlertKind::HeatingFailureSuspected
        )
    }
    fn index(self) -> usize {
        match self {
            AlertKind::HouseCold => 0,
            AlertKind::DogHomeCold => 1,
            AlertKind::FrostRisk => 2,
            AlertKind::HeatingFailureSuspected => 3,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlertDelivery {
    /// Send now (push in 7b; printed/recorded by `--alerts` today).
    SendNow,
    /// Condition is real but quiet hours hold it; not marked sent.
    HeldQuietHours,
    /// Already alerted for this episode and the repeat interval has
    /// not elapsed — the anti-nag decision, shown honestly in previews.
    AlreadyAlerted,
}

/// One decided alert: what a shell would push, and whether to push it
/// now. Title/body are the exact plain-English wording, uncertainty
/// included, so every shell says the same thing.
#[derive(Debug, Clone, PartialEq)]
pub struct Alert {
    pub kind: AlertKind,
    pub delivery: AlertDelivery,
    pub title: String,
    pub body: String,
    /// The temperature the decision was made on (predicted low point,
    /// or observed indoor for a suspected failure), when there is one.
    pub temperature_c: Option<f64>,
    pub threshold_c: f64,
}

/// What the engine is allowed to look at. Forecast/advisory fields come
/// from `alert_inputs_from_outlook`; observed fields (indoor now, its
/// trend, recent fuel) are only present when a sensor/meter feed
/// actually supplied them — the heating-failure signature refuses to
/// guess without all of them.
#[derive(Debug, Clone, PartialEq)]
pub struct AlertInputs {
    /// Local clock hour now (Europe/London), 0–24, for quiet hours.
    pub now_hour_of_day: f64,
    /// Monotonic clock in hours (e.g. Unix epoch hours) for the
    /// repeat/debounce interval. Supplied by the shell; core is pure.
    pub now_epoch_hours: f64,
    /// Lowest predicted indoor temperature in the lookahead on the
    /// current timer (what happens if nothing changes), and when.
    /// Frost risk is decided on this.
    pub predicted_min_indoor_c: Option<f64>,
    pub predicted_min_when: String,
    /// Lowest predicted indoor temperature at occupied times (wake /
    /// home) on the current timer, and when. House-cold and dog-home
    /// are decided on this, not the daily low: the night/away floors
    /// are temperatures the house is meant to sit at.
    pub predicted_occupied_min_c: Option<f64>,
    pub predicted_occupied_when: String,
    /// Lowest forecast outside temperature in the lookahead.
    pub outside_min_c: Option<f64>,
    /// A pet is home alone in the day (profile flag).
    pub dog_home: bool,
    /// Advised heat-start that would avoid the cold, if the advisory
    /// has one ("07:00" style), so the alert can say what to do.
    pub advisory_start: Option<String>,
    /// Observed indoor temperature now, its recent trend, and fuel
    /// actually used recently — the failure-signature evidence.
    pub observed_indoor_c: Option<f64>,
    pub indoor_trend_c_per_hour: Option<f64>,
    pub recent_fuel_kwh_per_hour: Option<f64>,
    /// Heating should be running now (timer/advisory says so).
    pub heating_expected_on: bool,
    pub uncertainty_pct: f64,
    pub uncertainty_label: String,
}

/// Anti-nag state carried between evaluations: which conditions are in
/// an alerted episode, and when each last actually sent. Persisted by
/// the shell next to the settings (parameters only, no readings).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AlertState {
    pub active: [bool; 4],
    pub last_sent_epoch_hours: [Option<f64>; 4],
}

impl AlertState {
    pub fn to_settings(&self) -> String {
        let mut out =
            "# BuildingManager alert state — when each alert last sent (anti-nag).\n".to_string();
        for kind in [
            AlertKind::HouseCold,
            AlertKind::DogHomeCold,
            AlertKind::FrostRisk,
            AlertKind::HeatingFailureSuspected,
        ] {
            out.push_str(&format!(
                "alert_{}_active={}\n",
                kind.key(),
                self.active[kind.index()]
            ));
            if let Some(t) = self.last_sent_epoch_hours[kind.index()] {
                out.push_str(&format!(
                    "alert_{}_last_sent_epoch_hours={t:.3}\n",
                    kind.key()
                ));
            }
        }
        out
    }

    /// Tolerant parse: anything missing/corrupt is simply "not alerted
    /// yet" — worst case one extra alert, never a crash or a silence.
    pub fn from_settings(text: &str) -> AlertState {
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
        let mut state = AlertState::default();
        for kind in [
            AlertKind::HouseCold,
            AlertKind::DogHomeCold,
            AlertKind::FrostRisk,
            AlertKind::HeatingFailureSuspected,
        ] {
            state.active[kind.index()] =
                get(&format!("alert_{}_active", kind.key())).as_deref() == Some("true");
            state.last_sent_epoch_hours[kind.index()] =
                get(&format!("alert_{}_last_sent_epoch_hours", kind.key()))
                    .and_then(|v| v.parse().ok())
                    .filter(|t: &f64| t.is_finite());
        }
        state
    }
}

/// Europe/London local hour-of-day for a Unix epoch hour, with the BST
/// rule (last Sunday in March 01:00 UTC to last Sunday in October
/// 01:00 UTC). UK-first means quiet hours follow the wall clock,
/// including clock-change nights. Pure; shells supply epoch time.
pub fn uk_local_hour_of_day(epoch_hours_utc: f64) -> f64 {
    let days = epoch_hours_utc.div_euclid(24.0) as i64;
    let hour_utc = epoch_hours_utc.rem_euclid(24.0);
    let (year, _, _) = civil_from_days(days);
    // Last Sunday of a month: weekday of epoch day 0 (1970-01-01) was
    // Thursday, so (days + 4) mod 7 gives 0=Sunday.
    let last_sunday = |month: i64| -> i64 {
        let first_next = if month == 12 {
            days_from_civil(year + 1, 1, 1)
        } else {
            days_from_civil(year, month + 1, 1)
        };
        let last_day = first_next - 1;
        last_day - (last_day + 4).rem_euclid(7)
    };
    let bst_start = last_sunday(3) as f64 * 24.0 + 1.0;
    let bst_end = last_sunday(10) as f64 * 24.0 + 1.0;
    let offset = if epoch_hours_utc >= bst_start && epoch_hours_utc < bst_end {
        1.0
    } else {
        0.0
    };
    (hour_utc + offset).rem_euclid(24.0)
}

/// Build alert inputs from the existing forecast + advisory outlook:
/// the next two days' timer low point (what happens if nothing
/// changes), the outside low, the dog-home flag, and the advised
/// heat-start that would avoid it. No observed series exist in this
/// path, so no heating-failure claim is made from a forecast.
pub fn alert_inputs_from_outlook(
    profile: &HouseProfile,
    outlook: &AdvisoryOutlook,
    now_epoch_hours: f64,
) -> AlertInputs {
    let lookahead = &outlook.days[..outlook.days.len().min(2)];
    let coldest = lookahead
        .iter()
        .filter(|d| d.dumb_min_indoor_c.is_finite())
        .min_by(|a, b| {
            a.dumb_min_indoor_c
                .partial_cmp(&b.dumb_min_indoor_c)
                .unwrap()
        });
    // Occupied checkpoints: wake (07:00) and home (16:00) on the timer.
    let mut occupied: Option<(f64, String, &DayAdvice)> = None;
    for d in lookahead {
        for (t, label) in [
            (d.dumb_indoor_at_wake_c, "07:00 (wake time)"),
            (d.dumb_indoor_at_home_c, "16:00 (home time)"),
        ] {
            if t.is_finite()
                && occupied
                    .as_ref()
                    .map(|(best, _, _)| t < *best)
                    .unwrap_or(true)
            {
                occupied = Some((t, format!("{} {label}", d.date), d));
            }
        }
    }
    AlertInputs {
        now_hour_of_day: uk_local_hour_of_day(now_epoch_hours),
        now_epoch_hours,
        predicted_min_indoor_c: coldest.map(|d| d.dumb_min_indoor_c),
        predicted_min_when: coldest.map(|d| d.dumb_min_when.clone()).unwrap_or_default(),
        predicted_occupied_min_c: occupied.as_ref().map(|(t, _, _)| *t),
        predicted_occupied_when: occupied
            .as_ref()
            .map(|(_, when, _)| when.clone())
            .unwrap_or_default(),
        outside_min_c: lookahead
            .iter()
            .map(|d| d.outside_min_c)
            .fold(None, |acc: Option<f64>, v| {
                Some(acc.map_or(v, |a| a.min(v)))
            }),
        dog_home: profile.pet_home_alone,
        advisory_start: occupied
            .as_ref()
            .and_then(|(_, _, d)| d.morning_start.clone().or_else(|| d.evening_start.clone())),
        observed_indoor_c: None,
        indoor_trend_c_per_hour: None,
        recent_fuel_kwh_per_hour: None,
        heating_expected_on: false,
        uncertainty_pct: outlook.uncertainty_pct,
        uncertainty_label: outlook.uncertainty_label.clone(),
    }
}

/// The decision engine. Pure: same settings/inputs/state in, same
/// alerts and next state out. The caller persists the returned state
/// only when it actually delivers `SendNow` alerts (the dashboard
/// preview evaluates without persisting, so looking at the page never
/// consumes an alert).
pub fn evaluate_alerts(
    settings: &AlertSettings,
    inputs: &AlertInputs,
    state: &AlertState,
) -> (Vec<Alert>, AlertState) {
    let settings = settings.clone().sanitised();
    let mut next = state.clone();
    if !settings.enabled {
        return (Vec::new(), next);
    }
    // The label already carries the ±% in plain words ("still
    // learning — estimates ±30% …"); don't say it twice.
    let uncertainty = format!(
        "Estimate — {}. Advisory only; nothing is switched automatically.",
        inputs.uncertainty_label
    );
    let in_quiet = settings.in_quiet_hours(inputs.now_hour_of_day);

    // Decide one condition: trigger threshold, clear threshold
    // (threshold + hysteresis), and the wording. Returns the alert to
    // show (if any) and updates episode state. A condition inside the
    // hysteresis band keeps its episode but does not re-alert.
    let decide = |next: &mut AlertState,
                  kind: AlertKind,
                  triggered: bool,
                  cleared: bool,
                  title: String,
                  body: String,
                  temperature_c: Option<f64>,
                  threshold_c: f64|
     -> Option<Alert> {
        let i = kind.index();
        if cleared {
            next.active[i] = false;
        }
        if !triggered {
            return None;
        }
        let repeat_due = next.last_sent_epoch_hours[i]
            .map(|t| inputs.now_epoch_hours - t >= settings.repeat_after_hours)
            .unwrap_or(true);
        let delivery = if next.active[i] && !repeat_due {
            AlertDelivery::AlreadyAlerted
        } else if in_quiet && !kind.urgent() {
            // Held, not sent: episode stays un-alerted so it can go
            // out after quiet hours if the house is still cold. An
            // already-active episode awaiting its reminder is also
            // held rather than nagging at night.
            AlertDelivery::HeldQuietHours
        } else {
            next.active[i] = true;
            next.last_sent_epoch_hours[i] = Some(inputs.now_epoch_hours);
            AlertDelivery::SendNow
        };
        Some(Alert {
            kind,
            delivery,
            title,
            body,
            temperature_c,
            threshold_c,
        })
    };

    let mut alerts = Vec::new();
    let predicted = inputs.predicted_min_indoor_c.filter(|t| t.is_finite());
    let when = if inputs.predicted_min_when.is_empty() {
        "in the next two days".to_string()
    } else {
        format!("around {}", inputs.predicted_min_when)
    };
    // Cold/dog basis: occupied-time prediction, falling back to the
    // daily low for callers that only supply that.
    let occupied = inputs
        .predicted_occupied_min_c
        .filter(|t| t.is_finite())
        .or(predicted);
    let occupied_when = if inputs.predicted_occupied_when.is_empty() {
        when.clone()
    } else {
        format!("at {}", inputs.predicted_occupied_when)
    };
    let start_hint = match &inputs.advisory_start {
        Some(s) => format!(" Starting heat from {s} is the advised fix."),
        None => " A shallower setback / earlier heat start is the advised fix.".to_string(),
    };
    let outside_hint = match inputs.outside_min_c {
        Some(t) => format!(" Outside is forecast down to {t:.0} °C."),
        None => String::new(),
    };

    if let Some(t) = predicted {
        // Frost first: it is the urgent escalation of a cold house and
        // is reported alongside, not instead of, the cold/dog alert.
        if let Some(a) = decide(
            &mut next,
            AlertKind::FrostRisk,
            t <= settings.frost_threshold_c,
            t > settings.frost_threshold_c + settings.hysteresis_c,
            "Frost risk — house predicted very cold".to_string(),
            format!(
                "On the current timer the house is predicted to fall to {t:.1} °C indoors {when}, at/below your {:.0} °C frost-risk level.{outside_hint} Check the heating is on and frost protection is set; pipes are the worry at these temperatures.{start_hint} {uncertainty}",
                settings.frost_threshold_c
            ),
            Some(t),
            settings.frost_threshold_c,
        ) {
            alerts.push(a);
        }
    }
    if let Some(t) = occupied {
        // Dog-home supersedes generic cold: one cold house, one alert,
        // with the reason that matters.
        if inputs.dog_home {
            if let Some(a) = decide(
                &mut next,
                AlertKind::DogHomeCold,
                t < settings.dog_home_threshold_c,
                t >= settings.dog_home_threshold_c + settings.hysteresis_c,
                "House cold, dog home".to_string(),
                format!(
                    "With the dog home alone, the house is predicted to be {t:.1} °C indoors {occupied_when} on the current timer, below your {:.0} °C dog-home level.{outside_hint}{start_hint} {uncertainty}",
                    settings.dog_home_threshold_c
                ),
                Some(t),
                settings.dog_home_threshold_c,
            ) {
                alerts.push(a);
            }
            // A dog-home episode also clears any generic episode, so
            // the two never alternate-nag about the same cold spell.
            if t >= settings.cold_threshold_c + settings.hysteresis_c {
                next.active[AlertKind::HouseCold.index()] = false;
            }
        } else if let Some(a) = decide(
            &mut next,
            AlertKind::HouseCold,
            t < settings.cold_threshold_c,
            t >= settings.cold_threshold_c + settings.hysteresis_c,
            "House predicted cold".to_string(),
            format!(
                "On the current timer the house is predicted to be {t:.1} °C indoors {occupied_when}, below your {:.0} °C alert level.{outside_hint}{start_hint} {uncertainty}",
                settings.cold_threshold_c
            ),
            Some(t),
            settings.cold_threshold_c,
        ) {
            alerts.push(a);
        }
    }

    // Heating-failure signature: only when the data actually support
    // it — heating should be on, almost no fuel is being used, and
    // the indoor temperature is falling anyway. Any missing series
    // means no claim. Wording is a suspicion to check, never a
    // diagnosis (boiler off, fault, empty oil tank and meter lag all
    // look like this).
    let failure_evidence = match (
        inputs.heating_expected_on,
        inputs.observed_indoor_c,
        inputs.indoor_trend_c_per_hour,
        inputs.recent_fuel_kwh_per_hour,
    ) {
        (true, Some(t_in), Some(trend), Some(fuel))
            if t_in.is_finite() && trend.is_finite() && fuel.is_finite() =>
        {
            Some((t_in, trend, fuel))
        }
        _ => None,
    };
    if let Some((t_in, trend, fuel)) = failure_evidence {
        let triggered = fuel <= 0.05 && trend <= -0.3;
        // Clears when fuel use resumes or the house stops falling.
        let cleared = fuel > 0.2 || trend >= -0.05;
        if let Some(a) = decide(
            &mut next,
            AlertKind::HeatingFailureSuspected,
            triggered,
            cleared,
            "Heating may not be running".to_string(),
            format!(
                "Heating should be on, but recent fuel use is near zero ({fuel:.2} kWh/h) and indoors is {t_in:.1} °C and falling ({trend:.1} °C/h). This can mean the boiler is off or faulted, an empty oil tank, or meter data lagging — it is a prompt to check, not a diagnosis. {uncertainty}"
            ),
            Some(t_in),
            settings.cold_threshold_c,
        ) {
            alerts.push(a);
        }
    }

    (alerts, next)
}

// ------------------------------------------------- observed series (8a)
//
// Slice 8a: read-only observed-series ingestion — the part of slice 8
// that needs nobody. No vendor account, credential, hardware or control:
// a thermostat/sensor/meter export file (CSV or JSON) supplies the
// observed indoor temperature, heating-on (calling for heat) and recent
// fuel series the slice-7a heating-failure signature needs, so that
// signature can be checked on real evidence instead of never firing
// for want of inputs. Vendor integrations, opt-in control, signed
// installers and auto-update remain slice 8b/later; nothing here can
// switch anything, and the wording stays a prompt to check, never a
// diagnosis.
//
// Canonical CSV (header row required, `#` comment lines allowed, any
// cadence, blank = unknown, never zero):
//
//   timestamp_utc,indoor_c,heating_on,fuel_kwh,setpoint_c
//   2026-12-18T18:00:00+00:00,16.8,true,0.01,20.0
//
// - `timestamp_utc`: ISO 8601 with offset/`Z` (naive = UTC, as the
//   meter import), or epoch seconds. Header aliases are accepted.
// - `indoor_c`: °C, plausible range -10..40 (Fahrenheit-looking values
//   are dropped and counted, as in the room-temperature log).
// - `heating_on`: true/false, 1/0, on/off, yes/no — the thermostat is
//   calling for heat. Blank = unknown.
// - fuel, one of: `fuel_kwh_per_hour` (or `fuel_kw`) direct rate;
//   `fuel_kwh_30m`/`gas_kwh_30m`/`elec_kwh_30m` per half-hour;
//   `fuel_kwh`/`gas_kwh`/`elec_kwh` = kWh in the interval *ending* at
//   the timestamp (rate derived from the spacing to the previous row;
//   spacings outside 5 min..3 h give no rate, never a guess).
// - `setpoint_c`: optional target temperature, shown for context.
//
// JSON is the same fields: an array of objects, an object with an
// `observations`/`points` array, or newline-delimited objects.
// `heating_on` may be a JSON boolean, number or string.

/// One timestamped observation, normalised: fuel is always a rate.
#[derive(Debug, Clone, PartialEq)]
pub struct ObservedPoint {
    /// Minutes since the Unix epoch (UTC).
    pub epoch_minutes: i64,
    pub indoor_c: Option<f64>,
    /// Thermostat calling for heat, when the export says so.
    pub heating_on: Option<bool>,
    pub fuel_kwh_per_hour: Option<f64>,
    pub setpoint_c: Option<f64>,
}

/// A parsed observed-series import, with the same honesty bookkeeping
/// as the meter/room imports: dropped rows/fields are counted and
/// warned about, never silently swallowed.
#[derive(Debug, Clone, PartialEq)]
pub struct ObservedImport {
    /// Sorted by time; duplicate timestamps merged field-wise (the
    /// later non-blank value wins, so a thermostat row and a meter row
    /// at the same instant combine instead of overwriting).
    pub points: Vec<ObservedPoint>,
    pub total_rows: usize,
    pub blank_rows: usize,
    pub duplicate_rows: usize,
    pub skipped_rows: usize,
    pub warnings: Vec<String>,
    /// "CSV" or "JSON".
    pub source_format: String,
}

impl ObservedImport {
    pub fn summary_line(&self) -> String {
        format!(
            "{} observed rows in file, {} usable points, {} blank, {} duplicates merged, {} skipped as corrupt",
            self.total_rows,
            self.points.len(),
            self.blank_rows,
            self.duplicate_rows,
            self.skipped_rows
        )
    }
}

/// Raw point before interval-fuel is converted to a rate (needs the
/// sorted spacing, so conversion happens once, in one place).
struct RawObserved {
    epoch_minutes: i64,
    indoor_c: Option<f64>,
    heating_on: Option<bool>,
    fuel_kwh_per_hour: Option<f64>,
    fuel_interval_kwh: Option<f64>,
    setpoint_c: Option<f64>,
}

fn parse_heating_value(raw: &str) -> Option<bool> {
    match raw.trim().trim_matches('"').to_ascii_lowercase().as_str() {
        "true" | "1" | "on" | "yes" | "y" | "heating" | "demand" => Some(true),
        "false" | "0" | "off" | "no" | "n" | "idle" => Some(false),
        _ => None,
    }
}

/// ISO timestamp (as the meter import) or epoch seconds/milliseconds.
fn parse_observed_timestamp(raw: &str) -> Option<i64> {
    let s = raw.trim().trim_matches('"');
    if let Ok(v) = s.parse::<f64>() {
        if v >= 1_000_000_000_000.0 {
            return Some((v / 60_000.0) as i64); // epoch milliseconds
        }
        if v >= 1_000_000_000.0 {
            return Some((v / 60.0) as i64); // epoch seconds
        }
        return None;
    }
    parse_timestamp_minutes(s)
}

fn finish_observed_import(
    mut raw_points: Vec<RawObserved>,
    total_rows: usize,
    blank_rows: usize,
    skipped_rows: usize,
    mut warnings: Vec<String>,
    source_format: &str,
) -> Result<ObservedImport, String> {
    raw_points.sort_by_key(|p| p.epoch_minutes);
    let mut points: Vec<ObservedPoint> = Vec::new();
    let mut interval_without_rate = 0usize;
    let mut duplicate_rows = 0usize;
    let mut previous_epoch: Option<i64> = None;
    for raw in raw_points {
        // Interval fuel -> rate from the spacing to the previous row.
        let mut fuel_rate = raw.fuel_kwh_per_hour;
        if fuel_rate.is_none() {
            if let Some(kwh) = raw.fuel_interval_kwh {
                match previous_epoch {
                    Some(prev) if (5..=180).contains(&(raw.epoch_minutes - prev)) => {
                        fuel_rate = Some(kwh / ((raw.epoch_minutes - prev) as f64 / 60.0));
                    }
                    _ => interval_without_rate += 1,
                }
            }
        }
        if fuel_rate.is_some_and(|r| !(0.0..=100.0).contains(&r)) {
            fuel_rate = None;
            interval_without_rate += 1;
        }
        previous_epoch = Some(raw.epoch_minutes);
        let point = ObservedPoint {
            epoch_minutes: raw.epoch_minutes,
            indoor_c: raw.indoor_c,
            heating_on: raw.heating_on,
            fuel_kwh_per_hour: fuel_rate,
            setpoint_c: raw.setpoint_c,
        };
        match points.last_mut() {
            Some(last) if last.epoch_minutes == point.epoch_minutes => {
                duplicate_rows += 1;
                if point.indoor_c.is_some() {
                    last.indoor_c = point.indoor_c;
                }
                if point.heating_on.is_some() {
                    last.heating_on = point.heating_on;
                }
                if point.fuel_kwh_per_hour.is_some() {
                    last.fuel_kwh_per_hour = point.fuel_kwh_per_hour;
                }
                if point.setpoint_c.is_some() {
                    last.setpoint_c = point.setpoint_c;
                }
            }
            _ => points.push(point),
        }
    }
    if interval_without_rate > 0 {
        warnings.push(format!(
            "{interval_without_rate} fuel values gave no usable rate (first row, spacing outside 5 min–3 h, or implausible rate) and were treated as unknown, not zero"
        ));
    }
    if points.is_empty() {
        return Err(format!(
            "no usable observations ({total_rows} data rows, {blank_rows} blank, {skipped_rows} skipped) — expected timestamp_utc,indoor_c,heating_on,fuel_kwh (CSV) or the same fields as JSON objects"
        ));
    }
    Ok(ObservedImport {
        points,
        total_rows,
        blank_rows,
        duplicate_rows,
        skipped_rows,
        warnings,
        source_format: source_format.to_string(),
    })
}

/// Validate one row's fields. Returns the raw point, or None when the
/// row carries nothing usable. `invalid_fields`/`fahrenheit_like` are
/// counted for the warnings; a row is kept if any field is usable.
#[allow(clippy::too_many_arguments)]
fn observed_row(
    epoch_minutes: i64,
    indoor: Option<f64>,
    heating_raw: Option<&str>,
    fuel_rate: Option<f64>,
    fuel_30m: Option<f64>,
    fuel_interval: Option<f64>,
    setpoint: Option<f64>,
    invalid_fields: &mut usize,
    fahrenheit_like: &mut usize,
) -> Option<RawObserved> {
    let indoor_c = match indoor {
        Some(t) if (-10.0..=40.0).contains(&t) => Some(t),
        Some(t) => {
            if (41.0..=110.0).contains(&t) {
                *fahrenheit_like += 1;
            }
            *invalid_fields += 1;
            None
        }
        None => None,
    };
    let heating_on = match heating_raw {
        Some(s) if !s.trim().is_empty() => match parse_heating_value(s) {
            Some(v) => Some(v),
            None => {
                *invalid_fields += 1;
                None
            }
        },
        _ => None,
    };
    let mut rate = fuel_rate.or_else(|| fuel_30m.map(|v| v * 2.0));
    if rate.is_some_and(|r| !(0.0..=100.0).contains(&r)) {
        *invalid_fields += 1;
        rate = None;
    }
    let interval = match fuel_interval {
        Some(v) if (0.0..=100.0).contains(&v) => Some(v),
        Some(_) => {
            *invalid_fields += 1;
            None
        }
        None => None,
    };
    let setpoint_c = match setpoint {
        Some(t) if (0.0..=35.0).contains(&t) => Some(t),
        Some(_) => {
            *invalid_fields += 1;
            None
        }
        None => None,
    };
    if indoor_c.is_none()
        && heating_on.is_none()
        && rate.is_none()
        && interval.is_none()
        && setpoint_c.is_none()
    {
        return None;
    }
    Some(RawObserved {
        epoch_minutes,
        indoor_c,
        heating_on,
        fuel_kwh_per_hour: rate,
        fuel_interval_kwh: if rate.is_some() { None } else { interval },
        setpoint_c,
    })
}

fn observed_warnings(invalid_fields: usize, fahrenheit_like: usize) -> Vec<String> {
    let mut warnings = Vec::new();
    if fahrenheit_like >= 3 {
        warnings.push(format!(
            "{fahrenheit_like} indoor readings look like Fahrenheit (41-110) and were dropped — export in °C (indoor_c)"
        ));
    }
    if invalid_fields > 0 {
        warnings.push(format!(
            "{invalid_fields} implausible/invalid field values were dropped (the row was kept if another field was usable)"
        ));
    }
    warnings
}

/// Parse an observed-series CSV export (see the module comment for the
/// canonical shape and aliases). Read-only: this never controls
/// anything; it only supplies evidence to the alert decision engine.
pub fn parse_observed_csv(text: &str) -> Result<ObservedImport, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#'));
    let header_line = lines
        .next()
        .ok_or_else(|| "the observed-series CSV is empty".to_string())?;
    let headers: Vec<String> = csv_fields(header_line)
        .iter()
        .map(|h| norm_header(h))
        .collect();
    let ts_col = find_col(
        &headers,
        &["timestamputc", "timestamp", "datetime", "start", "date", "time", "ts"],
    )
    .ok_or_else(|| {
        "no timestamp column in the observed CSV — expected timestamp_utc,indoor_c,heating_on,fuel_kwh"
            .to_string()
    })?;
    let indoor_col = find_col(
        &headers,
        &[
            "indoorc",
            "indoortempc",
            "indoortemperaturec",
            "roomtempc",
            "roomtemperaturec",
            "tinc",
            "insidetempc",
            "currenttemperaturec",
            "ambienttempc",
            "temperaturec",
            "tempc",
        ],
    );
    let heating_col = find_col(
        &headers,
        &[
            "heatingon",
            "heating",
            "heaton",
            "callingforheat",
            "heatingdemand",
            "demand",
            "boileron",
        ],
    );
    let fuel_rate_col = find_col(
        &headers,
        &[
            "fuelkwhperhour",
            "fuelkw",
            "gaskwhperhour",
            "eleckwhperhour",
        ],
    );
    let fuel_30m_col = find_col(
        &headers,
        &["fuelkwh30m", "gaskwh30m", "eleckwh30m", "electricitykwh30m"],
    );
    let fuel_interval_col = find_col(
        &headers,
        &[
            "fuelkwh",
            "gaskwh",
            "eleckwh",
            "electricitykwh",
            "energykwh",
        ],
    );
    let setpoint_col = find_col(
        &headers,
        &["setpointc", "targettempc", "targettemperaturec", "targetc"],
    );
    if indoor_col.is_none()
        && heating_col.is_none()
        && fuel_rate_col.is_none()
        && fuel_30m_col.is_none()
        && fuel_interval_col.is_none()
    {
        return Err(
            "no indoor_c, heating_on or fuel column in the observed CSV — expected timestamp_utc,indoor_c,heating_on,fuel_kwh"
                .to_string(),
        );
    }

    let (mut total, mut blank, mut skipped) = (0usize, 0usize, 0usize);
    let (mut invalid_fields, mut fahrenheit_like) = (0usize, 0usize);
    let mut raw_points = Vec::new();
    for line in lines {
        total += 1;
        let f = csv_fields(line);
        let get = |col: Option<usize>| col.and_then(|c| f.get(c));
        let Some(epoch) = f.get(ts_col).and_then(|t| parse_observed_timestamp(t)) else {
            skipped += 1;
            continue;
        };
        let any_value = [
            get(indoor_col),
            get(heating_col),
            get(fuel_rate_col),
            get(fuel_30m_col),
            get(fuel_interval_col),
            get(setpoint_col),
        ]
        .iter()
        .any(|v| v.map_or(false, |s| !s.trim().is_empty()));
        if !any_value {
            blank += 1; // a gap in the export: unknown, not zero/off
            continue;
        }
        match observed_row(
            epoch,
            parse_opt_number(get(indoor_col)),
            get(heating_col).map(|s| s.as_str()),
            parse_opt_number(get(fuel_rate_col)),
            parse_opt_number(get(fuel_30m_col)),
            parse_opt_number(get(fuel_interval_col)),
            parse_opt_number(get(setpoint_col)),
            &mut invalid_fields,
            &mut fahrenheit_like,
        ) {
            Some(p) => raw_points.push(p),
            None => skipped += 1,
        }
    }
    finish_observed_import(
        raw_points,
        total,
        blank,
        skipped,
        observed_warnings(invalid_fields, fahrenheit_like),
        "CSV",
    )
}

/// Leaf JSON objects (no nested object inside) — covers a bare array,
/// an `observations`/`points` wrapper, and newline-delimited objects
/// with one tolerant scan, zero dependencies like the Bright parsers.
fn json_leaf_objects(text: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let mut objects = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'{' {
            let (mut depth, mut in_string, mut escaped) = (0i32, false, false);
            let mut j = i;
            while j < bytes.len() {
                let c = bytes[j];
                if in_string {
                    if escaped {
                        escaped = false;
                    } else if c == b'\\' {
                        escaped = true;
                    } else if c == b'"' {
                        in_string = false;
                    }
                } else if c == b'"' {
                    in_string = true;
                } else if c == b'{' {
                    depth += 1;
                } else if c == b'}' {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                j += 1;
            }
            if j < bytes.len() && depth == 0 {
                let obj = &text[i..=j];
                if !obj[1..].contains('{') {
                    objects.push(obj.to_string());
                }
            }
        }
        i += 1;
    }
    objects
}

/// Raw value token for the first matching key in a leaf object:
/// unquoted string contents, or the number/bool/null token.
fn json_field(obj: &str, keys: &[&str]) -> Option<String> {
    for key in keys {
        let needle = format!("\"{key}\"");
        let Some(pos) = obj.find(&needle) else {
            continue;
        };
        let rest = obj[pos + needle.len()..].trim_start();
        let Some(rest) = rest.strip_prefix(':') else {
            continue;
        };
        let rest = rest.trim_start();
        if let Some(stripped) = rest.strip_prefix('"') {
            let mut out = String::new();
            let mut chars = stripped.chars();
            while let Some(c) = chars.next() {
                match c {
                    '\\' => {
                        if let Some(n) = chars.next() {
                            out.push(n);
                        }
                    }
                    '"' => return Some(out),
                    _ => out.push(c),
                }
            }
            return Some(out);
        }
        let token: String = rest
            .chars()
            .take_while(|c| !matches!(c, ',' | '}' | ' ' | '\t' | '\n' | '\r'))
            .collect();
        if !token.is_empty() {
            return Some(token);
        }
    }
    None
}

/// Parse an observed-series JSON export: array of objects, an object
/// with an `observations`/`points` array, or newline-delimited
/// objects, using the same field names as the CSV shape.
pub fn parse_observed_json(text: &str) -> Result<ObservedImport, String> {
    let objects = json_leaf_objects(text);
    if objects.is_empty() {
        return Err(
            "no JSON objects found in the observed file — expected [{\"timestamp_utc\":…,\"indoor_c\":…,\"heating_on\":true,\"fuel_kwh\":…}]"
                .to_string(),
        );
    }
    let (mut total, mut blank, mut skipped) = (0usize, 0usize, 0usize);
    let (mut invalid_fields, mut fahrenheit_like) = (0usize, 0usize);
    let mut raw_points = Vec::new();
    for obj in &objects {
        let ts = json_field(
            obj,
            &[
                "timestamp_utc",
                "timestamp",
                "datetime",
                "start",
                "date",
                "time",
                "ts",
            ],
        );
        // A leaf object with no timestamp at all (e.g. metadata) is not
        // an observation row; only count objects that claim to be one.
        let Some(ts) = ts else { continue };
        total += 1;
        let Some(epoch) = parse_observed_timestamp(&ts) else {
            skipped += 1;
            continue;
        };
        let num = |keys: &[&str]| {
            json_field(obj, keys).and_then(|v| {
                if v.eq_ignore_ascii_case("null") {
                    None
                } else {
                    v.parse::<f64>().ok().filter(|x| x.is_finite())
                }
            })
        };
        let heating = json_field(
            obj,
            &[
                "heating_on",
                "heating",
                "heat_on",
                "calling_for_heat",
                "heating_demand",
                "demand",
                "boiler_on",
            ],
        );
        let indoor = num(&[
            "indoor_c",
            "indoor_temp_c",
            "indoor_temperature_c",
            "room_temp_c",
            "room_temperature_c",
            "t_in_c",
            "inside_temp_c",
            "current_temperature_c",
            "ambient_temp_c",
            "temperature_c",
            "temp_c",
        ]);
        let fuel_rate = num(&[
            "fuel_kwh_per_hour",
            "fuel_kw",
            "gas_kwh_per_hour",
            "elec_kwh_per_hour",
        ]);
        let fuel_30m = num(&[
            "fuel_kwh_30m",
            "gas_kwh_30m",
            "elec_kwh_30m",
            "electricity_kwh_30m",
        ]);
        let fuel_interval = num(&[
            "fuel_kwh",
            "gas_kwh",
            "elec_kwh",
            "electricity_kwh",
            "energy_kwh",
        ]);
        let setpoint = num(&[
            "setpoint_c",
            "target_temp_c",
            "target_temperature_c",
            "target_c",
        ]);
        if indoor.is_none()
            && heating.is_none()
            && fuel_rate.is_none()
            && fuel_30m.is_none()
            && fuel_interval.is_none()
            && setpoint.is_none()
        {
            blank += 1;
            continue;
        }
        match observed_row(
            epoch,
            indoor,
            heating.as_deref(),
            fuel_rate,
            fuel_30m,
            fuel_interval,
            setpoint,
            &mut invalid_fields,
            &mut fahrenheit_like,
        ) {
            Some(p) => raw_points.push(p),
            None => skipped += 1,
        }
    }
    if total == 0 {
        return Err(
            "no observation objects (with a timestamp) found in the JSON — expected [{\"timestamp_utc\":…,\"indoor_c\":…,\"heating_on\":true,\"fuel_kwh\":…}]"
                .to_string(),
        );
    }
    finish_observed_import(
        raw_points,
        total,
        blank,
        skipped,
        observed_warnings(invalid_fields, fahrenheit_like),
        "JSON",
    )
}

/// Parse an observed export in either shape, chosen by its first
/// non-whitespace character (`{`/`[` = JSON, otherwise CSV).
pub fn parse_observed(text: &str) -> Result<ObservedImport, String> {
    match text.trim_start().chars().next() {
        Some('{') | Some('[') => parse_observed_json(text),
        _ => parse_observed_csv(text),
    }
}

/// Is the dumb-timer baseline (06:00–09:00, 15:30–22:30 local) on at
/// this local hour? The stated fallback for "heating expected on" when
/// an observed export has no heating-on series of its own.
pub fn dumb_timer_heating_expected(local_hour: f64) -> bool {
    let h = local_hour.rem_euclid(24.0);
    DUMB_TIMER
        .iter()
        .any(|(start, end)| h >= *start && h < *end)
}

/// What an observed import actually proves *now*, with freshness and
/// sufficiency gates so stale/sparse exports cannot trigger (or clear)
/// a heating-failure prompt. Missing pieces stay `None` and `notes`
/// say why in plain English — the signature refuses to guess.
#[derive(Debug, Clone, PartialEq)]
pub struct ObservedEvidence {
    pub observed_indoor_c: Option<f64>,
    pub indoor_age_minutes: Option<i64>,
    /// Least-squares indoor trend over the last 3 h (°C/h).
    pub indoor_trend_c_per_hour: Option<f64>,
    pub trend_span_hours: Option<f64>,
    /// Mean fuel rate over the last 2 h (kWh/h).
    pub recent_fuel_kwh_per_hour: Option<f64>,
    pub fuel_points_used: usize,
    /// Fresh thermostat calling-for-heat, when the export supplies it.
    pub heating_on: Option<bool>,
    /// Heating should be running: fresh `heating_on` if present, else
    /// the dumb-timer schedule (stated in `heating_source`).
    pub heating_expected_on: bool,
    pub heating_source: String,
    pub setpoint_c: Option<f64>,
    pub latest_epoch_minutes: Option<i64>,
    pub points_considered: usize,
    pub notes: Vec<String>,
}

impl ObservedEvidence {
    /// All three observed series present and fresh enough for the
    /// slice-7a signature to be checked (it may still not trigger:
    /// fuel flowing or temperature holding is a checked "no").
    pub fn sufficient_for_failure_check(&self) -> bool {
        self.observed_indoor_c.is_some()
            && self.indoor_trend_c_per_hour.is_some()
            && self.recent_fuel_kwh_per_hour.is_some()
    }

    /// Plain-English lines for CLI/dashboard. Advisory wording only.
    pub fn summary_lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        let mut parts: Vec<String> = Vec::new();
        if let (Some(t), Some(age)) = (self.observed_indoor_c, self.indoor_age_minutes) {
            parts.push(format!("indoors {t:.1} °C ({age} min ago)"));
        }
        if let (Some(trend), Some(span)) = (self.indoor_trend_c_per_hour, self.trend_span_hours) {
            let word = if trend <= -0.05 {
                "falling"
            } else if trend >= 0.05 {
                "rising"
            } else {
                "holding"
            };
            parts.push(format!("{word} {trend:+.1} °C/h over {span:.1} h"));
        }
        if let Some(fuel) = self.recent_fuel_kwh_per_hour {
            parts.push(format!(
                "recent fuel {fuel:.2} kWh/h ({} readings)",
                self.fuel_points_used
            ));
        }
        if let Some(sp) = self.setpoint_c {
            parts.push(format!("setpoint {sp:.1} °C"));
        }
        if parts.is_empty() {
            lines.push(
                "Observed import: no fresh indoor/fuel evidence, so the heating-failure check cannot run — no claim is made."
                    .to_string(),
            );
        } else {
            lines.push(format!(
                "Observed (read-only import): {}; {}.",
                parts.join(", "),
                self.heating_source
            ));
        }
        for note in &self.notes {
            lines.push(format!("Observed: {note}"));
        }
        lines.push(
            "Read-only evidence for a prompt to check, never a diagnosis; nothing is switched."
                .to_string(),
        );
        lines
    }
}

/// Derive current evidence from an observed import. Freshness gates:
/// latest indoor/heating within 90 min; trend needs ≥3 indoor points
/// spanning ≥1 h in the last 3 h with no gap over 90 min; recent fuel
/// needs ≥2 rate readings spanning ≥30 min in the last 2 h (one
/// reading could be meter lag). Future points beyond a 15-min clock
/// skew are ignored and counted in the notes.
pub fn observed_evidence(import: &ObservedImport, now_epoch_minutes: i64) -> ObservedEvidence {
    let mut notes = Vec::new();
    let future = import
        .points
        .iter()
        .filter(|p| p.epoch_minutes > now_epoch_minutes + 15)
        .count();
    if future > 0 {
        notes.push(format!(
            "{future} observations are timestamped in the future and were ignored (clock skew?)"
        ));
    }
    let points: Vec<&ObservedPoint> = import
        .points
        .iter()
        .filter(|p| p.epoch_minutes <= now_epoch_minutes + 15)
        .collect();
    let latest_epoch_minutes = points.last().map(|p| p.epoch_minutes);
    let age = |epoch: i64| (now_epoch_minutes - epoch).max(0);
    if let Some(latest) = latest_epoch_minutes {
        if age(latest) > 90 {
            notes.push(format!(
                "latest observation is {:.1} h old — too stale to check heating failure now; export again for a current check",
                age(latest) as f64 / 60.0
            ));
        }
    } else {
        notes.push("no observations at or before now".to_string());
    }

    let latest_with =
        |pick: fn(&ObservedPoint) -> bool| points.iter().rev().find(|p| pick(p)).copied();
    let indoor_point = latest_with(|p| p.indoor_c.is_some());
    let (observed_indoor_c, indoor_age_minutes) = match indoor_point {
        Some(p) if age(p.epoch_minutes) <= 90 => (p.indoor_c, Some(age(p.epoch_minutes))),
        Some(p) => {
            notes.push(format!(
                "latest indoor reading is {} min old (over the 90 min freshness limit)",
                age(p.epoch_minutes)
            ));
            (None, None)
        }
        None => {
            notes.push("no indoor temperature in the import".to_string());
            (None, None)
        }
    };

    // Trend: least squares over the last 3 h, gated on count/span/gaps
    // so two noisy points or a long gap cannot invent a fall.
    let indoor_window: Vec<(i64, f64)> = points
        .iter()
        .filter(|p| p.epoch_minutes >= now_epoch_minutes - 180)
        .filter_map(|p| p.indoor_c.map(|t| (p.epoch_minutes, t)))
        .collect();
    let (indoor_trend_c_per_hour, trend_span_hours) = if indoor_window.len() >= 3 {
        let span_min = indoor_window.last().unwrap().0 - indoor_window.first().unwrap().0;
        let max_gap = indoor_window
            .windows(2)
            .map(|w| w[1].0 - w[0].0)
            .max()
            .unwrap_or(0);
        if span_min >= 60 && max_gap <= 90 {
            let n = indoor_window.len() as f64;
            let xs: Vec<f64> = indoor_window
                .iter()
                .map(|(e, _)| (*e - indoor_window[0].0) as f64 / 60.0)
                .collect();
            let mean_x = xs.iter().sum::<f64>() / n;
            let mean_y = indoor_window.iter().map(|(_, t)| t).sum::<f64>() / n;
            let denom: f64 = xs.iter().map(|x| (x - mean_x).powi(2)).sum();
            if denom > 0.0 {
                let slope = xs
                    .iter()
                    .zip(indoor_window.iter())
                    .map(|(x, (_, t))| (x - mean_x) * (t - mean_y))
                    .sum::<f64>()
                    / denom;
                (Some(slope), Some(span_min as f64 / 60.0))
            } else {
                (None, None)
            }
        } else {
            notes.push(format!(
                "indoor trend needs readings spanning at least 1 h with no gap over 90 min (got {:.1} h span, longest gap {max_gap} min)",
                span_min as f64 / 60.0
            ));
            (None, None)
        }
    } else {
        if observed_indoor_c.is_some() {
            notes.push(format!(
                "indoor trend needs at least 3 readings in the last 3 h (got {})",
                indoor_window.len()
            ));
        }
        (None, None)
    };

    let fuel_window: Vec<(i64, f64)> = points
        .iter()
        .filter(|p| p.epoch_minutes >= now_epoch_minutes - 120)
        .filter_map(|p| p.fuel_kwh_per_hour.map(|r| (p.epoch_minutes, r)))
        .collect();
    let (recent_fuel_kwh_per_hour, fuel_points_used) = if fuel_window.len() >= 2
        && fuel_window.last().unwrap().0 - fuel_window.first().unwrap().0 >= 30
        && age(fuel_window.last().unwrap().0) <= 90
    {
        let mean = fuel_window.iter().map(|(_, r)| r).sum::<f64>() / fuel_window.len() as f64;
        (Some(mean), fuel_window.len())
    } else {
        if points.iter().any(|p| p.fuel_kwh_per_hour.is_some()) {
            notes.push(format!(
                "recent fuel needs at least 2 readings spanning 30 min in the last 2 h, latest within 90 min (got {} in window) — one reading could be meter lag",
                fuel_window.len()
            ));
        } else {
            notes.push(
                "no fuel series in the import, so near-zero fuel cannot be shown".to_string(),
            );
        }
        (None, 0)
    };

    let heating_point = latest_with(|p| p.heating_on.is_some());
    let heating_on = match heating_point {
        Some(p) if age(p.epoch_minutes) <= 90 => p.heating_on,
        _ => None,
    };
    let (heating_expected_on, heating_source) = match heating_on {
        Some(true) => (true, "thermostat is calling for heat".to_string()),
        Some(false) => (
            false,
            "thermostat is not calling for heat, so no heating-failure prompt".to_string(),
        ),
        None => {
            let on =
                dumb_timer_heating_expected(uk_local_hour_of_day(now_epoch_minutes as f64 / 60.0));
            (
                on,
                format!(
                    "no fresh heating-on series, so heating {} expected on the 06:00–09:00 / 15:30–22:30 timer schedule",
                    if on { "is" } else { "is not" }
                ),
            )
        }
    };
    let setpoint_c = latest_with(|p| p.setpoint_c.is_some())
        .filter(|p| age(p.epoch_minutes) <= 90)
        .and_then(|p| p.setpoint_c);

    ObservedEvidence {
        observed_indoor_c,
        indoor_age_minutes,
        indoor_trend_c_per_hour,
        trend_span_hours,
        recent_fuel_kwh_per_hour,
        fuel_points_used,
        heating_on,
        heating_expected_on,
        heating_source,
        setpoint_c,
        latest_epoch_minutes,
        points_considered: points.len(),
        notes,
    }
}

/// Feed observed evidence into alert inputs (slice 7a signature).
/// Only fresh, gated values are copied; missing pieces stay missing.
pub fn apply_observed_evidence(inputs: &mut AlertInputs, evidence: &ObservedEvidence) {
    inputs.observed_indoor_c = evidence.observed_indoor_c;
    inputs.indoor_trend_c_per_hour = evidence.indoor_trend_c_per_hour;
    inputs.recent_fuel_kwh_per_hour = evidence.recent_fuel_kwh_per_hour;
    inputs.heating_expected_on = evidence.heating_expected_on;
}

/// Synthetic observed export ending at `now_epoch_minutes` (aligned to
/// the half-hour): thermostat calling for heat for 3 h, indoors
/// falling 17.0 → 15.2 °C, near-zero fuel — the heating-failure
/// signature, clearly labelled synthetic, so `--alerts --observed`
/// and `--check-observed` can be tried with no thermostat/account.
pub fn synthetic_observed_csv(now_epoch_minutes: i64) -> String {
    let end = now_epoch_minutes.div_euclid(30) * 30;
    let mut out = String::from(
        "# BuildingManager synthetic observed export - not a real house.\n# Thermostat calling for heat, indoors falling, near-zero fuel:\n# the heating-failure prompt-to-check signature.\ntimestamp_utc,indoor_c,heating_on,fuel_kwh_30m,setpoint_c\n",
    );
    for i in 0..=6i64 {
        let epoch = end - (6 - i) * 30;
        out.push_str(&format!(
            "{},{:.1},true,0.01,20.0\n",
            format_epoch_minutes(epoch),
            17.0 - 0.3 * i as f64
        ));
    }
    out
}

/// The same synthetic observed export as JSON.
pub fn synthetic_observed_json(now_epoch_minutes: i64) -> String {
    let end = now_epoch_minutes.div_euclid(30) * 30;
    let mut out = String::from(
        "{\"source\":\"BuildingManager synthetic observed export - not a real house\",\"observations\":[",
    );
    for i in 0..=6i64 {
        let epoch = end - (6 - i) * 30;
        if i > 0 {
            out.push(',');
        }
        out.push_str(&format!(
            "{{\"timestamp_utc\":\"{}\",\"indoor_c\":{:.1},\"heating_on\":true,\"fuel_kwh_30m\":0.01,\"setpoint_c\":20.0}}",
            format_epoch_minutes(epoch),
            17.0 - 0.3 * i as f64
        ));
    }
    out.push_str("]}\n");
    out
}

// ------------------------------------------- per-room series + fit (11)
//
// Slice 11: per-room temperature series ingestion and an honestly
// gated fit/report stage — the "Later: per-room parameter fitting"
// item, in the slice-8a pattern (documented export format, no vendor
// account, credential, hardware or control). Slices 9a/9b/10 made the
// room split visible and editable, but every number stayed an
// assumption; this slice is how measured per-room series start to
// check those assumptions. It never applies a correction by itself:
// the whole-house model remains the default for advice and alerts,
// and a suggested correction is reported for the user to judge (and,
// if they believe it, type into the dashboard gains themselves).
//
// Canonical CSV (header row required, `#` comment lines allowed, any
// cadence, blank = gap/unknown, never zero), one row per reading:
//
//   timestamp_utc,room,temp_c,t_out_c,heating_w
//   2026-12-18T18:00:00+00:00,Kitchen,19.4,4.2,3200
//
// - `timestamp_utc`: ISO 8601 with offset/`Z` (naive = UTC, as the
//   other imports), or epoch seconds/milliseconds. Aliases accepted.
// - `room`: room name or id, matched to the model's rooms ignoring
//   case/punctuation ("bedroom_1" matches "Bedroom 1"). Unmatched
//   rooms are reported, never silently dropped or guessed into a room.
// - `temp_c`: °C, plausible range -10..40 (Fahrenheit-looking values
//   are dropped and counted, as in the other temperature imports).
// - `t_out_c`, `heating_w` (or `heating_on`): optional context —
//   outside temperature and total heating output at that time. They
//   may repeat on every room's row or appear on context-only rows
//   (blank room/temp); same-timestamp values merge. Without context
//   the import still reports coverage, but no prediction can be
//   compared and no correction is fitted: the report says so.
// - Duplicates (same room, same timestamp) merge, later row wins,
//   and are counted.
//
// JSON is the same fields: an array of objects, an object with an
// `observations`/`points` array, or newline-delimited objects.
//
// Coverage is reported per room (span, median cadence, coverage of
// the expected readings at that cadence and of half-hour slots, gap
// count/longest gap). Nothing is interpolated across gaps: observed
// readings are averaged into the half-hour slot they fall in for
// comparison, and a slot with no reading simply does not compare.
//
// Fit/report: the assumed multi-room model is simulated over the
// context (continuous segments only; a context gap over 90 min ends
// a segment and the next starts from the readings again — the first
// 6 h of each segment are excluded from comparison while the initial
// state settles). Residuals (observed − predicted) per room: bias
// and RMSE. Only where coverage/duration/context gates are met is a
// bounded correction estimated: an equivalent constant internal-gain
// correction per room, searched within ±500 W (coordinate search
// iterated to convergence, because rooms are coupled), with an approximate
// profile interval. "Equivalent" matters: a constant-gain correction
// also absorbs a sensor offset, a radiator-share error or a UA-share
// error — it says how much steady heat would explain the room, not
// which assumption is wrong. Where gates are not met the report says
// "not enough data to fit" with the reasons; assumed splits are
// never presented as measured.

/// One room's measured temperature series, sorted by time.
#[derive(Debug, Clone, PartialEq)]
pub struct RoomTempSeries {
    /// Room name/id as first written in the export.
    pub room: String,
    /// (epoch minutes UTC, °C), sorted, duplicates merged.
    pub points: Vec<(i64, f64)>,
}

/// Outside/heating context at one timestamp (merged across rows).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RoomContextPoint {
    pub epoch_minutes: i64,
    pub t_out_c: Option<f64>,
    pub heating_w: Option<f64>,
    pub heating_on: Option<bool>,
}

/// A parsed per-room temperature export, with the same honesty
/// bookkeeping as the other imports: dropped rows/fields are counted
/// and warned about, never silently swallowed.
#[derive(Debug, Clone, PartialEq)]
pub struct RoomSeriesImport {
    pub series: Vec<RoomTempSeries>,
    /// Context points (outside/heating), sorted, merged by timestamp.
    pub context: Vec<RoomContextPoint>,
    pub total_rows: usize,
    pub blank_rows: usize,
    pub duplicate_rows: usize,
    pub skipped_rows: usize,
    pub warnings: Vec<String>,
    /// "CSV" or "JSON".
    pub source_format: String,
}

impl RoomSeriesImport {
    pub fn summary_line(&self) -> String {
        let points: usize = self.series.iter().map(|s| s.points.len()).sum();
        format!(
            "{} rows in file, {} rooms, {} usable readings, {} blank (gaps), {} duplicates merged, {} skipped as corrupt, {} context points",
            self.total_rows,
            self.series.len(),
            points,
            self.blank_rows,
            self.duplicate_rows,
            self.skipped_rows,
            self.context.len()
        )
    }

    /// Per-room coverage, in series order. See `RoomCoverage`.
    pub fn coverage(&self) -> Vec<RoomCoverage> {
        self.series.iter().map(room_coverage).collect()
    }
}

/// What one room's series actually covers. Coverage is stated two
/// ways so a sparse-but-regular sensor cannot look complete: of the
/// readings expected at its own median cadence, and of the half-hour
/// slots in its span. Gaps are deltas over twice the median cadence.
#[derive(Debug, Clone, PartialEq)]
pub struct RoomCoverage {
    pub room: String,
    pub points: usize,
    pub first_epoch_minutes: Option<i64>,
    pub last_epoch_minutes: Option<i64>,
    pub span_days: f64,
    pub median_cadence_minutes: Option<f64>,
    pub coverage_pct: f64,
    pub half_hour_coverage_pct: f64,
    pub gap_count: usize,
    pub longest_gap_hours: f64,
}

fn room_coverage(series: &RoomTempSeries) -> RoomCoverage {
    let points = &series.points;
    let (first, last) = match (points.first(), points.last()) {
        (Some(f), Some(l)) => (Some(f.0), Some(l.0)),
        _ => (None, None),
    };
    let span_min = match (first, last) {
        (Some(f), Some(l)) => (l - f) as f64,
        _ => 0.0,
    };
    let mut deltas: Vec<f64> = points
        .windows(2)
        .map(|w| (w[1].0 - w[0].0) as f64)
        .filter(|d| *d > 0.0)
        .collect();
    deltas.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let median = if deltas.is_empty() {
        None
    } else if deltas.len() % 2 == 1 {
        Some(deltas[deltas.len() / 2])
    } else {
        Some((deltas[deltas.len() / 2 - 1] + deltas[deltas.len() / 2]) / 2.0)
    };
    let coverage_pct = match median {
        Some(cadence) if cadence > 0.0 => {
            let expected = (span_min / cadence).floor() + 1.0;
            (100.0 * points.len() as f64 / expected).min(100.0)
        }
        _ => 0.0,
    };
    let half_hour_coverage_pct = if span_min > 0.0 {
        let slots = (span_min / 30.0).floor() + 1.0;
        let filled: std::collections::HashSet<i64> =
            points.iter().map(|p| p.0.div_euclid(30)).collect();
        (100.0 * filled.len() as f64 / slots).min(100.0)
    } else if points.is_empty() {
        0.0
    } else {
        100.0
    };
    let (gap_count, longest_gap_hours) = match median {
        Some(cadence) => {
            let gaps: Vec<f64> = deltas
                .iter()
                .copied()
                .filter(|d| *d > 2.0 * cadence)
                .collect();
            (gaps.len(), gaps.iter().copied().fold(0.0, f64::max) / 60.0)
        }
        None => (0, 0.0),
    };
    RoomCoverage {
        room: series.room.clone(),
        points: points.len(),
        first_epoch_minutes: first,
        last_epoch_minutes: last,
        span_days: span_min / 1440.0,
        median_cadence_minutes: median,
        coverage_pct,
        half_hour_coverage_pct,
        gap_count,
        longest_gap_hours,
    }
}

/// Room-name matching key: case and punctuation ignored, so an export
/// saying `bedroom_1` or `BEDROOM-1` matches the model's "Bedroom 1".
fn norm_room_name(name: &str) -> String {
    name.to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect()
}

/// Raw row before grouping/merging.
struct RawRoomRow {
    epoch_minutes: i64,
    room: Option<String>,
    temp_c: Option<f64>,
    t_out_c: Option<f64>,
    heating_w: Option<f64>,
    heating_on: Option<bool>,
}

fn finish_room_series_import(
    rows: Vec<RawRoomRow>,
    total_rows: usize,
    blank_rows: usize,
    skipped_rows: usize,
    mut warnings: Vec<String>,
    source_format: &str,
) -> Result<RoomSeriesImport, String> {
    // Group readings by normalised room name, keeping first-seen order
    // and casing; duplicates (same room+timestamp) merge, later wins.
    let mut order: Vec<String> = Vec::new();
    let mut by_room: std::collections::HashMap<String, RoomTempSeries> =
        std::collections::HashMap::new();
    let mut duplicate_rows = 0usize;
    let mut context_by_epoch: std::collections::BTreeMap<i64, RoomContextPoint> =
        std::collections::BTreeMap::new();
    for row in rows {
        if row.t_out_c.is_some() || row.heating_w.is_some() || row.heating_on.is_some() {
            let entry = context_by_epoch
                .entry(row.epoch_minutes)
                .or_insert(RoomContextPoint {
                    epoch_minutes: row.epoch_minutes,
                    t_out_c: None,
                    heating_w: None,
                    heating_on: None,
                });
            if row.t_out_c.is_some() {
                entry.t_out_c = row.t_out_c;
            }
            if row.heating_w.is_some() {
                entry.heating_w = row.heating_w;
            }
            if row.heating_on.is_some() {
                entry.heating_on = row.heating_on;
            }
        }
        if let (Some(room), Some(temp)) = (row.room, row.temp_c) {
            let key = norm_room_name(&room);
            if !by_room.contains_key(&key) {
                order.push(key.clone());
                by_room.insert(
                    key.clone(),
                    RoomTempSeries {
                        room: room.clone(),
                        points: Vec::new(),
                    },
                );
            }
            by_room
                .get_mut(&key)
                .unwrap()
                .points
                .push((row.epoch_minutes, temp));
        }
    }
    let mut series = Vec::new();
    for key in order {
        let mut s = by_room.remove(&key).unwrap();
        s.points.sort_by_key(|p| p.0);
        let before = s.points.len();
        s.points.dedup_by(|b, a| {
            // dedup_by passes (later, earlier); keep the later reading.
            if a.0 == b.0 {
                *a = *b;
                true
            } else {
                false
            }
        });
        duplicate_rows += before - s.points.len();
        series.push(s);
    }
    if series.is_empty() {
        return Err(format!(
            "no usable room-temperature readings ({total_rows} data rows, {blank_rows} blank, {skipped_rows} skipped) — expected timestamp_utc,room,temp_c (CSV) or the same fields as JSON objects"
        ));
    }
    if context_by_epoch.is_empty() {
        warnings.push(
            "no t_out_c/heating context in the export: coverage is reported, but predictions cannot be compared and no correction can be fitted without outside temperature and heating output"
                .to_string(),
        );
    }
    Ok(RoomSeriesImport {
        series,
        context: context_by_epoch.into_values().collect(),
        total_rows,
        blank_rows,
        duplicate_rows,
        skipped_rows,
        warnings,
        source_format: source_format.to_string(),
    })
}

/// Validate one row's fields. Returns the raw row, or None when the
/// row carries nothing usable (caller counts blank vs skipped).
#[allow(clippy::too_many_arguments)]
fn room_series_row(
    epoch_minutes: i64,
    room: Option<String>,
    temp: Option<f64>,
    t_out: Option<f64>,
    heating_w: Option<f64>,
    heating_raw: Option<&str>,
    invalid_fields: &mut usize,
    fahrenheit_like: &mut usize,
) -> Option<RawRoomRow> {
    let room = room
        .map(|r| r.trim().trim_matches('"').trim().to_string())
        .filter(|r| !r.is_empty());
    let temp_c = match temp {
        Some(t) if (-10.0..=40.0).contains(&t) => Some(t),
        Some(t) => {
            if (41.0..=110.0).contains(&t) {
                *fahrenheit_like += 1;
            }
            *invalid_fields += 1;
            None
        }
        None => None,
    };
    let t_out_c = match t_out {
        Some(t) if (-30.0..=45.0).contains(&t) => Some(t),
        Some(_) => {
            *invalid_fields += 1;
            None
        }
        None => None,
    };
    let heating_w = match heating_w {
        Some(w) if (0.0..=60_000.0).contains(&w) => Some(w),
        Some(_) => {
            *invalid_fields += 1;
            None
        }
        None => None,
    };
    let heating_on = match heating_raw {
        Some(s) if !s.trim().is_empty() => match parse_heating_value(s) {
            Some(v) => Some(v),
            None => {
                *invalid_fields += 1;
                None
            }
        },
        _ => None,
    };
    let has_context = t_out_c.is_some() || heating_w.is_some() || heating_on.is_some();
    if !(room.is_some() && temp_c.is_some()) && !has_context {
        return None;
    }
    Some(RawRoomRow {
        epoch_minutes,
        // A temperature without a room cannot be used; context can.
        room: if temp_c.is_some() { room } else { None },
        temp_c,
        t_out_c,
        heating_w,
        heating_on,
    })
}

fn room_series_warnings(invalid_fields: usize, fahrenheit_like: usize) -> Vec<String> {
    let mut warnings = Vec::new();
    if fahrenheit_like >= 3 {
        warnings.push(format!(
            "{fahrenheit_like} room readings look like Fahrenheit (41-110) and were dropped — export in °C (temp_c)"
        ));
    }
    if invalid_fields > 0 {
        warnings.push(format!(
            "{invalid_fields} implausible/invalid field values were dropped (the row was kept if another field was usable)"
        ));
    }
    warnings
}

/// Parse a per-room temperature CSV export (see the module comment
/// for the canonical shape and aliases). Read-only: this never
/// controls anything; it only checks the assumed room split.
pub fn parse_room_series_csv(text: &str) -> Result<RoomSeriesImport, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#'));
    let header_line = lines
        .next()
        .ok_or_else(|| "the per-room temperature CSV is empty".to_string())?;
    let headers: Vec<String> = csv_fields(header_line)
        .iter()
        .map(|h| norm_header(h))
        .collect();
    let ts_col = find_col(
        &headers,
        &[
            "timestamputc",
            "timestamp",
            "datetime",
            "start",
            "date",
            "time",
            "ts",
        ],
    )
    .ok_or_else(|| {
        "no timestamp column in the per-room CSV — expected timestamp_utc,room,temp_c".to_string()
    })?;
    let room_col = find_col(
        &headers,
        &[
            "room",
            "roomname",
            "roomid",
            "sensor",
            "sensorname",
            "sensorid",
            "zone",
            "zonename",
            "location",
        ],
    )
    .ok_or_else(|| {
        "no room column in the per-room CSV — expected timestamp_utc,room,temp_c".to_string()
    })?;
    let temp_col = find_col(
        &headers,
        &[
            "tempc",
            "temperaturec",
            "roomtempc",
            "roomtemperaturec",
            "indoortempc",
            "indoortemperaturec",
            "currenttemperaturec",
            "ambienttempc",
            "tinc",
            "temperature",
        ],
    )
    .ok_or_else(|| {
        "no temp_c column in the per-room CSV — expected timestamp_utc,room,temp_c".to_string()
    })?;
    let tout_col = find_col(
        &headers,
        &[
            "toutc",
            "tout",
            "outsidetempc",
            "outdoortempc",
            "outdoortemperaturec",
            "outsidetemperaturec",
            "externaltempc",
        ],
    );
    let heating_w_col = find_col(
        &headers,
        &[
            "heatingw",
            "heatingwatts",
            "heatw",
            "boilerw",
            "heatingpowerw",
        ],
    );
    let heating_on_col = find_col(
        &headers,
        &[
            "heatingon",
            "heating",
            "callingforheat",
            "demand",
            "boileron",
        ],
    );

    let (mut total, mut blank, mut skipped) = (0usize, 0usize, 0usize);
    let (mut invalid_fields, mut fahrenheit_like) = (0usize, 0usize);
    let mut rows = Vec::new();
    for line in lines {
        total += 1;
        let f = csv_fields(line);
        let get = |col: Option<usize>| col.and_then(|c| f.get(c));
        let Some(epoch) = f.get(ts_col).and_then(|t| parse_observed_timestamp(t)) else {
            skipped += 1;
            continue;
        };
        let temp = parse_opt_number(get(Some(temp_col)));
        let room_raw = get(Some(room_col)).cloned();
        let has_context_value = [get(tout_col), get(heating_w_col), get(heating_on_col)]
            .iter()
            .any(|v| v.map_or(false, |s| !s.trim().is_empty()));
        if temp.is_none() {
            blank += 1; // a gap in the export: unknown, not zero
            if !has_context_value {
                continue;
            }
            // else fall through: the row still carries context
        }
        if temp.is_some() && room_raw.as_deref().map_or(true, |r| r.trim().is_empty()) {
            if !has_context_value {
                skipped += 1; // a temperature with no room is unusable
                continue;
            }
        }
        match room_series_row(
            epoch,
            room_raw,
            temp,
            parse_opt_number(get(tout_col)),
            parse_opt_number(get(heating_w_col)),
            get(heating_on_col).map(|s| s.as_str()),
            &mut invalid_fields,
            &mut fahrenheit_like,
        ) {
            Some(r) => rows.push(r),
            None => skipped += 1,
        }
    }
    finish_room_series_import(
        rows,
        total,
        blank,
        skipped,
        room_series_warnings(invalid_fields, fahrenheit_like),
        "CSV",
    )
}

/// Parse a per-room temperature JSON export: array of objects, an
/// object with an `observations`/`points` array, or newline-delimited
/// objects, using the same field names as the CSV shape.
pub fn parse_room_series_json(text: &str) -> Result<RoomSeriesImport, String> {
    let objects = json_leaf_objects(text);
    if objects.is_empty() {
        return Err(
            "no JSON objects found in the per-room file — expected [{\"timestamp_utc\":…,\"room\":\"Kitchen\",\"temp_c\":…}]"
                .to_string(),
        );
    }
    let (mut total, mut blank, mut skipped) = (0usize, 0usize, 0usize);
    let (mut invalid_fields, mut fahrenheit_like) = (0usize, 0usize);
    let mut rows = Vec::new();
    for obj in &objects {
        let ts = json_field(
            obj,
            &[
                "timestamp_utc",
                "timestamp",
                "datetime",
                "start",
                "date",
                "time",
                "ts",
            ],
        );
        // A leaf object with no timestamp at all (e.g. metadata) is
        // not a reading row; only count objects that claim to be one.
        let Some(ts) = ts else { continue };
        total += 1;
        let Some(epoch) = parse_observed_timestamp(&ts) else {
            skipped += 1;
            continue;
        };
        let num = |keys: &[&str]| {
            json_field(obj, keys).and_then(|v| {
                if v.eq_ignore_ascii_case("null") {
                    None
                } else {
                    v.parse::<f64>().ok().filter(|x| x.is_finite())
                }
            })
        };
        let room = json_field(
            obj,
            &[
                "room",
                "room_name",
                "room_id",
                "sensor",
                "sensor_name",
                "sensor_id",
                "zone",
                "zone_name",
                "location",
            ],
        );
        let temp = num(&[
            "temp_c",
            "temperature_c",
            "room_temp_c",
            "room_temperature_c",
            "indoor_temp_c",
            "indoor_temperature_c",
            "current_temperature_c",
            "ambient_temp_c",
            "t_in_c",
            "temperature",
        ]);
        let t_out = num(&[
            "t_out_c",
            "t_out",
            "outside_temp_c",
            "outdoor_temp_c",
            "outdoor_temperature_c",
            "outside_temperature_c",
            "external_temp_c",
        ]);
        let heating_w = num(&[
            "heating_w",
            "heating_watts",
            "heat_w",
            "boiler_w",
            "heating_power_w",
        ]);
        let heating_on = json_field(
            obj,
            &[
                "heating_on",
                "heating",
                "calling_for_heat",
                "demand",
                "boiler_on",
            ],
        );
        if temp.is_none() {
            blank += 1; // a gap in the export: unknown, not zero
            if t_out.is_none() && heating_w.is_none() && heating_on.is_none() {
                continue;
            }
        }
        match room_series_row(
            epoch,
            room,
            temp,
            t_out,
            heating_w,
            heating_on.as_deref(),
            &mut invalid_fields,
            &mut fahrenheit_like,
        ) {
            Some(r) => rows.push(r),
            None => skipped += 1,
        }
    }
    if total == 0 {
        return Err(
            "no reading objects (with a timestamp) found in the JSON — expected [{\"timestamp_utc\":…,\"room\":\"Kitchen\",\"temp_c\":…}]"
                .to_string(),
        );
    }
    finish_room_series_import(
        rows,
        total,
        blank,
        skipped,
        room_series_warnings(invalid_fields, fahrenheit_like),
        "JSON",
    )
}

/// Parse a per-room export in either shape, chosen by its first
/// non-whitespace character (`{`/`[` = JSON, otherwise CSV).
pub fn parse_room_series(text: &str) -> Result<RoomSeriesImport, String> {
    match text.trim_start().chars().next() {
        Some('{') | Some('[') => parse_room_series_json(text),
        _ => parse_room_series_csv(text),
    }
}

/// Largest equivalent-gain correction the fit will suggest, W. A
/// room needing more than this steady heat to explain it has a wrong
/// assumption somewhere bigger (radiator share, sensor placement) —
/// the estimate clamps at the bound and says so, never extrapolates.
pub const MAX_ROOM_GAIN_CORRECTION_W: f64 = 500.0;

/// One room's fit/report outcome. `correction_w` is `Some` only when
/// every gate passed; otherwise `reasons` says why not, in plain
/// English. Residuals are descriptive whenever enough compared
/// points exist, gates or not.
#[derive(Debug, Clone, PartialEq)]
pub struct RoomFitAssessment {
    /// Room name/id as written in the export.
    pub room: String,
    /// The model room it matched, if any.
    pub matched_room: Option<String>,
    pub coverage: RoomCoverage,
    /// Half-hour slots actually compared with a prediction.
    pub compared_points: usize,
    /// Mean (observed − predicted), °C.
    pub bias_c: Option<f64>,
    pub rmse_c: Option<f64>,
    /// Bounded equivalent constant-gain correction, W (positive =
    /// the room behaves as if it receives this much more steady heat
    /// than the assumed gains/radiator share give it).
    pub correction_w: Option<f64>,
    /// Approximate profile interval for the correction, W.
    pub correction_interval_w: Option<(f64, f64)>,
    pub corrected_bias_c: Option<f64>,
    pub corrected_rmse_c: Option<f64>,
    pub correction_at_bound: bool,
    /// Why no correction was fitted (empty when one was).
    pub reasons: Vec<String>,
}

/// One room's slice-13 joint share fit: house share (the share of
/// whole-house heat loss UA, as typed on the dashboard; thermal mass
/// follows it unless the slice-15 fit separates the two), radiator
/// share and internal
/// gains, fitted jointly with every other room so the shares sum to
/// 100% and the whole-house UA/C totals are preserved. Intervals are
/// approximate (Jacobian covariance at the fit, floored — see
/// `assess_room_series`); assumed values ride along so the size of
/// the suggested change is visible. Suggested, never applied.
#[derive(Debug, Clone, PartialEq)]
pub struct RoomShareFitRoom {
    pub name: String,
    pub assumed_house_share: f64,
    pub house_share: f64,
    pub house_share_interval: (f64, f64),
    pub assumed_radiator_share: f64,
    pub radiator_share: f64,
    pub radiator_share_interval: (f64, f64),
    pub assumed_gain_w: f64,
    pub gain_w: f64,
    pub gain_interval_w: (f64, f64),
}

/// The slice-13 joint radiator/house-share fit outcome. `fitted` is
/// `Some` only when every identifiability gate passed; otherwise
/// `reasons` says plainly why the series cannot separate radiator
/// share, heat-loss share and gains, and the assumed split stays an
/// assumption. Diagnostics (residual RMSE, parameter correlation)
/// are reported either way when a fit was attempted.
#[derive(Debug, Clone, PartialEq)]
pub struct RoomShareFitReport {
    pub fitted: Option<Vec<RoomShareFitRoom>>,
    pub reasons: Vec<String>,
    /// Compared half-hours across all rooms.
    pub compared_points: usize,
    pub residual_rmse_c: Option<f64>,
    pub assumed_rmse_c: Option<f64>,
    /// Largest absolute correlation between fitted parameters: near
    /// 1 means two parameters trade off against each other and the
    /// series barely separates them, however good the fit looks.
    pub max_parameter_correlation: Option<f64>,
    /// Fitted whole-house heat-loss / thermal-mass scale relative to
    /// the assumed totals (1.0 = totals as assumed). Fitted jointly
    /// because totals a few percent off otherwise drive the shares
    /// wild; reported as a diagnostic only — never applied, and the
    /// whole-house model remains the default. Typing the shares in
    /// still improves the room distribution; a scale far from 1 says
    /// refit the whole house from meter data.
    pub ua_scale: Option<f64>,
    pub c_scale: Option<f64>,
}

impl RoomShareFitReport {
    pub fn not_fitted(reasons: Vec<String>) -> RoomShareFitReport {
        RoomShareFitReport {
            fitted: None,
            reasons,
            compared_points: 0,
            residual_rmse_c: None,
            assumed_rmse_c: None,
            max_parameter_correlation: None,
            ua_scale: None,
            c_scale: None,
        }
    }
    pub fn is_fitted(&self) -> bool {
        self.fitted.is_some()
    }
}

/// One pair's slice-14 fitted internal-wall coupling conductance,
/// fitted jointly with the slice-13 shares/gains (never on its own:
/// coupling, radiator share and gains trade off against each other,
/// so a coupling-only fit would absorb share error). The assumed
/// value and the observed temperature difference that earned the
/// pair a place in the fit ride along. Suggested, never applied.
#[derive(Debug, Clone, PartialEq)]
pub struct RoomCouplingFit {
    pub a_name: String,
    pub b_name: String,
    pub assumed_w_per_k: f64,
    pub conductance_w_per_k: f64,
    pub interval_w_per_k: (f64, f64),
    /// RMS observed temperature difference between the two rooms
    /// over the compared slots, °C — the excitation the coupling
    /// signal rides on (heat flow is conductance × difference).
    pub temp_diff_rms_c: f64,
}

/// The slice-14 internal-wall coupling fit outcome. `fitted` is
/// `Some` only when the joint fit (shares, gains, whole-house
/// scales and the freed couplings together) passed every slice-13
/// gate plus the coupling gates: the paired rooms actually differed
/// in temperature, each conductance is pinned by its standard
/// error, no fitted value sits at its correction bound, parameters
/// are not near-perfectly correlated, and freeing coupling
/// materially improves the simulated RMSE over the slice-13 fit
/// that held coupling assumed. Otherwise `reasons` says why not and
/// the assumed coupling stays an assumption (the slice-13 share fit
/// is still reported on its own terms).
#[derive(Debug, Clone, PartialEq)]
pub struct RoomCouplingFitReport {
    pub fitted: Option<Vec<RoomCouplingFit>>,
    pub reasons: Vec<String>,
    /// Compared half-hours across all rooms.
    pub compared_points: usize,
    pub residual_rmse_c: Option<f64>,
    /// Simulated RMSE of the slice-13 joint fit with coupling held
    /// at the assumed values — the baseline freeing coupling had to
    /// beat materially.
    pub share_only_rmse_c: Option<f64>,
    /// Largest absolute correlation between a coupling parameter and
    /// any other fitted parameter.
    pub max_parameter_correlation: Option<f64>,
}

impl RoomCouplingFitReport {
    pub fn not_fitted(reasons: Vec<String>) -> RoomCouplingFitReport {
        RoomCouplingFitReport {
            fitted: None,
            reasons,
            compared_points: 0,
            residual_rmse_c: None,
            share_only_rmse_c: None,
            max_parameter_correlation: None,
        }
    }
    pub fn is_fitted(&self) -> bool {
        self.fitted.is_some()
    }
}

/// One room's slice-15 separated heat-loss / thermal-mass shares,
/// fitted jointly with radiator share, gains, whole-house scales and
/// (where earned) coupling — never on their own: a heavy room and a
/// leaky room can look alike over a steady week, and only warm-up /
/// cool-down dynamics separate them. Time constants (C/UA, hours)
/// ride along because that is what the separation means in plain
/// English: how slowly the room warms and cools. Suggested, never
/// applied.
#[derive(Debug, Clone, PartialEq)]
pub struct RoomUaCFitRoom {
    pub name: String,
    pub assumed_ua_share: f64,
    pub ua_share: f64,
    pub ua_share_interval: (f64, f64),
    pub assumed_c_share: f64,
    pub c_share: f64,
    pub c_share_interval: (f64, f64),
    /// Fitted room time constant C/UA, hours (whole-house totals at
    /// their fitted scales; coupling excluded, so it is the room's
    /// own warm/cool speed against outside, not the coupled house's).
    pub time_constant_hours: f64,
    pub assumed_time_constant_hours: f64,
}

/// The slice-15 heat-loss-vs-thermal-mass separation outcome.
/// `fitted` is `Some` only when the joint fit with thermal-mass
/// shares freed passed every slice-13 gate plus the separation
/// gates: a longer, dynamically richer series (warm-ups and
/// cool-downs, not just steady heating), each thermal-mass share
/// pinned by its standard error, no value at its correction bound,
/// thermal-mass parameters not near-perfectly correlated with the
/// rest, different optimiser starts agreeing, a material separation
/// from the heat-loss shares, and a material simulated-RMSE
/// improvement over the best simpler fit (slices 13/14, where
/// thermal mass followed heat loss). Otherwise `reasons` says why
/// not and thermal mass stays following heat-loss share (the
/// slice-13/14 result stands on its own terms).
#[derive(Debug, Clone, PartialEq)]
pub struct RoomUaCFitReport {
    pub fitted: Option<Vec<RoomUaCFitRoom>>,
    pub reasons: Vec<String>,
    /// Compared half-hours across all rooms.
    pub compared_points: usize,
    pub residual_rmse_c: Option<f64>,
    /// Simulated RMSE of the best simpler earned fit (thermal mass
    /// following heat loss) — the baseline separation had to beat
    /// materially.
    pub baseline_rmse_c: Option<f64>,
    /// Largest absolute correlation between a thermal-mass-share
    /// parameter and any other fitted parameter.
    pub max_parameter_correlation: Option<f64>,
}

impl RoomUaCFitReport {
    pub fn not_fitted(reasons: Vec<String>) -> RoomUaCFitReport {
        RoomUaCFitReport {
            fitted: None,
            reasons,
            compared_points: 0,
            residual_rmse_c: None,
            baseline_rmse_c: None,
            max_parameter_correlation: None,
        }
    }
    pub fn is_fitted(&self) -> bool {
        self.fitted.is_some()
    }
}

/// The whole fit/report outcome, with plain-English summary lines.
#[derive(Debug, Clone, PartialEq)]
pub struct RoomSeriesReport {
    pub rooms: Vec<RoomFitAssessment>,
    /// Slice-13 joint radiator/house-share fit (gated; see
    /// `RoomShareFitReport`). When the slice-14 coupling fit is
    /// earned, these shares/gains are from that same joint fit;
    /// otherwise they held coupling at the assumed values.
    pub share_fit: RoomShareFitReport,
    /// Slice-14 internal-wall coupling fit (gated harder still; see
    /// `RoomCouplingFitReport`).
    pub coupling_fit: RoomCouplingFitReport,
    /// Slice-15 heat-loss-vs-thermal-mass share separation (gated
    /// harder still; see `RoomUaCFitReport`). When earned, the
    /// shares/gains in `share_fit` are from that same joint fit and
    /// its house share is the heat-loss share only.
    pub ua_c_fit: RoomUaCFitReport,
    pub context_points: usize,
    pub context_span_days: f64,
    pub notes: Vec<String>,
}

impl RoomSeriesReport {
    pub fn summary_lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        for r in &self.rooms {
            let c = &r.coverage;
            let cadence = c
                .median_cadence_minutes
                .map(|m| {
                    if m >= 90.0 {
                        format!("{:.1} h", m / 60.0)
                    } else {
                        format!("{m:.0} min")
                    }
                })
                .unwrap_or_else(|| "—".to_string());
            lines.push(format!(
                "{}: {} readings over {:.1} days, median cadence {}, coverage {:.0}% of expected ({:.0}% of half-hours), {} gaps (longest {:.1} h).",
                r.room,
                c.points,
                c.span_days,
                cadence,
                c.coverage_pct,
                c.half_hour_coverage_pct,
                c.gap_count,
                c.longest_gap_hours
            ));
            match (&r.matched_room, r.bias_c, r.rmse_c) {
                (Some(matched), Some(bias), Some(rmse)) => lines.push(format!(
                    "  vs assumed model ({matched}): bias {bias:+.2} °C, RMSE {rmse:.2} °C over {} compared half-hours (observed − predicted).",
                    r.compared_points
                )),
                (Some(_), _, _) => lines.push(
                    "  matched to a model room, but too few compared half-hours for residuals."
                        .to_string(),
                ),
                (None, _, _) => lines.push(
                    "  does not match any room in the assumed split — check the room name; it is reported, not guessed into a room."
                        .to_string(),
                ),
            }
            if let (Some(corr), Some((lo, hi))) = (r.correction_w, r.correction_interval_w) {
                lines.push(format!(
                    "  fitted equivalent gain correction {corr:+.0} W (approx. interval {lo:+.0} to {hi:+.0} W{}); with it, bias {:+.2} °C, RMSE {:.2} °C. Not applied — see notes.",
                    if r.correction_at_bound {
                        ", at the ±500 W bound: a bigger assumption is likely wrong"
                    } else {
                        ""
                    },
                    r.corrected_bias_c.unwrap_or(f64::NAN),
                    r.corrected_rmse_c.unwrap_or(f64::NAN)
                ));
            } else if !r.reasons.is_empty() {
                lines.push(format!(
                    "  not enough data to fit a correction: {}.",
                    r.reasons.join("; ")
                ));
            }
        }
        // Slice 13: joint radiator/house-share fit, fitted or refused.
        let sf = &self.share_fit;
        match &sf.fitted {
            Some(rooms) => {
                lines.push(format!(
                    "Joint radiator/house-share fit: fitted from {} compared half-hours across all rooms (simulated RMSE {:.2} °C vs {:.2} °C on the assumed split{}). {}; {}.{} Suggested only — nothing applied:",
                    sf.compared_points,
                    sf.residual_rmse_c.unwrap_or(f64::NAN),
                    sf.assumed_rmse_c.unwrap_or(f64::NAN),
                    sf.max_parameter_correlation
                        .map(|c| format!(
                            "; strongest parameter correlation {c:.3}, so shares and gains still trade off somewhat — intervals below are the honest width"
                        ))
                        .unwrap_or_default(),
                    if self.ua_c_fit.is_fitted() {
                        "house share here is the heat-loss share only — thermal-mass share was fitted separately (below)"
                    } else {
                        "house share splits whole-house heat loss and thermal mass together, as typed on the dashboard"
                    },
                    if self.coupling_fit.is_fitted() && self.ua_c_fit.is_fitted() {
                        "internal-wall coupling was fitted in the earlier joint fit (below) and held at those values here — re-check it after typing these shares in"
                    } else if self.coupling_fit.is_fitted() {
                        "internal-wall coupling was fitted jointly with these shares (below)"
                    } else {
                        "internal-wall coupling stays assumed (not fitted — see the coupling fit below)"
                    },
                    match (sf.ua_scale, sf.c_scale) {
                        (Some(ua), Some(c)) if (ua - 1.0).abs() > 0.03 || (c - 1.0).abs() > 0.03 => {
                            format!(
                                " The rooms also suggest whole-house totals about {:.0}% of assumed heat loss and {:.0}% of assumed thermal mass — that scale is a diagnostic only, not applied; refitting the whole house from meter data is how totals change, and typing the shares below still improves the room distribution meanwhile.",
                                ua * 100.0,
                                c * 100.0
                            )
                        }
                        _ => String::new(),
                    }
                ));
                for r in rooms {
                    lines.push(format!(
                        "  {}: house share {:.0}% (assumed {:.0}%, approx. interval {:.0}–{:.0}%), radiator share {:.0}% (assumed {:.0}%, interval {:.0}–{:.0}%), gains {:.0} W (assumed {:.0} W, interval {:.0} to {:.0} W{}).",
                        r.name,
                        r.house_share * 100.0,
                        r.assumed_house_share * 100.0,
                        r.house_share_interval.0 * 100.0,
                        r.house_share_interval.1 * 100.0,
                        r.radiator_share * 100.0,
                        r.assumed_radiator_share * 100.0,
                        r.radiator_share_interval.0 * 100.0,
                        r.radiator_share_interval.1 * 100.0,
                        r.gain_w,
                        r.assumed_gain_w,
                        r.gain_interval_w.0,
                        r.gain_interval_w.1,
                        if (0.0..=2000.0).contains(&r.gain_w) {
                            ""
                        } else {
                            "; gains outside 0–2000 W cannot be typed in — that points at the sensor or coupling instead"
                        }
                    ));
                }
                lines.push(
                    "  If those look plausible, type the house/radiator percentages and gains into the dashboard rooms card yourself; then re-check. The whole-house model remains the default for advice and alerts."
                        .to_string(),
                );
            }
            None => {
                if !sf.reasons.is_empty() {
                    lines.push(format!(
                        "Joint radiator/house-share fit: not identifiable from this series — {}. The assumed shares stay assumptions; the equivalent-gain correction above (where fitted) is as far as this data can honestly go.",
                        sf.reasons.join("; ")
                    ));
                }
            }
        }
        // Slice 14: internal-wall coupling fit, fitted or refused.
        let cf = &self.coupling_fit;
        match &cf.fitted {
            Some(pairs) => {
                lines.push(format!(
                    "Internal-wall coupling fit: fitted jointly with the shares/gains above from {} compared half-hours (simulated RMSE {:.2} °C vs {:.2} °C with coupling held at the assumed values{}). Coupling is how fast heat leaks between two rooms per °C of difference. Suggested only — nothing applied:",
                    cf.compared_points,
                    cf.residual_rmse_c.unwrap_or(f64::NAN),
                    cf.share_only_rmse_c.unwrap_or(f64::NAN),
                    cf.max_parameter_correlation
                        .map(|c| format!(
                            "; strongest coupling parameter correlation {c:.3} — intervals below are the honest width"
                        ))
                        .unwrap_or_default()
                ));
                for p in pairs {
                    lines.push(format!(
                        "  {}–{}: {:.0} W/K (assumed {:.0} W/K, approx. interval {:.0}–{:.0} W/K; the rooms differed by {:.1} °C RMS over the compared slots).",
                        p.a_name,
                        p.b_name,
                        p.conductance_w_per_k,
                        p.assumed_w_per_k,
                        p.interval_w_per_k.0,
                        p.interval_w_per_k.1,
                        p.temp_diff_rms_c
                    ));
                }
                for held in &cf.reasons {
                    lines.push(format!("  Held at the assumed value: {held}."));
                }
                lines.push(
                    "  If those look plausible, type the coupling values into the dashboard rooms card yourself (with the shares/gains above — they were fitted together); then re-check. The whole-house model remains the default for advice and alerts."
                        .to_string(),
                );
            }
            None => {
                if !cf.reasons.is_empty() {
                    lines.push(format!(
                        "Internal-wall coupling fit: not identifiable from this series — {}. The assumed coupling stays an assumption{}; typing a coupling value the data cannot separate from shares and gains would be a guess dressed as a measurement.",
                        cf.reasons.join("; "),
                        if sf.is_fitted() {
                            " (the share fit above held it at the assumed values)"
                        } else {
                            ""
                        }
                    ));
                }
            }
        }
        // Slice 15: heat-loss-vs-thermal-mass separation, fitted or
        // refused. Refusal is reported, never silent: thermal mass
        // following heat-loss share is an assumption, and the user
        // should know this series did not earn separating them.
        let uf = &self.ua_c_fit;
        match &uf.fitted {
            Some(rooms) => {
                lines.push(format!(
                    "Heat-loss vs thermal-mass fit: fitted jointly with the shares/gains above from {} compared half-hours (simulated RMSE {:.2} °C vs {:.2} °C for the best fit with thermal mass following heat-loss share{}). A room with more thermal mass than its heat-loss share warms and cools more slowly (longer time constant). Suggested only — nothing applied:",
                    uf.compared_points,
                    uf.residual_rmse_c.unwrap_or(f64::NAN),
                    uf.baseline_rmse_c.unwrap_or(f64::NAN),
                    uf.max_parameter_correlation
                        .map(|c| format!(
                            "; strongest thermal-mass parameter correlation {c:.3} — intervals below are the honest width"
                        ))
                        .unwrap_or_default()
                ));
                for r in rooms {
                    lines.push(format!(
                        "  {}: heat-loss share {:.0}% (assumed {:.0}%, approx. interval {:.0}–{:.0}%), thermal-mass share {:.0}% (assumed {:.0}%, interval {:.0}–{:.0}%); time constant about {:.0} h (assumed {:.0} h).",
                        r.name,
                        r.ua_share * 100.0,
                        r.assumed_ua_share * 100.0,
                        r.ua_share_interval.0 * 100.0,
                        r.ua_share_interval.1 * 100.0,
                        r.c_share * 100.0,
                        r.assumed_c_share * 100.0,
                        r.c_share_interval.0 * 100.0,
                        r.c_share_interval.1 * 100.0,
                        r.time_constant_hours,
                        r.assumed_time_constant_hours
                    ));
                }
                for held in &uf.reasons {
                    lines.push(format!("  Note: {held}."));
                }
                lines.push(
                    "  If those look plausible, type the heat-loss and thermal-mass percentages into the dashboard rooms card yourself (with the radiator shares/gains above — they were fitted together); then re-check. The whole-house model remains the default for advice and alerts."
                        .to_string(),
                );
            }
            None => {
                if !uf.reasons.is_empty() {
                    lines.push(format!(
                        "Heat-loss vs thermal-mass fit: not identifiable from this series — {}. Thermal mass stays following each room's heat-loss share{}; typing separate thermal-mass percentages the data cannot separate from heat-loss share, radiator share and gains would be a guess dressed as a measurement.",
                        uf.reasons.join("; "),
                        if sf.is_fitted() {
                            " (the share fit above held them together)"
                        } else {
                            ""
                        }
                    ));
                }
            }
        }
        for note in &self.notes {
            lines.push(note.clone());
        }
        lines
    }
}

/// Observed readings averaged into half-hour slots: slot start epoch
/// minutes → mean °C. No interpolation: empty slots are absent.
fn half_hour_slots(points: &[(i64, f64)]) -> std::collections::BTreeMap<i64, f64> {
    let mut sums: std::collections::BTreeMap<i64, (f64, usize)> = std::collections::BTreeMap::new();
    for (epoch, temp) in points {
        let slot = epoch.div_euclid(30) * 30;
        let entry = sums.entry(slot).or_insert((0.0, 0));
        entry.0 += temp;
        entry.1 += 1;
    }
    sums.into_iter()
        .map(|(slot, (sum, n))| (slot, sum / n as f64))
        .collect()
}

/// Trajectory-free Euler stepper for the fit searches, replicating
/// `MultiRoomModel::simulate`'s sub-stepping and update arithmetic
/// exactly but recording nothing: the searches simulate the same
/// series thousands of times, and allocating a full trajectory per
/// candidate dominated their cost (slice 14's multi-start joint fit
/// made that untenable). `None` where `simulate` would refuse.
struct RoomStepper {
    substeps: usize,
    share_total: f64,
}

fn room_stepper(model: &MultiRoomModel, dt_hours: f64) -> Option<RoomStepper> {
    model.validate().ok()?;
    if !dt_hours.is_finite() || dt_hours <= 0.0 {
        return None;
    }
    let share_total: f64 = model.rooms.iter().map(|r| r.heating_share).sum();
    let mut min_tau_h = f64::INFINITY;
    for (i, room) in model.rooms.iter().enumerate() {
        let g: f64 = room.ua_w_per_k
            + model
                .couplings
                .iter()
                .filter(|c| c.a == i || c.b == i)
                .map(|c| c.conductance_w_per_k)
                .sum::<f64>();
        if g > 0.0 {
            min_tau_h = min_tau_h.min(room.c_j_per_k / g / 3600.0);
        }
    }
    let substeps = if min_tau_h.is_finite() {
        ((dt_hours / (0.2 * min_tau_h)).ceil() as usize).clamp(1, 100_000)
    } else {
        1
    };
    Some(RoomStepper {
        substeps,
        share_total,
    })
}

fn step_temps(
    model: &MultiRoomModel,
    stepper: &RoomStepper,
    temps: &mut [f64],
    scratch: &mut [f64],
    t_out_c: f64,
    total_heating_w: f64,
    dt_hours: f64,
) {
    let sub_dt_h = dt_hours / stepper.substeps as f64;
    for _ in 0..stepper.substeps {
        scratch.copy_from_slice(temps);
        for (i, room) in model.rooms.iter().enumerate() {
            let q_room = if stepper.share_total > 0.0 {
                total_heating_w * room.heating_share / stepper.share_total
            } else {
                0.0
            };
            let external_w = room.ua_w_per_k * (scratch[i] - t_out_c);
            let mut coupling_w = 0.0;
            for c in &model.couplings {
                if c.a == i {
                    coupling_w += c.conductance_w_per_k * (scratch[i] - scratch[c.b]);
                } else if c.b == i {
                    coupling_w += c.conductance_w_per_k * (scratch[i] - scratch[c.a]);
                }
            }
            temps[i] = scratch[i]
                + sub_dt_h * 3600.0 * (q_room + room.internal_gain_w - external_w - coupling_w)
                    / room.c_j_per_k;
        }
    }
}

/// Simulate `model` over the usable context and return, per model
/// room, the compared residuals (observed slot − predicted at slot
/// start), plus the compared context (t_out, heating_w) per slot.
/// Segments split on context gaps over 90 min; each segment starts
/// from the observed slots (18 °C where a room has no reading near
/// the start) and its first 6 h are excluded from comparison.
#[allow(clippy::type_complexity)]
fn room_residuals(
    model: &MultiRoomModel,
    slots_by_model_room: &[Option<std::collections::BTreeMap<i64, f64>>],
    usable_context: &[(i64, f64, f64)], // (epoch, t_out_c, heating_w)
) -> (Vec<Vec<f64>>, Vec<(f64, f64)>) {
    let n_rooms = model.rooms.len();
    let mut residuals: Vec<Vec<f64>> = vec![Vec::new(); n_rooms];
    let mut compared_context: Vec<(f64, f64)> = Vec::new();
    if usable_context.is_empty() {
        return (residuals, compared_context);
    }
    // Split into continuous segments (context gap > 90 min breaks).
    let mut segments: Vec<&[(i64, f64, f64)]> = Vec::new();
    let mut start = 0usize;
    for i in 1..usable_context.len() {
        if usable_context[i].0 - usable_context[i - 1].0 > 90 {
            segments.push(&usable_context[start..i]);
            start = i;
        }
    }
    segments.push(&usable_context[start..]);

    for segment in segments {
        let seg_start = segment[0].0.div_euclid(30) * 30;
        let seg_end = segment[segment.len() - 1].0.div_euclid(30) * 30;
        if seg_end <= seg_start {
            continue;
        }
        let initial: Vec<f64> = (0..n_rooms)
            .map(|r| {
                slots_by_model_room[r]
                    .as_ref()
                    .and_then(|slots| {
                        slots
                            .range(seg_start - 120..=seg_start + 120)
                            .min_by_key(|(slot, _)| (*slot - seg_start).abs())
                            .map(|(_, t)| *t)
                    })
                    .unwrap_or(18.0)
            })
            .collect();
        // Context held per half-hour slot; one simulate() for the
        // segment (its internal sub-stepping keeps Euler stable).
        let slot_count = ((seg_end - seg_start) / 30 + 1) as usize;
        let mut outdoor = Vec::with_capacity(slot_count);
        let mut heating = Vec::with_capacity(slot_count);
        let mut ctx_idx = 0usize;
        for k in 0..slot_count {
            let slot = seg_start + k as i64 * 30;
            while ctx_idx + 1 < segment.len() && segment[ctx_idx + 1].0 <= slot {
                ctx_idx += 1;
            }
            outdoor.push(segment[ctx_idx].1);
            heating.push(segment[ctx_idx].2);
        }
        let Some(stepper) = room_stepper(model, 0.5) else {
            continue;
        };
        if initial
            .iter()
            .chain(outdoor.iter())
            .chain(heating.iter())
            .any(|v| !v.is_finite())
            || heating.iter().any(|q| *q < 0.0)
            || (stepper.share_total <= 0.0 && heating.iter().any(|q| *q > 0.0))
        {
            continue;
        }
        // Observed temps aligned to slots once per segment, rather
        // than a map lookup per room per slot per candidate model
        // (the gain search calls this thousands of times).
        let observed: Vec<Vec<Option<f64>>> = (0..n_rooms)
            .map(|r| {
                let mut aligned = vec![None; slot_count];
                if let Some(slots) = &slots_by_model_room[r] {
                    for (slot, temp) in slots.range(seg_start..=seg_end) {
                        aligned[((slot - seg_start) / 30) as usize] = Some(*temp);
                    }
                }
                aligned
            })
            .collect();
        let mut temps = initial;
        let mut scratch = vec![0.0; n_rooms];
        for k in 0..slot_count {
            let slot = seg_start + k as i64 * 30;
            if slot >= seg_start + 360 {
                let mut any_compared = false;
                for r in 0..n_rooms {
                    if let Some(observed) = observed[r][k] {
                        residuals[r].push(observed - temps[r]);
                        any_compared = true;
                    }
                }
                if any_compared {
                    compared_context.push((outdoor[k], heating[k]));
                }
            }
            if k + 1 < slot_count {
                step_temps(
                    model,
                    &stepper,
                    &mut temps,
                    &mut scratch,
                    outdoor[k],
                    heating[k],
                    0.5,
                );
            }
        }
    }
    (residuals, compared_context)
}

fn bias_rmse(residuals: &[f64]) -> Option<(f64, f64)> {
    if residuals.is_empty() {
        return None;
    }
    let n = residuals.len() as f64;
    let bias = residuals.iter().sum::<f64>() / n;
    let rmse = (residuals.iter().map(|r| r * r).sum::<f64>() / n).sqrt();
    Some((bias, rmse))
}

/// Invert a small symmetric positive-definite matrix (the Jacobian
/// Gram matrix) by Gauss–Jordan with partial pivoting, after column
/// scaling so the singularity test is scale-free. `None` when a pivot
/// collapses — the parameters are not separately identifiable.
fn invert_gram(gram: &[Vec<f64>]) -> Option<Vec<Vec<f64>>> {
    let n = gram.len();
    if n == 0 || gram.iter().any(|row| row.len() != n) {
        return None;
    }
    let scale: Vec<f64> = (0..n)
        .map(|i| {
            if gram[i][i] > 0.0 {
                gram[i][i].sqrt()
            } else {
                0.0
            }
        })
        .collect();
    if scale.iter().any(|s| *s <= 0.0 || !s.is_finite()) {
        return None;
    }
    // Augmented [scaled gram | identity].
    let mut a: Vec<Vec<f64>> = (0..n)
        .map(|i| {
            let mut row: Vec<f64> = (0..n).map(|j| gram[i][j] / (scale[i] * scale[j])).collect();
            row.extend((0..n).map(|j| if i == j { 1.0 } else { 0.0 }));
            row
        })
        .collect();
    for col in 0..n {
        let pivot =
            (col..n).max_by(|&x, &y| a[x][col].abs().partial_cmp(&a[y][col].abs()).unwrap())?;
        if a[pivot][col].abs() < 1e-10 {
            return None;
        }
        a.swap(col, pivot);
        let d = a[col][col];
        for k in 0..2 * n {
            a[col][k] /= d;
        }
        for row in 0..n {
            if row != col && a[row][col] != 0.0 {
                let factor = a[row][col];
                for k in 0..2 * n {
                    a[row][k] -= factor * a[col][k];
                }
            }
        }
    }
    Some(
        (0..n)
            .map(|i| {
                (0..n)
                    .map(|j| a[i][n + j] / (scale[i] * scale[j]))
                    .collect()
            })
            .collect(),
    )
}

/// Slice 13: joint radiator/house-share/gain fit, honestly gated for
/// identifiability. Simulation-error least squares (like slice 11,
/// so sensor noise is not amplified by differentiating): damped
/// Gauss–Newton over house shares, radiator shares and gains for all
/// rooms together, shares constrained to sum to 1 (last room is the
/// remainder), whole-house UA/C scale factors fitted jointly
/// (bounded, reported, never applied — totals a few percent off
/// otherwise drive the shares wild). House share moves UA and C
/// together in this mode, exactly as the dashboard types it by
/// default (where the assumed split already separates them, each
/// room's assumed heaviness ratio C-share/UA-share is preserved as
/// its UA share moves, so slice-15 typed values are not undone).
///
/// Slice 14 extends the same joint fit with internal-wall coupling
/// conductances when `fit_couplings` is set: the existing assumed
/// couplings are the start point, and each freed conductance is
/// bounded to the assumed value ±max(40 W/K, the assumed value),
/// inside the 0–500 W/K typed range. A pair is only freed when its
/// rooms actually differed in temperature over the compared slots
/// (RMS difference, variation and time apart all gated — with
/// near-equal room temperatures the coupling heat flow is near
/// zero whatever the conductance, and with a near-constant
/// difference it is indistinguishable from constant gains). One
/// failing pair refuses the whole coupling suggestion: a pair held
/// at a wrong assumed value contaminates the freed couplings and
/// shares, which absorb its error while still looking precise.
/// The fitted
/// couplings are only suggested when, on top of every slice-13
/// gate, each conductance's standard error is at most 12 W/K, no
/// value sits at its correction bound, coupling parameters are not
/// near-perfectly correlated with shares/gains, at least one
/// conductance moves materially (≥10 W/K), and freeing coupling
/// materially improves the simulated RMSE over the slice-13 fit
/// that held it assumed (`baseline_rmse_c`). Otherwise the
/// coupling report refuses with reasons and the caller falls back
/// to the slice-13 share fit — a coupling the data cannot separate
/// must not contaminate the shares either.
///
/// Slice 15 extends the same joint fit again when `separate_c` is
/// set: thermal-mass (C) shares are freed from heat-loss (UA)
/// shares, each summing to 1, bounded ±15 points from assumed like
/// every other share. This is the weakest separation yet — at
/// steady state C is invisible, so only warm-up/cool-down dynamics
/// identify it, and a heavy room, a leaky room and a big radiator
/// all bend the same trajectory. Gates on top of slices 13/14: at
/// least 14 days and 500 compared half-hours per room, outside
/// varied at least 6 °C, real heating on/off transitions with
/// substantial time both heating and off (dynamics, not steady
/// state), room temperatures varied at least 3 °C, thermal-mass
/// share standard errors at most 2 points, correlation at most
/// 0.999, no value at its correction bound, deterministic
/// multi-start agreement, a material separation (a thermal-mass
/// share at least 5 points from both its assumed value and its
/// heat-loss share), and a material RMSE improvement over the best
/// simpler fit. Coupling is held fixed in this fit (at the assumed
/// values, or at the slice-14 fitted values where those were
/// earned — the caller substitutes them into the model), exactly as
/// slice 13 held it: freeing coupling conductances alongside
/// thermal-mass shares is not identifiable in practice (found live
/// on the synthetic fixture — parameter correlation 0.9997 even at
/// 56 days, because a room's time constant trades directly against
/// the conductance to its neighbours), so the two weakest
/// separations are earned one at a time and re-checked after typing.
/// Otherwise the UA/C report refuses with reasons and the caller
/// falls back to the simpler earned fit.
///
/// Why the gates are strict: under a thermostat, house share,
/// radiator share and gains trade off strongly (a bigger radiator
/// share, a smaller heat-loss share and more gains all warm a room),
/// so a good-looking fit can still pin down none of them. The fit is
/// only suggested when every room is slice-11 fittable, the context
/// spans at least 10 days with real heating/outside variation, and
/// the Jacobian covariance at the optimum says each share is known
/// to about ±2 percentage points (standard error) and each gain to
/// ±60 W. Constant heating or constant outside temperature makes
/// radiator share and gains exactly collinear — refused in words,
/// not papered over with a clamped number. Advisory only.
#[allow(clippy::too_many_arguments)]
fn fit_room_joint(
    model: &MultiRoomModel,
    slots_by_model_room: &[Option<std::collections::BTreeMap<i64, f64>>],
    usable_context: &[(i64, f64, f64)],
    fittable: &[bool],
    assumed_residuals: &[Vec<f64>],
    context_span_days: f64,
    t_out_range: f64,
    fit_couplings: bool,
    separate_c: bool,
    baseline_rmse_c: Option<f64>,
) -> (
    RoomShareFitReport,
    RoomCouplingFitReport,
    RoomUaCFitReport,
) {
    let n = model.rooms.len();
    let compared_points: usize = assumed_residuals.iter().map(|r| r.len()).sum();
    let assumed_rmse_c = {
        let (sse, count) = assumed_residuals
            .iter()
            .flatten()
            .fold((0.0, 0usize), |(s, c), r| (s + r * r, c + 1));
        if count > 0 {
            Some((sse / count as f64).sqrt())
        } else {
            None
        }
    };
    let refuse = |reasons: Vec<String>| {
        (
            RoomShareFitReport {
                fitted: None,
                reasons: reasons.clone(),
                compared_points,
                residual_rmse_c: None,
                assumed_rmse_c,
                max_parameter_correlation: None,
                ua_scale: None,
                c_scale: None,
            },
            RoomCouplingFitReport {
                fitted: None,
                reasons: reasons.clone(),
                compared_points,
                residual_rmse_c: None,
                share_only_rmse_c: baseline_rmse_c,
                max_parameter_correlation: None,
            },
            RoomUaCFitReport {
                fitted: None,
                reasons: if separate_c { reasons } else { Vec::new() },
                compared_points,
                residual_rmse_c: None,
                baseline_rmse_c,
                max_parameter_correlation: None,
            },
        )
    };

    // ---- Pre-gates: excitation and completeness, in plain words.
    let mut reasons: Vec<String> = Vec::new();
    if n < 2 {
        reasons.push("a one-room split has no shares to separate".to_string());
    }
    let not_fittable: Vec<String> = model
        .rooms
        .iter()
        .zip(fittable)
        .filter(|(_, f)| !**f)
        .map(|(room, _)| room.name.clone())
        .collect();
    if !not_fittable.is_empty() {
        reasons.push(format!(
            "a joint fit needs every room measured and fittable (shares sum to 100%), and {} did not meet the per-room gates above",
            not_fittable.join(", ")
        ));
    }
    if context_span_days < 10.0 {
        reasons.push(format!(
            "context spans {context_span_days:.1} days (need at least 10 for a joint share fit; the equivalent-gain correction needs only 7)"
        ));
    }
    if t_out_range < 4.0 {
        reasons.push(format!(
            "outside temperature varied only {t_out_range:.1} °C (need at least 4 °C, or heat-loss share cannot be separated from gains)"
        ));
    }
    // Slice-15 separation needs dynamics, not just duration: at
    // steady state thermal mass is invisible, so the series must
    // contain repeated warm-ups and cool-downs over a longer span
    // with wider outside swings than a share fit needs.
    if separate_c {
        if context_span_days < 14.0 {
            reasons.push(format!(
                "context spans {context_span_days:.1} days (need at least 14 to separate heat-loss from thermal-mass share; the joint share fit needs 10)"
            ));
        }
        if t_out_range < 6.0 {
            reasons.push(format!(
                "outside temperature varied only {t_out_range:.1} °C (need at least 6 °C to separate heat-loss from thermal-mass share)"
            ));
        }
        let transitions = usable_context
            .windows(2)
            .filter(|w| (w[1].2 - w[0].2).abs() >= 1000.0)
            .count();
        let heating_off = usable_context.iter().filter(|c| c.2 < 500.0).count();
        let heating_on = usable_context.iter().filter(|c| c.2 > 3000.0).count();
        if transitions < 12 || heating_off < 48 || heating_on < 48 {
            reasons.push(format!(
                "heating did not cycle enough to show warm-up/cool-down dynamics ({transitions} large heating changes, {heating_off} half-hours effectively off, {heating_on} heating hard; need at least 12 changes and 48 half-hours each way) — at steady heating, thermal mass is invisible and cannot be separated from heat loss"
            ));
        }
    }
    let heating: Vec<f64> = usable_context.iter().map(|c| c.2).collect();
    if !heating.is_empty() {
        let mean = heating.iter().sum::<f64>() / heating.len() as f64;
        let std =
            (heating.iter().map(|q| (q - mean).powi(2)).sum::<f64>() / heating.len() as f64).sqrt();
        let lo = heating.iter().copied().fold(f64::INFINITY, f64::min);
        let hi = heating.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        if std < 400.0 || hi - lo < 2000.0 {
            reasons.push(format!(
                "heating output barely varied ({lo:.0}–{hi:.0} W, spread {std:.0} W; need a range of at least 2000 W) — with near-constant heating, radiator share and constant gains are the same signal and cannot be separated"
            ));
        }
    } else {
        reasons.push("no outside/heating context to predict from".to_string());
    }
    for (i, room) in model.rooms.iter().enumerate() {
        let compared = assumed_residuals.get(i).map(|r| r.len()).unwrap_or(0);
        if compared < 300 {
            reasons.push(format!(
                "{} has fewer than 300 compared half-hours (need at least 300 for a joint share fit)",
                room.name
            ));
        } else if separate_c && compared < 500 {
            reasons.push(format!(
                "{} has {compared} compared half-hours (need at least 500 to separate heat-loss from thermal-mass share)",
                room.name
            ));
        }
        if let Some(slots) = &slots_by_model_room[i] {
            if !slots.is_empty() {
                let lo = slots.values().copied().fold(f64::INFINITY, f64::min);
                let hi = slots.values().copied().fold(f64::NEG_INFINITY, f64::max);
                if hi - lo < 2.0 {
                    reasons.push(format!(
                        "{} temperature varied only {:.1} °C — too steady to separate its shares",
                        room.name,
                        hi - lo
                    ));
                } else if separate_c && hi - lo < 3.0 {
                    reasons.push(format!(
                        "{} temperature varied only {:.1} °C (need at least 3 °C of swing to separate heat-loss from thermal-mass share)",
                        room.name,
                        hi - lo
                    ));
                }
            }
        }
    }
    let ua_total = model.total_ua_w_per_k();
    let c_total = model.total_c_j_per_k();
    let heating_total: f64 = model.rooms.iter().map(|r| r.heating_share).sum();
    if ua_total <= 0.0 || c_total <= 0.0 || heating_total <= 0.0 {
        reasons.push(
            "the assumed model has no whole-house heat loss/mass or radiator share to split"
                .to_string(),
        );
    }
    // An assumed split that already separates heat-loss from
    // thermal-mass share (typed slice-15 values) is fittable in
    // every mode: separate_c frees both, the simpler modes preserve
    // each room's assumed heaviness ratio as its heat-loss share
    // moves (see `unpack`).
    // ---- Slice-14 coupling excitation: a pair is only freed when
    // its rooms actually differed, and differed by varying amounts.
    // Coupling heat flow is conductance × temperature difference, so
    // near-equal rooms carry almost no coupling signal at any
    // conductance, and a near-constant difference is the same signal
    // as a pair of constant gains. Pairs that fail stay assumed and
    // are named; if no pair can be freed, coupling is refused.
    let mut freed_couplings: Vec<usize> = Vec::new();
    let mut held_coupling_reasons: Vec<String> = Vec::new();
    let mut coupling_diff_rms: Vec<f64> = vec![0.0; model.couplings.len()];
    if fit_couplings {
        if model.couplings.is_empty() && !separate_c {
            reasons.push(
                "the assumed model has no internal-wall couplings to fit (add coupling values on the dashboard first — fitted values are bounded around the assumed ones)"
                    .to_string(),
            );
        }
        for (ci, coupling) in model.couplings.iter().enumerate() {
            let pair = format!(
                "{}–{}",
                model.rooms[coupling.a].name, model.rooms[coupling.b].name
            );
            if !(0.0..=MAX_ROOM_COUPLING_W_PER_K).contains(&coupling.conductance_w_per_k) {
                held_coupling_reasons.push(format!(
                    "{pair} assumed coupling {:.0} W/K is outside the 0–{MAX_ROOM_COUPLING_W_PER_K:.0} W/K typed range, so a fitted value around it could not be typed in",
                    coupling.conductance_w_per_k
                ));
                continue;
            }
            let diffs: Vec<f64> = match (
                &slots_by_model_room[coupling.a],
                &slots_by_model_room[coupling.b],
            ) {
                (Some(a_slots), Some(b_slots)) => a_slots
                    .iter()
                    .filter_map(|(slot, a_temp)| b_slots.get(slot).map(|b_temp| a_temp - b_temp))
                    .collect(),
                _ => Vec::new(),
            };
            if diffs.len() < 300 {
                held_coupling_reasons.push(format!(
                    "{pair} have only {} half-hours where both rooms were measured (need at least 300 to fit their coupling)",
                    diffs.len()
                ));
                continue;
            }
            let count = diffs.len() as f64;
            let mean = diffs.iter().sum::<f64>() / count;
            let rms = (diffs.iter().map(|d| d * d).sum::<f64>() / count).sqrt();
            let std = (diffs.iter().map(|d| (d - mean).powi(2)).sum::<f64>() / count).sqrt();
            let apart_fraction = diffs.iter().filter(|d| d.abs() >= 1.0).count() as f64 / count;
            coupling_diff_rms[ci] = rms;
            if rms < 0.5 || std < 0.15 || apart_fraction < 0.03 {
                held_coupling_reasons.push(format!(
                    "{pair} rarely differed in temperature (RMS difference {rms:.2} °C, varying by {std:.2} °C, at least 1 °C apart {:.0}% of compared half-hours; need RMS at least 0.5 °C, variation at least 0.15 °C and 3% apart) — with rooms at near-equal temperatures the coupling heat flow is near zero whatever the conductance, so this series cannot pin it down",
                    apart_fraction * 100.0
                ));
                continue;
            }
            freed_couplings.push(ci);
        }
        if !held_coupling_reasons.is_empty() {
            // All-or-nothing: a pair held at a wrong assumed value
            // does not stay politely in its corner — the freed
            // couplings and shares absorb its error and can still
            // look precise. So one unexcited pair refuses the whole
            // coupling suggestion (the slice-13 share fit, which
            // holds every coupling assumed and says so, still
            // stands on its own terms). In separate_c mode the
            // separation itself may still proceed with every coupling
            // held assumed and labelled — the slice-13 precedent —
            // but no pair is freed.
            if separate_c {
                freed_couplings.clear();
            } else {
                reasons.push(format!(
                    "not every pair of rooms differed enough to fit internal-wall coupling: {}",
                    held_coupling_reasons.join("; ")
                ));
            }
        }
    }
    if !reasons.is_empty() {
        return refuse(reasons);
    }

    // ---- Segments, as in `room_residuals`, but with the observed
    // matrix prebuilt so each candidate simulation is cheap.
    struct Segment {
        initial: Vec<f64>,
        outdoor: Vec<f64>,
        heating: Vec<f64>,
        observed: Vec<Vec<Option<f64>>>, // per slot, per room
    }
    let mut segments: Vec<Segment> = Vec::new();
    let mut start = 0usize;
    let mut bounds: Vec<(usize, usize)> = Vec::new();
    for i in 1..usable_context.len() {
        if usable_context[i].0 - usable_context[i - 1].0 > 90 {
            bounds.push((start, i));
            start = i;
        }
    }
    bounds.push((start, usable_context.len()));
    for (lo, hi) in bounds {
        let segment = &usable_context[lo..hi];
        let seg_start = segment[0].0.div_euclid(30) * 30;
        let seg_end = segment[segment.len() - 1].0.div_euclid(30) * 30;
        if seg_end <= seg_start {
            continue;
        }
        let initial: Vec<f64> = (0..n)
            .map(|r| {
                slots_by_model_room[r]
                    .as_ref()
                    .and_then(|slots| {
                        slots
                            .range(seg_start - 120..=seg_start + 120)
                            .min_by_key(|(slot, _)| (*slot - seg_start).abs())
                            .map(|(_, t)| *t)
                    })
                    .unwrap_or(18.0)
            })
            .collect();
        let slot_count = ((seg_end - seg_start) / 30 + 1) as usize;
        let mut outdoor = Vec::with_capacity(slot_count);
        let mut heating_w = Vec::with_capacity(slot_count);
        let mut observed = Vec::with_capacity(slot_count);
        let mut ctx_idx = 0usize;
        for k in 0..slot_count {
            let slot = seg_start + k as i64 * 30;
            while ctx_idx + 1 < segment.len() && segment[ctx_idx + 1].0 <= slot {
                ctx_idx += 1;
            }
            outdoor.push(segment[ctx_idx].1);
            heating_w.push(segment[ctx_idx].2);
            observed.push(
                (0..n)
                    .map(|r| {
                        slots_by_model_room[r]
                            .as_ref()
                            .and_then(|slots| slots.get(&slot).copied())
                    })
                    .collect(),
            );
        }
        segments.push(Segment {
            initial,
            outdoor,
            heating: heating_w,
            observed,
        });
    }

    // Parameters: heat-loss (house) shares (n-1), thermal-mass
    // shares (n-1, slice 15 separate_c only), radiator shares (n-1),
    // gains in units of 100 W (n), whole-house UA and C scale
    // factors, then (slice 14, only when freed) coupling conductances
    // in units of 10 W/K, one per freed pair, starting at the
    // assumed values.
    // Last room's shares are the remainder. The scales are fitted
    // jointly (bounded 0.6–1.5) because whole-house totals a few
    // percent off — normal, the meter fit carries ±10% — otherwise
    // drive the shares to a wild split that still fits the rooms
    // almost perfectly; with the scales free, the shares stay sane
    // and the scales themselves become a useful diagnostic. They
    // are reported, never applied.
    let assumed_house: Vec<f64> = model
        .rooms
        .iter()
        .map(|r| r.ua_w_per_k / ua_total)
        .collect();
    let assumed_c: Vec<f64> = model
        .rooms
        .iter()
        .map(|r| r.c_j_per_k / c_total)
        .collect();
    let assumed_radiator: Vec<f64> = model
        .rooms
        .iter()
        .map(|r| r.heating_share / heating_total)
        .collect();
    let c_start = n - 1;
    let radiator_start = c_start + if separate_c { n - 1 } else { 0 };
    let gain_start = radiator_start + (n - 1);
    let scale_idx = gain_start + n;
    let coupling_start = scale_idx + 2;
    // Correction bound per freed coupling: assumed ±max(40 W/K, the
    // assumed value), clipped to the typed 0–500 W/K range. Like the
    // share/gain bounds this is load-bearing: an unbounded coupling
    // can glue two rooms together and let shares/gains fit noise.
    let coupling_bounds: Vec<(f64, f64, f64)> = freed_couplings
        .iter()
        .map(|ci| {
            let assumed = model.couplings[*ci].conductance_w_per_k;
            let delta = 40.0f64.max(assumed);
            (
                (assumed - delta).max(0.0),
                (assumed + delta).min(MAX_ROOM_COUPLING_W_PER_K),
                delta,
            )
        })
        .collect();
    let unpack = |p: &[f64]| -> (Vec<f64>, Vec<f64>, Vec<f64>, Vec<f64>) {
        let mut house: Vec<f64> = p[..n - 1].to_vec();
        house.push(1.0 - house.iter().sum::<f64>());
        let c_shares: Vec<f64> = if separate_c {
            let mut c: Vec<f64> = p[c_start..c_start + n - 1].to_vec();
            c.push(1.0 - c.iter().sum::<f64>());
            c
        } else {
            // Thermal mass follows heat loss, preserving each room's
            // assumed heaviness ratio (C share / UA share): identical
            // to the pre-slice-15 tie when the assumed shares are
            // equal, and it does not undo typed separated values.
            let raw: Vec<f64> = (0..n)
                .map(|i| {
                    if assumed_house[i] > 0.0 {
                        assumed_c[i] * house[i] / assumed_house[i]
                    } else {
                        assumed_c[i]
                    }
                })
                .collect();
            let total: f64 = raw.iter().sum();
            if total > 0.0 {
                raw.iter().map(|v| v / total).collect()
            } else {
                raw
            }
        };
        let mut radiator: Vec<f64> = p[radiator_start..radiator_start + n - 1].to_vec();
        radiator.push(1.0 - radiator.iter().sum::<f64>());
        let gains: Vec<f64> = p[gain_start..gain_start + n]
            .iter()
            .map(|g| g * 100.0)
            .collect();
        (house, c_shares, radiator, gains)
    };
    // Bounded corrections, like slice 11's ±500 W: a share moving
    // more than 15 percentage points from the assumed split is not
    // suggested. This bound is load-bearing, not cosmetic — with
    // whole-house totals a few percent off (normal: the meter fit
    // carries ±10%), an unbounded joint fit can otherwise fit the
    // rooms almost perfectly with a wild split (one room becoming a
    // huge thermal store), and local standard errors stay small
    // while it does so. A fit that wants to move further is refused
    // at the bound below: a bigger assumption is wrong somewhere.
    let feasible = |p: &[f64]| -> bool {
        let (house, c_shares, radiator, gains) = unpack(p);
        house
            .iter()
            .zip(&assumed_house)
            .all(|(h, assumed)| (0.02..=0.85).contains(h) && (h - assumed).abs() <= 0.15)
            && c_shares
                .iter()
                .zip(&assumed_c)
                .all(|(c, assumed)| (0.02..=0.85).contains(c) && (c - assumed).abs() <= 0.15)
            && radiator
                .iter()
                .zip(&assumed_radiator)
                .all(|(r, assumed)| (0.0..=0.85).contains(r) && (r - assumed).abs() <= 0.15)
            && gains.iter().zip(model.rooms.iter()).all(|(g, room)| {
                (-500.0..=2000.0).contains(g)
                    && (g - room.internal_gain_w).abs() <= MAX_ROOM_GAIN_CORRECTION_W
            })
            && (0.6..=1.5).contains(&p[scale_idx])
            && (0.6..=1.5).contains(&p[scale_idx + 1])
            && coupling_bounds.iter().enumerate().all(|(k, (lo, hi, _))| {
                let conductance = p[coupling_start + k] * 10.0;
                conductance >= *lo && conductance <= *hi
            })
    };
    let couplings_for = |p: &[f64]| -> Vec<RoomCoupling> {
        let mut couplings = model.couplings.clone();
        for (k, ci) in freed_couplings.iter().enumerate() {
            couplings[*ci].conductance_w_per_k = p[coupling_start + k] * 10.0;
        }
        couplings
    };
    let residuals_for = |p: &[f64]| -> Option<Vec<f64>> {
        if !feasible(p) {
            return None;
        }
        let (house, c_shares, radiator, gains) = unpack(p);
        let candidate = MultiRoomModel {
            rooms: model
                .rooms
                .iter()
                .enumerate()
                .map(|(i, room)| Room {
                    name: room.name.clone(),
                    ua_w_per_k: ua_total * p[scale_idx] * house[i],
                    c_j_per_k: c_total * p[scale_idx + 1] * c_shares[i],
                    heating_share: radiator[i],
                    internal_gain_w: gains[i],
                    setpoint_c: room.setpoint_c,
                })
                .collect(),
            couplings: couplings_for(p),
        };
        let stepper = room_stepper(&candidate, 0.5)?;
        let mut out = Vec::new();
        for segment in &segments {
            if segment
                .initial
                .iter()
                .chain(segment.outdoor.iter())
                .chain(segment.heating.iter())
                .any(|v| !v.is_finite())
                || segment.heating.iter().any(|q| *q < 0.0)
                || (stepper.share_total <= 0.0 && segment.heating.iter().any(|q| *q > 0.0))
            {
                return None;
            }
            let mut temps = segment.initial.clone();
            let mut scratch = vec![0.0; n];
            for k in 0..segment.observed.len() {
                if k >= 12 {
                    // first 6 h of a segment excluded, as slice 11
                    for r in 0..n {
                        if let Some(observed) = segment.observed[k][r] {
                            out.push(observed - temps[r]);
                        }
                    }
                }
                if k + 1 < segment.observed.len() {
                    step_temps(
                        &candidate,
                        &stepper,
                        &mut temps,
                        &mut scratch,
                        segment.outdoor[k],
                        segment.heating[k],
                        0.5,
                    );
                }
            }
        }
        if out.is_empty() {
            None
        } else {
            Some(out)
        }
    };
    let sse_for = |p: &[f64]| -> f64 {
        residuals_for(p)
            .map(|res| res.iter().map(|r| r * r).sum())
            .unwrap_or(f64::INFINITY)
    };
    // Finite-difference Jacobian of the residuals (central where
    // feasible, one-sided at a bound), column per parameter. Shared
    // by the optimiser and the identifiability covariance at the
    // optimum; column-major so Gram/gradient are plain dot products.
    let jacobian_for = |p: &[f64], residuals: &[f64], central: bool| -> Option<Vec<Vec<f64>>> {
        let mut jacobian: Vec<Vec<f64>> = Vec::with_capacity(p.len());
        for i in 0..p.len() {
            let step = if (gain_start..gain_start + n).contains(&i) {
                0.1 // gains: 10 W
            } else if i >= coupling_start {
                0.2 // coupling: 2 W/K
            } else {
                0.002
            };
            let mut plus = p.to_vec();
            plus[i] += step;
            let mut minus = p.to_vec();
            minus[i] -= step;
            // Forward differences in the optimiser (half the
            // simulations); central at the optimum, where the
            // covariance gates read the Jacobian.
            let plus_residuals = residuals_for(&plus);
            let need_minus = central || plus_residuals.is_none();
            let column: Option<Vec<f64>> = match (
                plus_residuals,
                if need_minus {
                    residuals_for(&minus)
                } else {
                    None
                },
            ) {
                (Some(a), Some(b)) if a.len() == residuals.len() && b.len() == residuals.len() => {
                    Some(
                        a.iter()
                            .zip(&b)
                            .map(|(x, y)| (x - y) / (2.0 * step))
                            .collect(),
                    )
                }
                (Some(a), _) if a.len() == residuals.len() => Some(
                    a.iter()
                        .zip(residuals)
                        .map(|(x, y)| (x - y) / step)
                        .collect(),
                ),
                (_, Some(b)) if b.len() == residuals.len() => Some(
                    residuals
                        .iter()
                        .zip(&b)
                        .map(|(x, y)| (x - y) / step)
                        .collect(),
                ),
                _ => None,
            };
            match column {
                Some(col) => jacobian.push(col),
                None => return None,
            }
        }
        Some(jacobian)
    };

    let mut params: Vec<f64> = Vec::new();
    params.extend_from_slice(&assumed_house[..n - 1]);
    if separate_c {
        params.extend_from_slice(&assumed_c[..n - 1]);
    }
    params.extend_from_slice(&assumed_radiator[..n - 1]);
    params.extend(model.rooms.iter().map(|r| r.internal_gain_w / 100.0));
    params.push(1.0); // whole-house UA scale
    params.push(1.0); // whole-house C scale
    params.extend(
        freed_couplings
            .iter()
            .map(|ci| model.couplings[*ci].conductance_w_per_k / 10.0),
    );
    if !feasible(&params) {
        return refuse(vec![
            "the assumed split itself sits outside the fittable bounds (heat-loss/thermal-mass share 2–85%, radiator share 0–85%, gains −500 to 2000 W), so a joint fit around it would not be meaningful"
                .to_string(),
        ]);
    }
    // Levenberg–Marquardt (damped Gauss–Newton) from the assumed
    // split: house/radiator/gain trade off along a narrow valley
    // that axis-at-a-time search crawls along, while the Jacobian
    // step moves along it directly. Deterministic, no library,
    // bounded iterations; a step is only accepted when it actually
    // reduces the simulated SSE, and infeasible steps are damped
    // back rather than clamped into a different house.
    // Slice 14 multi-start: with coupling free the SSE landscape
    // has flat valleys and equivalent optima a single start from
    // the assumed split can stall in (at a bound, or glued rooms).
    // Deterministic extra starts (coupling quartered / raised)
    // find the better basin if there is one; if starts converge to
    // materially different splits that fit almost equally well,
    // that dispersion is itself an identifiability refusal below.
    let run_lm = |mut params: Vec<f64>| -> (Vec<f64>, f64) {
        let mut best_sse = sse_for(&params);
        let mut lambda = 1e-3f64;
        for _iteration in 0..40 {
            let Some(current) = residuals_for(&params) else {
                break;
            };
            let Some(jacobian) = jacobian_for(&params, &current, false) else {
                break;
            };
            let p_count = params.len();
            let gram: Vec<Vec<f64>> = (0..p_count)
                .map(|i| {
                    (0..p_count)
                        .map(|j| {
                            jacobian[i]
                                .iter()
                                .zip(&jacobian[j])
                                .map(|(a, b)| a * b)
                                .sum()
                        })
                        .collect()
                })
                .collect();
            let gradient: Vec<f64> = (0..p_count)
                .map(|i| {
                    jacobian[i]
                        .iter()
                        .zip(&current)
                        .map(|(a, res)| a * res)
                        .sum()
                })
                .collect();
            let mut accepted = false;
            for _retry in 0..12 {
                let damped: Vec<Vec<f64>> = (0..p_count)
                    .map(|i| {
                        (0..p_count)
                            .map(|j| {
                                gram[i][j]
                                    + if i == j {
                                        lambda * gram[i][i].max(1e-12)
                                    } else {
                                        0.0
                                    }
                            })
                            .collect()
                    })
                    .collect();
                let Some(inverse) = invert_gram(&damped) else {
                    lambda *= 10.0;
                    continue;
                };
                let mut delta: Vec<f64> = (0..p_count)
                    .map(|i| {
                        -(0..p_count)
                            .map(|j| inverse[i][j] * gradient[j])
                            .sum::<f64>()
                    })
                    .collect();
                // Cap one step (shares 10 points, gains 200 W, coupling
                // 30 W/K) so a
                // nearly-singular Jacobian cannot throw the fit across
                // the feasible region in one move.
                let cap = delta
                    .iter()
                    .enumerate()
                    .map(|(i, d)| {
                        let limit = if (gain_start..gain_start + n).contains(&i) {
                            2.0
                        } else if i >= coupling_start {
                            3.0
                        } else {
                            0.10
                        };
                        (d.abs() / limit).max(1.0)
                    })
                    .fold(1.0f64, f64::max);
                for d in &mut delta {
                    *d /= cap;
                }
                let trial: Vec<f64> = params.iter().zip(&delta).map(|(p, d)| p + d).collect();
                let trial_sse = sse_for(&trial);
                if trial_sse < best_sse {
                    let improvement = best_sse - trial_sse;
                    params = trial;
                    best_sse = trial_sse;
                    lambda = (lambda / 3.0).max(1e-12);
                    accepted = true;
                    if improvement <= 1e-10 * best_sse.max(1.0) {
                        lambda = f64::INFINITY; // converged; stop below
                    }
                    break;
                }
                lambda *= 10.0;
                if lambda > 1e12 {
                    break;
                }
            }
            if !accepted || !lambda.is_finite() {
                break;
            }
        }
        (params, best_sse)
    };
    let mut starts: Vec<Vec<f64>> = vec![params.clone()];
    if separate_c {
        // Slice-15 multi-start: thermal-mass shares perturbed
        // heavy/light in alternating rooms (and the inverse), inside
        // the correction bounds. A single start from thermal mass
        // following heat loss can stall in the tied valley; starts
        // converging to different separations that fit almost
        // equally well is a refusal below, not a choice.
        for heavy_even in [true, false] {
            let raw: Vec<f64> = (0..n)
                .map(|i| {
                    let heavy = (i % 2 == 0) == heavy_even;
                    assumed_c[i] * if heavy { 1.6 } else { 0.6 }
                })
                .collect();
            let total: f64 = raw.iter().sum();
            let perturbed: Vec<f64> = raw.iter().map(|v| v / total).collect();
            if perturbed.iter().zip(&assumed_c).all(|(c, assumed)| {
                (0.03..=0.84).contains(c) && (c - assumed).abs() <= 0.14
            }) {
                let mut start = params.clone();
                start[c_start..c_start + n - 1].copy_from_slice(&perturbed[..n - 1]);
                starts.push(start);
            }
        }
    }
    if fit_couplings && !freed_couplings.is_empty() {
        for factor in [0.25f64, 1.75] {
            let mut start = params.clone();
            for k in 0..freed_couplings.len() {
                let (lo, hi, _) = coupling_bounds[k];
                start[coupling_start + k] =
                    (start[coupling_start + k] * 10.0 * factor).clamp(lo, hi) / 10.0;
            }
            starts.push(start);
        }
    }
    let mut runs: Vec<(Vec<f64>, f64)> = starts.into_iter().map(run_lm).collect();
    runs.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
    let (mut params, mut best_sse) = runs[0].clone();
    let dispersion_reason: Option<String> = if fit_couplings || separate_c {
        runs.iter().skip(1).find_map(|(other, other_sse)| {
            if *other_sse > best_sse * 1.05 {
                return None;
            }
            let coupling_diff = (0..freed_couplings.len())
                .map(|k| (other[coupling_start + k] - params[coupling_start + k]).abs() * 10.0)
                .fold(0.0f64, f64::max);
            // All share parameters (heat-loss, thermal-mass where
            // freed, radiator); the last room is the remainder, so a
            // difference there shows up in the others.
            let share_diff = (0..gain_start)
                .map(|i| (other[i] - params[i]).abs())
                .fold(0.0f64, f64::max);
            if coupling_diff > 20.0 || share_diff > 0.04 {
                Some(format!(
                    "different starting points converge to different splits that fit almost equally well (coupling differing by up to {coupling_diff:.0} W/K, shares by up to {:.0} percentage points) — this series cannot separate {} from shares/gains",
                    share_diff * 100.0,
                    if separate_c {
                        "thermal-mass share"
                    } else {
                        "coupling"
                    }
                ))
            } else {
                None
            }
        })
    } else {
        None
    };
    // Coordinate polish at fine scales on the best run only, in
    // case the damped steps stopped a grid-step short of the optimum.
    for scale in [0.125f64, 0.0625] {
        loop {
            let mut improved = false;
            for i in 0..params.len() {
                let step = if (gain_start..gain_start + n).contains(&i) || i >= coupling_start {
                    1.0 * scale
                } else {
                    0.04 * scale
                };
                for direction in [step, -step] {
                    let mut trial = params.clone();
                    trial[i] += direction;
                    let sse = sse_for(&trial);
                    if sse < best_sse - 1e-12 {
                        params = trial;
                        best_sse = sse;
                        improved = true;
                    }
                }
            }
            if !improved {
                break;
            }
        }
    }
    let residuals = match residuals_for(&params) {
        Some(res) => res,
        None => {
            return refuse(vec![
                "the joint fit could not be simulated over the context".to_string(),
            ])
        }
    };
    let residual_rmse_c = (best_sse / residuals.len() as f64).sqrt();

    // ---- Identifiability at the optimum: Jacobian covariance.
    let p_count = params.len();
    let jacobian = match jacobian_for(&params, &residuals, true) {
        Some(jacobian) => jacobian,
        None => {
            let reasons = vec![
                "the fitted split sits on a bound, so its uncertainty cannot be assessed — not suggested"
                    .to_string(),
            ];
            return (
                RoomShareFitReport {
                    fitted: None,
                    reasons: reasons.clone(),
                    compared_points: residuals.len(),
                    residual_rmse_c: Some(residual_rmse_c),
                    assumed_rmse_c,
                    max_parameter_correlation: None,
                    ua_scale: None,
                    c_scale: None,
                },
                RoomCouplingFitReport {
                    fitted: None,
                    reasons: reasons.clone(),
                    compared_points: residuals.len(),
                    residual_rmse_c: Some(residual_rmse_c),
                    share_only_rmse_c: baseline_rmse_c,
                    max_parameter_correlation: None,
                },
                RoomUaCFitReport {
                    fitted: None,
                    reasons: if separate_c { reasons } else { Vec::new() },
                    compared_points: residuals.len(),
                    residual_rmse_c: Some(residual_rmse_c),
                    baseline_rmse_c,
                    max_parameter_correlation: None,
                },
            );
        }
    };
    let gram: Vec<Vec<f64>> = (0..p_count)
        .map(|i| {
            (0..p_count)
                .map(|j| {
                    jacobian[i]
                        .iter()
                        .zip(&jacobian[j])
                        .map(|(a, b)| a * b)
                        .sum()
                })
                .collect()
        })
        .collect();
    let inverse = match invert_gram(&gram) {
        Some(inv) => inv,
        None => {
            let reasons = vec![if separate_c {
                "heat-loss share, thermal-mass share, radiator share and gains are collinear in this series (the fit cannot separate them at all) — more warm-up/cool-down dynamics over a longer, more varied series are what would earn a separation"
                    .to_string()
            } else if fit_couplings {
                "house share, radiator share, gains and coupling are collinear in this series (the fit cannot separate them at all) — more varied heating/outside weather and bigger room-to-room temperature differences are what would earn a coupling fit"
                    .to_string()
            } else {
                "house share, radiator share and gains are collinear in this series (the fit cannot separate them at all) — more varied heating/outside weather is what would earn a share fit"
                    .to_string()
            }];
            return (
                RoomShareFitReport {
                    fitted: None,
                    reasons: reasons.clone(),
                    compared_points: residuals.len(),
                    residual_rmse_c: Some(residual_rmse_c),
                    assumed_rmse_c,
                    max_parameter_correlation: Some(1.0),
                    ua_scale: None,
                    c_scale: None,
                },
                RoomCouplingFitReport {
                    fitted: None,
                    reasons: reasons.clone(),
                    compared_points: residuals.len(),
                    residual_rmse_c: Some(residual_rmse_c),
                    share_only_rmse_c: baseline_rmse_c,
                    max_parameter_correlation: Some(1.0),
                },
                RoomUaCFitReport {
                    fitted: None,
                    reasons: if separate_c { reasons } else { Vec::new() },
                    compared_points: residuals.len(),
                    residual_rmse_c: Some(residual_rmse_c),
                    baseline_rmse_c,
                    max_parameter_correlation: Some(1.0),
                },
            );
        }
    };
    // Residual variance, floored at (0.05 °C)^2: sensor resolution and
    // context error mean a noiseless-looking synthetic fit must not
    // claim absurd precision. Intervals are floored again below.
    let sigma2 = (best_sse / (residuals.len().saturating_sub(p_count).max(1)) as f64).max(0.0025);
    let covariance: Vec<Vec<f64>> = inverse
        .iter()
        .map(|row| row.iter().map(|v| v * sigma2).collect())
        .collect();
    let se_of = |indices: &[usize], signs: &[f64]| -> f64 {
        let mut var = 0.0;
        for (a, &i) in indices.iter().enumerate() {
            for (b, &j) in indices.iter().enumerate() {
                var += signs[a] * signs[b] * covariance[i][j];
            }
        }
        var.max(0.0).sqrt()
    };
    let max_parameter_correlation = (0..p_count)
        .flat_map(|i| (0..p_count).map(move |j| (i, j)))
        .filter(|(i, j)| i != j && covariance[*i][*i] > 0.0 && covariance[*j][*j] > 0.0)
        .map(|(i, j)| (covariance[i][j] / (covariance[i][i] * covariance[j][j]).sqrt()).abs())
        .fold(0.0f64, f64::max);

    let (house, c_shares, radiator, gains) = unpack(&params);
    let ua_scale = params[scale_idx];
    let c_scale = params[scale_idx + 1];
    let ua_scale_se = se_of(&[scale_idx], &[1.0]);
    let c_scale_se = se_of(&[scale_idx + 1], &[1.0]);
    let house_se: Vec<f64> = (0..n)
        .map(|i| {
            if i < n - 1 {
                se_of(&[i], &[1.0])
            } else {
                se_of(&(0..n - 1).collect::<Vec<_>>(), &vec![-1.0; n - 1])
            }
        })
        .collect();
    let c_se: Vec<f64> = if separate_c {
        (0..n)
            .map(|i| {
                if i < n - 1 {
                    se_of(&[c_start + i], &[1.0])
                } else {
                    se_of(
                        &(c_start..c_start + n - 1).collect::<Vec<_>>(),
                        &vec![-1.0; n - 1],
                    )
                }
            })
            .collect()
    } else {
        vec![0.0; n]
    };
    let c_max_correlation = if separate_c {
        (c_start..c_start + n - 1)
            .flat_map(|i| (0..p_count).map(move |j| (i, j)))
            .filter(|(i, j)| {
                i != j && covariance[*i][*i] > 0.0 && covariance[*j][*j] > 0.0
            })
            .map(|(i, j)| {
                (covariance[i][j] / (covariance[i][i] * covariance[j][j]).sqrt()).abs()
            })
            .fold(0.0f64, f64::max)
    } else {
        0.0
    };
    let radiator_se: Vec<f64> = (0..n)
        .map(|i| {
            if i < n - 1 {
                se_of(&[radiator_start + i], &[1.0])
            } else {
                se_of(
                    &(radiator_start..radiator_start + n - 1).collect::<Vec<_>>(),
                    &vec![-1.0; n - 1],
                )
            }
        })
        .collect();
    let gain_se: Vec<f64> = (0..n)
        .map(|i| se_of(&[gain_start + i], &[1.0]) * 100.0)
        .collect();
    let fitted_couplings: Vec<f64> = (0..freed_couplings.len())
        .map(|k| params[coupling_start + k] * 10.0)
        .collect();
    let coupling_se: Vec<f64> = (0..freed_couplings.len())
        .map(|k| se_of(&[coupling_start + k], &[1.0]) * 10.0)
        .collect();
    let coupling_max_correlation = (coupling_start..p_count)
        .flat_map(|i| (0..p_count).map(move |j| (i, j)))
        .filter(|(i, j)| i != j && covariance[*i][*i] > 0.0 && covariance[*j][*j] > 0.0)
        .map(|(i, j)| (covariance[i][j] / (covariance[i][i] * covariance[j][j]).sqrt()).abs())
        .fold(0.0f64, f64::max);

    // ---- Post-fit gates: precision actually achieved, plausibility,
    // and the fit must not simulate worse than the assumption.
    let mut post_reasons: Vec<String> = Vec::new();
    if ua_scale_se > 0.05 || c_scale_se > 0.05 {
        post_reasons.push(format!(
            "whole-house totals and room shares cannot be separated in this series (totals scale only pinned to about ±{:.0}%; need ±5% or better)",
            ua_scale_se.max(c_scale_se) * 100.0
        ));
    }
    if !(0.65..=1.45).contains(&ua_scale) || !(0.65..=1.45).contains(&c_scale) {
        post_reasons.push(format!(
            "the fit wants whole-house totals scaled by {ua_scale:.2}× (heat loss) / {c_scale:.2}× (thermal mass), at the edge of the allowed range — the whole-house model is too far off for room shares to mean anything; refit it from meter data first"
        ));
    }
    for i in 0..n {
        if house_se[i] > 0.02 || radiator_se[i] > 0.02 {
            post_reasons.push(format!(
                "{} shares are only pinned to about ±{:.0} percentage points (standard error; need ±2 or better) — house share, radiator share and gains trade off too strongly in this series to separate",
                model.rooms[i].name,
                house_se[i].max(radiator_se[i]) * 100.0
            ));
        }
        if gain_se[i] > 60.0 {
            post_reasons.push(format!(
                "{} gains are only pinned to about ±{:.0} W (standard error; need ±60 W or better)",
                model.rooms[i].name, gain_se[i]
            ));
        }
    }
    for i in 0..n {
        if (house[i] - assumed_house[i]).abs() >= 0.145
            || (radiator[i] - assumed_radiator[i]).abs() >= 0.145
            || (gains[i] - model.rooms[i].internal_gain_w).abs()
                >= MAX_ROOM_GAIN_CORRECTION_W - 10.0
        {
            post_reasons.push(format!(
                "the fit wants to move {} to the edge of the allowed correction (shares ±15 points, gains ±{:.0} W from assumed) — a bigger assumption is likely wrong (whole-house totals, coupling or sensor position), so the split is not suggested; check those first",
                model.rooms[i].name, MAX_ROOM_GAIN_CORRECTION_W
            ));
        }
    }
    if max_parameter_correlation > 0.9998 {
        post_reasons.push(format!(
            "fitted parameters are almost perfectly correlated ({max_parameter_correlation:.4}) — the series cannot separate them"
        ));
    }
    if residual_rmse_c > 0.75 {
        post_reasons.push(format!(
            "even the best joint fit leaves {residual_rmse_c:.2} °C RMSE — the rooms do not follow this model closely enough (sensor placement, coupling or varying gains) for shares to mean anything"
        ));
    }
    if let Some(assumed) = assumed_rmse_c {
        if residual_rmse_c > assumed + 0.02 {
            post_reasons.push(format!(
                "the joint fit simulates worse ({residual_rmse_c:.2} °C RMSE) than the assumed split ({assumed:.2} °C), so it is not suggested"
            ));
        }
    }
    // ---- Slice-14 coupling post-fit gates, on top of the above.
    let mut coupling_reasons: Vec<String> = Vec::new();
    if fit_couplings && freed_couplings.is_empty() {
        // Separate_c mode with unexcited pairs (or no couplings):
        // coupling was held assumed, and says so.
        coupling_reasons = if held_coupling_reasons.is_empty() {
            vec![
                "the assumed model has no internal-wall couplings to fit (add coupling values on the dashboard first — fitted values are bounded around the assumed ones)"
                    .to_string(),
            ]
        } else {
            held_coupling_reasons.clone()
        };
    }
    if fit_couplings && !freed_couplings.is_empty() {
        if let Some(reason) = &dispersion_reason {
            coupling_reasons.push(reason.clone());
        }
        for (k, ci) in freed_couplings.iter().enumerate() {
            let coupling = &model.couplings[*ci];
            let pair = format!(
                "{}–{}",
                model.rooms[coupling.a].name, model.rooms[coupling.b].name
            );
            if coupling_se[k] > 12.0 {
                coupling_reasons.push(format!(
                    "{pair} coupling is only pinned to about ±{:.0} W/K (standard error; need ±12 W/K or better) — coupling, radiator share and gains trade off too strongly in this series to separate",
                    coupling_se[k]
                ));
            }
            let (lo, hi, delta) = coupling_bounds[k];
            let edge = (0.05 * delta).max(2.0);
            let at_lower =
                coupling.conductance_w_per_k - delta >= 0.0 && fitted_couplings[k] - lo <= edge;
            let at_upper = coupling.conductance_w_per_k + delta <= MAX_ROOM_COUPLING_W_PER_K
                && hi - fitted_couplings[k] <= edge;
            if at_lower || at_upper {
                coupling_reasons.push(format!(
                    "the fit wants to move {pair} coupling to the edge of the allowed correction ({lo:.0}–{hi:.0} W/K around the assumed {:.0} W/K) — a bigger assumption is likely wrong (shares, gains or sensor position), so the coupling is not suggested; check those first",
                    coupling.conductance_w_per_k
                ));
            }
        }
        if coupling_max_correlation > 0.999 {
            coupling_reasons.push(format!(
                "coupling parameters are almost perfectly correlated with shares/gains ({coupling_max_correlation:.4}) — the series cannot separate them"
            ));
        }
        let largest_move = freed_couplings
            .iter()
            .enumerate()
            .map(|(k, ci)| (fitted_couplings[k] - model.couplings[*ci].conductance_w_per_k).abs())
            .fold(0.0f64, f64::max);
        if largest_move < 10.0 {
            coupling_reasons.push(format!(
                "fitted couplings stay within {largest_move:.0} W/K of the assumed values — this series gives no material evidence to move them, so they stay assumptions"
            ));
        }
        // Freeing coupling must earn its extra parameters: a
        // material simulated-RMSE improvement over the slice-13 fit
        // that held coupling assumed (or, failing that baseline,
        // over the assumed split itself).
        if let Some(baseline) = baseline_rmse_c.or(assumed_rmse_c) {
            let required = 0.01f64.max(0.05 * baseline);
            if residual_rmse_c > baseline - required {
                coupling_reasons.push(format!(
                    "freeing coupling does not materially improve the simulated fit ({residual_rmse_c:.2} °C RMSE vs {baseline:.2} °C with coupling held assumed; need at least {required:.2} °C better) — the assumed coupling already explains the rooms as well as this series can tell"
                ));
            }
        }
    }
    // ---- Slice-15 separation post-fit gates, on top of the above.
    let mut ua_c_reasons: Vec<String> = Vec::new();
    if separate_c {
        if let Some(reason) = &dispersion_reason {
            ua_c_reasons.push(reason.clone());
        }
        for i in 0..n {
            if c_se[i] > 0.02 {
                ua_c_reasons.push(format!(
                    "{} thermal-mass share is only pinned to about ±{:.0} percentage points (standard error; need ±2 or better) — heat-loss share, thermal-mass share, radiator share and gains trade off too strongly in this series to separate",
                    model.rooms[i].name,
                    c_se[i] * 100.0
                ));
            }
            if (c_shares[i] - assumed_c[i]).abs() >= 0.145 {
                ua_c_reasons.push(format!(
                    "the fit wants to move {} thermal-mass share to the edge of the allowed correction (±15 points from assumed) — a bigger assumption is likely wrong (whole-house totals, coupling or sensor position), so the separation is not suggested; check those first",
                    model.rooms[i].name
                ));
            }
        }
        if c_max_correlation > 0.999 {
            ua_c_reasons.push(format!(
                "thermal-mass parameters are almost perfectly correlated with heat-loss/radiator shares or gains ({c_max_correlation:.4}) — the series cannot separate them"
            ));
        }
        let largest_move = (0..n)
            .map(|i| (c_shares[i] - assumed_c[i]).abs())
            .fold(0.0f64, f64::max);
        let largest_separation = (0..n)
            .map(|i| (c_shares[i] - house[i]).abs())
            .fold(0.0f64, f64::max);
        if largest_move < 0.05 || largest_separation < 0.05 {
            ua_c_reasons.push(format!(
                "fitted thermal-mass shares stay within {:.0} percentage points of the assumed values and within {:.0} points of the heat-loss shares — this series gives no material evidence to separate them, so thermal mass stays following heat-loss share",
                largest_move * 100.0,
                largest_separation * 100.0
            ));
        }
        // Separating thermal mass must earn its extra parameters: a
        // material simulated-RMSE improvement over the best simpler
        // fit that tied it to heat-loss share (or, failing that
        // baseline, over the assumed split itself).
        if let Some(baseline) = baseline_rmse_c.or(assumed_rmse_c) {
            let required = 0.01f64.max(0.05 * baseline);
            if residual_rmse_c > baseline - required {
                ua_c_reasons.push(format!(
                    "separating thermal-mass share does not materially improve the simulated fit ({residual_rmse_c:.2} °C RMSE vs {baseline:.2} °C with thermal mass following heat-loss share; need at least {required:.2} °C better) — the tied split already explains the rooms as well as this series can tell"
                ));
            }
        }
    }
    if !post_reasons.is_empty() {
        let mut all_coupling_reasons = post_reasons.clone();
        all_coupling_reasons.extend(coupling_reasons.clone());
        let mut all_ua_c_reasons = post_reasons.clone();
        all_ua_c_reasons.extend(ua_c_reasons);
        return (
            RoomShareFitReport {
                fitted: None,
                reasons: post_reasons,
                compared_points: residuals.len(),
                residual_rmse_c: Some(residual_rmse_c),
                assumed_rmse_c,
                max_parameter_correlation: Some(max_parameter_correlation),
                ua_scale: Some(ua_scale),
                c_scale: Some(c_scale),
            },
            RoomCouplingFitReport {
                fitted: None,
                reasons: all_coupling_reasons,
                compared_points: residuals.len(),
                residual_rmse_c: Some(residual_rmse_c),
                share_only_rmse_c: baseline_rmse_c,
                max_parameter_correlation: Some(coupling_max_correlation),
            },
            RoomUaCFitReport {
                fitted: None,
                reasons: if separate_c {
                    all_ua_c_reasons
                } else {
                    Vec::new()
                },
                compared_points: residuals.len(),
                residual_rmse_c: Some(residual_rmse_c),
                baseline_rmse_c,
                max_parameter_correlation: Some(c_max_correlation),
            },
        );
    }

    let interval = |value: f64, se: f64, floor: f64, lo: f64, hi: f64| {
        let half = (1.96 * se).max(floor);
        ((value - half).max(lo), (value + half).min(hi))
    };
    let share_report = RoomShareFitReport {
        fitted: Some(
            (0..n)
                .map(|i| RoomShareFitRoom {
                    name: model.rooms[i].name.clone(),
                    assumed_house_share: assumed_house[i],
                    house_share: house[i],
                    house_share_interval: interval(house[i], house_se[i], 0.03, 0.0, 1.0),
                    assumed_radiator_share: assumed_radiator[i],
                    radiator_share: radiator[i],
                    radiator_share_interval: interval(radiator[i], radiator_se[i], 0.03, 0.0, 1.0),
                    assumed_gain_w: model.rooms[i].internal_gain_w,
                    gain_w: gains[i],
                    gain_interval_w: interval(gains[i], gain_se[i], 50.0, -500.0, 2000.0),
                })
                .collect(),
        ),
        reasons: Vec::new(),
        compared_points: residuals.len(),
        residual_rmse_c: Some(residual_rmse_c),
        assumed_rmse_c,
        max_parameter_correlation: Some(max_parameter_correlation),
        ua_scale: Some(ua_scale),
        c_scale: Some(c_scale),
    };
    let coupling_report = if !fit_couplings {
        RoomCouplingFitReport::not_fitted(Vec::new())
    } else if coupling_reasons.is_empty() && !freed_couplings.is_empty() {
        RoomCouplingFitReport {
            fitted: Some(
                freed_couplings
                    .iter()
                    .enumerate()
                    .map(|(k, ci)| {
                        let coupling = &model.couplings[*ci];
                        RoomCouplingFit {
                            a_name: model.rooms[coupling.a].name.clone(),
                            b_name: model.rooms[coupling.b].name.clone(),
                            assumed_w_per_k: coupling.conductance_w_per_k,
                            conductance_w_per_k: fitted_couplings[k],
                            interval_w_per_k: interval(
                                fitted_couplings[k],
                                coupling_se[k],
                                10.0,
                                0.0,
                                MAX_ROOM_COUPLING_W_PER_K,
                            ),
                            temp_diff_rms_c: coupling_diff_rms[*ci],
                        }
                    })
                    .collect(),
            ),
            // Pairs held assumed ride here, named, even on success.
            reasons: held_coupling_reasons,
            compared_points: residuals.len(),
            residual_rmse_c: Some(residual_rmse_c),
            share_only_rmse_c: baseline_rmse_c,
            max_parameter_correlation: Some(coupling_max_correlation),
        }
    } else {
        RoomCouplingFitReport {
            fitted: None,
            reasons: coupling_reasons.clone(),
            compared_points: residuals.len(),
            residual_rmse_c: Some(residual_rmse_c),
            share_only_rmse_c: baseline_rmse_c,
            max_parameter_correlation: Some(coupling_max_correlation),
        }
    };
    let ua_c_report = if !separate_c {
        RoomUaCFitReport::not_fitted(Vec::new())
    } else if ua_c_reasons.is_empty() {
        RoomUaCFitReport {
            fitted: Some(
                (0..n)
                    .map(|i| RoomUaCFitRoom {
                        name: model.rooms[i].name.clone(),
                        assumed_ua_share: assumed_house[i],
                        ua_share: house[i],
                        ua_share_interval: interval(house[i], house_se[i], 0.03, 0.0, 1.0),
                        assumed_c_share: assumed_c[i],
                        c_share: c_shares[i],
                        c_share_interval: interval(c_shares[i], c_se[i], 0.03, 0.0, 1.0),
                        time_constant_hours: (c_total * c_scale * c_shares[i])
                            / (ua_total * ua_scale * house[i])
                            / 3600.0,
                        assumed_time_constant_hours: (c_total * assumed_c[i])
                            / (ua_total * assumed_house[i])
                            / 3600.0,
                    })
                    .collect(),
            ),
            // Coupling held assumed in this fit rides here, named,
            // even on success.
            reasons: if fit_couplings && freed_couplings.is_empty() {
                vec![format!(
                    "internal-wall coupling was held at the assumed values in this fit: {}",
                    coupling_reasons.join("; ")
                )]
            } else {
                Vec::new()
            },
            compared_points: residuals.len(),
            residual_rmse_c: Some(residual_rmse_c),
            baseline_rmse_c,
            max_parameter_correlation: Some(c_max_correlation),
        }
    } else {
        RoomUaCFitReport {
            fitted: None,
            reasons: ua_c_reasons,
            compared_points: residuals.len(),
            residual_rmse_c: Some(residual_rmse_c),
            baseline_rmse_c,
            max_parameter_correlation: Some(c_max_correlation),
        }
    };
    (share_report, coupling_report, ua_c_report)
}

/// Assess a per-room import against the assumed multi-room model:
/// coverage, residuals, and — only where the gates are met — a
/// bounded equivalent-gain correction per room with an approximate
/// interval. `assumed_heating_w` is the total heating output taken
/// for context rows that say only `heating_on` (the heating system's
/// typical output); rows with `heating_w` use it directly. Advisory
/// only: nothing is applied, saved or switched.
pub fn assess_room_series(
    import: &RoomSeriesImport,
    model: &MultiRoomModel,
    assumed_heating_w: f64,
) -> RoomSeriesReport {
    let mut notes = Vec::new();
    let usable_context: Vec<(i64, f64, f64)> = import
        .context
        .iter()
        .filter_map(|c| {
            let t_out = c.t_out_c?;
            let heating_w = match (c.heating_w, c.heating_on) {
                (Some(w), _) => w,
                (None, Some(true)) => assumed_heating_w.max(0.0),
                (None, Some(false)) => 0.0,
                (None, None) => return None,
            };
            Some((c.epoch_minutes, t_out, heating_w))
        })
        .collect();
    let context_span_days = match (usable_context.first(), usable_context.last()) {
        (Some(f), Some(l)) => (l.0 - f.0) as f64 / 1440.0,
        _ => 0.0,
    };
    if usable_context.is_empty() {
        notes.push(
            "No usable outside/heating context (t_out_c plus heating_w or heating_on), so predictions cannot be compared and no correction is fitted — coverage only. Assumed room splits remain assumptions."
                .to_string(),
        );
    } else if import
        .context
        .iter()
        .any(|c| c.heating_w.is_none() && c.heating_on == Some(true))
    {
        notes.push(format!(
            "Context rows saying only heating_on were taken as {assumed_heating_w:.0} W total heating output (the heating system's typical output) — heating_w in the export would be better evidence."
        ));
    }

    // Match series to model rooms by normalised name (first match
    // wins; a second series matching the same room is reported).
    let model_keys: Vec<String> = model
        .rooms
        .iter()
        .map(|r| norm_room_name(&r.name))
        .collect();
    let mut matched_idx: Vec<Option<usize>> = Vec::new();
    let mut claimed = vec![false; model.rooms.len()];
    for s in &import.series {
        let key = norm_room_name(&s.room);
        let idx = model_keys
            .iter()
            .position(|k| *k == key)
            .filter(|i| !claimed[*i]);
        if let Some(i) = idx {
            claimed[i] = true;
        }
        matched_idx.push(idx);
    }
    let mut slots_by_model_room: Vec<Option<std::collections::BTreeMap<i64, f64>>> =
        vec![None; model.rooms.len()];
    for (s, idx) in import.series.iter().zip(&matched_idx) {
        if let Some(i) = idx {
            slots_by_model_room[*i] = Some(half_hour_slots(&s.points));
        }
    }

    let (residuals, compared_context) =
        room_residuals(model, &slots_by_model_room, &usable_context);
    let t_out_range = if compared_context.is_empty() {
        0.0
    } else {
        let lo = compared_context
            .iter()
            .map(|c| c.0)
            .fold(f64::INFINITY, f64::min);
        let hi = compared_context
            .iter()
            .map(|c| c.0)
            .fold(f64::NEG_INFINITY, f64::max);
        hi - lo
    };
    let heating_on_fraction = if compared_context.is_empty() {
        0.0
    } else {
        compared_context.iter().filter(|c| c.1 > 100.0).count() as f64
            / compared_context.len() as f64
    };

    // Gates first, so the correction search only runs where earned.
    let coverages = import.coverage();
    let mut assessments: Vec<RoomFitAssessment> = Vec::new();
    let mut fittable: Vec<bool> = vec![false; model.rooms.len()];
    for (s, (coverage, idx)) in import
        .series
        .iter()
        .zip(coverages.into_iter().zip(&matched_idx))
    {
        let mut reasons = Vec::new();
        let (compared_points, bias_c, rmse_c) = match idx {
            Some(i) => {
                let r = &residuals[*i];
                let (bias, rmse) = match bias_rmse(r) {
                    Some((b, rm)) if r.len() >= 10 => (Some(b), Some(rm)),
                    _ => (None, None),
                };
                (r.len(), bias, rmse)
            }
            None => (0, None, None),
        };
        match idx {
            None => reasons.push(format!(
                "'{}' does not match a room in the assumed split ({})",
                s.room,
                model
                    .rooms
                    .iter()
                    .map(|r| r.name.clone())
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
            Some(i) => {
                if coverage.span_days < 7.0 {
                    reasons.push(format!(
                        "series spans {:.1} days (need at least 7)",
                        coverage.span_days
                    ));
                }
                if coverage.points < 100 {
                    reasons.push(format!("{} readings (need at least 100)", coverage.points));
                }
                match coverage.median_cadence_minutes {
                    Some(m) if m <= 120.0 => {}
                    Some(m) => reasons.push(format!(
                        "median cadence {:.1} h is too sparse (need 2 h or better)",
                        m / 60.0
                    )),
                    None => reasons.push("too few readings to tell the cadence".to_string()),
                }
                if coverage.coverage_pct < 50.0 {
                    reasons.push(format!(
                        "coverage {:.0}% of expected readings (need at least 50%; gaps are not interpolated)",
                        coverage.coverage_pct
                    ));
                }
                if coverage.half_hour_coverage_pct < 20.0 {
                    reasons.push(format!(
                        "only {:.0}% of half-hours have a reading (need at least 20%)",
                        coverage.half_hour_coverage_pct
                    ));
                }
                if usable_context.is_empty() {
                    reasons.push("no outside/heating context to predict from".to_string());
                } else {
                    if compared_points < 100 {
                        reasons.push(format!(
                            "{compared_points} compared half-hours (need at least 100; context must overlap the readings)"
                        ));
                    }
                    let observed_slots = slots_by_model_room[*i]
                        .as_ref()
                        .map(|s| s.len())
                        .unwrap_or(0);
                    if observed_slots > 0 && (compared_points as f64) < 0.5 * observed_slots as f64
                    {
                        reasons.push(format!(
                            "context covers only {compared_points} of {observed_slots} observed half-hours (need at least half)"
                        ));
                    }
                    if t_out_range < 3.0 {
                        reasons.push(format!(
                            "outside temperature varied only {t_out_range:.1} °C over the compared period (need at least 3 °C to separate gains from heat loss)"
                        ));
                    }
                    if !(0.05..=0.95).contains(&heating_on_fraction) {
                        reasons.push(
                            "heating was effectively always on or always off over the compared period, so a gain correction cannot be separated from the heating itself"
                                .to_string(),
                        );
                    }
                }
                if reasons.is_empty() {
                    fittable[*i] = true;
                }
            }
        }
        assessments.push(RoomFitAssessment {
            room: s.room.clone(),
            matched_room: idx.map(|i| model.rooms[i].name.clone()),
            coverage,
            compared_points,
            bias_c,
            rmse_c,
            correction_w: None,
            correction_interval_w: None,
            corrected_bias_c: None,
            corrected_rmse_c: None,
            correction_at_bound: false,
            reasons,
        });
    }

    // Bounded equivalent-gain correction: coordinate search over the
    // fittable rooms (two passes — rooms are coupled, so one room's
    // correction moves its neighbours' residuals), each searched
    // within ±MAX_ROOM_GAIN_CORRECTION_W on that room's own RMSE.
    if fittable.iter().any(|f| *f) {
        let mut corrections = vec![0.0f64; model.rooms.len()];
        let variant = |corrections: &[f64]| {
            let mut m = model.clone();
            for (room, corr) in m.rooms.iter_mut().zip(corrections) {
                room.internal_gain_w += corr;
            }
            m
        };
        let room_rmse = |corrections: &[f64], room: usize| -> f64 {
            let (res, _) =
                room_residuals(&variant(corrections), &slots_by_model_room, &usable_context);
            bias_rmse(&res[room])
                .map(|(_, rmse)| rmse)
                .unwrap_or(f64::INFINITY)
        };
        for _pass in 0..4 {
            let before_pass = corrections.clone();
            for room in 0..model.rooms.len() {
                if !fittable[room] {
                    continue;
                }
                // Coarse grid, then refine around the best.
                let mut best = corrections[room];
                let mut best_rmse = room_rmse(&corrections, room);
                let mut candidate = -MAX_ROOM_GAIN_CORRECTION_W;
                while candidate <= MAX_ROOM_GAIN_CORRECTION_W + 1e-9 {
                    let mut trial = corrections.clone();
                    trial[room] = candidate;
                    let rmse = room_rmse(&trial, room);
                    if rmse < best_rmse {
                        best_rmse = rmse;
                        best = candidate;
                    }
                    candidate += 25.0;
                }
                let mut candidate = (best - 25.0).max(-MAX_ROOM_GAIN_CORRECTION_W);
                let refine_end = (best + 25.0).min(MAX_ROOM_GAIN_CORRECTION_W);
                while candidate <= refine_end + 1e-9 {
                    let mut trial = corrections.clone();
                    trial[room] = candidate;
                    let rmse = room_rmse(&trial, room);
                    if rmse < best_rmse {
                        best_rmse = rmse;
                        best = candidate;
                    }
                    candidate += 5.0;
                }
                corrections[room] = best;
            }
            if corrections
                .iter()
                .zip(&before_pass)
                .all(|(a, b)| (a - b).abs() < 5.0)
            {
                break;
            }
        }
        let (corrected_residuals, _) = room_residuals(
            &variant(&corrections),
            &slots_by_model_room,
            &usable_context,
        );
        for (assessment, idx) in assessments.iter_mut().zip(&matched_idx) {
            let Some(i) = idx else { continue };
            if !fittable[*i] {
                continue;
            }
            let corr = corrections[*i];
            // Approximate profile interval: corrections whose SSE is
            // within a chi-square(1) 95% step of the best, floored at
            // ±25 W because model/context error is not in the SSE.
            let n = corrected_residuals[*i].len() as f64;
            let best_sse: f64 = corrected_residuals[*i].iter().map(|r| r * r).sum();
            let threshold = best_sse * (1.0 + 3.84 / (n - 1.0).max(1.0));
            let sse_at = |probe: f64| -> f64 {
                let mut trial = corrections.clone();
                trial[*i] = probe;
                let (res, _) =
                    room_residuals(&variant(&trial), &slots_by_model_room, &usable_context);
                res[*i].iter().map(|r| r * r).sum()
            };
            let (mut lo, mut hi) = (corr, corr);
            let mut probe = corr - 10.0;
            while probe >= -MAX_ROOM_GAIN_CORRECTION_W && sse_at(probe) <= threshold {
                lo = probe;
                probe -= 10.0;
            }
            let mut probe = corr + 10.0;
            while probe <= MAX_ROOM_GAIN_CORRECTION_W && sse_at(probe) <= threshold {
                hi = probe;
                probe += 10.0;
            }
            lo = (lo.min(corr - 25.0)).max(-MAX_ROOM_GAIN_CORRECTION_W);
            hi = (hi.max(corr + 25.0)).min(MAX_ROOM_GAIN_CORRECTION_W);
            let (cbias, crmse) =
                bias_rmse(&corrected_residuals[*i]).unwrap_or((f64::NAN, f64::NAN));
            assessment.correction_w = Some(corr);
            assessment.correction_interval_w = Some((lo, hi));
            assessment.corrected_bias_c = Some(cbias);
            assessment.corrected_rmse_c = Some(crmse);
            assessment.correction_at_bound = corr.abs() >= MAX_ROOM_GAIN_CORRECTION_W - 5.0;
            assessment.reasons.clear();
        }
        notes.push(
            "A fitted correction is an equivalent constant gain: it also absorbs a sensor offset, a radiator-share error or a heat-loss-share error, so it says how much steady heat would explain the room, not which assumption is wrong. The interval is statistical only (model/context error excluded, floored at ±25 W). Corrections are not applied automatically — if one looks plausible, edit that room's internal gains on the dashboard yourself (a correction taking a room below 0 W total cannot be typed in as gains — that points at radiator/heat-loss share or the sensor instead); the whole-house model remains the default for advice and alerts."
                .to_string(),
        );
    } else if !usable_context.is_empty() {
        notes.push(
            "No room met the fitting gates, so no correction is suggested; the assumed splits remain assumptions, not measurements. The whole-house model remains the default for advice and alerts."
                .to_string(),
        );
    }
    notes.push(
        "Comparison method: assumed model simulated over the export's outside/heating context in half-hour slots (readings averaged into their slot, gaps never interpolated, first 6 h of each continuous context segment excluded). Advisory only; nothing is switched."
            .to_string(),
    );

    // Slice 13: joint share fit on top of the same evidence, coupling
    // held assumed. Slice 14 then re-runs the same joint fit with
    // coupling conductances freed where the rooms differed enough;
    // the coupling values (and the shares/gains fitted alongside
    // them) are only used when every coupling gate passes, otherwise
    // the slice-13 result stands and the coupling refusal reasons
    // ride in the report, never as a silently missing section.
    // Slice 15 re-runs it once more with thermal-mass shares freed
    // from heat-loss shares (coupling freed alongside only where
    // every pair earned it); the separated values are only used
    // when every separation gate passes, otherwise the best simpler
    // earned fit stands and the refusal reasons ride in the report.
    let (share_only_fit, _, _) = fit_room_joint(
        model,
        &slots_by_model_room,
        &usable_context,
        &fittable,
        &residuals,
        context_span_days,
        t_out_range,
        false,
        false,
        None,
    );
    let (share_fit, coupling_fit) = if model.couplings.is_empty() {
        (
            share_only_fit,
            RoomCouplingFitReport::not_fitted(vec![
                "the assumed model has no internal-wall couplings to fit (add coupling values on the dashboard first — fitted values are bounded around the assumed ones)"
                    .to_string(),
            ]),
        )
    } else if share_only_fit.is_fitted()
        && share_only_fit.residual_rmse_c.unwrap_or(f64::INFINITY) <= 0.06
    {
        // Already explained to near the sensor-noise floor with
        // coupling assumed: freeing it cannot materially improve the
        // fit, which is itself a coupling gate, so say so without
        // running a second joint fit that could only refuse.
        let rmse = share_only_fit.residual_rmse_c.unwrap_or(f64::NAN);
        (
            share_only_fit,
            RoomCouplingFitReport {
                fitted: None,
                reasons: vec![format!(
                    "the share/gain fit with coupling held assumed already simulates to {rmse:.2} °C RMSE, so freeing coupling cannot materially improve it — this series gives no evidence to move coupling from the assumed values"
                )],
                compared_points: 0,
                residual_rmse_c: None,
                share_only_rmse_c: Some(rmse),
                max_parameter_correlation: None,
            },
        )
    } else {
        let (joint_share_fit, coupling_fit, _) = fit_room_joint(
            model,
            &slots_by_model_room,
            &usable_context,
            &fittable,
            &residuals,
            context_span_days,
            t_out_range,
            true,
            false,
            share_only_fit.residual_rmse_c,
        );
        if coupling_fit.is_fitted() {
            (joint_share_fit, coupling_fit)
        } else {
            (share_only_fit, coupling_fit)
        }
    };
    // Slice 15: separation attempt, unless the best simpler earned
    // fit already explains the rooms to near the sensor-noise floor
    // (freeing thermal mass then cannot materially improve it, which
    // is itself a separation gate — say so without another joint
    // fit that could only refuse).
    let best_simpler_rmse = if coupling_fit.is_fitted() {
        coupling_fit.residual_rmse_c
    } else {
        share_fit.residual_rmse_c
    };
    let (share_fit, coupling_fit, ua_c_fit) =
        if best_simpler_rmse.is_some_and(|rmse| rmse <= 0.06)
            && (share_fit.is_fitted() || coupling_fit.is_fitted())
        {
            let rmse = best_simpler_rmse.unwrap_or(f64::NAN);
            (
                share_fit,
                coupling_fit,
                RoomUaCFitReport {
                    fitted: None,
                    reasons: vec![format!(
                        "the simpler fit with thermal mass following heat-loss share already simulates to {rmse:.2} °C RMSE, so separating them cannot materially improve it — this series gives no evidence to move thermal-mass shares from the heat-loss shares"
                    )],
                    compared_points: 0,
                    residual_rmse_c: None,
                    baseline_rmse_c: Some(rmse),
                    max_parameter_correlation: None,
                },
            )
        } else {
            // Coupling held fixed in the separation fit (freeing it
            // alongside thermal mass is not identifiable — see
            // `fit_room_joint`): at the slice-14 fitted values where
            // those were earned, else at the assumed values.
            let mut ua_c_model = model.clone();
            if let Some(pairs) = &coupling_fit.fitted {
                for coupling in &mut ua_c_model.couplings {
                    if let Some(pair) = pairs.iter().find(|pair| {
                        pair.a_name == model.rooms[coupling.a].name
                            && pair.b_name == model.rooms[coupling.b].name
                    }) {
                        coupling.conductance_w_per_k = pair.conductance_w_per_k;
                    }
                }
            }
            let coupling_was_fitted = coupling_fit.is_fitted();
            let (joint_share_fit, _joint_coupling_fit, mut ua_c_fit) = fit_room_joint(
                &ua_c_model,
                &slots_by_model_room,
                &usable_context,
                &fittable,
                &residuals,
                context_span_days,
                t_out_range,
                false,
                true,
                best_simpler_rmse,
            );
            if ua_c_fit.is_fitted() {
                ua_c_fit.reasons.push(if coupling_was_fitted {
                    "internal-wall coupling was held at the values fitted in the coupling fit above during this fit — re-check coupling after typing the separated shares in"
                        .to_string()
                } else {
                    "internal-wall coupling was held at the assumed values during this fit"
                        .to_string()
                });
                // Separated values earned: shares/gains from this
                // same joint fit; the coupling report stands as it
                // was (fitted earlier or assumed), to be re-checked
                // after the separated shares are typed in.
                (joint_share_fit, coupling_fit, ua_c_fit)
            } else {
                (share_fit, coupling_fit, ua_c_fit)
            }
        };
    if share_fit.is_fitted() {
        notes.push(if ua_c_fit.is_fitted() {
            "Share/thermal-mass-fit intervals are statistical only (Jacobian covariance at the fit, floored at ±3 percentage points / ±50 W; sensor offset and whole-house error are not in them). Whole-house totals were allowed to scale in the fit and are reported as a diagnostic only — on a prior-only model that scale mostly says the prior was off. Heat-loss shares, thermal-mass shares, radiator shares and gains were fitted together, so type them in together or not at all."
                .to_string()
        } else if coupling_fit.is_fitted() {
            "Share/coupling-fit intervals are statistical only (Jacobian covariance at the fit, floored at ±3 percentage points / ±50 W / ±10 W/K; sensor offset and whole-house error are not in them). Whole-house totals were allowed to scale in the fit and are reported as a diagnostic only — on a prior-only model that scale mostly says the prior was off. Shares, gains and coupling were fitted together, so type them in together or not at all."
                .to_string()
        } else {
            "Share-fit intervals are statistical only (Jacobian covariance at the fit, floored at ±3 percentage points / ±50 W; sensor offset, coupling error and whole-house error are not in them). Whole-house totals were allowed to scale in the fit and are reported as a diagnostic only — on a prior-only model that scale mostly says the prior was off. Internal-wall coupling was held at the assumed values in this fit."
                .to_string()
        });
    }

    RoomSeriesReport {
        rooms: assessments,
        share_fit,
        coupling_fit,
        ua_c_fit,
        context_points: usable_context.len(),
        context_span_days,
        notes,
    }
}

/// The known truth behind the synthetic per-room fixture: equivalent
/// gain corrections (W) by room, relative to the sample house's
/// assumed gains. Kitchen behaves as if it gains 300 W more than
/// assumed (cooking), Bedroom 1 as if 150 W less; the rest match.
pub fn synthetic_room_series_truth() -> Vec<(String, f64)> {
    vec![
        ("Front room".to_string(), 0.0),
        ("Kitchen".to_string(), 300.0),
        ("Bedroom 1".to_string(), -150.0),
        ("Bedroom 2".to_string(), 0.0),
    ]
}

/// Synthetic per-room export with known truth, half-hourly for
/// `days`: the sample-house split of a UA 210 W/K, C 38 MJ/K house
/// (the `--sample-csv` house), with the truth corrections above
/// applied to the gains, synthetic outside weather, dumb-timer
/// heating holding the front room near comfort, ±0.05 °C sensor
/// noise, and the context columns included — so `--check-rooms` can
/// recover the corrections with no sensors and no private data.
/// Clearly synthetic; not a real house.
pub fn synthetic_room_series_csv(days: usize) -> String {
    let whole = ThermalModel {
        ua_w_per_k: 210.0,
        c_j_per_k: 38.0e6,
    };
    let mut model = MultiRoomModel::sample_house(&whole);
    for (room, corr) in model.rooms.iter_mut().zip(synthetic_room_series_truth()) {
        room.internal_gain_w += corr.1;
    }
    let start = days_from_civil(2026, 1, 5) * 1440;
    let mut temps = vec![16.0f64; model.rooms.len()];
    let mut out = String::from(
        "# BuildingManager synthetic per-room export - not a real house.\n# Known truth: Kitchen gains +300 W vs assumed, Bedroom 1 -150 W.\ntimestamp_utc,room,temp_c,t_out_c,heating_w\n",
    );
    for i in 0..days * 48 {
        let epoch = start + i as i64 * 30;
        let hour = i as f64 * 0.5;
        let (t_out, _, _) = synthetic_weather(hour);
        let local_hour = (epoch.rem_euclid(1440)) as f64 / 60.0;
        let target = if dumb_timer_heating_expected(local_hour) {
            20.5
        } else {
            16.0
        };
        let front = temps[0];
        let heating_w = if front > target + 0.1 {
            0.0
        } else {
            (whole.ua_w_per_k * (target - t_out)
                + whole.c_j_per_k * (target - front).max(0.0) / 3600.0)
                .clamp(0.0, 12_000.0)
        };
        for (r, room) in model.rooms.iter().enumerate() {
            let noise = 0.05 * ((i * 4 + r) as f64 * 7.2331).sin();
            out.push_str(&format!(
                "{},{},{:.2},{:.2},{:.0}\n",
                format_epoch_minutes(epoch),
                room.name,
                temps[r] + noise,
                t_out,
                heating_w
            ));
        }
        temps = model
            .step(&temps, t_out, heating_w, 0.5)
            .expect("synthetic model is valid");
    }
    out
}

/// The known truth behind the slice-13 synthetic share fixture:
/// (room, house share, radiator share, gains W). Deliberately
/// different from the sample-house assumed split (house
/// 34/22/22/22%, radiator 38/18/22/22%, gains 60/120/20/20 W), so a
/// joint fit has something real to recover — and the equivalent-gain
/// correction alone cannot explain it.
pub fn synthetic_room_share_truth() -> Vec<(String, f64, f64, f64)> {
    vec![
        ("Front room".to_string(), 0.28, 0.30, 100.0),
        ("Kitchen".to_string(), 0.30, 0.28, 250.0),
        ("Bedroom 1".to_string(), 0.24, 0.26, 20.0),
        ("Bedroom 2".to_string(), 0.18, 0.16, 80.0),
    ]
}

/// Synthetic per-room export whose truth is a different room split
/// (see `synthetic_room_share_truth`), half-hourly for `days`, on
/// the same UA 210 W/K, C 38 MJ/K whole house and sample couplings.
/// Heating runs in varied 6-hour blocks (off / low / high, with two
/// mostly-off days) rather than thermostat feedback: that variation
/// is what makes radiator share, house share and gains separately
/// identifiable, and the fixture says so — a real series with
/// near-constant heating is refused by the gates instead. ±0.05 °C
/// sensor noise, context columns included. Clearly synthetic.
pub fn synthetic_room_share_series_csv(days: usize) -> String {
    let whole = ThermalModel {
        ua_w_per_k: 210.0,
        c_j_per_k: 38.0e6,
    };
    let truth = synthetic_room_share_truth();
    let shares: Vec<RoomShare> = truth
        .iter()
        .map(|(name, house, radiator, gain)| RoomShare {
            name: name.clone(),
            house_share: *house,
            thermal_mass_share: *house,
            heating_share: *radiator,
            internal_gain_w: *gain,
            setpoint_c: None,
        })
        .collect();
    let model = MultiRoomModel::split_whole_house(&whole, &shares, sample_room_couplings())
        .expect("truth shares sum to 1");
    synthetic_varied_heating_series_csv(
        &model,
        days,
        SyntheticExcitation::Share,
        "# BuildingManager synthetic per-room share export - not a real house.\n# Known truth: house shares 28/30/24/18%, radiator shares 30/28/26/16%, gains 100/250/20/80 W (front/kitchen/bedroom 1/bedroom 2), vs assumed 34/22/22/22%, 38/18/22/22%, 60/120/20/20 W. Heating varied in blocks so shares are identifiable.\ntimestamp_utc,room,temp_c,t_out_c,heating_w\n",
    )
}

/// How a synthetic export excites the house. Each fit needs its own
/// dynamics; steadier series are refused by the gates, as they
/// should be.
#[derive(Debug, Clone, Copy, PartialEq)]
enum SyntheticExcitation {
    /// Slice 13: varied 6-hour heating blocks, two mostly-off days.
    Share,
    /// Slice 14: 72-hour blocks, wide outside swings, rooms driven
    /// apart so coupling carries a separable signal.
    Coupling,
    /// Slice 15: 24-hour heating blocks (hard heating, then off,
    /// then low…) with wide outside swings, so rooms repeatedly warm
    /// up and cool down — the dynamics thermal mass shows in. At
    /// steady state thermal mass is invisible.
    ThermalMass,
}

/// Shared generator for the slice-13/14/15 synthetic exports: varied
/// heating blocks, synthetic outside weather, ±0.05 °C sensor noise,
/// context columns included. The variation is what makes shares,
/// gains, coupling and thermal mass separately identifiable;
/// thermostat feedback would not.
fn synthetic_varied_heating_series_csv(
    model: &MultiRoomModel,
    days: usize,
    excitation: SyntheticExcitation,
    header: &str,
) -> String {
    const LEVELS_W: [f64; 12] = [
        0.0, 6000.0, 2500.0, 9000.0, 0.0, 4000.0, 7500.0, 1500.0, 5500.0, 0.0, 8500.0, 3000.0,
    ];
    let start = days_from_civil(2026, 1, 5) * 1440;
    let mut temps = vec![16.0f64; model.rooms.len()];
    let mut out = String::from(header);
    for i in 0..days * 48 {
        let epoch = start + i as i64 * 30;
        let hour = i as f64 * 0.5;
        // Slice 14 needs richer excitation than slice 13: wider
        // outside swings on a 5-day wave (decorrelated from the
        // heating blocks) and phase-shifting 12-hour heating levels,
        // so room differences rise and decay through the internal
        // walls in distinguishable ways. Without it the gates
        // correctly refuse coupling as inseparable from shares.
        let t_out = if excitation != SyntheticExcitation::Share {
            4.0 + 5.0 * (hour * std::f64::consts::TAU / (24.0 * 5.0)).sin()
                + 2.0 * ((hour - 9.0) * std::f64::consts::TAU / 24.0).sin()
        } else {
            synthetic_weather(hour).0
        };
        let day = i / 48;
        let mut heating_w = match excitation {
            SyntheticExcitation::Share if day == 5 || day == 11 => {
                if i % 48 < 36 {
                    0.0
                } else {
                    7000.0
                }
            }
            SyntheticExcitation::Coupling => {
                // 72-hour blocks: rooms approach each level's steady
                // state (where coupling, UA share and radiator share
                // separate) and then decay through the internal walls
                // when heating stops. 12-hour blocks never get near
                // either regime and coupling stays inseparable.
                const RICH_LEVELS_W: [f64; 10] = [
                    9000.0, 0.0, 3000.0, 6500.0, 1500.0, 8000.0, 0.0, 4500.0, 2500.0, 7000.0,
                ];
                RICH_LEVELS_W[(i / (48 * 3)) % RICH_LEVELS_W.len()]
            }
            SyntheticExcitation::ThermalMass => {
                // 24-hour blocks: a day heating hard, a day off, a
                // day low… Rooms warm and cool through most of
                // their time constant each block, so a heavy room's
                // slower swing separates from a leaky room's bigger
                // steady-state drop.
                const MASS_LEVELS_W: [f64; 10] = [
                    9000.0, 0.0, 3000.0, 6500.0, 0.0, 8000.0, 1500.0, 0.0, 4500.0, 7000.0,
                ];
                MASS_LEVELS_W[(i / 48) % MASS_LEVELS_W.len()]
            }
            SyntheticExcitation::Share => LEVELS_W[(i / 12) % LEVELS_W.len()],
        };
        // Keep the synthetic house in a plausible band.
        if temps[0] > 24.0 {
            heating_w = 0.0;
        }
        if temps[0] < 10.0 {
            heating_w = heating_w.max(6000.0);
        }
        for (r, room) in model.rooms.iter().enumerate() {
            let noise = 0.05 * ((i * 4 + r) as f64 * 7.2331).sin();
            out.push_str(&format!(
                "{},{},{:.2},{:.2},{:.0}\n",
                format_epoch_minutes(epoch),
                room.name,
                temps[r] + noise,
                t_out,
                heating_w
            ));
        }
        temps = model
            .step(&temps, t_out, heating_w, 0.5)
            .expect("synthetic model is valid");
    }
    out
}

/// The same synthetic share export as JSON.
pub fn synthetic_room_share_series_json(days: usize) -> String {
    room_series_csv_to_json(&synthetic_room_share_series_csv(days))
}

/// The known truth behind the slice-14 synthetic coupling fixture:
/// (room a, room b, conductance W/K), deliberately different from
/// assumed (front–kitchen 80, front–bedroom 40/40, kitchen–bedroom
/// 20/20, bedroom–bedroom 30 W/K). The fixture's shares/gains also
/// differ from assumed (see `synthetic_room_coupling_series_csv`):
/// with the assumed split the rooms sit too close in temperature
/// for coupling to be separable from shares/gains at all — which
/// the gates correctly refuse — so an identifiable fixture needs
/// rooms driven apart, as a cold spare bedroom and a warm kitchen
/// do in a real house.
pub fn synthetic_room_coupling_truth() -> Vec<(String, String, f64)> {
    vec![
        ("Front room".to_string(), "Kitchen".to_string(), 10.0),
        ("Front room".to_string(), "Bedroom 1".to_string(), 65.0),
        ("Front room".to_string(), "Bedroom 2".to_string(), 5.0),
        ("Kitchen".to_string(), "Bedroom 1".to_string(), 55.0),
        ("Kitchen".to_string(), "Bedroom 2".to_string(), 40.0),
        ("Bedroom 1".to_string(), "Bedroom 2".to_string(), 5.0),
    ]
}

/// Synthetic per-room export whose truth is different internal-wall
/// coupling (see `synthetic_room_coupling_truth`), half-hourly for
/// `days`, on the same UA 210 W/K, C 38 MJ/K whole house. The
/// truth split drives rooms apart (warm front room, cold bedrooms)
/// and heating runs in 72-hour blocks with wide outside swings:
/// rooms approach each level's steady state, then decay through
/// the internal walls when heating stops. That rich excitation
/// over about four weeks is what makes coupling separately
/// identifiable from shares and gains — shorter or steadier series
/// are refused by the gates, as a real series whose rooms stay at
/// near-equal temperatures is. Clearly synthetic.
pub fn synthetic_room_coupling_series_csv(days: usize) -> String {
    let whole = ThermalModel {
        ua_w_per_k: 210.0,
        c_j_per_k: 38.0e6,
    };
    // Truth split: warm front room/kitchen, cold Bedroom 2 (small
    // radiator share), so room temperatures differ by enough, and
    // vary enough with the heating blocks, for coupling to carry a
    // separable signal. All within the fit's correction bounds of
    // the assumed split (house 34/22/22/22%, radiator 38/18/22/22%,
    // gains 60/120/20/20 W).
    let shares = vec![
        RoomShare {
            name: "Front room".to_string(),
            house_share: 0.32,
            thermal_mass_share: 0.32,
            heating_share: 0.48,
            internal_gain_w: 150.0,
            setpoint_c: None,
        },
        RoomShare {
            name: "Kitchen".to_string(),
            house_share: 0.24,
            thermal_mass_share: 0.24,
            heating_share: 0.18,
            internal_gain_w: 150.0,
            setpoint_c: None,
        },
        RoomShare {
            name: "Bedroom 1".to_string(),
            house_share: 0.23,
            thermal_mass_share: 0.23,
            heating_share: 0.18,
            internal_gain_w: 0.0,
            setpoint_c: None,
        },
        RoomShare {
            name: "Bedroom 2".to_string(),
            house_share: 0.21,
            thermal_mass_share: 0.21,
            heating_share: 0.16,
            internal_gain_w: 0.0,
            setpoint_c: None,
        },
    ];
    let mut model = MultiRoomModel::split_whole_house(&whole, &shares, sample_room_couplings())
        .expect("truth shares sum to 1");
    for (coupling, (_, _, truth)) in model
        .couplings
        .iter_mut()
        .zip(synthetic_room_coupling_truth())
    {
        coupling.conductance_w_per_k = truth;
    }
    synthetic_varied_heating_series_csv(
        &model,
        days,
        SyntheticExcitation::Coupling,
        "# BuildingManager synthetic per-room coupling export - not a real house.\n# Known truth: coupling front-kitchen 10, front-bedroom 1 65, front-bedroom 2 5, kitchen-bedroom 1 55, kitchen-bedroom 2 40, bedroom 1-bedroom 2 5 W/K, vs assumed 80/40/40/20/20/30 W/K; house shares 32/24/23/21%, radiator shares 48/18/18/16%, gains 150/150/0/0 W vs assumed 34/22/22/22%, 38/18/22/22%, 60/120/20/20 W. Heating varied in blocks and rooms driven apart so coupling is identifiable.\ntimestamp_utc,room,temp_c,t_out_c,heating_w\n",
    )
}

/// The same synthetic coupling export as JSON.
pub fn synthetic_room_coupling_series_json(days: usize) -> String {
    room_series_csv_to_json(&synthetic_room_coupling_series_csv(days))
}

/// The known truth behind the slice-15 synthetic thermal-mass
/// fixture: (room, heat-loss share, thermal-mass share). Heat-loss
/// shares are the assumed ones (34/22/22/22%); thermal mass is not:
/// the kitchen is heavy (stone floor/walls — 34% of the house's
/// thermal mass on 22% of its heat loss, so it warms and cools
/// slowly) and the front room is light (22% of the mass on 34% of
/// the heat loss, so it swings fast). Radiator shares, gains and
/// coupling are the assumed ones, so only the separation explains
/// the dynamics — a tied house-share fit cannot.
pub fn synthetic_room_ua_c_truth() -> Vec<(String, f64, f64)> {
    vec![
        ("Front room".to_string(), 0.34, 0.22),
        ("Kitchen".to_string(), 0.22, 0.34),
        ("Bedroom 1".to_string(), 0.22, 0.26),
        ("Bedroom 2".to_string(), 0.22, 0.18),
    ]
}

/// Synthetic per-room export whose truth separates thermal-mass
/// share from heat-loss share (see `synthetic_room_ua_c_truth`),
/// half-hourly for `days`, on the same UA 210 W/K, C 38 MJ/K whole
/// house with assumed radiator shares, gains and coupling. Heating
/// runs in 24-hour blocks (hard, off, low…) with wide outside
/// swings, so rooms repeatedly warm up and cool down: that dynamic
/// evidence over about four weeks is what makes thermal mass
/// separately identifiable from heat loss — shorter or steadier
/// series are refused by the gates, as a real series under steady
/// thermostat heating is. Clearly synthetic.
pub fn synthetic_room_ua_c_series_csv(days: usize) -> String {
    let whole = ThermalModel {
        ua_w_per_k: 210.0,
        c_j_per_k: 38.0e6,
    };
    let assumed = sample_room_shares();
    let shares: Vec<RoomShare> = synthetic_room_ua_c_truth()
        .iter()
        .zip(&assumed)
        .map(|((name, ua, c), assumed)| RoomShare {
            name: name.clone(),
            house_share: *ua,
            thermal_mass_share: *c,
            heating_share: assumed.heating_share,
            internal_gain_w: assumed.internal_gain_w,
            setpoint_c: None,
        })
        .collect();
    let model = MultiRoomModel::split_whole_house(&whole, &shares, sample_room_couplings())
        .expect("truth shares sum to 1");
    synthetic_varied_heating_series_csv(
        &model,
        days,
        SyntheticExcitation::ThermalMass,
        "# BuildingManager synthetic per-room thermal-mass export - not a real house.\n# Known truth: heat-loss shares 34/22/22/22%, thermal-mass shares 22/34/26/18% (front/kitchen/bedroom 1/bedroom 2), vs assumed thermal mass following heat loss 34/22/22/22%; radiator shares, gains and coupling as assumed. Heating in 24-hour blocks so warm-up/cool-down dynamics separate thermal mass from heat loss.\ntimestamp_utc,room,temp_c,t_out_c,heating_w\n",
    )
}

/// The same synthetic thermal-mass export as JSON.
pub fn synthetic_room_ua_c_series_json(days: usize) -> String {
    room_series_csv_to_json(&synthetic_room_ua_c_series_csv(days))
}

/// The same synthetic per-room export as JSON.
pub fn synthetic_room_series_json(days: usize) -> String {
    room_series_csv_to_json(&synthetic_room_series_csv(days))
}

fn room_series_csv_to_json(csv: &str) -> String {
    let csv = csv.to_string();
    let import = parse_room_series_csv(&csv).expect("synthetic CSV parses");
    let context: std::collections::HashMap<i64, &RoomContextPoint> = import
        .context
        .iter()
        .map(|c| (c.epoch_minutes, c))
        .collect();
    let mut rows: Vec<(i64, String, f64)> = Vec::new();
    for s in &import.series {
        for (epoch, temp) in &s.points {
            rows.push((*epoch, s.room.clone(), *temp));
        }
    }
    rows.sort_by_key(|r| r.0);
    let mut out = String::from(
        "{\"source\":\"BuildingManager synthetic per-room export - not a real house\",\"observations\":[",
    );
    for (i, (epoch, room, temp)) in rows.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        let ctx = context[epoch];
        out.push_str(&format!(
            "{{\"timestamp_utc\":\"{}\",\"room\":\"{}\",\"temp_c\":{:.2},\"t_out_c\":{:.2},\"heating_w\":{:.0}}}",
            format_epoch_minutes(*epoch),
            room,
            temp,
            ctx.t_out_c.unwrap_or(0.0),
            ctx.heating_w.unwrap_or(0.0)
        ));
    }
    out.push_str("]}\n");
    out
}

// ---------------------------------------------------------------- learning
//
// Slice 3: the learning loop. Import half-hourly smart-meter data in the
// Bright/Glowmarkt merged-export shape proven in the retired Python
// prototype (`timestamp_utc,gas_kwh_30m,elec_kwh_30m,t_out_c`, optional
// `t_in_c`), fit UA/C with a profile-likelihood-style interval, and feed
// the fitted model + honest uncertainty into the advisory outlook.
// Blank gas means "not reported yet", never zero. Advisory only: a fit
// changes predictions, never switches anything, and the deterministic
// controller limits still clamp every setpoint.

/// One half-hour of imported meter data.
#[derive(Debug, Clone, PartialEq)]
pub struct MeterRow {
    pub timestamp: String,
    /// Minutes since the Unix epoch (UTC), for ordering/span/gaps.
    pub epoch_minutes: i64,
    pub gas_kwh: Option<f64>,
    pub elec_kwh: Option<f64>,
    pub t_out_c: Option<f64>,
    pub t_in_c: Option<f64>,
}

/// A parsed CSV import, with the honesty bookkeeping shown to the user:
/// what was dropped and why is reported, never silently swallowed.
#[derive(Debug, Clone, PartialEq)]
pub struct MeterImport {
    pub rows: Vec<MeterRow>,
    pub total_rows: usize,
    pub blank_fuel_rows: usize,
    pub duplicate_rows: usize,
    pub skipped_rows: usize,
    pub warnings: Vec<String>,
}

fn norm_header(h: &str) -> String {
    h.trim()
        .trim_matches('"')
        .to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect()
}

fn find_col(headers: &[String], aliases: &[&str]) -> Option<usize> {
    headers.iter().position(|h| aliases.contains(&h.as_str()))
}

fn csv_fields(line: &str) -> Vec<String> {
    // The Bright merged shape has no quoted commas; strip simple quotes.
    line.split(',')
        .map(|f| f.trim().trim_matches('"').trim().to_string())
        .collect()
}

fn parse_opt_number(s: Option<&String>) -> Option<f64> {
    let s = s?.trim();
    if s.is_empty() || s.eq_ignore_ascii_case("null") || s.eq_ignore_ascii_case("none") || s == "-"
    {
        return None;
    }
    s.parse::<f64>().ok().filter(|v| v.is_finite())
}

/// Days from civil date (Howard Hinnant's algorithm), no date dependency.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Parse an ISO-ish timestamp (`2026-12-18T07:30:00+00:00`, `...Z`, or
/// `2026-12-18 07:30`) to epoch minutes UTC. Naive stamps are taken as
/// UTC — the Bright merged export is `timestamp_utc`, and we say so.
pub fn parse_timestamp_minutes(raw: &str) -> Option<i64> {
    let s = raw.trim().trim_matches('"');
    if s.len() < 16 {
        return None;
    }
    let date = &s[0..10];
    let mut dp = date.split('-');
    let (y, mo, d): (i64, i64, i64) = (
        dp.next()?.parse().ok()?,
        dp.next()?.parse().ok()?,
        dp.next()?.parse().ok()?,
    );
    if !(1970..=2100).contains(&y) || !(1..=12).contains(&mo) || !(1..=31).contains(&d) {
        return None;
    }
    let time = s[10..].trim_start_matches(['T', ' ']);
    let (hh, mm): (i64, i64) = (time.get(0..2)?.parse().ok()?, time.get(3..5)?.parse().ok()?);
    if hh > 23 || mm > 59 {
        return None;
    }
    // UTC offset suffix, if present: +hh:mm / -hh:mm / Z.
    let mut offset_min: i64 = 0;
    if let Some(pos) = time.rfind(['+', '-']) {
        if pos > 4 {
            let off = &time[pos..];
            let sign: i64 = if off.starts_with('-') { -1 } else { 1 };
            let oh: i64 = off.get(1..3).and_then(|v| v.parse().ok()).unwrap_or(0);
            let om: i64 = off.get(4..6).and_then(|v| v.parse().ok()).unwrap_or(0);
            offset_min = sign * (oh * 60 + om);
        }
    }
    Some(days_from_civil(y, mo, d) * 1440 + hh * 60 + mm - offset_min)
}

fn format_epoch_minutes(epoch_minutes: i64) -> String {
    let days = epoch_minutes.div_euclid(1440);
    let mins = epoch_minutes.rem_euclid(1440);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:00+00:00",
        mins / 60,
        mins % 60
    )
}

/// Parse half-hourly meter CSV in the Bright/Glowmarkt merged shape.
/// Header aliases are accepted for supplier exports with the same columns
/// under slightly different names. Rows are sorted; duplicate timestamps
/// keep the last row and are counted; blank fuel is "not reported yet",
/// not zero, and is counted separately.
pub fn parse_meter_csv(text: &str) -> Result<MeterImport, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let header_line = lines.next().ok_or_else(|| "the CSV is empty".to_string())?;
    let headers: Vec<String> = csv_fields(header_line)
        .iter()
        .map(|h| norm_header(h))
        .collect();
    let ts_col = find_col(
        &headers,
        &[
            "timestamputc",
            "timestamp",
            "datetime",
            "start",
            "periodstart",
            "date",
        ],
    )
    .ok_or_else(|| {
        "no timestamp column found — expected the Bright merged shape: \
         timestamp_utc,gas_kwh_30m,elec_kwh_30m,t_out_c"
            .to_string()
    })?;
    let gas_col = find_col(
        &headers,
        &["gaskwh30m", "gaskwh", "gas", "gasconsumptionkwh"],
    );
    let elec_col = find_col(
        &headers,
        &[
            "eleckwh30m",
            "eleckwh",
            "electricitykwh30m",
            "electricitykwh",
            "elec",
        ],
    );
    if gas_col.is_none() && elec_col.is_none() {
        return Err(
            "no gas_kwh_30m or elec_kwh_30m column found — expected the Bright \
             merged shape: timestamp_utc,gas_kwh_30m,elec_kwh_30m,t_out_c"
                .to_string(),
        );
    }
    let tout_col = find_col(
        &headers,
        &[
            "toutc",
            "tout",
            "outsidetempc",
            "outdoortemperaturec",
            "temperatureoutsidec",
        ],
    );
    let tin_col = find_col(&headers, &["tinc", "tin", "insidetempc", "roomtempc"]);

    let mut import = MeterImport {
        rows: Vec::new(),
        total_rows: 0,
        blank_fuel_rows: 0,
        duplicate_rows: 0,
        skipped_rows: 0,
        warnings: Vec::new(),
    };
    if tout_col.is_none() {
        import.warnings.push(
            "no t_out_c (outside temperature) column: the house cannot be fitted \
             from energy alone — merge outside temperatures for the postcode first"
                .to_string(),
        );
    }
    for line in lines {
        import.total_rows += 1;
        let f = csv_fields(line);
        let get = |col: Option<usize>| col.and_then(|c| f.get(c));
        let Some(ts_raw) = f.get(ts_col) else {
            import.skipped_rows += 1;
            continue;
        };
        let Some(epoch_minutes) = parse_timestamp_minutes(ts_raw) else {
            import.skipped_rows += 1;
            continue;
        };
        let gas_kwh = parse_opt_number(get(gas_col));
        let elec_kwh = parse_opt_number(get(elec_col));
        if gas_kwh.map_or(false, |v| v < 0.0) || elec_kwh.map_or(false, |v| v < 0.0) {
            import.skipped_rows += 1; // negative energy is a corrupt row
            continue;
        }
        // Blank primary fuel = not reported yet (elec may still be there).
        if (gas_col.is_some() && gas_kwh.is_none()) || (gas_col.is_none() && elec_kwh.is_none()) {
            import.blank_fuel_rows += 1;
        }
        import.rows.push(MeterRow {
            timestamp: ts_raw.clone(),
            epoch_minutes,
            gas_kwh,
            elec_kwh,
            t_out_c: parse_opt_number(get(tout_col)),
            t_in_c: parse_opt_number(get(tin_col)),
        });
    }
    import.rows.sort_by_key(|r| r.epoch_minutes);
    let before = import.rows.len();
    import.rows.dedup_by(|b, a| {
        // dedup_by passes (later, earlier); keep the later row's values.
        if a.epoch_minutes == b.epoch_minutes {
            *a = b.clone();
            true
        } else {
            false
        }
    });
    import.duplicate_rows = before - import.rows.len();
    if import.rows.is_empty() {
        return Err(format!(
            "no usable rows in the CSV ({} data rows, {} skipped)",
            import.total_rows, import.skipped_rows
        ));
    }
    Ok(import)
}

// ------------------------------------------------------- room temperatures
//
// Slice 5 (room-temperature logging): meter data alone cannot separate
// "loses heat fast" from "cools slowly" — the indoor series is what earns
// "fitted". A room sensor / thermostat export is its own CSV
// (`timestamp_utc,room_temp_c`, any cadence); points are averaged into
// the meter half-hour they fall in. Nothing is interpolated across gaps:
// a half-hour with no reading stays unknown and lowers coverage, which
// the fit reports and the status gate uses.

/// Parsed room-temperature log, with the same honesty bookkeeping as
/// the meter import: dropped rows are counted, never hidden.
#[derive(Debug, Clone, PartialEq)]
pub struct RoomTempImport {
    /// (epoch minutes UTC, °C), sorted, duplicates merged (last wins).
    pub points: Vec<(i64, f64)>,
    pub total_rows: usize,
    pub blank_rows: usize,
    pub duplicate_rows: usize,
    pub skipped_rows: usize,
    pub warnings: Vec<String>,
}

/// What merging a room log onto meter rows actually achieved.
#[derive(Debug, Clone, PartialEq)]
pub struct RoomTempMerge {
    pub matched_rows: usize,
    pub total_rows: usize,
    /// Meter rows that already had an indoor temperature (kept as-is).
    pub already_present_rows: usize,
    /// Room points outside every meter half-hour (before/after/gaps).
    pub unmatched_points: usize,
    pub coverage_pct: f64,
}

/// Parse a room-temperature CSV. Header aliases cover common sensor /
/// thermostat exports. Implausible readings (outside -10..40 °C — a
/// sensor in a fridge or a Fahrenheit export) are skipped and counted,
/// with a warning if many look like Fahrenheit.
pub fn parse_room_temp_csv(text: &str) -> Result<RoomTempImport, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let header_line = lines
        .next()
        .ok_or_else(|| "the room-temperature CSV is empty".to_string())?;
    let headers: Vec<String> = csv_fields(header_line)
        .iter()
        .map(|h| norm_header(h))
        .collect();
    let ts_col = find_col(
        &headers,
        &[
            "timestamputc",
            "timestamp",
            "datetime",
            "start",
            "date",
            "time",
        ],
    )
    .ok_or_else(|| {
        "no timestamp column in the room-temperature CSV — expected timestamp_utc,room_temp_c"
            .to_string()
    })?;
    let temp_col = find_col(
        &headers,
        &[
            "roomtempc",
            "roomtemperaturec",
            "tinc",
            "tin",
            "insidetempc",
            "indoortempc",
            "indoortemperaturec",
            "temperaturec",
            "tempc",
            "temperature",
        ],
    )
    .ok_or_else(|| {
        "no room_temp_c column in the room-temperature CSV — expected timestamp_utc,room_temp_c"
            .to_string()
    })?;

    let mut import = RoomTempImport {
        points: Vec::new(),
        total_rows: 0,
        blank_rows: 0,
        duplicate_rows: 0,
        skipped_rows: 0,
        warnings: Vec::new(),
    };
    let mut fahrenheit_like = 0usize;
    for line in lines {
        import.total_rows += 1;
        let f = csv_fields(line);
        let Some(epoch) = f.get(ts_col).and_then(|t| parse_timestamp_minutes(t)) else {
            import.skipped_rows += 1;
            continue;
        };
        match parse_opt_number(f.get(temp_col)) {
            None => import.blank_rows += 1, // sensor gap: unknown, not zero
            Some(t) if (-10.0..=40.0).contains(&t) => import.points.push((epoch, t)),
            Some(t) => {
                if (41.0..=110.0).contains(&t) {
                    fahrenheit_like += 1;
                }
                import.skipped_rows += 1;
            }
        }
    }
    if fahrenheit_like >= 3 {
        import.warnings.push(format!(
            "{fahrenheit_like} readings look like Fahrenheit (41-110) and were skipped — export in °C (room_temp_c)"
        ));
    }
    import.points.sort_by_key(|p| p.0);
    let before = import.points.len();
    import.points.dedup_by(|b, a| {
        if a.0 == b.0 {
            *a = *b;
            true
        } else {
            false
        }
    });
    import.duplicate_rows = before - import.points.len();
    if import.points.is_empty() {
        return Err(format!(
            "no usable room-temperature readings ({} data rows, {} blank, {} skipped)",
            import.total_rows, import.blank_rows, import.skipped_rows
        ));
    }
    Ok(import)
}

/// Average room readings into the meter half-hours they fall in
/// ([row start, row start + 30 min)). Existing indoor temperatures in
/// the meter CSV win. No interpolation: uncovered half-hours stay
/// unknown and coverage says how much of the series is measured.
pub fn merge_room_temps(import: &mut MeterImport, room: &RoomTempImport) -> RoomTempMerge {
    let mut matched = 0usize;
    let mut already = 0usize;
    let mut used = vec![false; room.points.len()];
    // Points are sorted; walk them once alongside the sorted rows.
    let mut start = 0usize;
    for row in import.rows.iter_mut() {
        while start < room.points.len() && room.points[start].0 < row.epoch_minutes {
            start += 1;
        }
        let mut end = start;
        let (mut sum, mut n) = (0.0, 0usize);
        while end < room.points.len() && room.points[end].0 < row.epoch_minutes + 30 {
            sum += room.points[end].1;
            n += 1;
            used[end] = true;
            end += 1;
        }
        if row.t_in_c.is_some() {
            already += 1;
            matched += 1;
        } else if n > 0 {
            row.t_in_c = Some(sum / n as f64);
            matched += 1;
        }
    }
    let total = import.rows.len();
    RoomTempMerge {
        matched_rows: matched,
        total_rows: total,
        already_present_rows: already,
        unmatched_points: used.iter().filter(|u| !**u).count(),
        coverage_pct: if total > 0 {
            100.0 * matched as f64 / total as f64
        } else {
            0.0
        },
    }
}

/// The fitted house, with everything needed to say how much to trust it.
#[derive(Debug, Clone, PartialEq)]
pub struct FitReport {
    pub model: ThermalModel,
    /// UA range whose fit objective is within 5% of the best (W/K).
    pub ua_interval_5pct: (f64, f64),
    pub ua_interval_10pct: (f64, f64),
    /// Half-hourly fuel RMSE of the best fit, kWh per 30 min.
    pub fuel_rmse_kwh_30m: f64,
    pub rows_used: usize,
    pub span_days: f64,
    pub first_timestamp: String,
    pub last_timestamp: String,
    pub fuel_kwh_total: f64,
    pub elec_kwh_total: f64,
    pub fuel_name: String,
    pub t_out_min_c: f64,
    pub t_out_max_c: f64,
    pub t_out_mean_c: f64,
    pub cold_hours_below_5c: f64,
    pub t_in_points: usize,
    /// Indoor-temperature coverage of the fitted rows, percent.
    pub t_in_coverage_pct: f64,
    /// Indoor-temperature RMSE of the best fit, °C (None: no series).
    pub t_in_rmse_c: Option<f64>,
    pub heating_windows: usize,
    /// "fitted" only when the data earn it; otherwise "preliminary".
    pub status: String,
    pub status_reasons: Vec<String>,
    pub learning: LearningState,
    /// (date, actual fuel kWh, model fuel kWh) per day.
    pub daily: Vec<(String, f64, f64)>,
}

impl FitReport {
    pub fn report_lines(&self) -> Vec<String> {
        let mut lines = vec![
            format!(
                "Data: {} usable half-hours, {} to {} ({:.1} days), {:.1} kWh {} total.",
                self.rows_used,
                self.first_timestamp,
                self.last_timestamp,
                self.span_days,
                self.fuel_kwh_total,
                self.fuel_name
            ),
            format!(
                "Outside temperature {:.1} to {:.1} °C (mean {:.1}), {:.0} hours below 5 °C, {} heating periods, {} indoor-temperature points.",
                self.t_out_min_c,
                self.t_out_max_c,
                self.t_out_mean_c,
                self.cold_hours_below_5c,
                self.heating_windows,
                self.t_in_points
            ),
            format!(
                "Fit ({}): heat loss UA {:.0} W/K (5% profile interval {:.0}–{:.0}, 10% {:.0}–{:.0}), thermal mass {:.0} MJ/K, cooling time constant {:.0} hours.",
                self.status,
                self.model.ua_w_per_k,
                self.ua_interval_5pct.0,
                self.ua_interval_5pct.1,
                self.ua_interval_10pct.0,
                self.ua_interval_10pct.1,
                self.model.c_j_per_k / 1.0e6,
                self.model.tau_hours()
            ),
            format!(
                "Half-hourly {} prediction error (RMSE) {:.2} kWh. Boiler efficiency/COP is assumed from setup, not measured — it is entangled with the thermal mass.",
                self.fuel_name, self.fuel_rmse_kwh_30m
            ),
            match self.t_in_rmse_c {
                Some(rmse) => format!(
                    "Indoor temperature: measured in {:.0}% of half-hours, model RMSE {:.2} °C against it.",
                    self.t_in_coverage_pct, rmse
                ),
                None => "Indoor temperature: not measured — add a room-temperature log to separate heat loss from thermal mass.".to_string(),
            },
            format!("Uncertainty: {}.", self.learning.label),
        ];
        if !self.status_reasons.is_empty() {
            lines.push(format!(
                "Preliminary because: {}.",
                self.status_reasons.join("; ")
            ));
        }
        lines.push(
            "Advisory only: this fit changes predictions and suggested start times; \
             it never switches heating, and setpoints stay clamped to 12–22 °C."
                .to_string(),
        );
        lines
    }
}

/// Contiguous fuel-burst windows (allow one quiet half-hour inside a
/// burst — boilers cycle). Window index per row, -1 when heating is off.
fn heating_windows(fuel: &[f64]) -> (Vec<i32>, usize) {
    // A quiet half-hour belongs to a burst only when heating resumes
    // after it (boiler cycling); a trailing quiet half-hour is the end
    // of the burst, and modelling heat into it would wreck the fit.
    let mut win = vec![-1i32; fuel.len()];
    let (mut w, mut i) = (-1i32, 0usize);
    while i < fuel.len() {
        if fuel[i] > 0.05 {
            w += 1;
            let mut j = i;
            while j < fuel.len() {
                if fuel[j] > 0.05 {
                    win[j] = w;
                    j += 1;
                } else if j + 1 < fuel.len() && fuel[j + 1] > 0.05 {
                    win[j] = w;
                    j += 1;
                } else {
                    break;
                }
            }
            i = j;
        } else {
            i += 1;
        }
    }
    (win, (w + 1).max(0) as usize)
}

struct FitSim {
    objective: f64,
    fuel_rmse: f64,
    tin_rmse: Option<f64>,
    fuel_model: Vec<f64>,
    /// Indoor temperature at the start of each row (for segment scoring).
    states: Vec<f64>,
}

/// Simulate the single-zone house against the imported series. The
/// thermostat setpoint is inferred per heating window (the timer schedule
/// is not in the meter data); fuel use is the dependent variable, exactly
/// as in the Python prototype this ports.
#[allow(clippy::too_many_arguments)]
fn simulate_fit(
    profile: &HouseProfile,
    rows: &[MeterRow],
    fuel: &[f64],
    win: &[i32],
    ua: f64,
    c_mj: f64,
    ta0: f64,
    setpoints: &[f64],
    fuel_is_elec: bool,
) -> FitSim {
    let c = c_mj * 1.0e6;
    let eta = profile.heating.efficiency();
    let p_max = profile.heating.typical_output_watts();
    let mut ta = ta0;
    let (mut sse, mut tin_sse, mut tin_n) = (0.0, 0.0, 0usize);
    let mut fuel_model = Vec::with_capacity(rows.len());
    let mut states = Vec::with_capacity(rows.len());
    for (i, row) in rows.iter().enumerate() {
        states.push(ta);
        let tout = row.t_out_c.unwrap_or(5.0);
        // Electricity used in the house mostly ends up as heat gains
        // (unless electricity is itself the heating fuel).
        let gains = if fuel_is_elec {
            0.0
        } else {
            0.9 * row.elec_kwh.unwrap_or(0.0) * 2000.0
        };
        let tset = if win[i] >= 0 {
            Some(setpoints[win[i] as usize])
        } else {
            None
        };
        let mut model_kwh = 0.0;
        for _ in 0..2 {
            // 2 x 15-minute substeps per half hour.
            let ph = match tset {
                Some(ts) => {
                    let ff = 0.3 * ua * (ts - tout).max(0.0);
                    (ff + 2500.0 * (ts - ta)).clamp(0.0, p_max)
                }
                None => 0.0,
            };
            model_kwh += ph / eta * 900.0 / 3.6e6;
            ta += 900.0 * (ph + gains - ua * (ta - tout)) / c;
        }
        sse += (model_kwh - fuel[i]).powi(2);
        if let Some(tin) = row.t_in_c {
            tin_sse += (states[i] - tin).powi(2);
            tin_n += 1;
        }
        fuel_model.push(model_kwh);
    }
    let fuel_rmse = (sse / rows.len().max(1) as f64).sqrt();
    // Indoor RMSE enters at 0.15 kWh per °C: enough to separate fast
    // from slow cooling, not so much that a ~1 °C trajectory offset
    // (setpoint inference, one-zone error) swamps the fuel signal and
    // flattens the UA profile into false uncertainty.
    let objective = if tin_n > 0 {
        fuel_rmse + 0.15 * (tin_sse / tin_n as f64).sqrt()
    } else {
        fuel_rmse
    };
    FitSim {
        objective,
        fuel_rmse,
        tin_rmse: if tin_n > 0 {
            Some((tin_sse / tin_n as f64).sqrt())
        } else {
            None
        },
        fuel_model,
        states,
    }
}

/// Fuel SSE over rows[start..end] from a cached state — scores a trial
/// setpoint on its window plus a 24 h tail instead of re-simulating the
/// whole series (the Python prototype's segment trick). The accepted
/// setpoint is always re-scored with the exact full simulation.
#[allow(clippy::too_many_arguments)]
fn segment_sse(
    profile: &HouseProfile,
    rows: &[MeterRow],
    fuel: &[f64],
    win: &[i32],
    ua: f64,
    c_mj: f64,
    setpoints: &[f64],
    fuel_is_elec: bool,
    start: usize,
    end: usize,
    ta_start: f64,
) -> f64 {
    let c = c_mj * 1.0e6;
    let eta = profile.heating.efficiency();
    let p_max = profile.heating.typical_output_watts();
    let mut ta = ta_start;
    let mut sse = 0.0;
    for i in start..end.min(rows.len()) {
        let row = &rows[i];
        let tout = row.t_out_c.unwrap_or(5.0);
        let gains = if fuel_is_elec {
            0.0
        } else {
            0.9 * row.elec_kwh.unwrap_or(0.0) * 2000.0
        };
        let tset = if win[i] >= 0 {
            Some(setpoints[win[i] as usize])
        } else {
            None
        };
        let mut model_kwh = 0.0;
        for _ in 0..2 {
            let ph = match tset {
                Some(ts) => {
                    let ff = 0.3 * ua * (ts - tout).max(0.0);
                    (ff + 2500.0 * (ts - ta)).clamp(0.0, p_max)
                }
                None => 0.0,
            };
            model_kwh += ph / eta * 900.0 / 3.6e6;
            ta += 900.0 * (ph + gains - ua * (ta - tout)) / c;
        }
        sse += (model_kwh - fuel[i]).powi(2);
    }
    sse
}

/// Per-window setpoint coordinate descent for one (UA, C, ta0) candidate.
#[allow(clippy::too_many_arguments)]
fn descend_setpoints(
    profile: &HouseProfile,
    rows: &[MeterRow],
    fuel: &[f64],
    win: &[i32],
    n_win: usize,
    ua: f64,
    c_mj: f64,
    ta0: f64,
    fuel_is_elec: bool,
) -> FitSim {
    const CANDIDATES: [f64; 8] = [14.0, 15.0, 16.0, 17.0, 18.0, 19.0, 20.0, 21.0];
    let mut sets = vec![19.0f64; n_win];
    let mut spans: Vec<(usize, usize)> = Vec::with_capacity(n_win);
    for w in 0..n_win as i32 {
        let idx: Vec<usize> = (0..rows.len()).filter(|&i| win[i] == w).collect();
        if idx.is_empty() {
            spans.push((0, 0));
        } else {
            spans.push((idx[0], (idx[idx.len() - 1] + 1 + 48).min(rows.len())));
        }
    }
    let mut sim = simulate_fit(profile, rows, fuel, win, ua, c_mj, ta0, &sets, fuel_is_elec);
    for _round in 0..2 {
        let mut improved = false;
        for w in 0..n_win {
            let (start, end) = spans[w];
            if start >= end {
                continue;
            }
            let base = segment_sse(
                profile,
                rows,
                fuel,
                win,
                ua,
                c_mj,
                &sets,
                fuel_is_elec,
                start,
                end,
                sim.states[start],
            );
            let (mut best_s, mut best_sse) = (sets[w], base);
            for cand in CANDIDATES {
                if (cand - sets[w]).abs() < 1e-9 {
                    continue;
                }
                let mut trial = sets.clone();
                trial[w] = cand;
                let s = segment_sse(
                    profile,
                    rows,
                    fuel,
                    win,
                    ua,
                    c_mj,
                    &trial,
                    fuel_is_elec,
                    start,
                    end,
                    sim.states[start],
                );
                if s < best_sse - 1e-9 {
                    best_s = cand;
                    best_sse = s;
                }
            }
            if (best_s - sets[w]).abs() > 1e-9 {
                sets[w] = best_s;
                improved = true;
                sim = simulate_fit(profile, rows, fuel, win, ua, c_mj, ta0, &sets, fuel_is_elec);
            }
        }
        if !improved {
            break;
        }
    }
    sim
}

/// Fit UA/C to imported half-hourly data. Stage A grids (UA, C, initial
/// indoor temperature) at a fixed setpoint; the best few at each UA then
/// get per-window setpoint descent, so the UA profile — objective vs UA —
/// is compared like-for-like. The reported interval is every UA whose
/// best objective is within 5% (and 10%) of the overall best: a flat
/// profile means "not identifiable yet", whatever the point estimate says.
pub fn fit_meter_data(profile: &HouseProfile, import: &MeterImport) -> Result<FitReport, String> {
    // Fuel series: gas when present (the Bright norm), else electricity
    // for electrically heated houses.
    let any_gas = import.rows.iter().any(|r| r.gas_kwh.is_some());
    let fuel_is_elec = !any_gas;
    let usable: Vec<MeterRow> = import
        .rows
        .iter()
        .filter(|r| {
            r.t_out_c.is_some()
                && if fuel_is_elec {
                    r.elec_kwh.is_some()
                } else {
                    r.gas_kwh.is_some()
                }
        })
        .cloned()
        .collect();
    if usable.len() < 48 {
        return Err(format!(
            "only {} usable half-hours (fuel + outside temperature) — at least 48 \
             are needed to attempt a fit, and 1–2 weeks to trust it. Blank fuel \
             rows ({}) are 'not reported yet', not zero.",
            usable.len(),
            import.blank_fuel_rows
        ));
    }
    let fuel: Vec<f64> = usable
        .iter()
        .map(|r| {
            if fuel_is_elec {
                r.elec_kwh.unwrap_or(0.0)
            } else {
                r.gas_kwh.unwrap_or(0.0)
            }
        })
        .collect();
    let (win, n_win) = heating_windows(&fuel);
    if n_win == 0 {
        return Err(
            "no heating periods in the data (fuel never above 0.05 kWh per half hour) — \
             nothing to fit against"
                .to_string(),
        );
    }

    const UA_GRID: [f64; 12] = [
        50.0, 70.0, 90.0, 115.0, 145.0, 180.0, 220.0, 270.0, 330.0, 400.0, 480.0, 580.0,
    ];
    const C_GRID_MJ: [f64; 10] = [4.0, 7.0, 11.0, 17.0, 26.0, 40.0, 62.0, 95.0, 145.0, 220.0];
    const TA0_GRID: [f64; 3] = [14.5, 16.5, 19.0];

    // Stage A: full grid, setpoints fixed at comfort.
    let fixed_sets = vec![profile.comfort_c.clamp(MIN_SETPOINT_C, MAX_SETPOINT_C); n_win];
    let mut stage_a: Vec<(f64, f64, f64, f64)> = Vec::new(); // (objective, ua, c_mj, ta0)
    for &ua in &UA_GRID {
        for &c_mj in &C_GRID_MJ {
            for &ta0 in &TA0_GRID {
                let sim = simulate_fit(
                    profile,
                    &usable,
                    &fuel,
                    &win,
                    ua,
                    c_mj,
                    ta0,
                    &fixed_sets,
                    fuel_is_elec,
                );
                stage_a.push((sim.objective, ua, c_mj, ta0));
            }
        }
    }
    // Keep the best few at each UA for descent (profile like-for-like).
    let mut candidates: Vec<(f64, f64, f64)> = Vec::new(); // (ua, c_mj, ta0)
    for &ua in &UA_GRID {
        let mut at_ua: Vec<&(f64, f64, f64, f64)> = stage_a.iter().filter(|r| r.1 == ua).collect();
        at_ua.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
        for r in at_ua.iter().take(4) {
            candidates.push((r.1, r.2, r.3));
        }
    }
    // If indoor temperatures were imported, the direct least-squares fit
    // is another candidate (snapped to the grid so the profile stays
    // comparable).
    let tin_points = usable.iter().filter(|r| r.t_in_c.is_some()).count();
    if tin_points >= 48 && tin_points * 5 >= usable.len() * 4 {
        let hours: Vec<f64> = usable
            .iter()
            .map(|r| (r.epoch_minutes - usable[0].epoch_minutes) as f64 / 60.0)
            .collect();
        let tin: Vec<f64> = usable
            .iter()
            .map(|r| r.t_in_c.unwrap_or(f64::NAN))
            .collect();
        let tout: Vec<f64> = usable.iter().map(|r| r.t_out_c.unwrap_or(5.0)).collect();
        let eta = profile.heating.efficiency();
        let qw: Vec<f64> = fuel.iter().map(|f| f * eta * 2000.0).collect();
        if tin.iter().all(|v| v.is_finite()) {
            if let Some((direct, _r2)) = fit_ua_c(&hours, &tin, &tout, &qw) {
                let snap = |grid: &[f64], v: f64| {
                    *grid
                        .iter()
                        .min_by(|a, b| (v - **a).abs().partial_cmp(&(v - **b).abs()).unwrap())
                        .unwrap()
                };
                candidates.push((
                    snap(&UA_GRID, direct.ua_w_per_k),
                    snap(&C_GRID_MJ, direct.c_j_per_k / 1.0e6),
                    tin[0].clamp(12.0, 22.0),
                ));
            }
        }
    }

    // Stage B: setpoint descent for every candidate.
    let mut results: Vec<(f64, f64, f64, FitSim)> = Vec::new(); // (objective, ua, c_mj, sim)
    for (ua, c_mj, ta0) in candidates {
        let sim = descend_setpoints(
            profile,
            &usable,
            &fuel,
            &win,
            n_win,
            ua,
            c_mj,
            ta0,
            fuel_is_elec,
        );
        results.push((sim.objective, ua, c_mj, sim));
    }
    results.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
    let (best_obj, best_ua, best_c_mj, _) = results[0];
    let profile_interval = |frac: f64| -> (f64, f64) {
        let near: Vec<f64> = results
            .iter()
            .filter(|r| r.0 <= best_obj * (1.0 + frac))
            .map(|r| r.1)
            .collect();
        let lo = near.iter().copied().fold(f64::INFINITY, f64::min);
        let hi = near.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        // Never claim precision finer than the search grid: expand each
        // end by half the distance to the neighbouring grid UA. A sharp
        // profile on clean data is grid resolution, not certainty —
        // model error (one zone, assumed efficiency) dominates in reality
        // and is carried in the uncertainty percentage instead.
        let lo_exp = UA_GRID
            .iter()
            .copied()
            .filter(|&g| g < lo)
            .last()
            .map_or(lo, |prev| lo - (lo - prev) / 2.0);
        let hi_exp = UA_GRID
            .iter()
            .copied()
            .find(|&g| g > hi)
            .map_or(hi, |next| hi + (next - hi) / 2.0);
        (lo_exp, hi_exp)
    };
    let ua_interval_5pct = profile_interval(0.05);
    let ua_interval_10pct = profile_interval(0.10);
    let best_sim = &results[0].3;

    let span_days =
        (usable[usable.len() - 1].epoch_minutes - usable[0].epoch_minutes) as f64 / 1440.0;
    let touts: Vec<f64> = usable.iter().map(|r| r.t_out_c.unwrap_or(5.0)).collect();
    let cold_hours = touts.iter().filter(|&&t| t < 5.0).count() as f64 / 2.0;
    let mut daily: Vec<(String, f64, f64)> = Vec::new();
    for (i, row) in usable.iter().enumerate() {
        let date = row
            .timestamp
            .get(0..10)
            .unwrap_or(&row.timestamp)
            .to_string();
        if daily.last().map(|d: &(String, f64, f64)| d.0.as_str()) != Some(date.as_str()) {
            daily.push((date, 0.0, 0.0));
        }
        let d = daily.last_mut().unwrap();
        d.1 += fuel[i];
        d.2 += best_sim.fuel_model[i];
    }

    // Status and uncertainty: earned, not asserted (Python prototype rules).
    let mut reasons: Vec<String> = Vec::new();
    if span_days < 14.0 {
        reasons.push(format!(
            "only {span_days:.1} days of data (want at least 14)"
        ));
    }
    if cold_hours < 48.0 {
        reasons.push(format!(
            "only {cold_hours:.0} hours below 5 °C outside (want at least 48 hours of cold weather)"
        ));
    }
    let interval_width_frac = (ua_interval_5pct.1 - ua_interval_5pct.0) / best_ua.max(1.0);
    if interval_width_frac > 0.6 {
        reasons.push(format!(
            "heat-loss profile interval is wide ({:.0}–{:.0} W/K, {:.0}% of the estimate) — the data do not pin the house down yet",
            ua_interval_5pct.0,
            ua_interval_5pct.1,
            interval_width_frac * 100.0
        ));
    }
    let t_in_coverage_pct = 100.0 * tin_points as f64 / usable.len().max(1) as f64;
    if tin_points == 0 {
        reasons.push(
            "no indoor-temperature series (room temperature is what separates fast and slow cooling)"
                .to_string(),
        );
    } else if t_in_coverage_pct < 50.0 {
        reasons.push(format!(
            "indoor temperature covers only {t_in_coverage_pct:.0}% of half-hours (want at least 50% — gaps are not interpolated)"
        ));
    }
    let status = if reasons.is_empty() {
        "fitted"
    } else {
        "preliminary"
    }
    .to_string();

    let interval_half_pct = interval_width_frac * 50.0;
    let mut uncertainty = interval_half_pct.max(8.0);
    if span_days < 7.0 {
        uncertainty = uncertainty.max(25.0);
    } else if span_days < 14.0 {
        uncertainty = uncertainty.max(18.0);
    }
    if cold_hours < 48.0 {
        uncertainty = uncertainty.max(15.0);
    }
    if t_in_coverage_pct < 50.0 {
        uncertainty = uncertainty.max(12.0);
    }
    let uncertainty_pct = uncertainty.min(30.0);
    let label = if status == "fitted" {
        format!(
            "knows your house — estimates ±{uncertainty_pct:.0}% (fitted from {span_days:.0} days of meter data)"
        )
    } else if span_days >= 7.0 {
        format!(
            "learning — estimates ±{uncertainty_pct:.0}% (preliminary fit from {span_days:.0} days of meter data, not yet proven)"
        )
    } else {
        format!(
            "still learning — estimates ±{uncertainty_pct:.0}% (preliminary fit from only {span_days:.1} days of meter data)"
        )
    };

    Ok(FitReport {
        model: ThermalModel {
            ua_w_per_k: best_ua.clamp(30.0, 800.0),
            c_j_per_k: (best_c_mj * 1.0e6).clamp(3.0e6, 300.0e6),
        },
        ua_interval_5pct,
        ua_interval_10pct,
        fuel_rmse_kwh_30m: best_sim.fuel_rmse,
        rows_used: usable.len(),
        span_days,
        first_timestamp: usable[0].timestamp.clone(),
        last_timestamp: usable[usable.len() - 1].timestamp.clone(),
        fuel_kwh_total: fuel.iter().sum(),
        elec_kwh_total: usable.iter().map(|r| r.elec_kwh.unwrap_or(0.0)).sum(),
        fuel_name: if fuel_is_elec {
            "electricity".to_string()
        } else {
            "gas".to_string()
        },
        t_out_min_c: touts.iter().copied().fold(f64::INFINITY, f64::min),
        t_out_max_c: touts.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        t_out_mean_c: touts.iter().sum::<f64>() / touts.len() as f64,
        cold_hours_below_5c: cold_hours,
        t_in_points: tin_points,
        t_in_coverage_pct,
        t_in_rmse_c: best_sim.tin_rmse,
        heating_windows: n_win,
        status,
        status_reasons: reasons,
        learning: LearningState {
            uncertainty_pct,
            label,
        },
        daily,
    })
}

/// A fitted model saved between runs (key=value text, like settings).
/// Contains only fitted parameters and data summary — no meter readings.
#[derive(Debug, Clone, PartialEq)]
pub struct LearnedModel {
    pub model: ThermalModel,
    pub uncertainty_pct: f64,
    pub label: String,
    pub status: String,
    pub ua_interval_5pct: (f64, f64),
    pub span_days: f64,
    pub rows_used: usize,
    pub fuel_rmse_kwh_30m: f64,
    pub source: String,
}

impl LearnedModel {
    pub fn from_fit(report: &FitReport, source: &str) -> LearnedModel {
        LearnedModel {
            model: report.model,
            uncertainty_pct: report.learning.uncertainty_pct,
            label: report.learning.label.clone(),
            status: report.status.clone(),
            ua_interval_5pct: report.ua_interval_5pct,
            span_days: report.span_days,
            rows_used: report.rows_used,
            fuel_rmse_kwh_30m: report.fuel_rmse_kwh_30m,
            source: source.to_string(),
        }
    }

    pub fn learning_state(&self) -> LearningState {
        LearningState {
            uncertainty_pct: self.uncertainty_pct,
            label: self.label.clone(),
        }
    }

    pub fn to_settings(&self) -> String {
        format!(
            "# BuildingManager learned house model — fitted parameters only, no meter readings.\n\
             ua_w_per_k={:.1}\nc_mj_per_k={:.2}\nuncertainty_pct={:.1}\nstatus={}\n\
             ua_interval_lo={:.0}\nua_interval_hi={:.0}\nspan_days={:.2}\nrows_used={}\n\
             fuel_rmse_kwh_30m={:.3}\nsource={}\nlabel={}\n",
            self.model.ua_w_per_k,
            self.model.c_j_per_k / 1.0e6,
            self.uncertainty_pct,
            self.status,
            self.ua_interval_5pct.0,
            self.ua_interval_5pct.1,
            self.span_days,
            self.rows_used,
            self.fuel_rmse_kwh_30m,
            self.source,
            self.label,
        )
    }

    pub fn from_settings(text: &str) -> Option<LearnedModel> {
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
        let num = |key: &str| get(key).and_then(|v| v.parse::<f64>().ok());
        let ua = num("ua_w_per_k")?;
        let c_mj = num("c_mj_per_k")?;
        if !(30.0..=800.0).contains(&ua) || !(3.0..=300.0).contains(&c_mj) {
            return None; // corrupt/implausible file: fall back to the prior
        }
        let uncertainty_pct = num("uncertainty_pct").unwrap_or(30.0).clamp(5.0, 40.0);
        Some(LearnedModel {
            model: ThermalModel {
                ua_w_per_k: ua,
                c_j_per_k: c_mj * 1.0e6,
            },
            uncertainty_pct,
            label: get("label").unwrap_or_else(|| {
                format!("learning — estimates ±{uncertainty_pct:.0}% (fitted model loaded)")
            }),
            status: get("status").unwrap_or_else(|| "preliminary".to_string()),
            ua_interval_5pct: (
                num("ua_interval_lo").unwrap_or(ua),
                num("ua_interval_hi").unwrap_or(ua),
            ),
            span_days: num("span_days").unwrap_or(0.0),
            rows_used: get("rows_used").and_then(|v| v.parse().ok()).unwrap_or(0),
            fuel_rmse_kwh_30m: num("fuel_rmse_kwh_30m").unwrap_or(0.0),
            source: get("source").unwrap_or_else(|| "imported meter CSV".to_string()),
        })
    }
}

/// Known truth behind `synthetic_meter_csv`, for tests and the demo label.
pub const SYNTHETIC_METER_UA_W_PER_K: f64 = 210.0;
pub const SYNTHETIC_METER_C_MJ_PER_K: f64 = 38.0;

/// Synthetic half-hourly meter CSV in the Bright merged shape, from a
/// known house (UA 210 W/K, C 38 MJ/K), cold weather, timer heating
/// 07:00–09:00 + 16:00–22:30 at 20 °C, deterministic ±5% noise. Lets the
/// whole learning loop be tried and tested with no Bright account and no
/// private data. Clearly synthetic — never presented as a real house.
fn synthetic_series(days: usize) -> Vec<(i64, f64, f64, f64)> {
    // (epoch minutes, gas kWh/30m incl. noise, t_out, t_in at row start)
    let (ua, c) = (
        SYNTHETIC_METER_UA_W_PER_K,
        SYNTHETIC_METER_C_MJ_PER_K * 1.0e6,
    );
    let eta = 0.90;
    let start = days_from_civil(2026, 1, 5) * 1440;
    let mut ta = 15.0f64;
    let mut out = Vec::with_capacity(days * 48);
    for i in 0..days * 48 {
        let epoch = start + i as i64 * 30;
        let mins = epoch.rem_euclid(1440);
        let tout = 2.5
            + 2.5 * ((i as f64 / 48.0) * 2.0 * std::f64::consts::PI - 1.0).sin()
            + 1.5 * (i as f64 / 173.0).sin();
        let on = (7 * 60..9 * 60).contains(&mins) || (16 * 60..22 * 60 + 30).contains(&mins);
        let ta_start = ta;
        let mut gas = 0.0;
        for _ in 0..2 {
            let ph = if on {
                let ff = 0.3 * ua * (20.0 - tout).max(0.0);
                (ff + 2500.0 * (20.0 - ta)).clamp(0.0, 18_000.0)
            } else {
                0.0
            };
            gas += ph / eta * 900.0 / 3.6e6;
            let gains = 0.9 * 0.03 * 2000.0;
            ta += 900.0 * (ph + gains - ua * (ta - tout)) / c;
        }
        let noise = 1.0 + 0.05 * (i as f64 * 12.9898).sin();
        out.push((epoch, gas * noise, tout, ta_start));
    }
    out
}

pub fn synthetic_meter_csv(days: usize) -> String {
    let mut out = String::from("timestamp_utc,gas_kwh_30m,elec_kwh_30m,t_out_c\n");
    for (epoch, gas, tout, _ta) in synthetic_series(days) {
        out.push_str(&format!(
            "{},{:.3},0.030,{:.2}\n",
            format_epoch_minutes(epoch),
            gas,
            tout
        ));
    }
    out
}

/// Synthetic room-temperature log for the same known house as
/// `synthetic_meter_csv` (same timestamps, indoor temperature at each
/// half-hour start, deterministic ±0.15 °C sensor noise). Clearly
/// synthetic — lets the room-log merge and the "fitted" gate be tried
/// and tested with no sensor and no private data.
pub fn synthetic_room_temp_csv(days: usize) -> String {
    let mut out = String::from("timestamp_utc,room_temp_c\n");
    for (i, (epoch, _gas, _tout, ta)) in synthetic_series(days).into_iter().enumerate() {
        let noise = 0.15 * (i as f64 * 7.2331).sin();
        out.push_str(&format!(
            "{},{:.2}\n",
            format_epoch_minutes(epoch),
            ta + noise
        ));
    }
    out
}

// ------------------------------------------------------------------ bright
//
// Slice 4 (Bright onboarding): connect the user's own Bright/Glowmarkt
// account during onboarding so half-hourly meter data arrive without a
// manual CSV export. CSV import remains the no-account fallback.
//
// Privacy rules, enforced by shape: credentials live only in a local
// settings file on the user's device (the desktop shell writes it with
// owner-only permissions where the platform allows), are never logged,
// never committed, and are sent only to the Glowmarkt API over HTTPS.
// This core module is pure: URL/body builders and response parsers, no
// network, so every step is testable against fixtures. The shell does
// the HTTPS (system curl, secrets via stdin config, never argv).
//
// Glowmarkt API (Bright individual-user doc v1.6): POST /auth
// {username,password} -> {token}; GET /virtualentity; GET
// /virtualentity/{id} -> resources with classifiers gas.consumption /
// electricity.consumption; GET /resource/{id}/readings?from&to&period=
// PT30M&offset=0&function=sum -> {"data":[[epoch,value],...]}.
// Caveat: Hildebrand may need to enable API access on the account; auth
// can succeed while no resources appear. The UI says so plainly.

/// Glowmarkt `applicationId` header. NOT a personal identifier and NOT a
/// credential: the single applicationId Glowmarkt publishes in its Bright
/// individual-user API documentation for every individual user to send;
/// it identifies the client type, not a person, account, meter or place.
/// Account access still needs the user's own username/password and the
/// JWT from /auth. Virtual-entity/resource IDs are personal and are only
/// ever discovered at runtime, never hard-coded.
pub const BRIGHT_APPLICATION_ID: &str = "b0f1b774-a586-4f72-9edd-27ead8aa7a8d";
pub const BRIGHT_API_BASE: &str = "https://api.glowmarkt.com/api/v0-1";

pub fn bright_auth_url() -> String {
    format!("{BRIGHT_API_BASE}/auth")
}
pub fn bright_virtual_entities_url() -> String {
    format!("{BRIGHT_API_BASE}/virtualentity")
}
pub fn bright_virtual_entity_url(id: &str) -> String {
    format!("{BRIGHT_API_BASE}/virtualentity/{}", url_escape(id))
}
pub fn bright_readings_url(resource_id: &str, from_iso: &str, to_iso: &str) -> String {
    format!(
        "{BRIGHT_API_BASE}/resource/{}/readings?from={}&to={}&period=PT30M&offset=0&function=sum",
        url_escape(resource_id),
        url_escape(from_iso),
        url_escape(to_iso)
    )
}

fn url_escape(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn json_escape(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// JSON body for POST /auth. Contains the password: the shell must send
/// it over HTTPS only and never log it.
pub fn bright_auth_body(username: &str, password: &str) -> String {
    format!(
        "{{\"username\":\"{}\",\"password\":\"{}\"}}",
        json_escape(username),
        json_escape(password)
    )
}

/// Extract a JSON string field's value (first occurrence), unescaping
/// the common escapes. Enough for Glowmarkt's flat auth/error bodies.
fn json_string_field(json: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let at = json.find(&needle)? + needle.len();
    let rest = json[at..].trim_start().strip_prefix(':')?.trim_start();
    let rest = rest.strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                other => out.push(other),
            },
            c => out.push(c),
        }
    }
    None
}

/// Token from a successful /auth response, else a plain-English error
/// (the API's own message when it gives one; never the credentials).
pub fn parse_bright_token(json: &str) -> Result<String, String> {
    if let Some(token) = json_string_field(json, "token") {
        if !token.trim().is_empty() {
            return Ok(token);
        }
    }
    let msg = json_string_field(json, "message")
        .or_else(|| json_string_field(json, "error"))
        .unwrap_or_else(|| "no token in the response".to_string());
    Err(format!(
        "Bright sign-in failed: {msg}. Check the username and password are the ones \
         for the Bright app; if they work in the app, Hildebrand may need to enable \
         Glowmarkt API access on the account (email their support). CSV import \
         still works meanwhile."
    ))
}

/// Plain-English classification of a non-200 Glowmarkt response.
pub fn bright_http_error(status: u32, body: &str) -> String {
    let detail = json_string_field(body, "message")
        .or_else(|| json_string_field(body, "error"))
        .map(|m| format!(" ({m})"))
        .unwrap_or_default();
    match status {
        401 | 403 => format!(
            "Bright rejected the sign-in{detail}. Check the username/password; if they \
             work in the Bright app, Hildebrand may need to enable Glowmarkt API access \
             on the account. CSV import still works meanwhile."
        ),
        429 => format!(
            "Bright is rate-limiting requests{detail}. Wait a few minutes and try again; \
             nothing was changed."
        ),
        500..=599 => format!(
            "Bright's service returned an error (HTTP {status}){detail}. Try again later; \
             CSV import still works meanwhile."
        ),
        _ => format!("Bright request failed (HTTP {status}){detail}."),
    }
}

/// Split a JSON array/object text into its top-level `{...}` objects,
/// respecting strings. Used for entity/resource discovery parsing.
fn json_objects(json: &str) -> Vec<String> {
    let mut out = Vec::new();
    let (mut stack, mut in_str, mut escaped): (Vec<usize>, bool, bool) = (Vec::new(), false, false);
    for (i, c) in json.char_indices() {
        if in_str {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_str = false;
            }
            continue;
        }
        match c {
            '"' => in_str = true,
            '{' => stack.push(i),
            '}' => {
                if let Some(s) = stack.pop() {
                    out.push(json[s..=i].to_string());
                }
            }
            _ => {}
        }
    }
    out
}

/// Virtual-entity IDs from GET /virtualentity (array of objects).
pub fn parse_bright_entity_ids(json: &str) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for o in json_objects(json) {
        if let Some(id) = json_string_field(&o, "veId").or_else(|| json_string_field(&o, "id")) {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
    }
    ids
}

#[derive(Debug, Clone, PartialEq)]
pub struct BrightResource {
    pub id: String,
    pub classifier: String,
    pub name: String,
}

/// Resources (meters) from GET /virtualentity/{id}: every object that
/// carries both an id and a classifier, e.g. gas.consumption.
pub fn parse_bright_resources(json: &str) -> Vec<BrightResource> {
    // Real Glowmarkt shape (Bright individual-user doc v1.6, confirmed by
    // Hildebrand support 19 Dec 2026): resources carry "resourceId", not
    // "id", and contain nested data-source objects, so leaf-only filtering
    // and an "id" lookup both miss every meter. The entity wrapper also
    // contains the first classifier/resourceId pair textually; dedupe by
    // (id, classifier) absorbs that duplicate.
    let mut out: Vec<BrightResource> = Vec::new();
    for o in json_objects(json) {
        let Some(classifier) = json_string_field(&o, "classifier") else { continue };
        let Some(id) = json_string_field(&o, "resourceId")
            .or_else(|| json_string_field(&o, "id")) else { continue };
        if out.iter().any(|r| r.id == id && r.classifier == classifier) { continue; }
        out.push(BrightResource {
            id,
            classifier,
            name: json_string_field(&o, "name").unwrap_or_default(),
        });
    }
    out
}

/// Half-hourly readings from GET /resource/{id}/readings:
/// {"data":[[epoch_seconds, value_or_null], ...]}. Nulls are kept as
/// None ("not reported yet", never zero — same rule as CSV import).
pub fn parse_bright_readings(json: &str) -> Result<Vec<(i64, Option<f64>)>, String> {
    let at = json
        .find("\"data\"")
        .ok_or_else(|| "Bright readings response had no data array".to_string())?;
    let rest = &json[at..];
    let open = rest
        .find('[')
        .ok_or_else(|| "Bright readings response had no data array".to_string())?;
    let body = &rest[open..];
    // Walk [epoch, value] pairs; the outer array ends the walk.
    let mut out = Vec::new();
    let bytes = body.as_bytes();
    let mut i = 1usize; // past outer '['
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i] as char).is_whitespace()
            || i < bytes.len() && bytes[i] == b','
        {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] == b']' {
            break;
        }
        if bytes[i] != b'[' {
            return Err("Bright readings response was not in the expected shape".to_string());
        }
        let close = body[i..]
            .find(']')
            .map(|p| i + p)
            .ok_or_else(|| "Bright readings response was truncated".to_string())?;
        let pair = &body[i + 1..close];
        let mut parts = pair.splitn(2, ',');
        let epoch: i64 = parts
            .next()
            .and_then(|s| s.trim().parse::<f64>().ok())
            .map(|v| v as i64)
            .ok_or_else(|| "Bright readings had a bad timestamp".to_string())?;
        let value = match parts.next().map(|s| s.trim()) {
            None | Some("") | Some("null") => None,
            Some(s) => Some(
                s.parse::<f64>()
                    .map_err(|_| "Bright readings had a bad value".to_string())?,
            ),
        };
        out.push((epoch, value.filter(|v| v.is_finite() && *v >= 0.0)));
        i = close + 1;
    }
    Ok(out)
}

/// Readings request chunks of at most 31 days (the API's practical
/// window), as (from_iso, to_iso) UTC pairs covering [start, end).
pub fn bright_reading_chunks(
    start_epoch_minutes: i64,
    end_epoch_minutes: i64,
) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut cur = start_epoch_minutes;
    while cur < end_epoch_minutes {
        let nxt = (cur + 31 * 1440).min(end_epoch_minutes);
        out.push((epoch_minutes_to_iso(cur), epoch_minutes_to_iso(nxt)));
        cur = nxt;
    }
    out
}

/// Epoch minutes UTC -> `2026-12-18T07:30:00+00:00`.
pub fn epoch_minutes_to_iso(epoch_minutes: i64) -> String {
    format_epoch_minutes(epoch_minutes)
}

/// Open-Meteo archive in UTC (for merging with meter epochs; the
/// forecast URL stays Europe/London for display).
pub fn open_meteo_archive_utc_url(lat: f64, lon: f64, start: &str, end: &str) -> String {
    format!(
        "https://archive-api.open-meteo.com/v1/archive?latitude={lat:.4}&longitude={lon:.4}\
         &start_date={start}&end_date={end}&hourly=temperature_2m&timezone=UTC"
    )
}

/// Hourly archive temperatures as (epoch_minutes_utc, °C). Archive lags
/// a few days: missing recent hours stay missing (rows without t_out are
/// excluded from the fit and counted), never invented.
pub fn parse_open_meteo_archive_temps(json: &str) -> Option<Vec<(i64, f64)>> {
    let hourly_at = json.find("\"hourly\":{")? + "\"hourly\":{".len();
    let hourly = &json[hourly_at..];
    let times = json_string_array(hourly, "\"time\"")?;
    let temps = json_number_array(hourly, "\"temperature_2m\"")?;
    if times.len() != temps.len() {
        return None;
    }
    let mut out = Vec::new();
    for (t, temp) in times.iter().zip(temps.iter()) {
        if let (Some(epoch), Some(temp)) = (parse_timestamp_minutes(t), temp) {
            out.push((epoch, *temp));
        }
    }
    Some(out)
}

/// Merge Bright gas/electricity readings with hourly outside
/// temperatures into the same MeterImport the CSV path produces, so the
/// fit/advisory pipeline is identical whichever route the data took.
/// Blank fuel = not reported yet (counted, never zero); duplicate
/// half-hours keep the last value and are counted; temperature is the
/// archive hour containing the half-hour, held flat.
pub fn merge_bright_readings(
    gas: &[(i64, Option<f64>)],
    elec: &[(i64, Option<f64>)],
    hourly_temps: &[(i64, f64)],
) -> MeterImport {
    use std::collections::BTreeMap;
    let mut by_epoch: BTreeMap<i64, MeterRow> = BTreeMap::new();
    let (mut total, mut duplicates) = (0usize, 0usize);
    let mut put =
        |epoch_s: i64, is_gas: bool, value: Option<f64>, by: &mut BTreeMap<i64, MeterRow>| {
            total += 1;
            let epoch_minutes = epoch_s.div_euclid(60);
            let row = by.entry(epoch_minutes).or_insert_with(|| MeterRow {
                timestamp: epoch_minutes_to_iso(epoch_minutes),
                epoch_minutes,
                gas_kwh: None,
                elec_kwh: None,
                t_out_c: None,
                t_in_c: None,
            });
            let slot = if is_gas {
                &mut row.gas_kwh
            } else {
                &mut row.elec_kwh
            };
            if slot.is_some() && value.is_some() {
                duplicates += 1;
            }
            if value.is_some() {
                *slot = value;
            }
        };
    for (e, v) in gas {
        put(*e, true, *v, &mut by_epoch);
    }
    for (e, v) in elec {
        put(*e, false, *v, &mut by_epoch);
    }
    let temps: BTreeMap<i64, f64> = hourly_temps.iter().copied().collect();
    let mut rows: Vec<MeterRow> = by_epoch.into_values().collect();
    let mut missing_temp = 0usize;
    for row in &mut rows {
        let hour = row.epoch_minutes.div_euclid(60) * 60;
        row.t_out_c = temps.get(&hour).copied();
        if row.t_out_c.is_none() {
            missing_temp += 1;
        }
    }
    let any_gas = rows.iter().any(|r| r.gas_kwh.is_some());
    let blank_fuel_rows = rows
        .iter()
        .filter(|r| {
            if any_gas {
                r.gas_kwh.is_none()
            } else {
                r.elec_kwh.is_none()
            }
        })
        .count();
    let mut warnings = Vec::new();
    if missing_temp > 0 {
        warnings.push(format!(
            "{missing_temp} half-hours have no archived outside temperature yet \
             (the weather archive lags a few days); they are excluded from the fit, not guessed"
        ));
    }
    MeterImport {
        total_rows: total,
        blank_fuel_rows,
        duplicate_rows: duplicates,
        skipped_rows: 0,
        warnings,
        rows,
    }
}

/// The user's own Bright login, stored only on their device. Debug is
/// redacted so an accidental `{:?}` can never leak the password.
#[derive(Clone, PartialEq, Eq)]
pub struct BrightCredentials {
    pub username: String,
    pub password: String,
}

impl fmt::Debug for BrightCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "BrightCredentials {{ username: {:?}, password: <redacted> }}",
            self.username
        )
    }
}

impl BrightCredentials {
    pub fn to_settings(&self) -> String {
        format!(
            "# BuildingManager Bright login — stored only on this device, sent only to\n\
             # the Glowmarkt API over HTTPS. Delete this file to disconnect Bright;\n\
             # CSV import keeps working without it.\n\
             bright_username={}\nbright_password={}\n",
            self.username, self.password
        )
    }
    pub fn from_settings(text: &str) -> Option<BrightCredentials> {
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
        let username = get("bright_username")?;
        let password = get("bright_password")?;
        if username.is_empty() || password.is_empty() {
            return None;
        }
        Some(BrightCredentials { username, password })
    }
}

// ------------------------------------------------- supervisor suggestions (12)
//
// Slice 12: the "Later: LLM supervisor suggestions (bounded, logged)"
// item, implemented honestly without any external LLM, vendor, account
// or credential. There is no model call, no network and no control
// path in this slice: a deterministic rule engine in bm-core decides
// which suggestions are eligible and what bounds they must stay inside,
// from evidence the earlier slices already produce (advisory outlook,
// alert decisions, learning status, tariff bands, assumed room split,
// slice-11 per-room fit). A future LLM may only ever rephrase a
// suggestion this engine has already decided and bounded — it cannot
// invent one, widen its bounds, or act on it. Nothing here switches
// heating, changes a setting, or diagnoses a heating failure (that
// prompt-to-check stays with the slice-7a/8a alerts, and a firing
// cold/frost alert suppresses the duplicate heat-start suggestion).
//
// Every suggestion carries its reason/evidence, the model uncertainty
// label, a validity window (valid-from / expires, epoch hours supplied
// by the shell — core stays pure), any suggested setpoint clamped to
// the controller's 12–22 °C bounds, and the explicit boundary wording
// in `SUGGESTION_BOUNDARY`. Anti-nag follows the slice-7a pattern:
// quiet hours (the alert settings) hold non-urgent suggestions without
// recording them, a frost-risk room breaks through, and a suggestion
// already recorded in the append-only log within its repeat interval
// comes back as `AlreadySuggested`. Previewing (dashboard, plain
// `--suggestions`) never records; only an explicit record appends to
// the log, so looking never consumes anti-nag state. At most
// `MAX_SUGGESTIONS` are returned, highest priority first.

/// The boundary stated on every suggestion, verbatim, so no shell can
/// present one as an action.
pub const SUGGESTION_BOUNDARY: &str =
    "Suggestion only — nothing is switched, and no setting has been changed.";

/// Bounded set: never more than this many suggestions at once.
pub const MAX_SUGGESTIONS: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuggestionKind {
    /// Start heat earlier (comfort) or later (saving) than the timer.
    HeatStartTiming,
    /// A room predicted cold / at frost risk on the assumed split.
    ColdRoom,
    /// Use a cheap tariff window for pre-heating.
    TariffWindow,
    /// Meter data missing or learning not yet fitted.
    LearningDataGap,
    /// Per-room series missing, or too thin to fit a correction.
    RoomSeriesGap,
    /// A fitted equivalent-gain correction worth typing in (or, at the
    /// bound, worth checking the assumptions instead).
    EquivalentGainCorrection,
    /// A fitted joint radiator/house-share split worth typing in
    /// (slice 13); supersedes the equivalent-gain suggestion, which
    /// cannot say which assumption was wrong.
    RoomShareCorrection,
}

impl SuggestionKind {
    pub fn key(self) -> &'static str {
        match self {
            SuggestionKind::HeatStartTiming => "heat_start_timing",
            SuggestionKind::ColdRoom => "cold_room",
            SuggestionKind::TariffWindow => "tariff_window",
            SuggestionKind::LearningDataGap => "learning_data_gap",
            SuggestionKind::RoomSeriesGap => "room_series_gap",
            SuggestionKind::EquivalentGainCorrection => "equivalent_gain_correction",
            SuggestionKind::RoomShareCorrection => "room_share_correction",
        }
    }
    /// Anti-nag repeat interval per kind: daily-ish for weather-driven
    /// suggestions, weekly/fortnightly for data/tariff ones so they
    /// cannot nag.
    pub fn repeat_after_hours(self) -> f64 {
        match self {
            SuggestionKind::HeatStartTiming => 20.0,
            SuggestionKind::ColdRoom => 24.0,
            SuggestionKind::TariffWindow => 7.0 * 24.0,
            SuggestionKind::LearningDataGap => 7.0 * 24.0,
            SuggestionKind::RoomSeriesGap => 14.0 * 24.0,
            SuggestionKind::EquivalentGainCorrection => 14.0 * 24.0,
            SuggestionKind::RoomShareCorrection => 14.0 * 24.0,
        }
    }
    fn priority(self) -> usize {
        match self {
            SuggestionKind::ColdRoom => 0,
            SuggestionKind::HeatStartTiming => 1,
            SuggestionKind::RoomShareCorrection => 2,
            SuggestionKind::EquivalentGainCorrection => 3,
            SuggestionKind::TariffWindow => 4,
            SuggestionKind::LearningDataGap => 5,
            SuggestionKind::RoomSeriesGap => 6,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuggestionDelivery {
    /// Show now; recording it (explicit `--record`) starts anti-nag.
    ShowNow,
    /// Real, but quiet hours hold it; not recorded, so it can still
    /// show after quiet hours if it is still valid.
    HeldQuietHours,
    /// The same suggestion was recorded within its repeat interval.
    AlreadySuggested,
}

/// One decided suggestion. Title/body are the exact plain-English
/// wording every shell shows; `evidence` is the numbers it was decided
/// on, kept separate so the log can record what was shown and why.
#[derive(Debug, Clone, PartialEq)]
pub struct Suggestion {
    /// Deterministic id: kind key + discriminator (date/room/topic),
    /// so the same suggestion tomorrow is a new id only when the
    /// evidence it is about has actually moved on.
    pub id: String,
    pub kind: SuggestionKind,
    pub delivery: SuggestionDelivery,
    /// Frost-risk rooms and heat-start timing break quiet hours:
    /// holding a heat-start suggestion until quiet hours end would
    /// make it stale before it could ever show. Everything else can
    /// wait until morning, as non-urgent alerts do (7a); a merely
    /// cold room is held.
    pub breaks_quiet_hours: bool,
    pub title: String,
    pub body: String,
    pub evidence: String,
    pub uncertainty_label: String,
    pub valid_from_epoch_hours: f64,
    pub expires_epoch_hours: f64,
    /// Any temperature the suggestion mentions, already clamped to the
    /// controller's 12–22 °C bounds. None when it suggests no setpoint.
    pub suggested_setpoint_c: Option<f64>,
}

impl Suggestion {
    /// The full wording a shell shows, boundary included.
    pub fn full_text(&self) -> String {
        format!(
            "{} — {} Evidence: {} Uncertainty: {}. {}",
            self.title, self.body, self.evidence, self.uncertainty_label, SUGGESTION_BOUNDARY
        )
    }
    pub fn is_expired(&self, now_epoch_hours: f64) -> bool {
        now_epoch_hours > self.expires_epoch_hours
    }
}

/// Whole-house learning status, reduced to what the rules may use.
#[derive(Debug, Clone, PartialEq)]
pub enum SuggestionLearning {
    /// No meter data fitted yet: prior-only model.
    PriorOnly,
    /// Fitted, but not yet earned "fitted" (span/interval/coverage).
    Preliminary {
        span_days: f64,
    },
    Fitted {
        span_days: f64,
    },
}

/// One forecast day reduced to the heat-start evidence.
#[derive(Debug, Clone, PartialEq)]
pub struct SuggestionDay {
    pub date: String,
    pub morning_start: Option<String>,
    pub evening_start: Option<String>,
    pub dumb_indoor_at_wake_c: f64,
    pub dumb_indoor_at_home_c: f64,
    pub outside_min_c: f64,
}

/// One room's predicted cold evidence, from the assumed split run.
#[derive(Debug, Clone, PartialEq)]
pub struct ColdRoomEvidence {
    pub name: String,
    pub min_c: f64,
    pub frost_risk: bool,
    pub hours_at_or_below_frost_c: f64,
    pub setpoint_c: Option<f64>,
    /// Assumed-split time constant (slice 16), from the outlook's
    /// room time constants; None when unknown/no own heat loss.
    /// The cold prediction already ran with the separated
    /// thermal-mass share — this names the rate behind it.
    pub time_constant_hours: Option<f64>,
    pub house_share: Option<f64>,
    pub thermal_mass_share: Option<f64>,
}

/// One fitted equivalent-gain correction (slice 11), with the room's
/// currently assumed gain so the suggestion can name the typed value.
#[derive(Debug, Clone, PartialEq)]
pub struct RoomCorrectionEvidence {
    pub room: String,
    pub correction_w: f64,
    pub interval_w: (f64, f64),
    pub at_bound: bool,
    pub current_gain_w: f64,
}

/// Everything the engine is allowed to look at. Built by
/// `suggestion_inputs_from` from the existing advisory/alerts/learning/
/// tariff/rooms evidence, or directly in tests. No field can switch
/// anything: this is evidence in, wording out.
#[derive(Debug, Clone, PartialEq)]
pub struct SuggestionInputs {
    pub now_epoch_hours: f64,
    /// Local clock hour (Europe/London) for quiet hours.
    pub now_hour_of_day: f64,
    pub comfort_c: f64,
    pub pet_home_alone: bool,
    pub tariff: Tariff,
    /// Quiet-hours settings (reused from alerts, slice 7a).
    pub quiet: AlertSettings,
    pub uncertainty_pct: f64,
    pub uncertainty_label: String,
    pub learning: SuggestionLearning,
    /// Next days' advisory evidence (the engine looks at two).
    pub days: Vec<SuggestionDay>,
    /// Alert kinds currently firing; a cold/dog/frost alert suppresses
    /// the duplicate heat-start suggestion (the alert already says it).
    pub firing_alerts: Vec<AlertKind>,
    pub cold_rooms: Vec<ColdRoomEvidence>,
    pub frost_threshold_c: f64,
    pub room_corrections: Vec<RoomCorrectionEvidence>,
    /// A fitted joint radiator/house-share split (slice 13), when the
    /// identifiability gates passed. When present it supersedes the
    /// equivalent-gain corrections: typing gains alone would paper
    /// over a share error the joint fit has separated out.
    pub room_share_fit: Option<RoomShareFitReport>,
    /// A fitted internal-wall coupling set (slice 14), when its
    /// stricter gates passed. Named in the same suggestion as the
    /// split, because they were fitted together.
    pub room_coupling_fit: Option<RoomCouplingFitReport>,
    /// A fitted heat-loss-vs-thermal-mass separation (slice 15),
    /// when its stricter gates passed. Named in the same suggestion
    /// as the split, because they were fitted together.
    pub room_ua_c_fit: Option<RoomUaCFitReport>,
    /// A per-room export was supplied and assessed (slice 11).
    pub room_series_present: bool,
    /// First "not enough data" reason when a series exists but no
    /// correction could be fitted.
    pub room_series_unfitted_reason: Option<String>,
}

/// Build suggestion inputs from the evidence earlier slices produce.
/// The whole-house model remains the default for advice and alerts;
/// room evidence is the assumed split and is labelled as such in the
/// wording. `room_report` is the slice-11 assessment when a per-room
/// export sits next to the settings, else None.
pub fn suggestion_inputs_from(
    profile: &HouseProfile,
    outlook: &AdvisoryOutlook,
    learned: Option<&LearnedModel>,
    firing_alerts: &[AlertKind],
    room_summaries: &[RoomSummary],
    room_report: Option<&RoomSeriesReport>,
    now_epoch_hours: f64,
) -> SuggestionInputs {
    let learning = match learned {
        None => SuggestionLearning::PriorOnly,
        Some(l) if l.status == "fitted" => SuggestionLearning::Fitted {
            span_days: l.span_days,
        },
        Some(l) => SuggestionLearning::Preliminary {
            span_days: l.span_days,
        },
    };
    let room_corrections = room_report
        .map(|report| {
            report
                .rooms
                .iter()
                .filter_map(|r| {
                    let correction_w = r.correction_w?;
                    let interval_w = r.correction_interval_w?;
                    let matched = r.matched_room.as_deref().unwrap_or(&r.room);
                    let current_gain_w = profile
                        .rooms
                        .iter()
                        .find(|share| share.name == matched)
                        .map(|share| share.internal_gain_w)
                        .unwrap_or(0.0);
                    Some(RoomCorrectionEvidence {
                        room: matched.to_string(),
                        correction_w,
                        interval_w,
                        at_bound: r.correction_at_bound,
                        current_gain_w,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let room_series_unfitted_reason = room_report.and_then(|report| {
        if report.rooms.iter().any(|r| r.correction_w.is_some()) {
            None
        } else {
            report.rooms.iter().find_map(|r| r.reasons.first().cloned())
        }
    });
    SuggestionInputs {
        now_epoch_hours,
        now_hour_of_day: uk_local_hour_of_day(now_epoch_hours),
        comfort_c: profile.comfort_c,
        pet_home_alone: profile.pet_home_alone,
        tariff: profile.tariff.clone(),
        quiet: profile.alerts.clone(),
        uncertainty_pct: outlook.uncertainty_pct,
        uncertainty_label: outlook.uncertainty_label.clone(),
        learning,
        days: outlook
            .days
            .iter()
            .map(|d| SuggestionDay {
                date: d.date.clone(),
                morning_start: d.morning_start.clone(),
                evening_start: d.evening_start.clone(),
                dumb_indoor_at_wake_c: d.dumb_indoor_at_wake_c,
                dumb_indoor_at_home_c: d.dumb_indoor_at_home_c,
                outside_min_c: d.outside_min_c,
            })
            .collect(),
        firing_alerts: firing_alerts.to_vec(),
        cold_rooms: room_summaries
            .iter()
            .map(|s| ColdRoomEvidence {
                name: s.name.clone(),
                min_c: s.min_c,
                frost_risk: s.frost_risk,
                hours_at_or_below_frost_c: s.hours_at_or_below_frost_c,
                setpoint_c: profile
                    .rooms
                    .iter()
                    .find(|share| share.name == s.name)
                    .and_then(|share| share.setpoint_c),
                time_constant_hours: outlook
                    .room_time_constants
                    .iter()
                    .find(|t| t.name == s.name)
                    .and_then(|t| t.tau_hours),
                house_share: profile
                    .rooms
                    .iter()
                    .find(|share| share.name == s.name)
                    .map(|share| share.house_share),
                thermal_mass_share: profile
                    .rooms
                    .iter()
                    .find(|share| share.name == s.name)
                    .map(|share| share.thermal_mass_share),
            })
            .collect(),
        frost_threshold_c: profile.alerts.frost_threshold_c,
        room_corrections,
        room_share_fit: room_report
            .map(|report| report.share_fit.clone())
            .filter(|fit| fit.is_fitted()),
        room_coupling_fit: room_report
            .map(|report| report.coupling_fit.clone())
            .filter(|fit| fit.is_fitted()),
        room_ua_c_fit: room_report
            .map(|report| report.ua_c_fit.clone())
            .filter(|fit| fit.is_fitted()),
        room_series_present: room_report.is_some(),
        room_series_unfitted_reason,
    }
}

fn suggestion_slug(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    out.trim_matches('-').to_string()
}

fn parse_hh_mm(text: &str) -> Option<f64> {
    let (h, m) = text.split_once(':')?;
    let h: f64 = h.trim().parse().ok()?;
    let m: f64 = m.trim().parse().ok()?;
    if (0.0..24.0).contains(&h) && (0.0..60.0).contains(&m) {
        Some(h + m / 60.0)
    } else {
        None
    }
}

/// The decision engine. Pure: same inputs + log in, same suggestions
/// and log entries out. Returns the bounded suggestions (priority
/// order) and the entries the caller should append to the log *only*
/// when it explicitly records — preview callers drop them, so viewing
/// never consumes anti-nag state. Held/already-suggested entries are
/// never in the append list.
pub fn evaluate_suggestions(
    inputs: &SuggestionInputs,
    log: &SuggestionLog,
) -> (Vec<Suggestion>, Vec<SuggestionLogEntry>) {
    let now = inputs.now_epoch_hours;
    let comfort = inputs.comfort_c.clamp(MIN_SETPOINT_C, MAX_SETPOINT_C);
    let mut candidates: Vec<Suggestion> = Vec::new();
    let mut push = |kind: SuggestionKind,
                    discriminator: &str,
                    title: String,
                    body: String,
                    evidence: String,
                    valid_hours: f64,
                    suggested_setpoint_c: Option<f64>,
                    breaks_quiet_hours: bool| {
        candidates.push(Suggestion {
            id: format!("{}:{}", kind.key(), suggestion_slug(discriminator)),
            kind,
            delivery: SuggestionDelivery::ShowNow, // decided below
            breaks_quiet_hours,
            title,
            body,
            evidence,
            uncertainty_label: inputs.uncertainty_label.clone(),
            valid_from_epoch_hours: now,
            expires_epoch_hours: now + valid_hours,
            suggested_setpoint_c: suggested_setpoint_c
                .map(|c| c.clamp(MIN_SETPOINT_C, MAX_SETPOINT_C)),
        });
    };

    // Cold room / frost prompt: coldest room only, on the assumed
    // split. Fires at/below the frost threshold (urgent), or below the
    // 12 °C controller floor — never suggests a temperature outside
    // the 12–22 °C bounds, and never claims a heating fault.
    if let Some(room) = inputs
        .cold_rooms
        .iter()
        .filter(|r| r.min_c.is_finite())
        .min_by(|a, b| a.min_c.partial_cmp(&b.min_c).unwrap())
    {
        // Slice 16: name the cooling rate behind the prediction.
        // The simulation already used the separated thermal-mass
        // share; without this the evidence hid why this room, at
        // this speed. Separated shares are called out explicitly.
        let tau_clause = match (room.time_constant_hours, room.house_share, room.thermal_mass_share)
        {
            (Some(tau), Some(house), Some(mass)) if (mass - house).abs() >= 0.03 => format!(
                "; its assumed time constant is ~{tau:.0} h (thermal-mass share {:.0}% vs heat-loss share {:.0}%, so it {} than the house average)",
                mass * 100.0,
                house * 100.0,
                if mass > house { "cools slower" } else { "cools faster" }
            ),
            (Some(tau), _, _) => {
                format!("; its assumed time constant is ~{tau:.0} h")
            }
            _ => String::new(),
        };
        if room.frost_risk || room.min_c <= inputs.frost_threshold_c {
            push(
                SuggestionKind::ColdRoom,
                &room.name,
                format!("{} predicted at frost risk", room.name),
                format!(
                    "Check the {} radiator is on and the door is not shut against the heat, and keep the house at or above the {:.0} °C frost-protection floor (suggestions stay inside the {:.0}–{:.0} °C controller bounds). This is a prompt to check the room, not a claim about the boiler.",
                    room.name, MIN_SETPOINT_C, MIN_SETPOINT_C, MAX_SETPOINT_C
                ),
                format!(
                    "assumed room split predicts {} down to {:.1} °C, at/below your {:.0} °C frost-risk level for {:.0} h in the forecast week{}; room shares are assumed, not measured",
                    room.name, room.min_c, inputs.frost_threshold_c,
                    room.hours_at_or_below_frost_c, tau_clause
                ),
                48.0,
                Some(MIN_SETPOINT_C),
                true,
            );
        } else if room.min_c < MIN_SETPOINT_C {
            push(
                SuggestionKind::ColdRoom,
                &room.name,
                format!("{} predicted cold", room.name),
                format!(
                    "Consider warming the {} toward {:.0} °C — open its radiator valve, or leave its door open to the heated rooms — rather than raising the whole house. Suggestions stay inside the {:.0}–{:.0} °C controller bounds.",
                    room.name, MIN_SETPOINT_C, MIN_SETPOINT_C, MAX_SETPOINT_C
                ),
                format!(
                    "assumed room split predicts {} down to {:.1} °C in the forecast week{}{}; room shares are assumed, not measured",
                    room.name,
                    room.min_c,
                    room.setpoint_c
                        .map(|sp| format!(" (its reporting setpoint is {sp:.1} °C)"))
                        .unwrap_or_default(),
                    tau_clause
                ),
                48.0,
                Some(MIN_SETPOINT_C),
                false,
            );
        }
    }

    // Heat-start timing: next two days, first checkpoint where the
    // advised start differs from the dumb timer by at least 30 minutes
    // and it matters — earlier when the timer leaves the house more
    // than 1 °C below comfort at wake/home time, later when the house
    // is already warm enough and the timer is heating needlessly.
    // Suppressed when a cold/dog/frost alert is already firing: the
    // alert says the same thing, louder.
    let alert_suppresses = inputs.firing_alerts.iter().any(|k| {
        matches!(
            k,
            AlertKind::HouseCold | AlertKind::DogHomeCold | AlertKind::FrostRisk
        )
    });
    if !alert_suppresses {
        'days: for (day_idx, day) in inputs.days.iter().take(2).enumerate() {
            // (advised start, timer start, checkpoint hour, label, dumb temp)
            let checkpoints = [
                (
                    &day.morning_start,
                    6.0,
                    7.0,
                    "07:00 wake time",
                    day.dumb_indoor_at_wake_c,
                ),
                (
                    &day.evening_start,
                    15.5,
                    16.0,
                    "16:00 home time",
                    day.dumb_indoor_at_home_c,
                ),
            ];
            for (start, timer_start, checkpoint, label, dumb_c) in checkpoints {
                let Some(start_text) = start else { continue };
                let Some(start_hour) = parse_hh_mm(start_text) else {
                    continue;
                };
                // Today's checkpoint already passed: stale, skip it.
                if day_idx == 0 && inputs.now_hour_of_day >= checkpoint {
                    continue;
                }
                if !dumb_c.is_finite() {
                    continue;
                }
                let earlier = start_hour <= timer_start - 0.5 && dumb_c < comfort - 1.0;
                let later = start_hour >= timer_start + 0.5 && dumb_c >= comfort - 0.5;
                if !earlier && !later {
                    continue;
                }
                let timer_text = format!(
                    "{:02}:{:02}",
                    timer_start as u32,
                    ((timer_start % 1.0) * 60.0).round() as u32
                );
                let (title, body) = if earlier {
                    (
                        format!("Start heat at {start_text} on {}", day.date),
                        format!(
                            "Starting heat at {start_text} instead of the timer's {timer_text} is advised to reach about {comfort:.1} °C by {label}{}.",
                            if inputs.pet_home_alone {
                                " (pet home alone in the day)"
                            } else {
                                ""
                            }
                        ),
                    )
                } else {
                    (
                        format!("Heat can start later, {start_text} on {}", day.date),
                        format!(
                            "The house is predicted warm enough that starting heat at {start_text} instead of the timer's {timer_text} should still reach about {comfort:.1} °C by {label}, and use less fuel."
                        ),
                    )
                };
                push(
                    SuggestionKind::HeatStartTiming,
                    &format!("{}-{label}", day.date),
                    title,
                    body,
                    format!(
                        "on the current timer the house is predicted at {dumb_c:.1} °C at {label} on {} (outside down to {:.0} °C); advised start {start_text}",
                        day.date, day.outside_min_c
                    ),
                    48.0,
                    Some(comfort),
                    true, // time-critical: holding it would make it stale
                );
                break 'days;
            }
        }
    }

    // Joint share split worth typing in (slice 13): only when the
    // identifiability gates passed (the builder only carries a
    // fitted report) and the change is material — a share moving at
    // least 3 percentage points, gains at least 75 W, (slice 14) a
    // coupling moving at least 15 W/K, or (slice 15) a thermal-mass
    // share moving at least 3 points from assumed. One suggestion
    // naming every room's typed values, because shares only mean
    // anything together (they sum to 100%). It supersedes the
    // equivalent-gain suggestions below.
    let share_fit_fitted = inputs
        .room_share_fit
        .as_ref()
        .and_then(|fit| fit.fitted.as_ref());
    if let (Some(fit), Some(rooms)) = (&inputs.room_share_fit, share_fit_fitted) {
        let coupling_pairs = inputs
            .room_coupling_fit
            .as_ref()
            .and_then(|fit| fit.fitted.as_ref());
        let material_coupling = coupling_pairs.is_some_and(|pairs| {
            pairs
                .iter()
                .any(|p| (p.conductance_w_per_k - p.assumed_w_per_k).abs() >= 15.0)
        });
        let ua_c_rooms = inputs
            .room_ua_c_fit
            .as_ref()
            .and_then(|fit| fit.fitted.as_ref());
        let material_ua_c = ua_c_rooms.is_some_and(|rooms| {
            rooms
                .iter()
                .any(|r| (r.c_share - r.assumed_c_share).abs() >= 0.03)
        });
        let material = material_coupling
            || material_ua_c
            || rooms.iter().any(|r| {
                (r.house_share - r.assumed_house_share).abs() >= 0.03
                    || (r.radiator_share - r.assumed_radiator_share).abs() >= 0.03
                    || (r.gain_w - r.assumed_gain_w).abs() >= 75.0
            });
        if material {
            let typed: Vec<String> = rooms
                .iter()
                .map(|r| {
                    format!(
                        "{} house {:.0}%{}, radiator {:.0}%, gains {:.0} W{}",
                        r.name,
                        r.house_share * 100.0,
                        // Thermal-mass percentage typed alongside,
                        // from the same joint fit, where separated.
                        ua_c_rooms
                            .and_then(|rooms| rooms.iter().find(|u| u.name == r.name))
                            .map(|u| format!(", thermal mass {:.0}%", u.c_share * 100.0))
                            .unwrap_or_default(),
                        r.radiator_share * 100.0,
                        (r.gain_w / 10.0).round() * 10.0,
                        if (0.0..=2000.0).contains(&r.gain_w) {
                            ""
                        } else {
                            " (gains outside 0–2000 W cannot be typed in — check that sensor instead)"
                        }
                    )
                })
                .collect();
            let coupling_typed = if material_coupling {
                format!(
                    " And type the internal-wall coupling fitted with it: {}.",
                    coupling_pairs
                        .map(|pairs| {
                            pairs
                                .iter()
                                .map(|p| {
                                    format!(
                                        "{}–{} {:.0} W/K",
                                        p.a_name,
                                        p.b_name,
                                        (p.conductance_w_per_k / 5.0).round() * 5.0
                                    )
                                })
                                .collect::<Vec<_>>()
                                .join("; ")
                        })
                        .unwrap_or_default()
                )
            } else {
                String::new()
            };
            push(
                SuggestionKind::RoomShareCorrection,
                "room-split",
                match (material_coupling, material_ua_c) {
                    (true, true) => {
                        "Measured rooms suggest a different room split, coupling and thermal mass"
                            .to_string()
                    }
                    (true, false) => {
                        "Measured rooms suggest a different room split and coupling".to_string()
                    }
                    (false, true) => {
                        "Measured rooms suggest a different room split and thermal mass"
                            .to_string()
                    }
                    (false, false) => {
                        "Measured rooms suggest a different room split".to_string()
                    }
                },
                format!(
                    "If it looks plausible, type this split into the dashboard rooms card: {}.{} Percentages are rescaled to 100% there, so small rounding is fine. It is suggested, never applied for you; re-check with --check-rooms afterwards.",
                    typed.join("; "),
                    coupling_typed
                ),
                format!(
                    "joint radiator/house-share/gain{}{} fit over {} compared half-hours, simulated RMSE {:.2} °C vs {:.2} °C on the assumed split; intervals and identifiability gates are in --check-rooms{}",
                    if material_coupling { "/coupling" } else { "" },
                    if material_ua_c { "/thermal-mass" } else { "" },
                    fit.compared_points,
                    fit.residual_rmse_c.unwrap_or(f64::NAN),
                    fit.assumed_rmse_c.unwrap_or(f64::NAN),
                    if material_coupling {
                        ""
                    } else {
                        ", coupling stayed assumed"
                    }
                ),
                14.0 * 24.0,
                None,
                false,
            );
        }
    }

    // Equivalent-gain corrections worth typing in: only a fitted
    // correction that is material (≥75 W), whose approximate interval
    // excludes zero, and whose typed total stays in the dashboard's
    // 0–2000 W assumption range. At the ±500 W bound the suggestion
    // is to check the assumptions instead — a bigger assumption is
    // likely wrong. Never applied automatically. Suppressed when a
    // joint share fit was earned: it has separated what the
    // equivalent gain could only lump together.
    for corr in if share_fit_fitted.is_some() {
        &[][..]
    } else {
        &inputs.room_corrections[..]
    } {
        if !corr.correction_w.is_finite() || corr.correction_w.abs() < 75.0 {
            continue;
        }
        let (lo, hi) = corr.interval_w;
        if !(lo.is_finite() && hi.is_finite()) || (lo <= 0.0 && hi >= 0.0) {
            continue; // interval includes zero: not earned
        }
        if corr.at_bound {
            push(
                SuggestionKind::EquivalentGainCorrection,
                &corr.room,
                format!("Check the {} room assumptions", corr.room),
                format!(
                    "The fitted correction for {} hit the ±{:.0} W bound, so typing it in would paper over a bigger wrong assumption — check its radiator/house share and sensor position first, then re-check with --check-rooms.",
                    corr.room, MAX_ROOM_GAIN_CORRECTION_W
                ),
                format!(
                    "equivalent gain correction {:+.0} W (approx. interval {:+.0} to {:+.0} W) from the measured per-room series; equivalent means it also absorbs sensor offset or share error",
                    corr.correction_w, lo, hi
                ),
                14.0 * 24.0,
                None,
                false,
            );
            continue;
        }
        let typed = ((corr.current_gain_w + corr.correction_w) / 10.0).round() * 10.0;
        if !(0.0..=2000.0).contains(&typed) {
            continue; // cannot be typed in; points elsewhere
        }
        push(
            SuggestionKind::EquivalentGainCorrection,
            &corr.room,
            format!("{} gains look {:+.0} W out", corr.room, corr.correction_w),
            format!(
                "If it looks plausible, type {:.0} W (currently {:.0} W) into the {} internal gains on the dashboard rooms card. It is suggested, never applied for you.",
                typed, corr.current_gain_w, corr.room
            ),
            format!(
                "equivalent gain correction {:+.0} W (approx. interval {:+.0} to {:+.0} W) fitted from the measured per-room series; equivalent means it also absorbs sensor offset or radiator/heat-loss-share error",
                corr.correction_w, lo, hi
            ),
            14.0 * 24.0,
            None,
            false,
        );
    }

    // Tariff window: only a real time-of-use spread (cheapest at most
    // 70% of dearest and at least 3p/kWh apart) earns a suggestion;
    // a flat tariff suggests nothing.
    if inputs.tariff.is_time_of_use() {
        let cheapest = inputs
            .tariff
            .bands
            .iter()
            .map(|b| b.p_per_kwh)
            .fold(f64::INFINITY, f64::min);
        let dearest = inputs
            .tariff
            .bands
            .iter()
            .map(|b| b.p_per_kwh)
            .fold(f64::NEG_INFINITY, f64::max);
        if dearest - cheapest >= 3.0 && cheapest <= 0.7 * dearest {
            let windows: Vec<String> = inputs
                .tariff
                .bands
                .iter()
                .filter(|b| (b.p_per_kwh - cheapest).abs() < 1e-9)
                .map(|b| {
                    format!(
                        "{}–{}",
                        Tariff::fmt_hour(b.start_hour),
                        Tariff::fmt_hour(b.end_hour)
                    )
                })
                .collect();
            push(
                SuggestionKind::TariffWindow,
                "cheap-window",
                format!("Cheap-rate window {}", windows.join(", ")),
                format!(
                    "Pre-heating toward {comfort:.1} °C in the cheap window ({cheapest:.2}p/kWh vs {dearest:.2}p/kWh) and letting the house coast through the dearer hours is usually cheaper than heating on demand — the 7-day advisory prices each step at the band in force, so compare its effective p/kWh before changing timers."
                ),
                format!("tariff in use: {}", inputs.tariff.describe()),
                7.0 * 24.0,
                Some(comfort),
                false,
            );
        }
    }

    // Learning-data gaps: what would earn a narrower uncertainty.
    match &inputs.learning {
        SuggestionLearning::PriorOnly => push(
            SuggestionKind::LearningDataGap,
            "meter-data",
            "Import meter data so the house can learn itself".to_string(),
            "Predictions are still on the first estimate from setup. Import half-hourly smart-meter data (--import-csv, or connect Bright) and 1–2 weeks of it fits the house's real heat loss; a room-temperature log is what then earns \"fitted\".".to_string(),
            "no fitted whole-house model yet (prior only)".to_string(),
            14.0 * 24.0,
            None,
            false,
        ),
        SuggestionLearning::Preliminary { span_days } => push(
            SuggestionKind::LearningDataGap,
            "earn-fitted",
            "Keep feeding the learning loop".to_string(),
            format!(
                "The house model is preliminary after {span_days:.0} days of meter data. More days (14+ with cold weather) and a room-temperature log merged with --import-csv are what earn \"fitted\" and a narrower uncertainty."
            ),
            format!("learning status preliminary, {span_days:.0} days of meter data fitted"),
            14.0 * 24.0,
            None,
            false,
        ),
        SuggestionLearning::Fitted { .. } => {}
    }
    if !inputs.room_series_present {
        push(
            SuggestionKind::RoomSeriesGap,
            "no-series",
            "Room temperatures would check the room split".to_string(),
            "The room split is still an assumption. Save a per-room sensor export as buildingmanager-rooms-temp.csv next to the settings (or run --check-rooms on one) and the assumed split gets checked against measured rooms.".to_string(),
            "no per-room temperature series supplied".to_string(),
            14.0 * 24.0,
            None,
            false,
        );
    } else if let Some(reason) = &inputs.room_series_unfitted_reason {
        push(
            SuggestionKind::RoomSeriesGap,
            "series-too-thin",
            "Per-room series too thin to fit yet".to_string(),
            format!(
                "A per-room series was supplied but no correction could be fitted yet ({reason}). A longer export with outside/heating context is what earns one — gaps are never interpolated."
            ),
            format!("slice-11 fit gate not met: {reason}"),
            14.0 * 24.0,
            None,
            false,
        );
    }

    // Bounded, priority order, one per id (first wins).
    candidates.sort_by_key(|s| s.kind.priority());
    let mut seen: Vec<String> = Vec::new();
    candidates.retain(|s| {
        if seen.contains(&s.id) {
            false
        } else {
            seen.push(s.id.clone());
            true
        }
    });
    candidates.truncate(MAX_SUGGESTIONS);

    // Anti-nag + quiet hours decide delivery, mirroring 7a: already
    // recorded within the repeat interval, else held in quiet hours
    // (non-urgent only, and not recorded), else show now.
    let in_quiet = inputs.quiet.in_quiet_hours(inputs.now_hour_of_day);
    let mut entries = Vec::new();
    for s in &mut candidates {
        let repeat_due = log
            .last_shown_epoch_hours(&s.id)
            .map(|t| now - t >= s.kind.repeat_after_hours())
            .unwrap_or(true);
        s.delivery = if !repeat_due {
            SuggestionDelivery::AlreadySuggested
        } else if in_quiet && !s.breaks_quiet_hours {
            SuggestionDelivery::HeldQuietHours
        } else {
            SuggestionDelivery::ShowNow
        };
        if s.delivery == SuggestionDelivery::ShowNow {
            entries.push(SuggestionLogEntry {
                id: s.id.clone(),
                kind_key: s.kind.key().to_string(),
                shown_epoch_hours: now,
                expires_epoch_hours: s.expires_epoch_hours,
                title: s.title.clone(),
                evidence: s.evidence.clone(),
            });
        }
    }
    (candidates, entries)
}

/// One append-only log record: what was shown, when, on what evidence.
#[derive(Debug, Clone, PartialEq)]
pub struct SuggestionLogEntry {
    pub id: String,
    pub kind_key: String,
    pub shown_epoch_hours: f64,
    pub expires_epoch_hours: f64,
    pub title: String,
    pub evidence: String,
}

impl SuggestionLogEntry {
    pub fn is_expired(&self, now_epoch_hours: f64) -> bool {
        now_epoch_hours > self.expires_epoch_hours
    }
    fn to_line(&self) -> String {
        let esc = |text: &str| {
            text.replace('\\', "\\\\")
                .replace('\t', "\\t")
                .replace('\n', "\\n")
                .replace('\r', "\\r")
        };
        format!(
            "{}\t{}\t{:.3}\t{:.3}\t{}\t{}",
            esc(&self.id),
            esc(&self.kind_key),
            self.shown_epoch_hours,
            self.expires_epoch_hours,
            esc(&self.title),
            esc(&self.evidence)
        )
    }
    fn from_line(line: &str) -> Option<SuggestionLogEntry> {
        let unesc = |text: &str| -> String {
            let mut out = String::new();
            let mut chars = text.chars();
            while let Some(c) = chars.next() {
                if c == '\\' {
                    match chars.next() {
                        Some('t') => out.push('\t'),
                        Some('n') => out.push('\n'),
                        Some('r') => out.push('\r'),
                        Some('\\') => out.push('\\'),
                        Some(other) => {
                            out.push('\\');
                            out.push(other);
                        }
                        None => out.push('\\'),
                    }
                } else {
                    out.push(c);
                }
            }
            out
        };
        let fields: Vec<&str> = line.split('\t').collect();
        if fields.len() != 6 {
            return None;
        }
        let shown: f64 = fields[2].parse().ok()?;
        let expires: f64 = fields[3].parse().ok()?;
        if !shown.is_finite() || !expires.is_finite() || fields[0].is_empty() {
            return None;
        }
        Some(SuggestionLogEntry {
            id: unesc(fields[0]),
            kind_key: unesc(fields[1]),
            shown_epoch_hours: shown,
            expires_epoch_hours: expires,
            title: unesc(fields[4]),
            evidence: unesc(fields[5]),
        })
    }
}

/// Header written when the shell creates the log file.
pub fn suggestion_log_header() -> &'static str {
    "# BuildingManager suggestion log — append-only record of supervisor\n\
     # suggestions shown (slice 12): id, kind, shown/expires epoch hours,\n\
     # title, evidence. Suggestion only — nothing was switched. Delete\n\
     # this file to reset anti-nag; a corrupt line is skipped, never fatal.\n"
}

/// Lines to append for recorded entries (no header; the shell adds it
/// when creating the file).
pub fn format_suggestion_log_entries(entries: &[SuggestionLogEntry]) -> String {
    entries
        .iter()
        .map(|e| format!("{}\n", e.to_line()))
        .collect()
}

/// The parsed append-only log. Corrupt/missing content never blocks
/// the profile: unparseable lines are counted in `skipped_lines` and
/// ignored (worst case a suggestion repeats once).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SuggestionLog {
    pub entries: Vec<SuggestionLogEntry>,
    pub skipped_lines: usize,
}

impl SuggestionLog {
    pub fn from_text(text: &str) -> SuggestionLog {
        let mut log = SuggestionLog::default();
        for line in text.lines() {
            let line = line.trim_end_matches('\r');
            if line.trim().is_empty() || line.starts_with('#') {
                continue;
            }
            match SuggestionLogEntry::from_line(line) {
                Some(entry) => log.entries.push(entry),
                None => log.skipped_lines += 1,
            }
        }
        log
    }
    pub fn last_shown_epoch_hours(&self, id: &str) -> Option<f64> {
        self.entries
            .iter()
            .filter(|e| e.id == id)
            .map(|e| e.shown_epoch_hours)
            .fold(None, |acc: Option<f64>, t| {
                Some(acc.map_or(t, |a| a.max(t)))
            })
    }
    /// Most recent entries first, for `--suggestions --log` / dashboard.
    pub fn recent(&self, count: usize) -> Vec<&SuggestionLogEntry> {
        self.entries.iter().rev().take(count).collect()
    }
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
            tariff: Tariff::flat(6.5, 30.0, "test tariff"),
            alerts: AlertSettings::default(),
            rooms: sample_room_shares(),
            room_couplings: sample_room_couplings(),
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
        assert_eq!(all[8], WizardStep::Review);
        assert_eq!(all[6], WizardStep::SmartMeter);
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

    #[test]
    fn tariff_flat_price_cap_defaults_are_dated_and_labelled() {
        let gas = Tariff::uk_default_for(Heating::GasBoiler);
        assert_eq!(gas.rate_at(3.0), PRICE_CAP_GAS.0);
        assert_eq!(gas.rate_at(18.0), PRICE_CAP_GAS.0);
        assert!(!gas.is_time_of_use());
        assert!(gas.describe().contains(PRICE_CAP_DEFAULT_PERIOD));
        assert!(gas.describe().contains("edit from your bill"));
        let elec = Tariff::uk_default_for(Heating::HeatPump);
        assert_eq!(elec.rate_at(12.0), PRICE_CAP_ELECTRICITY.0);
        assert_eq!(elec.standing_charge_p_per_day, PRICE_CAP_ELECTRICITY.1);
        // Oil: no cap, no standing charge, said plainly.
        let oil = Tariff::uk_default_for(Heating::OilBoiler);
        assert_eq!(oil.standing_charge_p_per_day, 0.0);
        assert!(oil.label.contains("no price cap"));
        // Standing charge is owed even at zero use.
        assert!((gas.standing_charge_gbp(7.0) - 7.0 * 29.68 / 100.0).abs() < 1e-9);
        assert_eq!(gas.unit_cost_gbp(0.0, 12.0), 0.0);
    }

    #[test]
    fn tariff_time_of_use_bands_wrap_boundaries_and_validation() {
        // Economy-7 style 00:00-07:00 cheap.
        let e7 = Tariff::two_rate(30.0, 12.0, 0.0, 7.0, 54.83, "test E7").unwrap();
        assert!(e7.is_time_of_use());
        assert_eq!(e7.rate_at(0.0), 12.0);
        assert_eq!(e7.rate_at(6.99), 12.0);
        assert_eq!(e7.rate_at(7.0), 30.0); // boundary belongs to day band
        assert_eq!(e7.rate_at(23.5), 30.0);
        assert_eq!(e7.rate_at(24.0), 12.0); // wraps to midnight
        assert_eq!(e7.rate_at(-1.0), 30.0); // wraps to 23:00
        assert!((e7.average_rate_p_per_kwh() - (7.0 * 12.0 + 17.0 * 30.0) / 24.0).abs() < 1e-9);
        // Cheap window wrapping midnight 23:00-06:00.
        let wrap = Tariff::two_rate(30.0, 10.0, 23.0, 6.0, 50.0, "test wrap").unwrap();
        assert_eq!(wrap.rate_at(23.5), 10.0);
        assert_eq!(wrap.rate_at(3.0), 10.0);
        assert_eq!(wrap.rate_at(12.0), 30.0);
        assert!(wrap.describe().contains("23:00"));
        // Negative unit rates (wholesale-linked) are real; nonsense is not.
        assert!(Tariff::flat(-5.0, 50.0, "agile-ish").validate().is_ok());
        assert!(Tariff::flat(25.0, -1.0, "bad").validate().is_err());
        assert!(Tariff::flat(f64::NAN, 50.0, "bad").validate().is_err());
        assert!(Tariff::two_rate(30.0, 12.0, 7.0, 7.0, 50.0, "bad").is_err());
        // Gaps/overlaps in hand-edited bands are refused, not guessed.
        assert!(Tariff::from_settings_bands("0-7:12,8-24:30", 50.0, "gap").is_none());
        assert!(Tariff::from_settings_bands("0-8:12,7-24:30", 50.0, "overlap").is_none());
        assert!(Tariff::from_settings_bands("nonsense", 50.0, "bad").is_none());
    }

    #[test]
    fn tariff_settings_roundtrip_tou_and_legacy_flat() {
        let mut p = stone_house();
        p.heating = Heating::StorageHeaters;
        p.tariff = Tariff::two_rate(30.0, 12.0, 0.0, 7.0, 54.83, "my E7").unwrap();
        let text = p.to_settings();
        assert!(
            text.contains("tariff_bands=0-7:12.0000,7-24:30.0000"),
            "{text}"
        );
        // Legacy keys still written for older builds.
        assert!(text.contains("tariff_p_per_kwh="));
        let back = HouseProfile::from_settings(&text).expect("roundtrip");
        assert_eq!(back.tariff, p.tariff);
        // Pre-slice-6 settings: flat legacy keys load as a flat tariff.
        let old = "postcode=SY23 1AA\nheating=gas\ntariff_p_per_kwh=6.50\nstanding_charge_p_per_day=30.00\n";
        let loaded = HouseProfile::from_settings(old).expect("legacy loads");
        assert_eq!(loaded.tariff.rate_at(12.0), 6.5);
        assert_eq!(loaded.tariff.standing_charge_p_per_day, 30.0);
        assert!(!loaded.tariff.is_time_of_use());
        // No tariff keys at all: dated price-cap default for the fuel.
        let bare = HouseProfile::from_settings("postcode=SY23 1AA\nheating=heatpump\n").unwrap();
        assert_eq!(bare.tariff.rate_at(12.0), PRICE_CAP_ELECTRICITY.0);
        // Corrupt bands fall back to legacy/default instead of failing.
        let corrupt =
            "postcode=SY23 1AA\nheating=gas\ntariff_bands=0-7:12\ntariff_p_per_kwh=6.50\n";
        let loaded = HouseProfile::from_settings(corrupt).expect("fallback loads");
        assert_eq!(loaded.tariff.rate_at(12.0), 6.5);
    }

    #[test]
    fn advisory_cost_includes_standing_and_prices_time_of_use() {
        // Flat tariff: total = fuel x rate + 7 days standing, exactly.
        let p = stone_house(); // flat 6.5p + 30p/day
        let model = ThermalModel::from_profile(&p);
        let outlook = advisory_outlook(&p, &model, &constant_forecast(5.0, 7));
        assert!((outlook.standing_charge_gbp - 2.10).abs() < 1e-9);
        assert!((outlook.advisory_unit_cost_gbp - outlook.advisory_fuel_kwh * 0.065).abs() < 1e-9);
        assert!(
            (outlook.advisory_cost_gbp
                - outlook.advisory_unit_cost_gbp
                - outlook.standing_charge_gbp)
                .abs()
                < 1e-9
        );
        assert!((outlook.advisory_effective_p_per_kwh - 6.5).abs() < 1e-9);
        assert!(
            (outlook.saving_gbp - (outlook.dumb_unit_cost_gbp - outlook.advisory_unit_cost_gbp))
                .abs()
                < 1e-9
        );
        assert!(outlook
            .assumptions
            .iter()
            .any(|a| a.contains("standing charge")));
        // Time-of-use: effective rate sits between cheap and day rates,
        // and is not the flat day rate a single-rate model would claim.
        let mut e7_house = stone_house();
        e7_house.heating = Heating::StorageHeaters;
        e7_house.tariff = Tariff::two_rate(30.0, 12.0, 0.0, 7.0, 54.83, "test E7").unwrap();
        let outlook = advisory_outlook(
            &e7_house,
            &ThermalModel::from_profile(&e7_house),
            &constant_forecast(5.0, 7),
        );
        assert!(outlook.advisory_fuel_kwh > 0.0);
        assert!(
            outlook.advisory_effective_p_per_kwh > 12.0
                && outlook.advisory_effective_p_per_kwh < 30.0,
            "effective {}p",
            outlook.advisory_effective_p_per_kwh
        );
        assert!(outlook
            .notes
            .iter()
            .any(|n| n.contains("Time-of-use tariff")));
        assert!(outlook.tariff_description.contains("00:00"));
        // No heating needed (targets at the 12 °C floor, warm outside):
        // cost is standing charge only, effective rate 0 rather than a
        // divide-by-zero.
        let mut frost_only = p.clone();
        frost_only.comfort_c = 12.0;
        frost_only.night_setback_c = 12.0;
        frost_only.away_c = 12.0;
        frost_only.pet_home_alone = false;
        let warm = advisory_outlook(&frost_only, &model, &constant_forecast(25.0, 7));
        assert_eq!(warm.advisory_fuel_kwh, 0.0);
        assert_eq!(warm.advisory_cost_gbp, warm.standing_charge_gbp);
        assert_eq!(warm.advisory_effective_p_per_kwh, 0.0);
    }

    #[test]
    fn meter_csv_parse_bright_shape_and_honesty_counts() {
        let csv = "\u{feff}timestamp_utc,gas_kwh_30m,elec_kwh_30m,t_out_c\n\
                   2026-12-18T01:00:00+00:00,1.20,0.10,4.0\n\
                   2026-12-18T00:00:00+00:00,,0.08,4.5\n\
                   2026-12-18T01:00:00+00:00,1.30,0.11,4.0\n\
                   2026-12-18T02:00:00+00:00,-1.0,0.10,3.0\n\
                   not-a-time,1.0,0.10,3.0\n";
        let imp = parse_meter_csv(csv).expect("parses");
        assert_eq!(imp.total_rows, 5);
        assert_eq!(imp.rows.len(), 2); // sorted, deduped, corrupt dropped
        assert_eq!(imp.blank_fuel_rows, 1); // blank gas = not reported, not zero
        assert_eq!(imp.duplicate_rows, 1);
        assert_eq!(imp.skipped_rows, 2);
        assert_eq!(imp.rows[0].gas_kwh, None);
        assert_eq!(imp.rows[1].gas_kwh, Some(1.30)); // last duplicate wins
                                                     // Aliases + naive timestamp; missing t_out warns instead of hiding.
        let imp2 = parse_meter_csv("timestamp,gas_kwh,elec_kwh\n2026-12-18 00:30,0.5,0.1\n")
            .expect("aliases parse");
        assert_eq!(imp2.rows[0].gas_kwh, Some(0.5));
        assert!(imp2.warnings.iter().any(|w| w.contains("t_out_c")));
        assert!(parse_meter_csv("").is_err());
        assert!(parse_meter_csv("a,b\n1,2\n").is_err());
        assert_eq!(
            parse_timestamp_minutes("2026-12-18T07:30:00+00:00"),
            parse_timestamp_minutes("2026-12-18 07:30")
        );
        assert_eq!(
            parse_timestamp_minutes("2026-12-18T08:30:00+01:00"),
            parse_timestamp_minutes("2026-12-18T07:30:00Z")
        );
    }

    #[test]
    fn learning_fit_recovers_synthetic_house() {
        let p = stone_house();
        let imp = parse_meter_csv(&synthetic_meter_csv(21)).expect("synthetic parses");
        assert_eq!(imp.rows.len(), 21 * 48);
        let fit = fit_meter_data(&p, &imp).expect("fit succeeds");
        // Known truth UA 210 W/K: recovered within 35%, and the honest
        // 10% profile interval contains the truth (Python self-test rule).
        assert!(
            (fit.model.ua_w_per_k - SYNTHETIC_METER_UA_W_PER_K).abs() / SYNTHETIC_METER_UA_W_PER_K
                < 0.35,
            "UA {}",
            fit.model.ua_w_per_k
        );
        assert!(
            fit.ua_interval_10pct.0 <= SYNTHETIC_METER_UA_W_PER_K
                && SYNTHETIC_METER_UA_W_PER_K <= fit.ua_interval_10pct.1,
            "10% interval {:?}",
            fit.ua_interval_10pct
        );
        assert!(fit.span_days > 20.0 && fit.cold_hours_below_5c >= 48.0);
        assert!(
            fit.fuel_rmse_kwh_30m < 0.6,
            "RMSE {}",
            fit.fuel_rmse_kwh_30m
        );
        // No indoor temperatures in a Bright export: preliminary, and the
        // uncertainty must not claim more than the data earn.
        assert_eq!(fit.status, "preliminary");
        assert!(fit
            .status_reasons
            .iter()
            .any(|r| r.contains("indoor-temperature")));
        assert!(fit.learning.uncertainty_pct >= 12.0);
        assert!(fit.learning.uncertainty_pct < 30.0);
        assert_eq!(fit.daily.len(), 21);
        assert!(fit
            .report_lines()
            .iter()
            .any(|l| l.contains("Advisory only")));
    }

    #[test]
    fn learning_short_data_stays_humble_and_tiny_data_refused() {
        let p = stone_house();
        let imp = parse_meter_csv(&synthetic_meter_csv(3)).unwrap();
        let fit = fit_meter_data(&p, &imp).expect("3 days still fits, humbly");
        assert_eq!(fit.status, "preliminary");
        assert!(fit.learning.uncertainty_pct >= 25.0);
        assert!(fit.learning.label.contains("still learning"));
        assert!(fit.status_reasons.iter().any(|r| r.contains("only 3")));
        let tiny = parse_meter_csv(
            "timestamp_utc,gas_kwh_30m,elec_kwh_30m,t_out_c\n2026-12-18T00:00:00+00:00,1.0,0.1,4.0\n",
        )
        .unwrap();
        let err = fit_meter_data(&p, &tiny).unwrap_err();
        assert!(err.contains("only 1 usable"), "{err}");
        // No outside temperatures: refused with the reason, not fitted blind.
        let no_tout = parse_meter_csv(&synthetic_meter_csv(7).replace(",t_out_c", ",x")).unwrap();
        assert!(fit_meter_data(&p, &no_tout).is_err());
    }

    #[test]
    fn learned_model_feeds_advisory_and_roundtrips() {
        let p = stone_house();
        let imp = parse_meter_csv(&synthetic_meter_csv(21)).unwrap();
        let fit = fit_meter_data(&p, &imp).unwrap();
        let learned = LearnedModel::from_fit(&fit, "synthetic sample CSV");
        let back = LearnedModel::from_settings(&learned.to_settings()).expect("roundtrip");
        assert!((back.model.ua_w_per_k - learned.model.ua_w_per_k).abs() < 0.1);
        assert_eq!(back.label, learned.label);
        assert!(LearnedModel::from_settings("ua_w_per_k=99999\nc_mj_per_k=40\n").is_none());
        // The fitted model visibly changes the 7-day advisory vs the prior,
        // and carries its narrower, earned uncertainty.
        let forecast = synthetic_forecast();
        let prior = advisory_outlook(&p, &ThermalModel::from_profile(&p), &forecast);
        let fitted =
            advisory_outlook_with_learning(&p, &back.model, &forecast, &back.learning_state());
        assert_eq!(prior.uncertainty_pct, 30.0);
        assert!(fitted.uncertainty_pct < prior.uncertainty_pct);
        assert!(fitted.uncertainty_label.contains("meter data"));
        assert!(
            (fitted.advisory_fuel_kwh - prior.advisory_fuel_kwh).abs() > 1.0,
            "prior {:.0} vs fitted {:.0} kWh",
            prior.advisory_fuel_kwh,
            fitted.advisory_fuel_kwh
        );
    }

    // ---- Bright onboarding (slice 4): fixtures shaped like the real
    // Glowmarkt API; no real credentials anywhere near the tests.

    #[test]
    fn bright_auth_body_escapes_and_token_parses() {
        let body = bright_auth_body("user@example.com", "p\"a\\ss\nword");
        assert!(body.contains("user@example.com"));
        assert!(body.contains(r#"p\"a\\ss\nword"#), "{body}");
        assert_eq!(
            parse_bright_token(r#"{"token":"eyJhbGciOi.test","exp":123}"#).unwrap(),
            "eyJhbGciOi.test"
        );
        let err = parse_bright_token(r#"{"message":"Invalid credentials"}"#).unwrap_err();
        assert!(
            err.contains("Invalid credentials") && err.contains("CSV import"),
            "{err}"
        );
        assert!(bright_http_error(401, "{}").contains("rejected the sign-in"));
        assert!(bright_http_error(429, "{}").contains("rate-limiting"));
        assert!(bright_http_error(503, "{}").contains("HTTP 503"));
        assert!(bright_auth_url().starts_with("https://api.glowmarkt.com/"));
        assert!(bright_readings_url(
            "res 1",
            "2026-12-01T00:00:00+00:00",
            "2026-12-02T00:00:00+00:00"
        )
        .contains("period=PT30M"));
    }

    #[test]
    fn bright_discovery_parses_entities_and_resources() {
        let entities = r#"[{"veId":"ve-1","name":"Home"},{"veId":"ve-2","name":"Annex"}]"#;
        assert_eq!(parse_bright_entity_ids(entities), vec!["ve-1", "ve-2"]);
        let detail = r#"{"veId":"ve-1","resources":[
            {"resourceId":"r-gas","classifier":"gas.consumption","name":"gas consumption","baseUnit":"kWh","dataSourceResourceTypeInfo":{"unit":"kWh"}},
            {"resourceId":"r-gas-cost","classifier":"gas.consumption.cost","name":"gas cost"},
            {"resourceId":"r-elec","classifier":"electricity.consumption","name":"electricity consumption","dataSourceUnitInfo":{"unit":"kWh"}}]}"#;
        let resources = parse_bright_resources(detail);
        assert_eq!(resources.len(), 3);
        assert!(resources
            .iter()
            .any(|r| r.classifier == "gas.consumption" && r.id == "r-gas"));
        assert!(resources
            .iter()
            .any(|r| r.classifier == "electricity.consumption"));
        assert!(parse_bright_resources("{}").is_empty());
        assert!(parse_bright_entity_ids("[]").is_empty());
    }

    #[test]
    fn bright_readings_parse_nulls_and_merge_with_archive() {
        let json =
            r#"{"status":"ok","data":[[1767225600,1.20],[1767227400,null],[1767229200,0.0]]}"#;
        let gas = parse_bright_readings(json).unwrap();
        assert_eq!(gas.len(), 3);
        assert_eq!(gas[0].1, Some(1.20));
        assert_eq!(gas[1].1, None); // not reported yet, never zero
        assert_eq!(gas[2].1, Some(0.0));
        assert!(parse_bright_readings("{}").is_err());
        // Merge: elec on the same epochs, hourly temps held flat, a
        // duplicate gas half-hour keeps the last value and is counted.
        let elec = vec![(1767225600, Some(0.10)), (1767227400, Some(0.08))];
        let mut gas2 = gas.clone();
        gas2.push((1767225600, Some(1.30)));
        let hour0 = 1767225600 / 60;
        let temps = vec![(hour0, 4.0), (hour0 + 60, 3.5)];
        let imp = merge_bright_readings(&gas2, &elec, &temps);
        assert_eq!(imp.rows.len(), 3);
        assert_eq!(imp.rows[0].gas_kwh, Some(1.30));
        assert_eq!(imp.rows[0].t_out_c, Some(4.0));
        assert_eq!(imp.rows[1].gas_kwh, None);
        assert_eq!(imp.rows[1].t_out_c, Some(4.0)); // same archive hour
        assert_eq!(imp.rows[2].t_out_c, Some(3.5));
        assert_eq!(imp.blank_fuel_rows, 1);
        assert_eq!(imp.duplicate_rows, 1);
        // Missing archive hours warn, never invent temperatures.
        let imp2 = merge_bright_readings(&gas, &elec, &[]);
        assert!(imp2.rows.iter().all(|r| r.t_out_c.is_none()));
        assert!(imp2.warnings.iter().any(|w| w.contains("archive lags")));
        // Chunks: 45 days -> 31 + 14.
        let chunks = bright_reading_chunks(0, 45 * 1440);
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0].0, "1970-01-01T00:00:00+00:00");
    }

    #[test]
    fn bright_archive_temps_parse_utc() {
        let json = r#"{"hourly_units":{"time":"iso8601","temperature_2m":"°C"},"hourly":{"time":["2026-01-05T00:00","2026-01-05T01:00"],"temperature_2m":[2.5,null]}}"#;
        let temps = parse_open_meteo_archive_temps(json).unwrap();
        assert_eq!(temps.len(), 1); // null hour dropped, not guessed
        assert_eq!(temps[0].1, 2.5);
        assert_eq!(
            temps[0].0,
            parse_timestamp_minutes("2026-01-05T00:00").unwrap()
        );
        assert!(
            open_meteo_archive_utc_url(52.41, -4.08, "2026-01-01", "2026-01-07")
                .contains("timezone=UTC")
        );
    }

    #[test]
    fn bright_credentials_roundtrip_and_redact() {
        let creds = BrightCredentials {
            username: "user@example.com".to_string(),
            password: "correct horse battery staple".to_string(),
        };
        let text = creds.to_settings();
        assert!(text.contains("stored only on this device"));
        let back = BrightCredentials::from_settings(&text).unwrap();
        assert_eq!(back, creds);
        assert!(!format!("{creds:?}").contains("correct horse"));
        assert!(BrightCredentials::from_settings("bright_username=a\n").is_none());
        assert!(
            BrightCredentials::from_settings("bright_username=\nbright_password=x\n").is_none()
        );
    }

    #[test]
    fn bright_merged_data_fits_synthetic_house() {
        // End-to-end in the core: synthetic known-truth CSV -> pretend it
        // arrived as Bright readings + archive temps -> same fit quality.
        let csv = synthetic_meter_csv(21);
        let imp_csv = parse_meter_csv(&csv).unwrap();
        let gas: Vec<(i64, Option<f64>)> = imp_csv
            .rows
            .iter()
            .map(|r| (r.epoch_minutes * 60, r.gas_kwh))
            .collect();
        let elec: Vec<(i64, Option<f64>)> = imp_csv
            .rows
            .iter()
            .map(|r| (r.epoch_minutes * 60, r.elec_kwh))
            .collect();
        let mut temps: Vec<(i64, f64)> = Vec::new();
        for r in &imp_csv.rows {
            let hour = r.epoch_minutes.div_euclid(60) * 60;
            if temps.last().map(|t| t.0) != Some(hour) {
                temps.push((hour, r.t_out_c.unwrap()));
            }
        }
        let imp = merge_bright_readings(&gas, &elec, &temps);
        assert_eq!(imp.rows.len(), imp_csv.rows.len());
        let fit = fit_meter_data(&stone_house(), &imp).expect("bright-merged fit");
        assert!(
            (fit.model.ua_w_per_k - SYNTHETIC_METER_UA_W_PER_K).abs() / SYNTHETIC_METER_UA_W_PER_K
                < 0.35,
            "UA {}",
            fit.model.ua_w_per_k
        );
        assert!(
            fit.ua_interval_10pct.0 <= SYNTHETIC_METER_UA_W_PER_K
                && SYNTHETIC_METER_UA_W_PER_K <= fit.ua_interval_10pct.1
        );
    }
    #[test]
    fn room_temp_parse_merge_and_honesty_counts() {
        // 10-minute cadence, a duplicate, a blank, a Fahrenheit row, junk.
        let csv = "timestamp_utc,room_temp_c\n\
                   2026-01-05T00:10:00+00:00,18.0\n\
                   2026-01-05T00:00:00+00:00,17.0\n\
                   2026-01-05T00:20:00+00:00,19.0\n\
                   2026-01-05T00:20:00+00:00,19.6\n\
                   2026-01-05T01:00:00+00:00,\n\
                   2026-01-05T01:10:00+00:00,68.0\n\
                   2026-01-05T01:20:00+00:00,70.0\n\
                   2026-01-05T01:30:00+00:00,66.0\n\
                   junk,18.0\n";
        let room = parse_room_temp_csv(csv).expect("parses");
        assert_eq!(room.points.len(), 3);
        assert_eq!(room.blank_rows, 1);
        assert_eq!(room.duplicate_rows, 1);
        assert_eq!(room.skipped_rows, 4); // 3 Fahrenheit + junk timestamp
        assert!(room.warnings.iter().any(|w| w.contains("Fahrenheit")));
        assert!(parse_room_temp_csv("a,b\n1,2\n").is_err());
        assert!(parse_room_temp_csv("").is_err());

        let mut imp = parse_meter_csv(
            "timestamp_utc,gas_kwh_30m,elec_kwh_30m,t_out_c,t_in_c\n\
             2026-01-05T00:00:00+00:00,1.0,0.1,3.0,\n\
             2026-01-05T00:30:00+00:00,1.0,0.1,3.0,20.0\n\
             2026-01-05T01:00:00+00:00,0.0,0.1,3.0,\n",
        )
        .unwrap();
        let merge = merge_room_temps(&mut imp, &room);
        // Row 1 averages 17/18/19.6; row 2 keeps its own 20.0; row 3 gap
        // stays unknown — never interpolated.
        assert!((imp.rows[0].t_in_c.unwrap() - 18.2).abs() < 0.01);
        assert_eq!(imp.rows[1].t_in_c, Some(20.0));
        assert_eq!(imp.rows[2].t_in_c, None);
        assert_eq!(merge.matched_rows, 2);
        assert_eq!(merge.already_present_rows, 1);
        assert!((merge.coverage_pct - 66.7).abs() < 0.1);
    }

    #[test]
    fn room_temps_earn_fitted_status_on_synthetic_house() {
        let p = stone_house();
        let mut imp = parse_meter_csv(&synthetic_meter_csv(21)).unwrap();
        let room = parse_room_temp_csv(&synthetic_room_temp_csv(21)).unwrap();
        let merge = merge_room_temps(&mut imp, &room);
        assert_eq!(merge.coverage_pct, 100.0);
        assert_eq!(merge.unmatched_points, 0);
        let fit = fit_meter_data(&p, &imp).expect("fit with room temps");
        assert!(
            (fit.model.ua_w_per_k - SYNTHETIC_METER_UA_W_PER_K).abs() / SYNTHETIC_METER_UA_W_PER_K
                < 0.25,
            "UA {} vs truth {}",
            fit.model.ua_w_per_k,
            SYNTHETIC_METER_UA_W_PER_K
        );
        assert!(
            fit.ua_interval_10pct.0 <= SYNTHETIC_METER_UA_W_PER_K
                && SYNTHETIC_METER_UA_W_PER_K <= fit.ua_interval_10pct.1,
            "10% interval {:?}",
            fit.ua_interval_10pct
        );
        assert_eq!(fit.t_in_coverage_pct, 100.0);
        assert!(
            fit.t_in_rmse_c.unwrap() < 1.0,
            "t_in RMSE {:?}",
            fit.t_in_rmse_c
        );
        // 21 cold days + full indoor coverage earns "fitted" — the same
        // data without room temps stays preliminary (test above).
        assert_eq!(fit.status, "fitted", "reasons: {:?}", fit.status_reasons);
        assert!(fit.learning.label.contains("knows your house"));
        assert!(fit
            .report_lines()
            .iter()
            .any(|l| l.contains("Indoor temperature: measured")));

        // Sparse room log (2 days of 21): coverage gate keeps it humble.
        let mut imp2 = parse_meter_csv(&synthetic_meter_csv(21)).unwrap();
        let sparse = parse_room_temp_csv(&synthetic_room_temp_csv(2)).unwrap();
        merge_room_temps(&mut imp2, &sparse);
        let fit2 = fit_meter_data(&p, &imp2).unwrap();
        assert_eq!(fit2.status, "preliminary");
        assert!(fit2
            .status_reasons
            .iter()
            .any(|r| r.contains("covers only")));
        assert!(fit2.learning.uncertainty_pct >= 12.0);
    }
    // ---- Alerts (slice 7a): decision engine, anti-nag, quiet hours.

    fn alert_inputs(predicted: Option<f64>) -> AlertInputs {
        AlertInputs {
            now_hour_of_day: 12.0, // midday: outside quiet hours
            now_epoch_hours: 500_000.0,
            predicted_min_indoor_c: predicted,
            predicted_min_when: "2026-12-19 05:30".to_string(),
            predicted_occupied_min_c: predicted,
            predicted_occupied_when: "2026-12-19 16:00 (home time)".to_string(),
            outside_min_c: Some(-1.0),
            dog_home: false,
            advisory_start: Some("04:45".to_string()),
            observed_indoor_c: None,
            indoor_trend_c_per_hour: None,
            recent_fuel_kwh_per_hour: None,
            heating_expected_on: false,
            uncertainty_pct: 30.0,
            uncertainty_label: "still learning — estimates ±30%".to_string(),
        }
    }

    #[test]
    fn alerts_cold_dog_frost_and_wording() {
        let settings = AlertSettings::default();
        // Mild prediction: no alerts at all.
        let (alerts, _) =
            evaluate_alerts(&settings, &alert_inputs(Some(17.0)), &AlertState::default());
        assert!(alerts.is_empty());
        // Cold house, nobody home: generic alert, uncertainty + fix shown.
        let (alerts, state) =
            evaluate_alerts(&settings, &alert_inputs(Some(14.2)), &AlertState::default());
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].kind, AlertKind::HouseCold);
        assert_eq!(alerts[0].delivery, AlertDelivery::SendNow);
        assert!(alerts[0].body.contains("14.2 °C"), "{}", alerts[0].body);
        assert!(alerts[0].body.contains("±30%"));
        assert!(alerts[0].body.contains("04:45"));
        assert!(alerts[0].body.contains("nothing is switched"));
        assert!(state.active[AlertKind::HouseCold.index()]);
        // Dog home: the dog alert supersedes generic cold (one cold
        // house, one alert, with the reason that matters).
        let mut dog = alert_inputs(Some(15.5));
        dog.dog_home = true;
        let (alerts, _) = evaluate_alerts(&settings, &dog, &AlertState::default());
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].kind, AlertKind::DogHomeCold);
        assert!(alerts[0].title.contains("dog home"));
        // Frost: urgent, reported alongside the cold alert.
        let (alerts, _) =
            evaluate_alerts(&settings, &alert_inputs(Some(6.5)), &AlertState::default());
        assert_eq!(alerts.len(), 2);
        assert_eq!(alerts[0].kind, AlertKind::FrostRisk);
        assert!(alerts[0].kind.urgent());
        assert!(alerts[0].body.contains("pipes"));
        // Disabled: silence, whatever the prediction.
        let off = AlertSettings {
            enabled: false,
            ..AlertSettings::default()
        };
        let (alerts, _) = evaluate_alerts(&off, &alert_inputs(Some(2.0)), &AlertState::default());
        assert!(alerts.is_empty());
        // No prediction (no forecast): no invented alert.
        let (alerts, _) = evaluate_alerts(&settings, &alert_inputs(None), &AlertState::default());
        assert!(alerts.is_empty());
    }

    #[test]
    fn alerts_quiet_hours_hold_non_urgent_frost_breaks_through() {
        let settings = AlertSettings::default(); // quiet 22:30-07:00
        assert!(settings.in_quiet_hours(23.0));
        assert!(settings.in_quiet_hours(3.0));
        assert!(!settings.in_quiet_hours(7.0));
        assert!(!settings.in_quiet_hours(12.0));
        assert!(!settings.in_quiet_hours(22.0));
        // Equal start/end disables quiet hours.
        let no_quiet = AlertSettings {
            quiet_start_hour: 0.0,
            quiet_end_hour: 0.0,
            ..AlertSettings::default()
        };
        assert!(!no_quiet.in_quiet_hours(3.0));

        let mut night = alert_inputs(Some(14.0));
        night.now_hour_of_day = 2.0;
        let (alerts, state) = evaluate_alerts(&settings, &night, &AlertState::default());
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].delivery, AlertDelivery::HeldQuietHours);
        // Held is not sent: episode not marked, so after quiet hours
        // the same cold house alerts properly.
        assert!(!state.active[AlertKind::HouseCold.index()]);
        assert_eq!(
            state.last_sent_epoch_hours[AlertKind::HouseCold.index()],
            None
        );
        let mut morning = night.clone();
        morning.now_hour_of_day = 7.5;
        morning.now_epoch_hours += 5.5;
        let (alerts, _) = evaluate_alerts(&settings, &morning, &state);
        assert_eq!(alerts[0].delivery, AlertDelivery::SendNow);
        // Frost at 2am breaks through.
        let mut frost_night = alert_inputs(Some(6.0));
        frost_night.now_hour_of_day = 2.0;
        let (alerts, _) = evaluate_alerts(&settings, &frost_night, &AlertState::default());
        let frost = alerts
            .iter()
            .find(|a| a.kind == AlertKind::FrostRisk)
            .unwrap();
        assert_eq!(frost.delivery, AlertDelivery::SendNow);
        let cold = alerts
            .iter()
            .find(|a| a.kind == AlertKind::HouseCold)
            .unwrap();
        assert_eq!(cold.delivery, AlertDelivery::HeldQuietHours);
    }

    #[test]
    fn alerts_hysteresis_and_debounce_do_not_nag() {
        let settings = AlertSettings::default(); // repeat 6h, hysteresis 1C
        let mut inputs = alert_inputs(Some(16.0)); // below 17 C threshold
        let (alerts, state) = evaluate_alerts(&settings, &inputs, &AlertState::default());
        assert_eq!(alerts[0].delivery, AlertDelivery::SendNow);
        // Same cold house an hour later: already alerted, no nag.
        inputs.now_epoch_hours += 1.0;
        let (alerts, state) = evaluate_alerts(&settings, &inputs, &state);
        assert_eq!(alerts[0].delivery, AlertDelivery::AlreadyAlerted);
        // Still cold after the repeat interval: one reminder.
        inputs.now_epoch_hours += 6.0;
        let (alerts, state) = evaluate_alerts(&settings, &inputs, &state);
        assert_eq!(alerts[0].delivery, AlertDelivery::SendNow);
        // Recovery into the hysteresis band (17.5: above threshold,
        // below threshold+1) does not clear the episode...
        inputs.predicted_min_indoor_c = Some(17.5);
        inputs.predicted_occupied_min_c = Some(17.5);
        inputs.now_epoch_hours += 1.0;
        let (alerts, state) = evaluate_alerts(&settings, &inputs, &state);
        assert!(alerts.is_empty());
        assert!(state.active[AlertKind::HouseCold.index()]);
        // ...so dipping cold again is the same episode (debounced),
        inputs.predicted_min_indoor_c = Some(16.5);
        inputs.predicted_occupied_min_c = Some(16.5);
        inputs.now_epoch_hours += 1.0;
        let (alerts, state) = evaluate_alerts(&settings, &inputs, &state);
        assert_eq!(alerts[0].delivery, AlertDelivery::AlreadyAlerted);
        // while a real recovery (past threshold+hysteresis) clears it
        // and the next cold spell alerts as a new episode at once.
        inputs.predicted_min_indoor_c = Some(18.5);
        inputs.predicted_occupied_min_c = Some(18.5);
        let (alerts, state) = evaluate_alerts(&settings, &inputs, &state);
        assert!(alerts.is_empty());
        assert!(!state.active[AlertKind::HouseCold.index()]);
        inputs.predicted_min_indoor_c = Some(16.0);
        inputs.predicted_occupied_min_c = Some(16.0);
        inputs.now_epoch_hours += 0.5;
        let (alerts, _) = evaluate_alerts(&settings, &inputs, &state);
        assert_eq!(alerts[0].delivery, AlertDelivery::SendNow);
    }

    #[test]
    fn alerts_heating_failure_signature_needs_evidence() {
        let settings = AlertSettings::default();
        let mut inputs = alert_inputs(Some(17.0)); // forecast fine
        inputs.heating_expected_on = true;
        inputs.observed_indoor_c = Some(15.0);
        inputs.indoor_trend_c_per_hour = Some(-0.6);
        inputs.recent_fuel_kwh_per_hour = Some(0.01);
        let (alerts, state) = evaluate_alerts(&settings, &inputs, &AlertState::default());
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].kind, AlertKind::HeatingFailureSuspected);
        assert!(
            alerts[0].body.contains("not a diagnosis"),
            "{}",
            alerts[0].body
        );
        assert!(alerts[0].body.contains("meter data lagging"));
        // Any missing series: no claim. Fuel flowing: no claim.
        // Temperature holding: no claim. Heating not expected: no claim.
        for mutate in [
            |i: &mut AlertInputs| i.recent_fuel_kwh_per_hour = None,
            |i: &mut AlertInputs| i.indoor_trend_c_per_hour = None,
            |i: &mut AlertInputs| i.observed_indoor_c = None,
            |i: &mut AlertInputs| i.recent_fuel_kwh_per_hour = Some(2.5),
            |i: &mut AlertInputs| i.indoor_trend_c_per_hour = Some(0.1),
            |i: &mut AlertInputs| i.heating_expected_on = false,
        ] {
            let mut variant = inputs.clone();
            mutate(&mut variant);
            let (alerts, _) = evaluate_alerts(&settings, &variant, &AlertState::default());
            assert!(alerts.is_empty(), "{variant:?}");
        }
        // Fuel resumes: episode clears.
        let mut recovered = inputs.clone();
        recovered.recent_fuel_kwh_per_hour = Some(3.0);
        recovered.indoor_trend_c_per_hour = Some(0.4);
        let (alerts, state) = evaluate_alerts(&settings, &recovered, &state);
        assert!(alerts.is_empty());
        assert!(!state.active[AlertKind::HeatingFailureSuspected.index()]);
    }

    #[test]
    fn alerts_settings_roundtrip_legacy_and_corrupt() {
        let mut p = stone_house();
        p.alerts = AlertSettings {
            enabled: true,
            cold_threshold_c: 14.5,
            dog_home_threshold_c: 16.5,
            frost_threshold_c: 6.0,
            quiet_start_hour: 23.0,
            quiet_end_hour: 6.5,
            repeat_after_hours: 4.0,
            hysteresis_c: 1.5,
        };
        let text = p.to_settings();
        assert!(text.contains("alert_cold_threshold_c=14.5"), "{text}");
        assert!(text.contains("alert_quiet_start_hour=23.00"));
        let back = HouseProfile::from_settings(&text).expect("roundtrip");
        assert_eq!(back.alerts, p.alerts);
        // Pre-slice-7 settings (no alert keys): defaults, alerts on.
        let legacy = "postcode=SY23 1AA\nbedrooms=3\ncomfort_c=20.5\n";
        let loaded = HouseProfile::from_settings(legacy).expect("legacy loads");
        assert_eq!(loaded.alerts, AlertSettings::default());
        // Corrupt values clamp/default; profile still loads.
        let corrupt = "postcode=SY23 1AA\nalerts_enabled=true\nalert_cold_threshold_c=999\nalert_frost_threshold_c=-50\nalert_repeat_after_hours=0\nalert_quiet_start_hour=25.5\nalert_hysteresis_c=banana\n";
        let loaded = HouseProfile::from_settings(corrupt).expect("corrupt loads");
        assert_eq!(loaded.alerts.cold_threshold_c, 22.0);
        assert_eq!(loaded.alerts.frost_threshold_c, 0.0);
        assert_eq!(loaded.alerts.repeat_after_hours, 0.5);
        assert_eq!(loaded.alerts.quiet_start_hour, 1.5); // wraps into the day
        assert_eq!(
            loaded.alerts.hysteresis_c,
            AlertSettings::default().hysteresis_c
        );
        assert!(loaded.alerts.describe().contains("quiet"));
        let off = AlertSettings {
            enabled: false,
            ..AlertSettings::default()
        };
        assert_eq!(off.describe(), "alerts off");
    }

    #[test]
    fn alerts_from_outlook_and_uk_clock_and_state_roundtrip() {
        // Stone house, dog home, cold snap: inputs come from the real
        // advisory outlook (timer low point), uncertainty carried over.
        let p = stone_house();
        let model = ThermalModel::from_profile(&p);
        let outlook = advisory_outlook(&p, &model, &constant_forecast(-2.0, 7));
        // 2026-12-18 12:00 UTC = 12:00 London (winter).
        let noon_winter = days_from_civil(2026, 12, 18) as f64 * 24.0 + 12.0;
        let inputs = alert_inputs_from_outlook(&p, &outlook, noon_winter);
        assert!(inputs.dog_home);
        assert_eq!(inputs.now_hour_of_day, 12.0);
        assert_eq!(inputs.uncertainty_pct, 30.0);
        let predicted = inputs.predicted_min_indoor_c.expect("timer low point");
        // Daily low sits at the 16 C pet floor (by design); the
        // occupied-time low (16:00 home, ~16.6 C at -2 C outside) is
        // what the dog-home alert decides on.
        assert!(
            (predicted - 16.0).abs() < 0.2,
            "timer daily low {predicted}"
        );
        let occupied = inputs.predicted_occupied_min_c.expect("occupied low");
        assert!(occupied < 17.0, "cold-snap occupied low {occupied}");
        assert!(inputs.predicted_occupied_when.contains("home time"));
        assert!(!inputs.predicted_min_when.is_empty());
        assert_eq!(inputs.outside_min_c, Some(-2.0));
        // No observed series in the forecast path: no failure claim.
        assert!(inputs.recent_fuel_kwh_per_hour.is_none());
        let (alerts, _) = evaluate_alerts(&p.alerts, &inputs, &AlertState::default());
        assert!(
            alerts.iter().any(|a| a.kind == AlertKind::DogHomeCold),
            "{alerts:?}"
        );
        // Daily low points are sane and ordered advisory >= timer-ish.
        for d in &outlook.days {
            assert!(d.dumb_min_indoor_c.is_finite() && !d.dumb_min_when.is_empty());
            assert!(d.advisory_min_indoor_c >= d.dumb_min_indoor_c - 0.5);
        }
        // UK clock: BST in July (+1), GMT in December, clock-change
        // Sundays handled (29 Mar / 25 Oct 2026).
        let july = days_from_civil(2026, 7, 1) as f64 * 24.0 + 12.0;
        assert_eq!(uk_local_hour_of_day(july), 13.0);
        let bst_start = days_from_civil(2026, 3, 29) as f64 * 24.0 + 0.5;
        assert_eq!(uk_local_hour_of_day(bst_start), 0.5);
        assert_eq!(uk_local_hour_of_day(bst_start + 1.0), 2.5); // clocks jump
        let bst_end = days_from_civil(2026, 10, 25) as f64 * 24.0 + 0.5;
        assert_eq!(uk_local_hour_of_day(bst_end), 1.5);
        assert_eq!(uk_local_hour_of_day(bst_end + 1.0), 1.5); // hour repeats
                                                              // Anti-nag state round-trips; corrupt state is simply empty.
        let mut state = AlertState::default();
        state.active[AlertKind::DogHomeCold.index()] = true;
        state.last_sent_epoch_hours[AlertKind::DogHomeCold.index()] = Some(500_000.25);
        let back = AlertState::from_settings(&state.to_settings());
        assert_eq!(back, state);
        assert_eq!(AlertState::from_settings("nonsense"), AlertState::default());
    }

    // ---- Observed series (slice 8a): read-only ingestion feeding the
    // slice-7a heating-failure signature. No vendor account/control.

    fn observed_now() -> i64 {
        // 2026-12-18 18:00 UTC (London winter: timer on, not quiet).
        days_from_civil(2026, 12, 18) * 1440 + 18 * 60
    }

    fn observed_csv(end: i64, heating: Option<bool>, fuel_kwh_30m: f64) -> String {
        let mut out = String::from("timestamp_utc,indoor_c,heating_on,fuel_kwh_30m,setpoint_c\n");
        for i in 0..=6i64 {
            out.push_str(&format!(
                "{},{:.1},{},{:.2},20.0\n",
                format_epoch_minutes(end - (6 - i) * 30),
                17.0 - 0.3 * i as f64,
                heating.map(|h| h.to_string()).unwrap_or_default(),
                fuel_kwh_30m
            ));
        }
        out
    }

    #[test]
    fn observed_csv_parse_validation_and_counts() {
        let csv = "# thermostat export\n\
            timestamp_utc,indoor_c,heating_on,fuel_kwh,setpoint_c\n\
            2026-12-18T15:00:00+00:00,17.0,true,,20.0\n\
            2026-12-18T15:30:00+00:00,16.7,on,0.01,20.0\n\
            2026-12-18T16:00:00+00:00,16.4,1,0.01,20.0\n\
            2026-12-18T16:00:00+00:00,,,,20.5\n\
            2026-12-18T16:30:00+00:00,,,,\n\
            2026-12-18T17:00:00+00:00,68.0,true,0.01,20.0\n\
            2026-12-18T17:30:00+00:00,15.5,yes,0.01,20.0\n\
            not-a-time,15.0,true,0.01,20.0\n\
            2026-12-18T18:00:00+00:00,15.2,true,-1,20.0\n";
        let imp = parse_observed_csv(csv).expect("parses");
        assert_eq!(imp.source_format, "CSV");
        assert_eq!(imp.total_rows, 9);
        assert_eq!(imp.blank_rows, 1);
        assert_eq!(imp.duplicate_rows, 1);
        assert_eq!(imp.skipped_rows, 1); // bad timestamp only
        assert_eq!(imp.points.len(), 6);
        // Interval fuel: 0.01 kWh over 30 min = 0.02 kWh/h.
        assert_eq!(imp.points[1].fuel_kwh_per_hour, Some(0.02));
        assert_eq!(imp.points[1].heating_on, Some(true));
        // Duplicate merged field-wise: indoor kept, setpoint updated.
        assert_eq!(imp.points[2].indoor_c, Some(16.4));
        assert_eq!(imp.points[2].setpoint_c, Some(20.5));
        // Fahrenheit-looking indoor dropped, row kept on heating/fuel.
        assert_eq!(imp.points[3].indoor_c, None);
        assert_eq!(imp.points[3].heating_on, Some(true));
        // Negative fuel dropped as unknown, never treated as zero.
        assert_eq!(imp.points[5].fuel_kwh_per_hour, None);
        assert!(
            imp.warnings.iter().any(|w| w.contains("dropped")),
            "{:?}",
            imp.warnings
        );
        assert!(imp.summary_line().contains("6 usable points"));

        // Aliases + half-hour fuel + epoch-seconds timestamp.
        let epoch_s = observed_now() * 60;
        let alias =
            format!("timestamp,room_temp_c,calling_for_heat,gas_kwh_30m\n{epoch_s},15.0,off,1.5\n");
        let imp = parse_observed(&alias).expect("aliases parse");
        assert_eq!(imp.points[0].epoch_minutes, observed_now());
        assert_eq!(imp.points[0].fuel_kwh_per_hour, Some(3.0));
        assert_eq!(imp.points[0].heating_on, Some(false));

        assert!(parse_observed_csv("").is_err());
        assert!(parse_observed_csv("a,b\n1,2\n").is_err());
        assert!(parse_observed_csv("timestamp_utc,other\n2026-12-18T18:00:00Z,1\n").is_err());
    }

    #[test]
    fn observed_json_shapes_and_errors() {
        let now = observed_now();
        // Wrapper shape (the synthetic JSON), metadata object ignored.
        let imp = parse_observed(&synthetic_observed_json(now)).expect("wrapper parses");
        assert_eq!(imp.source_format, "JSON");
        assert_eq!(imp.points.len(), 7);
        assert_eq!(imp.points[6].indoor_c, Some(15.2));
        assert_eq!(imp.points[6].heating_on, Some(true));
        assert_eq!(imp.points[6].fuel_kwh_per_hour, Some(0.02));

        // Bare array, string/number heating, interval fuel.
        let array = "[{\"timestamp_utc\":\"2026-12-18T17:30:00Z\",\"indoor_c\":15.5,\"heating_on\":\"on\",\"fuel_kwh\":0.01},\
                      {\"timestamp_utc\":\"2026-12-18T18:00:00Z\",\"indoor_c\":15.2,\"heating_on\":1,\"fuel_kwh\":0.01}]";
        let imp = parse_observed_json(array).expect("array parses");
        assert_eq!(imp.points.len(), 2);
        assert_eq!(imp.points[1].fuel_kwh_per_hour, Some(0.02));

        // Newline-delimited objects.
        let ndjson =
            "{\"timestamp_utc\":\"2026-12-18T18:00:00Z\",\"indoor_c\":15.2,\"heating_on\":false}\n";
        let imp = parse_observed_json(ndjson).expect("ndjson parses");
        assert_eq!(imp.points[0].heating_on, Some(false));

        assert!(parse_observed_json("").is_err());
        assert!(parse_observed_json("{\"source\":\"x\"}").is_err());
        assert!(parse_observed_json("[{\"timestamp_utc\":\"nope\",\"indoor_c\":15}]").is_err());
    }

    #[test]
    fn observed_evidence_triggers_failure_prompt_anti_nag_intact() {
        let now = observed_now();
        let imp = parse_observed(&synthetic_observed_csv(now)).unwrap();
        let evidence = observed_evidence(&imp, now);
        assert!(evidence.sufficient_for_failure_check(), "{evidence:?}");
        assert_eq!(evidence.observed_indoor_c, Some(15.2));
        assert!(evidence.indoor_trend_c_per_hour.unwrap() < -0.5);
        assert!(evidence.recent_fuel_kwh_per_hour.unwrap() < 0.05);
        assert!(evidence.heating_expected_on);
        assert!(evidence.heating_source.contains("calling for heat"));
        assert!(evidence
            .summary_lines()
            .iter()
            .any(|l| l.contains("never a diagnosis")));

        // End to end into the 7a engine, at 2am: urgent, breaks quiet
        // hours, prompt-to-check wording; immediate re-check anti-nagged.
        let mut inputs = alert_inputs(Some(17.0)); // forecast itself fine
        inputs.now_hour_of_day = 2.0;
        apply_observed_evidence(&mut inputs, &evidence);
        let (alerts, state) =
            evaluate_alerts(&AlertSettings::default(), &inputs, &AlertState::default());
        assert_eq!(alerts.len(), 1, "{alerts:?}");
        assert_eq!(alerts[0].kind, AlertKind::HeatingFailureSuspected);
        assert_eq!(alerts[0].delivery, AlertDelivery::SendNow);
        assert!(alerts[0].body.contains("not a diagnosis"));
        inputs.now_epoch_hours += 1.0;
        let (alerts, _) = evaluate_alerts(&AlertSettings::default(), &inputs, &state);
        assert_eq!(alerts[0].delivery, AlertDelivery::AlreadyAlerted);

        // Fuel actually flowing: checked, and no prompt.
        let imp = parse_observed(&observed_csv(now, Some(true), 2.0)).unwrap();
        let evidence = observed_evidence(&imp, now);
        assert!(evidence.sufficient_for_failure_check());
        let mut inputs = alert_inputs(Some(17.0));
        apply_observed_evidence(&mut inputs, &evidence);
        let (alerts, _) =
            evaluate_alerts(&AlertSettings::default(), &inputs, &AlertState::default());
        assert!(alerts.is_empty(), "{alerts:?}");

        // Thermostat not calling for heat (timer would say on at 18:00):
        // fresh heating-off wins, no prompt.
        let imp = parse_observed(&observed_csv(now, Some(false), 0.01)).unwrap();
        let evidence = observed_evidence(&imp, now);
        assert!(!evidence.heating_expected_on);
        let mut inputs = alert_inputs(Some(17.0));
        apply_observed_evidence(&mut inputs, &evidence);
        let (alerts, _) =
            evaluate_alerts(&AlertSettings::default(), &inputs, &AlertState::default());
        assert!(alerts.is_empty(), "{alerts:?}");
    }

    #[test]
    fn observed_evidence_honesty_gates_stale_sparse_future() {
        let now = observed_now();
        // Stale export (yesterday's signature): no current claim.
        let imp = parse_observed(&synthetic_observed_csv(now - 24 * 60)).unwrap();
        let evidence = observed_evidence(&imp, now);
        assert!(!evidence.sufficient_for_failure_check());
        assert!(evidence.observed_indoor_c.is_none());
        assert!(
            evidence.notes.iter().any(|n| n.contains("too stale")),
            "{:?}",
            evidence.notes
        );
        let mut inputs = alert_inputs(Some(17.0));
        apply_observed_evidence(&mut inputs, &evidence);
        let (alerts, _) =
            evaluate_alerts(&AlertSettings::default(), &inputs, &AlertState::default());
        assert!(alerts.is_empty());

        // Sparse: only two indoor readings, so no trend, no signature.
        let sparse = format!(
            "timestamp_utc,indoor_c,heating_on,fuel_kwh_30m\n{},{:.1},true,0.01\n{},{:.1},true,0.01\n",
            format_epoch_minutes(now - 30),
            15.5,
            format_epoch_minutes(now),
            15.2
        );
        let evidence = observed_evidence(&parse_observed(&sparse).unwrap(), now);
        assert!(evidence.indoor_trend_c_per_hour.is_none());
        assert!(!evidence.sufficient_for_failure_check());
        assert!(
            evidence.notes.iter().any(|n| n.contains("trend")),
            "{:?}",
            evidence.notes
        );

        // One fuel reading could be meter lag: not enough.
        let mut one_fuel = String::from("timestamp_utc,indoor_c,heating_on,fuel_kwh_30m\n");
        for i in 0..=6i64 {
            one_fuel.push_str(&format!(
                "{},{:.1},true,{}\n",
                format_epoch_minutes(now - (6 - i) * 30),
                17.0 - 0.3 * i as f64,
                if i == 6 { "0.01" } else { "" }
            ));
        }
        let evidence = observed_evidence(&parse_observed(&one_fuel).unwrap(), now);
        assert!(evidence.recent_fuel_kwh_per_hour.is_none());
        assert!(
            evidence.notes.iter().any(|n| n.contains("meter lag")),
            "{:?}",
            evidence.notes
        );

        // Future-timestamped points are ignored, not trusted.
        let imp = parse_observed(&synthetic_observed_csv(now + 24 * 60)).unwrap();
        let evidence = observed_evidence(&imp, now);
        assert!(!evidence.sufficient_for_failure_check());
        assert!(
            evidence.notes.iter().any(|n| n.contains("future")),
            "{:?}",
            evidence.notes
        );
    }

    #[test]
    fn observed_timer_fallback_and_committed_sample() {
        let now = observed_now(); // 18:00 London, timer on
        assert!(dumb_timer_heating_expected(18.0));
        assert!(!dumb_timer_heating_expected(12.0));
        // No heating-on series: timer schedule supplies expectation,
        // stated as such, and the signature can still be checked.
        let imp = parse_observed(&observed_csv(now, None, 0.01)).unwrap();
        let evidence = observed_evidence(&imp, now);
        assert_eq!(evidence.heating_on, None);
        assert!(evidence.heating_expected_on);
        assert!(evidence.heating_source.contains("timer schedule"));
        assert!(evidence.sufficient_for_failure_check());

        // The committed sample file stays parseable and, at its own end
        // time, carries the signature (it is stale by design later —
        // `--sample-observed` generates a fresh one).
        let sample = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../scenarios/observed_example.csv"
        ))
        .expect("committed sample exists");
        let imp = parse_observed(&sample).expect("sample parses");
        let end = imp.points.last().unwrap().epoch_minutes;
        let evidence = observed_evidence(&imp, end);
        assert!(evidence.sufficient_for_failure_check(), "{evidence:?}");
        assert!(evidence.heating_expected_on);
    }
    // ------------------------------------------------ slice 9a multi-room

    fn two_room(share_a: f64, coupling: f64) -> MultiRoomModel {
        let room = |name: &str, share: f64| Room {
            name: name.to_string(),
            ua_w_per_k: 50.0,
            c_j_per_k: 10.0e6,
            heating_share: share,
            internal_gain_w: 0.0,
            setpoint_c: Some(20.0),
        };
        MultiRoomModel {
            rooms: vec![room("Heated", share_a), room("Other", 1.0 - share_a)],
            couplings: vec![RoomCoupling {
                a: 0,
                b: 1,
                conductance_w_per_k: coupling,
            }],
        }
    }

    #[test]
    fn multi_room_two_room_steady_state_and_unheated_lag() {
        // Known truth: UA 50+50 W/K, coupling 50 W/K, all heat into
        // room A, outside 0 °C, Q = 2000 W. Balance equations give
        // T_B = T_A/2 and 75*T_A = 2000, so A = 26.67, B = 13.33 °C.
        let m = two_room(1.0, 50.0);
        let ss = m.steady_state_c(0.0, 2000.0).unwrap();
        assert!((ss[0] - 26.6667).abs() < 0.001, "{ss:?}");
        assert!((ss[1] - 13.3333).abs() < 0.001, "{ss:?}");
        // 30 days hourly from 10/10 approaches the same steady state,
        // and the unheated room lags the heated one throughout warm-up.
        let sim = m
            .simulate(&[10.0, 10.0], &vec![0.0; 720], &vec![2000.0; 720], 1.0)
            .unwrap();
        for t in &sim.temps_c[1..] {
            assert!(t[1] < t[0], "unheated room must lag: {t:?}");
        }
        let end = sim.temps_c.last().unwrap();
        assert!((end[0] - ss[0]).abs() < 0.05, "{end:?} vs {ss:?}");
        assert!((end[1] - ss[1]).abs() < 0.05, "{end:?} vs {ss:?}");
        // Equal radiator shares + equal rooms => equal temperatures,
        // and coupling cancels: T = Q / UA_total = 2000/100 = 20 °C.
        let even = two_room(0.5, 50.0).steady_state_c(0.0, 2000.0).unwrap();
        assert!(
            (even[0] - 20.0).abs() < 0.001 && (even[1] - 20.0).abs() < 0.001,
            "{even:?}"
        );
    }

    #[test]
    fn multi_room_coupling_moves_heat_the_right_way_and_conserves_energy() {
        // No heating, outside = cold room's temperature: without
        // coupling the cold room stays put; with coupling it warms at
        // the hot room's expense.
        let coupled = two_room(0.5, 50.0)
            .step(&[20.0, 10.0], 10.0, 0.0, 1.0)
            .unwrap();
        let uncoupled = two_room(0.5, 0.0)
            .step(&[20.0, 10.0], 10.0, 0.0, 1.0)
            .unwrap();
        assert!(
            coupled[1] > uncoupled[1] + 0.1,
            "{coupled:?} vs {uncoupled:?}"
        );
        assert!(coupled[0] < uncoupled[0], "{coupled:?} vs {uncoupled:?}");
        assert!((uncoupled[1] - 10.0).abs() < 1e-9);
        // Energy conservation over a varying week on the sample house:
        // stored change = heating + gains - external loss, exactly
        // (coupling only redistributes).
        let whole = ThermalModel {
            ua_w_per_k: 250.0,
            c_j_per_k: 38.0e6,
        };
        let m = MultiRoomModel::sample_house(&whole);
        let outdoor: Vec<f64> = (0..168)
            .map(|h| 4.0 + 3.0 * ((h as f64) / 24.0).sin())
            .collect();
        let heating: Vec<f64> = (0..168)
            .map(|h| {
                if (6..9).contains(&(h % 24)) || (16..23).contains(&(h % 24)) {
                    6000.0
                } else {
                    0.0
                }
            })
            .collect();
        let sim = m.simulate(&[16.0; 4], &outdoor, &heating, 1.0).unwrap();
        let balance = sim.heating_kwh + sim.gains_kwh - sim.external_loss_kwh;
        assert!(
            (sim.stored_change_kwh - balance).abs() < 1e-6,
            "stored {} vs balance {balance}",
            sim.stored_change_kwh
        );
        assert!(sim.heating_kwh > 0.0 && sim.gains_kwh > 0.0);
    }

    #[test]
    fn multi_room_single_room_matches_whole_house_and_split_preserves_totals() {
        // One room, no coupling = the existing single-zone model,
        // step for step. The default behaviour is unchanged.
        let whole = ThermalModel {
            ua_w_per_k: 250.0,
            c_j_per_k: 30.0e6,
        };
        let one = MultiRoomModel {
            rooms: vec![Room {
                name: "House".to_string(),
                ua_w_per_k: 250.0,
                c_j_per_k: 30.0e6,
                heating_share: 1.0,
                internal_gain_w: 0.0,
                setpoint_c: None,
            }],
            couplings: vec![],
        };
        let outdoor: Vec<f64> = (0..48).map(|h| 2.0 + (h % 24) as f64 * 0.2).collect();
        let heating: Vec<f64> = (0..48)
            .map(|h| if h % 24 < 12 { 5000.0 } else { 0.0 })
            .collect();
        let sim = one.simulate(&[18.0], &outdoor, &heating, 1.0).unwrap();
        let mut t = 18.0;
        for h in 0..48 {
            t = whole.step(t, outdoor[h], heating[h], 1.0);
            assert!((sim.temps_c[h + 1][0] - t).abs() < 1e-9, "step {h}");
        }
        // Splitting preserves whole-house UA and C exactly; radiator
        // shares are normalised (2:1 here), house shares must sum to 1.
        let m = MultiRoomModel::sample_house(&whole);
        assert!((m.total_ua_w_per_k() - 250.0).abs() < 1e-9);
        assert!((m.total_c_j_per_k() - 30.0e6).abs() < 1.0);
        let bad = MultiRoomModel::split_whole_house(
            &whole,
            &[RoomShare {
                name: "Half".to_string(),
                house_share: 0.5,
                thermal_mass_share: 0.5,
                heating_share: 1.0,
                internal_gain_w: 0.0,
                setpoint_c: None,
            }],
            vec![],
        );
        assert!(bad.unwrap_err().contains("sum to 1"));
        // Uncertainty lens: higher UA bracket ends colder in cold weather.
        let cold = vec![0.0; 168];
        let heat = vec![4000.0; 168];
        let lo = m
            .with_ua_scale(0.7)
            .simulate(&[16.0; 4], &cold, &heat, 1.0)
            .unwrap();
        let hi = m
            .with_ua_scale(1.3)
            .simulate(&[16.0; 4], &cold, &heat, 1.0)
            .unwrap();
        assert!(hi.temps_c.last().unwrap()[0] < lo.temps_c.last().unwrap()[0]);
    }

    #[test]
    fn multi_room_frost_risk_room_identified() {
        // Heated front room, unheated spare with weak coupling, cold
        // snap: the spare is the frost-risk room, the front is not.
        let m = MultiRoomModel {
            rooms: vec![
                Room {
                    name: "Front room".to_string(),
                    ua_w_per_k: 50.0,
                    c_j_per_k: 10.0e6,
                    heating_share: 1.0,
                    internal_gain_w: 0.0,
                    setpoint_c: Some(20.5),
                },
                Room {
                    name: "Spare room".to_string(),
                    ua_w_per_k: 80.0,
                    c_j_per_k: 8.0e6,
                    heating_share: 0.0,
                    internal_gain_w: 0.0,
                    setpoint_c: Some(18.0),
                },
            ],
            couplings: vec![RoomCoupling {
                a: 0,
                b: 1,
                conductance_w_per_k: 5.0,
            }],
        };
        let sim = m
            .simulate(&[15.0, 15.0], &vec![-2.0; 168], &vec![1500.0; 168], 1.0)
            .unwrap();
        let summaries = m.summarise(&sim, 7.0);
        assert!(!summaries[0].frost_risk, "{summaries:?}");
        assert!(summaries[1].frost_risk, "{summaries:?}");
        assert!(summaries[1].min_c <= 7.0 && summaries[1].hours_at_or_below_frost_c > 0.0);
        assert_eq!(summaries[1].hours_below_setpoint, Some(168.0));
    }

    #[test]
    fn multi_room_validation_refuses_nonsense() {
        let whole = ThermalModel {
            ua_w_per_k: 250.0,
            c_j_per_k: 30.0e6,
        };
        let m = MultiRoomModel::sample_house(&whole);
        assert!(m.simulate(&[16.0; 3], &[5.0], &[0.0], 1.0).is_err()); // wrong room count
        assert!(m.simulate(&[16.0; 4], &[5.0, 5.0], &[0.0], 1.0).is_err()); // series mismatch
        assert!(m.simulate(&[16.0; 4], &[5.0], &[0.0], 0.0).is_err()); // dt
        assert!(m.simulate(&[16.0; 4], &[5.0], &[-1.0], 1.0).is_err()); // negative heating
        assert!(m.simulate(&[16.0; 4], &[f64::NAN], &[0.0], 1.0).is_err());
        // Heating with nowhere to go.
        let mut no_radiators = m.clone();
        for room in &mut no_radiators.rooms {
            room.heating_share = 0.0;
        }
        assert!(no_radiators
            .simulate(&[16.0; 4], &[5.0], &[1000.0], 1.0)
            .is_err());
        assert!(no_radiators
            .simulate(&[16.0; 4], &[5.0], &[0.0], 1.0)
            .is_ok());
        // Duplicate names, self-coupling, duplicate coupling, bad mass.
        let mut dup = m.clone();
        dup.rooms[1].name = dup.rooms[0].name.clone();
        assert!(dup.validate().unwrap_err().contains("duplicate room name"));
        let mut selfish = m.clone();
        selfish.couplings.push(RoomCoupling {
            a: 0,
            b: 0,
            conductance_w_per_k: 10.0,
        });
        assert!(selfish.validate().is_err());
        let mut twice = m.clone();
        twice.couplings.push(RoomCoupling {
            a: 1,
            b: 0,
            conductance_w_per_k: 10.0,
        });
        assert!(twice.validate().unwrap_err().contains("duplicate coupling"));
        let mut massless = m.clone();
        massless.rooms[0].c_j_per_k = 0.0;
        assert!(massless.validate().is_err());
        // No path out of the house => no steady state, said plainly.
        let sealed = two_room(0.5, 50.0);
        let mut sealed = sealed;
        for room in &mut sealed.rooms {
            room.ua_w_per_k = 0.0;
        }
        assert!(sealed
            .steady_state_c(0.0, 1000.0)
            .unwrap_err()
            .contains("no steady state"));
        // Sample scenario JSON names the rooms and the assumption.
        let json = sample_multi_room_scenario_json(&whole);
        for name in ["Front room", "Kitchen", "Bedroom 1", "Bedroom 2"] {
            assert!(json.contains(name), "{json}");
        }
        assert!(json.contains("assumed, not measured"));
        let committed = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../scenarios/multi_room_example.json"
        ))
        .expect("committed multi-room example exists");
        assert!(committed.contains("Front room") && committed.contains("assumed"));
    }

    // ------------------------------------------ slice 9b room shares

    #[test]
    fn room_shares_settings_roundtrip_legacy_and_corrupt() {
        // Customised split survives the settings file (names, shares,
        // gains, setpoints), renormalised to sum to 1.
        let mut p = stone_house();
        p.rooms = normalise_room_shares(&[
            RoomShare {
                name: "Front room".to_string(),
                house_share: 50.0,
                thermal_mass_share: 50.0,
                heating_share: 60.0,
                internal_gain_w: 80.0,
                setpoint_c: Some(21.0),
            },
            RoomShare {
                name: "Kitchen".to_string(),
                house_share: 30.0,
                thermal_mass_share: 30.0,
                heating_share: 25.0,
                internal_gain_w: 150.0,
                setpoint_c: Some(20.0),
            },
            RoomShare {
                name: "Bedroom".to_string(),
                house_share: 20.0,
                thermal_mass_share: 20.0,
                heating_share: 15.0,
                internal_gain_w: 10.0,
                setpoint_c: None,
            },
        ])
        .unwrap();
        let text = p.to_settings();
        assert!(
            text.contains("room_shares=Front room|0.5000|0.6000|80|21.0"),
            "{text}"
        );
        let back = HouseProfile::from_settings(&text).expect("roundtrip");
        assert_eq!(back.rooms.len(), 3);
        assert_eq!(back.rooms[0].name, "Front room");
        assert!((back.rooms[0].house_share - 0.5).abs() < 1e-9);
        assert!((back.rooms[1].heating_share - 0.25).abs() < 1e-9);
        assert_eq!(back.rooms[2].setpoint_c, None);
        let total: f64 = back.rooms.iter().map(|r| r.house_share).sum();
        assert!((total - 1.0).abs() < 1e-9, "house shares sum {total}");
        // Pre-9b settings (no room_shares line) load with sample split.
        let legacy = "postcode=SY23 1AA\nbedrooms=3\ncomfort_c=20.5\n";
        let loaded = HouseProfile::from_settings(legacy).expect("legacy loads");
        assert_eq!(loaded.rooms, sample_room_shares());
        // Corrupt room_shares falls back to the sample split; the rest
        // of the profile still loads (same rule as tariff bands).
        for corrupt_line in [
            "room_shares=nonsense",
            "room_shares=Front room|0|0.5|60|20.5;Kitchen|0.5|0.5|60|20.0",
            "room_shares=Front room|0.5|0|60|20.5;Kitchen|0.5|0|60|20.0",
            "room_shares=Front room|0.5|0.5|60|99.0;Kitchen|0.5|0.5|60|20.0",
        ] {
            let corrupt = format!("postcode=SY23 1AA\nbedrooms=3\n{corrupt_line}\n");
            let loaded = HouseProfile::from_settings(&corrupt).expect("corrupt loads");
            assert_eq!(loaded.rooms, sample_room_shares(), "{corrupt_line}");
            assert_eq!(loaded.bedrooms, 3);
        }
    }

    #[test]
    fn room_shares_normalise_and_edited_split_preserves_totals() {
        // Percentages that do not sum to 100 are rescaled keeping the
        // relative sizes; nonsense is refused in plain English.
        let edited = normalise_room_shares(&[
            RoomShare {
                name: "Big".to_string(),
                house_share: 70.0,
                thermal_mass_share: 70.0,
                heating_share: 10.0,
                internal_gain_w: 0.0,
                setpoint_c: None,
            },
            RoomShare {
                name: "Small".to_string(),
                house_share: 10.0,
                thermal_mass_share: 10.0,
                heating_share: 30.0,
                internal_gain_w: 0.0,
                setpoint_c: None,
            },
        ])
        .unwrap();
        assert!((edited[0].house_share - 0.875).abs() < 1e-9);
        assert!((edited[0].heating_share - 0.25).abs() < 1e-9);
        let mut zero_house = edited.clone();
        zero_house[0].house_share = 0.0;
        assert!(normalise_room_shares(&zero_house).is_err());
        let mut no_radiators = edited.clone();
        for r in &mut no_radiators {
            r.heating_share = 0.0;
        }
        assert!(normalise_room_shares(&no_radiators)
            .unwrap_err()
            .contains("radiator"));
        // Edited split still preserves whole-house UA/C exactly, and
        // the bigger house share carries proportionally more of both.
        let whole = ThermalModel {
            ua_w_per_k: 250.0,
            c_j_per_k: 30.0e6,
        };
        let m = MultiRoomModel::from_room_shares(&whole, &edited).unwrap();
        assert!((m.total_ua_w_per_k() - 250.0).abs() < 1e-9);
        assert!((m.total_c_j_per_k() - 30.0e6).abs() < 1.0);
        assert!((m.rooms[0].ua_w_per_k - 218.75).abs() < 1e-9);
        // Four-room split uses the sample couplings; other counts get
        // the assumed neighbour chain. Both validate and simulate.
        let four = MultiRoomModel::from_room_shares(&whole, &sample_room_shares()).unwrap();
        assert_eq!(four.couplings, sample_room_couplings());
        assert_eq!(m.couplings.len(), 1);
        assert!(m
            .simulate(&[16.0, 16.0], &[5.0; 24], &[3000.0; 24], 1.0)
            .is_ok());
        // Unnormalised shares are refused by from_room_shares.
        let raw = vec![RoomShare {
            name: "Only".to_string(),
            house_share: 50.0,
            thermal_mass_share: 50.0,
            heating_share: 1.0,
            internal_gain_w: 0.0,
            setpoint_c: None,
        }];
        assert!(MultiRoomModel::from_room_shares(&whole, &raw).is_err());
    }

    // ------------------------------------- slice 10 room assumptions

    #[test]
    fn room_couplings_settings_roundtrip_legacy_and_corrupt() {
        // Edited couplings, gains and setpoints survive the settings
        // file together.
        let mut p = stone_house();
        p.rooms[1].internal_gain_w = 250.0;
        p.rooms[1].setpoint_c = None;
        p.rooms[2].setpoint_c = Some(17.5);
        p.room_couplings = vec![
            RoomCoupling {
                a: 0,
                b: 1,
                conductance_w_per_k: 12.5,
            },
            RoomCoupling {
                a: 0,
                b: 2,
                conductance_w_per_k: 0.0,
            },
            RoomCoupling {
                a: 2,
                b: 3,
                conductance_w_per_k: 45.0,
            },
        ];
        let text = p.to_settings();
        assert!(
            text.contains("room_couplings=0-1:12.5;0-2:0.0;2-3:45.0"),
            "{text}"
        );
        let back = HouseProfile::from_settings(&text).expect("roundtrip");
        assert_eq!(back.room_couplings, p.room_couplings);
        assert_eq!(back.rooms[1].internal_gain_w, 250.0);
        assert_eq!(back.rooms[1].setpoint_c, None);
        assert_eq!(back.rooms[2].setpoint_c, Some(17.5));
        // No coupling at all is a legitimate edited assumption and
        // round-trips as an explicitly empty line.
        p.room_couplings = Vec::new();
        let text = p.to_settings();
        assert!(text.contains("room_couplings=\n"), "{text}");
        let back = HouseProfile::from_settings(&text).expect("empty couplings");
        assert!(back.room_couplings.is_empty());
        // Pre-slice-10 settings (no room_couplings line) load with
        // exactly the couplings those builds applied implicitly:
        // sample couplings for the four-room sample split...
        let legacy = "postcode=SY23 1AA\nbedrooms=3\ncomfort_c=20.5\n";
        let loaded = HouseProfile::from_settings(legacy).expect("legacy loads");
        assert_eq!(loaded.room_couplings, sample_room_couplings());
        // ...and the 40 W/K neighbour chain for a custom room count
        // saved by a slice-9b build.
        let nine_b = "postcode=SY23 1AA\nbedrooms=3\n\
                      room_shares=Front room|0.5000|0.6000|80|21.0;Kitchen|0.3000|0.2500|150|20.0;Bedroom|0.2000|0.1500|10|\n";
        let loaded = HouseProfile::from_settings(nine_b).expect("9b loads");
        assert_eq!(loaded.rooms.len(), 3);
        assert_eq!(loaded.room_couplings, default_room_couplings(3));
        assert_eq!(loaded.room_couplings.len(), 2);
        assert!(loaded
            .room_couplings
            .iter()
            .all(|c| c.conductance_w_per_k == 40.0));
        // Corrupt room_couplings lines fall back to the defaults; the
        // rest of the profile (including edited shares) still loads.
        for corrupt_line in [
            "room_couplings=nonsense",
            "room_couplings=0-9:40.0",
            "room_couplings=0-0:40.0",
            "room_couplings=0-1:-5.0",
            "room_couplings=0-1:9999.0",
            "room_couplings=0-1:40.0;1-0:30.0",
            "room_couplings=0-1:abc",
        ] {
            let corrupt = format!("postcode=SY23 1AA\nbedrooms=3\n{corrupt_line}\n");
            let loaded = HouseProfile::from_settings(&corrupt).expect("corrupt loads");
            assert_eq!(
                loaded.room_couplings,
                sample_room_couplings(),
                "{corrupt_line}"
            );
            assert_eq!(loaded.rooms, sample_room_shares(), "{corrupt_line}");
            assert_eq!(loaded.bedrooms, 3);
        }
    }

    #[test]
    fn edited_couplings_gains_and_setpoint_match_known_truth() {
        // Known truth, worked by hand. Whole house UA 100 W/K split
        // evenly (50 W/K per room); all 2,000 W of heat into room A;
        // edited internal gains 500 W in room B; edited coupling
        // 50 W/K; outside 0 °C. Balance:
        //   100 Ta - 50 Tb = 2000,  -50 Ta + 100 Tb = 500
        // giving Ta = 30 °C, Tb = 20 °C exactly.
        let whole = ThermalModel {
            ua_w_per_k: 100.0,
            c_j_per_k: 20.0e6,
        };
        let shares = vec![
            RoomShare {
                name: "Heated".to_string(),
                house_share: 0.5,
                thermal_mass_share: 0.5,
                heating_share: 1.0,
                internal_gain_w: 0.0,
                setpoint_c: Some(20.0),
            },
            RoomShare {
                name: "Other".to_string(),
                house_share: 0.5,
                thermal_mass_share: 0.5,
                heating_share: 0.0,
                internal_gain_w: 500.0,
                setpoint_c: Some(21.0),
            },
        ];
        let coupled = MultiRoomModel::from_room_shares_and_couplings(
            &whole,
            &shares,
            &[RoomCoupling {
                a: 0,
                b: 1,
                conductance_w_per_k: 50.0,
            }],
        )
        .unwrap();
        // Edited gains/setpoints are carried into the model as given.
        assert_eq!(coupled.rooms[1].internal_gain_w, 500.0);
        assert_eq!(coupled.rooms[1].setpoint_c, Some(21.0));
        let steady = coupled.steady_state_c(0.0, 2000.0).unwrap();
        assert!((steady[0] - 30.0).abs() < 1e-9, "{steady:?}");
        assert!((steady[1] - 20.0).abs() < 1e-9, "{steady:?}");
        // Same house with the coupling edited to zero: each room
        // stands alone — A: 2000/50 = 40 °C, B: 500/50 = 10 °C.
        // Coupling is what moves heat from A to B above.
        let uncoupled = MultiRoomModel::from_room_shares_and_couplings(
            &whole,
            &shares,
            &[RoomCoupling {
                a: 0,
                b: 1,
                conductance_w_per_k: 0.0,
            }],
        )
        .unwrap();
        let steady = uncoupled.steady_state_c(0.0, 2000.0).unwrap();
        assert!((steady[0] - 40.0).abs() < 1e-9, "{steady:?}");
        assert!((steady[1] - 10.0).abs() < 1e-9, "{steady:?}");
        // Reporting setpoint: B sits at its 20 °C steady state, below
        // its edited 21 °C reporting setpoint, so a long run counts
        // (nearly) every hour below it. Reporting only — nothing is
        // switched to chase it.
        let sim = coupled
            .simulate(&[20.0, 20.0], &[0.0; 48], &[2000.0; 48], 1.0)
            .unwrap();
        let summaries = coupled.summarise(&sim, 7.0);
        assert_eq!(summaries[1].hours_below_setpoint, Some(48.0));
        // Nonsense refused in plain English, never simulated.
        for bad in [
            vec![RoomCoupling {
                a: 0,
                b: 1,
                conductance_w_per_k: -1.0,
            }],
            vec![RoomCoupling {
                a: 0,
                b: 1,
                conductance_w_per_k: 501.0,
            }],
            vec![RoomCoupling {
                a: 0,
                b: 1,
                conductance_w_per_k: f64::NAN,
            }],
            vec![RoomCoupling {
                a: 0,
                b: 0,
                conductance_w_per_k: 10.0,
            }],
            vec![RoomCoupling {
                a: 0,
                b: 5,
                conductance_w_per_k: 10.0,
            }],
            vec![
                RoomCoupling {
                    a: 0,
                    b: 1,
                    conductance_w_per_k: 10.0,
                },
                RoomCoupling {
                    a: 1,
                    b: 0,
                    conductance_w_per_k: 10.0,
                },
            ],
        ] {
            assert!(
                MultiRoomModel::from_room_shares_and_couplings(&whole, &shares, &bad).is_err(),
                "{bad:?}"
            );
        }
        // Implausible edited gains/setpoints refused too.
        let mut bad_gain = shares.clone();
        bad_gain[1].internal_gain_w = 2001.0;
        assert!(normalise_room_shares(&bad_gain).is_err());
        let mut bad_setpoint = shares.clone();
        bad_setpoint[1].setpoint_c = Some(31.0);
        assert!(normalise_room_shares(&bad_setpoint).is_err());
    }

    #[test]
    fn room_series_parse_aliases_gaps_duplicates_and_coverage() {
        // Aliases, blank = gap, Fahrenheit dropped+counted, duplicate
        // merged (later wins), context merged across room rows,
        // unmatched room kept and reported.
        let csv = "\
timestamp,room_name,temperature_c,outside_temp_c,heating_on
2026-01-05T00:00:00+00:00,Kitchen,18.0,4.0,true
2026-01-05T00:30:00+00:00,kitchen,18.2,4.1,true
2026-01-05T00:30:00+00:00,Kitchen,18.4,,
2026-01-05T01:00:00+00:00,Kitchen,,4.3,false
2026-01-05T01:30:00+00:00,Kitchen,68.0,4.4,false
2026-01-05T02:00:00+00:00,Kitchen,18.6,4.5,false
2026-01-05T06:00:00+00:00,Kitchen,17.9,5.0,false
2026-01-05T00:00:00+00:00,Conservatory,12.0,,
2026-01-05T00:00:00+00:00,,20.0,,
not-a-time,Kitchen,18.0,,
";
        let import = parse_room_series_csv(csv).expect("parses");
        assert_eq!(import.series.len(), 2);
        let kitchen = &import.series[0];
        assert_eq!(kitchen.room, "Kitchen");
        // 00:00, 00:30 (duplicate merged to 18.4), 02:00, 06:00.
        assert_eq!(kitchen.points.len(), 4);
        assert_eq!(kitchen.points[1].1, 18.4);
        assert_eq!(import.duplicate_rows, 1);
        assert_eq!(import.blank_rows, 1);
        assert!(
            import.skipped_rows >= 2,
            "Fahrenheit + roomless + bad time: {import:?}"
        );
        // Context: 00:00, 00:30, 01:00 (blank-temp row still carries
        // it), 01:30, 02:00, 06:00.
        assert_eq!(import.context.len(), 6);
        let coverage = import.coverage();
        let k = &coverage[0];
        assert_eq!(k.points, 4);
        assert!(k.median_cadence_minutes.is_some());
        assert!(k.gap_count >= 1, "02:00->06:00 is a gap: {k:?}");
        assert!(k.longest_gap_hours >= 3.9);
        assert!(k.coverage_pct < 100.0);
        assert!(k.half_hour_coverage_pct < 50.0);
        // JSON shape, same fields, wrapper object + metadata ignored.
        let json = r#"{"source":"test","observations":[
          {"timestamp_utc":"2026-01-05T00:00:00+00:00","room":"bedroom_1","temp_c":17.5,"t_out_c":4.0,"heating_w":3000},
          {"timestamp_utc":"2026-01-05T00:30:00+00:00","room":"Bedroom 1","temp_c":17.6,"t_out_c":4.1,"heating_w":2800},
          {"timestamp_utc":"2026-01-05T01:00:00+00:00","room":"Bedroom 1","temp_c":null}
        ]}"#;
        let import = parse_room_series(json).expect("json parses");
        assert_eq!(import.source_format, "JSON");
        assert_eq!(import.series.len(), 1);
        assert_eq!(import.series[0].points.len(), 2);
        assert_eq!(import.blank_rows, 1);
        assert_eq!(import.context.len(), 2);
        // Refusals in plain English.
        assert!(parse_room_series_csv("").is_err());
        assert!(parse_room_series_csv("a,b,c\n1,2,3\n").is_err());
        assert!(parse_room_series_json("{}").is_err());
    }

    #[test]
    fn room_series_fit_recovers_known_truth_corrections() {
        // 14 days synthetic, known truth Kitchen +300 W, Bedroom 1
        // -150 W vs the sample-house assumed gains.
        let import = parse_room_series_csv(&synthetic_room_series_csv(14)).expect("parses");
        assert_eq!(import.series.len(), 4);
        let whole = ThermalModel {
            ua_w_per_k: 210.0,
            c_j_per_k: 38.0e6,
        };
        let model = MultiRoomModel::sample_house(&whole);
        let report = assess_room_series(&import, &model, 12_000.0);
        for (room, truth) in synthetic_room_series_truth() {
            let a = report
                .rooms
                .iter()
                .find(|r| r.room == room)
                .unwrap_or_else(|| panic!("{room} assessed"));
            assert_eq!(a.matched_room.as_deref(), Some(room.as_str()));
            assert!(
                a.coverage.span_days > 13.9,
                "{room} span {}",
                a.coverage.span_days
            );
            assert!(a.coverage.coverage_pct > 99.0, "{room} coverage");
            assert!(
                a.compared_points > 600,
                "{room} compared {}",
                a.compared_points
            );
            let corr = a
                .correction_w
                .unwrap_or_else(|| panic!("{room} fitted, reasons {:?}", a.reasons));
            assert!(
                (corr - truth).abs() <= 75.0,
                "{room}: correction {corr:+.0} W vs truth {truth:+.0} W"
            );
            let (lo, hi) = a.correction_interval_w.expect("interval");
            assert!(
                lo <= corr && corr <= hi && hi - lo >= 50.0,
                "{room} interval {lo}..{hi}"
            );
            assert!(!a.correction_at_bound, "{room} not at bound");
            // Corrected residuals are sensor-noise sized.
            assert!(
                a.corrected_rmse_c.expect("corrected rmse") < 0.15,
                "{room} corrected RMSE {:?}",
                a.corrected_rmse_c
            );
        }
        // The uncorrected Kitchen bias is clearly positive (it gains
        // more than assumed), Bedroom 1 clearly negative.
        let kitchen = report.rooms.iter().find(|r| r.room == "Kitchen").unwrap();
        assert!(
            kitchen.bias_c.expect("bias") > 0.5,
            "kitchen bias {:?}",
            kitchen.bias_c
        );
        let bed1 = report.rooms.iter().find(|r| r.room == "Bedroom 1").unwrap();
        assert!(
            bed1.bias_c.expect("bias") < -0.3,
            "bedroom1 bias {:?}",
            bed1.bias_c
        );
        let lines = report.summary_lines().join("\n");
        assert!(
            lines.contains("fitted equivalent gain correction"),
            "{lines}"
        );
        assert!(lines.contains("Not applied"), "{lines}");
        assert!(
            lines.contains("whole-house model remains the default"),
            "{lines}"
        );
        // JSON fixture assesses the same way.
        let import_json = parse_room_series(&synthetic_room_series_json(14)).expect("json parses");
        let report_json = assess_room_series(&import_json, &model, 12_000.0);
        let kitchen_json = report_json
            .rooms
            .iter()
            .find(|r| r.room == "Kitchen")
            .unwrap();
        assert!(
            (kitchen_json.correction_w.expect("fitted") - 300.0).abs() <= 75.0,
            "json kitchen {:?}",
            kitchen_json.correction_w
        );
    }

    #[test]
    fn room_series_sparse_or_contextless_refuses_to_fit() {
        let whole = ThermalModel {
            ua_w_per_k: 210.0,
            c_j_per_k: 38.0e6,
        };
        let model = MultiRoomModel::sample_house(&whole);
        // Two days: residuals may be described, but no correction is
        // fitted and the reasons say why (span gate).
        let sparse = parse_room_series_csv(&synthetic_room_series_csv(2)).expect("parses");
        let report = assess_room_series(&sparse, &model, 12_000.0);
        for a in &report.rooms {
            assert!(
                a.correction_w.is_none(),
                "{} must not fit on 2 days",
                a.room
            );
            assert!(
                a.reasons.iter().any(|r| r.contains("at least 7")),
                "{} reasons {:?}",
                a.room,
                a.reasons
            );
        }
        let lines = report.summary_lines().join("\n");
        assert!(lines.contains("not enough data to fit"), "{lines}");
        // No context columns: coverage only, no comparison, no fit.
        let mut no_context = String::from("timestamp_utc,room,temp_c\n");
        for i in 0..14 * 48 {
            let epoch = days_from_civil(2026, 1, 5) * 1440 + i * 30;
            no_context.push_str(&format!("{},Kitchen,19.0\n", format_epoch_minutes(epoch)));
        }
        let import = parse_room_series_csv(&no_context).expect("parses");
        assert!(import.warnings.iter().any(|w| w.contains("no t_out_c")));
        let report = assess_room_series(&import, &model, 12_000.0);
        let kitchen = &report.rooms[0];
        assert_eq!(kitchen.compared_points, 0);
        assert!(kitchen.bias_c.is_none() && kitchen.correction_w.is_none());
        assert!(
            kitchen
                .reasons
                .iter()
                .any(|r| r.contains("no outside/heating context")),
            "{:?}",
            kitchen.reasons
        );
        // Unmatched room: reported, never guessed into a model room.
        let unmatched = parse_room_series_csv(
            "timestamp_utc,room,temp_c,t_out_c,heating_w\n\
             2026-01-05T00:00:00+00:00,Conservatory,12.0,4.0,3000\n",
        )
        .expect("parses");
        let report = assess_room_series(&unmatched, &model, 12_000.0);
        assert!(report.rooms[0].matched_room.is_none());
        assert!(report.rooms[0].correction_w.is_none());
        assert!(report
            .summary_lines()
            .join("\n")
            .contains("does not match any room"));
    }
    #[test]
    fn room_share_fit_recovers_known_truth_split() {
        // Slice 13: truth is a different split, heating varied in
        // blocks so shares are identifiable. Recovery within the
        // floored intervals (±3 points / ±50 W, widened here to
        // ±4 points / ±75 W for the search grid), sums preserved,
        // fitted RMSE far below the assumed split's.
        let whole = ThermalModel {
            ua_w_per_k: 210.0,
            c_j_per_k: 38.0e6,
        };
        let model = MultiRoomModel::sample_house(&whole);
        let import = parse_room_series_csv(&synthetic_room_share_series_csv(14)).expect("parses");
        let report = assess_room_series(&import, &model, 12_000.0);
        let fitted =
            report.share_fit.fitted.as_ref().unwrap_or_else(|| {
                panic!("share fit earned, reasons {:?}", report.share_fit.reasons)
            });
        assert_eq!(fitted.len(), 4);
        let house_sum: f64 = fitted.iter().map(|r| r.house_share).sum();
        let radiator_sum: f64 = fitted.iter().map(|r| r.radiator_share).sum();
        assert!((house_sum - 1.0).abs() < 1e-9, "house sum {house_sum}");
        assert!(
            (radiator_sum - 1.0).abs() < 1e-9,
            "radiator sum {radiator_sum}"
        );
        for (name, house, radiator, gain) in synthetic_room_share_truth() {
            let r = fitted.iter().find(|r| r.name == name).expect("room fitted");
            assert!(
                (r.house_share - house).abs() <= 0.04,
                "{name} house {:.3} vs truth {house}",
                r.house_share
            );
            assert!(
                (r.radiator_share - radiator).abs() <= 0.04,
                "{name} radiator {:.3} vs truth {radiator}",
                r.radiator_share
            );
            assert!(
                (r.gain_w - gain).abs() <= 75.0,
                "{name} gains {:.0} vs truth {gain}",
                r.gain_w
            );
            assert!(
                r.house_share_interval.0 <= house && house <= r.house_share_interval.1,
                "{name} house interval {:?} should cover truth {house}",
                r.house_share_interval
            );
            assert!(
                r.radiator_share_interval.1 - r.radiator_share_interval.0 >= 0.059,
                "{name} radiator interval floored"
            );
        }
        let fitted_rmse = report.share_fit.residual_rmse_c.expect("fitted rmse");
        let assumed_rmse = report.share_fit.assumed_rmse_c.expect("assumed rmse");
        assert!(fitted_rmse < 0.15, "fitted RMSE {fitted_rmse}");
        assert!(assumed_rmse > 0.5, "assumed RMSE {assumed_rmse}");
        assert!(report.share_fit.compared_points > 2000);
        let lines = report.summary_lines().join("\n");
        assert!(
            lines.contains("Joint radiator/house-share fit: fitted"),
            "{lines}"
        );
        assert!(lines.contains("coupling stays assumed"), "{lines}");
        assert!(lines.contains("nothing applied"), "{lines}");
        // JSON fixture fits the same way.
        let import_json =
            parse_room_series(&synthetic_room_share_series_json(14)).expect("json parses");
        let report_json = assess_room_series(&import_json, &model, 12_000.0);
        assert!(
            report_json.share_fit.is_fitted(),
            "{:?}",
            report_json.share_fit.reasons
        );
        // Whole-house totals a few percent off (the meter fit's
        // UA 220 / C 40 vs truth 210 / 38) must not drive the shares
        // wild: the jointly fitted totals scale absorbs it and is
        // reported, shares still recover.
        let wrong_totals = MultiRoomModel::sample_house(&ThermalModel {
            ua_w_per_k: 220.0,
            c_j_per_k: 40.0e6,
        });
        let report = assess_room_series(&import, &wrong_totals, 12_000.0);
        let fitted =
            report.share_fit.fitted.as_ref().unwrap_or_else(|| {
                panic!("wrong-totals fit earned, {:?}", report.share_fit.reasons)
            });
        for (name, house, radiator, _) in synthetic_room_share_truth() {
            let r = fitted.iter().find(|r| r.name == name).expect("room fitted");
            assert!(
                (r.house_share - house).abs() <= 0.04,
                "{name} house {:.3} vs truth {house} with totals off",
                r.house_share
            );
            assert!(
                (r.radiator_share - radiator).abs() <= 0.04,
                "{name} radiator {:.3} vs truth {radiator} with totals off",
                r.radiator_share
            );
        }
        let ua_scale = report.share_fit.ua_scale.expect("ua scale reported");
        assert!(
            (ua_scale - 210.0 / 220.0).abs() <= 0.03,
            "ua scale {ua_scale:.3} vs {:.3}",
            210.0 / 220.0
        );
        assert!(
            report
                .summary_lines()
                .join("\n")
                .contains("diagnostic only, not applied"),
            "scale labelled diagnostic"
        );
    }

    #[test]
    fn room_share_fit_gain_only_truth_stays_near_assumed_shares() {
        // The slice-11 fixture's truth is gains only (shares are the
        // assumed ones): the joint fit must not invent a big share
        // change to explain what gains explain. It may refuse on
        // precision under thermostat feedback — either outcome is
        // honest, a wild split is not.
        let whole = ThermalModel {
            ua_w_per_k: 210.0,
            c_j_per_k: 38.0e6,
        };
        let model = MultiRoomModel::sample_house(&whole);
        let import = parse_room_series_csv(&synthetic_room_series_csv(14)).expect("parses");
        let report = assess_room_series(&import, &model, 12_000.0);
        if let Some(fitted) = &report.share_fit.fitted {
            for r in fitted {
                assert!(
                    (r.house_share - r.assumed_house_share).abs() <= 0.05,
                    "{} house {:.3} vs assumed {:.3}",
                    r.name,
                    r.house_share,
                    r.assumed_house_share
                );
                assert!(
                    (r.radiator_share - r.assumed_radiator_share).abs() <= 0.05,
                    "{} radiator {:.3} vs assumed {:.3}",
                    r.name,
                    r.radiator_share,
                    r.assumed_radiator_share
                );
            }
            let kitchen = fitted.iter().find(|r| r.name == "Kitchen").unwrap();
            assert!(
                (kitchen.gain_w - 420.0).abs() <= 100.0,
                "kitchen gains {:.0} vs truth 420",
                kitchen.gain_w
            );
        } else {
            assert!(!report.share_fit.reasons.is_empty(), "refusal must say why");
        }
    }

    #[test]
    fn room_share_fit_refuses_collinear_subset_and_sparse() {
        let whole = ThermalModel {
            ua_w_per_k: 210.0,
            c_j_per_k: 38.0e6,
        };
        let model = MultiRoomModel::sample_house(&whole);
        // Collinear: constant heating and constant outside for 14
        // days. Radiator share and constant gains are the same
        // signal; the fit must refuse in those words.
        let truth = MultiRoomModel::sample_house(&whole);
        let mut temps = vec![16.0f64; 4];
        let mut csv = String::from("timestamp_utc,room,temp_c,t_out_c,heating_w\n");
        for i in 0..14 * 48 {
            let epoch = days_from_civil(2026, 1, 5) * 1440 + i * 30;
            for (r, room) in truth.rooms.iter().enumerate() {
                csv.push_str(&format!(
                    "{},{},{:.2},5.00,3000\n",
                    format_epoch_minutes(epoch),
                    room.name,
                    temps[r]
                ));
            }
            temps = truth.step(&temps, 5.0, 3000.0, 0.5).expect("valid");
        }
        let import = parse_room_series_csv(&csv).expect("parses");
        let report = assess_room_series(&import, &model, 12_000.0);
        assert!(
            !report.share_fit.is_fitted(),
            "constant context must not fit shares"
        );
        let reasons = report.share_fit.reasons.join("; ");
        assert!(
            reasons.contains("cannot be separated") || reasons.contains("collinear"),
            "{reasons}"
        );
        assert!(
            report
                .summary_lines()
                .join("\n")
                .contains("not identifiable from this series"),
            "refusal is reported, not silent"
        );
        // Subset: drop Bedroom 2 from the rich fixture. Equivalent
        // gains may still fit the measured rooms, but a joint split
        // cannot (shares must sum to 100%).
        let subset: String = synthetic_room_share_series_csv(14)
            .lines()
            .filter(|line| !line.contains(",Bedroom 2,"))
            .collect::<Vec<_>>()
            .join("\n");
        let import = parse_room_series_csv(&subset).expect("parses");
        let report = assess_room_series(&import, &model, 12_000.0);
        assert!(!report.share_fit.is_fitted());
        assert!(
            report
                .share_fit
                .reasons
                .join("; ")
                .contains("every room measured"),
            "{:?}",
            report.share_fit.reasons
        );
        // Sparse: 2 days of the rich fixture is far too short for a
        // joint fit (and for equivalent gains).
        let import = parse_room_series_csv(&synthetic_room_share_series_csv(2)).expect("parses");
        let report = assess_room_series(&import, &model, 12_000.0);
        assert!(!report.share_fit.is_fitted());
        assert!(
            report.share_fit.reasons.join("; ").contains("at least 10"),
            "{:?}",
            report.share_fit.reasons
        );
        // Gram inversion: singular (collinear) refused, identity exact.
        assert!(invert_gram(&[vec![1.0, 1.0], vec![1.0, 1.0]]).is_none());
        let inv = invert_gram(&[vec![2.0, 0.0], vec![0.0, 4.0]]).expect("invertible");
        assert!((inv[0][0] - 0.5).abs() < 1e-12 && (inv[1][1] - 0.25).abs() < 1e-12);
    }

    #[test]
    fn room_coupling_fit_recovers_known_truth_couplings() {
        // Slice 14: truth is different coupling with a split that
        // drives rooms apart (cold Bedroom 2, warm kitchen), heating
        // varied in blocks. The joint fit must recover each
        // conductance and the shares/gains alongside, and beat the
        // coupling-held-assumed fit.
        let whole = ThermalModel {
            ua_w_per_k: 210.0,
            c_j_per_k: 38.0e6,
        };
        let model = MultiRoomModel::sample_house(&whole);
        let import =
            parse_room_series_csv(&synthetic_room_coupling_series_csv(28)).expect("parses");
        let report = assess_room_series(&import, &model, 12_000.0);
        let pairs = report.coupling_fit.fitted.as_ref().unwrap_or_else(|| {
            panic!(
                "coupling fit earned, reasons {:?}",
                report.coupling_fit.reasons
            )
        });
        assert_eq!(pairs.len(), 6);
        for (a, b, truth) in synthetic_room_coupling_truth() {
            let pair = pairs
                .iter()
                .find(|p| p.a_name == a && p.b_name == b)
                .expect("pair fitted");
            assert!(
                (pair.conductance_w_per_k - truth).abs() <= 15.0,
                "{a}–{b} coupling {:.0} W/K vs truth {truth} W/K",
                pair.conductance_w_per_k
            );
            assert!(
                pair.interval_w_per_k.0 <= truth && truth <= pair.interval_w_per_k.1,
                "{a}–{b} interval {:?} should cover truth {truth} W/K",
                pair.interval_w_per_k
            );
            assert!(
                pair.temp_diff_rms_c >= 0.5,
                "{a}–{b} excitation reported: {:.2} °C RMS",
                pair.temp_diff_rms_c
            );
        }
        // Shares/gains fitted alongside recover their truth too —
        // coupling is not explained away as shares, or vice versa.
        let fitted = report
            .share_fit
            .fitted
            .as_ref()
            .expect("joint share fit earned with coupling");
        let truth_shares = [
            ("Front room", 0.32, 0.48, 150.0),
            ("Kitchen", 0.24, 0.18, 150.0),
            ("Bedroom 1", 0.23, 0.18, 0.0),
            ("Bedroom 2", 0.21, 0.16, 0.0),
        ];
        for (name, house, radiator, gain) in truth_shares {
            let r = fitted.iter().find(|r| r.name == name).expect("room fitted");
            assert!(
                (r.house_share - house).abs() <= 0.04,
                "{name} house {:.3} vs truth {house}",
                r.house_share
            );
            assert!(
                (r.radiator_share - radiator).abs() <= 0.04,
                "{name} radiator {:.3} vs truth {radiator}",
                r.radiator_share
            );
            assert!(
                (r.gain_w - gain).abs() <= 75.0,
                "{name} gains {:.0} vs truth {gain}",
                r.gain_w
            );
        }
        let joint_rmse = report.coupling_fit.residual_rmse_c.expect("joint rmse");
        let share_only_rmse = report
            .coupling_fit
            .share_only_rmse_c
            .expect("share-only baseline rmse");
        assert!(
            joint_rmse < share_only_rmse - 0.01,
            "joint RMSE {joint_rmse:.3} vs coupling-assumed {share_only_rmse:.3}"
        );
        assert!(joint_rmse < 0.15, "joint RMSE {joint_rmse}");
        let lines = report.summary_lines().join("\n");
        assert!(
            lines.contains("Internal-wall coupling fit: fitted jointly"),
            "{lines}"
        );
        assert!(lines.contains("Front room–Kitchen:"), "{lines}");
        assert!(lines.contains("nothing applied"), "{lines}");
        assert!(
            lines.contains("type the coupling values into the dashboard"),
            "{lines}"
        );
        // JSON fixture fits the same way.
        let import_json =
            parse_room_series(&synthetic_room_coupling_series_json(28)).expect("json parses");
        let report_json = assess_room_series(&import_json, &model, 12_000.0);
        assert!(
            report_json.coupling_fit.is_fitted(),
            "{:?}",
            report_json.coupling_fit.reasons
        );
    }

    #[test]
    fn room_coupling_fit_refuses_equal_temps_sparse_and_unneeded() {
        let whole = ThermalModel {
            ua_w_per_k: 210.0,
            c_j_per_k: 38.0e6,
        };
        let model = MultiRoomModel::sample_house(&whole);
        // Equal room temperatures: every room reports the same
        // varying temperature under varied heating/outside context.
        // Coupling heat flow is zero at any conductance, so coupling
        // must refuse in those words, however rich the context is.
        let mut csv = String::from("timestamp_utc,room,temp_c,t_out_c,heating_w\n");
        for i in 0..14 * 48 {
            let epoch = days_from_civil(2026, 1, 5) * 1440 + i * 30;
            let hour = i as f64 * 0.5;
            let (t_out, _, _) = synthetic_weather(hour);
            let temp = 18.0 + 2.0 * (hour * std::f64::consts::TAU / 24.0).sin();
            let heating_w = [0.0, 6000.0, 2500.0, 9000.0][((i / 12) % 4) as usize];
            for room in &model.rooms {
                csv.push_str(&format!(
                    "{},{},{:.2},{:.2},{:.0}\n",
                    format_epoch_minutes(epoch),
                    room.name,
                    temp,
                    t_out,
                    heating_w
                ));
            }
        }
        let import = parse_room_series_csv(&csv).expect("parses");
        let report = assess_room_series(&import, &model, 12_000.0);
        assert!(
            !report.coupling_fit.is_fitted(),
            "equal room temps must not fit coupling"
        );
        assert!(
            report
                .coupling_fit
                .reasons
                .join("; ")
                .contains("rarely differed"),
            "{:?}",
            report.coupling_fit.reasons
        );
        assert!(
            report
                .summary_lines()
                .join("\n")
                .contains("Internal-wall coupling fit: not identifiable"),
            "refusal is reported, not silent"
        );
        // Sparse: 2 days of the coupling fixture is far too short.
        let import = parse_room_series_csv(&synthetic_room_coupling_series_csv(2)).expect("parses");
        let report = assess_room_series(&import, &model, 12_000.0);
        assert!(!report.coupling_fit.is_fitted());
        assert!(
            report
                .coupling_fit
                .reasons
                .join("; ")
                .contains("at least 10"),
            "{:?}",
            report.coupling_fit.reasons
        );
        // No assumed couplings in the model: nothing to bound a fit
        // around, refused in words (sparse series keeps this cheap).
        let mut no_couplings = model.clone();
        no_couplings.couplings.clear();
        let report = assess_room_series(&import, &no_couplings, 12_000.0);
        assert!(!report.coupling_fit.is_fitted());
        assert!(
            report
                .coupling_fit
                .reasons
                .join("; ")
                .contains("no internal-wall couplings"),
            "{:?}",
            report.coupling_fit.reasons
        );
        // Unneeded: the slice-13 share fixture's coupling truth is
        // the assumed coupling, and the share fit already explains
        // the rooms — coupling must not invent a change.
        let import = parse_room_series_csv(&synthetic_room_share_series_csv(14)).expect("parses");
        let report = assess_room_series(&import, &model, 12_000.0);
        assert!(
            report.share_fit.is_fitted(),
            "{:?}",
            report.share_fit.reasons
        );
        assert!(
            !report.coupling_fit.is_fitted(),
            "assumed coupling already explains the share fixture"
        );
        assert!(
            !report.coupling_fit.reasons.is_empty(),
            "refusal must say why"
        );
        assert!(
            report
                .summary_lines()
                .join("\n")
                .contains("coupling stays assumed"),
            "share fit labels coupling assumed when not fitted"
        );
    }

    #[test]
    fn room_ua_c_fit_recovers_known_truth_separation() {
        // Slice 15: truth separates thermal-mass share from
        // heat-loss share (heavy kitchen, light front room), heating
        // in 24-hour blocks so warm-up/cool-down dynamics identify
        // it. The joint fit must recover both shares, beat the tied
        // fit materially, and label everything suggested-only.
        let whole = ThermalModel {
            ua_w_per_k: 210.0,
            c_j_per_k: 38.0e6,
        };
        let model = MultiRoomModel::sample_house(&whole);
        let import =
            parse_room_series_csv(&synthetic_room_ua_c_series_csv(28)).expect("parses");
        let report = assess_room_series(&import, &model, 12_000.0);
        let fitted = report.ua_c_fit.fitted.as_ref().unwrap_or_else(|| {
            panic!(
                "ua/c separation earned, reasons {:?}",
                report.ua_c_fit.reasons
            )
        });
        assert_eq!(fitted.len(), 4);
        let ua_sum: f64 = fitted.iter().map(|r| r.ua_share).sum();
        let c_sum: f64 = fitted.iter().map(|r| r.c_share).sum();
        assert!((ua_sum - 1.0).abs() < 1e-9, "ua sum {ua_sum}");
        assert!((c_sum - 1.0).abs() < 1e-9, "c sum {c_sum}");
        for (name, ua, c) in synthetic_room_ua_c_truth() {
            let r = fitted.iter().find(|r| r.name == name).expect("room fitted");
            assert!(
                (r.ua_share - ua).abs() <= 0.04,
                "{name} heat-loss share {:.3} vs truth {ua}",
                r.ua_share
            );
            assert!(
                (r.c_share - c).abs() <= 0.04,
                "{name} thermal-mass share {:.3} vs truth {c}",
                r.c_share
            );
            assert!(
                r.c_share_interval.0 <= c && c <= r.c_share_interval.1,
                "{name} thermal-mass interval {:?} should cover truth {c}",
                r.c_share_interval
            );
        }
        // The heavy kitchen's time constant is far longer than the
        // light front room's — the plain-English meaning.
        let kitchen = fitted.iter().find(|r| r.name == "Kitchen").unwrap();
        let front = fitted.iter().find(|r| r.name == "Front room").unwrap();
        assert!(
            kitchen.time_constant_hours > front.time_constant_hours * 1.8,
            "kitchen tau {:.0} h vs front {:.0} h",
            kitchen.time_constant_hours,
            front.time_constant_hours
        );
        let joint_rmse = report.ua_c_fit.residual_rmse_c.expect("joint rmse");
        let baseline_rmse = report.ua_c_fit.baseline_rmse_c.expect("baseline rmse");
        assert!(
            joint_rmse < baseline_rmse - 0.01,
            "joint RMSE {joint_rmse:.3} vs tied baseline {baseline_rmse:.3}"
        );
        assert!(joint_rmse < 0.15, "joint RMSE {joint_rmse}");
        // Shares/gains from the same joint fit are the reported ones.
        assert!(
            report.share_fit.is_fitted(),
            "{:?}",
            report.share_fit.reasons
        );
        let lines = report.summary_lines().join("\n");
        assert!(
            lines.contains("Heat-loss vs thermal-mass fit: fitted jointly"),
            "{lines}"
        );
        assert!(lines.contains("thermal-mass share"), "{lines}");
        assert!(lines.contains("nothing applied"), "{lines}");
        // JSON fixture fits the same way.
        let import_json =
            parse_room_series(&synthetic_room_ua_c_series_json(28)).expect("json parses");
        let report_json = assess_room_series(&import_json, &model, 12_000.0);
        assert!(
            report_json.ua_c_fit.is_fitted(),
            "{:?}",
            report_json.ua_c_fit.reasons
        );
    }

    #[test]
    fn room_ua_c_fit_refuses_sparse_and_unneeded() {
        let whole = ThermalModel {
            ua_w_per_k: 210.0,
            c_j_per_k: 38.0e6,
        };
        let model = MultiRoomModel::sample_house(&whole);
        // Sparse: 2 days of the thermal-mass fixture is far too
        // short to separate anything, and says so.
        let import = parse_room_series_csv(&synthetic_room_ua_c_series_csv(2)).expect("parses");
        let report = assess_room_series(&import, &model, 12_000.0);
        assert!(!report.ua_c_fit.is_fitted());
        assert!(
            report
                .ua_c_fit
                .reasons
                .join("; ")
                .contains("at least 14"),
            "{:?}",
            report.ua_c_fit.reasons
        );
        assert!(
            report
                .summary_lines()
                .join("\n")
                .contains("Heat-loss vs thermal-mass fit: not identifiable"),
            "refusal is reported, not silent"
        );
        // Unneeded: the slice-13 share fixture's thermal mass really
        // does follow heat loss, and the tied fit already explains
        // the rooms — separation must not invent a difference, and
        // the earned share fit stands.
        let import = parse_room_series_csv(&synthetic_room_share_series_csv(14)).expect("parses");
        let report = assess_room_series(&import, &model, 12_000.0);
        assert!(
            report.share_fit.is_fitted(),
            "{:?}",
            report.share_fit.reasons
        );
        assert!(
            !report.ua_c_fit.is_fitted(),
            "tied thermal mass already explains the share fixture"
        );
        assert!(
            !report.ua_c_fit.reasons.is_empty(),
            "refusal must say why"
        );
    }

    #[test]
    fn room_thermal_mass_shares_settings_and_split() {
        // Slice 15 representation: thermal-mass share defaults to
        // heat-loss share (legacy behaviour byte-for-byte in the
        // model), persists on its own settings line, corrupt/absent
        // lines fall back, and the split preserves both totals with
        // separated shares.
        let whole = ThermalModel {
            ua_w_per_k: 210.0,
            c_j_per_k: 38.0e6,
        };
        let mut shares = sample_room_shares();
        let tied = MultiRoomModel::split_whole_house(&whole, &shares, sample_room_couplings())
            .expect("tied split");
        for (room, share) in tied.rooms.iter().zip(&shares) {
            assert!((room.c_j_per_k - whole.c_j_per_k * share.house_share).abs() < 1.0);
        }
        shares[0].thermal_mass_share = 0.22;
        shares[1].thermal_mass_share = 0.34;
        shares[2].thermal_mass_share = 0.26;
        shares[3].thermal_mass_share = 0.18;
        let separated =
            MultiRoomModel::split_whole_house(&whole, &shares, sample_room_couplings())
                .expect("separated split");
        assert!((separated.total_ua_w_per_k() - 210.0).abs() < 1e-9);
        assert!((separated.total_c_j_per_k() - 38.0e6).abs() < 1.0);
        assert!(
            separated.rooms[1].c_j_per_k > tied.rooms[1].c_j_per_k,
            "heavy kitchen carries more thermal mass"
        );
        // Settings round-trip through the profile.
        let mut profile = HouseProfile::from_settings(
            "postcode=SY23 1AA\nhouse_type=semi\nage=pre1930\nbedrooms=3\nfloor_area_m2=90\nwalls=solid-uninsulated\nheating=gas\n",
        )
        .expect("profile parses");
        profile.rooms = shares.clone();
        let text = profile.to_settings();
        assert!(text.contains("room_c_shares=0.2200,0.3400,0.2600,0.1800"), "{text}");
        let back = HouseProfile::from_settings(&text).expect("round-trip parses");
        for (room, share) in back.rooms.iter().zip(&shares) {
            assert!(
                (room.thermal_mass_share - share.thermal_mass_share).abs() < 0.001,
                "{} thermal-mass share {} vs {}",
                room.name,
                room.thermal_mass_share,
                share.thermal_mass_share
            );
            assert!((room.house_share - share.house_share).abs() < 0.001);
        }
        // Legacy file (no room_c_shares line): thermal mass follows
        // heat loss exactly as pre-slice-15 builds behaved.
        let legacy: String = text
            .lines()
            .filter(|line| !line.starts_with("room_c_shares="))
            .collect::<Vec<_>>()
            .join("\n");
        let back = HouseProfile::from_settings(&legacy).expect("legacy parses");
        for room in &back.rooms {
            assert!((room.thermal_mass_share - room.house_share).abs() < 1e-9);
        }
        // Corrupt line: same fallback, profile still loads.
        let corrupt = text.replace(
            "room_c_shares=0.2200,0.3400,0.2600,0.1800",
            "room_c_shares=nonsense",
        );
        let back = HouseProfile::from_settings(&corrupt).expect("corrupt c-shares still loads");
        for room in &back.rooms {
            assert!((room.thermal_mass_share - room.house_share).abs() < 1e-9);
        }
        // Editing path rescales thermal-mass percentages too, and
        // nonsense is refused.
        let mut edited = shares.clone();
        for room in &mut edited {
            room.thermal_mass_share *= 100.0;
        }
        let normalised = normalise_room_shares(&edited).expect("normalises");
        let c_sum: f64 = normalised.iter().map(|r| r.thermal_mass_share).sum();
        assert!((c_sum - 1.0).abs() < 1e-9, "c sum {c_sum}");
        edited[0].thermal_mass_share = 0.0;
        assert!(normalise_room_shares(&edited).is_err());
    }

    #[test]
    fn room_time_constants_reach_advisory_and_suggestions() {
        // Slice 16: separated thermal-mass shares already drove the
        // rooms simulation; now their per-room time constants are
        // reported on the advisory/suggestion surfaces too, with
        // the whole-house advisory honestly unchanged (totals are
        // preserved by the split).
        let whole = ThermalModel {
            ua_w_per_k: 210.0,
            c_j_per_k: 38.0e6,
        };
        let mut shares = sample_room_shares();
        // Tied: every room cools at the whole-house rate.
        for t in room_time_constants(&whole, &shares) {
            assert!(!t.separated());
            assert!((t.tau_hours.unwrap() - whole.tau_hours()).abs() < 1e-9);
        }
        // Separated (slice-15 fixture): light front room fast,
        // heavy kitchen slow, ratio = share ratios.
        shares[0].thermal_mass_share = 0.22;
        shares[1].thermal_mass_share = 0.34;
        shares[2].thermal_mass_share = 0.26;
        shares[3].thermal_mass_share = 0.18;
        let taus = room_time_constants(&whole, &shares);
        assert!(taus.iter().all(|t| t.separated()));
        assert!(
            taus[1].tau_hours.unwrap() > taus[0].tau_hours.unwrap() * 2.0,
            "kitchen {:?} vs front {:?}",
            taus[1].tau_hours,
            taus[0].tau_hours
        );
        // Matches the multi-room model's own C/UA per room.
        let model =
            MultiRoomModel::split_whole_house(&whole, &shares, sample_room_couplings()).unwrap();
        for (t, room) in taus.iter().zip(&model.rooms) {
            let own = room.c_j_per_k / room.ua_w_per_k / 3600.0;
            assert!((t.tau_hours.unwrap() - own).abs() < 1e-9);
        }
        // No own heat loss: no own time constant, said plainly.
        let mut internal = shares.clone();
        internal[0].house_share = 0.0;
        assert_eq!(room_time_constants(&whole, &internal)[0].tau_hours, None);
        let text = room_time_constants_text(&whole, &shares);
        assert!(text.contains("assumed split, not measured"), "{text}");
        assert!(text.contains("Kitchen ~"), "{text}");

        // Advisory: note appears only when separated, and the
        // whole-house figures are identical tied vs separated.
        let mut profile = stone_house();
        let tied = advisory_outlook(&profile, &whole, &synthetic_forecast());
        assert!(
            !tied.notes.iter().any(|n| n.contains("time constant")),
            "{:?}",
            tied.notes
        );
        profile.rooms = shares.clone();
        let separated = advisory_outlook(&profile, &whole, &synthetic_forecast());
        assert_eq!(tied.advisory_fuel_kwh, separated.advisory_fuel_kwh);
        assert_eq!(tied.days, separated.days);
        let note = separated
            .notes
            .iter()
            .find(|n| n.contains("time constant"))
            .expect("separated note");
        assert!(note.contains("Front room cools fastest"), "{note}");
        assert!(note.contains("Kitchen slowest"), "{note}");
        assert!(note.contains("do not change with the room split"), "{note}");
        assert!(note.contains("room-share uncertainty is not included"), "{note}");
        assert_eq!(separated.room_time_constants.len(), 4);

        // Cold-room suggestion evidence names the rate and shares.
        let summaries = vec![RoomSummary {
            name: "Front room".to_string(),
            initial_c: 16.0,
            final_c: 10.0,
            min_c: 10.0,
            max_c: 18.0,
            hours_below_setpoint: Some(20.0),
            hours_at_or_below_frost_c: 0.0,
            frost_risk: false,
        }];
        let inputs = suggestion_inputs_from(
            &profile,
            &separated,
            None,
            &[],
            &summaries,
            None,
            500_000.0,
        );
        let (suggestions, _) = evaluate_suggestions(&inputs, &SuggestionLog::default());
        let cold = suggestions
            .iter()
            .find(|s| s.kind == SuggestionKind::ColdRoom)
            .expect("cold-room suggestion");
        assert!(cold.evidence.contains("time constant is ~"), "{}", cold.evidence);
        assert!(
            cold.evidence.contains("thermal-mass share 22% vs heat-loss share 34%"),
            "{}",
            cold.evidence
        );
        assert!(cold.evidence.contains("cools faster"), "{}", cold.evidence);
        assert!(
            cold.evidence.contains("assumed, not measured"),
            "{}",
            cold.evidence
        );
    }

    // ---- slice 12: supervisor suggestions ----

    fn suggestion_inputs() -> SuggestionInputs {
        // Quiet, fully-evidenced baseline: fitted house, room series
        // present and fitted, flat tariff, warm rooms, timer fine.
        // Each test perturbs one piece of evidence (known truth).
        SuggestionInputs {
            now_epoch_hours: 500_000.0,
            now_hour_of_day: 10.0,
            comfort_c: 20.5,
            pet_home_alone: false,
            tariff: Tariff::flat(7.97, 29.68, "test flat"),
            quiet: AlertSettings::default(),
            uncertainty_pct: 10.0,
            uncertainty_label: "knows your house — estimates ±10%".to_string(),
            learning: SuggestionLearning::Fitted { span_days: 21.0 },
            days: vec![SuggestionDay {
                date: "2026-12-20".to_string(),
                morning_start: Some("06:00".to_string()),
                evening_start: Some("15:30".to_string()),
                dumb_indoor_at_wake_c: 20.4,
                dumb_indoor_at_home_c: 20.4,
                outside_min_c: 3.0,
            }],
            firing_alerts: Vec::new(),
            cold_rooms: vec![ColdRoomEvidence {
                name: "Bedroom 1".to_string(),
                min_c: 16.0,
                frost_risk: false,
                hours_at_or_below_frost_c: 0.0,
                setpoint_c: Some(18.0),
                time_constant_hours: None,
                house_share: None,
                thermal_mass_share: None,
            }],
            frost_threshold_c: 7.0,
            room_corrections: Vec::new(),
            room_share_fit: None,
            room_coupling_fit: None,
            room_ua_c_fit: None,
            room_series_present: true,
            room_series_unfitted_reason: None,
        }
    }

    fn kinds(suggestions: &[Suggestion]) -> Vec<SuggestionKind> {
        suggestions.iter().map(|s| s.kind).collect()
    }

    #[test]
    fn suggestions_heat_start_tariff_and_bounds() {
        let empty = SuggestionLog::default();
        // Baseline evidence earns nothing.
        let (none, entries) = evaluate_suggestions(&suggestion_inputs(), &empty);
        assert!(none.is_empty(), "{none:?}");
        assert!(entries.is_empty());

        // Earlier start: timer leaves house 2.5 °C below comfort.
        let mut inputs = suggestion_inputs();
        inputs.now_hour_of_day = 5.0;
        inputs.days[0].morning_start = Some("04:45".to_string());
        inputs.days[0].dumb_indoor_at_wake_c = 18.0;
        let (s, entries) = evaluate_suggestions(&inputs, &empty);
        assert_eq!(kinds(&s), [SuggestionKind::HeatStartTiming]);
        assert_eq!(s[0].delivery, SuggestionDelivery::ShowNow);
        assert!(s[0].title.contains("04:45"), "{}", s[0].title);
        assert!(s[0].full_text().contains(SUGGESTION_BOUNDARY));
        assert!(s[0].full_text().contains("±10%"));
        assert_eq!(s[0].suggested_setpoint_c, Some(20.5));
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].id, s[0].id);
        // Validity window: 48 h, then expired.
        assert!(!s[0].is_expired(inputs.now_epoch_hours + 47.0));
        assert!(s[0].is_expired(inputs.now_epoch_hours + 49.0));

        // Same evidence but a firing house-cold alert: no duplicate.
        inputs.firing_alerts = vec![AlertKind::HouseCold];
        let (s, _) = evaluate_suggestions(&inputs, &empty);
        assert!(s.is_empty(), "alert already says it: {s:?}");
        inputs.firing_alerts.clear();

        // Today's checkpoint already passed: stale, no suggestion.
        inputs.now_hour_of_day = 8.0;
        let (s, _) = evaluate_suggestions(&inputs, &empty);
        assert!(s.is_empty(), "stale checkpoint: {s:?}");
        inputs.now_hour_of_day = 5.0;

        // Later start: house warm enough, timer heats needlessly.
        let mut inputs = suggestion_inputs();
        inputs.now_hour_of_day = 5.0;
        inputs.days[0].morning_start = Some("06:45".to_string());
        inputs.days[0].dumb_indoor_at_wake_c = 20.3;
        let (s, _) = evaluate_suggestions(&inputs, &empty);
        assert_eq!(kinds(&s), [SuggestionKind::HeatStartTiming]);
        assert!(s[0].title.contains("later"), "{}", s[0].title);
        // But not when the house would actually be cold.
        inputs.days[0].dumb_indoor_at_wake_c = 18.0;
        let (s, _) = evaluate_suggestions(&inputs, &empty);
        assert!(s.is_empty(), "{s:?}");

        // Tariff window: real spread fires, flat/thin spread does not.
        let mut inputs = suggestion_inputs();
        inputs.tariff = Tariff::two_rate(30.0, 12.0, 0.0, 7.0, 54.83, "test two-rate").unwrap();
        let (s, _) = evaluate_suggestions(&inputs, &empty);
        assert_eq!(kinds(&s), [SuggestionKind::TariffWindow]);
        assert!(s[0].title.contains("00:00–07:00"), "{}", s[0].title);
        inputs.tariff = Tariff::two_rate(30.0, 28.0, 0.0, 7.0, 54.83, "thin spread").unwrap();
        let (s, _) = evaluate_suggestions(&inputs, &empty);
        assert!(s.is_empty(), "thin spread earns nothing: {s:?}");

        // Bounds: a nonsense comfort is clamped to 22 °C in wording
        // and in the structured setpoint; nothing suggests outside
        // 12–22 °C.
        let mut inputs = suggestion_inputs();
        inputs.comfort_c = 30.0;
        inputs.tariff = Tariff::two_rate(30.0, 12.0, 0.0, 7.0, 54.83, "test two-rate").unwrap();
        let (s, _) = evaluate_suggestions(&inputs, &empty);
        assert_eq!(s[0].suggested_setpoint_c, Some(MAX_SETPOINT_C));
        assert!(s[0].body.contains("22.0 °C"), "{}", s[0].body);
        assert!(!s[0].body.contains("30.0 °C"), "{}", s[0].body);
    }

    #[test]
    fn suggestions_cold_room_quiet_hours_and_no_diagnosis() {
        let empty = SuggestionLog::default();
        // Frost-risk room at 23:00: urgent, breaks quiet hours.
        let mut inputs = suggestion_inputs();
        inputs.now_hour_of_day = 23.0;
        inputs.cold_rooms[0].min_c = 6.5;
        inputs.cold_rooms[0].frost_risk = true;
        inputs.cold_rooms[0].hours_at_or_below_frost_c = 3.0;
        let (s, entries) = evaluate_suggestions(&inputs, &empty);
        assert_eq!(kinds(&s), [SuggestionKind::ColdRoom]);
        assert_eq!(s[0].delivery, SuggestionDelivery::ShowNow);
        assert_eq!(entries.len(), 1);
        assert_eq!(s[0].suggested_setpoint_c, Some(MIN_SETPOINT_C));
        assert!(s[0].body.contains("not a claim about the boiler"));
        assert!(!s[0].full_text().to_lowercase().contains("fault"));

        // Merely cold room (below 12 °C floor, above frost) in quiet
        // hours: held, and held means no log entry is produced.
        inputs.cold_rooms[0].min_c = 11.0;
        inputs.cold_rooms[0].frost_risk = false;
        inputs.cold_rooms[0].hours_at_or_below_frost_c = 0.0;
        let (s, entries) = evaluate_suggestions(&inputs, &empty);
        assert_eq!(kinds(&s), [SuggestionKind::ColdRoom]);
        assert_eq!(s[0].delivery, SuggestionDelivery::HeldQuietHours);
        assert!(entries.is_empty(), "held is never recorded");
        // After quiet hours the same evidence shows.
        inputs.now_hour_of_day = 8.0;
        let (s, entries) = evaluate_suggestions(&inputs, &empty);
        assert_eq!(s[0].delivery, SuggestionDelivery::ShowNow);
        assert_eq!(entries.len(), 1);
        // Warm enough: nothing.
        inputs.cold_rooms[0].min_c = 12.5;
        let (s, _) = evaluate_suggestions(&inputs, &empty);
        assert!(s.is_empty(), "{s:?}");
    }

    #[test]
    fn suggestions_learning_gaps_and_gain_correction_gates() {
        let empty = SuggestionLog::default();
        // Prior-only + no room series: both gaps, priority order.
        let mut inputs = suggestion_inputs();
        inputs.learning = SuggestionLearning::PriorOnly;
        inputs.room_series_present = false;
        let (s, _) = evaluate_suggestions(&inputs, &empty);
        assert_eq!(
            kinds(&s),
            [
                SuggestionKind::LearningDataGap,
                SuggestionKind::RoomSeriesGap
            ]
        );
        // Preliminary: earn-fitted wording, no meter-import repeat.
        inputs.learning = SuggestionLearning::Preliminary { span_days: 9.0 };
        inputs.room_series_present = true;
        inputs.room_series_unfitted_reason = Some("only 2.0 days of readings (need 7)".to_string());
        let (s, _) = evaluate_suggestions(&inputs, &empty);
        assert_eq!(s.len(), 2);
        assert!(s[0].title.contains("learning loop"), "{}", s[0].title);
        assert!(s[1].body.contains("only 2.0 days"), "{}", s[1].body);

        // Gain correction: material + interval excludes zero -> typed
        // value named (120 + 300 = 420 W), never applied.
        let mut inputs = suggestion_inputs();
        inputs.room_corrections = vec![RoomCorrectionEvidence {
            room: "Kitchen".to_string(),
            correction_w: 300.0,
            interval_w: (250.0, 350.0),
            at_bound: false,
            current_gain_w: 120.0,
        }];
        let (s, _) = evaluate_suggestions(&inputs, &empty);
        assert_eq!(kinds(&s), [SuggestionKind::EquivalentGainCorrection]);
        assert!(s[0].body.contains("type 420 W"), "{}", s[0].body);
        assert!(s[0].body.contains("never applied"), "{}", s[0].body);
        // Small correction: not material.
        inputs.room_corrections[0].correction_w = 50.0;
        inputs.room_corrections[0].interval_w = (25.0, 75.0);
        let (s, _) = evaluate_suggestions(&inputs, &empty);
        assert!(s.is_empty(), "{s:?}");
        // Interval includes zero: not earned.
        inputs.room_corrections[0].correction_w = 300.0;
        inputs.room_corrections[0].interval_w = (-50.0, 350.0);
        let (s, _) = evaluate_suggestions(&inputs, &empty);
        assert!(s.is_empty(), "{s:?}");
        // At the bound: check assumptions, do not type it in.
        inputs.room_corrections[0].correction_w = 500.0;
        inputs.room_corrections[0].interval_w = (450.0, 500.0);
        inputs.room_corrections[0].at_bound = true;
        let (s, _) = evaluate_suggestions(&inputs, &empty);
        assert_eq!(kinds(&s), [SuggestionKind::EquivalentGainCorrection]);
        assert!(s[0].title.contains("Check"), "{}", s[0].title);
        assert!(!s[0].body.contains("type "), "{}", s[0].body);
        // Typed total below 0 W cannot be typed in: no suggestion.
        inputs.room_corrections[0].correction_w = -300.0;
        inputs.room_corrections[0].interval_w = (-350.0, -250.0);
        inputs.room_corrections[0].at_bound = false;
        inputs.room_corrections[0].current_gain_w = 120.0;
        let (s, _) = evaluate_suggestions(&inputs, &empty);
        assert!(s.is_empty(), "{s:?}");

        // Slice 13: a fitted joint split supersedes the equivalent
        // gain (one suggestion naming every typed value), and a
        // fitted split that merely confirms the assumption suggests
        // nothing.
        let share_room =
            |name: &str, assumed_h: f64, h: f64, assumed_r: f64, r: f64| RoomShareFitRoom {
                name: name.to_string(),
                assumed_house_share: assumed_h,
                house_share: h,
                house_share_interval: (h - 0.03, h + 0.03),
                assumed_radiator_share: assumed_r,
                radiator_share: r,
                radiator_share_interval: (r - 0.03, r + 0.03),
                assumed_gain_w: 60.0,
                gain_w: 100.0,
                gain_interval_w: (50.0, 150.0),
            };
        inputs.room_corrections[0].correction_w = 300.0;
        inputs.room_corrections[0].interval_w = (250.0, 350.0);
        inputs.room_share_fit = Some(RoomShareFitReport {
            fitted: Some(vec![
                share_room("Front room", 0.34, 0.28, 0.38, 0.30),
                share_room("Kitchen", 0.22, 0.30, 0.18, 0.28),
            ]),
            reasons: Vec::new(),
            compared_points: 2600,
            residual_rmse_c: Some(0.04),
            assumed_rmse_c: Some(1.0),
            max_parameter_correlation: Some(0.99),
            ua_scale: Some(0.95),
            c_scale: Some(0.95),
        });
        let (s, _) = evaluate_suggestions(&inputs, &empty);
        assert_eq!(kinds(&s), [SuggestionKind::RoomShareCorrection]);
        assert!(s[0].body.contains("Kitchen house 30%"), "{}", s[0].body);
        assert!(s[0].body.contains("never applied"), "{}", s[0].body);
        assert!(s[0].full_text().contains(SUGGESTION_BOUNDARY));
        // Confirming fit: no material change, and the equivalent
        // gain stays suppressed (the joint fit separated it).
        if let Some(fit) = &mut inputs.room_share_fit {
            if let Some(rooms) = &mut fit.fitted {
                for room in rooms.iter_mut() {
                    room.house_share = room.assumed_house_share;
                    room.radiator_share = room.assumed_radiator_share;
                    room.gain_w = room.assumed_gain_w;
                }
            }
        }
        let (s, _) = evaluate_suggestions(&inputs, &empty);
        assert!(s.is_empty(), "{s:?}");
        // Slice 14: shares merely confirm the assumption but a
        // material fitted coupling still earns the one suggestion,
        // naming the typed coupling values; a confirming coupling
        // suggests nothing.
        inputs.room_coupling_fit = Some(RoomCouplingFitReport {
            fitted: Some(vec![RoomCouplingFit {
                a_name: "Front room".to_string(),
                b_name: "Kitchen".to_string(),
                assumed_w_per_k: 80.0,
                conductance_w_per_k: 32.0,
                interval_w_per_k: (22.0, 42.0),
                temp_diff_rms_c: 1.6,
            }]),
            reasons: Vec::new(),
            compared_points: 2600,
            residual_rmse_c: Some(0.04),
            share_only_rmse_c: Some(0.30),
            max_parameter_correlation: Some(0.99),
        });
        let (s, _) = evaluate_suggestions(&inputs, &empty);
        assert_eq!(kinds(&s), [SuggestionKind::RoomShareCorrection]);
        assert!(s[0].title.contains("coupling"), "{}", s[0].title);
        assert!(
            s[0].body.contains("Front room–Kitchen 30 W/K"),
            "{}",
            s[0].body
        );
        assert!(s[0].body.contains("never applied"), "{}", s[0].body);
        if let Some(fit) = &mut inputs.room_coupling_fit {
            if let Some(pairs) = &mut fit.fitted {
                pairs[0].conductance_w_per_k = pairs[0].assumed_w_per_k;
            }
        }
        let (s, _) = evaluate_suggestions(&inputs, &empty);
        assert!(s.is_empty(), "{s:?}");
        // Slice 15: shares merely confirm the assumption but a
        // material separated thermal-mass share still earns the one
        // suggestion, naming the typed thermal-mass percentages; a
        // confirming separation suggests nothing.
        inputs.room_ua_c_fit = Some(RoomUaCFitReport {
            fitted: Some(vec![RoomUaCFitRoom {
                name: "Kitchen".to_string(),
                assumed_ua_share: 0.22,
                ua_share: 0.22,
                ua_share_interval: (0.19, 0.25),
                assumed_c_share: 0.22,
                c_share: 0.34,
                c_share_interval: (0.31, 0.37),
                time_constant_hours: 78.0,
                assumed_time_constant_hours: 50.0,
            }]),
            reasons: Vec::new(),
            compared_points: 2600,
            residual_rmse_c: Some(0.04),
            baseline_rmse_c: Some(0.18),
            max_parameter_correlation: Some(0.99),
        });
        let (s, _) = evaluate_suggestions(&inputs, &empty);
        assert_eq!(kinds(&s), [SuggestionKind::RoomShareCorrection]);
        assert!(s[0].title.contains("thermal mass"), "{}", s[0].title);
        assert!(
            s[0].body.contains("Kitchen house 22%, thermal mass 34%"),
            "{}",
            s[0].body
        );
        assert!(s[0].body.contains("never applied"), "{}", s[0].body);
        if let Some(fit) = &mut inputs.room_ua_c_fit {
            if let Some(rooms) = &mut fit.fitted {
                rooms[0].c_share = rooms[0].assumed_c_share;
            }
        }
        let (s, _) = evaluate_suggestions(&inputs, &empty);
        assert!(s.is_empty(), "{s:?}");
    }

    #[test]
    fn suggestions_anti_nag_log_roundtrip_corrupt_and_cap() {
        // Record a tariff suggestion, then re-evaluate inside its
        // 7-day repeat interval: already suggested, no new entry.
        let mut inputs = suggestion_inputs();
        inputs.tariff = Tariff::two_rate(30.0, 12.0, 0.0, 7.0, 54.83, "test two-rate").unwrap();
        let (s, entries) = evaluate_suggestions(&inputs, &SuggestionLog::default());
        assert_eq!(s[0].delivery, SuggestionDelivery::ShowNow);
        let text = format!(
            "{}{}",
            suggestion_log_header(),
            format_suggestion_log_entries(&entries)
        );
        let log = SuggestionLog::from_text(&text);
        assert_eq!(log.entries, entries);
        assert_eq!(log.skipped_lines, 0);
        assert_eq!(log.recent(1)[0].id, s[0].id);
        inputs.now_epoch_hours += 24.0;
        let (s2, entries2) = evaluate_suggestions(&inputs, &log);
        assert_eq!(s2[0].delivery, SuggestionDelivery::AlreadySuggested);
        assert!(entries2.is_empty());
        // After the repeat interval it may show again.
        inputs.now_epoch_hours += 7.0 * 24.0;
        let (s3, entries3) = evaluate_suggestions(&inputs, &log);
        assert_eq!(s3[0].delivery, SuggestionDelivery::ShowNow);
        assert_eq!(entries3.len(), 1);
        assert!(entries[0].is_expired(entries[0].expires_epoch_hours + 1.0));

        // Corrupt/missing log never blocks: bad lines counted, good
        // lines kept, empty text is an empty log.
        let corrupt = format!("{text}garbage line\na\tb\n# comment\n\n");
        let log = SuggestionLog::from_text(&corrupt);
        assert_eq!(log.entries.len(), 1);
        assert_eq!(log.skipped_lines, 2);
        assert_eq!(SuggestionLog::from_text(""), SuggestionLog::default());
        // Escaping round-trips tabs/newlines in evidence.
        let tricky = SuggestionLogEntry {
            id: "x:y".to_string(),
            kind_key: "x".to_string(),
            shown_epoch_hours: 1.0,
            expires_epoch_hours: 2.0,
            title: "a\tb".to_string(),
            evidence: "c\nd\\e".to_string(),
        };
        let back = SuggestionLog::from_text(&format_suggestion_log_entries(&[tricky.clone()]));
        assert_eq!(back.entries, [tricky]);

        // Bounded set: every rule firing at once still returns at
        // most MAX_SUGGESTIONS, cold room first.
        let mut inputs = suggestion_inputs();
        inputs.days[0].evening_start = Some("14:00".to_string());
        inputs.days[0].dumb_indoor_at_home_c = 18.0;
        inputs.cold_rooms[0].min_c = 6.0;
        inputs.cold_rooms[0].frost_risk = true;
        inputs.tariff = Tariff::two_rate(30.0, 12.0, 0.0, 7.0, 54.83, "test two-rate").unwrap();
        inputs.learning = SuggestionLearning::PriorOnly;
        inputs.room_series_present = false;
        inputs.room_corrections = vec![
            RoomCorrectionEvidence {
                room: "Kitchen".to_string(),
                correction_w: 300.0,
                interval_w: (250.0, 350.0),
                at_bound: false,
                current_gain_w: 120.0,
            },
            RoomCorrectionEvidence {
                room: "Bedroom 1".to_string(),
                correction_w: -150.0,
                interval_w: (-200.0, -100.0),
                at_bound: false,
                current_gain_w: 300.0,
            },
        ];
        let (s, entries) = evaluate_suggestions(&inputs, &SuggestionLog::default());
        assert_eq!(s.len(), MAX_SUGGESTIONS);
        assert_eq!(s[0].kind, SuggestionKind::ColdRoom);
        assert_eq!(entries.len(), MAX_SUGGESTIONS);
        for suggestion in &s {
            assert!(suggestion.full_text().contains(SUGGESTION_BOUNDARY));
            if let Some(c) = suggestion.suggested_setpoint_c {
                assert!((MIN_SETPOINT_C..=MAX_SETPOINT_C).contains(&c));
            }
        }
    }

    #[test]
    fn suggestions_builder_from_outlook_and_legacy_settings() {
        // Legacy (pre-slice-6) settings load unchanged and feed the
        // builder; no settings change is needed for slice 12.
        let legacy = "postcode=SY23 1AA\nheating=gas\ncomfort_c=20.5\n\
                      tariff_p_per_kwh=7.97\nstanding_charge_p_per_day=29.68\n";
        let profile = HouseProfile::from_settings(legacy).expect("legacy loads");
        let model = ThermalModel::from_profile(&profile);
        let outlook = advisory_outlook(&profile, &model, &synthetic_forecast());
        let inputs = suggestion_inputs_from(&profile, &outlook, None, &[], &[], None, 500_000.0);
        assert_eq!(inputs.learning, SuggestionLearning::PriorOnly);
        assert!(!inputs.room_series_present);
        assert_eq!(inputs.days.len(), outlook.days.len());
        let (s, _) = evaluate_suggestions(&inputs, &SuggestionLog::default());
        assert!(kinds(&s).contains(&SuggestionKind::LearningDataGap));
        assert!(kinds(&s).contains(&SuggestionKind::RoomSeriesGap));
        assert!(s.len() <= MAX_SUGGESTIONS);

        // Builder carries a fitted correction + current gain through.
        let report = RoomSeriesReport {
            rooms: vec![RoomFitAssessment {
                room: "Kitchen".to_string(),
                matched_room: Some("Kitchen".to_string()),
                coverage: RoomCoverage {
                    room: "Kitchen".to_string(),
                    points: 672,
                    first_epoch_minutes: Some(0),
                    last_epoch_minutes: Some(14 * 1440),
                    span_days: 14.0,
                    median_cadence_minutes: Some(30.0),
                    coverage_pct: 100.0,
                    half_hour_coverage_pct: 100.0,
                    gap_count: 0,
                    longest_gap_hours: 0.5,
                },
                compared_points: 600,
                bias_c: Some(1.2),
                rmse_c: Some(1.3),
                correction_w: Some(300.0),
                correction_interval_w: Some((250.0, 350.0)),
                corrected_bias_c: Some(0.0),
                corrected_rmse_c: Some(0.1),
                correction_at_bound: false,
                reasons: Vec::new(),
            }],
            share_fit: RoomShareFitReport::not_fitted(vec!["test".to_string()]),
            coupling_fit: RoomCouplingFitReport::not_fitted(vec!["test".to_string()]),
            ua_c_fit: RoomUaCFitReport::not_fitted(vec!["test".to_string()]),
            context_points: 672,
            context_span_days: 14.0,
            notes: Vec::new(),
        };
        let learned = LearnedModel {
            model,
            uncertainty_pct: 10.0,
            label: "knows your house — estimates ±10%".to_string(),
            status: "fitted".to_string(),
            ua_interval_5pct: (200.0, 245.0),
            span_days: 21.0,
            rows_used: 1008,
            fuel_rmse_kwh_30m: 0.14,
            source: "test".to_string(),
        };
        let inputs = suggestion_inputs_from(
            &profile,
            &outlook,
            Some(&learned),
            &[],
            &[],
            Some(&report),
            500_000.0,
        );
        assert_eq!(
            inputs.learning,
            SuggestionLearning::Fitted { span_days: 21.0 }
        );
        assert_eq!(inputs.room_corrections.len(), 1);
        assert_eq!(inputs.room_corrections[0].current_gain_w, 120.0);
        assert!(inputs.room_series_unfitted_reason.is_none());
    }
}
