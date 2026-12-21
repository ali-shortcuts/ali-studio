//! Keyframed transforms and pegbars (motion parents).
//!
//! Every animated value is a pure function of frame: same frame always
//! gives the same transform. No wall-clock, no randomness, no network —
//! Ali Studio's Lane A seek contract.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// A 2D transform at one frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameTransform {
    pub x: f64,
    pub y: f64,
    pub rotation_deg: f64,
    pub scale_x: f64,
    pub scale_y: f64,
    pub opacity: f64,
}

impl FrameTransform {
    pub fn identity() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            rotation_deg: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
            opacity: 1.0,
        }
    }

    /// Compose `parent ∘ self`: the child's offset is scaled and rotated
    /// by the parent, rotations add, scales and opacities multiply.
    pub fn under(&self, parent: &FrameTransform) -> FrameTransform {
        let rad = parent.rotation_deg.to_radians();
        let (sin, cos) = rad.sin_cos();
        let sx = self.x * parent.scale_x;
        let sy = self.y * parent.scale_y;
        FrameTransform {
            x: parent.x + sx * cos - sy * sin,
            y: parent.y + sx * sin + sy * cos,
            rotation_deg: parent.rotation_deg + self.rotation_deg,
            scale_x: parent.scale_x * self.scale_x,
            scale_y: parent.scale_y * self.scale_y,
            opacity: parent.opacity * self.opacity,
        }
    }

    fn lerp(&self, other: &FrameTransform, t: f64) -> FrameTransform {
        let m = |a: f64, b: f64| a + (b - a) * t;
        FrameTransform {
            x: m(self.x, other.x),
            y: m(self.y, other.y),
            rotation_deg: m(self.rotation_deg, other.rotation_deg),
            scale_x: m(self.scale_x, other.scale_x),
            scale_y: m(self.scale_y, other.scale_y),
            opacity: m(self.opacity, other.opacity),
        }
    }
}

/// One keyframe: a transform pinned to a frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TransformKeyframe {
    pub frame: u32,
    pub transform: FrameTransform,
}

impl TransformKeyframe {
    pub fn new(frame: u32, x: f64, y: f64) -> Self {
        Self {
            frame,
            transform: FrameTransform {
                x,
                y,
                ..FrameTransform::identity()
            },
        }
    }
}

/// A keyframed transform track. Keys must be sorted by frame with no
/// duplicates; `value_at` interpolates linearly between neighbours and
/// holds the nearest key outside the key range (no extrapolation).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TransformTrack {
    pub keys: Vec<TransformKeyframe>,
}

impl TransformTrack {
    pub fn new(keys: Vec<TransformKeyframe>) -> Result<Self> {
        let track = Self { keys };
        track.validate(u32::MAX)?;
        Ok(track)
    }

    pub fn validate(&self, frame_count: u32) -> Result<()> {
        for pair in self.keys.windows(2) {
            if pair[1].frame <= pair[0].frame {
                return Err(DriverError::Input(format!(
                    "keyframe frames must be strictly increasing ({} then {})",
                    pair[0].frame, pair[1].frame
                )));
            }
        }
        if let Some(k) = self.keys.iter().find(|k| k.frame >= frame_count) {
            return Err(DriverError::Input(format!(
                "keyframe at frame {} is outside the scene [0, {})",
                k.frame, frame_count
            )));
        }
        Ok(())
    }

    /// Pure function of frame. An empty track is the identity transform.
    pub fn value_at(&self, frame: u32) -> FrameTransform {
        match self.keys.first() {
            None => FrameTransform::identity(),
            Some(first) if frame <= first.frame => first.transform,
            Some(_) => {
                let last = self.keys.last().expect("non-empty");
                if frame >= last.frame {
                    return last.transform;
                }
                for pair in self.keys.windows(2) {
                    let (a, b) = (pair[0], pair[1]);
                    if frame >= a.frame && frame <= b.frame {
                        let t = (frame - a.frame) as f64 / (b.frame - a.frame) as f64;
                        return a.transform.lerp(&b.transform, t);
                    }
                }
                last.transform
            }
        }
    }
}

/// A pegbar: a motion parent. Columns parented to it move together;
/// pegbars may chain to other pegbars. Cycles are refused.
#[derive(Debug, Clone, PartialEq)]
pub struct Pegbar {
    pub id: String,
    pub parent: Option<String>,
    pub transform: TransformTrack,
}

impl Pegbar {
    pub fn new(id: impl Into<String>, transform: TransformTrack) -> Self {
        Self {
            id: id.into(),
            parent: None,
            transform,
        }
    }

    pub fn parented_to(mut self, parent: impl Into<String>) -> Self {
        self.parent = Some(parent.into());
        self
    }
}

/// Validate a pegbar set: unique ids, every parent exists, chains
/// acyclic, every keyframe inside the scene.
pub fn validate_pegbars(pegbars: &[Pegbar], frame_count: u32) -> Result<()> {
    for (i, p) in pegbars.iter().enumerate() {
        if pegbars[..i].iter().any(|q| q.id == p.id) {
            return Err(DriverError::Input(format!(
                "duplicate pegbar id '{}'",
                p.id
            )));
        }
        p.transform.validate(frame_count)?;
        if let Some(parent) = &p.parent {
            if !pegbars.iter().any(|q| &q.id == parent) {
                return Err(DriverError::Input(format!(
                    "pegbar '{}' parents to unknown pegbar '{}'",
                    p.id, parent
                )));
            }
        }
        // Walk the chain; a repeat means a cycle.
        let mut seen: Vec<&str> = vec![p.id.as_str()];
        let mut cur = p;
        while let Some(parent) = &cur.parent {
            if seen.contains(&parent.as_str()) {
                return Err(DriverError::Input(format!(
                    "pegbar chain starting at '{}' cycles back to '{}'",
                    p.id, parent
                )));
            }
            seen.push(parent.as_str());
            cur = pegbars
                .iter()
                .find(|q| &q.id == parent)
                .expect("parent existence checked above");
        }
    }
    Ok(())
}

/// World transform of a pegbar at a frame: compose the chain root-first.
/// Assumes `validate_pegbars` passed.
pub fn pegbar_world_transform(pegbars: &[Pegbar], id: &str, frame: u32) -> Result<FrameTransform> {
    let mut chain: Vec<&Pegbar> = Vec::new();
    let mut cur = pegbars
        .iter()
        .find(|p| p.id == id)
        .ok_or_else(|| DriverError::Input(format!("unknown pegbar '{}'", id)))?;
    chain.push(cur);
    while let Some(parent) = &cur.parent {
        cur = pegbars
            .iter()
            .find(|p| &p.id == parent)
            .ok_or_else(|| DriverError::Input(format!("unknown pegbar '{}'", parent)))?;
        chain.push(cur);
    }
    let mut world = FrameTransform::identity();
    for pegbar in chain.iter().rev() {
        world = pegbar.transform.value_at(frame).under(&world);
    }
    Ok(world)
}

/// Back-compat aliases (pre-merge `Ot*` names). Tahoma2D and other
/// reusers should use the clear names above.
pub type OtTransform = FrameTransform;
pub type OtKeyframe = TransformKeyframe;
pub type OtTransformTrack = TransformTrack;
pub type OtPegbar = Pegbar;

#[cfg(test)]
mod tests {
    use super::*;

    fn track() -> TransformTrack {
        TransformTrack::new(vec![
            TransformKeyframe::new(0, 0.0, 0.0),
            TransformKeyframe::new(10, 100.0, 50.0),
        ])
        .unwrap()
    }

    #[test]
    fn value_at_interpolates_and_holds_ends() {
        let t = track();
        assert_eq!(t.value_at(0).x, 0.0);
        assert_eq!(t.value_at(5).x, 50.0);
        assert_eq!(t.value_at(5).y, 25.0);
        assert_eq!(t.value_at(10).x, 100.0);
        assert_eq!(t.value_at(99).x, 100.0); // hold, no extrapolation
    }

    #[test]
    fn empty_track_is_identity() {
        assert_eq!(
            TransformTrack::default().value_at(7),
            FrameTransform::identity()
        );
    }

    #[test]
    fn unsorted_or_duplicate_keys_refused() {
        let err = TransformTrack::new(vec![
            TransformKeyframe::new(5, 0.0, 0.0),
            TransformKeyframe::new(5, 1.0, 0.0),
        ])
        .unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }

    #[test]
    fn keyframe_outside_scene_refused() {
        let t = track();
        assert!(t.validate(10).is_err()); // frame 10 not in [0, 10)
        assert!(t.validate(11).is_ok());
    }

    #[test]
    fn pegbar_chain_composes_root_first() {
        let root = Pegbar::new(
            "root",
            TransformTrack::new(vec![TransformKeyframe::new(0, 10.0, 0.0)]).unwrap(),
        );
        let child = Pegbar::new(
            "child",
            TransformTrack::new(vec![TransformKeyframe::new(0, 0.0, 5.0)]).unwrap(),
        )
        .parented_to("root");
        let pegbars = vec![root, child];
        validate_pegbars(&pegbars, 24).unwrap();
        let world = pegbar_world_transform(&pegbars, "child", 0).unwrap();
        assert_eq!((world.x, world.y), (10.0, 5.0));
    }

    #[test]
    fn pegbar_cycle_refused() {
        let a = Pegbar::new("a", TransformTrack::default()).parented_to("b");
        let b = Pegbar::new("b", TransformTrack::default()).parented_to("a");
        let err = validate_pegbars(&[a, b], 24).unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
        assert!(format!("{err:?}").contains("cycle"));
    }

    #[test]
    fn pegbar_unknown_parent_refused() {
        let a = Pegbar::new("a", TransformTrack::default()).parented_to("ghost");
        assert!(validate_pegbars(&[a], 24).is_err());
    }

    #[test]
    fn parent_rotation_moves_child_offset() {
        let parent = FrameTransform {
            rotation_deg: 90.0,
            ..FrameTransform::identity()
        };
        let child = FrameTransform {
            x: 10.0,
            ..FrameTransform::identity()
        };
        let world = child.under(&parent);
        assert!(world.x.abs() < 1e-9);
        assert!((world.y - 10.0).abs() < 1e-9);
    }
}
