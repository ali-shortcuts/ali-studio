//! Context Signal system — OpenTake's core innovation, re-expressed.
//!
//! Instead of the agent parsing skill documents, the software pushes editing
//! guidance *to* the agent: every MCP tool response carries a
//! `context_signal` with auto genre detection, track role annotation, and
//! real-time rule checking. Knowledge source in OpenTake: ClipSkills, a
//! 12-volume professional editing knowledge base (MIT-licensed).
//!
//! This module is an original re-expression of that *shape*: the genre
//! classifier works from caller-supplied measurements only (never guessed),
//! track roles are assigned by the caller (never inferred from a filename),
//! and rule checks are computed from measured values (unmeasured rules
//! report `NotMeasured`, never a fake pass).

use crate::driver_common::DriverError;
use crate::rust_form::{Result, TimeRangeMs};

/// Video genre, as detected by OpenTake's auto genre detection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Genre {
    TalkingHead,
    Vlog,
    Montage,
    Interview,
    ShortDrama,
    LongForm,
}

impl Genre {
    pub fn as_str(&self) -> &'static str {
        match self {
            Genre::TalkingHead => "talking-head",
            Genre::Vlog => "vlog",
            Genre::Montage => "montage",
            Genre::Interview => "interview",
            Genre::ShortDrama => "short-drama",
            Genre::LongForm => "long-form",
        }
    }
}

/// Measurements the genre classifier is allowed to use. All are
/// caller-supplied; nothing is inferred from file names or content.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct GenreEvidence {
    /// Fraction of the duration that is speech (0.0..=1.0), from VAD.
    pub speech_density: f64,
    /// Number of distinct speakers, from diarization (if measured).
    pub speaker_count: Option<u32>,
    /// Scene cuts per minute, from scene detection (if measured).
    pub cuts_per_minute: Option<f64>,
    /// Total duration in ms.
    pub duration_ms: u64,
    /// `true` when the footage is one continuous camera on one person.
    pub single_static_camera: bool,
}

impl GenreEvidence {
    /// Genre detection from measurements only. Returns `NotMeasured` when
    /// the evidence is too thin to classify — never a guessed genre.
    pub fn detect_genre(&self) -> Result<Genre> {
        if !(0.0..=1.0).contains(&self.speech_density) {
            return Err(DriverError::Input(
                "GenreEvidence: speech_density must be in [0, 1]".to_string(),
            ));
        }
        // Talking-head: one static camera, one speaker, speech-dense.
        if self.single_static_camera && self.speaker_count == Some(1) && self.speech_density >= 0.7
        {
            return Ok(Genre::TalkingHead);
        }
        // Interview: two speakers, speech-dense.
        if self.speaker_count == Some(2) && self.speech_density >= 0.7 {
            return Ok(Genre::Interview);
        }
        // Montage: fast cutting, low speech density.
        if let Some(cuts) = self.cuts_per_minute {
            if cuts >= 12.0 && self.speech_density < 0.4 {
                return Ok(Genre::Montage);
            }
        }
        // Short drama: short, speech-dense, multi-speaker.
        if self.duration_ms <= 180_000
            && self.speech_density >= 0.5
            && self.speaker_count.map(|n| n >= 2).unwrap_or(false)
        {
            return Ok(Genre::ShortDrama);
        }
        // Long-form: long duration, moderate speech.
        if self.duration_ms >= 600_000 {
            return Ok(Genre::LongForm);
        }
        // Vlog: the remaining speech-led, single-speaker case.
        if self.speech_density >= 0.5 {
            return Ok(Genre::Vlog);
        }
        Err(DriverError::NotMeasured("GenreEvidence: not enough evidence to detect a genre (need speaker count and/or cut rate)".to_string()))
    }
}

/// Track role annotation, as in OpenTake's MCP context signal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TrackRole {
    ARoll,
    BRoll,
    Voiceover,
    Bgm,
    Sfx,
    Text,
}

impl TrackRole {
    pub fn as_str(&self) -> &'static str {
        match self {
            TrackRole::ARoll => "a-roll",
            TrackRole::BRoll => "b-roll",
            TrackRole::Voiceover => "voiceover",
            TrackRole::Bgm => "bgm",
            TrackRole::Sfx => "sfx",
            TrackRole::Text => "text",
        }
    }

    /// Whether this role carries the primary spoken narrative.
    pub fn is_speech_role(&self) -> bool {
        matches!(self, TrackRole::ARoll | TrackRole::Voiceover)
    }
}

/// One editing rule from the knowledge base, checked against measurements.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Rule {
    /// Cut on a breathing point (pause), not mid-word.
    BreathingPoint,
    /// B-roll five cautions (never cover the face, never outstay, etc.).
    BRollCautions,
    /// Clock theory: pacing follows a clock-face rhythm.
    ClockTheory,
    /// Peak-detection pacing: cuts land on energy peaks.
    PeakPacing,
}

impl Rule {
    pub fn as_str(&self) -> &'static str {
        match self {
            Rule::BreathingPoint => "breathing-point",
            Rule::BRollCautions => "b-roll-cautions",
            Rule::ClockTheory => "clock-theory",
            Rule::PeakPacing => "peak-pacing",
        }
    }
}

/// Outcome of checking one rule. `NotMeasured` means the check could not
/// run — it is never reported as a pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuleOutcome {
    Pass,
    Fail(String),
    NotMeasured(String),
}

impl RuleOutcome {
    pub fn is_pass(&self) -> bool {
        matches!(self, RuleOutcome::Pass)
    }
}

/// Measurements a rule check may use. All optional: a missing measurement
/// makes the check `NotMeasured`, never a guess.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RuleEvidence {
    /// Silence intervals (pauses) in ms, from VAD/silence detection.
    pub pauses: Option<Vec<TimeRangeMs>>,
    /// B-roll intervals in ms, from the timeline.
    pub b_roll_ranges: Option<Vec<TimeRangeMs>>,
    /// Face regions on screen, if a face-track measurement exists.
    pub face_on_screen: Option<bool>,
    /// Energy peaks in ms, from loudness analysis (if measured).
    pub energy_peaks_ms: Option<Vec<u64>>,
}

/// Check one rule against the evidence.
pub fn check_rule(rule: Rule, cut_ms: u64, evidence: &RuleEvidence) -> RuleOutcome {
    match rule {
        Rule::BreathingPoint => match &evidence.pauses {
            None => RuleOutcome::NotMeasured("no pause measurement".to_string()),
            Some(pauses) => {
                // A cut is on a breathing point when it falls inside a pause
                // (with 150 ms tolerance on either side).
                let on_pause = pauses
                    .iter()
                    .any(|p| cut_ms + 150 >= p.start_ms && cut_ms <= p.end_ms + 150);
                if on_pause {
                    RuleOutcome::Pass
                } else {
                    RuleOutcome::Fail(format!("cut at {cut_ms} ms is not on a breathing point"))
                }
            }
        },
        Rule::BRollCautions => match (&evidence.b_roll_ranges, evidence.face_on_screen) {
            (None, _) => RuleOutcome::NotMeasured("no B-roll ranges".to_string()),
            (Some(_), None) => RuleOutcome::NotMeasured("no face-track measurement".to_string()),
            (Some(ranges), Some(face)) => {
                // Caution 1 (the checkable one here): B-roll must never
                // cover the face. If the face is on screen and B-roll is
                // active at the cut, the caution fails.
                let b_roll_active = ranges
                    .iter()
                    .any(|r| r.start_ms <= cut_ms && cut_ms < r.end_ms); // half-open, as the work-dir shape had it
                if b_roll_active && face {
                    RuleOutcome::Fail("B-roll active while the face is on screen".to_string())
                } else {
                    RuleOutcome::Pass
                }
            }
        },
        Rule::ClockTheory => {
            // Clock theory needs a measured cut cadence; without a cut list
            // there is nothing to check.
            RuleOutcome::NotMeasured("clock theory needs a measured cut cadence".to_string())
        }
        Rule::PeakPacing => match &evidence.energy_peaks_ms {
            None => RuleOutcome::NotMeasured("no energy peaks measured".to_string()),
            Some(peaks) => {
                let near_peak = peaks.iter().any(|p| p.abs_diff(cut_ms) <= 200);
                if near_peak {
                    RuleOutcome::Pass
                } else {
                    RuleOutcome::Fail(format!(
                        "cut at {cut_ms} ms is not within 200 ms of an energy peak"
                    ))
                }
            }
        },
    }
}

/// The context signal carried on every MCP tool response: genre, track
/// roles, and rule outcomes for the current edit position.
#[derive(Debug, Clone, PartialEq)]
pub struct ContextSignal {
    pub genre: Option<Genre>,
    pub track_roles: Vec<(u32, TrackRole)>,
    pub rule_outcomes: Vec<(Rule, RuleOutcome)>,
}

impl ContextSignal {
    pub fn new() -> Self {
        ContextSignal {
            genre: None,
            track_roles: Vec::new(),
            rule_outcomes: Vec::new(),
        }
    }

    pub fn with_genre(mut self, genre: Genre) -> Self {
        self.genre = Some(genre);
        self
    }

    pub fn annotate_track(&mut self, track_index: u32, role: TrackRole) {
        if let Some(slot) = self.track_roles.iter_mut().find(|(i, _)| *i == track_index) {
            slot.1 = role;
        } else {
            self.track_roles.push((track_index, role));
        }
    }

    pub fn check_rules(&mut self, cut_ms: u64, evidence: &RuleEvidence, rules: &[Rule]) {
        for rule in rules {
            let outcome = check_rule(*rule, cut_ms, evidence);
            if let Some(slot) = self.rule_outcomes.iter_mut().find(|(r, _)| *r == *rule) {
                slot.1 = outcome;
            } else {
                self.rule_outcomes.push((*rule, outcome));
            }
        }
    }

    /// `true` only when every checked rule passed (a `NotMeasured` rule
    /// does not count as a pass).
    pub fn all_rules_pass(&self) -> bool {
        !self.rule_outcomes.is_empty() && self.rule_outcomes.iter().all(|(_, o)| o.is_pass())
    }

    /// `true` when no rule failed (unmeasured rules are tolerated).
    pub fn no_rule_failed(&self) -> bool {
        self.rule_outcomes
            .iter()
            .all(|(_, o)| !matches!(o, RuleOutcome::Fail(_)))
    }

    pub fn kind_error_for(&self, rule: Rule) -> Option<&'static str> {
        match self.rule_outcomes.iter().find(|(r, _)| *r == rule) {
            Some((_, RuleOutcome::Fail(_))) => Some("input"),
            Some((_, RuleOutcome::NotMeasured(_))) => Some("not_measured"),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn evidence() -> GenreEvidence {
        GenreEvidence {
            speech_density: 0.9,
            speaker_count: Some(1),
            cuts_per_minute: Some(2.0),
            duration_ms: 120_000,
            single_static_camera: true,
        }
    }

    #[test]
    fn genre_talking_head() {
        assert_eq!(evidence().detect_genre().unwrap(), Genre::TalkingHead);
    }

    #[test]
    fn genre_interview() {
        let mut e = evidence();
        e.speaker_count = Some(2);
        e.single_static_camera = false;
        assert_eq!(e.detect_genre().unwrap(), Genre::Interview);
    }

    #[test]
    fn genre_montage() {
        let mut e = evidence();
        e.speech_density = 0.2;
        e.cuts_per_minute = Some(20.0);
        e.speaker_count = None;
        e.single_static_camera = false;
        assert_eq!(e.detect_genre().unwrap(), Genre::Montage);
    }

    #[test]
    fn genre_too_thin_is_not_measured() {
        let e = GenreEvidence {
            speech_density: 0.3,
            speaker_count: None,
            cuts_per_minute: None,
            duration_ms: 30_000,
            single_static_camera: false,
        };
        assert_eq!(e.detect_genre().unwrap_err().mcp_kind(), "not_measured");
    }

    #[test]
    fn breathing_point_pass_and_fail() {
        let ev = RuleEvidence {
            pauses: Some(vec![TimeRangeMs::new(1000, 2000).unwrap()]),
            ..Default::default()
        };
        assert!(check_rule(Rule::BreathingPoint, 1500, &ev).is_pass());
        assert!(!check_rule(Rule::BreathingPoint, 5000, &ev).is_pass());
    }

    #[test]
    fn rule_without_evidence_is_not_measured() {
        let ev = RuleEvidence::default();
        assert!(matches!(
            check_rule(Rule::PeakPacing, 1000, &ev),
            RuleOutcome::NotMeasured(_)
        ));
    }

    #[test]
    fn b_roll_face_caution() {
        let ev = RuleEvidence {
            b_roll_ranges: Some(vec![TimeRangeMs::new(0, 5000).unwrap()]),
            face_on_screen: Some(true),
            ..Default::default()
        };
        assert!(matches!(
            check_rule(Rule::BRollCautions, 2000, &ev),
            RuleOutcome::Fail(_)
        ));
        let ev2 = RuleEvidence {
            face_on_screen: Some(false),
            ..ev
        };
        assert!(check_rule(Rule::BRollCautions, 2000, &ev2).is_pass());
    }

    #[test]
    fn context_signal_all_rules_pass_requires_measured_pass() {
        let mut sig = ContextSignal::new().with_genre(Genre::Vlog);
        sig.annotate_track(0, TrackRole::ARoll);
        assert_eq!(sig.track_roles, vec![(0, TrackRole::ARoll)]);
        let ev = RuleEvidence::default();
        sig.check_rules(1000, &ev, &[Rule::PeakPacing]);
        assert!(!sig.all_rules_pass());
        assert!(sig.no_rule_failed());
    }
}
