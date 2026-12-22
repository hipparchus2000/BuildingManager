use crate::*;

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

pub(crate) fn room_coverage(series: &RoomTempSeries) -> RoomCoverage {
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
    deltas.sort_by(|a, b| a.total_cmp(b));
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
pub(crate) fn norm_room_name(name: &str) -> String {
    name.to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect()
}

/// Raw row before grouping/merging.
pub(crate) struct RawRoomRow {
    epoch_minutes: i64,
    room: Option<String>,
    temp_c: Option<f64>,
    t_out_c: Option<f64>,
    heating_w: Option<f64>,
    heating_on: Option<bool>,
}

pub(crate) fn finish_room_series_import(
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
pub(crate) fn room_series_row(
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

pub(crate) fn room_series_warnings(invalid_fields: usize, fahrenheit_like: usize) -> Vec<String> {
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
/// whole-house heat loss UA and thermal mass C together, exactly as
/// the dashboard room split types it), radiator share and internal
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
                    "Joint radiator/house-share fit: fitted from {} compared half-hours across all rooms (simulated RMSE {:.2} °C vs {:.2} °C on the assumed split{}). House share splits whole-house heat loss and thermal mass together, as typed on the dashboard; {}.{} Suggested only — nothing applied:",
                    sf.compared_points,
                    sf.residual_rmse_c.unwrap_or(f64::NAN),
                    sf.assumed_rmse_c.unwrap_or(f64::NAN),
                    sf.max_parameter_correlation
                        .map(|c| format!(
                            "; strongest parameter correlation {c:.3}, so shares and gains still trade off somewhat — intervals below are the honest width"
                        ))
                        .unwrap_or_default(),
                    if self.coupling_fit.is_fitted() {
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
        for note in &self.notes {
            lines.push(note.clone());
        }
        lines
    }
}

/// Observed readings averaged into half-hour slots: slot start epoch
/// minutes → mean °C. No interpolation: empty slots are absent.
pub(crate) fn half_hour_slots(points: &[(i64, f64)]) -> std::collections::BTreeMap<i64, f64> {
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
pub(crate) struct RoomStepper {
    substeps: usize,
    share_total: f64,
}

pub(crate) fn room_stepper(model: &MultiRoomModel, dt_hours: f64) -> Option<RoomStepper> {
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

pub(crate) fn step_temps(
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
pub(crate) fn room_residuals(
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

pub(crate) fn bias_rmse(residuals: &[f64]) -> Option<(f64, f64)> {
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
pub(crate) fn invert_gram(gram: &[Vec<f64>]) -> Option<Vec<Vec<f64>>> {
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
            (col..n).max_by(|&x, &y| a[x][col].abs().total_cmp(&a[y][col].abs()))?;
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
/// together, exactly as the dashboard types it — separating a
/// room's UA share from its C share would need richer series still
/// and is not attempted.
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
/// that held it assumed (`share_only_rmse_c`). Otherwise the
/// coupling report refuses with reasons and the caller falls back
/// to the slice-13 share fit — a coupling the data cannot separate
/// must not contaminate the shares either.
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
pub(crate) fn fit_room_joint(
    model: &MultiRoomModel,
    slots_by_model_room: &[Option<std::collections::BTreeMap<i64, f64>>],
    usable_context: &[(i64, f64, f64)],
    fittable: &[bool],
    assumed_residuals: &[Vec<f64>],
    context_span_days: f64,
    t_out_range: f64,
    fit_couplings: bool,
    share_only_rmse_c: Option<f64>,
) -> (RoomShareFitReport, RoomCouplingFitReport) {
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
                reasons,
                compared_points,
                residual_rmse_c: None,
                share_only_rmse_c,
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
        if assumed_residuals.get(i).map(|r| r.len()).unwrap_or(0) < 300 {
            reasons.push(format!(
                "{} has fewer than 300 compared half-hours (need at least 300 for a joint share fit)",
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
    } else {
        // House share only means something if the assumed model is a
        // house-share split (UA and C split the same way).
        for room in &model.rooms {
            if (room.ua_w_per_k / ua_total - room.c_j_per_k / c_total).abs() > 0.01 {
                reasons.push(format!(
                    "{} heat-loss and thermal-mass shares differ in the assumed model, so a single house share cannot describe it",
                    room.name
                ));
                break;
            }
        }
    }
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
        if model.couplings.is_empty() {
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
            // stands on its own terms).
            reasons.push(format!(
                "not every pair of rooms differed enough to fit internal-wall coupling: {}",
                held_coupling_reasons.join("; ")
            ));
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

    // Parameters: house shares (n-1), radiator shares (n-1), gains
    // in units of 100 W (n), whole-house UA and C scale factors, then
    // (slice 14, only when freed) coupling conductances in units of
    // 10 W/K, one per freed pair, starting at the assumed values.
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
    let assumed_radiator: Vec<f64> = model
        .rooms
        .iter()
        .map(|r| r.heating_share / heating_total)
        .collect();
    let scale_idx = 2 * (n - 1) + n;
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
    let unpack = |p: &[f64]| -> (Vec<f64>, Vec<f64>, Vec<f64>) {
        let mut house: Vec<f64> = p[..n - 1].to_vec();
        house.push(1.0 - house.iter().sum::<f64>());
        let mut radiator: Vec<f64> = p[n - 1..2 * (n - 1)].to_vec();
        radiator.push(1.0 - radiator.iter().sum::<f64>());
        let gains: Vec<f64> = p[2 * (n - 1)..2 * (n - 1) + n]
            .iter()
            .map(|g| g * 100.0)
            .collect();
        (house, radiator, gains)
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
        let (house, radiator, gains) = unpack(p);
        house
            .iter()
            .zip(&assumed_house)
            .all(|(h, assumed)| (0.02..=0.85).contains(h) && (h - assumed).abs() <= 0.15)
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
        let (house, radiator, gains) = unpack(p);
        let candidate = MultiRoomModel {
            rooms: model
                .rooms
                .iter()
                .enumerate()
                .map(|(i, room)| Room {
                    name: room.name.clone(),
                    ua_w_per_k: ua_total * p[scale_idx] * house[i],
                    c_j_per_k: c_total * p[scale_idx + 1] * house[i],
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
            let step = if (2 * (n - 1)..2 * (n - 1) + n).contains(&i) {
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
            "the assumed split itself sits outside the fittable bounds (house share 2–85%, radiator share 0–85%, gains −500 to 2000 W), so a joint fit around it would not be meaningful"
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
                        let limit = if (2 * (n - 1)..2 * (n - 1) + n).contains(&i) {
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
    if fit_couplings {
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
    runs.sort_by(|a, b| a.1.total_cmp(&b.1));
    let (mut params, mut best_sse) = runs[0].clone();
    let dispersion_reason: Option<String> = if fit_couplings {
        runs.iter().skip(1).find_map(|(other, other_sse)| {
            if *other_sse > best_sse * 1.05 {
                return None;
            }
            let coupling_diff = (0..freed_couplings.len())
                .map(|k| (other[coupling_start + k] - params[coupling_start + k]).abs() * 10.0)
                .fold(0.0f64, f64::max);
            let share_diff = (0..2 * (n - 1))
                .map(|i| (other[i] - params[i]).abs())
                .fold(0.0f64, f64::max);
            if coupling_diff > 20.0 || share_diff > 0.04 {
                Some(format!(
                    "different starting points converge to different splits that fit almost equally well (coupling differing by up to {coupling_diff:.0} W/K, shares by up to {:.0} percentage points) — this series cannot separate coupling from shares/gains",
                    share_diff * 100.0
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
                let step = if (2 * (n - 1)..2 * (n - 1) + n).contains(&i) || i >= coupling_start {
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
                    reasons,
                    compared_points: residuals.len(),
                    residual_rmse_c: Some(residual_rmse_c),
                    share_only_rmse_c,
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
            let reasons = vec![if fit_couplings {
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
                    reasons,
                    compared_points: residuals.len(),
                    residual_rmse_c: Some(residual_rmse_c),
                    share_only_rmse_c,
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

    let (house, radiator, gains) = unpack(&params);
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
    let radiator_se: Vec<f64> = (0..n)
        .map(|i| {
            if i < n - 1 {
                se_of(&[n - 1 + i], &[1.0])
            } else {
                se_of(
                    &(n - 1..2 * (n - 1)).collect::<Vec<_>>(),
                    &vec![-1.0; n - 1],
                )
            }
        })
        .collect();
    let gain_se: Vec<f64> = (0..n)
        .map(|i| se_of(&[2 * (n - 1) + i], &[1.0]) * 100.0)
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
    if fit_couplings {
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
        if let Some(baseline) = share_only_rmse_c.or(assumed_rmse_c) {
            let required = 0.01f64.max(0.05 * baseline);
            if residual_rmse_c > baseline - required {
                coupling_reasons.push(format!(
                    "freeing coupling does not materially improve the simulated fit ({residual_rmse_c:.2} °C RMSE vs {baseline:.2} °C with coupling held assumed; need at least {required:.2} °C better) — the assumed coupling already explains the rooms as well as this series can tell"
                ));
            }
        }
    }
    if !post_reasons.is_empty() {
        let mut all_coupling_reasons = post_reasons.clone();
        all_coupling_reasons.extend(coupling_reasons);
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
                share_only_rmse_c,
                max_parameter_correlation: Some(coupling_max_correlation),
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
    } else if coupling_reasons.is_empty() {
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
            share_only_rmse_c,
            max_parameter_correlation: Some(coupling_max_correlation),
        }
    } else {
        RoomCouplingFitReport {
            fitted: None,
            reasons: coupling_reasons,
            compared_points: residuals.len(),
            residual_rmse_c: Some(residual_rmse_c),
            share_only_rmse_c,
            max_parameter_correlation: Some(coupling_max_correlation),
        }
    };
    (share_report, coupling_report)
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
    let (share_only_fit, _) = fit_room_joint(
        model,
        &slots_by_model_room,
        &usable_context,
        &fittable,
        &residuals,
        context_span_days,
        t_out_range,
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
        let (joint_share_fit, coupling_fit) = fit_room_joint(
            model,
            &slots_by_model_room,
            &usable_context,
            &fittable,
            &residuals,
            context_span_days,
            t_out_range,
            true,
            share_only_fit.residual_rmse_c,
        );
        if coupling_fit.is_fitted() {
            (joint_share_fit, coupling_fit)
        } else {
            (share_only_fit, coupling_fit)
        }
    };
    if share_fit.is_fitted() {
        notes.push(if coupling_fit.is_fitted() {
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
        false,
        "# BuildingManager synthetic per-room share export - not a real house.\n# Known truth: house shares 28/30/24/18%, radiator shares 30/28/26/16%, gains 100/250/20/80 W (front/kitchen/bedroom 1/bedroom 2), vs assumed 34/22/22/22%, 38/18/22/22%, 60/120/20/20 W. Heating varied in blocks so shares are identifiable.\ntimestamp_utc,room,temp_c,t_out_c,heating_w\n",
    )
}

/// Shared generator for the slice-13/14 synthetic exports: varied
/// 6-hour heating blocks (off / low / high, two mostly-off days),
/// synthetic outside weather, ±0.05 °C sensor noise, context columns
/// included. The variation is what makes shares, gains and coupling
/// separately identifiable; thermostat feedback would not.
pub(crate) fn synthetic_varied_heating_series_csv(
    model: &MultiRoomModel,
    days: usize,
    rich_coupling_excitation: bool,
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
        let t_out = if rich_coupling_excitation {
            4.0 + 5.0 * (hour * std::f64::consts::TAU / (24.0 * 5.0)).sin()
                + 2.0 * ((hour - 9.0) * std::f64::consts::TAU / 24.0).sin()
        } else {
            synthetic_weather(hour).0
        };
        let day = i / 48;
        let mut heating_w = if !rich_coupling_excitation && (day == 5 || day == 11) {
            if i % 48 < 36 {
                0.0
            } else {
                7000.0
            }
        } else if rich_coupling_excitation {
            // 72-hour blocks: rooms approach each level's steady
            // state (where coupling, UA share and radiator share
            // separate) and then decay through the internal walls
            // when heating stops. 12-hour blocks never get near
            // either regime and coupling stays inseparable.
            const RICH_LEVELS_W: [f64; 10] = [
                9000.0, 0.0, 3000.0, 6500.0, 1500.0, 8000.0, 0.0, 4500.0, 2500.0, 7000.0,
            ];
            RICH_LEVELS_W[(i / (48 * 3)) % RICH_LEVELS_W.len()]
        } else {
            LEVELS_W[(i / 12) % LEVELS_W.len()]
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
            heating_share: 0.48,
            internal_gain_w: 150.0,
            setpoint_c: None,
        },
        RoomShare {
            name: "Kitchen".to_string(),
            house_share: 0.24,
            heating_share: 0.18,
            internal_gain_w: 150.0,
            setpoint_c: None,
        },
        RoomShare {
            name: "Bedroom 1".to_string(),
            house_share: 0.23,
            heating_share: 0.18,
            internal_gain_w: 0.0,
            setpoint_c: None,
        },
        RoomShare {
            name: "Bedroom 2".to_string(),
            house_share: 0.21,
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
        true,
        "# BuildingManager synthetic per-room coupling export - not a real house.\n# Known truth: coupling front-kitchen 10, front-bedroom 1 65, front-bedroom 2 5, kitchen-bedroom 1 55, kitchen-bedroom 2 40, bedroom 1-bedroom 2 5 W/K, vs assumed 80/40/40/20/20/30 W/K; house shares 32/24/23/21%, radiator shares 48/18/18/16%, gains 150/150/0/0 W vs assumed 34/22/22/22%, 38/18/22/22%, 60/120/20/20 W. Heating varied in blocks and rooms driven apart so coupling is identifiable.\ntimestamp_utc,room,temp_c,t_out_c,heating_w\n",
    )
}

/// The same synthetic coupling export as JSON.
pub fn synthetic_room_coupling_series_json(days: usize) -> String {
    room_series_csv_to_json(&synthetic_room_coupling_series_csv(days))
}

/// The same synthetic per-room export as JSON.
pub fn synthetic_room_series_json(days: usize) -> String {
    room_series_csv_to_json(&synthetic_room_series_csv(days))
}

pub(crate) fn room_series_csv_to_json(csv: &str) -> String {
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

