use crate::*;
use std::fmt;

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

pub(crate) fn url_escape(s: &str) -> String {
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

pub(crate) fn json_escape(s: &str) -> String {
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
pub(crate) fn json_string_field(json: &str, key: &str) -> Option<String> {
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
pub(crate) fn json_objects(json: &str) -> Vec<String> {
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
        if let Some(id) = json_string_field(&o, "id").or_else(|| json_string_field(&o, "veId")) {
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
    json_objects(json)
        .iter()
        // Leaf objects only: the entity wrapper also contains the first
        // classifier/id pair textually, and must not pose as a resource.
        .filter(|o| !o[1..].contains('{'))
        .filter_map(|o| {
            let classifier = json_string_field(o, "classifier")?;
            let id = json_string_field(o, "id")?;
            Some(BrightResource {
                id,
                classifier,
                name: json_string_field(o, "name").unwrap_or_default(),
            })
        })
        .collect()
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

