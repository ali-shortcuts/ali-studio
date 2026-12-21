//! Multi-round A (2026-12-16): drawing / frame animation.
//!
//! A small native-Rust 2D drawing model + rasteriser: brush strokes
//! (polyline with round caps/joins), lines, rectangles, ellipses and
//! polygons in normalised canvas coordinates, onion-skin compositing
//! of neighbouring frames, PNG-sequence export and MP4 render via
//! the shared `render_frames` path (the same renderer the animation
//! shapes' `execute_real` uses). `shape-render` additionally feeds
//! the exported frames into an existing animation shape
//! (pencil2d/krita-animation/opentoonz/...) through the catalog
//! dispatch with `execute_real`, merging caller shape-spec fields.
//!
//! Honesty labels: rasterisation is a CPU distance-field painter
//! with 2x supersampling (no GPU, no pressure/tilt, no layers or
//! blending modes beyond straight alpha); onion ghosts are an
//! authoring preview and are never baked into exported frames.

use crate::driver_common::{check_input_output, DriverError};
use crate::rust_form::real_render::{render_frames, RealFrame, RenderOpts};
use crate::vector_motion::encode_png;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

type Result<T> = std::result::Result<T, DriverError>;

fn inp(m: impl Into<String>) -> DriverError {
    DriverError::Input(m.into())
}

/// Animation shapes whose execute_real consumes caller frames.
/// `shape-render` refuses anything else by name.
pub const ANIMATION_SHAPES: &[&str] = &[
    "pencil2d",
    "krita-animation",
    "opentoonz",
    "tahoma2d",
    "synfig",
    "grease-pencil",
    "tupitube",
    "wick",
    "enve",
    "glaxnimate",
    "aseprite",
    "piskel",
    "libresprite",
];

/// Straight-alpha RGBA colour, channels 0..=255.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DrawColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    #[serde(default = "full_alpha")]
    pub a: u8,
}
fn full_alpha() -> u8 {
    255
}

impl DrawColor {
    pub fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }
    /// Parse "#RRGGBB" / "#RRGGBBAA" / "RRGGBB".
    pub fn parse(s: &str) -> Result<Self> {
        let h = s.trim().trim_start_matches('#');
        if h.len() != 6 && h.len() != 8 {
            return Err(inp(format!("draw colour {s:?}: expected #RRGGBB or #RRGGBBAA")));
        }
        let byte = |i: usize| {
            u8::from_str_radix(&h[i..i + 2], 16)
                .map_err(|_| inp(format!("draw colour {s:?}: bad hex")))
        };
        Ok(Self {
            r: byte(0)?,
            g: byte(2)?,
            b: byte(4)?,
            a: if h.len() == 8 { byte(6)? } else { 255 },
        })
    }
    pub fn to_hex(self) -> String {
        if self.a == 255 {
            format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
        } else {
            format!("#{:02X}{:02X}{:02X}{:02X}", self.r, self.g, self.b, self.a)
        }
    }
    fn f32s(self) -> [f32; 4] {
        [
            self.r as f32 / 255.0,
            self.g as f32 / 255.0,
            self.b as f32 / 255.0,
            self.a as f32 / 255.0,
        ]
    }
}

/// One drawn element. Coordinates are normalised to the canvas
/// (0..1 across width/height; slight overshoot is allowed and
/// clipped). `width` is stroke width as a fraction of canvas width.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DrawElement {
    /// stroke | eraser | line | rect | ellipse | polygon
    pub kind: String,
    /// Stroke/line/polygon points [[x,y],...] normalised.
    #[serde(default)]
    pub points: Vec<[f32; 2]>,
    /// rect/ellipse box (normalised top-left + size).
    #[serde(default)]
    pub x: f32,
    #[serde(default)]
    pub y: f32,
    #[serde(default)]
    pub w: f32,
    #[serde(default)]
    pub h: f32,
    /// Stroke colour.
    pub color: DrawColor,
    /// Fill colour for rect/ellipse/polygon (None = no fill).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<DrawColor>,
    /// Stroke width, fraction of canvas width (0 = no stroke for
    /// filled shapes; strokes/lines need > 0).
    #[serde(default = "default_stroke_width")]
    pub width: f32,
}
fn default_stroke_width() -> f32 {
    0.008
}

impl DrawElement {
    pub fn stroke(points: Vec<[f32; 2]>, color: DrawColor, width: f32) -> Self {
        Self {
            kind: "stroke".into(),
            points,
            x: 0.0,
            y: 0.0,
            w: 0.0,
            h: 0.0,
            color,
            fill: None,
            width,
        }
    }
    fn validate(&self, idx: usize) -> Result<()> {
        let finite = |v: f32| v.is_finite();
        if !(0.0..=0.25).contains(&self.width) {
            return Err(inp(format!(
                "draw element {idx}: width {} out of range 0..=0.25 (fraction of canvas width)",
                self.width
            )));
        }
        for p in &self.points {
            if !finite(p[0]) || !finite(p[1]) || p[0] < -0.5 || p[0] > 1.5 || p[1] < -0.5 || p[1] > 1.5 {
                return Err(inp(format!(
                    "draw element {idx}: point {:?} outside normalised canvas (-0.5..=1.5)",
                    p
                )));
            }
        }
        if self.points.len() > 100_000 {
            return Err(inp(format!("draw element {idx}: too many points ({})", self.points.len())));
        }
        match self.kind.as_str() {
            "stroke" | "eraser" => {
                if self.points.is_empty() {
                    return Err(inp(format!("draw element {idx}: {} needs >= 1 point", self.kind)));
                }
                if self.width <= 0.0 {
                    return Err(inp(format!("draw element {idx}: {} width must be > 0", self.kind)));
                }
            }
            "line" => {
                if self.points.len() != 2 {
                    return Err(inp(format!("draw element {idx}: line needs exactly 2 points")));
                }
                if self.width <= 0.0 {
                    return Err(inp(format!("draw element {idx}: line width must be > 0")));
                }
            }
            "rect" | "ellipse" => {
                if !finite(self.x) || !finite(self.y) || self.w <= 0.0 || self.h <= 0.0 || self.w > 2.0 || self.h > 2.0 {
                    return Err(inp(format!(
                        "draw element {idx}: {} needs x,y finite and w,h in (0,2]",
                        self.kind
                    )));
                }
                if self.fill.is_none() && self.width <= 0.0 {
                    return Err(inp(format!(
                        "draw element {idx}: {} needs a fill or a stroke width > 0",
                        self.kind
                    )));
                }
            }
            "polygon" => {
                if self.points.len() < 3 {
                    return Err(inp(format!("draw element {idx}: polygon needs >= 3 points")));
                }
                if self.fill.is_none() && self.width <= 0.0 {
                    return Err(inp(format!(
                        "draw element {idx}: polygon needs a fill or a stroke width > 0"
                    )));
                }
            }
            other => {
                return Err(inp(format!(
                    "draw element {idx}: unknown kind {other:?} (stroke|line|rect|ellipse|polygon)"
                )))
            }
        }
        Ok(())
    }
}

/// One animation frame. `hold_ms` overrides the project frame
/// duration (exposure-sheet hold); 0 = use project default.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DrawFrame {
    #[serde(default)]
    pub elements: Vec<DrawElement>,
    #[serde(default)]
    pub hold_ms: u64,
}

/// A frame-by-frame drawing project (the GUI Draw tab model).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DrawProject {
    #[serde(default = "default_canvas_w")]
    pub width: u32,
    #[serde(default = "default_canvas_h")]
    pub height: u32,
    #[serde(default = "default_fps")]
    pub fps: u32,
    #[serde(default = "default_background")]
    pub background: DrawColor,
    #[serde(default)]
    pub frames: Vec<DrawFrame>,
}
fn default_canvas_w() -> u32 {
    960
}
fn default_canvas_h() -> u32 {
    540
}
fn default_fps() -> u32 {
    12
}
fn default_background() -> DrawColor {
    DrawColor::new(255, 255, 255, 255)
}

impl Default for DrawProject {
    fn default() -> Self {
        Self {
            width: default_canvas_w(),
            height: default_canvas_h(),
            fps: default_fps(),
            background: default_background(),
            frames: vec![DrawFrame::default()],
        }
    }
}

impl DrawProject {
    pub fn validate(&self) -> Result<()> {
        if !(16..=3840).contains(&self.width) || !(16..=3840).contains(&self.height) {
            return Err(inp(format!(
                "draw canvas {}x{} out of range 16..=3840 per side",
                self.width, self.height
            )));
        }
        if !(1..=60).contains(&self.fps) {
            return Err(inp(format!("draw fps {} out of range 1..=60", self.fps)));
        }
        if self.frames.is_empty() {
            return Err(inp("draw project has no frames"));
        }
        if self.frames.len() > 10_000 {
            return Err(inp(format!("draw project has too many frames ({})", self.frames.len())));
        }
        for (fi, f) in self.frames.iter().enumerate() {
            if f.hold_ms > 60_000 {
                return Err(inp(format!("draw frame {fi}: hold_ms {} > 60000", f.hold_ms)));
            }
            if f.elements.len() > 100_000 {
                return Err(inp(format!("draw frame {fi}: too many elements")));
            }
            for (ei, e) in f.elements.iter().enumerate() {
                e.validate(ei).map_err(|err| match err {
                    DriverError::Input(m) => inp(format!("frame {fi}: {m}")),
                    other => other,
                })?;
            }
        }
        Ok(())
    }
    /// Per-frame exposure in ms (hold override or 1000/fps).
    pub fn frame_duration_ms(&self, frame: &DrawFrame) -> u64 {
        if frame.hold_ms > 0 {
            frame.hold_ms
        } else {
            (1000 / self.fps.max(1) as u64).max(1)
        }
    }
    pub fn total_duration_ms(&self) -> u64 {
        self.frames.iter().map(|f| self.frame_duration_ms(f)).sum()
    }
}

// ------------------------------------------------------------ rasteriser

fn dist_to_segment(px: f32, py: f32, a: [f32; 2], b: [f32; 2]) -> f32 {
    let (vx, vy) = (b[0] - a[0], b[1] - a[1]);
    let (wx, wy) = (px - a[0], py - a[1]);
    let len2 = vx * vx + vy * vy;
    let t = if len2 <= 0.0 {
        0.0
    } else {
        ((wx * vx + wy * vy) / len2).clamp(0.0, 1.0)
    };
    let (dx, dy) = (wx - t * vx, wy - t * vy);
    (dx * dx + dy * dy).sqrt()
}

fn point_in_polygon(px: f32, py: f32, pts: &[[f32; 2]]) -> bool {
    let mut inside = false;
    let n = pts.len();
    for i in 0..n {
        let a = pts[i];
        let b = pts[(i + 1) % n];
        if (a[1] > py) != (b[1] > py) {
            let x = a[0] + (py - a[1]) / (b[1] - a[1]) * (b[0] - a[0]);
            if px < x {
                inside = !inside;
            }
        }
    }
    inside
}

/// Coverage 0..1 of one element at device pixel (px,py) for the
/// stroke colour, and fill coverage separately. Distance-field
/// with a 1px soft edge (supersampling adds the rest of the AA).
fn element_coverage(e: &DrawElement, px: f32, py: f32, w: f32, h: f32) -> (f32, f32) {
    let soft = |d: f32| (0.5 - d).clamp(0.0, 1.0);
    let half = e.width * w / 2.0;
    let dev = |p: [f32; 2]| [p[0] * w, p[1] * h];
    match e.kind.as_str() {
        "stroke" | "eraser" | "line" => {
            let pts: Vec<[f32; 2]> = e.points.iter().map(|p| dev(*p)).collect();
            let d = if pts.len() == 1 {
                dist_to_segment(px, py, pts[0], pts[0])
            } else {
                pts.windows(2)
                    .map(|s| dist_to_segment(px, py, s[0], s[1]))
                    .fold(f32::MAX, f32::min)
            };
            (soft(d - half), 0.0)
        }
        "rect" => {
            let (x0, y0, x1, y1) = (e.x * w, e.y * h, (e.x + e.w) * w, (e.y + e.h) * h);
            let inside = px >= x0 && px < x1 && py >= y0 && py < y1;
            let fill = if inside { 1.0 } else { 0.0 };
            let stroke = if e.width > 0.0 {
                let corners = [[x0, y0], [x1, y0], [x1, y1], [x0, y1]];
                let d = (0..4)
                    .map(|i| dist_to_segment(px, py, corners[i], corners[(i + 1) % 4]))
                    .fold(f32::MAX, f32::min);
                soft(d - half)
            } else {
                0.0
            };
            (stroke, fill)
        }
        "ellipse" => {
            let (cx, cy) = ((e.x + e.w / 2.0) * w, (e.y + e.h / 2.0) * h);
            let (rx, ry) = ((e.w / 2.0 * w).max(0.5), (e.h / 2.0 * h).max(0.5));
            let q = (((px - cx) / rx).powi(2) + ((py - cy) / ry).powi(2)).sqrt();
            let fill = soft((q - 1.0) * rx.min(ry));
            let stroke = if e.width > 0.0 {
                soft((q - 1.0).abs() * rx.min(ry) - half)
            } else {
                0.0
            };
            (stroke, fill)
        }
        "polygon" => {
            let pts: Vec<[f32; 2]> = e.points.iter().map(|p| dev(*p)).collect();
            let fill = if point_in_polygon(px, py, &pts) { 1.0 } else { 0.0 };
            let stroke = if e.width > 0.0 {
                let d = (0..pts.len())
                    .map(|i| dist_to_segment(px, py, pts[i], pts[(i + 1) % pts.len()]))
                    .fold(f32::MAX, f32::min);
                soft(d - half)
            } else {
                0.0
            };
            (stroke, fill)
        }
        _ => (0.0, 0.0),
    }
}

fn blend_px(dst: &mut [f32; 4], src: [f32; 4], coverage: f32) {
    let sa = (src[3] * coverage).clamp(0.0, 1.0);
    if sa <= 0.0 {
        return;
    }
    let da = dst[3];
    let oa = sa + da * (1.0 - sa);
    if oa <= 0.0 {
        return;
    }
    for k in 0..3 {
        dst[k] = (src[k] * sa + dst[k] * da * (1.0 - sa)) / oa;
    }
    dst[3] = oa;
}

/// Element bounding box in device px (for scan limiting).
fn element_bbox(e: &DrawElement, w: f32, h: f32) -> (i32, i32, i32, i32) {
    let pad = e.width * w / 2.0 + 2.0;
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    let mut grow = |x: f32, y: f32| {
        x0 = x0.min(x);
        y0 = y0.min(y);
        x1 = x1.max(x);
        y1 = y1.max(y);
    };
    match e.kind.as_str() {
        "rect" | "ellipse" => {
            grow(e.x * w, e.y * h);
            grow((e.x + e.w) * w, (e.y + e.h) * h);
        }
        _ => {
            for p in &e.points {
                grow(p[0] * w, p[1] * h);
            }
        }
    }
    (
        (x0 - pad).floor() as i32,
        (y0 - pad).floor() as i32,
        (x1 + pad).ceil() as i32,
        (y1 + pad).ceil() as i32,
    )
}

fn paint_frame(
    px: &mut [[f32; 4]],
    w: u32,
    h: u32,
    frame: &DrawFrame,
    alpha_scale: f32,
    tint: Option<[f32; 3]>,
) {
    let (wf, hf) = (w as f32, h as f32);
    for e in &frame.elements {
        let (x0, y0, x1, y1) = element_bbox(e, wf, hf);
        let (x0, y0) = (x0.max(0), y0.max(0));
        let (x1, y1) = (x1.min(w as i32), y1.min(h as i32));
        if x0 >= x1 || y0 >= y1 {
            continue;
        }
        let mut stroke_c = e.color.f32s();
        stroke_c[3] *= alpha_scale;
        if let Some(t) = tint {
            stroke_c[0] = t[0];
            stroke_c[1] = t[1];
            stroke_c[2] = t[2];
        }
        let fill_c = e.fill.map(|f| {
            let mut c = f.f32s();
            c[3] *= alpha_scale;
            if let Some(t) = tint {
                c[0] = t[0];
                c[1] = t[1];
                c[2] = t[2];
            }
            c
        });
        for y in y0..y1 {
            for x in x0..x1 {
                let (stroke_cov, fill_cov) =
                    element_coverage(e, x as f32 + 0.5, y as f32 + 0.5, wf, hf);
                if stroke_cov <= 0.0 && fill_cov <= 0.0 {
                    continue;
                }
                let dst = &mut px[(y as u32 * w + x as u32) as usize];
                if e.kind == "eraser" {
                    // Destination-out: reduce alpha (and un-premultiply
                    // colour is kept; fully erased = transparent).
                    let keep = 1.0 - (stroke_cov * alpha_scale).clamp(0.0, 1.0);
                    dst[3] *= keep;
                    if dst[3] <= 0.001 {
                        *dst = [0.0, 0.0, 0.0, 0.0];
                    }
                    continue;
                }
                if let Some(fc) = fill_c {
                    blend_px(dst, fc, fill_cov);
                }
                if e.width > 0.0 || e.kind == "stroke" || e.kind == "line" {
                    blend_px(dst, stroke_c, stroke_cov);
                }
            }
        }
    }
}

/// Rasterise one frame to RGBA bytes (w*h*4). `onion` frames are
/// composited under the frame at reduced alpha with a tint
/// (previous = red-ish, next = green-ish by caller convention);
/// pass an empty slice for a clean export frame. 2x supersampling.
pub fn rasterize(
    project: &DrawProject,
    frame_idx: usize,
    onion: &[(usize, f32, [f32; 3])],
) -> Result<Vec<u8>> {
    project.validate()?;
    let frame = project
        .frames
        .get(frame_idx)
        .ok_or_else(|| inp(format!("draw frame {frame_idx} out of range")))?;
    let ss = 2u32;
    let (w, h) = (project.width * ss, project.height * ss);
    let bg = project.background.f32s();
    let mut px = vec![bg; (w * h) as usize];
    for (idx, alpha, tint) in onion {
        if let Some(of) = project.frames.get(*idx) {
            if *idx != frame_idx {
                paint_frame(&mut px, w, h, of, alpha.clamp(0.0, 1.0), Some(*tint));
            }
        }
    }
    paint_frame(&mut px, w, h, frame, 1.0, None);
    // Downsample 2x2.
    let (ow, oh) = (project.width, project.height);
    let mut out = vec![0u8; (ow * oh * 4) as usize];
    for y in 0..oh {
        for x in 0..ow {
            let mut acc = [0f32; 4];
            for dy in 0..ss {
                for dx in 0..ss {
                    let p = px[((y * ss + dy) * w + x * ss + dx) as usize];
                    for k in 0..4 {
                        acc[k] += p[k];
                    }
                }
            }
            let o = ((y * ow + x) * 4) as usize;
            for k in 0..4 {
                out[o + k] = (acc[k] / (ss * ss) as f32 * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    Ok(out)
}

/// Onion-skin neighbour spec for a frame: previous frame red tint,
/// next frame green tint, both at `alpha` (authoring preview only).
pub fn onion_spec(project: &DrawProject, frame_idx: usize, alpha: f32) -> Vec<(usize, f32, [f32; 3])> {
    let mut v = Vec::new();
    if frame_idx > 0 {
        v.push((frame_idx - 1, alpha, [0.9, 0.25, 0.2]));
    }
    if frame_idx + 1 < project.frames.len() {
        v.push((frame_idx + 1, alpha, [0.2, 0.75, 0.3]));
    }
    v
}

// ---------------------------------------------------------------- request

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DrawRequest {
    /// render | frames | frame-png | shape-render | validate
    pub action: String,
    /// Inline drawing project (GUI/CLI spec JSON).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<DrawProject>,
    /// Or a .json file holding the DrawProject.
    #[serde(default)]
    pub project_path: String,
    /// render/shape-render: output MP4. frames: output directory.
    /// frame-png: output PNG.
    #[serde(default)]
    pub output: String,
    /// frames/render: directory for the PNG sequence (default:
    /// `<output>.frames` for render, required for frames action
    /// via output).
    #[serde(default)]
    pub frames_dir: String,
    /// frame-png: which frame (default 0).
    #[serde(default)]
    pub frame: usize,
    /// frame-png: composite onion ghosts (preview only).
    #[serde(default)]
    pub onion: bool,
    /// Optional caller audio for render (loudnorm -14 LUFS).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_path: Option<String>,
    /// shape-render: animation shape name (see ANIMATION_SHAPES).
    #[serde(default)]
    pub shape: String,
    /// shape-render: extra shape-spec fields merged under the
    /// generated execute_real fields (review_score, preset, ...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape_spec: Option<serde_json::Value>,
    /// Keep the PNG sequence after render (default true when
    /// frames_dir was given explicitly).
    #[serde(default)]
    pub keep_frames: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DrawResult {
    pub action: String,
    pub frames: usize,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub planned_duration_ms: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub output: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub frame_files: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loudness_lufs: Option<f64>,
    #[serde(default)]
    pub verified: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub shape: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

fn load_project(req: &DrawRequest) -> Result<DrawProject> {
    let project = if let Some(p) = &req.project {
        p.clone()
    } else if !req.project_path.is_empty() {
        let text = crate::driver_common::read_text_capped(
            Path::new(&req.project_path),
            crate::driver_common::CAP_SPEC_JSON,
            "draw project",
        )?;
        serde_json::from_str(&text)
            .map_err(|e| inp(format!("draw project {}: {e}", req.project_path)))?
    } else {
        return Err(inp("draw: needs project (inline) or project_path (.json)"));
    };
    project.validate()?;
    Ok(project)
}

/// Write the clean PNG sequence; returns (files, RealFrames).
fn write_frames(
    project: &DrawProject,
    dir: &Path,
) -> Result<(Vec<String>, Vec<RealFrame>)> {
    std::fs::create_dir_all(dir).map_err(|e| inp(format!("frames dir {}: {e}", dir.display())))?;
    let mut files = Vec::new();
    let mut real = Vec::new();
    for (i, frame) in project.frames.iter().enumerate() {
        let rgba = rasterize(project, i, &[])?;
        let png = encode_png(project.width, project.height, &rgba);
        let path = dir.join(format!("frame_{i:04}.png"));
        std::fs::write(&path, &png)
            .map_err(|e| inp(format!("write {}: {e}", path.display())))?;
        files.push(path.to_string_lossy().into_owned());
        real.push(RealFrame {
            path: path.to_string_lossy().into_owned(),
            duration_ms: project.frame_duration_ms(frame),
        });
    }
    Ok((files, real))
}

pub fn run_draw(req: &DrawRequest) -> Result<DrawResult> {
    let project = load_project(req)?;
    let mut result = DrawResult {
        action: req.action.clone(),
        frames: project.frames.len(),
        width: project.width,
        height: project.height,
        fps: project.fps,
        planned_duration_ms: project.total_duration_ms(),
        ..Default::default()
    };
    match req.action.as_str() {
        "validate" => {
            result.verified = true;
            result.notes.push(format!(
                "{} frame(s), {} element(s) total, planned {} ms at {} fps",
                project.frames.len(),
                project.frames.iter().map(|f| f.elements.len()).sum::<usize>(),
                result.planned_duration_ms,
                project.fps
            ));
            Ok(result)
        }
        "frame-png" => {
            if req.output.is_empty() {
                return Err(inp("draw frame-png: output PNG path is required"));
            }
            let onion = if req.onion {
                onion_spec(&project, req.frame, 0.35)
            } else {
                Vec::new()
            };
            let rgba = rasterize(&project, req.frame, &onion)?;
            let png = encode_png(project.width, project.height, &rgba);
            if let Some(parent) = Path::new(&req.output).parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent)
                        .map_err(|e| inp(format!("output dir: {e}")))?;
                }
            }
            std::fs::write(&req.output, &png)
                .map_err(|e| inp(format!("write {}: {e}", req.output)))?;
            result.output = req.output.clone();
            result.verified = Path::new(&req.output).is_file();
            if req.onion {
                result.notes.push(
                    "onion ghosts composited (preview only; exports stay clean)".into(),
                );
            }
            Ok(result)
        }
        "frames" => {
            if req.output.is_empty() {
                return Err(inp("draw frames: output directory is required"));
            }
            let (files, _) = write_frames(&project, Path::new(&req.output))?;
            result.frame_files = files;
            result.output = req.output.clone();
            result.verified = result.frame_files.iter().all(|f| Path::new(f).is_file());
            Ok(result)
        }
        "render" | "shape-render" => {
            if req.output.is_empty() {
                return Err(inp(format!("draw {}: output MP4 path is required", req.action)));
            }
            if !req.output.to_ascii_lowercase().ends_with(".mp4") {
                return Err(inp(format!(
                    "draw {}: output must end .mp4 (got {:?})",
                    req.action, req.output
                )));
            }
            if let Some(audio) = &req.audio_path {
                check_input_output(Path::new(audio), Path::new(&req.output))?;
            }
            let frames_dir: PathBuf = if !req.frames_dir.is_empty() {
                PathBuf::from(&req.frames_dir)
            } else {
                PathBuf::from(format!("{}.frames", req.output))
            };
            let (files, real) = write_frames(&project, &frames_dir)?;
            result.frame_files = files;
            if req.action == "render" {
                let opts = RenderOpts {
                    width: Some(project.width),
                    height: Some(project.height),
                    ..Default::default()
                };
                let rendered = render_frames(
                    &real,
                    req.audio_path.as_deref().map(Path::new),
                    &opts,
                    Path::new(&req.output),
                    "draw-anim",
                )?;
                result.output = rendered.path;
                result.duration_ms = Some(rendered.duration_ms);
                result.loudness_lufs = rendered.loudness_lufs;
                result.verified = rendered.verified;
                result.notes.push(
                    "PNG sequence rendered via shared render_frames (same path as animation shapes execute_real)".into(),
                );
            } else {
                // shape-render: feed frames to an existing animation
                // shape through the catalog dispatch.
                let shape = if req.shape.is_empty() { "pencil2d" } else { req.shape.as_str() };
                if !ANIMATION_SHAPES.contains(&shape) {
                    return Err(inp(format!(
                        "draw shape-render: shape {shape:?} is not an animation shape (one of {})",
                        ANIMATION_SHAPES.join(", ")
                    )));
                }
                let mut spec = match &req.shape_spec {
                    Some(serde_json::Value::Object(map)) => {
                        serde_json::Value::Object(map.clone())
                    }
                    Some(_) => {
                        return Err(inp("draw shape-render: shape_spec must be a JSON object"));
                    }
                    None => serde_json::json!({}),
                };
                let obj = spec.as_object_mut().expect("object");
                // pencil2d plan validation needs drawing keyframes:
                // derive them from the exported frames (real data,
                // exposure from each frame's hold at project fps).
                if shape == "pencil2d" && !obj.contains_key("drawing_layers") {
                    let mut start = 0u64;
                    let keyframes: Vec<serde_json::Value> = real
                        .iter()
                        .map(|f| {
                            let exposure = ((f.duration_ms * project.fps as u64 + 500) / 1000).max(1);
                            let kf = serde_json::json!({
                                "start_frame": start,
                                "exposure": exposure,
                                "path": f.path,
                            });
                            start += exposure;
                            kf
                        })
                        .collect();
                    obj.insert(
                        "drawing_layers".into(),
                        serde_json::json!([{
                            "name": "draw",
                            "kind": "bitmap",
                            "visible": true,
                            "keyframes": keyframes,
                        }]),
                    );
                    obj.entry("fps".to_string())
                        .or_insert_with(|| serde_json::json!(project.fps));
                    obj.entry("camera_field".to_string())
                        .or_insert_with(|| serde_json::json!([project.width, project.height]));
                }
                obj.insert("execute_real".into(), serde_json::json!(true));
                obj.insert(
                    "real_frames".into(),
                    serde_json::to_value(&real).map_err(|e| inp(format!("real_frames: {e}")))?,
                );
                obj.insert("output_path".into(), serde_json::json!(req.output));
                obj.insert("real_width".into(), serde_json::json!(project.width));
                obj.insert("real_height".into(), serde_json::json!(project.height));
                if let Some(audio) = &req.audio_path {
                    obj.insert("audio_path".into(), serde_json::json!(audio));
                }
                let shape_result = crate::rust_form::catalog::run_shape(shape, spec)?;
                result.shape = shape.to_string();
                result.output = req.output.clone();
                let real_output = shape_result.get("real_output");
                result.duration_ms = real_output
                    .and_then(|r| r.get("duration_ms"))
                    .and_then(|v| v.as_u64());
                result.loudness_lufs = real_output
                    .and_then(|r| r.get("loudness_lufs"))
                    .and_then(|v| v.as_f64());
                result.verified = real_output
                    .and_then(|r| r.get("verified"))
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                result.notes.push(format!(
                    "frames rendered through existing animation shape {shape} execute_real"
                ));
            }
            if !req.keep_frames && req.frames_dir.is_empty() {
                // Scratch sequence: remove it, keep the MP4.
                for f in &result.frame_files {
                    let _ = std::fs::remove_file(f);
                }
                let _ = std::fs::remove_dir(&frames_dir);
                result.frame_files.clear();
                result.notes.push("scratch PNG sequence removed (keep_frames/frames_dir keeps it)".into());
            }
            Ok(result)
        }
        other => Err(inp(format!(
            "draw action {other:?} unknown (render|frames|frame-png|shape-render|validate)"
        ))),
    }
}

/// Procedural demo project (CLI `draw-anim demo`, GUI seed): a
/// bouncing ball with a squash ellipse + motion stroke trail over
/// 24 frames at 12 fps. Deterministic, no assets.
pub fn demo_project() -> DrawProject {
    let ball = DrawColor::parse("#E8590C").unwrap();
    let ink = DrawColor::parse("#1B1B2F").unwrap();
    let sky = DrawColor::parse("#E7F5FF").unwrap();
    let mut frames = Vec::new();
    for i in 0..24 {
        let t = i as f32 / 23.0;
        let x = 0.08 + 0.84 * t;
        // Parabolic bounce, two arcs.
        let phase = (t * 2.0).fract();
        let y = 0.78 - 0.55 * (1.0 - (2.0 * phase - 1.0).powi(2));
        let squash = if y > 0.72 { 0.75 } else { 1.0 };
        let mut elements = vec![
            // Ground line.
            DrawElement {
                kind: "line".into(),
                points: vec![[0.03, 0.86], [0.97, 0.86]],
                x: 0.0, y: 0.0, w: 0.0, h: 0.0,
                color: ink, fill: None, width: 0.006,
            },
            // Trail stroke through previous ball positions.
            DrawElement::stroke(
                (0..=i)
                    .map(|j| {
                        let tj = j as f32 / 23.0;
                        let pj = (tj * 2.0).fract();
                        [0.08 + 0.84 * tj, 0.78 - 0.55 * (1.0 - (2.0 * pj - 1.0).powi(2))]
                    })
                    .collect(),
                DrawColor::parse("#74C0FC").unwrap(),
                0.004,
            ),
            DrawElement {
                kind: "ellipse".into(),
                points: vec![],
                x: x - 0.045,
                y: y - 0.08 * squash,
                w: 0.09,
                h: 0.16 * squash,
                color: ink,
                fill: Some(ball),
                width: 0.004,
            },
        ];
        if i % 6 == 0 {
            elements.push(DrawElement {
                kind: "polygon".into(),
                points: vec![[0.85, 0.08], [0.90, 0.18], [0.80, 0.18]],
                x: 0.0, y: 0.0, w: 0.0, h: 0.0,
                color: ink,
                fill: Some(DrawColor::parse("#FFD43B").unwrap()),
                width: 0.003,
            });
        }
        frames.push(DrawFrame { elements, hold_ms: 0 });
    }
    DrawProject {
        width: 960,
        height: 540,
        fps: 12,
        background: sky,
        frames,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn demo_project() -> DrawProject {
        let red = DrawColor::parse("#E03131").unwrap();
        let blue = DrawColor::parse("#1971C2").unwrap();
        DrawProject {
            width: 160,
            height: 90,
            fps: 10,
            background: DrawColor::parse("#FFFFFF").unwrap(),
            frames: vec![
                DrawFrame {
                    elements: vec![
                        DrawElement::stroke(vec![[0.1, 0.8], [0.5, 0.2], [0.9, 0.8]], red, 0.02),
                        DrawElement {
                            kind: "ellipse".into(),
                            points: vec![],
                            x: 0.4,
                            y: 0.3,
                            w: 0.2,
                            h: 0.4,
                            color: blue,
                            fill: Some(blue),
                            width: 0.0,
                        },
                    ],
                    hold_ms: 0,
                },
                DrawFrame {
                    elements: vec![DrawElement {
                        kind: "rect".into(),
                        points: vec![],
                        x: 0.25,
                        y: 0.25,
                        w: 0.5,
                        h: 0.5,
                        color: blue,
                        fill: None,
                        width: 0.01,
                    }],
                    hold_ms: 300,
                },
            ],
        }
    }

    fn px(rgba: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * w + x) * 4) as usize;
        [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
    }

    #[test]
    fn colour_parse_and_hex() {
        assert_eq!(DrawColor::parse("#FF8000").unwrap(), DrawColor::new(255, 128, 0, 255));
        assert_eq!(DrawColor::parse("FF800040").unwrap().a, 64);
        assert_eq!(DrawColor::new(255, 128, 0, 255).to_hex(), "#FF8000");
        assert!(DrawColor::parse("#XYZ").is_err());
        assert!(DrawColor::parse("#12345").is_err());
    }

    #[test]
    fn rasterize_stroke_fill_and_background() {
        let p = demo_project();
        let rgba = rasterize(&p, 0, &[]).unwrap();
        assert_eq!(rgba.len(), 160 * 90 * 4);
        // Corner stays background white.
        assert_eq!(px(&rgba, 160, 2, 2), [255, 255, 255, 255]);
        // Ellipse centre is blue fill.
        let c = px(&rgba, 160, 80, 45);
        assert!(c[2] > 150 && c[0] < 80, "centre {c:?}");
        // Stroke peak near (0.5,0.2) is reddish (above ellipse).
        let s = px(&rgba, 160, 80, 18);
        assert!(s[0] > 150 && s[2] < 120, "stroke {s:?}");
    }

    #[test]
    fn onion_ghost_tints_neighbour_only() {
        let p = demo_project();
        let clean = rasterize(&p, 1, &[]).unwrap();
        let onion = rasterize(&p, 1, &onion_spec(&p, 1, 0.35)).unwrap();
        // Frame 0's ellipse centre ghosts red-tinted into frame 1
        // (frame 1 has only a rect outline there).
        let c_clean = px(&clean, 160, 80, 45);
        let c_onion = px(&onion, 160, 80, 45);
        assert_eq!(c_clean, [255, 255, 255, 255]);
        assert!(c_onion[0] > c_onion[2], "ghost should be red-tinted: {c_onion:?}");
        // Export path (no onion) is untouched by the preview.
        assert_eq!(clean, rasterize(&p, 1, &[]).unwrap());
    }

    #[test]
    fn eraser_clears_alpha() {
        let mut p = demo_project();
        p.frames[0].elements.push(DrawElement {
            kind: "eraser".into(),
            points: vec![[0.5, 0.5]],
            x: 0.0, y: 0.0, w: 0.0, h: 0.0,
            color: DrawColor::new(0, 0, 0, 255),
            fill: None,
            width: 0.2,
        });
        let rgba = rasterize(&p, 0, &[]).unwrap();
        assert_eq!(px(&rgba, 160, 80, 45)[3], 0);
    }

    #[test]
    fn validation_refuses_bad_projects() {
        let mut p = demo_project();
        p.fps = 0;
        assert!(p.validate().is_err());
        let mut p = demo_project();
        p.frames[0].elements[0].kind = "spray".into();
        let err = p.validate().unwrap_err();
        assert!(err.message().contains("unknown kind"), "{err}");
        let mut p = demo_project();
        p.frames.clear();
        assert!(p.validate().is_err());
        let mut p = demo_project();
        p.frames[0].elements[0].points = vec![[2.0, 0.5]];
        assert!(p.validate().is_err());
    }

    #[test]
    fn durations_hold_and_fps() {
        let p = demo_project();
        assert_eq!(p.frame_duration_ms(&p.frames[0]), 100);
        assert_eq!(p.frame_duration_ms(&p.frames[1]), 300);
        assert_eq!(p.total_duration_ms(), 400);
    }

    #[test]
    fn run_draw_frames_and_validate() {
        let dir = std::env::temp_dir().join(format!("ali-draw-test-{}", std::process::id()));
        let req = DrawRequest {
            action: "frames".into(),
            project: Some(demo_project()),
            output: dir.to_string_lossy().into_owned(),
            ..Default::default()
        };
        let r = run_draw(&req).unwrap();
        assert!(r.verified);
        assert_eq!(r.frame_files.len(), 2);
        for f in &r.frame_files {
            let bytes = std::fs::read(f).unwrap();
            assert_eq!(&bytes[1..4], b"PNG");
            std::fs::remove_file(f).unwrap();
        }
        let _ = std::fs::remove_dir(&dir);
        let req = DrawRequest {
            action: "bogus".into(),
            project: Some(demo_project()),
            ..Default::default()
        };
        assert_eq!(run_draw(&req).unwrap_err().mcp_kind(), "input");
    }
}
