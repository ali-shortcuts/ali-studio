//! Lane A scene spec + frame check.
//!
//! Ali Studio Lane A contract (from Master Prompt v3): a scene is a pure
//! function of the frame — `pixels = f(frame)` — seekable, with no
//! render-time network fetch and all assets vendored locally. Motion
//! Canvas scenes satisfy this by construction: the generator yields timed
//! steps, so any frame can be produced on demand without playing in
//! real time.

use super::Result;
use crate::rust_form::SceneSpec;

/// DEDUP (Agent U merge): the work-dir `SceneSpec` (seekable /
/// no-render-time-fetch / assets-vendored / animated-elements /
/// width / height) is dropped — the shared `rust_form::SceneSpec`
/// is the only one. Its `validate()` now also enforces the two
/// limits this spec used to carry itself: at most 20 animated
/// elements, and known dimensions must be non-zero. `seekable_spec`
/// builds the shared spec for a scene of the given size.

/// Build a shared Lane A spec for a scene of the given size: seekable,
/// no render-time fetch, assets vendored, 1 animated element.
pub fn seekable_spec(width: u32, height: u32) -> Result<SceneSpec> {
    let mut spec = SceneSpec::from_range("scene", 0, 1000, 30)?;
    spec.width = Some(width);
    spec.height = Some(height);
    spec.animated_elements = 1;
    Ok(spec)
}

/// Frame-count check for one render: expected vs measured per scene.
/// `verified()` is computed from measured values only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameCheck {
    pub expected: Vec<u64>,
    pub measured: Vec<u64>,
}

impl FrameCheck {
    pub fn from_counts(expected: &[u64], measured: &[u64]) -> Self {
        Self {
            expected: expected.to_vec(),
            measured: measured.to_vec(),
        }
    }

    pub fn verified(&self) -> bool {
        self.expected.len() == self.measured.len()
            && !self.expected.is_empty()
            && self
                .expected
                .iter()
                .zip(self.measured.iter())
                .all(|(e, m)| e == m)
    }

    pub fn mismatches(&self) -> Vec<(usize, u64, u64)> {
        self.expected
            .iter()
            .zip(self.measured.iter())
            .enumerate()
            .filter(|(_, (e, m))| e != m)
            .map(|(i, (e, m))| (i, *e, *m))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver_common::DriverError as ToolError;

    #[test]
    fn seekable_spec_validates() {
        assert!(seekable_spec(1920, 1080).unwrap().validate().is_ok());
    }

    #[test]
    fn non_seekable_spec_is_refused() {
        let mut s = seekable_spec(1920, 1080).unwrap();
        s.seekable = false;
        assert!(matches!(s.validate(), Err(ToolError::Unsupported(_))));
    }

    #[test]
    fn too_many_elements_is_refused() {
        let mut s = seekable_spec(1920, 1080).unwrap();
        s.animated_elements = 21;
        assert!(s.validate().is_err());
    }

    #[test]
    fn zero_known_dimension_is_refused() {
        let mut s = seekable_spec(1920, 1080).unwrap();
        s.width = Some(0);
        assert!(s.validate().is_err());
    }

    #[test]
    fn frame_check_is_computed_not_asserted() {
        let ok = FrameCheck::from_counts(&[60, 60], &[60, 60]);
        assert!(ok.verified());
        let bad = FrameCheck::from_counts(&[60, 60], &[60, 59]);
        assert!(!bad.verified());
        assert_eq!(bad.mismatches(), vec![(1, 60, 59)]);
        let empty = FrameCheck::from_counts(&[], &[]);
        assert!(!empty.verified());
    }
}
