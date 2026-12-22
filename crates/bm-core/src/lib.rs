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



pub mod postcode;
pub use postcode::*;
pub mod profile;
pub use profile::*;
pub mod tariff;
pub use tariff::*;
pub mod wizard;
pub use wizard::*;
pub mod thermal;
pub use thermal::*;
pub mod rooms;
pub use rooms::*;
pub mod controller;
pub use controller::*;
pub mod weather;
pub use weather::*;
pub mod advisory;
pub use advisory::*;
pub mod alerts;
pub use alerts::*;
pub mod observed;
pub use observed::*;
pub mod room_series;
pub use room_series::*;
pub mod learning;
pub use learning::*;
pub mod room_temps;
pub use room_temps::*;
pub mod bright;
pub use bright::*;
pub mod suggestions;
pub use suggestions::*;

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
        let entities = r#"[{"id":"ve-1","name":"Home"},{"id":"ve-2","name":"Annex"}]"#;
        assert_eq!(parse_bright_entity_ids(entities), vec!["ve-1", "ve-2"]);
        let detail = r#"{"id":"ve-1","resources":[
            {"id":"r-gas","classifier":"gas.consumption","name":"gas consumption","baseUnit":"kWh"},
            {"id":"r-gas-cost","classifier":"gas.consumption.cost","name":"gas cost"},
            {"id":"r-elec","classifier":"electricity.consumption","name":"electricity consumption"}]}"#;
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
                heating_share: 60.0,
                internal_gain_w: 80.0,
                setpoint_c: Some(21.0),
            },
            RoomShare {
                name: "Kitchen".to_string(),
                house_share: 30.0,
                heating_share: 25.0,
                internal_gain_w: 150.0,
                setpoint_c: Some(20.0),
            },
            RoomShare {
                name: "Bedroom".to_string(),
                house_share: 20.0,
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
                heating_share: 10.0,
                internal_gain_w: 0.0,
                setpoint_c: None,
            },
            RoomShare {
                name: "Small".to_string(),
                house_share: 10.0,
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
                heating_share: 1.0,
                internal_gain_w: 0.0,
                setpoint_c: Some(20.0),
            },
            RoomShare {
                name: "Other".to_string(),
                house_share: 0.5,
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
            }],
            frost_threshold_c: 7.0,
            room_corrections: Vec::new(),
            room_share_fit: None,
            room_coupling_fit: None,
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

    // Boundary tests (Jeff's method: limit-1/limit/limit+1, seeded
    // random in range, values outside, storage extremes).
    #[test]
    fn boundary_setpoint_clamp_and_nonfinite() {
        let profile = stone_house();
        for (raw, want) in [
            (MIN_SETPOINT_C - 1.0, MIN_SETPOINT_C),
            (MIN_SETPOINT_C, MIN_SETPOINT_C),
            (MIN_SETPOINT_C + 1.0, MIN_SETPOINT_C + 1.0),
            (17.0, 17.0),
            (MAX_SETPOINT_C - 1.0, MAX_SETPOINT_C - 1.0),
            (MAX_SETPOINT_C, MAX_SETPOINT_C),
            (MAX_SETPOINT_C + 1.0, MAX_SETPOINT_C),
            (f64::NEG_INFINITY, MIN_SETPOINT_C),
            (f64::INFINITY, MIN_SETPOINT_C),
            (f64::NAN, MIN_SETPOINT_C),
            (f64::MIN, MIN_SETPOINT_C),
            (f64::MAX, MAX_SETPOINT_C),
        ] {
            let mut c = Controller::new();
            c.override_setpoint_c = Some(raw);
            assert_eq!(c.setpoint(&profile, Presence::Home, false), want, "raw={raw}");
        }
        // Seeded random in-range values pass through unchanged.
        let mut seed = 0x1234_5678u64;
        for _ in 0..3 {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            let v = MIN_SETPOINT_C
                + (seed >> 33) as f64 / (1u64 << 31) as f64 * (MAX_SETPOINT_C - MIN_SETPOINT_C);
            let mut c = Controller::new();
            c.override_setpoint_c = Some(v);
            assert_eq!(c.setpoint(&profile, Presence::Home, false), v);
        }
    }

    #[test]
    fn boundary_total_ordering_with_nan() {
        // total_cmp class: sorting/min/max over NaN/inf never panics
        // and is deterministic (the partial_cmp().unwrap() class).
        let mut v = vec![3.0, f64::NAN, -1.0, f64::INFINITY, f64::NEG_INFINITY, 0.0];
        v.sort_by(|a, b| a.total_cmp(b));
        assert_eq!(v[0], f64::NEG_INFINITY);
        assert_eq!(v[1], -1.0);
        assert!(v[5].is_nan());
        assert_eq!(
            v.iter().copied().min_by(|a, b| a.total_cmp(b)),
            Some(f64::NEG_INFINITY)
        );
    }

    #[test]
    fn boundary_postcode_parse() {
        assert!(Postcode::parse("SY23 1BH").is_ok());
        assert!(Postcode::parse("sy231bh").is_ok());
        assert!(Postcode::parse("").is_err());
        assert!(Postcode::parse("SY23").is_err());
        assert!(Postcode::parse("12345").is_err());
        assert!(Postcode::parse("SY23 1BHH").is_err());
    }
}
