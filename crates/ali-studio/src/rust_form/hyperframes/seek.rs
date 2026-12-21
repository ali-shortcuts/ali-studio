//! Seekable animation adapters, in Rust form.
//!
//! From the README: "Use GSAP, CSS, Lottie, Three.js, Anime.js, WAAPI,
//! or your own frame adapter for seekable animation." The contract is
//! one rule: pixels are a pure function of time — the page exposes a
//! seek (`window.__timelines.<id>` for a paused GSAP timeline, or a
//! `window.seek(t)`), the renderer calls it per frame, never plays in
//! real time. Anything driven by the wall clock (requestAnimationFrame
//! loops, timers, `Date.now()`, unseeded random) breaks deterministic
//! rendering and is refused.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// Animation runtimes HyperFrames adapters support (README, "How It
/// Works" + "Why HyperFrames?"). The names are the README's own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AdapterKind {
    /// GSAP paused timeline, registered as `window.__timelines.<id>`.
    Gsap,
    /// CSS animations driven by a seek (animation-play-state / offset).
    Css,
    /// Lottie (lottie-web / Skottie) via `goToAndStop` / `seekFrame`.
    Lottie,
    /// Three.js scene rendered for a given time `t`.
    ThreeJs,
    /// Anime.js timeline, paused and seeked.
    AnimeJs,
    /// Web Animations API, paused and seeked.
    Waapi,
    /// A custom frame adapter: the page defines `window.seek(t)`.
    Custom,
}

impl AdapterKind {
    pub fn name(self) -> &'static str {
        match self {
            AdapterKind::Gsap => "gsap",
            AdapterKind::Css => "css",
            AdapterKind::Lottie => "lottie",
            AdapterKind::ThreeJs => "three.js",
            AdapterKind::AnimeJs => "anime.js",
            AdapterKind::Waapi => "waapi",
            AdapterKind::Custom => "custom",
        }
    }

    pub fn from_name(name: &str) -> Result<Self> {
        match name {
            "gsap" => Ok(AdapterKind::Gsap),
            "css" => Ok(AdapterKind::Css),
            "lottie" => Ok(AdapterKind::Lottie),
            "three.js" | "threejs" | "three" => Ok(AdapterKind::ThreeJs),
            "anime.js" | "animejs" | "anime" => Ok(AdapterKind::AnimeJs),
            "waapi" | "web-animations" => Ok(AdapterKind::Waapi),
            "custom" => Ok(AdapterKind::Custom),
            other => Err(DriverError::Input(format!(
                "unknown animation adapter '{other}': HyperFrames supports gsap, css, lottie, three.js, anime.js, waapi, custom"
            ))),
        }
    }
}

/// One seekable animation bound to a composition: which runtime drives
/// which timeline, and how the renderer seeks it.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SeekAdapter {
    pub kind: AdapterKind,
    /// GSAP timeline id (`window.__timelines.<id>`), when kind is Gsap.
    pub timeline_id: Option<String>,
    /// True when the animation is a pure function of `t` (paused
    /// timeline / seek API). False = wall-clock driven, refused.
    pub seekable: bool,
    /// True when the adapter fetches anything at render time (the
    /// README example loads GSAP from a CDN — Lane A forbids that;
    /// the runtime must be vendored locally).
    pub fetches_at_render: bool,
}

impl SeekAdapter {
    pub fn new(kind: AdapterKind) -> Self {
        Self {
            kind,
            timeline_id: None,
            seekable: true,
            fetches_at_render: false,
        }
    }

    pub fn with_timeline(mut self, id: impl Into<String>) -> Self {
        self.timeline_id = Some(id.into());
        self
    }

    /// The seek contract, checked before any render.
    pub fn validate(&self) -> Result<()> {
        if !self.seekable {
            return Err(DriverError::Unsupported(format!(
                "{} animation is wall-clock driven (rAF loop, timer, Date.now): \
                 deterministic rendering requires a pure seek(t)",
                self.kind.name()
            )));
        }
        if self.fetches_at_render {
            return Err(DriverError::Unsupported(format!(
                "{} adapter fetches at render time (e.g. a CDN script tag): \
                 Lane A is offline-only; vendor the runtime locally",
                self.kind.name()
            )));
        }
        if self.kind == AdapterKind::Gsap && self.timeline_id.as_deref().unwrap_or("").is_empty()
        {
            return Err(DriverError::Input(
                "a GSAP adapter needs a timeline id (window.__timelines.<id>)".to_string(),
            ));
        }
        Ok(())
    }

    /// The seek call the renderer makes for time `t`, as a string the
    /// caller can execute in the page. Pure data — no JS is run here.
    pub fn seek_call(&self, t: f64) -> Result<String> {
        self.validate()?;
        Ok(match self.kind {
            AdapterKind::Gsap => format!(
                "window.__timelines.{}.seek({:.6})",
                self.timeline_id.as_deref().unwrap_or(""),
                t
            ),
            AdapterKind::Lottie => format!("anim.goToAndStop({:.6}, true)", t),
            AdapterKind::Custom => format!("window.seek({:.6})", t),
            AdapterKind::Css => format!("document.documentElement.style.setProperty('--t', '{:.6}')", t),
            AdapterKind::ThreeJs => format!("renderScene({:.6})", t),
            AdapterKind::AnimeJs => format!("animeTimeline.seek({:.3})", t * 1000.0),
            AdapterKind::Waapi => format!("animation.currentTime = {:.3}", t * 1000.0),
        })
    }
}

/// Determinism check, same shape as frame-motion's: capture the same
/// time twice; the two frame hashes must be identical, otherwise the
/// scene leaks state between frames. The capture function is supplied
/// by the caller so this stays testable without a browser.
pub fn determinism_check<F>(t: f64, mut capture: F) -> Result<bool>
where
    F: FnMut(f64) -> Result<String>,
{
    let first = capture(t)?;
    let second = capture(t)?;
    if first == second {
        Ok(true)
    } else {
        Err(DriverError::NotMeasured(format!(
            "scene is not deterministic at t={t}: two captures differ"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adapter_names_round_trip() {
        for name in ["gsap", "css", "lottie", "three.js", "anime.js", "waapi", "custom"] {
            assert_eq!(AdapterKind::from_name(name).unwrap().name(), name);
        }
        assert!(AdapterKind::from_name("scrolltrigger").is_err());
    }

    #[test]
    fn gsap_needs_timeline_id() {
        let a = SeekAdapter::new(AdapterKind::Gsap);
        assert_eq!(a.validate().unwrap_err().mcp_kind(), "input");
        let a = SeekAdapter::new(AdapterKind::Gsap).with_timeline("launch");
        assert!(a.validate().is_ok());
        assert!(a.seek_call(1.0).unwrap().contains("__timelines.launch"));
    }

    #[test]
    fn wall_clock_adapter_refused() {
        let mut a = SeekAdapter::new(AdapterKind::ThreeJs);
        a.seekable = false;
        assert_eq!(a.validate().unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn cdn_fetch_refused() {
        // The README example loads GSAP from jsdelivr. Lane A forbids it.
        let mut a = SeekAdapter::new(AdapterKind::Gsap).with_timeline("launch");
        a.fetches_at_render = true;
        assert_eq!(a.validate().unwrap_err().mcp_kind(), "unsupported");
    }

    #[test]
    fn seek_calls_are_pure_data() {
        let lottie = SeekAdapter::new(AdapterKind::Lottie);
        assert_eq!(lottie.seek_call(0.5).unwrap(), "anim.goToAndStop(0.500000, true)");
        let custom = SeekAdapter::new(AdapterKind::Custom);
        assert_eq!(custom.seek_call(2.0).unwrap(), "window.seek(2.000000)");
    }

    #[test]
    fn determinism_passes_on_stable_capture() {
        let ok = determinism_check(1.3, |t| Ok(format!("frame-{t}"))).unwrap();
        assert!(ok);
    }

    #[test]
    fn determinism_fails_on_leaking_capture() {
        let mut n = 0;
        let r = determinism_check(1.3, |_t| {
            n += 1;
            Ok(format!("frame-{n}"))
        });
        assert_eq!(r.unwrap_err().mcp_kind(), "not_measured");
    }
}
