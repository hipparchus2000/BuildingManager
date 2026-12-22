use crate::*;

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
pub(crate) struct RawObserved {
    epoch_minutes: i64,
    indoor_c: Option<f64>,
    heating_on: Option<bool>,
    fuel_kwh_per_hour: Option<f64>,
    fuel_interval_kwh: Option<f64>,
    setpoint_c: Option<f64>,
}

pub(crate) fn parse_heating_value(raw: &str) -> Option<bool> {
    match raw.trim().trim_matches('"').to_ascii_lowercase().as_str() {
        "true" | "1" | "on" | "yes" | "y" | "heating" | "demand" => Some(true),
        "false" | "0" | "off" | "no" | "n" | "idle" => Some(false),
        _ => None,
    }
}

/// ISO timestamp (as the meter import) or epoch seconds/milliseconds.
pub(crate) fn parse_observed_timestamp(raw: &str) -> Option<i64> {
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

pub(crate) fn finish_observed_import(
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
pub(crate) fn observed_row(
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

pub(crate) fn observed_warnings(invalid_fields: usize, fahrenheit_like: usize) -> Vec<String> {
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
pub(crate) fn json_leaf_objects(text: &str) -> Vec<String> {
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
pub(crate) fn json_field(obj: &str, keys: &[&str]) -> Option<String> {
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

