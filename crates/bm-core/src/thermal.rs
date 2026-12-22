use crate::*;

// ----------------------------------------------------------------- thermal

/// Single-zone grey-box model: dT/dt = (Q − UA·(T_in − T_out)) / C.
/// Same equations as simulator/identify.py, ported to the shared core.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThermalModel {
    pub ua_w_per_k: f64,
    pub c_j_per_k: f64,
}

impl ThermalModel {
    pub fn from_profile(p: &HouseProfile) -> ThermalModel {
        ThermalModel {
            ua_w_per_k: p.prior_ua_w_per_k(),
            c_j_per_k: p.prior_c_mj_per_k() * 1.0e6,
        }
    }
    pub fn tau_hours(&self) -> f64 {
        self.c_j_per_k / self.ua_w_per_k / 3600.0
    }
    /// Advance inside temperature by dt_hours with heat input q_watts.
    pub fn step(&self, t_in: f64, t_out: f64, q_watts: f64, dt_hours: f64) -> f64 {
        t_in + dt_hours * 3600.0 * (q_watts - self.ua_w_per_k * (t_in - t_out)) / self.c_j_per_k
    }
    /// Hours of pre-heat to reach `target` from `t_in` at constant outside
    /// temperature and boiler output — the advisory headline number.
    pub fn preheat_hours(&self, t_in: f64, target: f64, t_out: f64, q_watts: f64) -> Option<f64> {
        if t_in >= target {
            return Some(0.0);
        }
        // Steady state with heating on; unreachable target => None.
        let t_ss = t_out + q_watts / self.ua_w_per_k;
        if t_ss <= target {
            return None;
        }
        let tau = self.tau_hours();
        Some(-tau * ((t_ss - target) / (t_ss - t_in)).ln())
    }
}

/// Least-squares identification of UA and C from observed series
/// (hours, t_in, t_out, heat watts). Port of identify.py `fit_ua_c`.
/// Returns (model, R²) or None if the data cannot identify the house yet.
pub fn fit_ua_c(
    hours: &[f64],
    t_in: &[f64],
    t_out: &[f64],
    q_w: &[f64],
) -> Option<(ThermalModel, f64)> {
    let n = hours.len();
    if n < 8 || t_in.len() != n || t_out.len() != n || q_w.len() != n {
        return None;
    }
    // y = dT, x1 = Q·dt, x2 = −(T_in−T_out)·dt ; fit y = a·x1 + b·x2
    let (mut s11, mut s12, mut s22, mut s1y, mut s2y) = (0.0, 0.0, 0.0, 0.0, 0.0);
    let mut rows = Vec::with_capacity(n - 1);
    for i in 0..n - 1 {
        let dt_s = (hours[i + 1] - hours[i]) * 3600.0;
        if dt_s <= 0.0 {
            continue;
        }
        let y = t_in[i + 1] - t_in[i];
        let x1 = q_w[i] * dt_s;
        let x2 = -(t_in[i] - t_out[i]) * dt_s;
        rows.push((x1, x2, y));
        s11 += x1 * x1;
        s12 += x1 * x2;
        s22 += x2 * x2;
        s1y += x1 * y;
        s2y += x2 * y;
    }
    let det = s11 * s22 - s12 * s12;
    if det.abs() < 1e-12 {
        return None;
    }
    let a = (s1y * s22 - s2y * s12) / det; // 1/C
    let b = (s11 * s2y - s12 * s1y) / det; // UA/C
    if a <= 0.0 || b <= 0.0 {
        return None;
    }
    let c = 1.0 / a;
    let ua = b / a;
    let mean_y = rows.iter().map(|r| r.2).sum::<f64>() / rows.len() as f64;
    let ss_res: f64 = rows
        .iter()
        .map(|r| (r.2 - (a * r.0 + b * r.1)).powi(2))
        .sum();
    let ss_tot: f64 = rows.iter().map(|r| (r.2 - mean_y).powi(2)).sum();
    let r2 = if ss_tot > 0.0 {
        1.0 - ss_res / ss_tot
    } else {
        0.0
    };
    Some((
        ThermalModel {
            ua_w_per_k: ua,
            c_j_per_k: c,
        },
        r2,
    ))
}

