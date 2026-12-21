//! The lottie-web player shape: load, seek, render — Lane A contract.
//!
//! Re-expression of the player's control surface from the README and
//! `index.d.ts` (v5.13.0):
//!
//! ```js
//! animation.goToAndStop(value, isFrame) // frame number if isFrame, else seconds
//! animation.goToAndPlay(value, isFrame)
//! animation.play() / pause() / stop()
//! animation.setSpeed(speed) / setDirection(1 | -1)
//! animation.getDuration(inFrames)
//! ```
//!
//! Ali Studio's Lane A uses exactly one of these: `goToAndStop(frame,
//! true)` with `autoplay: false`. `setSubframe(false)` keeps output
//! frame-exact at the document's own fps.

use super::doc::LottieDoc;
use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// Which shipped build the player uses.
///
/// Only the light builds are safe for untrusted JSON: the full build
/// contains one `eval(` (ExpressionManager.js:440) that executes After
/// Effects expressions embedded in the document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Build {
    /// `lottie_light.js` (svg), `lottie_light_canvas.js`, `lottie_light_html.js`.
    /// Zero `eval(` in the shipped bundle. The only build for untrusted JSON.
    Light,
    /// `lottie.js` and friends. Executes embedded expressions via `eval(`.
    /// Refused for untrusted JSON; refused outright in this form — a full
    /// build render needs a reviewed, owner-authored document, which this
    /// module cannot verify by itself.
    Full,
}

impl Build {
    /// File name of the shipped bundle for a renderer.
    pub fn bundle_file(&self, renderer: Renderer) -> &'static str {
        match (self, renderer) {
            (Build::Light, Renderer::Svg) => "lottie_light.js",
            (Build::Light, Renderer::Canvas) => "lottie_light_canvas.js",
            (Build::Light, Renderer::Html) => "lottie_light_html.js",
            (Build::Full, Renderer::Svg) => "lottie.js",
            (Build::Full, Renderer::Canvas) => "lottie_canvas.js",
            (Build::Full, Renderer::Html) => "lottie_html.js",
        }
    }
}

/// lottie-web renderers: `svg` (default, most faithful), `canvas`
/// (faster), `html`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Renderer {
    Svg,
    Canvas,
    Html,
}

/// Player lifecycle. A player never plays wall-clock time: every frame is
/// produced by an explicit `goToAndStop(frame, true)` seek.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerState {
    Unloaded,
    Loaded,
    Seeking,
    Rendered,
}

/// The player: a loaded document plus the seek position.
#[derive(Debug, Clone)]
pub struct Player {
    pub doc: LottieDoc,
    pub build: Build,
    pub renderer: Renderer,
    /// `setSubframe(false)` keeps output frame-exact; default true in the
    /// player interpolates between frames.
    pub subframe: bool,
    pub state: PlayerState,
    /// Current raw frame (`ip`-relative position the player is showing).
    pub current_frame: f64,
}

impl Player {
    /// Load a document into the player.
    ///
    /// Rules enforced here, not at render time:
    /// * a document with expressions may NOT load under a light build
    ///   silently — it loads, but is flagged, and `seek` refuses: the
    ///   light build has no expression engine, so the output would be
    ///   wrong, not merely degraded;
    /// * a document with remote assets is refused outright (Lane A
    ///   forbids render-time network fetches);
    /// * a full build is refused outright in this form (see `Build::Full`).
    pub fn load(doc: LottieDoc, build: Build, renderer: Renderer) -> Result<Player> {
        if doc.has_remote_assets {
            return Err(DriverError::Input(
                "lottie document references remote assets; vendor them locally first".to_string(),
            ));
        }
        if build == Build::Full {
            return Err(DriverError::Unsupported(
                "full lottie build refused: it executes embedded expressions via eval(); \
                 use a light build, or have the owner review the document and render it \
                 outside this form".to_string(),
            ));
        }
        if doc.has_expressions {
            return Err(DriverError::Unsupported(
                "lottie document contains After Effects expressions; the light build has \
                 no expression engine, so it cannot render them faithfully".to_string(),
            ));
        }
        Ok(Player {
            current_frame: doc.in_point,
            doc,
            build,
            renderer,
            subframe: false,
            state: PlayerState::Loaded,
        })
    }

    /// Total frames, as the player reports via `getDuration(true)`.
    pub fn total_frames(&self) -> f64 {
        self.doc.total_frames()
    }

    /// `goToAndStop(value, isFrame)` — the Lane A seek.
    ///
    /// * `is_frame = true`: `value` is a frame number.
    /// * `is_frame = false`: `value` is seconds; converted with
    ///   `frame = seconds * fps` (the player's `frameModifier`).
    /// Out-of-range seeks are refused; a frame number that is not a
    /// whole frame is refused when `subframe` is false (frame-exact mode).
    pub fn go_to_and_stop(&mut self, value: f64, is_frame: bool) -> Result<f64> {
        if self.state == PlayerState::Unloaded {
            return Err(DriverError::Input("player has no document loaded".to_string()));
        }
        let frame = if is_frame {
            value
        } else {
            value * self.doc.fps
        };
        let frame = frame + self.doc.in_point;
        if frame < self.doc.in_point || frame >= self.doc.out_point {
            return Err(DriverError::Input(format!(
                "seek frame {frame} is outside the document range [{}..{})",
                self.doc.in_point, self.doc.out_point
            )));
        }
        if !self.subframe && frame.fract() != 0.0 {
            return Err(DriverError::Input(format!(
                "seek frame {frame} is not a whole frame; enable subframe or seek whole frames"
            )));
        }
        self.current_frame = frame;
        self.state = PlayerState::Seeking;
        Ok(frame)
    }

    /// `goToAndPlay(value, isFrame)` — refused: Lane A never plays
    /// wall-clock time; every frame comes from an explicit seek.
    pub fn go_to_and_play(&mut self, _value: f64, _is_frame: bool) -> Result<()> {
        Err(DriverError::Unsupported(
            "goToAndPlay refused: Lane A renders by explicit goToAndStop seeks, never by playing".to_string(),
        ))
    }

    /// `setSpeed` — refused: speed changes break the `pixels = f(frame)`
    /// contract (a frame must always mean the same pixels).
    pub fn set_speed(&mut self, _speed: f64) -> Result<()> {
        Err(DriverError::Unsupported(
            "setSpeed refused: Lane A requires one frame to always mean the same pixels".to_string(),
        ))
    }

    /// `playSegments` — refused: segments are wall-clock playback, not seeks.
    pub fn play_segments(&mut self) -> Result<()> {
        Err(DriverError::Unsupported(
            "playSegments refused: Lane A renders by explicit goToAndStop seeks".to_string(),
        ))
    }

    /// Mark the current seek as rendered (a screenshot was taken).
    pub fn mark_rendered(&mut self) {
        self.state = PlayerState::Rendered;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::doc::LottieDoc;

    fn doc() -> LottieDoc {
        LottieDoc::parse(super::super::doc::MINIMAL_JSON).unwrap()
    }

    #[test]
    fn load_light_build_ok() {
        let p = Player::load(doc(), Build::Light, Renderer::Svg).unwrap();
        assert_eq!(p.state, PlayerState::Loaded);
        assert_eq!(p.build.bundle_file(Renderer::Svg), "lottie_light.js");
        assert_eq!(p.total_frames(), 60.0);
    }

    #[test]
    fn light_canvas_and_html_bundle_names() {
        let p = Player::load(doc(), Build::Light, Renderer::Canvas).unwrap();
        assert_eq!(p.build.bundle_file(Renderer::Canvas), "lottie_light_canvas.js");
        assert_eq!(p.build.bundle_file(Renderer::Html), "lottie_light_html.js");
    }

    #[test]
    fn full_build_refused() {
        let err = Player::load(doc(), Build::Full, Renderer::Svg).unwrap_err();
        assert!(matches!(err, DriverError::Unsupported(_)));
    }

    #[test]
    fn expression_document_refused_under_light() {
        let json = r#"{"v": "5.7.4", "fr": 30, "ip": 0, "op": 60, "w": 640, "h": 360,
            "layers": [{"ks": {"o": {"a": 1, "k": [{"t": 0, "s": [100], "x": "effect('Slider')"}]}}}]}"#;
        let d = LottieDoc::parse(json).unwrap();
        let err = Player::load(d, Build::Light, Renderer::Svg).unwrap_err();
        assert!(matches!(err, DriverError::Unsupported(_)));
    }

    #[test]
    fn remote_asset_document_refused() {
        let json = r#"{"v": "5.7.4", "fr": 30, "ip": 0, "op": 60, "w": 640, "h": 360,
            "assets": [{"id": "img_0", "p": "https://example.com/a.png"}]}"#;
        let d = LottieDoc::parse(json).unwrap();
        let err = Player::load(d, Build::Light, Renderer::Svg).unwrap_err();
        assert!(matches!(err, DriverError::Input(_)));
    }

    #[test]
    fn seek_by_frame() {
        let mut p = Player::load(doc(), Build::Light, Renderer::Svg).unwrap();
        assert_eq!(p.go_to_and_stop(30.0, true).unwrap(), 30.0);
        assert_eq!(p.state, PlayerState::Seeking);
    }

    #[test]
    fn seek_by_seconds_converts_with_fps() {
        let mut p = Player::load(doc(), Build::Light, Renderer::Svg).unwrap();
        assert_eq!(p.go_to_and_stop(1.0, false).unwrap(), 30.0);
    }

    #[test]
    fn seek_out_of_range_refused() {
        let mut p = Player::load(doc(), Build::Light, Renderer::Svg).unwrap();
        assert!(p.go_to_and_stop(60.0, true).is_err());
        assert!(p.go_to_and_stop(-1.0, true).is_err());
    }

    #[test]
    fn fractional_frame_refused_when_subframe_off() {
        let mut p = Player::load(doc(), Build::Light, Renderer::Svg).unwrap();
        assert!(p.go_to_and_stop(30.5, true).is_err());
        p.subframe = true;
        assert_eq!(p.go_to_and_stop(30.5, true).unwrap(), 30.5);
    }

    #[test]
    fn play_and_speed_refused() {
        let mut p = Player::load(doc(), Build::Light, Renderer::Svg).unwrap();
        assert!(matches!(
            p.go_to_and_play(0.0, true).unwrap_err(),
            DriverError::Unsupported(_)
        ));
        assert!(matches!(
            p.set_speed(2.0).unwrap_err(),
            DriverError::Unsupported(_)
        ));
        assert!(matches!(
            p.play_segments().unwrap_err(),
            DriverError::Unsupported(_)
        ));
    }
}
