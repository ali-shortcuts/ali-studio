//! Quality checklist as computed checks.
//!
//! The skill's quality rules, split into CRITICAL (never break), HIGH
//! (strongly follow) and MEDIUM. A plan with any CRITICAL finding does not
//! pass; HIGH/MEDIUM findings are reported, not hidden.

use super::plan::{Direction, Easing, MotionBrief, PlannedMotion};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Severity {
    Critical,
    High,
    Medium,
}

/// Findings from checking a brief + plan against the quality rules.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct QualityReport {
    pub critical: Vec<String>,
    pub high: Vec<String>,
    pub medium: Vec<String>,
}

impl QualityReport {
    /// True only when no CRITICAL finding exists. HIGH/MEDIUM findings do
    /// not block delivery, but they are listed for the caller to fix.
    pub fn passed(&self) -> bool {
        self.critical.is_empty()
    }

    pub fn total_findings(&self) -> usize {
        self.critical.len() + self.high.len() + self.medium.len()
    }
}

/// Check a brief and its computed plan against the quality rules.
///
/// `screen_width_px` is the container width the motion travels in; it is
/// needed for the 1/3 distance rule. `has_follow_through` is true when child
/// elements are offset 50-150ms after the primary.
pub fn check(
    brief: &MotionBrief,
    plan: &PlannedMotion,
    screen_width_px: u32,
    has_follow_through: bool,
) -> QualityReport {
    let mut report = QualityReport::default();

    // CRITICAL: never linear for spatial movement.
    if plan.easing == Easing::Linear
        && (brief.primary_property == "position" || brief.primary_property == "scale")
    {
        report.critical.push(
            "linear easing on spatial movement (position/scale must use an easing curve)"
                .to_string(),
        );
    }
    // CRITICAL: never opacity-only for important state changes.
    if brief.important_state
        && brief.primary_property == "opacity"
        && brief.secondary_properties.is_empty()
    {
        report.critical.push(
            "opacity-only animation for an important state change; combine with position or scale"
                .to_string(),
        );
    }
    // CRITICAL: never exceed 1/3 of the screen without a keyframe change.
    if screen_width_px > 0 && brief.distance_px * 3 > screen_width_px {
        report.critical.push(format!(
            "motion travels {}px in a {}px container (>1/3) without a mid keyframe",
            brief.distance_px, screen_width_px
        ));
    }
    // CRITICAL: stagger total must stay under 500ms.
    if brief.total_elements > 1 {
        let total_stagger = brief.stagger_ms * (brief.total_elements as u64 - 1);
        if total_stagger >= 500 {
            report.critical.push(format!(
                "total stagger {}ms exceeds the 500ms budget",
                total_stagger
            ));
        }
    }
    // CRITICAL: no more than 1/3 of elements in active motion at once.
    if brief.total_elements >= 3 && brief.simultaneous_elements * 3 > brief.total_elements {
        report.critical.push(format!(
            "{} of {} elements moving at once exceeds the 1/3 density rule",
            brief.simultaneous_elements, brief.total_elements
        ));
    }
    // CRITICAL: the primary layer must exist (a plan always has one, so this
    // only fires on an empty primary property — a caller error).
    if plan.primary_property.trim().is_empty() {
        report
            .critical
            .push("missing primary motion layer".to_string());
    }

    // HIGH: duration must match the element type's band.
    let (lo, hi) = brief.element.duration_band_ms();
    let scaled_lo = (lo as f32 * super::plan::distance_scale(brief.distance_px)) as u64;
    let scaled_hi = (hi as f32 * super::plan::distance_scale(brief.distance_px)) as u64;
    let expected_hi = match brief.direction {
        Direction::Entrance => (scaled_hi as f32 * 1.5) as u64,
        _ => scaled_hi,
    };
    if plan.duration_ms < scaled_lo || plan.duration_ms > expected_hi {
        report.high.push(format!(
            "duration {}ms outside the {}-{}ms band for this element (distance-scaled)",
            plan.duration_ms, scaled_lo, expected_hi
        ));
    }
    // HIGH: directional easing — entrance decelerates, exit accelerates.
    let wrong_direction = match brief.direction {
        Direction::Entrance => !plan.easing.decelerates(),
        Direction::Exit => !plan.easing.accelerates(),
        _ => false,
    };
    if wrong_direction {
        report.high.push(format!(
            "wrong directional easing {:?} for {:?}",
            plan.easing, brief.direction
        ));
    }
    // HIGH: missing secondary layer.
    if plan.secondary_properties.is_empty() {
        report
            .high
            .push("missing secondary motion layer (flat animation)".to_string());
    }
    // HIGH: no follow-through.
    if !has_follow_through {
        report
            .high
            .push("no follow-through: child elements are not offset 50-150ms".to_string());
    }

    // MEDIUM: missing ambient layer.
    if !plan.has_ambient {
        report
            .medium
            .push("missing ambient motion layer (background life)".to_string());
    }

    report
}

#[cfg(test)]
mod tests {
    use super::super::plan::{
        compute_plan, Easing, ElementKind, Emotion, MotionBrief, Personality,
    };
    use super::*;

    fn brief() -> MotionBrief {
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
            stagger_ms: 50,
        }
    }

    #[test]
    fn clean_plan_passes() {
        let b = brief();
        let plan = compute_plan(&b).unwrap();
        let report = check(&b, &plan, 1920, true);
        assert!(report.passed(), "unexpected findings: {:?}", report);
    }

    #[test]
    fn linear_spatial_easing_is_critical() {
        let b = brief();
        let mut plan = compute_plan(&b).unwrap();
        plan.easing = Easing::Linear;
        let report = check(&b, &plan, 1920, true);
        assert!(!report.passed());
        assert!(!report.critical.is_empty());
    }

    #[test]
    fn opacity_only_important_state_is_critical() {
        let mut b = brief();
        b.important_state = true;
        b.primary_property = "opacity".to_string();
        b.secondary_properties = vec![];
        let plan = compute_plan(&b).unwrap();
        let report = check(&b, &plan, 1920, true);
        assert!(!report.passed());
    }

    #[test]
    fn over_one_third_distance_is_critical() {
        let mut b = brief();
        b.distance_px = 800;
        let plan = compute_plan(&b).unwrap();
        let report = check(&b, &plan, 1920, true);
        assert!(!report.passed());
        assert!(report.critical.iter().any(|f| f.contains("1/3")));
    }

    #[test]
    fn stagger_over_budget_is_critical() {
        let mut b = brief();
        b.total_elements = 10;
        b.simultaneous_elements = 2;
        b.stagger_ms = 100;
        let plan = compute_plan(&b).unwrap();
        let report = check(&b, &plan, 1920, true);
        assert!(!report.passed());
    }

    #[test]
    fn missing_ambient_is_medium_not_blocking() {
        let mut b = brief();
        b.has_ambient = false;
        let plan = compute_plan(&b).unwrap();
        let report = check(&b, &plan, 1920, true);
        assert!(report.passed());
        assert_eq!(report.medium.len(), 1);
    }
}
