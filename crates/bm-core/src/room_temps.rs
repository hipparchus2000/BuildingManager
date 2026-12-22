use crate::*;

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
pub(crate) fn heating_windows(fuel: &[f64]) -> (Vec<i32>, usize) {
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

pub(crate) struct FitSim {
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
pub(crate) fn simulate_fit(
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
pub(crate) fn segment_sse(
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
pub(crate) fn descend_setpoints(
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
        at_ua.sort_by(|a, b| a.0.total_cmp(&b.0));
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
                        .min_by(|a, b| (v - **a).abs().total_cmp(&(v - **b).abs()))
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
    results.sort_by(|a, b| a.0.total_cmp(&b.0));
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
pub(crate) fn synthetic_series(days: usize) -> Vec<(i64, f64, f64, f64)> {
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

