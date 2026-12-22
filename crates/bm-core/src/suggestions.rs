use crate::*;

// ------------------------------------------------- supervisor suggestions (12)
//
// Slice 12: the "Later: LLM supervisor suggestions (bounded, logged)"
// item, implemented honestly without any external LLM, vendor, account
// or credential. There is no model call, no network and no control
// path in this slice: a deterministic rule engine in bm-core decides
// which suggestions are eligible and what bounds they must stay inside,
// from evidence the earlier slices already produce (advisory outlook,
// alert decisions, learning status, tariff bands, assumed room split,
// slice-11 per-room fit). A future LLM may only ever rephrase a
// suggestion this engine has already decided and bounded — it cannot
// invent one, widen its bounds, or act on it. Nothing here switches
// heating, changes a setting, or diagnoses a heating failure (that
// prompt-to-check stays with the slice-7a/8a alerts, and a firing
// cold/frost alert suppresses the duplicate heat-start suggestion).
//
// Every suggestion carries its reason/evidence, the model uncertainty
// label, a validity window (valid-from / expires, epoch hours supplied
// by the shell — core stays pure), any suggested setpoint clamped to
// the controller's 12–22 °C bounds, and the explicit boundary wording
// in `SUGGESTION_BOUNDARY`. Anti-nag follows the slice-7a pattern:
// quiet hours (the alert settings) hold non-urgent suggestions without
// recording them, a frost-risk room breaks through, and a suggestion
// already recorded in the append-only log within its repeat interval
// comes back as `AlreadySuggested`. Previewing (dashboard, plain
// `--suggestions`) never records; only an explicit record appends to
// the log, so looking never consumes anti-nag state. At most
// `MAX_SUGGESTIONS` are returned, highest priority first.

/// The boundary stated on every suggestion, verbatim, so no shell can
/// present one as an action.
pub const SUGGESTION_BOUNDARY: &str =
    "Suggestion only — nothing is switched, and no setting has been changed.";

/// Bounded set: never more than this many suggestions at once.
pub const MAX_SUGGESTIONS: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuggestionKind {
    /// Start heat earlier (comfort) or later (saving) than the timer.
    HeatStartTiming,
    /// A room predicted cold / at frost risk on the assumed split.
    ColdRoom,
    /// Use a cheap tariff window for pre-heating.
    TariffWindow,
    /// Meter data missing or learning not yet fitted.
    LearningDataGap,
    /// Per-room series missing, or too thin to fit a correction.
    RoomSeriesGap,
    /// A fitted equivalent-gain correction worth typing in (or, at the
    /// bound, worth checking the assumptions instead).
    EquivalentGainCorrection,
    /// A fitted joint radiator/house-share split worth typing in
    /// (slice 13); supersedes the equivalent-gain suggestion, which
    /// cannot say which assumption was wrong.
    RoomShareCorrection,
}

impl SuggestionKind {
    pub fn key(self) -> &'static str {
        match self {
            SuggestionKind::HeatStartTiming => "heat_start_timing",
            SuggestionKind::ColdRoom => "cold_room",
            SuggestionKind::TariffWindow => "tariff_window",
            SuggestionKind::LearningDataGap => "learning_data_gap",
            SuggestionKind::RoomSeriesGap => "room_series_gap",
            SuggestionKind::EquivalentGainCorrection => "equivalent_gain_correction",
            SuggestionKind::RoomShareCorrection => "room_share_correction",
        }
    }
    /// Anti-nag repeat interval per kind: daily-ish for weather-driven
    /// suggestions, weekly/fortnightly for data/tariff ones so they
    /// cannot nag.
    pub fn repeat_after_hours(self) -> f64 {
        match self {
            SuggestionKind::HeatStartTiming => 20.0,
            SuggestionKind::ColdRoom => 24.0,
            SuggestionKind::TariffWindow => 7.0 * 24.0,
            SuggestionKind::LearningDataGap => 7.0 * 24.0,
            SuggestionKind::RoomSeriesGap => 14.0 * 24.0,
            SuggestionKind::EquivalentGainCorrection => 14.0 * 24.0,
            SuggestionKind::RoomShareCorrection => 14.0 * 24.0,
        }
    }
    pub(crate) fn priority(self) -> usize {
        match self {
            SuggestionKind::ColdRoom => 0,
            SuggestionKind::HeatStartTiming => 1,
            SuggestionKind::RoomShareCorrection => 2,
            SuggestionKind::EquivalentGainCorrection => 3,
            SuggestionKind::TariffWindow => 4,
            SuggestionKind::LearningDataGap => 5,
            SuggestionKind::RoomSeriesGap => 6,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuggestionDelivery {
    /// Show now; recording it (explicit `--record`) starts anti-nag.
    ShowNow,
    /// Real, but quiet hours hold it; not recorded, so it can still
    /// show after quiet hours if it is still valid.
    HeldQuietHours,
    /// The same suggestion was recorded within its repeat interval.
    AlreadySuggested,
}

/// One decided suggestion. Title/body are the exact plain-English
/// wording every shell shows; `evidence` is the numbers it was decided
/// on, kept separate so the log can record what was shown and why.
#[derive(Debug, Clone, PartialEq)]
pub struct Suggestion {
    /// Deterministic id: kind key + discriminator (date/room/topic),
    /// so the same suggestion tomorrow is a new id only when the
    /// evidence it is about has actually moved on.
    pub id: String,
    pub kind: SuggestionKind,
    pub delivery: SuggestionDelivery,
    /// Frost-risk rooms and heat-start timing break quiet hours:
    /// holding a heat-start suggestion until quiet hours end would
    /// make it stale before it could ever show. Everything else can
    /// wait until morning, as non-urgent alerts do (7a); a merely
    /// cold room is held.
    pub breaks_quiet_hours: bool,
    pub title: String,
    pub body: String,
    pub evidence: String,
    pub uncertainty_label: String,
    pub valid_from_epoch_hours: f64,
    pub expires_epoch_hours: f64,
    /// Any temperature the suggestion mentions, already clamped to the
    /// controller's 12–22 °C bounds. None when it suggests no setpoint.
    pub suggested_setpoint_c: Option<f64>,
}

impl Suggestion {
    /// The full wording a shell shows, boundary included.
    pub fn full_text(&self) -> String {
        format!(
            "{} — {} Evidence: {} Uncertainty: {}. {}",
            self.title, self.body, self.evidence, self.uncertainty_label, SUGGESTION_BOUNDARY
        )
    }
    pub fn is_expired(&self, now_epoch_hours: f64) -> bool {
        now_epoch_hours > self.expires_epoch_hours
    }
}

/// Whole-house learning status, reduced to what the rules may use.
#[derive(Debug, Clone, PartialEq)]
pub enum SuggestionLearning {
    /// No meter data fitted yet: prior-only model.
    PriorOnly,
    /// Fitted, but not yet earned "fitted" (span/interval/coverage).
    Preliminary {
        span_days: f64,
    },
    Fitted {
        span_days: f64,
    },
}

/// One forecast day reduced to the heat-start evidence.
#[derive(Debug, Clone, PartialEq)]
pub struct SuggestionDay {
    pub date: String,
    pub morning_start: Option<String>,
    pub evening_start: Option<String>,
    pub dumb_indoor_at_wake_c: f64,
    pub dumb_indoor_at_home_c: f64,
    pub outside_min_c: f64,
}

/// One room's predicted cold evidence, from the assumed split run.
#[derive(Debug, Clone, PartialEq)]
pub struct ColdRoomEvidence {
    pub name: String,
    pub min_c: f64,
    pub frost_risk: bool,
    pub hours_at_or_below_frost_c: f64,
    pub setpoint_c: Option<f64>,
}

/// One fitted equivalent-gain correction (slice 11), with the room's
/// currently assumed gain so the suggestion can name the typed value.
#[derive(Debug, Clone, PartialEq)]
pub struct RoomCorrectionEvidence {
    pub room: String,
    pub correction_w: f64,
    pub interval_w: (f64, f64),
    pub at_bound: bool,
    pub current_gain_w: f64,
}

/// Everything the engine is allowed to look at. Built by
/// `suggestion_inputs_from` from the existing advisory/alerts/learning/
/// tariff/rooms evidence, or directly in tests. No field can switch
/// anything: this is evidence in, wording out.
#[derive(Debug, Clone, PartialEq)]
pub struct SuggestionInputs {
    pub now_epoch_hours: f64,
    /// Local clock hour (Europe/London) for quiet hours.
    pub now_hour_of_day: f64,
    pub comfort_c: f64,
    pub pet_home_alone: bool,
    pub tariff: Tariff,
    /// Quiet-hours settings (reused from alerts, slice 7a).
    pub quiet: AlertSettings,
    pub uncertainty_pct: f64,
    pub uncertainty_label: String,
    pub learning: SuggestionLearning,
    /// Next days' advisory evidence (the engine looks at two).
    pub days: Vec<SuggestionDay>,
    /// Alert kinds currently firing; a cold/dog/frost alert suppresses
    /// the duplicate heat-start suggestion (the alert already says it).
    pub firing_alerts: Vec<AlertKind>,
    pub cold_rooms: Vec<ColdRoomEvidence>,
    pub frost_threshold_c: f64,
    pub room_corrections: Vec<RoomCorrectionEvidence>,
    /// A fitted joint radiator/house-share split (slice 13), when the
    /// identifiability gates passed. When present it supersedes the
    /// equivalent-gain corrections: typing gains alone would paper
    /// over a share error the joint fit has separated out.
    pub room_share_fit: Option<RoomShareFitReport>,
    /// A fitted internal-wall coupling set (slice 14), when its
    /// stricter gates passed. Named in the same suggestion as the
    /// split, because they were fitted together.
    pub room_coupling_fit: Option<RoomCouplingFitReport>,
    /// A per-room export was supplied and assessed (slice 11).
    pub room_series_present: bool,
    /// First "not enough data" reason when a series exists but no
    /// correction could be fitted.
    pub room_series_unfitted_reason: Option<String>,
}

/// Build suggestion inputs from the evidence earlier slices produce.
/// The whole-house model remains the default for advice and alerts;
/// room evidence is the assumed split and is labelled as such in the
/// wording. `room_report` is the slice-11 assessment when a per-room
/// export sits next to the settings, else None.
pub fn suggestion_inputs_from(
    profile: &HouseProfile,
    outlook: &AdvisoryOutlook,
    learned: Option<&LearnedModel>,
    firing_alerts: &[AlertKind],
    room_summaries: &[RoomSummary],
    room_report: Option<&RoomSeriesReport>,
    now_epoch_hours: f64,
) -> SuggestionInputs {
    let learning = match learned {
        None => SuggestionLearning::PriorOnly,
        Some(l) if l.status == "fitted" => SuggestionLearning::Fitted {
            span_days: l.span_days,
        },
        Some(l) => SuggestionLearning::Preliminary {
            span_days: l.span_days,
        },
    };
    let room_corrections = room_report
        .map(|report| {
            report
                .rooms
                .iter()
                .filter_map(|r| {
                    let correction_w = r.correction_w?;
                    let interval_w = r.correction_interval_w?;
                    let matched = r.matched_room.as_deref().unwrap_or(&r.room);
                    let current_gain_w = profile
                        .rooms
                        .iter()
                        .find(|share| share.name == matched)
                        .map(|share| share.internal_gain_w)
                        .unwrap_or(0.0);
                    Some(RoomCorrectionEvidence {
                        room: matched.to_string(),
                        correction_w,
                        interval_w,
                        at_bound: r.correction_at_bound,
                        current_gain_w,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let room_series_unfitted_reason = room_report.and_then(|report| {
        if report.rooms.iter().any(|r| r.correction_w.is_some()) {
            None
        } else {
            report.rooms.iter().find_map(|r| r.reasons.first().cloned())
        }
    });
    SuggestionInputs {
        now_epoch_hours,
        now_hour_of_day: uk_local_hour_of_day(now_epoch_hours),
        comfort_c: profile.comfort_c,
        pet_home_alone: profile.pet_home_alone,
        tariff: profile.tariff.clone(),
        quiet: profile.alerts.clone(),
        uncertainty_pct: outlook.uncertainty_pct,
        uncertainty_label: outlook.uncertainty_label.clone(),
        learning,
        days: outlook
            .days
            .iter()
            .map(|d| SuggestionDay {
                date: d.date.clone(),
                morning_start: d.morning_start.clone(),
                evening_start: d.evening_start.clone(),
                dumb_indoor_at_wake_c: d.dumb_indoor_at_wake_c,
                dumb_indoor_at_home_c: d.dumb_indoor_at_home_c,
                outside_min_c: d.outside_min_c,
            })
            .collect(),
        firing_alerts: firing_alerts.to_vec(),
        cold_rooms: room_summaries
            .iter()
            .map(|s| ColdRoomEvidence {
                name: s.name.clone(),
                min_c: s.min_c,
                frost_risk: s.frost_risk,
                hours_at_or_below_frost_c: s.hours_at_or_below_frost_c,
                setpoint_c: profile
                    .rooms
                    .iter()
                    .find(|share| share.name == s.name)
                    .and_then(|share| share.setpoint_c),
            })
            .collect(),
        frost_threshold_c: profile.alerts.frost_threshold_c,
        room_corrections,
        room_share_fit: room_report
            .map(|report| report.share_fit.clone())
            .filter(|fit| fit.is_fitted()),
        room_coupling_fit: room_report
            .map(|report| report.coupling_fit.clone())
            .filter(|fit| fit.is_fitted()),
        room_series_present: room_report.is_some(),
        room_series_unfitted_reason,
    }
}

pub(crate) fn suggestion_slug(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    out.trim_matches('-').to_string()
}

pub(crate) fn parse_hh_mm(text: &str) -> Option<f64> {
    let (h, m) = text.split_once(':')?;
    let h: f64 = h.trim().parse().ok()?;
    let m: f64 = m.trim().parse().ok()?;
    if (0.0..24.0).contains(&h) && (0.0..60.0).contains(&m) {
        Some(h + m / 60.0)
    } else {
        None
    }
}

/// The decision engine. Pure: same inputs + log in, same suggestions
/// and log entries out. Returns the bounded suggestions (priority
/// order) and the entries the caller should append to the log *only*
/// when it explicitly records — preview callers drop them, so viewing
/// never consumes anti-nag state. Held/already-suggested entries are
/// never in the append list.
pub fn evaluate_suggestions(
    inputs: &SuggestionInputs,
    log: &SuggestionLog,
) -> (Vec<Suggestion>, Vec<SuggestionLogEntry>) {
    let now = inputs.now_epoch_hours;
    let comfort = inputs.comfort_c.clamp(MIN_SETPOINT_C, MAX_SETPOINT_C);
    let mut candidates: Vec<Suggestion> = Vec::new();
    let mut push = |kind: SuggestionKind,
                    discriminator: &str,
                    title: String,
                    body: String,
                    evidence: String,
                    valid_hours: f64,
                    suggested_setpoint_c: Option<f64>,
                    breaks_quiet_hours: bool| {
        candidates.push(Suggestion {
            id: format!("{}:{}", kind.key(), suggestion_slug(discriminator)),
            kind,
            delivery: SuggestionDelivery::ShowNow, // decided below
            breaks_quiet_hours,
            title,
            body,
            evidence,
            uncertainty_label: inputs.uncertainty_label.clone(),
            valid_from_epoch_hours: now,
            expires_epoch_hours: now + valid_hours,
            suggested_setpoint_c: suggested_setpoint_c
                .map(|c| c.clamp(MIN_SETPOINT_C, MAX_SETPOINT_C)),
        });
    };

    // Cold room / frost prompt: coldest room only, on the assumed
    // split. Fires at/below the frost threshold (urgent), or below the
    // 12 °C controller floor — never suggests a temperature outside
    // the 12–22 °C bounds, and never claims a heating fault.
    if let Some(room) = inputs
        .cold_rooms
        .iter()
        .filter(|r| r.min_c.is_finite())
        .min_by(|a, b| a.min_c.total_cmp(&b.min_c))
    {
        if room.frost_risk || room.min_c <= inputs.frost_threshold_c {
            push(
                SuggestionKind::ColdRoom,
                &room.name,
                format!("{} predicted at frost risk", room.name),
                format!(
                    "Check the {} radiator is on and the door is not shut against the heat, and keep the house at or above the {:.0} °C frost-protection floor (suggestions stay inside the {:.0}–{:.0} °C controller bounds). This is a prompt to check the room, not a claim about the boiler.",
                    room.name, MIN_SETPOINT_C, MIN_SETPOINT_C, MAX_SETPOINT_C
                ),
                format!(
                    "assumed room split predicts {} down to {:.1} °C, at/below your {:.0} °C frost-risk level for {:.0} h in the forecast week; room shares are assumed, not measured",
                    room.name, room.min_c, inputs.frost_threshold_c,
                    room.hours_at_or_below_frost_c
                ),
                48.0,
                Some(MIN_SETPOINT_C),
                true,
            );
        } else if room.min_c < MIN_SETPOINT_C {
            push(
                SuggestionKind::ColdRoom,
                &room.name,
                format!("{} predicted cold", room.name),
                format!(
                    "Consider warming the {} toward {:.0} °C — open its radiator valve, or leave its door open to the heated rooms — rather than raising the whole house. Suggestions stay inside the {:.0}–{:.0} °C controller bounds.",
                    room.name, MIN_SETPOINT_C, MIN_SETPOINT_C, MAX_SETPOINT_C
                ),
                format!(
                    "assumed room split predicts {} down to {:.1} °C in the forecast week{}; room shares are assumed, not measured",
                    room.name,
                    room.min_c,
                    room.setpoint_c
                        .map(|sp| format!(" (its reporting setpoint is {sp:.1} °C)"))
                        .unwrap_or_default()
                ),
                48.0,
                Some(MIN_SETPOINT_C),
                false,
            );
        }
    }

    // Heat-start timing: next two days, first checkpoint where the
    // advised start differs from the dumb timer by at least 30 minutes
    // and it matters — earlier when the timer leaves the house more
    // than 1 °C below comfort at wake/home time, later when the house
    // is already warm enough and the timer is heating needlessly.
    // Suppressed when a cold/dog/frost alert is already firing: the
    // alert says the same thing, louder.
    let alert_suppresses = inputs.firing_alerts.iter().any(|k| {
        matches!(
            k,
            AlertKind::HouseCold | AlertKind::DogHomeCold | AlertKind::FrostRisk
        )
    });
    if !alert_suppresses {
        'days: for (day_idx, day) in inputs.days.iter().take(2).enumerate() {
            // (advised start, timer start, checkpoint hour, label, dumb temp)
            let checkpoints = [
                (
                    &day.morning_start,
                    6.0,
                    7.0,
                    "07:00 wake time",
                    day.dumb_indoor_at_wake_c,
                ),
                (
                    &day.evening_start,
                    15.5,
                    16.0,
                    "16:00 home time",
                    day.dumb_indoor_at_home_c,
                ),
            ];
            for (start, timer_start, checkpoint, label, dumb_c) in checkpoints {
                let Some(start_text) = start else { continue };
                let Some(start_hour) = parse_hh_mm(start_text) else {
                    continue;
                };
                // Today's checkpoint already passed: stale, skip it.
                if day_idx == 0 && inputs.now_hour_of_day >= checkpoint {
                    continue;
                }
                if !dumb_c.is_finite() {
                    continue;
                }
                let earlier = start_hour <= timer_start - 0.5 && dumb_c < comfort - 1.0;
                let later = start_hour >= timer_start + 0.5 && dumb_c >= comfort - 0.5;
                if !earlier && !later {
                    continue;
                }
                let timer_text = format!(
                    "{:02}:{:02}",
                    timer_start as u32,
                    ((timer_start % 1.0) * 60.0).round() as u32
                );
                let (title, body) = if earlier {
                    (
                        format!("Start heat at {start_text} on {}", day.date),
                        format!(
                            "Starting heat at {start_text} instead of the timer's {timer_text} is advised to reach about {comfort:.1} °C by {label}{}.",
                            if inputs.pet_home_alone {
                                " (pet home alone in the day)"
                            } else {
                                ""
                            }
                        ),
                    )
                } else {
                    (
                        format!("Heat can start later, {start_text} on {}", day.date),
                        format!(
                            "The house is predicted warm enough that starting heat at {start_text} instead of the timer's {timer_text} should still reach about {comfort:.1} °C by {label}, and use less fuel."
                        ),
                    )
                };
                push(
                    SuggestionKind::HeatStartTiming,
                    &format!("{}-{label}", day.date),
                    title,
                    body,
                    format!(
                        "on the current timer the house is predicted at {dumb_c:.1} °C at {label} on {} (outside down to {:.0} °C); advised start {start_text}",
                        day.date, day.outside_min_c
                    ),
                    48.0,
                    Some(comfort),
                    true, // time-critical: holding it would make it stale
                );
                break 'days;
            }
        }
    }

    // Joint share split worth typing in (slice 13): only when the
    // identifiability gates passed (the builder only carries a
    // fitted report) and the change is material — a share moving at
    // least 3 percentage points, gains at least 75 W, or (slice 14)
    // a coupling moving at least 15 W/K. One suggestion naming every
    // room's typed values, because shares only mean anything
    // together (they sum to 100%) and coupling was fitted with them.
    // It supersedes the equivalent-gain suggestions below.
    let share_fit_fitted = inputs
        .room_share_fit
        .as_ref()
        .and_then(|fit| fit.fitted.as_ref());
    if let (Some(fit), Some(rooms)) = (&inputs.room_share_fit, share_fit_fitted) {
        let coupling_pairs = inputs
            .room_coupling_fit
            .as_ref()
            .and_then(|fit| fit.fitted.as_ref());
        let material_coupling = coupling_pairs.is_some_and(|pairs| {
            pairs
                .iter()
                .any(|p| (p.conductance_w_per_k - p.assumed_w_per_k).abs() >= 15.0)
        });
        let material = material_coupling
            || rooms.iter().any(|r| {
                (r.house_share - r.assumed_house_share).abs() >= 0.03
                    || (r.radiator_share - r.assumed_radiator_share).abs() >= 0.03
                    || (r.gain_w - r.assumed_gain_w).abs() >= 75.0
            });
        if material {
            let typed: Vec<String> = rooms
                .iter()
                .map(|r| {
                    format!(
                        "{} house {:.0}%, radiator {:.0}%, gains {:.0} W{}",
                        r.name,
                        r.house_share * 100.0,
                        r.radiator_share * 100.0,
                        (r.gain_w / 10.0).round() * 10.0,
                        if (0.0..=2000.0).contains(&r.gain_w) {
                            ""
                        } else {
                            " (gains outside 0–2000 W cannot be typed in — check that sensor instead)"
                        }
                    )
                })
                .collect();
            let coupling_typed = if material_coupling {
                format!(
                    " And type the internal-wall coupling fitted with it: {}.",
                    coupling_pairs
                        .map(|pairs| {
                            pairs
                                .iter()
                                .map(|p| {
                                    format!(
                                        "{}–{} {:.0} W/K",
                                        p.a_name,
                                        p.b_name,
                                        (p.conductance_w_per_k / 5.0).round() * 5.0
                                    )
                                })
                                .collect::<Vec<_>>()
                                .join("; ")
                        })
                        .unwrap_or_default()
                )
            } else {
                String::new()
            };
            push(
                SuggestionKind::RoomShareCorrection,
                "room-split",
                if material_coupling {
                    "Measured rooms suggest a different room split and coupling".to_string()
                } else {
                    "Measured rooms suggest a different room split".to_string()
                },
                format!(
                    "If it looks plausible, type this split into the dashboard rooms card: {}.{} Percentages are rescaled to 100% there, so small rounding is fine. It is suggested, never applied for you; re-check with --check-rooms afterwards.",
                    typed.join("; "),
                    coupling_typed
                ),
                format!(
                    "joint radiator/house-share/gain{} fit over {} compared half-hours, simulated RMSE {:.2} °C vs {:.2} °C on the assumed split; intervals and identifiability gates are in --check-rooms{}",
                    if material_coupling { "/coupling" } else { "" },
                    fit.compared_points,
                    fit.residual_rmse_c.unwrap_or(f64::NAN),
                    fit.assumed_rmse_c.unwrap_or(f64::NAN),
                    if material_coupling {
                        ""
                    } else {
                        ", coupling stayed assumed"
                    }
                ),
                14.0 * 24.0,
                None,
                false,
            );
        }
    }

    // Equivalent-gain corrections worth typing in: only a fitted
    // correction that is material (≥75 W), whose approximate interval
    // excludes zero, and whose typed total stays in the dashboard's
    // 0–2000 W assumption range. At the ±500 W bound the suggestion
    // is to check the assumptions instead — a bigger assumption is
    // likely wrong. Never applied automatically. Suppressed when a
    // joint share fit was earned: it has separated what the
    // equivalent gain could only lump together.
    for corr in if share_fit_fitted.is_some() {
        &[][..]
    } else {
        &inputs.room_corrections[..]
    } {
        if !corr.correction_w.is_finite() || corr.correction_w.abs() < 75.0 {
            continue;
        }
        let (lo, hi) = corr.interval_w;
        if !(lo.is_finite() && hi.is_finite()) || (lo <= 0.0 && hi >= 0.0) {
            continue; // interval includes zero: not earned
        }
        if corr.at_bound {
            push(
                SuggestionKind::EquivalentGainCorrection,
                &corr.room,
                format!("Check the {} room assumptions", corr.room),
                format!(
                    "The fitted correction for {} hit the ±{:.0} W bound, so typing it in would paper over a bigger wrong assumption — check its radiator/house share and sensor position first, then re-check with --check-rooms.",
                    corr.room, MAX_ROOM_GAIN_CORRECTION_W
                ),
                format!(
                    "equivalent gain correction {:+.0} W (approx. interval {:+.0} to {:+.0} W) from the measured per-room series; equivalent means it also absorbs sensor offset or share error",
                    corr.correction_w, lo, hi
                ),
                14.0 * 24.0,
                None,
                false,
            );
            continue;
        }
        let typed = ((corr.current_gain_w + corr.correction_w) / 10.0).round() * 10.0;
        if !(0.0..=2000.0).contains(&typed) {
            continue; // cannot be typed in; points elsewhere
        }
        push(
            SuggestionKind::EquivalentGainCorrection,
            &corr.room,
            format!("{} gains look {:+.0} W out", corr.room, corr.correction_w),
            format!(
                "If it looks plausible, type {:.0} W (currently {:.0} W) into the {} internal gains on the dashboard rooms card. It is suggested, never applied for you.",
                typed, corr.current_gain_w, corr.room
            ),
            format!(
                "equivalent gain correction {:+.0} W (approx. interval {:+.0} to {:+.0} W) fitted from the measured per-room series; equivalent means it also absorbs sensor offset or radiator/heat-loss-share error",
                corr.correction_w, lo, hi
            ),
            14.0 * 24.0,
            None,
            false,
        );
    }

    // Tariff window: only a real time-of-use spread (cheapest at most
    // 70% of dearest and at least 3p/kWh apart) earns a suggestion;
    // a flat tariff suggests nothing.
    if inputs.tariff.is_time_of_use() {
        let cheapest = inputs
            .tariff
            .bands
            .iter()
            .map(|b| b.p_per_kwh)
            .fold(f64::INFINITY, f64::min);
        let dearest = inputs
            .tariff
            .bands
            .iter()
            .map(|b| b.p_per_kwh)
            .fold(f64::NEG_INFINITY, f64::max);
        if dearest - cheapest >= 3.0 && cheapest <= 0.7 * dearest {
            let windows: Vec<String> = inputs
                .tariff
                .bands
                .iter()
                .filter(|b| (b.p_per_kwh - cheapest).abs() < 1e-9)
                .map(|b| {
                    format!(
                        "{}–{}",
                        Tariff::fmt_hour(b.start_hour),
                        Tariff::fmt_hour(b.end_hour)
                    )
                })
                .collect();
            push(
                SuggestionKind::TariffWindow,
                "cheap-window",
                format!("Cheap-rate window {}", windows.join(", ")),
                format!(
                    "Pre-heating toward {comfort:.1} °C in the cheap window ({cheapest:.2}p/kWh vs {dearest:.2}p/kWh) and letting the house coast through the dearer hours is usually cheaper than heating on demand — the 7-day advisory prices each step at the band in force, so compare its effective p/kWh before changing timers."
                ),
                format!("tariff in use: {}", inputs.tariff.describe()),
                7.0 * 24.0,
                Some(comfort),
                false,
            );
        }
    }

    // Learning-data gaps: what would earn a narrower uncertainty.
    match &inputs.learning {
        SuggestionLearning::PriorOnly => push(
            SuggestionKind::LearningDataGap,
            "meter-data",
            "Import meter data so the house can learn itself".to_string(),
            "Predictions are still on the first estimate from setup. Import half-hourly smart-meter data (--import-csv, or connect Bright) and 1–2 weeks of it fits the house's real heat loss; a room-temperature log is what then earns \"fitted\".".to_string(),
            "no fitted whole-house model yet (prior only)".to_string(),
            14.0 * 24.0,
            None,
            false,
        ),
        SuggestionLearning::Preliminary { span_days } => push(
            SuggestionKind::LearningDataGap,
            "earn-fitted",
            "Keep feeding the learning loop".to_string(),
            format!(
                "The house model is preliminary after {span_days:.0} days of meter data. More days (14+ with cold weather) and a room-temperature log merged with --import-csv are what earn \"fitted\" and a narrower uncertainty."
            ),
            format!("learning status preliminary, {span_days:.0} days of meter data fitted"),
            14.0 * 24.0,
            None,
            false,
        ),
        SuggestionLearning::Fitted { .. } => {}
    }
    if !inputs.room_series_present {
        push(
            SuggestionKind::RoomSeriesGap,
            "no-series",
            "Room temperatures would check the room split".to_string(),
            "The room split is still an assumption. Save a per-room sensor export as buildingmanager-rooms-temp.csv next to the settings (or run --check-rooms on one) and the assumed split gets checked against measured rooms.".to_string(),
            "no per-room temperature series supplied".to_string(),
            14.0 * 24.0,
            None,
            false,
        );
    } else if let Some(reason) = &inputs.room_series_unfitted_reason {
        push(
            SuggestionKind::RoomSeriesGap,
            "series-too-thin",
            "Per-room series too thin to fit yet".to_string(),
            format!(
                "A per-room series was supplied but no correction could be fitted yet ({reason}). A longer export with outside/heating context is what earns one — gaps are never interpolated."
            ),
            format!("slice-11 fit gate not met: {reason}"),
            14.0 * 24.0,
            None,
            false,
        );
    }

    // Bounded, priority order, one per id (first wins).
    candidates.sort_by_key(|s| s.kind.priority());
    let mut seen: Vec<String> = Vec::new();
    candidates.retain(|s| {
        if seen.contains(&s.id) {
            false
        } else {
            seen.push(s.id.clone());
            true
        }
    });
    candidates.truncate(MAX_SUGGESTIONS);

    // Anti-nag + quiet hours decide delivery, mirroring 7a: already
    // recorded within the repeat interval, else held in quiet hours
    // (non-urgent only, and not recorded), else show now.
    let in_quiet = inputs.quiet.in_quiet_hours(inputs.now_hour_of_day);
    let mut entries = Vec::new();
    for s in &mut candidates {
        let repeat_due = log
            .last_shown_epoch_hours(&s.id)
            .map(|t| now - t >= s.kind.repeat_after_hours())
            .unwrap_or(true);
        s.delivery = if !repeat_due {
            SuggestionDelivery::AlreadySuggested
        } else if in_quiet && !s.breaks_quiet_hours {
            SuggestionDelivery::HeldQuietHours
        } else {
            SuggestionDelivery::ShowNow
        };
        if s.delivery == SuggestionDelivery::ShowNow {
            entries.push(SuggestionLogEntry {
                id: s.id.clone(),
                kind_key: s.kind.key().to_string(),
                shown_epoch_hours: now,
                expires_epoch_hours: s.expires_epoch_hours,
                title: s.title.clone(),
                evidence: s.evidence.clone(),
            });
        }
    }
    (candidates, entries)
}

/// One append-only log record: what was shown, when, on what evidence.
#[derive(Debug, Clone, PartialEq)]
pub struct SuggestionLogEntry {
    pub id: String,
    pub kind_key: String,
    pub shown_epoch_hours: f64,
    pub expires_epoch_hours: f64,
    pub title: String,
    pub evidence: String,
}

impl SuggestionLogEntry {
    pub fn is_expired(&self, now_epoch_hours: f64) -> bool {
        now_epoch_hours > self.expires_epoch_hours
    }
    pub(crate) fn to_line(&self) -> String {
        let esc = |text: &str| {
            text.replace('\\', "\\\\")
                .replace('\t', "\\t")
                .replace('\n', "\\n")
                .replace('\r', "\\r")
        };
        format!(
            "{}\t{}\t{:.3}\t{:.3}\t{}\t{}",
            esc(&self.id),
            esc(&self.kind_key),
            self.shown_epoch_hours,
            self.expires_epoch_hours,
            esc(&self.title),
            esc(&self.evidence)
        )
    }
    pub(crate) fn from_line(line: &str) -> Option<SuggestionLogEntry> {
        let unesc = |text: &str| -> String {
            let mut out = String::new();
            let mut chars = text.chars();
            while let Some(c) = chars.next() {
                if c == '\\' {
                    match chars.next() {
                        Some('t') => out.push('\t'),
                        Some('n') => out.push('\n'),
                        Some('r') => out.push('\r'),
                        Some('\\') => out.push('\\'),
                        Some(other) => {
                            out.push('\\');
                            out.push(other);
                        }
                        None => out.push('\\'),
                    }
                } else {
                    out.push(c);
                }
            }
            out
        };
        let fields: Vec<&str> = line.split('\t').collect();
        if fields.len() != 6 {
            return None;
        }
        let shown: f64 = fields[2].parse().ok()?;
        let expires: f64 = fields[3].parse().ok()?;
        if !shown.is_finite() || !expires.is_finite() || fields[0].is_empty() {
            return None;
        }
        Some(SuggestionLogEntry {
            id: unesc(fields[0]),
            kind_key: unesc(fields[1]),
            shown_epoch_hours: shown,
            expires_epoch_hours: expires,
            title: unesc(fields[4]),
            evidence: unesc(fields[5]),
        })
    }
}

/// Header written when the shell creates the log file.
pub fn suggestion_log_header() -> &'static str {
    "# BuildingManager suggestion log — append-only record of supervisor\n\
     # suggestions shown (slice 12): id, kind, shown/expires epoch hours,\n\
     # title, evidence. Suggestion only — nothing was switched. Delete\n\
     # this file to reset anti-nag; a corrupt line is skipped, never fatal.\n"
}

/// Lines to append for recorded entries (no header; the shell adds it
/// when creating the file).
pub fn format_suggestion_log_entries(entries: &[SuggestionLogEntry]) -> String {
    entries
        .iter()
        .map(|e| format!("{}\n", e.to_line()))
        .collect()
}

/// The parsed append-only log. Corrupt/missing content never blocks
/// the profile: unparseable lines are counted in `skipped_lines` and
/// ignored (worst case a suggestion repeats once).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SuggestionLog {
    pub entries: Vec<SuggestionLogEntry>,
    pub skipped_lines: usize,
}

impl SuggestionLog {
    pub fn from_text(text: &str) -> SuggestionLog {
        let mut log = SuggestionLog::default();
        for line in text.lines() {
            let line = line.trim_end_matches('\r');
            if line.trim().is_empty() || line.starts_with('#') {
                continue;
            }
            match SuggestionLogEntry::from_line(line) {
                Some(entry) => log.entries.push(entry),
                None => log.skipped_lines += 1,
            }
        }
        log
    }
    pub fn last_shown_epoch_hours(&self, id: &str) -> Option<f64> {
        self.entries
            .iter()
            .filter(|e| e.id == id)
            .map(|e| e.shown_epoch_hours)
            .fold(None, |acc: Option<f64>, t| {
                Some(acc.map_or(t, |a| a.max(t)))
            })
    }
    /// Most recent entries first, for `--suggestions --log` / dashboard.
    pub fn recent(&self, count: usize) -> Vec<&SuggestionLogEntry> {
        self.entries.iter().rev().take(count).collect()
    }
}

