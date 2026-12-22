use crate::*;

// -------------------------------------------------------------- controller

pub const MIN_SETPOINT_C: f64 = 12.0; // frost protection floor
pub const MAX_SETPOINT_C: f64 = 22.0;
pub const MIN_SWITCH_MINUTES: f64 = 30.0; // anti-short-cycle

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    Home,
    AwayPetHome,
    AwayEmpty,
    Holiday,
}

/// Deterministic controller. Every suggestion — human, schedule or LLM —
/// passes through here and is clamped. Manual override always wins.
#[derive(Debug, Clone)]
pub struct Controller {
    pub demand_on: bool,
    pub minutes_since_switch: f64,
    pub override_setpoint_c: Option<f64>,
}

impl Controller {
    pub fn new() -> Controller {
        Controller {
            demand_on: false,
            minutes_since_switch: 1e9,
            override_setpoint_c: None,
        }
    }

    pub fn setpoint(&self, p: &HouseProfile, presence: Presence, night: bool) -> f64 {
        let raw = if let Some(o) = self.override_setpoint_c {
            o
        } else {
            match presence {
                Presence::Home if night => p.night_setback_c,
                Presence::Home => p.comfort_c,
                // Pet home alone: shallower setback than empty house.
                Presence::AwayPetHome => p.away_c.max(16.0),
                Presence::AwayEmpty => p.away_c,
                Presence::Holiday => MIN_SETPOINT_C,
            }
        };
        // Non-finite raw (NaN/inf from a bad suggestion or profile)
        // falls back to the frost floor, never propagates.
        if raw.is_finite() {
            raw.clamp(MIN_SETPOINT_C, MAX_SETPOINT_C)
        } else {
            MIN_SETPOINT_C
        }
    }

    /// One control tick. Returns heating demand. Hysteresis ±0.3 °C and
    /// anti-short-cycle; frost floor overrides anti-short-cycle.
    pub fn tick(
        &mut self,
        p: &HouseProfile,
        presence: Presence,
        night: bool,
        t_in: f64,
        dt_minutes: f64,
    ) -> bool {
        self.minutes_since_switch += dt_minutes;
        let sp = self.setpoint(p, presence, night);
        let want = if t_in < sp - 0.3 {
            true
        } else if t_in > sp + 0.3 {
            false
        } else {
            self.demand_on
        };
        let frost = t_in < MIN_SETPOINT_C + 0.5;
        if want != self.demand_on
            && (self.minutes_since_switch >= MIN_SWITCH_MINUTES || (want && frost))
        {
            self.demand_on = want;
            self.minutes_since_switch = 0.0;
        }
        self.demand_on
    }

    /// Gate for LLM/supervisor suggestions: adopted only in bounds and
    /// confident enough; otherwise ignored (and the caller logs it).
    pub fn accept_suggestion(&self, suggested_c: Option<f64>, confidence: f64) -> Option<f64> {
        match suggested_c {
            Some(s) if (MIN_SETPOINT_C..=MAX_SETPOINT_C).contains(&s) && confidence >= 0.5 => {
                Some(s)
            }
            _ => None,
        }
    }
}

impl Default for Controller {
    fn default() -> Self {
        Self::new()
    }
}

