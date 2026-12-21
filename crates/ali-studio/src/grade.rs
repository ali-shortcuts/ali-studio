//! Multi-round-2 Round D: colour grading suite.
//!
//! Wheels (lift/gamma/gain per channel), master + RGB curves,
//! an HSL secondary qualifier approximation and a saturation
//! trim are composed in Rust into a generated 3D LUT (.cube,
//! validated by `color_audio::parse_cube` before use) and
//! applied with ffmpeg `lut3d` (tetrahedral). The `curves`
//! action instead drives ffmpeg's own `curves` filter with the
//! caller's control points. Shot matching measures per-channel
//! mean/std of a decoded frame (source vs reference) in Rust,
//! derives a clamped per-channel affine, bakes it into a LUT,
//! renders, and re-measures the written file — before/after
//! deltas are measured, never echoed from the request.
//!
//! Honest limits: the HSL qualifier is a hue-distance weighted
//! adjustment baked into the LUT (soft falloff, no spatial
//! matte, no tracking); wheels are an ASC-CDL-style formula
//! (out = (in*gain + lift) ^ (1+gamma), then curves, then
//! saturation, then HSL), not a Resolve node; shot matching is
//! global first/second-moment matching, not a colour-transfer
//! model. No weights anywhere.

use crate::driver_common::{check_input_output, run_with_timeout, DriverError};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

type Result<T> = std::result::Result<T, DriverError>;

fn inp(m: impl Into<String>) -> DriverError {
    DriverError::Input(m.into())
}

const TIMEOUT: u64 = 1800;

// ------------------------------------------------------------------ request

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CurveSet {
    /// Master (luma-ish, applied per channel before RGB curves).
    #[serde(default)]
    pub master: Vec<[f64; 2]>,
    #[serde(default)]
    pub red: Vec<[f64; 2]>,
    #[serde(default)]
    pub green: Vec<[f64; 2]>,
    #[serde(default)]
    pub blue: Vec<[f64; 2]>,
}

impl CurveSet {
    fn is_empty(&self) -> bool {
        self.master.is_empty() && self.red.is_empty() && self.green.is_empty() && self.blue.is_empty()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HslQualifier {
    /// Centre hue degrees 0..360 (0 = red, 120 = green, 240 = blue).
    #[serde(default)]
    pub hue_center_deg: f64,
    /// Full width of the selected hue band, degrees 1..=360
    /// (0 = qualifier off).
    #[serde(default)]
    pub hue_width_deg: f64,
    /// Hue rotation inside the band, degrees -180..=180.
    #[serde(default)]
    pub hue_shift_deg: f64,
    /// Saturation multiplier inside the band (1 = unchanged).
    #[serde(default = "one")]
    pub sat_scale: f64,
    /// Lightness multiplier inside the band (1 = unchanged).
    #[serde(default = "one")]
    pub lum_scale: f64,
}
fn one() -> f64 {
    1.0
}
impl Default for HslQualifier {
    fn default() -> Self {
        Self {
            hue_center_deg: 0.0,
            hue_width_deg: 0.0,
            hue_shift_deg: 0.0,
            sat_scale: 1.0,
            lum_scale: 1.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GradeRequest {
    /// grade | curves | match | lut-export | stats
    pub action: String,
    #[serde(default)]
    pub source: Option<String>,
    /// Rendered media (grade/curves/match), .cube file
    /// (lut-export) or optional stats JSON (stats).
    #[serde(default)]
    pub output: String,
    /// match: reference clip/image to match towards.
    #[serde(default)]
    pub reference: Option<String>,
    /// Lift (offset, shadows) per RGB channel, -0.5..=0.5.
    #[serde(default)]
    pub lift: [f64; 3],
    /// Gamma (power offset) per RGB channel, -0.9..=2
    /// (0 = neutral; positive darkens mids, CDL convention).
    #[serde(default)]
    pub gamma: [f64; 3],
    /// Gain (slope, highlights) per RGB channel, 0..=3 (1 = neutral).
    #[serde(default = "ones3")]
    pub gain: [f64; 3],
    /// Global saturation multiplier 0..=3 (1 = neutral).
    #[serde(default = "one")]
    pub saturation: f64,
    #[serde(default)]
    pub curves: CurveSet,
    #[serde(default)]
    pub hsl: HslQualifier,
    /// Generated LUT size per axis (0 = 33, range 9..=65).
    #[serde(default)]
    pub lut_size: u32,
    /// Frame time for stats/match measurement, ms.
    #[serde(default)]
    pub at_ms: u64,
    /// match strength 0..=1 (0 = 1.0 full match).
    #[serde(default)]
    pub strength: f64,
    /// match: also match saturation spread (std ratio), default true.
    #[serde(default = "default_true")]
    pub match_saturation: bool,
}
fn ones3() -> [f64; 3] {
    [1.0, 1.0, 1.0]
}
fn default_true() -> bool {
    true
}

impl Default for GradeRequest {
    fn default() -> Self {
        Self {
            action: "grade".into(),
            source: None,
            output: String::new(),
            reference: None,
            lift: [0.0; 3],
            gamma: [0.0; 3],
            gain: [1.0; 3],
            saturation: 1.0,
            curves: CurveSet::default(),
            hsl: HslQualifier::default(),
            lut_size: 0,
            at_ms: 0,
            strength: 0.0,
            match_saturation: true,
        }
    }
}

// ------------------------------------------------------------------- result

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FrameStats {
    pub at_ms: u64,
    pub width: u32,
    pub height: u32,
    /// Per-channel mean 0..1 (R, G, B).
    pub mean: [f64; 3],
    /// Per-channel standard deviation 0..1.
    pub std: [f64; 3],
    pub luma_mean: f64,
    pub luma_std: f64,
    /// 16-bucket luma histogram, fractions summing to ~1.
    pub luma_hist: Vec<f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GradeResult {
    pub action: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub verified: bool,
    pub lut_size: u32,
    /// match: per-channel affine actually baked (a, b).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub match_affine: Option<[[f64; 2]; 3]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stats_before: Option<FrameStats>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stats_reference: Option<FrameStats>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stats_after: Option<FrameStats>,
    /// match: mean absolute per-channel mean delta vs reference.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mean_delta_before: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mean_delta_after: Option<f64>,
    pub notes: Vec<String>,
}

// ------------------------------------------------------------------ helpers

fn run_ffmpeg(args: &[String], what: &str) -> Result<Vec<u8>> {
    // run_with_timeout returns text; binary frame pipes use their
    // own spawn below. This helper is for renders (no stdout use).
    let (code, _out, err) = run_with_timeout("ffmpeg", args, None, TIMEOUT, None)?;
    if code != 0 {
        let tail: String = err.chars().rev().take(700).collect::<String>().chars().rev().collect();
        return Err(DriverError::FfmpegError(format!("ffmpeg {what} exit {code}: {tail}")));
    }
    Ok(Vec::new())
}

fn esc_filter_path_unquoted(p: &Path) -> String {
    // Same proven double-parse escaping as color_audio::apply_lut.
    p.to_string_lossy()
        .replace('\\', "\\\\\\\\")
        .replace(':', "\\\\:")
        .replace('\'', "\\\\'")
        .replace(',', "\\\\,")
        .replace(';', "\\\\;")
        .replace('[', "\\\\[")
        .replace(']', "\\\\]")
}

fn probe(path: &Path) -> Result<(u32, u32, u64, bool)> {
    let r = crate::probe_sync(&path.to_path_buf())
        .map_err(|e| DriverError::FfmpegError(format!("probe {}: {e}", path.display())))?;
    Ok((
        r.width.unwrap_or(0),
        r.height.unwrap_or(0),
        (r.duration_s * 1000.0).round() as u64,
        r.audio_codec.is_some(),
    ))
}

fn require_source(req: &GradeRequest) -> Result<PathBuf> {
    let s = req
        .source
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| inp(format!("grade action {:?} needs source", req.action)))?;
    let p = PathBuf::from(s);
    if !p.is_file() {
        return Err(inp(format!("source not found: {}", p.display())));
    }
    Ok(p)
}

fn require_output(req: &GradeRequest) -> Result<PathBuf> {
    if req.output.trim().is_empty() {
        return Err(inp(format!("grade action {:?} needs output", req.action)));
    }
    Ok(PathBuf::from(&req.output))
}

fn validate(req: &GradeRequest) -> Result<u32> {
    for (name, v, lo, hi) in [
        ("lift", req.lift, -0.5, 0.5),
        ("gamma", req.gamma, -0.9, 2.0),
        ("gain", req.gain, 0.0, 3.0),
    ] {
        for (i, x) in v.iter().enumerate() {
            if !x.is_finite() || *x < lo || *x > hi {
                return Err(inp(format!("{name}[{i}]={x} outside {lo}..={hi}")));
            }
        }
    }
    if !req.saturation.is_finite() || !(0.0..=3.0).contains(&req.saturation) {
        return Err(inp(format!("saturation {} outside 0..=3", req.saturation)));
    }
    for (name, pts) in [
        ("master", &req.curves.master),
        ("red", &req.curves.red),
        ("green", &req.curves.green),
        ("blue", &req.curves.blue),
    ] {
        validate_curve(name, pts)?;
    }
    let h = &req.hsl;
    if !h.hue_center_deg.is_finite() || !(0.0..360.0).contains(&h.hue_center_deg) {
        return Err(inp("hsl.hue_center_deg outside 0..360"));
    }
    if !h.hue_width_deg.is_finite() || !(0.0..=360.0).contains(&h.hue_width_deg) {
        return Err(inp("hsl.hue_width_deg outside 0..=360"));
    }
    if !h.hue_shift_deg.is_finite() || !(-180.0..=180.0).contains(&h.hue_shift_deg) {
        return Err(inp("hsl.hue_shift_deg outside -180..=180"));
    }
    for (n, v) in [("sat_scale", h.sat_scale), ("lum_scale", h.lum_scale)] {
        if !v.is_finite() || !(0.0..=3.0).contains(&v) {
            return Err(inp(format!("hsl.{n} {v} outside 0..=3")));
        }
    }
    let size = if req.lut_size == 0 { 33 } else { req.lut_size };
    if !(9..=65).contains(&size) {
        return Err(inp(format!("lut_size {size} outside 9..=65")));
    }
    if req.strength != 0.0 && !(0.0..=1.0).contains(&req.strength) {
        return Err(inp(format!("strength {} outside 0..=1", req.strength)));
    }
    Ok(size)
}

fn validate_curve(name: &str, pts: &[[f64; 2]]) -> Result<()> {
    if pts.is_empty() {
        return Ok(());
    }
    if pts.len() < 2 || pts.len() > 32 {
        return Err(inp(format!("curves.{name}: {} points (need 2..=32)", pts.len())));
    }
    let mut prev = -1.0f64;
    for p in pts {
        if !p[0].is_finite() || !p[1].is_finite() || !(0.0..=1.0).contains(&p[0]) || !(0.0..=1.0).contains(&p[1]) {
            return Err(inp(format!("curves.{name}: point {p:?} outside 0..=1")));
        }
        if p[0] <= prev {
            return Err(inp(format!("curves.{name}: x must strictly increase")));
        }
        prev = p[0];
    }
    Ok(())
}

// ------------------------------------------------------------------- curves

/// Monotone cubic (Fritsch–Carlson PCHIP) evaluation; identity
/// for an empty point list, clamped flat outside the end points.
pub fn eval_curve(pts: &[[f64; 2]], x: f64) -> f64 {
    if pts.is_empty() {
        return x;
    }
    if x <= pts[0][0] {
        // Extend from origin slope if first point is not at 0.
        if pts[0][0] > 0.0 {
            return (pts[0][1] * (x / pts[0][0])).clamp(0.0, 1.0);
        }
        return pts[0][1];
    }
    let last = pts[pts.len() - 1];
    if x >= last[0] {
        if last[0] < 1.0 {
            let t = (x - last[0]) / (1.0 - last[0]);
            return (last[1] + (1.0 - last[1]) * t).clamp(0.0, 1.0);
        }
        return last[1];
    }
    let n = pts.len();
    let mut d = vec![0.0; n - 1];
    for i in 0..n - 1 {
        d[i] = (pts[i + 1][1] - pts[i][1]) / (pts[i + 1][0] - pts[i][0]);
    }
    let mut m = vec![0.0; n];
    m[0] = d[0];
    m[n - 1] = d[n - 2];
    for i in 1..n - 1 {
        if d[i - 1] * d[i] <= 0.0 {
            m[i] = 0.0;
        } else {
            let h0 = pts[i][0] - pts[i - 1][0];
            let h1 = pts[i + 1][0] - pts[i][0];
            let w0 = 2.0 * h1 + h0;
            let w1 = h1 + 2.0 * h0;
            m[i] = (w0 + w1) / (w0 / d[i - 1] + w1 / d[i]);
        }
    }
    let mut i = 0;
    while i < n - 2 && x > pts[i + 1][0] {
        i += 1;
    }
    let h = pts[i + 1][0] - pts[i][0];
    let t = (x - pts[i][0]) / h;
    let t2 = t * t;
    let t3 = t2 * t;
    let y = (2.0 * t3 - 3.0 * t2 + 1.0) * pts[i][1]
        + (t3 - 2.0 * t2 + t) * h * m[i]
        + (-2.0 * t3 + 3.0 * t2) * pts[i + 1][1]
        + (t3 - t2) * h * m[i + 1];
    y.clamp(0.0, 1.0)
}

// ---------------------------------------------------------------- HSL maths

fn rgb_to_hsv(r: f64, g: f64, b: f64) -> (f64, f64, f64) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d < 1e-9 {
        0.0
    } else if max == r {
        60.0 * (((g - b) / d) % 6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    let h = if h < 0.0 { h + 360.0 } else { h };
    let s = if max < 1e-9 { 0.0 } else { d / max };
    (h, s, max)
}

fn hsv_to_rgb(h: f64, s: f64, v: f64) -> (f64, f64, f64) {
    let h = ((h % 360.0) + 360.0) % 360.0;
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = v - c;
    let (r, g, b) = if h < 60.0 {
        (c, x, 0.0)
    } else if h < 120.0 {
        (x, c, 0.0)
    } else if h < 180.0 {
        (0.0, c, x)
    } else if h < 240.0 {
        (0.0, x, c)
    } else if h < 300.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };
    (r + m, g + m, b + m)
}

/// Qualifier weight: 1 inside the band, smoothstep falloff over
/// the outer half of the band width; desaturated pixels (grey)
/// get weight scaled by saturation so neutrals stay neutral.
fn hsl_weight(hue: f64, sat: f64, q: &HslQualifier) -> f64 {
    if q.hue_width_deg <= 0.0 {
        return 0.0;
    }
    let mut dist = (hue - q.hue_center_deg).abs() % 360.0;
    if dist > 180.0 {
        dist = 360.0 - dist;
    }
    let half = q.hue_width_deg / 2.0;
    let inner = half * 0.5;
    let w = if dist <= inner {
        1.0
    } else if dist >= half {
        0.0
    } else {
        let t = (dist - inner) / (half - inner);
        1.0 - t * t * (3.0 - 2.0 * t)
    };
    w * (sat * 4.0).clamp(0.0, 1.0)
}

// --------------------------------------------------------------- LUT baking

/// One pixel through wheels -> curves -> saturation -> HSL.
pub fn grade_pixel(req: &GradeRequest, rgb: [f64; 3]) -> [f64; 3] {
    let chan_curves = [&req.curves.red, &req.curves.green, &req.curves.blue];
    let mut out = [0.0; 3];
    for i in 0..3 {
        let mut v = (rgb[i] * req.gain[i] + req.lift[i]).clamp(0.0, 1.0);
        v = v.powf(1.0 + req.gamma[i]);
        v = eval_curve(&req.curves.master, v);
        v = eval_curve(chan_curves[i], v);
        out[i] = v.clamp(0.0, 1.0);
    }
    if (req.saturation - 1.0).abs() > 1e-9 {
        let luma = 0.2126 * out[0] + 0.7152 * out[1] + 0.0722 * out[2];
        for v in out.iter_mut() {
            *v = (luma + (*v - luma) * req.saturation).clamp(0.0, 1.0);
        }
    }
    if req.hsl.hue_width_deg > 0.0 {
        let (h, s, v) = rgb_to_hsv(out[0], out[1], out[2]);
        let w = hsl_weight(h, s, &req.hsl);
        if w > 0.0 {
            let h2 = h + req.hsl.hue_shift_deg * w;
            let s2 = (s * (1.0 + (req.hsl.sat_scale - 1.0) * w)).clamp(0.0, 1.0);
            let v2 = (v * (1.0 + (req.hsl.lum_scale - 1.0) * w)).clamp(0.0, 1.0);
            let (r, g, b) = hsv_to_rgb(h2, s2, v2);
            out = [r.clamp(0.0, 1.0), g.clamp(0.0, 1.0), b.clamp(0.0, 1.0)];
        }
    }
    out
}

/// Bake any pixel function into .cube text (blue fastest? No —
/// .cube order is red fastest, then green, then blue).
pub fn bake_cube<F: Fn([f64; 3]) -> [f64; 3]>(size: u32, title: &str, f: F) -> String {
    let n = size as usize;
    let mut s = String::with_capacity(n * n * n * 24);
    s.push_str(&format!("TITLE \"{title}\"\nLUT_3D_SIZE {size}\nDOMAIN_MIN 0.0 0.0 0.0\nDOMAIN_MAX 1.0 1.0 1.0\n"));
    for b in 0..n {
        for g in 0..n {
            for r in 0..n {
                let inp = [
                    r as f64 / (n - 1) as f64,
                    g as f64 / (n - 1) as f64,
                    b as f64 / (n - 1) as f64,
                ];
                let o = f(inp);
                s.push_str(&format!("{:.6} {:.6} {:.6}\n", o[0], o[1], o[2]));
            }
        }
    }
    s
}

fn temp_cube(tag: &str) -> PathBuf {
    std::env::temp_dir().join(format!("ali-studio-grade-{tag}-{}.cube", std::process::id()))
}

fn render_with_lut(source: &Path, output: &Path, cube_text: &str, what: &str) -> Result<()> {
    // Validate our own generated LUT before ffmpeg sees it.
    crate::color_audio::parse_cube(cube_text, "generated grade LUT")
        .map_err(|e| DriverError::Input(format!("generated LUT invalid: {e}")))?;
    let cube = temp_cube(what);
    std::fs::write(&cube, cube_text).map_err(|e| inp(format!("write temp LUT: {e}")))?;
    let filter = format!("lut3d=file={}:interp=tetrahedral", esc_filter_path_unquoted(&cube));
    let args: Vec<String> = vec![
        "-y".into(), "-v".into(), "error".into(),
        "-i".into(), source.to_string_lossy().into_owned(),
        "-vf".into(), filter,
        "-c:v".into(), "libx264".into(), "-preset".into(), "veryfast".into(),
        "-pix_fmt".into(), "yuv420p".into(),
        "-c:a".into(), "copy".into(),
        output.to_string_lossy().into_owned(),
    ];
    let r = run_ffmpeg(&args, what);
    let _ = std::fs::remove_file(&cube);
    r.map(|_| ())
}

fn finish_render(req: &GradeRequest, source: &Path, output: &Path, notes: Vec<String>) -> Result<GradeResult> {
    let (sw, sh, sdur, _) = probe(source)?;
    let (w, h, dur, _) = probe(output)?;
    let verified = w == sw && h == sh && w > 0 && (dur as i64 - sdur as i64).abs() <= 250;
    Ok(GradeResult {
        action: req.action.clone(),
        output: output.display().to_string(),
        width: w,
        height: h,
        duration_ms: dur,
        verified,
        notes,
        ..Default::default()
    })
}

// -------------------------------------------------------------------- stats

/// Decode one frame (<=320px wide) as rgb24 and measure it.
pub fn frame_stats(source: &Path, at_ms: u64) -> Result<FrameStats> {
    let (sw, sh, dur, _) = probe(source)?;
    if sw == 0 || sh == 0 {
        return Err(DriverError::Unsupported(format!(
            "no video stream in {} — frame stats need video",
            source.display()
        )));
    }
    let at = if dur > 0 && at_ms >= dur { dur.saturating_sub(1) } else { at_ms };
    let w = sw.min(320);
    let h = ((sh as f64 * w as f64 / sw as f64).round() as u32).max(2) & !1;
    let args: Vec<String> = vec![
        "-v".into(), "error".into(),
        "-ss".into(), format!("{:.3}", at as f64 / 1000.0),
        "-i".into(), source.to_string_lossy().into_owned(),
        "-frames:v".into(), "1".into(),
        "-vf".into(), format!("scale={w}:{h}"),
        "-f".into(), "rawvideo".into(), "-pix_fmt".into(), "rgb24".into(),
        "pipe:1".into(),
    ];
    let out = std::process::Command::new("ffmpeg")
        .args(&args)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .map_err(|e| DriverError::MissingTool(format!("failed to spawn ffmpeg: {e}")))?;
    if !out.status.success() {
        return Err(DriverError::FfmpegError(format!(
            "ffmpeg frame decode exit {}: {}",
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    let px = &out.stdout;
    let count = px.len() / 3;
    if count == 0 {
        return Err(DriverError::NotMeasured(format!(
            "no frame decoded at {at}ms from {}",
            source.display()
        )));
    }
    let mut sum = [0f64; 3];
    let mut sumsq = [0f64; 3];
    let mut hist = vec![0f64; 16];
    let (mut lsum, mut lsumsq) = (0f64, 0f64);
    for i in 0..count {
        let (r, g, b) = (
            px[i * 3] as f64 / 255.0,
            px[i * 3 + 1] as f64 / 255.0,
            px[i * 3 + 2] as f64 / 255.0,
        );
        for (c, v) in [r, g, b].iter().enumerate() {
            sum[c] += v;
            sumsq[c] += v * v;
        }
        let l = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        lsum += l;
        lsumsq += l * l;
        hist[((l * 16.0) as usize).min(15)] += 1.0;
    }
    let n = count as f64;
    let mean = [sum[0] / n, sum[1] / n, sum[2] / n];
    let std = [
        (sumsq[0] / n - mean[0] * mean[0]).max(0.0).sqrt(),
        (sumsq[1] / n - mean[1] * mean[1]).max(0.0).sqrt(),
        (sumsq[2] / n - mean[2] * mean[2]).max(0.0).sqrt(),
    ];
    let luma_mean = lsum / n;
    Ok(FrameStats {
        at_ms: at,
        width: w,
        height: h,
        mean,
        std,
        luma_mean,
        luma_std: (lsumsq / n - luma_mean * luma_mean).max(0.0).sqrt(),
        luma_hist: hist.iter().map(|c| c / n).collect(),
    })
}

// ------------------------------------------------------------------- actions

fn is_neutral(req: &GradeRequest) -> bool {
    req.lift.iter().all(|v| *v == 0.0)
        && req.gamma.iter().all(|v| *v == 0.0)
        && req.gain.iter().all(|v| *v == 1.0)
        && req.saturation == 1.0
        && req.curves.is_empty()
        && req.hsl.hue_width_deg == 0.0
}

pub fn run_grade(req: &GradeRequest) -> Result<GradeResult> {
    let size = validate(req)?;
    match req.action.as_str() {
        "grade" => {
            let source = require_source(req)?;
            let output = require_output(req)?;
            check_input_output(&source, &output)?;
            let cube = bake_cube(size, "Ali Studio grade", |p| grade_pixel(req, p));
            render_with_lut(&source, &output, &cube, "grade")?;
            let mut r = finish_render(req, &source, &output, vec![
                "wheels/curves/saturation/HSL composed in Rust into a generated 3D LUT, applied lut3d tetrahedral".into(),
                "HSL qualifier is a hue-distance weighted LUT adjustment (no spatial matte/tracking)".into(),
            ])?;
            r.lut_size = size;
            if is_neutral(req) {
                r.notes.push("all grade parameters neutral — output is a re-encode, colours unchanged".into());
            }
            Ok(r)
        }
        "curves" => {
            let source = require_source(req)?;
            let output = require_output(req)?;
            check_input_output(&source, &output)?;
            if req.curves.is_empty() {
                return Err(inp("curves action needs at least one of curves.master/red/green/blue"));
            }
            let fmt_pts = |pts: &[[f64; 2]]| {
                pts.iter().map(|p| format!("{:.4}/{:.4}", p[0], p[1])).collect::<Vec<_>>().join(" ")
            };
            let mut parts: Vec<String> = Vec::new();
            if !req.curves.master.is_empty() {
                parts.push(format!("master='{}'", fmt_pts(&req.curves.master)));
            }
            if !req.curves.red.is_empty() {
                parts.push(format!("r='{}'", fmt_pts(&req.curves.red)));
            }
            if !req.curves.green.is_empty() {
                parts.push(format!("g='{}'", fmt_pts(&req.curves.green)));
            }
            if !req.curves.blue.is_empty() {
                parts.push(format!("b='{}'", fmt_pts(&req.curves.blue)));
            }
            let filter = format!("format=rgb24,curves={}:interp=pchip,format=yuv420p", parts.join(":"));
            let args: Vec<String> = vec![
                "-y".into(), "-v".into(), "error".into(),
                "-i".into(), source.to_string_lossy().into_owned(),
                "-vf".into(), filter,
                "-c:v".into(), "libx264".into(), "-preset".into(), "veryfast".into(),
                "-pix_fmt".into(), "yuv420p".into(), "-c:a".into(), "copy".into(),
                output.to_string_lossy().into_owned(),
            ];
            run_ffmpeg(&args, "curves")?;
            finish_render(req, &source, &output, vec![
                "ffmpeg curves filter with caller control points (psfile-free inline points)".into(),
            ])
        }
        "lut-export" => {
            let output = require_output(req)?;
            if output.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref() != Some("cube") {
                return Err(inp("lut-export output must end .cube"));
            }
            if let Some(parent) = output.parent() {
                if !parent.as_os_str().is_empty() && !parent.is_dir() {
                    return Err(inp(format!("output directory does not exist: {}", parent.display())));
                }
            }
            let cube = bake_cube(size, "Ali Studio grade", |p| grade_pixel(req, p));
            crate::color_audio::parse_cube(&cube, "generated grade LUT")
                .map_err(|e| DriverError::Input(format!("generated LUT invalid: {e}")))?;
            std::fs::write(&output, &cube).map_err(|e| inp(format!("write {}: {e}", output.display())))?;
            Ok(GradeResult {
                action: req.action.clone(),
                output: output.display().to_string(),
                verified: true,
                lut_size: size,
                notes: vec![format!("{size}^3 .cube baked in Rust from wheels/curves/saturation/HSL and re-validated")],
                ..Default::default()
            })
        }
        "stats" => {
            let source = require_source(req)?;
            let stats = frame_stats(&source, req.at_ms)?;
            let mut notes = vec!["per-channel mean/std + 16-bucket luma histogram measured in Rust from a decoded frame (<=320px wide)".into()];
            if !req.output.trim().is_empty() {
                let out = PathBuf::from(&req.output);
                let json = serde_json::to_string_pretty(&stats).unwrap_or_default();
                std::fs::write(&out, json).map_err(|e| inp(format!("write {}: {e}", out.display())))?;
                notes.push(format!("stats JSON written to {}", out.display()));
            }
            Ok(GradeResult {
                action: req.action.clone(),
                output: req.output.clone(),
                width: stats.width,
                height: stats.height,
                verified: true,
                stats_before: Some(stats),
                notes,
                ..Default::default()
            })
        }
        "match" => {
            let source = require_source(req)?;
            let output = require_output(req)?;
            check_input_output(&source, &output)?;
            let reference = req
                .reference
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .map(PathBuf::from)
                .ok_or_else(|| inp("match action needs reference"))?;
            if !reference.is_file() {
                return Err(inp(format!("reference not found: {}", reference.display())));
            }
            let before = frame_stats(&source, req.at_ms)?;
            let refr = frame_stats(&reference, req.at_ms)?;
            let strength = if req.strength == 0.0 { 1.0 } else { req.strength };
            let mut affine = [[1.0f64, 0.0f64]; 3];
            for c in 0..3 {
                let a_full = if before.std[c] > 1e-4 && req.match_saturation {
                    (refr.std[c] / before.std[c]).clamp(0.5, 2.0)
                } else {
                    1.0
                };
                let b_full = refr.mean[c] - a_full * before.mean[c];
                affine[c] = [
                    1.0 + (a_full - 1.0) * strength,
                    b_full * strength,
                ];
            }
            // Optional extra grade on top of the match.
            let cube = bake_cube(size, "Ali Studio shot match", |p| {
                let matched = [
                    (p[0] * affine[0][0] + affine[0][1]).clamp(0.0, 1.0),
                    (p[1] * affine[1][0] + affine[1][1]).clamp(0.0, 1.0),
                    (p[2] * affine[2][0] + affine[2][1]).clamp(0.0, 1.0),
                ];
                grade_pixel(req, matched)
            });
            render_with_lut(&source, &output, &cube, "match")?;
            let after = frame_stats(&output, req.at_ms)?;
            let delta = |s: &FrameStats| {
                (0..3).map(|c| (s.mean[c] - refr.mean[c]).abs()).sum::<f64>() / 3.0
            };
            let mut r = finish_render(req, &source, &output, vec![
                "global per-channel mean/std (first/second moment) matching baked into a generated LUT; gain clamped 0.5..=2".into(),
                format!("strength {strength}; after-stats re-measured on the written file"),
            ])?;
            r.lut_size = size;
            r.match_affine = Some(affine);
            r.mean_delta_before = Some(delta(&before));
            r.mean_delta_after = Some(delta(&after));
            r.stats_before = Some(before);
            r.stats_reference = Some(refr);
            r.stats_after = Some(after);
            Ok(r)
        }
        other => Err(inp(format!(
            "unknown grade action {other:?} (grade|curves|match|lut-export|stats)"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curve_identity_and_pchip_monotone() {
        assert_eq!(eval_curve(&[], 0.37), 0.37);
        let pts = [[0.0, 0.0], [0.25, 0.1], [0.5, 0.5], [0.75, 0.9], [1.0, 1.0]];
        let mut prev = -1.0;
        for i in 0..=100 {
            let y = eval_curve(&pts, i as f64 / 100.0);
            assert!(y >= prev - 1e-9, "not monotone at {i}: {y} < {prev}");
            prev = y;
        }
        assert!((eval_curve(&pts, 0.5) - 0.5).abs() < 1e-9);
        assert!(eval_curve(&pts, 0.25) < 0.25);
    }

    #[test]
    fn wheels_neutral_and_directions() {
        let req = GradeRequest::default();
        assert_eq!(grade_pixel(&req, [0.2, 0.5, 0.8]), [0.2, 0.5, 0.8]);
        let mut r = GradeRequest::default();
        r.lift = [0.1, 0.0, 0.0];
        assert!(grade_pixel(&r, [0.0, 0.0, 0.0])[0] > 0.09);
        r = GradeRequest::default();
        r.gain = [2.0, 1.0, 1.0];
        assert_eq!(grade_pixel(&r, [0.25, 0.5, 0.5])[0], 0.5);
        r = GradeRequest::default();
        r.gamma = [1.0, 0.0, 0.0];
        assert!(grade_pixel(&r, [0.5, 0.5, 0.5])[0] < 0.5);
        r = GradeRequest::default();
        r.saturation = 0.0;
        let g = grade_pixel(&r, [1.0, 0.0, 0.0]);
        assert!((g[0] - g[1]).abs() < 1e-9 && (g[0] - 0.2126).abs() < 1e-9);
    }

    #[test]
    fn hsl_qualifier_targets_band_only() {
        let mut r = GradeRequest::default();
        r.hsl = HslQualifier {
            hue_center_deg: 0.0,
            hue_width_deg: 60.0,
            hue_shift_deg: 0.0,
            sat_scale: 0.0,
            lum_scale: 1.0,
        };
        // Pure red is inside the band -> desaturated.
        let red = grade_pixel(&r, [1.0, 0.0, 0.0]);
        assert!((red[0] - red[1]).abs() < 0.05, "red not desaturated: {red:?}");
        // Pure blue is outside -> unchanged.
        assert_eq!(grade_pixel(&r, [0.0, 0.0, 1.0]), [0.0, 0.0, 1.0]);
        // Grey stays grey even in-band (saturation-weighted).
        assert_eq!(grade_pixel(&r, [0.5, 0.5, 0.5]), [0.5, 0.5, 0.5]);
    }

    #[test]
    fn cube_bakes_and_validates() {
        let req = GradeRequest::default();
        let cube = bake_cube(9, "t", |p| grade_pixel(&req, p));
        let info = crate::color_audio::parse_cube(&cube, "t").unwrap();
        assert_eq!(info.size, 9);
        assert_eq!(info.entries, 729);
    }

    #[test]
    fn validation_refuses_bad_params() {
        let mut r = GradeRequest::default();
        r.action = "grade".into();
        r.gain = [9.0, 1.0, 1.0];
        assert!(run_grade(&r).is_err());
        let mut r = GradeRequest::default();
        r.action = "bogus".into();
        let e = run_grade(&r).unwrap_err();
        assert_eq!(e.mcp_kind(), "input");
        let mut r = GradeRequest::default();
        r.action = "curves".into();
        r.curves.master = vec![[0.5, 0.5], [0.25, 0.2]];
        assert!(run_grade(&r).is_err());
    }
}
