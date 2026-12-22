use crate::*;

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
    pub(crate) fn field(json: &str, key: &str) -> Option<f64> {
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

pub(crate) fn json_array_body<'a>(json: &'a str, key: &str) -> Option<&'a str> {
    let at = json.find(key)? + key.len();
    let rest = json[at..].trim_start();
    let rest = rest.strip_prefix(':')?.trim_start().strip_prefix('[')?;
    let end = rest.find(']')?;
    Some(&rest[..end])
}

pub(crate) fn json_string_array(json: &str, key: &str) -> Option<Vec<String>> {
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

pub(crate) fn json_number_array(json: &str, key: &str) -> Option<Vec<Option<f64>>> {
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

