//! Bone skeleton as data: a validated bone tree whose pose at a
//! frame is a pure function of frame (bone angles in degrees).
//! Deforming artwork with those angles is honestly refused
//! (`Unsupported`) — there is no deformation engine in Ali Studio.
//!
//! Rust-form workflow shape only — NOT a port of Synfig Studio's
//! code (Synfig is GPL-3.0, reference only; no Synfig code, format
//! parser, asset, or documentation text is used here).
//!
//! DEDUP at merge: the work dir's `SynfigError` / `ErrorKind` are
//! dropped; the crate's single `driver_common::DriverError` is
//! used, via the crate's `rust_form::Result` alias. The bone tree
//! is a new shape (no shared crate type covers it), so it stays
//! module-local.

use std::collections::HashSet;

use super::param::Param;
use crate::driver_common::DriverError;
use crate::rust_form::Result;

#[derive(Debug, Clone, PartialEq)]
pub struct Bone {
    pub name: String,
    pub parent: Option<String>,
    pub length: f64,
    /// Bone angle over time, degrees, pure function of frame.
    pub angle_deg: Param,
}
impl Bone {
    pub fn new(
        name: impl Into<String>,
        parent: Option<&str>,
        length: f64,
        angle_deg: Param,
    ) -> Self {
        Self {
            name: name.into(),
            parent: parent.map(str::to_string),
            length,
            angle_deg,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Skeleton {
    pub bones: Vec<Bone>,
}
impl Skeleton {
    pub fn validate(&self, duration_frames: u32) -> Result<()> {
        if self.bones.is_empty() {
            return Err(DriverError::Input(
                "skeleton needs at least one bone".to_string(),
            ));
        }
        let mut names = HashSet::new();
        for b in &self.bones {
            if b.name.trim().is_empty() {
                return Err(DriverError::Input(
                    "bone name must not be empty".to_string(),
                ));
            }
            if !names.insert(b.name.clone()) {
                return Err(DriverError::Input(format!("duplicate bone '{}'", b.name)));
            }
            if !b.length.is_finite() || b.length <= 0.0 {
                return Err(DriverError::Input(format!(
                    "bone '{}' length must be finite and > 0",
                    b.name
                )));
            }
            b.angle_deg.validate(duration_frames)?;
        }
        for b in &self.bones {
            if let Some(parent) = &b.parent {
                if parent == &b.name {
                    return Err(DriverError::Input(format!(
                        "bone '{}' is its own parent",
                        b.name
                    )));
                }
                if !names.contains(parent) {
                    return Err(DriverError::Input(format!(
                        "bone '{}' parent '{}' does not exist",
                        b.name, parent
                    )));
                }
            }
            // Walk to the root; a repeat means the graph is not a tree.
            let mut seen = HashSet::new();
            let mut cur = b;
            loop {
                if !seen.insert(cur.name.clone()) {
                    return Err(DriverError::Input(format!(
                        "bone graph cycle through '{}'",
                        cur.name
                    )));
                }
                match &cur.parent {
                    None => break,
                    Some(p) => {
                        cur = self.bones.iter().find(|x| &x.name == p).unwrap();
                    }
                }
            }
        }
        Ok(())
    }

    /// Bone angles at `frame` — pose as data only. Deforming artwork
    /// with these angles is refused (no deformation engine).
    pub fn pose_at(&self, frame: u32) -> Vec<(String, f64)> {
        self.bones
            .iter()
            .map(|b| (b.name.clone(), b.angle_deg.value_at(frame)))
            .collect()
    }

    pub fn deform(&self, _frame: u32) -> Result<()> {
        Err(DriverError::Unsupported(
            "skeleton deformation refused: no deformation engine in Ali Studio".to_string(),
        ))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::rust_form::synfig::param::{Interpolation, Waypoint};

    pub(crate) fn skeleton() -> Skeleton {
        Skeleton {
            bones: vec![
                Bone::new("spine", None, 10.0, Param::static_value("angle", 0.0)),
                Bone::new(
                    "arm",
                    Some("spine"),
                    8.0,
                    Param::animated(
                        "angle",
                        0.0,
                        vec![
                            Waypoint::new(0, 0.0, Interpolation::Linear),
                            Waypoint::new(24, 90.0, Interpolation::Linear),
                        ],
                    ),
                ),
            ],
        }
    }

    #[test]
    fn skeleton_validation_and_pose() {
        let s = skeleton();
        s.validate(48).unwrap();
        assert_eq!(
            s.pose_at(12),
            vec![("spine".into(), 0.0), ("arm".into(), 45.0)]
        );

        let orphan = Skeleton {
            bones: vec![Bone::new(
                "a",
                Some("ghost"),
                1.0,
                Param::static_value("angle", 0.0),
            )],
        };
        assert_eq!(orphan.validate(48).unwrap_err().mcp_kind(), "input");

        let cycle = Skeleton {
            bones: vec![
                Bone::new("a", Some("b"), 1.0, Param::static_value("angle", 0.0)),
                Bone::new("b", Some("a"), 1.0, Param::static_value("angle", 0.0)),
            ],
        };
        assert_eq!(cycle.validate(48).unwrap_err().mcp_kind(), "input");

        let dup = Skeleton {
            bones: vec![
                Bone::new("a", None, 1.0, Param::static_value("angle", 0.0)),
                Bone::new("a", None, 1.0, Param::static_value("angle", 0.0)),
            ],
        };
        assert_eq!(dup.validate(48).unwrap_err().mcp_kind(), "input");

        let bad_len = Skeleton {
            bones: vec![Bone::new("a", None, 0.0, Param::static_value("angle", 0.0))],
        };
        assert_eq!(bad_len.validate(48).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn deform_is_refused() {
        assert_eq!(skeleton().deform(0).unwrap_err().mcp_kind(), "unsupported");
    }
}
