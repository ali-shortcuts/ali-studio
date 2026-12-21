//! Pencil2D-shape project data: layered drawings held by exposure,
//! a keyframed camera, timing sound, onion skin as authoring data.
//!
//! Rust-form workflow shape only — NOT a port of Pencil2D's code
//! (pencil2d/pencil, GPL-2.0-only, reference only). No Pencil2D
//! code, text, or asset was copied or consulted. Frames are
//! caller-supplied image assets; nothing here draws or rasterises.
//!
//! DEDUP at merge: the work dir's `PencilError` / `ErrorKind` are
//! dropped; the crate's single `driver_common::DriverError` is used
//! (String variants, `Cancelled` is a unit variant) via
//! `crate::rust_form::Result`.
//!
//! Ease is kept local, deliberately: there is no shared `Ease` in
//! `rust_form/mod.rs` (checked round 13), and the gsap module's
//! `Ease` has no `EaseOutIn` variant and is not `Copy`/`Eq`
//! (it carries `f64` payloads), so deduping onto it would drop a
//! variant and the `Copy`/`Eq` derives on `CameraKeyframe`.
//! Precedent: `motion`, `animejs` and `oxframe` each keep their
//! own `Ease`; no module imports `gsap::ease`. The four shared
//! curves here are the standard quadratic shapes
//! (`Linear`/`EaseIn`/`EaseOut`/`EaseInOut` match gsap
//! `None`/`Power{2,In|Out|InOut}` numerically).

use crate::driver_common::DriverError;
use crate::rust_form::Result;

// ---------------------------------------------------------------- easing

/// Camera easing set (see module doc for why this stays local).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Ease {
    #[default]
    Linear,
    EaseIn,
    EaseOut,
    EaseInOut,
    EaseOutIn,
}

impl Ease {
    /// Pure function of normalised time `t` in `[0, 1]` (clamped).
    pub fn apply(self, t: f64) -> f64 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Ease::Linear => t,
            Ease::EaseIn => t * t,
            Ease::EaseOut => 1.0 - (1.0 - t) * (1.0 - t),
            Ease::EaseInOut => {
                if t < 0.5 { 2.0 * t * t } else { 1.0 - (-2.0 * t + 2.0).powi(2) / 2.0 }
            }
            Ease::EaseOutIn => {
                if t < 0.5 {
                    (1.0 - (1.0 - 2.0 * t).powi(2)) / 2.0
                } else {
                    (1.0 + (2.0 * t - 1.0).powi(2)) / 2.0
                }
            }
        }
    }
}

// ---------------------------------------------------------------- drawings

/// A caller-supplied frame asset. Never a Pencil2D project file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DrawingRef {
    pub path: String,
}

impl DrawingRef {
    pub fn new(path: impl Into<String>) -> Result<Self> {
        let path = path.into();
        let lower = path.to_ascii_lowercase();
        if lower.ends_with(".pcl") || lower.ends_with(".pclx") {
            return Err(DriverError::Unsupported(
                "Pencil2D project files (.pcl/.pclx) are never read or parsed (GPL-2.0 reference only); supply frame images instead".into(),
            ));
        }
        let ok = [".png", ".jpg", ".jpeg", ".webp", ".bmp", ".tif", ".tiff"]
            .iter()
            .any(|ext| lower.ends_with(ext));
        if path.trim().is_empty() || !ok {
            return Err(DriverError::Input(format!(
                "drawing asset must be a caller-supplied still image (png/jpg/jpeg/webp/bmp/tif/tiff): {path:?}"
            )));
        }
        Ok(Self { path })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keyframe {
    pub start_frame: u32,
    /// Frames this drawing holds: visible on
    /// `[start_frame, start_frame + exposure)`. Must be >= 1.
    pub exposure: u32,
    pub drawing: DrawingRef,
}

impl Keyframe {
    pub fn new(start_frame: u32, exposure: u32, drawing: DrawingRef) -> Result<Self> {
        if exposure == 0 {
            return Err(DriverError::Input(
                "exposure rule: exposure must be >= 1 frame (0 is invalid)".into(),
            ));
        }
        Ok(Self { start_frame, exposure, drawing })
    }
    pub fn end_frame(&self) -> u32 {
        self.start_frame.saturating_add(self.exposure)
    }
    pub fn contains(&self, frame: u32) -> bool {
        frame >= self.start_frame && frame < self.end_frame()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrawingKind {
    Bitmap,
    /// Accepted as data; rasterisation refused (vector engine is
    /// work-in-progress upstream and Ali Studio has no rasteriser).
    Vector,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DrawingLayer {
    pub name: String,
    pub kind: DrawingKind,
    pub visible: bool,
    pub keyframes: Vec<Keyframe>,
}

impl DrawingLayer {
    pub fn new(name: impl Into<String>, kind: DrawingKind, keyframes: Vec<Keyframe>) -> Result<Self> {
        let layer = Self { name: name.into(), kind, visible: true, keyframes };
        layer.validate()?;
        Ok(layer)
    }

    pub fn validate(&self) -> Result<()> {
        if self.name.trim().is_empty() {
            return Err(DriverError::Input("drawing layer name must not be empty".into()));
        }
        for kf in &self.keyframes {
            if kf.exposure == 0 {
                return Err(DriverError::Input(format!(
                    "exposure rule: layer {:?} keyframe at {} has exposure 0",
                    self.name, kf.start_frame
                )));
            }
        }
        for pair in self.keyframes.windows(2) {
            let (a, b) = (&pair[0], &pair[1]);
            if b.start_frame < a.start_frame {
                return Err(DriverError::Input(format!(
                    "keyframes on layer {:?} must be sorted by start_frame",
                    self.name
                )));
            }
            if b.start_frame < a.end_frame() {
                return Err(DriverError::Input(format!(
                    "no-overlap rule: layer {:?} keyframes at {} (exposure {}) and {} overlap",
                    self.name, a.start_frame, a.exposure, b.start_frame
                )));
            }
        }
        Ok(())
    }

    /// Pure function of frame: the drawing held at `frame`, or `None`
    /// for a gap (transparent range — not an error).
    pub fn drawing_at(&self, frame: u32) -> Option<&Keyframe> {
        self.keyframes.iter().find(|kf| kf.contains(frame))
    }

    pub fn end_frame(&self) -> u32 {
        self.keyframes.iter().map(Keyframe::end_frame).max().unwrap_or(0)
    }
}

// ---------------------------------------------------------------- camera

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CameraTransform {
    pub translate: (f64, f64),
    pub rotate_deg: f64,
    pub scale: f64,
}

impl Default for CameraTransform {
    fn default() -> Self {
        Self { translate: (0.0, 0.0), rotate_deg: 0.0, scale: 1.0 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CameraKeyframe {
    pub frame: u32,
    pub transform: CameraTransform,
    /// Easing towards the *next* keyframe.
    pub ease: Ease,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct CameraLayer {
    pub keyframes: Vec<CameraKeyframe>,
}

impl CameraLayer {
    pub fn new(keyframes: Vec<CameraKeyframe>) -> Result<Self> {
        let layer = Self { keyframes };
        layer.validate()?;
        Ok(layer)
    }

    pub fn validate(&self) -> Result<()> {
        for kf in &self.keyframes {
            let t = &kf.transform;
            if !t.translate.0.is_finite() || !t.translate.1.is_finite() || !t.rotate_deg.is_finite() {
                return Err(DriverError::Input("camera transform values must be finite".into()));
            }
            if !t.scale.is_finite() || t.scale <= 0.0 {
                return Err(DriverError::Input("camera scale (zoom) must be > 0".into()));
            }
        }
        for pair in self.keyframes.windows(2) {
            if pair[1].frame <= pair[0].frame {
                return Err(DriverError::Input(
                    "camera keyframes must be strictly increasing by frame".into(),
                ));
            }
        }
        Ok(())
    }

    /// Pure function of frame. Before the first keyframe the first
    /// value holds; after the last, the last holds; between two, the
    /// starting keyframe's easing interpolates. No keyframes =
    /// identity transform.
    pub fn camera_at(&self, frame: u32) -> CameraTransform {
        let Some(first) = self.keyframes.first() else {
            return CameraTransform::default();
        };
        if frame <= first.frame {
            return first.transform;
        }
        let last = self.keyframes.last().expect("non-empty");
        if frame >= last.frame {
            return last.transform;
        }
        let idx = self
            .keyframes
            .windows(2)
            .position(|w| frame >= w[0].frame && frame < w[1].frame)
            .expect("frame between first and last");
        let (a, b) = (&self.keyframes[idx], &self.keyframes[idx + 1]);
        let t = (frame - a.frame) as f64 / (b.frame - a.frame) as f64;
        let e = a.ease.apply(t);
        let lerp = |x: f64, y: f64| x + (y - x) * e;
        CameraTransform {
            translate: (
                lerp(a.transform.translate.0, b.transform.translate.0),
                lerp(a.transform.translate.1, b.transform.translate.1),
            ),
            rotate_deg: lerp(a.transform.rotate_deg, b.transform.rotate_deg),
            scale: lerp(a.transform.scale, b.transform.scale),
        }
    }
}

// ---------------------------------------------------------------- sound / onion

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SoundClip {
    pub start_frame: u32,
    /// Caller-supplied MP3/WAV path, recorded as data, never executed.
    pub path: String,
}

impl SoundClip {
    pub fn new(start_frame: u32, path: impl Into<String>) -> Result<Self> {
        let path = path.into();
        let lower = path.to_ascii_lowercase();
        if !(lower.ends_with(".mp3") || lower.ends_with(".wav")) {
            return Err(DriverError::Input(format!(
                "sound clip must be a caller-supplied MP3/WAV file: {path:?}"
            )));
        }
        Ok(Self { start_frame, path })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SoundLayer {
    pub clips: Vec<SoundClip>,
}

/// Authoring-only display data. Never affects rendered frames and
/// never appears in an export plan.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OnionSkin {
    pub prev: u32,
    pub next: u32,
    pub opacity: f64,
}

impl OnionSkin {
    pub fn new(prev: u32, next: u32, opacity: f64) -> Result<Self> {
        if prev > 60 || next > 60 {
            return Err(DriverError::Input(
                "onion skin shows at most 60 neighbouring keyframes".into(),
            ));
        }
        if !(0.0..=1.0).contains(&opacity) {
            return Err(DriverError::Input(
                "onion skin opacity must be within 0.0..=1.0".into(),
            ));
        }
        Ok(Self { prev, next, opacity })
    }
}

// ---------------------------------------------------------------- project

#[derive(Debug, Clone, PartialEq)]
pub enum Layer {
    Drawing(DrawingLayer),
    Camera(CameraLayer),
    Sound(SoundLayer),
}

#[derive(Debug, Clone, PartialEq)]
pub struct PencilProject {
    pub fps: u32,
    /// Visible rectangle; Pencil2D's default field is 800x600.
    pub camera_field: (u32, u32),
    /// Ordered bottom -> top.
    pub layers: Vec<Layer>,
    pub onion_skin: Option<OnionSkin>,
}

impl Default for PencilProject {
    fn default() -> Self {
        Self { fps: 12, camera_field: (800, 600), layers: Vec::new(), onion_skin: None }
    }
}

/// One output frame as data: stacked visible drawings + camera.
#[derive(Debug, Clone, PartialEq)]
pub struct FrameState {
    pub frame: u32,
    /// (layer name, drawing path), bottom -> top.
    pub drawings: Vec<(String, String)>,
    pub camera: CameraTransform,
}

impl PencilProject {
    pub fn duration_frames(&self) -> u32 {
        self.layers
            .iter()
            .map(|l| match l {
                Layer::Drawing(d) => d.end_frame(),
                Layer::Camera(c) => c.keyframes.last().map(|k| k.frame + 1).unwrap_or(0),
                Layer::Sound(_) => 0,
            })
            .max()
            .unwrap_or(0)
    }

    pub fn duration_ms(&self) -> u64 {
        if self.fps == 0 {
            return 0;
        }
        self.duration_frames() as u64 * 1000 / self.fps as u64
    }

    pub fn validate(&self) -> Result<()> {
        if self.fps == 0 || self.fps > 240 {
            return Err(DriverError::Input("fps must be within 1..=240".into()));
        }
        if self.camera_field.0 == 0 || self.camera_field.1 == 0 {
            return Err(DriverError::Input("camera field dimensions must be > 0".into()));
        }
        let mut cameras = 0;
        for layer in &self.layers {
            match layer {
                Layer::Drawing(d) => d.validate()?,
                Layer::Camera(c) => {
                    cameras += 1;
                    c.validate()?;
                }
                Layer::Sound(s) => {
                    for clip in &s.clips {
                        if self.duration_frames() > 0 && clip.start_frame >= self.duration_frames() {
                            return Err(DriverError::Input(format!(
                                "sound clip {:?} starts at frame {}, outside the {}-frame project",
                                clip.path,
                                clip.start_frame,
                                self.duration_frames()
                            )));
                        }
                    }
                }
            }
        }
        if cameras > 1 {
            return Err(DriverError::Input("a project has at most one camera layer".into()));
        }
        Ok(())
    }

    fn camera_layer(&self) -> Option<&CameraLayer> {
        self.layers.iter().find_map(|l| match l {
            Layer::Camera(c) => Some(c),
            _ => None,
        })
    }

    /// Pure function of frame (Lane A `seek(t)` contract): the same
    /// frame always yields the same state; no playback state.
    pub fn frame_state(&self, frame: u32) -> Result<FrameState> {
        if frame >= self.duration_frames() {
            return Err(DriverError::Input(format!(
                "frame {frame} is outside the {}-frame project",
                self.duration_frames()
            )));
        }
        let drawings = self
            .layers
            .iter()
            .filter_map(|l| match l {
                Layer::Drawing(d) if d.visible => {
                    d.drawing_at(frame).map(|kf| (d.name.clone(), kf.drawing.path.clone()))
                }
                _ => None,
            })
            .collect();
        let camera = self
            .camera_layer()
            .map(|c| c.camera_at(frame))
            .unwrap_or_default();
        Ok(FrameState { frame, drawings, camera })
    }

    pub(crate) fn visible_vector_layers(&self) -> Vec<&str> {
        self.layers
            .iter()
            .filter_map(|l| match l {
                Layer::Drawing(d)
                    if d.visible && d.kind == DrawingKind::Vector && !d.keyframes.is_empty() =>
                {
                    Some(d.name.as_str())
                }
                _ => None,
            })
            .collect()
    }

    pub(crate) fn sound_clips(&self) -> Vec<&SoundClip> {
        self.layers
            .iter()
            .flat_map(|l| match l {
                Layer::Sound(s) => s.clips.iter().collect::<Vec<_>>(),
                _ => Vec::new(),
            })
            .collect()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn kf(start: u32, exposure: u32, path: &str) -> Keyframe {
        Keyframe::new(start, exposure, DrawingRef::new(path).unwrap()).unwrap()
    }

    pub(crate) fn bitmap(name: &str, kfs: Vec<Keyframe>) -> Layer {
        Layer::Drawing(DrawingLayer::new(name, DrawingKind::Bitmap, kfs).unwrap())
    }

    pub(crate) fn project() -> PencilProject {
        PencilProject {
            fps: 12,
            camera_field: (800, 600),
            layers: vec![
                bitmap("bg", vec![kf(0, 24, "bg.png")]),
                bitmap("hero", vec![kf(0, 6, "a.png"), kf(6, 6, "b.png"), kf(18, 6, "c.png")]),
                Layer::Camera(
                    CameraLayer::new(vec![
                        CameraKeyframe {
                            frame: 0,
                            transform: CameraTransform::default(),
                            ease: Ease::EaseInOut,
                        },
                        CameraKeyframe {
                            frame: 24,
                            transform: CameraTransform {
                                translate: (100.0, 0.0),
                                rotate_deg: 0.0,
                                scale: 2.0,
                            },
                            ease: Ease::Linear,
                        },
                    ])
                    .unwrap(),
                ),
                Layer::Sound(SoundLayer {
                    clips: vec![SoundClip::new(0, "voice.wav").unwrap()],
                }),
            ],
            onion_skin: Some(OnionSkin::new(1, 1, 0.5).unwrap()),
        }
    }

    #[test]
    fn exposure_holds_then_gap_is_none() {
        let p = project();
        let hero = match &p.layers[1] {
            Layer::Drawing(d) => d,
            _ => unreachable!(),
        };
        assert_eq!(hero.drawing_at(0).unwrap().drawing.path, "a.png");
        assert_eq!(hero.drawing_at(5).unwrap().drawing.path, "a.png");
        assert_eq!(hero.drawing_at(6).unwrap().drawing.path, "b.png");
        assert!(hero.drawing_at(12).is_none(), "gap is transparent, not an error");
        assert_eq!(hero.drawing_at(23).unwrap().drawing.path, "c.png");
        assert!(hero.drawing_at(24).is_none());
    }

    #[test]
    fn exposure_zero_is_input() {
        let err = Keyframe::new(0, 0, DrawingRef::new("a.png").unwrap()).unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }

    #[test]
    fn overlapping_keyframes_are_input() {
        let err = DrawingLayer::new(
            "x",
            DrawingKind::Bitmap,
            vec![kf(0, 10, "a.png"), kf(5, 10, "b.png")],
        )
        .unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
        assert!(err.message().contains("no-overlap"));
    }

    #[test]
    fn unsorted_keyframes_are_input() {
        let err = DrawingLayer::new(
            "x",
            DrawingKind::Bitmap,
            vec![kf(10, 2, "a.png"), kf(0, 2, "b.png")],
        )
        .unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }

    #[test]
    fn pcl_drawing_is_unsupported() {
        assert_eq!(DrawingRef::new("scene.pclx").unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(DrawingRef::new("notes.txt").unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn camera_holds_and_interpolates_with_starting_ease() {
        let p = project();
        let cam = p.camera_layer().unwrap();
        assert_eq!(cam.camera_at(0).scale, 1.0);
        // frame 12 is halfway; EaseInOut(0.5) = 0.5
        let mid = cam.camera_at(12);
        assert!((mid.translate.0 - 50.0).abs() < 1e-9);
        assert!((mid.scale - 1.5).abs() < 1e-9);
        assert_eq!(cam.camera_at(24).scale, 2.0);
        assert_eq!(cam.camera_at(999).scale, 2.0, "last value holds");
    }

    #[test]
    fn camera_before_first_holds_and_empty_is_identity() {
        let cam = CameraLayer::new(vec![CameraKeyframe {
            frame: 10,
            transform: CameraTransform { translate: (5.0, 5.0), rotate_deg: 90.0, scale: 3.0 },
            ease: Ease::Linear,
        }])
        .unwrap();
        assert_eq!(cam.camera_at(0).scale, 3.0);
        assert_eq!(CameraLayer::default().camera_at(7), CameraTransform::default());
    }

    #[test]
    fn camera_bad_scale_is_input() {
        let err = CameraLayer::new(vec![CameraKeyframe {
            frame: 0,
            transform: CameraTransform { translate: (0.0, 0.0), rotate_deg: 0.0, scale: 0.0 },
            ease: Ease::Linear,
        }])
        .unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }

    #[test]
    fn easing_endpoints_and_midpoints() {
        for ease in [Ease::Linear, Ease::EaseIn, Ease::EaseOut, Ease::EaseInOut, Ease::EaseOutIn] {
            assert_eq!(ease.apply(0.0), 0.0);
            assert_eq!(ease.apply(1.0), 1.0);
        }
        assert!(Ease::EaseIn.apply(0.5) < 0.5);
        assert!(Ease::EaseOut.apply(0.5) > 0.5);
        assert!((Ease::EaseInOut.apply(0.5) - 0.5).abs() < 1e-9);
        assert_eq!(Ease::Linear.apply(2.0), 1.0, "clamped");
    }

    #[test]
    fn duration_is_max_keyframe_end() {
        let p = project();
        assert_eq!(p.duration_frames(), 25, "camera keyframe at 24 extends to 25");
        assert_eq!(p.duration_ms(), 25 * 1000 / 12);
        p.validate().unwrap();
    }

    #[test]
    fn frame_state_stacks_visible_drawings() {
        let p = project();
        let s = p.frame_state(3).unwrap();
        assert_eq!(
            s.drawings,
            vec![
                ("bg".to_string(), "bg.png".to_string()),
                ("hero".to_string(), "a.png".to_string())
            ]
        );
        let gap = p.frame_state(13).unwrap();
        assert_eq!(gap.drawings.len(), 1, "hero gap leaves only bg");
        assert_eq!(p.frame_state(25).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn hidden_layer_is_not_in_frame_state() {
        let mut p = project();
        if let Layer::Drawing(d) = &mut p.layers[1] {
            d.visible = false;
        }
        assert_eq!(p.frame_state(3).unwrap().drawings.len(), 1);
    }

    #[test]
    fn onion_skin_limits() {
        assert!(OnionSkin::new(60, 60, 0.15).is_ok());
        assert_eq!(OnionSkin::new(61, 0, 0.5).unwrap_err().mcp_kind(), "input");
        assert_eq!(OnionSkin::new(1, 1, 1.5).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn sound_clip_extension_and_range() {
        assert_eq!(SoundClip::new(0, "song.flac").unwrap_err().mcp_kind(), "input");
        let mut p = project();
        p.layers.push(Layer::Sound(SoundLayer {
            clips: vec![SoundClip::new(999, "late.mp3").unwrap()],
        }));
        assert_eq!(p.validate().unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn two_cameras_are_input() {
        let mut p = project();
        p.layers.push(Layer::Camera(CameraLayer::default()));
        assert_eq!(p.validate().unwrap_err().mcp_kind(), "input");
    }
}
