//! Onion-skin settings as data (red previous / green next by
//! default). Authoring aid only; rendering the ghosts is refused.
//!
//! Rust-form workflow shape only — NOT a port of Krita's code
//! (GPL-3.0-only, reference only).
//!
//! DEDUP at merge: the work dir's local `Error` / `Result` are
//! dropped for `driver_common::DriverError` via
//! `crate::rust_form::Result`.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

/// Onion-skin settings as data (authoring aid only; rendering refused).
#[derive(Debug, Clone, PartialEq)]
pub struct OnionSkin {
    pub prev_offsets: Vec<u32>,
    pub next_offsets: Vec<u32>,
    pub prev_opacity: Vec<f32>,
    pub next_opacity: Vec<f32>,
    pub prev_colour: Rgb,
    pub next_colour: Rgb,
    pub tint: f32,
}

impl Default for OnionSkin {
    fn default() -> Self {
        Self {
            prev_offsets: vec![1],
            next_offsets: vec![1],
            prev_opacity: vec![0.5],
            next_opacity: vec![0.5],
            prev_colour: Rgb { r: 255, g: 0, b: 0 },
            next_colour: Rgb { r: 0, g: 255, b: 0 },
            tint: 0.5,
        }
    }
}

impl OnionSkin {
    pub fn validate(&self) -> Result<()> {
        if self.prev_offsets.len() != self.prev_opacity.len()
            || self.next_offsets.len() != self.next_opacity.len()
        {
            return Err(DriverError::Input(
                "onion-skin offsets and opacities must have equal length".to_string(),
            ));
        }
        if self
            .prev_offsets
            .iter()
            .chain(&self.next_offsets)
            .any(|&o| o == 0)
        {
            return Err(DriverError::Input(
                "onion-skin offsets must be >= 1".to_string(),
            ));
        }
        let bad = |v: &Vec<f32>| v.iter().any(|x| !(0.0..=1.0).contains(x));
        if bad(&self.prev_opacity) || bad(&self.next_opacity) || !(0.0..=1.0).contains(&self.tint) {
            return Err(DriverError::Input(
                "onion-skin opacity/tint must be within 0.0..=1.0".to_string(),
            ));
        }
        Ok(())
    }

    /// Ghost frame indices visible around `frame` (data only, no pixels).
    pub fn ghost_frames(&self, frame: u32) -> (Vec<u32>, Vec<u32>) {
        let prev = self
            .prev_offsets
            .iter()
            .filter_map(|o| frame.checked_sub(*o))
            .collect();
        let next = self.next_offsets.iter().map(|o| frame + o).collect();
        (prev, next)
    }

    pub fn render(&self) -> Result<()> {
        Err(DriverError::Unsupported(
            "onion-skin rendering needs actual pixels; refused, not simulated".to_string(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_red_prev_green_next() {
        let o = OnionSkin::default();
        o.validate().unwrap();
        assert_eq!(o.prev_colour, Rgb { r: 255, g: 0, b: 0 });
        assert_eq!(o.ghost_frames(10), (vec![9], vec![11]));
        assert_eq!(o.ghost_frames(0), (vec![], vec![1]));
    }

    #[test]
    fn rejects_mismatch_and_render() {
        let mut o = OnionSkin::default();
        o.prev_opacity.clear();
        assert_eq!(o.validate().unwrap_err().mcp_kind(), "input");
        assert_eq!(
            OnionSkin::default().render().unwrap_err().mcp_kind(),
            "unsupported"
        );
    }
}
