//! The Lane A seek contract for three.js scenes.
//!
//! The skills teach wall-clock playback: `THREE.Timer` (r183+, `Clock` is
//! deprecated), `renderer.setAnimationLoop(animate)`, and
//! `mixer.update(delta)`. None of that is seekable: the same frame index must
//! always produce the same pixels, whatever the machine was doing. Lane A
//! therefore replaces the loop with `seek(t)`:
//!
//! * procedural animation becomes a pure function of absolute `t`
//!   ([`super::scene::ProceduralMotion`], [`super::scene::KeyframeTrack`]);
//! * `AnimationMixer` is driven by `mixer.setTime(t)`, never `update(delta)`;
//! * `Timer`/`Clock`/`Date.now()`/`performance.now()`/unseeded
//!   `Math.random()` are refused by [`validate_source`].

use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// Wall-clock / non-deterministic patterns that make a three.js scene
/// unrenderable on Lane A. Each entry is (pattern, reason).
pub const BANNED_PATTERNS: &[(&str, &str)] = &[
    ("new THREE.Clock", "Clock is deprecated in r183 and reads the wall clock"),
    ("new THREE.Timer", "Timer reads the wall clock; use seek(t) instead"),
    ("timer.getDelta", "Timer deltas are wall-clock; use absolute t"),
    ("timer.getElapsed", "Timer elapsed is wall-clock; use absolute t"),
    ("getDelta()", "delta time is wall-clock; use absolute t"),
    ("setAnimationLoop", "the animation loop is wall-clock playback; render one frame per seek(t)"),
    ("requestAnimationFrame", "rAF is wall-clock playback; render one frame per seek(t)"),
    ("mixer.update(", "mixer.update(delta) is wall-clock; use mixer.setTime(t)"),
    ("Date.now()", "Date.now() is wall-clock and non-deterministic"),
    ("performance.now()", "performance.now() is wall-clock and non-deterministic"),
    ("Math.random()", "unseeded Math.random() is non-deterministic; seed it or drop it"),
    ("setInterval", "timers are wall-clock; use seek(t)"),
    ("setTimeout", "timers are wall-clock; use seek(t)"),
];

/// Scan JavaScript source for banned wall-clock patterns.
///
/// Returns the list of violations found (pattern + reason). An empty list
/// means the source states no wall-clock dependency — it does not prove the
/// scene is correct, only that it does not declare one.
pub fn validate_source(js: &str) -> Vec<(String, String)> {
    BANNED_PATTERNS
        .iter()
        .filter(|(pat, _)| js.contains(pat))
        .map(|(pat, reason)| (pat.to_string(), reason.to_string()))
        .collect()
}

/// The seek contract itself: one absolute time in, one deterministic frame out.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SeekContract {
    /// Frames per second of the render.
    pub fps: u32,
    /// Total duration in milliseconds.
    pub duration_ms: u64,
}

impl SeekContract {
    pub fn new(fps: u32, duration_ms: u64) -> Result<Self> {
        if ![24, 25, 30, 60].contains(&fps) {
            return Err(DriverError::Input("fps must be 24, 25, 30, or 60".to_string()));
        }
        if duration_ms == 0 {
            return Err(DriverError::Input("duration must be > 0".to_string()));
        }
        Ok(Self { fps, duration_ms })
    }

    /// Absolute time of frame `i` (0-based), in seconds.
    pub fn time_of_frame(&self, frame: u64) -> f64 {
        frame as f64 / self.fps as f64
    }

    /// Number of frames in the render.
    pub fn frame_count(&self) -> u64 {
        self.duration_ms * self.fps as u64 / 1000
    }

    /// Frame index for absolute time `t_ms`, clamped to the last frame.
    pub fn frame_at(&self, t_ms: u64) -> u64 {
        let f = t_ms * self.fps as u64 / 1000;
        f.min(self.frame_count().saturating_sub(1))
    }
}

/// The one AnimationMixer call Lane A allows, as data.
#[derive(Debug, Clone, PartialEq)]
pub struct MixerSeek {
    pub clip_name: String,
    /// Absolute time in seconds — the argument to `mixer.setTime(t)`.
    pub t_seconds: f64,
}

impl MixerSeek {
    pub fn new(clip_name: impl Into<String>, t_seconds: f64) -> Result<Self> {
        if t_seconds < 0.0 || !t_seconds.is_finite() {
            return Err(DriverError::Input("mixer seek time must be >= 0 and finite".to_string()));
        }
        Ok(Self { clip_name: clip_name.into(), t_seconds })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wall_clock_loop_is_refused() {
        let js = r#"
            const timer = new THREE.Timer();
            timer.connect(document);
            function animate() {
              timer.update();
              cube.rotation.y += timer.getDelta();
              mixer.update(timer.getDelta());
              renderer.render(scene, camera);
            }
            renderer.setAnimationLoop(animate);
        "#;
        let bad = validate_source(js);
        assert!(bad.iter().any(|(p, _)| p == "new THREE.Timer"));
        assert!(bad.iter().any(|(p, _)| p == "timer.getDelta"));
        assert!(bad.iter().any(|(p, _)| p == "mixer.update("));
        assert!(bad.iter().any(|(p, _)| p == "setAnimationLoop"));
    }

    #[test]
    fn seekable_source_passes() {
        let js = r#"
            const t = parseFloat(new URLSearchParams(location.search).get("t") || "0");
            cube.rotation.y = t * 1.0;
            mixer.setTime(t);
            renderer.render(scene, camera);
        "#;
        assert!(validate_source(js).is_empty());
    }

    #[test]
    fn raf_and_clock_are_refused() {
        let js = "const clock = new THREE.Clock(); requestAnimationFrame(animate); const x = Date.now(); const y = Math.random();";
        let bad = validate_source(js);
        assert_eq!(bad.len(), 4);
    }

    #[test]
    fn contract_frames_and_times() {
        let c = SeekContract::new(30, 2000).unwrap();
        assert_eq!(c.frame_count(), 60);
        assert_eq!(c.time_of_frame(0), 0.0);
        assert!((c.time_of_frame(30) - 1.0).abs() < 1e-9);
        assert_eq!(c.frame_at(1000), 30);
        assert_eq!(c.frame_at(99999), 59);
        assert!(SeekContract::new(29, 1000).is_err());
        assert!(SeekContract::new(30, 0).is_err());
    }

    #[test]
    fn mixer_seek_rejects_negative_time() {
        assert!(MixerSeek::new("walk", -1.0).is_err());
        assert!(MixerSeek::new("walk", 1.5).is_ok());
    }
}
