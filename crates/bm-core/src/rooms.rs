use crate::*;

// ------------------------------------------------------------- multi-room
//
// Slices 9a/9b/10: the multi-room model, ported in idea (not code) from the
// retired Python prototype (`gas_model_multiroom.py`, removed 17 Dec
// 2026, in git history). The whole-house single-zone model above stays
// the default everywhere — advisory, alerts and the learning loop are
// untouched. This is an additional, opt-in lens: one thermal node per
// room, each with its own external heat loss (UA) and thermal mass
// (C), coupled to neighbouring rooms by a conductance (internal
// walls/doors), heated by a fixed radiator share of the total heat
// input, plus optional constant internal gains (cooking, people).
//
// Honest simplifications vs the Python prototype, stated rather than
// hidden: one node per room (the prototype had separate air + fabric
// states per room), and per-room parameters are *assumed splits* of
// the whole-house fit/prior — nothing here is measured per room yet,
// and with only whole-house meter data the room split is not
// identifiable. Per-room temperature series would be needed to fit
// room parameters; until then every output is an estimate carrying
// the whole-house uncertainty. Advisory only: a room setpoint here is
// a reporting reference (hours below it), never a control output —
// nothing is switched, and the deterministic controller above is
// unchanged.

/// One room as a single thermal node.
#[derive(Debug, Clone, PartialEq)]
pub struct Room {
    pub name: String,
    /// External heat-loss coefficient to outside, W/K. May be 0 for a
    /// purely internal room (it then only exchanges heat with neighbours).
    pub ua_w_per_k: f64,
    /// Thermal mass, J/K. Must be positive.
    pub c_j_per_k: f64,
    /// Share of total heating output delivered to this room (radiator
    /// share). Shares are normalised in simulation, so they need not
    /// sum to exactly 1; 0 means no radiator / radiator off.
    pub heating_share: f64,
    /// Constant internal gains, W (cooking, occupants, appliances).
    /// An assumed average, not a measurement. May be negative in the
    /// model (constant heat sink / fitted equivalent correction);
    /// assumed values a person edits are kept at 0-2000 W.
    pub internal_gain_w: f64,
    /// Reporting reference only: hours below this are summarised.
    /// Never drives heating in this slice.
    pub setpoint_c: Option<f64>,
}

/// Heat exchange between two rooms through internal walls/doors.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RoomCoupling {
    pub a: usize,
    pub b: usize,
    /// Conductance, W/K. Heat flows from the warmer room to the colder.
    pub conductance_w_per_k: f64,
}

/// A house as coupled room nodes. Construct, then `validate` (every
/// simulation entry point validates first and refuses bad input with a
/// plain-English reason rather than producing silent nonsense).
#[derive(Debug, Clone, PartialEq)]
pub struct MultiRoomModel {
    pub rooms: Vec<Room>,
    pub couplings: Vec<RoomCoupling>,
}

/// How one room takes its share of a whole-house model. `house_share`
/// splits both UA and C (so room time constants start equal to the
/// whole house's); heating share and setpoint are separate because
/// radiators are rarely sized exactly to room losses — that mismatch
/// is precisely why bedrooms undershoot and kitchens overshoot.
#[derive(Debug, Clone, PartialEq)]
pub struct RoomShare {
    pub name: String,
    pub house_share: f64,
    pub heating_share: f64,
    pub internal_gain_w: f64,
    pub setpoint_c: Option<f64>,
}

/// Result of a multi-room simulation over a step series.
#[derive(Debug, Clone, PartialEq)]
pub struct MultiRoomSimulation {
    /// Room temperatures at each step boundary: `temps_c[0]` is the
    /// initial state, `temps_c[k + 1]` after step `k`. Inner vectors
    /// are in room order.
    pub temps_c: Vec<Vec<f64>>,
    pub dt_hours: f64,
    /// Energy accounting over the whole run, kWh of heat. Conservation:
    /// `stored_change_kwh ≈ heating_kwh + gains_kwh − external_loss_kwh`
    /// (coupling moves heat between rooms; it creates/destroys none).
    pub heating_kwh: f64,
    pub gains_kwh: f64,
    /// Heat lost to outside; negative if outside was warmer than inside.
    pub external_loss_kwh: f64,
    pub stored_change_kwh: f64,
}

/// Per-room summary of a simulation, for display and frost checks.
#[derive(Debug, Clone, PartialEq)]
pub struct RoomSummary {
    pub name: String,
    pub initial_c: f64,
    pub final_c: f64,
    pub min_c: f64,
    pub max_c: f64,
    /// Hours (step-end samples × dt) below the room's setpoint, if set.
    pub hours_below_setpoint: Option<f64>,
    /// Hours at or below the frost threshold used for the summary.
    pub hours_at_or_below_frost_c: f64,
    /// True if the room reached the frost threshold at any sample.
    pub frost_risk: bool,
}

impl MultiRoomModel {
    pub fn total_ua_w_per_k(&self) -> f64 {
        self.rooms.iter().map(|r| r.ua_w_per_k).sum()
    }
    pub fn total_c_j_per_k(&self) -> f64 {
        self.rooms.iter().map(|r| r.c_j_per_k).sum()
    }

    /// Split a whole-house model (prior or fitted) into rooms. The
    /// split preserves total UA and total C exactly; house shares must
    /// sum to 1 (within 1e-6) so nothing is silently invented or lost.
    pub fn split_whole_house(
        whole: &ThermalModel,
        shares: &[RoomShare],
        couplings: Vec<RoomCoupling>,
    ) -> Result<MultiRoomModel, String> {
        if !whole.ua_w_per_k.is_finite()
            || !whole.c_j_per_k.is_finite()
            || whole.ua_w_per_k < 0.0
            || whole.c_j_per_k <= 0.0
        {
            return Err("whole-house model has invalid UA/C".to_string());
        }
        let total_share: f64 = shares.iter().map(|s| s.house_share).sum();
        if shares.is_empty() || (total_share - 1.0).abs() > 1e-6 {
            return Err(format!(
                "room house shares must sum to 1 (got {total_share:.4})"
            ));
        }
        let rooms = shares
            .iter()
            .map(|s| Room {
                name: s.name.clone(),
                ua_w_per_k: whole.ua_w_per_k * s.house_share,
                c_j_per_k: whole.c_j_per_k * s.house_share,
                heating_share: s.heating_share,
                internal_gain_w: s.internal_gain_w,
                setpoint_c: s.setpoint_c,
            })
            .collect();
        let model = MultiRoomModel { rooms, couplings };
        model.validate()?;
        Ok(model)
    }

    /// Synthetic sample house: front room (thermostat), kitchen and two
    /// bedrooms — the retired prototype's room set and assumed radiator
    /// shares/couplings, as a split of whatever whole-house model is
    /// passed in. Assumed, not measured; labelled as such wherever shown.
    pub fn sample_house(whole: &ThermalModel) -> MultiRoomModel {
        MultiRoomModel::split_whole_house(whole, &sample_room_shares(), sample_room_couplings())
            .expect("sample house shares sum to 1")
    }

    /// Build the multi-room model from a (possibly user-edited) assumed
    /// room split of the whole-house model (slice 9b), with the
    /// default assumed internal-wall couplings for the room count
    /// (see `default_room_couplings`). Room shares are validated and
    /// must sum to 1 (see `normalise_room_shares` for the editing
    /// path).
    pub fn from_room_shares(
        whole: &ThermalModel,
        shares: &[RoomShare],
    ) -> Result<MultiRoomModel, String> {
        let couplings = default_room_couplings(shares.len());
        MultiRoomModel::from_room_shares_and_couplings(whole, shares, &couplings)
    }

    /// As `from_room_shares`, with explicit (possibly user-edited,
    /// slice 10) assumed internal-wall couplings. Shares, gains,
    /// reporting setpoints and couplings are all validated in plain
    /// English; every one of them remains an assumption, labelled as
    /// such wherever shown — editing a guess does not make it a
    /// measurement.
    pub fn from_room_shares_and_couplings(
        whole: &ThermalModel,
        shares: &[RoomShare],
        couplings: &[RoomCoupling],
    ) -> Result<MultiRoomModel, String> {
        validate_room_shares(shares)?;
        validate_room_couplings(couplings, shares.len())?;
        MultiRoomModel::split_whole_house(whole, shares, couplings.to_vec())
    }

    /// Same rooms with every external UA scaled — the uncertainty lens:
    /// run at (1 − u) and (1 + u) to bracket room temperatures at the
    /// whole-house uncertainty u. Coupling is left unscaled (internal
    /// walls are not what the meter fit is uncertain about).
    pub fn with_ua_scale(&self, factor: f64) -> MultiRoomModel {
        let mut m = self.clone();
        for room in &mut m.rooms {
            room.ua_w_per_k *= factor;
        }
        m
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.rooms.is_empty() {
            return Err("multi-room model has no rooms".to_string());
        }
        for (i, room) in self.rooms.iter().enumerate() {
            if room.name.trim().is_empty() {
                return Err(format!("room {i} has no name"));
            }
            if self.rooms[..i].iter().any(|r| r.name == room.name) {
                return Err(format!("duplicate room name '{}'", room.name));
            }
            if !room.ua_w_per_k.is_finite() || room.ua_w_per_k < 0.0 {
                return Err(format!("room '{}' has invalid UA", room.name));
            }
            if !room.c_j_per_k.is_finite() || room.c_j_per_k <= 0.0 {
                return Err(format!("room '{}' has invalid thermal mass", room.name));
            }
            if !room.heating_share.is_finite() || room.heating_share < 0.0 {
                return Err(format!("room '{}' has invalid heating share", room.name));
            }
            // Negative gains are allowed in the model: a constant
            // heat sink (open window, slice-11 fitted equivalent
            // correction). Assumed gains a person types stay
            // 0-2000 W via `validate_room_shares`.
            if !room.internal_gain_w.is_finite() {
                return Err(format!("room '{}' has invalid internal gains", room.name));
            }
            if let Some(sp) = room.setpoint_c {
                if !sp.is_finite() {
                    return Err(format!("room '{}' has invalid setpoint", room.name));
                }
            }
        }
        for (i, c) in self.couplings.iter().enumerate() {
            if c.a >= self.rooms.len() || c.b >= self.rooms.len() {
                return Err("coupling refers to a room that does not exist".to_string());
            }
            if c.a == c.b {
                return Err(format!(
                    "room '{}' cannot be coupled to itself",
                    self.rooms[c.a].name
                ));
            }
            if !c.conductance_w_per_k.is_finite() || c.conductance_w_per_k < 0.0 {
                return Err("coupling conductance must be zero or more".to_string());
            }
            let dup = self.couplings[..i]
                .iter()
                .any(|o| (o.a == c.a && o.b == c.b) || (o.a == c.b && o.b == c.a));
            if dup {
                return Err(format!(
                    "duplicate coupling between '{}' and '{}'",
                    self.rooms[c.a].name, self.rooms[c.b].name
                ));
            }
        }
        Ok(())
    }

    /// Advance all rooms by `dt_hours` at constant outside temperature
    /// and total heating output (split by normalised radiator shares).
    /// Explicit Euler with internal sub-stepping so a coarse caller
    /// step (e.g. hourly forecast) stays stable for small/fast rooms.
    pub fn step(
        &self,
        temps_c: &[f64],
        t_out_c: f64,
        total_heating_w: f64,
        dt_hours: f64,
    ) -> Result<Vec<f64>, String> {
        let sim = self.simulate(temps_c, &[t_out_c], &[total_heating_w], dt_hours)?;
        Ok(sim.temps_c.into_iter().nth(1).unwrap_or_default())
    }

    /// Simulate over a forecast horizon: one outside temperature and
    /// one total heating output per step, each step `dt_hours` long.
    pub fn simulate(
        &self,
        initial_c: &[f64],
        outdoor_c: &[f64],
        heating_w: &[f64],
        dt_hours: f64,
    ) -> Result<MultiRoomSimulation, String> {
        self.validate()?;
        if initial_c.len() != self.rooms.len() {
            return Err(format!(
                "expected {} initial room temperatures, got {}",
                self.rooms.len(),
                initial_c.len()
            ));
        }
        if outdoor_c.len() != heating_w.len() {
            return Err(format!(
                "outside series ({} steps) and heating series ({} steps) differ in length",
                outdoor_c.len(),
                heating_w.len()
            ));
        }
        if !dt_hours.is_finite() || dt_hours <= 0.0 {
            return Err("step length must be a positive number of hours".to_string());
        }
        if initial_c
            .iter()
            .chain(outdoor_c)
            .chain(heating_w)
            .any(|v| !v.is_finite())
        {
            return Err("temperatures and heating must be finite numbers".to_string());
        }
        if heating_w.iter().any(|q| *q < 0.0) {
            return Err("heating output cannot be negative".to_string());
        }
        let share_total: f64 = self.rooms.iter().map(|r| r.heating_share).sum();
        if share_total <= 0.0 && heating_w.iter().any(|q| *q > 0.0) {
            return Err("heating is on but no room has a radiator share to receive it".to_string());
        }
        // Sub-step so dt <= 0.2 * fastest room time constant (external
        // loss + all couplings), keeping explicit Euler stable/accurate.
        let mut min_tau_h = f64::INFINITY;
        for (i, room) in self.rooms.iter().enumerate() {
            let g: f64 = room.ua_w_per_k
                + self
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
        let sub_dt_h = dt_hours / substeps as f64;
        let mut temps: Vec<f64> = initial_c.to_vec();
        let mut trajectory = vec![temps.clone()];
        let (mut heating_kwh, mut gains_kwh, mut external_loss_kwh) = (0.0, 0.0, 0.0);
        for step in 0..outdoor_c.len() {
            let t_out = outdoor_c[step];
            let q_total = heating_w[step];
            for _ in 0..substeps {
                // Energy accounting at sub-step start temperatures makes
                // conservation exact for the Euler update below.
                heating_kwh += q_total * sub_dt_h / 1000.0;
                let mut next = temps.clone();
                for (i, room) in self.rooms.iter().enumerate() {
                    let q_room = if share_total > 0.0 {
                        q_total * room.heating_share / share_total
                    } else {
                        0.0
                    };
                    let external_w = room.ua_w_per_k * (temps[i] - t_out);
                    let mut coupling_w = 0.0;
                    for c in &self.couplings {
                        if c.a == i {
                            coupling_w += c.conductance_w_per_k * (temps[i] - temps[c.b]);
                        } else if c.b == i {
                            coupling_w += c.conductance_w_per_k * (temps[i] - temps[c.a]);
                        }
                    }
                    gains_kwh += room.internal_gain_w * sub_dt_h / 1000.0;
                    external_loss_kwh += external_w * sub_dt_h / 1000.0;
                    next[i] = temps[i]
                        + sub_dt_h
                            * 3600.0
                            * (q_room + room.internal_gain_w - external_w - coupling_w)
                            / room.c_j_per_k;
                }
                temps = next;
            }
            trajectory.push(temps.clone());
        }
        let stored_change_kwh: f64 = self
            .rooms
            .iter()
            .zip(&temps)
            .zip(initial_c)
            .map(|((room, end), start)| room.c_j_per_k * (end - start) / 3.6e6)
            .sum();
        Ok(MultiRoomSimulation {
            temps_c: trajectory,
            dt_hours,
            heating_kwh,
            gains_kwh,
            external_loss_kwh,
            stored_change_kwh,
        })
    }

    /// Steady-state room temperatures at constant outside temperature
    /// and heating output — solves the linear balance exactly
    /// (Gaussian elimination; room counts are small). Errors if the
    /// system is singular, e.g. no room loses heat to outside.
    pub fn steady_state_c(&self, t_out_c: f64, total_heating_w: f64) -> Result<Vec<f64>, String> {
        self.validate()?;
        if !t_out_c.is_finite() || !total_heating_w.is_finite() || total_heating_w < 0.0 {
            return Err(
                "steady state needs a finite outside temperature and heating >= 0".to_string(),
            );
        }
        let n = self.rooms.len();
        let share_total: f64 = self.rooms.iter().map(|r| r.heating_share).sum();
        if share_total <= 0.0 && total_heating_w > 0.0 {
            return Err("heating is on but no room has a radiator share to receive it".to_string());
        }
        // (UA_i + sum_j G_ij) T_i - sum_j G_ij T_j
        //     = UA_i * T_out + share_i * Q + gains_i
        let mut a: Vec<Vec<f64>> = vec![vec![0.0; n + 1]; n];
        for (i, room) in self.rooms.iter().enumerate() {
            a[i][i] = room.ua_w_per_k;
            let q_room = if share_total > 0.0 {
                total_heating_w * room.heating_share / share_total
            } else {
                0.0
            };
            a[i][n] = room.ua_w_per_k * t_out_c + q_room + room.internal_gain_w;
        }
        for c in &self.couplings {
            a[c.a][c.a] += c.conductance_w_per_k;
            a[c.b][c.b] += c.conductance_w_per_k;
            a[c.a][c.b] -= c.conductance_w_per_k;
            a[c.b][c.a] -= c.conductance_w_per_k;
        }
        for col in 0..n {
            let pivot = (col..n)
                .max_by(|&x, &y| a[x][col].abs().total_cmp(&a[y][col].abs()))
                .unwrap();
            if a[pivot][col].abs() < 1e-12 {
                return Err(
                    "no steady state: heat has no path out of the house (all room UA zero?)"
                        .to_string(),
                );
            }
            a.swap(col, pivot);
            for row in 0..n {
                if row != col && a[row][col] != 0.0 {
                    let factor = a[row][col] / a[col][col];
                    for k in col..=n {
                        a[row][k] -= factor * a[col][k];
                    }
                }
            }
        }
        Ok((0..n).map(|i| a[i][n] / a[i][i]).collect())
    }

    /// Per-room summaries of a simulation. `frost_threshold_c` matches
    /// the slice-7a alert default (7 °C) unless the caller says else.
    pub fn summarise(&self, sim: &MultiRoomSimulation, frost_threshold_c: f64) -> Vec<RoomSummary> {
        self.rooms
            .iter()
            .enumerate()
            .map(|(i, room)| {
                let series: Vec<f64> = sim.temps_c.iter().map(|t| t[i]).collect();
                let step_ends = &series[1.min(series.len())..];
                RoomSummary {
                    name: room.name.clone(),
                    initial_c: series.first().copied().unwrap_or(f64::NAN),
                    final_c: series.last().copied().unwrap_or(f64::NAN),
                    min_c: series.iter().copied().fold(f64::INFINITY, f64::min),
                    max_c: series.iter().copied().fold(f64::NEG_INFINITY, f64::max),
                    hours_below_setpoint: room.setpoint_c.map(|sp| {
                        step_ends.iter().filter(|t| **t < sp).count() as f64 * sim.dt_hours
                    }),
                    hours_at_or_below_frost_c: step_ends
                        .iter()
                        .filter(|t| **t <= frost_threshold_c)
                        .count() as f64
                        * sim.dt_hours,
                    frost_risk: series.iter().any(|t| *t <= frost_threshold_c),
                }
            })
            .collect()
    }
}

/// The sample house's assumed room split (slice 9a): front room
/// (thermostat), kitchen and two bedrooms — the retired prototype's
/// room set and assumed shares. This is the default until the user
/// edits the assumptions on the dashboard (slices 9b/10); assumed, not
/// measured, and labelled as such wherever shown.
pub fn sample_room_shares() -> Vec<RoomShare> {
    let share = |name: &str, house: f64, heating: f64, gain: f64, setpoint: f64| RoomShare {
        name: name.to_string(),
        house_share: house,
        heating_share: heating,
        internal_gain_w: gain,
        setpoint_c: Some(setpoint),
    };
    vec![
        share("Front room", 0.34, 0.38, 60.0, 20.5),
        share("Kitchen", 0.22, 0.18, 120.0, 20.0),
        share("Bedroom 1", 0.22, 0.22, 20.0, 18.0),
        share("Bedroom 2", 0.22, 0.22, 20.0, 18.0),
    ]
}

/// The sample house's assumed internal-wall couplings, W/K.
/// Indices: 0 front, 1 kitchen, 2 bedroom 1, 3 bedroom 2.
pub fn sample_room_couplings() -> Vec<RoomCoupling> {
    let coupling = |a: usize, b: usize, g: f64| RoomCoupling {
        a,
        b,
        conductance_w_per_k: g,
    };
    vec![
        coupling(0, 1, 80.0),
        coupling(0, 2, 40.0),
        coupling(0, 3, 40.0),
        coupling(1, 2, 20.0),
        coupling(1, 3, 20.0),
        coupling(2, 3, 30.0),
    ]
}

/// The assumed internal-wall couplings used until the user edits them
/// (slice 10): the sample house's couplings for a four-room split (by
/// position — front room to kitchen strongest), and a simple 40 W/K
/// chain between neighbouring rooms for any other room count. These
/// are exactly the couplings pre-slice-10 builds applied implicitly,
/// so older settings files behave as before. Assumed, not measured.
pub fn default_room_couplings(room_count: usize) -> Vec<RoomCoupling> {
    if room_count == 4 {
        sample_room_couplings()
    } else {
        (0..room_count.saturating_sub(1))
            .map(|i| RoomCoupling {
                a: i,
                b: i + 1,
                conductance_w_per_k: 40.0,
            })
            .collect()
    }
}

/// Largest internal-wall conductance the editing path accepts, W/K.
/// The sample house's strongest coupling (front room to kitchen,
/// effectively open-plan) is 80 W/K; 500 W/K would be a very large
/// opening between rooms. Beyond that is a typing error, not a house
/// — refused rather than simulated. (The thermal model itself
/// accepts any non-negative conductance; this cap is for assumed
/// parameters a person types, like the gains/setpoint bounds in
/// `validate_room_shares`.)
pub const MAX_ROOM_COUPLING_W_PER_K: f64 = 500.0;

/// Check assumed internal-wall couplings are usable, in plain
/// English. Zero is allowed (well-insulated internal wall, doors
/// kept shut — or simply "no heat exchange assumed"); a pair may
/// also be absent entirely, which means the same.
pub fn validate_room_couplings(
    couplings: &[RoomCoupling],
    room_count: usize,
) -> Result<(), String> {
    for (i, c) in couplings.iter().enumerate() {
        if c.a >= room_count || c.b >= room_count {
            return Err("internal-wall coupling refers to a room that does not exist".to_string());
        }
        if c.a == c.b {
            return Err("a room cannot be coupled to itself".to_string());
        }
        if !c.conductance_w_per_k.is_finite()
            || !(0.0..=MAX_ROOM_COUPLING_W_PER_K).contains(&c.conductance_w_per_k)
        {
            return Err(format!(
                "internal-wall coupling must be between 0 and {MAX_ROOM_COUPLING_W_PER_K:.0} W/K"
            ));
        }
        let dup = couplings[..i]
            .iter()
            .any(|o| (o.a == c.a && o.b == c.b) || (o.a == c.b && o.b == c.a));
        if dup {
            return Err("duplicate internal-wall coupling between the same two rooms".to_string());
        }
    }
    Ok(())
}

/// Settings-file encoding of the assumed internal-wall couplings
/// (slice 10), one line: `a-b:conductance_w_per_k` per pair (room
/// indices into the `room_shares` order), pairs separated by `;`.
/// An empty list encodes as an empty line, meaning no coupling.
pub fn room_couplings_to_settings(couplings: &[RoomCoupling]) -> String {
    couplings
        .iter()
        .map(|c| format!("{}-{}:{:.1}", c.a, c.b, c.conductance_w_per_k))
        .collect::<Vec<_>>()
        .join(";")
}

/// Parse the settings line back. `None` on anything unusable — the
/// caller falls back to `default_room_couplings`, so a corrupt or
/// hand-edited line never blocks loading the profile (same rule as
/// `room_shares`). An empty line is usable and means no coupling.
pub fn room_couplings_from_settings(line: &str, room_count: usize) -> Option<Vec<RoomCoupling>> {
    if line.trim().is_empty() {
        return Some(Vec::new());
    }
    let mut couplings = Vec::new();
    for part in line.split(';') {
        let (pair, conductance) = part.split_once(':')?;
        let (a, b) = pair.split_once('-')?;
        couplings.push(RoomCoupling {
            a: a.trim().parse().ok()?,
            b: b.trim().parse().ok()?,
            conductance_w_per_k: conductance.trim().parse().ok()?,
        });
    }
    validate_room_couplings(&couplings, room_count).ok()?;
    Some(couplings)
}

/// Check an assumed room split is usable, in plain English. House
/// shares must be positive (a room with no share would have no
/// thermal mass) and sum to 1; radiator shares may be zero (radiator
/// off / no radiator) but at least one room must receive heat.
pub fn validate_room_shares(shares: &[RoomShare]) -> Result<(), String> {
    if shares.is_empty() || shares.len() > 12 {
        return Err("room split needs between 1 and 12 rooms".to_string());
    }
    for (i, room) in shares.iter().enumerate() {
        if room.name.trim().is_empty() {
            return Err(format!("room {} has no name", i + 1));
        }
        if shares[..i].iter().any(|r| r.name == room.name) {
            return Err(format!("duplicate room name '{}'", room.name));
        }
        if !room.house_share.is_finite() || room.house_share <= 0.0 {
            return Err(format!(
                "room '{}' needs a positive share of the house",
                room.name
            ));
        }
        if !room.heating_share.is_finite() || room.heating_share < 0.0 {
            return Err(format!(
                "room '{}' has an invalid radiator share",
                room.name
            ));
        }
        if !room.internal_gain_w.is_finite() || !(0.0..=2000.0).contains(&room.internal_gain_w) {
            return Err(format!(
                "room '{}' has implausible internal gains",
                room.name
            ));
        }
        if let Some(sp) = room.setpoint_c {
            if !sp.is_finite() || !(5.0..=30.0).contains(&sp) {
                return Err(format!("room '{}' has an implausible setpoint", room.name));
            }
        }
    }
    let house_total: f64 = shares.iter().map(|r| r.house_share).sum();
    if (house_total - 1.0).abs() > 1e-6 {
        return Err(format!(
            "room house shares must sum to 1 (got {house_total:.4})"
        ));
    }
    if shares.iter().map(|r| r.heating_share).sum::<f64>() <= 0.0 {
        return Err("at least one room needs a radiator share above zero".to_string());
    }
    Ok(())
}

/// The editing path (slice 9b dashboard form): percentages a person
/// typed rarely sum to exactly 100, so rescale house and radiator
/// shares proportionally to sum to 1 — the relative sizes the user
/// asked for are kept, and the dashboard shows the rescaled values.
/// Refuses nonsense (non-positive house share, no radiator anywhere)
/// rather than silently inventing a split.
pub fn normalise_room_shares(shares: &[RoomShare]) -> Result<Vec<RoomShare>, String> {
    let house_total: f64 = shares.iter().map(|r| r.house_share).sum();
    let heating_total: f64 = shares.iter().map(|r| r.heating_share).sum();
    if !house_total.is_finite() || house_total <= 0.0 {
        return Err("room house shares must add up to more than zero".to_string());
    }
    if !heating_total.is_finite() || heating_total <= 0.0 {
        return Err("at least one room needs a radiator share above zero".to_string());
    }
    let normalised: Vec<RoomShare> = shares
        .iter()
        .map(|r| RoomShare {
            house_share: r.house_share / house_total,
            heating_share: r.heating_share / heating_total,
            ..r.clone()
        })
        .collect();
    validate_room_shares(&normalised)?;
    Ok(normalised)
}

/// Settings-file encoding of the assumed room split (slice 9b), one
/// line: `Name|house_share|heating_share|gain_w|setpoint_c` per room,
/// rooms separated by `;`, empty setpoint = none. Names are sanitised
/// of the separators so the line always parses back.
pub fn room_shares_to_settings(shares: &[RoomShare]) -> String {
    shares
        .iter()
        .map(|r| {
            format!(
                "{}|{:.4}|{:.4}|{:.0}|{}",
                r.name.replace(['|', ';', '=', '\n'], " "),
                r.house_share,
                r.heating_share,
                r.internal_gain_w,
                r.setpoint_c
                    .map(|sp| format!("{sp:.1}"))
                    .unwrap_or_default()
            )
        })
        .collect::<Vec<_>>()
        .join(";")
}

/// Parse the settings line back. `None` on anything unusable — the
/// caller falls back to the sample split, so a corrupt or hand-edited
/// line never blocks loading the profile (same rule as tariff bands).
/// Shares are renormalised, so rounding in the file cannot break the
/// sum-to-1 requirement.
pub fn room_shares_from_settings(line: &str) -> Option<Vec<RoomShare>> {
    let mut shares = Vec::new();
    for part in line.split(';') {
        let fields: Vec<&str> = part.split('|').collect();
        if fields.len() != 5 {
            return None;
        }
        shares.push(RoomShare {
            name: fields[0].trim().to_string(),
            house_share: fields[1].trim().parse().ok()?,
            heating_share: fields[2].trim().parse().ok()?,
            internal_gain_w: fields[3].trim().parse().ok()?,
            setpoint_c: if fields[4].trim().is_empty() {
                None
            } else {
                Some(fields[4].trim().parse().ok()?)
            },
        });
    }
    normalise_room_shares(&shares).ok()
}

/// The sample multi-room scenario as JSON (slice 9a): the assumed room
/// split of a whole-house model, for inspection/editing. Committed
/// example: `scenarios/multi_room_example.json`. Descriptive only —
/// nothing parses it back yet, and it says so in the file.
pub fn sample_multi_room_scenario_json(whole: &ThermalModel) -> String {
    let model = MultiRoomModel::sample_house(whole);
    let mut out = String::from(
        "{\n  \"name\": \"multi_room_example\",\n  \"description\": \"Slice 9a sample: front room (thermostat), kitchen, two bedrooms as an assumed split of the whole-house model. Room shares, radiator shares and couplings are assumed, not measured; per-room fitting needs per-room temperature series. Descriptive example only - nothing parses this file back yet.\",\n",
    );
    out.push_str(&format!(
        "  \"whole_house\": {{ \"ua_w_per_k\": {:.1}, \"c_mj_per_k\": {:.2} }},\n  \"rooms\": [\n",
        whole.ua_w_per_k,
        whole.c_j_per_k / 1.0e6
    ));
    for (i, room) in model.rooms.iter().enumerate() {
        out.push_str(&format!(
            "    {{ \"name\": \"{}\", \"ua_w_per_k\": {:.1}, \"c_mj_per_k\": {:.2}, \"heating_share\": {:.2}, \"internal_gain_w\": {:.0}, \"setpoint_c\": {} }}{}\n",
            room.name,
            room.ua_w_per_k,
            room.c_j_per_k / 1.0e6,
            room.heating_share,
            room.internal_gain_w,
            room.setpoint_c
                .map(|sp| format!("{sp:.1}"))
                .unwrap_or_else(|| "null".to_string()),
            if i + 1 < model.rooms.len() { "," } else { "" }
        ));
    }
    out.push_str("  ],\n  \"couplings\": [\n");
    for (i, c) in model.couplings.iter().enumerate() {
        out.push_str(&format!(
            "    {{ \"between\": [\"{}\", \"{}\"], \"conductance_w_per_k\": {:.0} }}{}\n",
            model.rooms[c.a].name,
            model.rooms[c.b].name,
            c.conductance_w_per_k,
            if i + 1 < model.couplings.len() {
                ","
            } else {
                ""
            }
        ));
    }
    out.push_str("  ]\n}\n");
    out
}

