use crate::*;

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

    pub(crate) fn fmt_hour(h: f64) -> String {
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
    /// each room's share of heat loss/thermal mass and of radiator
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
             room_shares={}\nroom_couplings={}\n\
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
            room_couplings_to_settings(&self.room_couplings),
            self.prior_ua_w_per_k(),
            self.prior_tau_hours(),
        )
    }

    pub(crate) fn house_type_key(&self) -> &'static str {
        match self.house_type {
            HouseType::Detached => "detached",
            HouseType::SemiDetached => "semi",
            HouseType::Terraced => "terraced",
            HouseType::Flat => "flat",
            HouseType::Bungalow => "bungalow",
        }
    }
    pub(crate) fn age_key(&self) -> &'static str {
        match self.age {
            AgeBand::Pre1930 => "pre1930",
            AgeBand::From1930To1964 => "1930-1964",
            AgeBand::From1965To1980 => "1965-1980",
            AgeBand::From1981To2002 => "1981-2002",
            AgeBand::Post2002 => "post2002",
        }
    }
    pub(crate) fn walls_key(&self) -> &'static str {
        match self.walls {
            Walls::SolidUninsulated => "solid-uninsulated",
            Walls::SolidInsulated => "solid-insulated",
            Walls::CavityUnfilled => "cavity-unfilled",
            Walls::CavityFilled => "cavity-filled",
            Walls::ModernInsulated => "modern-insulated",
        }
    }
    pub(crate) fn heating_key(&self) -> &'static str {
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

