use crate::*;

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
    pub(crate) fn index(self) -> usize {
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
            a.dumb_min_indoor_c.total_cmp(&b.dumb_min_indoor_c)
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

