//! Motion planning: the skill's 8-step checklist as a Rust state machine.
//!
//! Brief -> plan -> scene spec -> frame check. Every decision the skill makes
//! (emotion, personality, property, duration, easing, hero, layers, 1/3 rules)
//! is a field on the plan, computed from the tables, never guessed.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// What the viewer should feel. Drives easing, timing and amplitude.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Emotion {
    Joy,
    Calm,
    Urgency,
    Sadness,
    Surprise,
    Elegance,
    Playfulness,
}

/// One motion personality archetype per project, applied consistently.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Personality {
    Playful,
    Premium,
    Corporate,
    Energetic,
}

impl Personality {
    /// (min_ms, max_ms) duration band for this archetype.
    pub fn duration_band_ms(&self) -> (u64, u64) {
        match self {
            Personality::Playful => (150, 300),
            Personality::Premium => (350, 600),
            Personality::Corporate => (200, 400),
            Personality::Energetic => (100, 250),
        }
    }

    /// (min, max) overshoot as a fraction of the animated value.
    pub fn overshoot_range(&self) -> (f32, f32) {
        match self {
            Personality::Playful => (0.10, 0.20),
            Personality::Premium => (0.0, 0.0),
            Personality::Corporate => (0.0, 0.03),
            Personality::Energetic => (0.15, 0.30),
        }
    }

    /// The archetype's signature easing.
    pub fn signature_easing(&self) -> Easing {
        match self {
            Personality::Playful => Easing::EaseOutBack,
            Personality::Premium => Easing::CubicBezier(0.4, 0.0, 0.2, 1.0),
            Personality::Corporate => Easing::CubicBezier(0.2, 0.0, 0.0, 1.0),
            Personality::Energetic => Easing::EaseOutExpo,
        }
    }
}

/// What kind of element is being animated. Drives the base duration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ElementKind {
    Tooltip,
    ButtonPress,
    Icon,
    Card,
    Modal,
    Page,
    DramaticReveal,
}

impl ElementKind {
    /// (min_ms, max_ms) base duration for this element type.
    pub fn duration_band_ms(&self) -> (u64, u64) {
        match self {
            ElementKind::Tooltip => (80, 120),
            ElementKind::ButtonPress => (120, 180),
            ElementKind::Icon => (150, 250),
            ElementKind::Card => (200, 350),
            ElementKind::Modal => (300, 400),
            ElementKind::Page => (400, 600),
            ElementKind::DramaticReveal => (600, 1200),
        }
    }
}

/// Direction of the motion. Drives the easing family.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Direction {
    /// Appears: decelerate (fast start, gentle landing).
    Entrance,
    /// Leaves: accelerate (gentle start, fast departure).
    Exit,
    /// Moves on screen: smooth both ends.
    OnScreen,
    /// Loops forever: seamless, sine-based.
    Looping,
}

/// Easing curve. `Linear` exists so the quality check can reject it for
/// spatial movement; it is never chosen by the planner.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Easing {
    Linear,
    EaseOut,
    EaseIn,
    EaseInOut,
    EaseOutBack,
    EaseOutExpo,
    SineInOut,
    CubicBezier(f32, f32, f32, f32),
}

impl Easing {
    /// The easing family the direction rule requires.
    pub fn for_direction(direction: Direction) -> Easing {
        match direction {
            Direction::Entrance => Easing::EaseOut,
            Direction::Exit => Easing::EaseIn,
            Direction::OnScreen => Easing::EaseInOut,
            Direction::Looping => Easing::SineInOut,
        }
    }

    /// True when this easing decelerates (suitable for entrances).
    pub fn decelerates(&self) -> bool {
        matches!(
            self,
            Easing::EaseOut | Easing::EaseOutBack | Easing::EaseOutExpo | Easing::SineInOut
        )
    }

    /// True when this easing accelerates (suitable for exits).
    pub fn accelerates(&self) -> bool {
        matches!(self, Easing::EaseIn | Easing::EaseInOut | Easing::SineInOut)
    }
}

impl Emotion {
    /// (easing, min_ms, max_ms) the emotion-to-motion map prescribes.
    pub fn motion(&self) -> (Easing, u64, u64) {
        match self {
            Emotion::Joy => (Easing::EaseOutBack, 200, 400),
            Emotion::Calm => (Easing::SineInOut, 500, 1000),
            Emotion::Urgency => (Easing::EaseOut, 100, 200),
            Emotion::Sadness => (Easing::EaseInOut, 600, 1200),
            Emotion::Surprise => (Easing::EaseOutExpo, 150, 300),
            Emotion::Elegance => (Easing::CubicBezier(0.4, 0.0, 0.2, 1.0), 400, 700),
            Emotion::Playfulness => (Easing::EaseOutBack, 200, 350),
        }
    }
}

/// Caller-supplied brief: the 8-step checklist's inputs, nothing invented.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MotionBrief {
    /// What the viewer should feel.
    pub emotion: Emotion,
    /// The one archetype for the whole project.
    pub personality: Personality,
    /// What is being animated.
    pub element: ElementKind,
    /// Entrance, exit, on-screen move, or loop.
    pub direction: Direction,
    /// Travel distance in pixels; scales duration (100px = base).
    pub distance_px: u32,
    /// The primary animated property (position, scale, rotation, opacity).
    /// Must not be `opacity` alone for an important state change.
    pub primary_property: String,
    /// Secondary properties, if any (shadow, icon shift, ...).
    pub secondary_properties: Vec<String>,
    /// Ambient layer present (background life: gradient, subtle pulse)?
    pub has_ambient: bool,
    /// Is this an important state change (success/error/loading)?
    pub important_state: bool,
    /// Number of elements moving at once in this scene.
    pub simultaneous_elements: u32,
    /// Total number of elements in the scene.
    pub total_elements: u32,
    /// Stagger delay between elements, in ms (0 = no stagger).
    pub stagger_ms: u64,
}

impl MotionBrief {
    pub fn validate(&self) -> Result<()> {
        if self.distance_px == 0 {
            return Err(DriverError::Input(
                "distance_px must be > 0 (100px is the base distance)".to_string(),
            ));
        }
        if self.primary_property.trim().is_empty() {
            return Err(DriverError::Input(
                "primary_property must name one property (position, scale, rotation, opacity)"
                    .to_string(),
            ));
        }
        if self.total_elements == 0 {
            return Err(DriverError::Input("total_elements must be > 0".to_string()));
        }
        if self.simultaneous_elements > self.total_elements {
            return Err(DriverError::Input(
                "simultaneous_elements cannot exceed total_elements".to_string(),
            ));
        }
        Ok(())
    }
}

/// A computed motion plan: duration + easing + layers, derived from the
/// brief by the skill's tables. No value here is guessed.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PlannedMotion {
    /// Duration in ms, after distance scaling and the enter>exit rule.
    pub duration_ms: u64,
    /// Easing curve chosen by direction, emotion and personality.
    pub easing: Easing,
    /// Overshoot fraction allowed (0.0 = none).
    pub overshoot: f32,
    /// Primary property the viewer follows.
    pub primary_property: String,
    /// Secondary properties for richness.
    pub secondary_properties: Vec<String>,
    /// Ambient layer present.
    pub has_ambient: bool,
    /// Stagger delay in ms.
    pub stagger_ms: u64,
    /// Keyframe change needed because the motion exceeds 1/3 of the screen.
    pub needs_mid_keyframe: bool,
}

/// Duration scale for travel distance: 100px = 1.0x, 200px = 1.3x,
/// 400px = 1.6x, piecewise-linear between anchors, clamped to [1.0, 1.6].
pub fn distance_scale(distance_px: u32) -> f32 {
    let d = distance_px as f32;
    if d <= 100.0 {
        1.0
    } else if d <= 200.0 {
        1.0 + 0.3 * (d - 100.0) / 100.0
    } else if d <= 400.0 {
        1.3 + 0.3 * (d - 200.0) / 200.0
    } else {
        1.6
    }
}

/// Compute a plan from a brief. The element table gives the base duration,
/// the emotion band and the personality band intersect it, distance scales
/// it, and entrances run 40% longer than exits (the 30-50% rule).
pub fn compute_plan(brief: &MotionBrief) -> Result<PlannedMotion> {
    brief.validate()?;
    let (elem_min, elem_max) = brief.element.duration_band_ms();
    let emo_min = brief.emotion.motion().1;
    let emo_max = brief.emotion.motion().2;
    let (per_min, per_max) = brief.personality.duration_band_ms();
    // Intersect the three bands; if they do not overlap, the element band
    // wins and the mismatch is reported by the quality check, not hidden.
    let lo = elem_min.max(emo_min).max(per_min);
    let hi = elem_max.min(emo_max).min(per_max);
    let mut base = if lo <= hi {
        (lo + hi) / 2
    } else {
        (elem_min + elem_max) / 2
    };
    base = (base as f32 * distance_scale(brief.distance_px)).round() as u64;
    let duration_ms = match brief.direction {
        Direction::Entrance => (base as f32 * 1.4).round() as u64,
        Direction::Exit => base,
        _ => base,
    };
    let (over_min, over_max) = brief.personality.overshoot_range();
    let overshoot = (over_min + over_max) / 2.0;
    let easing = match brief.direction {
        Direction::Entrance | Direction::Exit | Direction::OnScreen | Direction::Looping => {
            // Direction sets the family; the emotion's easing wins when it
            // belongs to that family, otherwise the direction default.
            let emo_easing = brief.emotion.motion().0;
            let fits = match brief.direction {
                Direction::Entrance => emo_easing.decelerates(),
                Direction::Exit => emo_easing.accelerates(),
                Direction::OnScreen => emo_easing.accelerates() || emo_easing.decelerates(),
                Direction::Looping => emo_easing == Easing::SineInOut,
            };
            if fits {
                emo_easing
            } else {
                Easing::for_direction(brief.direction)
            }
        }
    };
    Ok(PlannedMotion {
        duration_ms,
        easing,
        overshoot,
        primary_property: brief.primary_property.clone(),
        secondary_properties: brief.secondary_properties.clone(),
        has_ambient: brief.has_ambient,
        stagger_ms: brief.stagger_ms,
        needs_mid_keyframe: false, // set by the caller once screen size is known
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum MotionPlanState {
    Idle,
    Briefed,
    Planned,
    SceneSpecified,
    FrameChecked,
}

/// The planning state machine: brief -> plan -> scene spec -> frame check.
#[derive(Debug)]
pub struct MotionPlan {
    pub state: MotionPlanState,
    pub brief: Option<MotionBrief>,
    pub plan: Option<PlannedMotion>,
}

impl MotionPlan {
    pub fn new() -> Self {
        Self {
            state: MotionPlanState::Idle,
            brief: None,
            plan: None,
        }
    }

    /// Step 1: accept the brief (the 8-step checklist's inputs).
    pub fn brief(&mut self, brief: MotionBrief) -> Result<()> {
        if self.state != MotionPlanState::Idle {
            return Err(DriverError::Input(format!(
                "cannot brief in state {:?}",
                self.state
            )));
        }
        brief.validate()?;
        self.brief = Some(brief);
        self.state = MotionPlanState::Briefed;
        Ok(())
    }

    /// Step 2: compute the plan from the brief.
    pub fn plan(&mut self) -> Result<&PlannedMotion> {
        if self.state != MotionPlanState::Briefed {
            return Err(DriverError::Input(format!(
                "cannot plan in state {:?}",
                self.state
            )));
        }
        let brief = self.brief.as_ref().unwrap();
        let planned = compute_plan(brief)?;
        self.plan = Some(planned);
        self.state = MotionPlanState::Planned;
        Ok(self.plan.as_ref().unwrap())
    }

    /// Step 3: mark the scene spec as written (see `scene::SceneSpec`).
    /// The spec itself is validated separately; this only advances the state.
    pub fn scene_specified(&mut self) -> Result<()> {
        if self.state != MotionPlanState::Planned {
            return Err(DriverError::Input(format!(
                "cannot specify a scene in state {:?}",
                self.state
            )));
        }
        self.state = MotionPlanState::SceneSpecified;
        Ok(())
    }

    /// Step 4: mark the frame check as done. The check itself is computed
    /// from measured values in `scene::FrameCheck`; this only advances state.
    pub fn frame_checked(&mut self) -> Result<()> {
        if self.state != MotionPlanState::SceneSpecified {
            return Err(DriverError::Input(format!(
                "cannot record a frame check in state {:?}",
                self.state
            )));
        }
        self.state = MotionPlanState::FrameChecked;
        Ok(())
    }
}

impl Default for MotionPlan {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card_brief() -> MotionBrief {
        MotionBrief {
            emotion: Emotion::Elegance,
            personality: Personality::Premium,
            element: ElementKind::Card,
            direction: Direction::Entrance,
            distance_px: 100,
            primary_property: "position".to_string(),
            secondary_properties: vec!["opacity".to_string()],
            has_ambient: true,
            important_state: false,
            simultaneous_elements: 1,
            total_elements: 3,
            stagger_ms: 0,
        }
    }

    #[test]
    fn distance_scale_anchors() {
        assert!((distance_scale(100) - 1.0).abs() < 0.001);
        assert!((distance_scale(200) - 1.3).abs() < 0.001);
        assert!((distance_scale(400) - 1.6).abs() < 0.001);
        assert!((distance_scale(50) - 1.0).abs() < 0.001);
        assert!((distance_scale(1000) - 1.6).abs() < 0.001);
    }

    #[test]
    fn entrance_is_longer_than_exit() {
        let mut enter = card_brief();
        enter.direction = Direction::Entrance;
        let mut exit = card_brief();
        exit.direction = Direction::Exit;
        let enter_plan = compute_plan(&enter).unwrap();
        let exit_plan = compute_plan(&exit).unwrap();
        assert!(enter_plan.duration_ms > exit_plan.duration_ms);
        assert!((enter_plan.duration_ms as f32 / exit_plan.duration_ms as f32 - 1.4).abs() < 0.02);
    }

    #[test]
    fn invalid_brief_is_refused() {
        let mut bad = card_brief();
        bad.distance_px = 0;
        assert_eq!(compute_plan(&bad).unwrap_err().mcp_kind(), "input");
        let mut bad2 = card_brief();
        bad2.simultaneous_elements = 9;
        assert_eq!(compute_plan(&bad2).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn state_machine_advances_in_order() {
        let mut plan = MotionPlan::new();
        assert_eq!(plan.state, MotionPlanState::Idle);
        assert_eq!(plan.plan().unwrap_err().mcp_kind(), "input");
        plan.brief(card_brief()).unwrap();
        assert_eq!(plan.state, MotionPlanState::Briefed);
        let planned = plan.plan().unwrap();
        assert!(planned.duration_ms > 0);
        plan.scene_specified().unwrap();
        plan.frame_checked().unwrap();
        assert_eq!(plan.state, MotionPlanState::FrameChecked);
    }

    #[test]
    fn playful_overshoot_is_within_band() {
        let mut brief = card_brief();
        brief.personality = Personality::Playful;
        let planned = compute_plan(&brief).unwrap();
        assert!(planned.overshoot >= 0.10 && planned.overshoot <= 0.20);
    }
}
