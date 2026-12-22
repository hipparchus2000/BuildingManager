use crate::*;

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
    pub assumptions: Vec<String>,
    pub notes: Vec<String>,
}

// Occupied comfort periods (local time) and the dumb timer they are
// compared against. Fixed, stated in `assumptions`, editable later.
pub(crate) const COMFORT_PERIODS: [(f64, f64); 2] = [(7.0, 9.0), (16.0, 22.5)];
pub(crate) const DUMB_TIMER: [(f64, f64); 2] = [(6.0, 9.0), (15.5, 22.5)];
pub(crate) const STEP_HOURS: f64 = 0.25;
pub(crate) const PREHEAT_LOOKAHEAD_HOURS: f64 = 8.0;

pub(crate) struct SimResult {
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

pub(crate) fn away_floor(profile: &HouseProfile) -> f64 {
    // Same rule as the controller: a pet home alone gets a shallower setback.
    if profile.pet_home_alone {
        profile.away_c.max(16.0)
    } else {
        profile.away_c
    }
}

pub(crate) fn floor_c(profile: &HouseProfile, hod: f64) -> f64 {
    if hod < COMFORT_PERIODS[0].0 || hod >= COMFORT_PERIODS[1].1 {
        profile.night_setback_c
    } else if hod >= COMFORT_PERIODS[0].1 && hod < COMFORT_PERIODS[1].0 {
        away_floor(profile)
    } else {
        profile.comfort_c // inside a comfort period
    }
}

pub(crate) fn in_period(hod: f64, periods: &[(f64, f64); 2]) -> bool {
    periods.iter().any(|(a, b)| hod >= *a && hod < *b)
}

/// Heat input (W) to move toward / hold `target`: steady loss plus a
/// catch-up term, capped at the heating system's typical output.
pub(crate) fn heat_watts(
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

pub(crate) fn simulate(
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
pub(crate) fn next_comfort_start(hod: f64) -> Option<f64> {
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
        .min_by(|a, b| a.total_cmp(b))
}

/// True when delaying the pre-heat by one step would miss comfort
/// (within 0.2 °C) at the occupied period — i.e. start now.
pub(crate) fn must_start_now(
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

