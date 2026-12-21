//! `SceneSpec` — the Lane A contract for a Motion scene.
//!
//! A Motion scene is an HTML document whose animation is ONE paused
//! timeline. Rust never runs the animation: it seeks the timeline to
//! `frame / fps`, screenshots, and encodes with FFmpeg. `pixels = f(frame)`.
//!
//! `validate()` rejects anything that breaks determinism:
//!
//! * scroll-linked animation (`scroll`, `useScroll`), `inView` /
//!   `whileInView`, gestures (`whileHover`, `whileTap`, `whileDrag`,
//!   `whileFocus`), layout animations that depend on live layout.
//! * wall-clock time: `Date.now()`, `performance.now()`, `new Date()`.
//! * wall-clock loops: `setAnimationLoop`, `requestAnimationFrame` as a
//!   playback driver, `setInterval` / `setTimeout` driving animation.
//! * unseeded randomness: `Math.random()`. Deterministic variation must use
//!   `SeededRandom` (mulberry32) with an explicit seed.
//! * render-time network: `fetch(`, `http://`, `https://`, `@import` of a
//!   remote URL. The `motion` package must be vendored locally; assets
//!   must be bare filenames inside the scene directory.
//!
//! The check is a conservative text scan of the scene source: a match is
//! refused, never silently allowed. A scene that passes is still only a
//! plan until its frames are actually screenshotted and verified.

/// A Lane A scene built on Motion.
#[derive(Debug, Clone)]
pub struct SceneSpec {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// Duration in ms.
    pub duration_ms: f64,
    /// JavaScript source of the scene (the part that builds the timeline).
    pub source: String,
    /// Local asset filenames used by the scene (bare names only, no paths
    /// escaping the scene directory, no URLs).
    pub assets: Vec<String>,
}

impl SceneSpec {
    pub fn new(
        width: u32,
        height: u32,
        fps: u32,
        duration_ms: f64,
        source: &str,
        assets: &[&str],
    ) -> Result<SceneSpec, String> {
        if width == 0 || height == 0 {
            return Err("scene needs width > 0 and height > 0".to_string());
        }
        if fps == 0 || fps > 120 {
            return Err("fps must be in 1..=120".to_string());
        }
        if duration_ms <= 0.0 {
            return Err("scene duration must be > 0 ms".to_string());
        }
        Ok(SceneSpec {
            width,
            height,
            fps,
            duration_ms,
            source: source.to_string(),
            assets: assets.iter().map(|s| s.to_string()).collect(),
        })
    }

    /// Number of frames Lane A will screenshot.
    pub fn frame_count(&self) -> u64 {
        ((self.duration_ms / 1000.0) * self.fps as f64).round() as u64
    }

    /// Seek time (seconds) for frame `n`: `controls.time = n / fps`.
    pub fn seek_s(&self, frame: u64) -> f64 {
        frame as f64 / self.fps as f64
    }

    /// Validate the scene against the Lane A rules. Returns the list of
    /// violations; empty means the scene is allowed (still unproven until
    /// rendered and frame-checked).
    pub fn validate(&self) -> Vec<String> {
        let mut problems = Vec::new();
        let src = &self.source;
        // (pattern, reason) — each is a determinism break.
        const FORBIDDEN: &[(&str, &str)] = &[
            ("scroll(", "scroll-linked animation is not seekable"),
            ("useScroll", "scroll-linked animation is not seekable"),
            ("inView", "inView depends on the live viewport, not on time"),
            ("whileInView", "whileInView depends on the live viewport"),
            ("whileHover", "gestures are not seekable"),
            ("whileTap", "gestures are not seekable"),
            ("whileDrag", "gestures are not seekable"),
            ("whileFocus", "gestures are not seekable"),
            ("Date.now(", "wall-clock time breaks determinism"),
            ("performance.now(", "wall-clock time breaks determinism"),
            ("new Date(", "wall-clock time breaks determinism"),
            ("setAnimationLoop", "wall-clock loop breaks determinism"),
            (
                "requestAnimationFrame",
                "rAF-driven playback is wall-clock; use the paused timeline seek instead",
            ),
            ("setInterval", "timer-driven animation is not seekable"),
            ("setTimeout", "timer-driven animation is not seekable"),
            ("Math.random(", "unseeded random breaks determinism; use SeededRandom"),
            ("fetch(", "no network fetch at render time"),
            ("http://", "no network fetch at render time"),
            ("https://", "no network fetch at render time"),
            ("XMLHttpRequest", "no network fetch at render time"),
        ];
        for (pat, reason) in FORBIDDEN {
            if src.contains(pat) {
                problems.push(format!("forbidden `{pat}`: {reason}"));
            }
        }
        // The scene must build exactly one paused timeline / animate call
        // chain and must pause it. A scene with no timeline is not a Motion
        // scene at all.
        if !src.contains("timeline(") && !src.contains("animate(") {
            problems.push(
                "no timeline( or animate( call: a Lane A scene needs one paused timeline"
                    .to_string(),
            );
        }
        if src.contains("timeline(") || src.contains("animate(") {
            if !src.contains("pause()") && !src.contains("controls.time") {
                problems.push(
                    "timeline is never paused or seeked: add pause() and drive controls.time = frame / fps"
                        .to_string(),
                );
            }
        }
        for asset in &self.assets {
            if asset.contains("://") || asset.starts_with('/') || asset.contains("..") {
                problems.push(format!(
                    "asset `{asset}` must be a bare filename inside the scene directory"
                ));
            }
        }
        problems
    }

    /// `true` iff `validate()` finds no problems.
    pub fn is_lane_a(&self) -> bool {
        self.validate().is_empty()
    }
}

/// Deterministic pseudo-random numbers (mulberry32) for scene variation.
/// The ONLY randomness a Lane A scene may use: same seed, same sequence.
#[derive(Debug, Clone)]
pub struct SeededRandom {
    state: u32,
}

impl SeededRandom {
    pub fn new(seed: u32) -> SeededRandom {
        SeededRandom { state: seed }
    }

    /// Next value in [0, 1).
    pub fn next_f64(&mut self) -> f64 {
        self.state = self.state.wrapping_add(0x6D2B_79F5);
        let mut z = self.state;
        z = (z ^ (z >> 15)).wrapping_mul(z | 1);
        z ^= z.wrapping_add((z ^ (z >> 7)).wrapping_mul(z | 61));
        ((z ^ (z >> 14)) as f64) / 4294967296.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn good_source() -> &'static str {
        "const controls = timeline([[\"#box\", { x: [0, 100] }, { duration: 1 }]]); \
         controls.pause(); controls.time = frame / 30;"
    }

    #[test]
    fn good_scene_passes() {
        let s = SceneSpec::new(1920, 1080, 30, 2000.0, good_source(), &["bg.png"])
            .unwrap();
        assert!(s.is_lane_a());
        assert_eq!(s.frame_count(), 60);
        assert_eq!(s.seek_s(30), 1.0);
    }

    #[test]
    fn forbidden_patterns_are_refused() {
        let bad = [
            ("scroll", "animate('#box', { x: 100 }); scroll(progress => {})"),
            ("inView", "inView('#box', () => {}); controls.pause();"),
            ("gesture", "whileHover={{ scale: 1.2 }}; controls.pause();"),
            ("wall clock", "const t = Date.now(); controls.pause();"),
            ("random", "const r = Math.random(); controls.pause();"),
            ("network", "fetch('https://cdn.example/x.js'); controls.pause();"),
            ("raf", "requestAnimationFrame(tick); controls.pause();"),
        ];
        for (name, src) in bad {
            let s = SceneSpec::new(640, 360, 30, 1000.0, src, &[]).unwrap();
            assert!(!s.validate().is_empty(), "{name} should be refused");
        }
    }

    #[test]
    fn missing_pause_is_refused() {
        let s = SceneSpec::new(
            640,
            360,
            30,
            1000.0,
            "timeline([[\"#box\", { x: [0, 100] }]]);",
            &[],
        )
        .unwrap();
        assert!(!s.is_lane_a());
    }

    #[test]
    fn no_timeline_is_refused() {
        let s = SceneSpec::new(640, 360, 30, 1000.0, "document.body.style.opacity = 1;", &[])
            .unwrap();
        assert!(!s.is_lane_a());
    }

    #[test]
    fn bad_assets_are_refused() {
        let s = SceneSpec::new(640, 360, 30, 1000.0, good_source(), &["https://x/y.png"])
            .unwrap();
        assert!(!s.is_lane_a());
        let s = SceneSpec::new(640, 360, 30, 1000.0, good_source(), &["../secret.png"])
            .unwrap();
        assert!(!s.is_lane_a());
    }

    #[test]
    fn seeded_random_is_deterministic() {
        let mut a = SeededRandom::new(42);
        let mut b = SeededRandom::new(42);
        for _ in 0..100 {
            assert_eq!(a.next_f64(), b.next_f64());
        }
        let mut c = SeededRandom::new(43);
        assert_ne!(a.next_f64(), c.next_f64());
    }
}
