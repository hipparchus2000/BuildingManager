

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

pub(crate) fn norm_header(h: &str) -> String {
    h.trim()
        .trim_matches('"')
        .to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect()
}

pub(crate) fn find_col(headers: &[String], aliases: &[&str]) -> Option<usize> {
    headers.iter().position(|h| aliases.contains(&h.as_str()))
}

pub(crate) fn csv_fields(line: &str) -> Vec<String> {
    // The Bright merged shape has no quoted commas; strip simple quotes.
    line.split(',')
        .map(|f| f.trim().trim_matches('"').trim().to_string())
        .collect()
}

pub(crate) fn parse_opt_number(s: Option<&String>) -> Option<f64> {
    let s = s?.trim();
    if s.is_empty() || s.eq_ignore_ascii_case("null") || s.eq_ignore_ascii_case("none") || s == "-"
    {
        return None;
    }
    s.parse::<f64>().ok().filter(|v| v.is_finite())
}

/// Days from civil date (Howard Hinnant's algorithm), no date dependency.
pub(crate) fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

pub(crate) fn civil_from_days(z: i64) -> (i64, i64, i64) {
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

pub(crate) fn format_epoch_minutes(epoch_minutes: i64) -> String {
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

