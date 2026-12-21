//! Multi-round-10 Round AC: colour match + white balance,
//! native Rust. Specialist companion to grade.rs (which has
//! single-frame mean/std match): multi-frame sampled stats
//! with percentiles, gray-world white balance (measured gains,
//! highlight cap, soft shoulder — prep-proven), Kelvin/tint
//! approximation, stronger multi-frame match, and skin-hue
//! protection (hue-band attenuation inside the LUT pixel
//! function; no face/skin detection, red/orange objects in
//! band are also protected — labelled). Everything renders
//! through one generated .cube LUT via grade::bake_cube.
//! No weights, no AI.

use crate::driver_common::{check_input_output, DriverError};
use crate::grade::bake_cube;
use crate::render_util::{inp, probe_media, run_ffmpeg, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ColorMatchRequest {
    /// white-balance|match|skin-protect|kelvin|stats
    pub action: String,
    #[serde(default)]
    pub source: Option<String>,
    /// match: reference clip to match towards.
    #[serde(default)]
    pub reference: Option<String>,
    #[serde(default)]
    pub output: String,
    /// 0..1 blend (0 = default 1.0 for wb/match).
    #[serde(default)]
    pub strength: f64,
    /// Frames sampled across the clip (0 = 5, max 25).
    #[serde(default)]
    pub samples: u32,
    /// Skin-hue protection 0..1 applied to the transform.
    #[serde(default)]
    pub skin_protect: f64,
    /// skin-protect action: saturation factor (0 = 0.5).
    #[serde(default)]
    pub saturation: f64,
    /// skin-protect action: hue shift degrees.
    #[serde(default)]
    pub hue_shift_deg: f64,
    /// kelvin action: colour temperature (0 = 6500).
    #[serde(default)]
    pub kelvin: f64,
    /// kelvin action: green(-)/magenta(+) tint -1..1.
    #[serde(default)]
    pub tint: f64,
    /// white-balance: anchor exposure to green channel.
    #[serde(default)]
    pub anchor_green: bool,
}

impl Default for ColorMatchRequest {
    fn default() -> Self {
        Self {
            action: "white-balance".into(), source: None, reference: None,
            output: String::new(), strength: 0.0, samples: 0,
            skin_protect: 0.0, saturation: 0.0, hue_shift_deg: 0.0,
            kelvin: 0.0, tint: 0.0, anchor_green: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ClipStats {
    pub frames: u32,
    /// Per-channel mean 0..1 (R,G,B), trimmed (excl. clipped).
    pub mean: [f64; 3],
    pub std: [f64; 3],
    /// Per-channel 99th percentile 0..1.
    pub p99: [f64; 3],
    pub luma_mean: f64,
    /// max(mean)-min(mean): colour cast spread.
    pub spread: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ColorMatchResult {
    pub action: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub gains: [f64; 3],
    pub match_affine: Option<[[f64; 2]; 3]>,
    pub stats_before: Option<ClipStats>,
    pub stats_reference: Option<ClipStats>,
    pub stats_after: Option<ClipStats>,
    pub spread_before: Option<f64>,
    pub spread_after: Option<f64>,
    pub mean_delta_before: Option<f64>,
    pub mean_delta_after: Option<f64>,
    pub verified: bool,
    pub notes: Vec<String>,
}

// ---------------------------------------------------------------- stats

/// Sample `samples` frames across the clip (<=320px wide,
/// rgb24) and aggregate trimmed mean/std/p99 per channel.
/// Near-black and clipped pixels are excluded from the mean
/// so speculars/shadows do not skew gray-world.
pub fn clip_stats(source: &Path, samples: u32) -> Result<ClipStats> {
    let info = probe_media(source)?;
    if info.width == 0 {
        return Err(DriverError::Unsupported(format!(
            "color-match: no video stream in {}", source.display())));
    }
    let samples = samples.clamp(1, 25);
    let w = info.width.min(320);
    let h = ((info.height as f64 * w as f64 / info.width as f64).round() as u32).max(2) & !1;
    let mut hist = [[0u64; 256]; 3];
    let (mut sum, mut sumsq, mut count) = ([0f64; 3], [0f64; 3], 0u64);
    let mut frames = 0u32;
    for i in 0..samples {
        let frac = if samples == 1 { 0.5 } else { 0.05 + 0.9 * i as f64 / (samples - 1) as f64 };
        let at_ms = (info.duration_ms as f64 * frac) as u64;
        let args: Vec<String> = vec![
            "-v".into(), "error".into(),
            "-ss".into(), format!("{:.3}", at_ms as f64 / 1000.0),
            "-i".into(), source.to_string_lossy().into_owned(),
            "-frames:v".into(), "1".into(),
            "-vf".into(), format!("scale={w}:{h}"),
            "-f".into(), "rawvideo".into(), "-pix_fmt".into(), "rgb24".into(),
            "pipe:1".into(),
        ];
        let out = std::process::Command::new("ffmpeg").args(&args)
            .stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped())
            .output()
            .map_err(|e| DriverError::MissingTool(format!("failed to spawn ffmpeg: {e}")))?;
        if !out.status.success() || out.stdout.len() < 3 { continue; }
        frames += 1;
        for px in out.stdout.chunks_exact(3) {
            let (r, g, b) = (px[0], px[1], px[2]);
            for (c, v) in [r, g, b].iter().enumerate() { hist[c][*v as usize] += 1; }
            // Trimmed: skip near-black and any-channel clipped.
            if r.max(g).max(b) < 8 || r.max(g).max(b) > 250 { continue; }
            count += 1;
            for (c, v) in [r, g, b].iter().enumerate() {
                let x = *v as f64 / 255.0;
                sum[c] += x;
                sumsq[c] += x * x;
            }
        }
    }
    if frames == 0 || count == 0 {
        return Err(DriverError::NotMeasured(format!(
            "color-match: no measurable frames in {}", source.display())));
    }
    let n = count as f64;
    let mean = [sum[0] / n, sum[1] / n, sum[2] / n];
    let std = [
        (sumsq[0] / n - mean[0] * mean[0]).max(0.0).sqrt(),
        (sumsq[1] / n - mean[1] * mean[1]).max(0.0).sqrt(),
        (sumsq[2] / n - mean[2] * mean[2]).max(0.0).sqrt(),
    ];
    let mut p99 = [1.0f64; 3];
    for c in 0..3 {
        let total: u64 = hist[c].iter().sum();
        let target = (total as f64 * 0.99) as u64;
        let mut acc = 0u64;
        for (v, cnt) in hist[c].iter().enumerate() {
            acc += cnt;
            if acc >= target { p99[c] = v as f64 / 255.0; break; }
        }
    }
    Ok(ClipStats {
        frames,
        mean,
        std,
        p99,
        luma_mean: 0.2126 * mean[0] + 0.7152 * mean[1] + 0.0722 * mean[2],
        spread: mean.iter().cloned().fold(f64::MIN, f64::max)
            - mean.iter().cloned().fold(f64::MAX, f64::min),
    })
}

// ---------------------------------------------------------------- pixel math

pub fn rgb_to_hsv(r: f64, g: f64, b: f64) -> (f64, f64, f64) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d < 1e-9 { 0.0 }
        else if max == r { 60.0 * (((g - b) / d) % 6.0) }
        else if max == g { 60.0 * ((b - r) / d + 2.0) }
        else { 60.0 * ((r - g) / d + 4.0) };
    (if h < 0.0 { h + 360.0 } else { h }, if max < 1e-9 { 0.0 } else { d / max }, max)
}

pub fn hsv_to_rgb(h: f64, s: f64, v: f64) -> [f64; 3] {
    let h = ((h % 360.0) + 360.0) % 360.0;
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = v - c;
    let (r, g, b) = if h < 60.0 { (c, x, 0.0) }
        else if h < 120.0 { (x, c, 0.0) }
        else if h < 180.0 { (0.0, c, x) }
        else if h < 240.0 { (0.0, x, c) }
        else if h < 300.0 { (x, 0.0, c) }
        else { (c, 0.0, x) };
    [r + m, g + m, b + m]
}

/// Skin-hue weight: 1 at hue ~25deg, smoothstep falloff over
/// +-30deg, saturation-weighted so neutrals stay neutral.
/// Hue band only — not skin/face detection.
pub fn skin_weight(rgb: [f64; 3]) -> f64 {
    let (h, s, _v) = rgb_to_hsv(rgb[0], rgb[1], rgb[2]);
    let mut dist = (h - 25.0).abs() % 360.0;
    if dist > 180.0 { dist = 360.0 - dist; }
    let w = if dist <= 15.0 { 1.0 }
        else if dist >= 45.0 { 0.0 }
        else {
            let t = (dist - 15.0) / 30.0;
            1.0 - t * t * (3.0 - 2.0 * t)
        };
    w * (s * 4.0).clamp(0.0, 1.0)
}

/// Soft shoulder above 0.85 so WB gains do not hard-clip
/// highlights in the baked LUT.
pub fn soft_shoulder(y: f64) -> f64 {
    if y <= 0.85 { y.max(0.0) }
    else { 0.85 + 0.15 * (1.0 - (-(y - 0.85) / 0.15).exp()) }
}

/// Gray-world gains from measured means, with highlight cap
/// from p99 and optional green anchor. Pure.
pub fn gray_world_gains(stats: &ClipStats, strength: f64, anchor_green: bool) -> ([f64; 3], f64) {
    let gray = (stats.mean[0] + stats.mean[1] + stats.mean[2]) / 3.0;
    let mut gains = [0.0; 3];
    for c in 0..3 {
        let raw = if stats.mean[c] > 1e-6 { gray / stats.mean[c] } else { 1.0 };
        gains[c] = 1.0 + (raw - 1.0) * strength;
    }
    if anchor_green && gains[1] > 1e-6 {
        let g = gains[1];
        for v in gains.iter_mut() { *v /= g; }
    }
    // Highlight cap: scale all gains so p99*gain <= 0.98.
    let worst = (0..3).map(|c| stats.p99[c] * gains[c]).fold(0.0f64, f64::max);
    let cap = if worst > 0.98 { 0.98 / worst } else { 1.0 };
    if cap < 1.0 {
        for v in gains.iter_mut() { *v *= cap; }
    }
    (gains, cap)
}

/// Kelvin -> RGB gains (Tanner Helland approximation),
/// normalised so 6500K = [1,1,1]; tint shifts green.
pub fn kelvin_gains(kelvin: f64, tint: f64) -> [f64; 3] {
    fn rgb_at(k: f64) -> [f64; 3] {
        let t = (k / 100.0).clamp(10.0, 400.0);
        let r = if t <= 66.0 { 255.0 } else { 329.698727446 * (t - 60.0).powf(-0.1332047592) };
        let g = if t <= 66.0 {
            99.4708025861 * t.ln() - 161.1195681661
        } else {
            288.1221695283 * (t - 60.0).powf(-0.0755148492)
        };
        let b = if t >= 66.0 { 255.0 }
            else if t <= 19.0 { 0.0 }
            else { 138.5177312231 * (t - 10.0).ln() - 305.0447927307 };
        [r.clamp(0.0, 255.0), g.clamp(0.0, 255.0), b.clamp(0.0, 255.0)]
    }
    // Gains that neutralise a light of this temperature,
    // relative to 6500K: gain_c = ref_c / rgb_c(kelvin).
    let (rgb, ref_rgb) = (rgb_at(kelvin), rgb_at(6500.0));
    let mut gains = [0.0; 3];
    for c in 0..3 {
        gains[c] = if rgb[c] > 1.0 { ref_rgb[c] / rgb[c] } else { 1.0 };
    }
    gains[1] *= 1.0 - 0.3 * tint.clamp(-1.0, 1.0);
    gains
}

/// Apply transform with skin-hue attenuation.
fn with_skin_protect<F: Fn([f64; 3]) -> [f64; 3]>(rgb: [f64; 3], protect: f64, f: F) -> [f64; 3] {
    let out = f(rgb);
    if protect <= 0.0 { return out; }
    let keep = (protect.clamp(0.0, 1.0) * skin_weight(rgb)).clamp(0.0, 1.0);
    [
        out[0] + (rgb[0] - out[0]) * keep,
        out[1] + (rgb[1] - out[1]) * keep,
        out[2] + (rgb[2] - out[2]) * keep,
    ]
}

// ---------------------------------------------------------------- render

fn esc_filter_path_unquoted(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
        .replace(':', "\\:").replace('\'', "\\'").replace('[', "\\[")
        .replace(']', "\\]").replace(',', "\\,").replace(';', "\\;")
}

fn render_lut<F: Fn([f64; 3]) -> [f64; 3]>(
    source: &Path, output: &Path, title: &str, pixel: F,
) -> Result<()> {
    check_input_output(source, output)?;
    if let Some(parent) = output.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| inp(format!("color-match: output dir: {e}")))?;
    }
    let cube_text = bake_cube(33, title, pixel);
    crate::color_audio::parse_cube(&cube_text, "generated color-match LUT")
        .map_err(|e| inp(format!("color-match: generated LUT invalid: {e}")))?;
    let cube: PathBuf = std::env::temp_dir()
        .join(format!("ali-studio-colormatch-{}-{title}.cube", std::process::id()));
    std::fs::write(&cube, &cube_text)
        .map_err(|e| inp(format!("color-match: write temp LUT: {e}")))?;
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
    let r = run_ffmpeg(&args, "color-match");
    let _ = std::fs::remove_file(&cube);
    r.map(|_| ())
}

fn mean_delta(a: &ClipStats, b: &ClipStats) -> f64 {
    (0..3).map(|c| (a.mean[c] - b.mean[c]).abs()).sum::<f64>() / 3.0
}

pub fn run_color_match(req: &ColorMatchRequest) -> Result<ColorMatchResult> {
    let action = req.action.as_str();
    if !matches!(action, "white-balance" | "match" | "skin-protect" | "kelvin" | "stats") {
        return Err(inp(format!(
            "color-match: unknown action {action:?} (white-balance|match|skin-protect|kelvin|stats)")));
    }
    let source_s = req.source.as_deref().filter(|s| !s.trim().is_empty())
        .ok_or_else(|| inp("color-match: source required"))?;
    let source = Path::new(source_s);
    let samples = if req.samples == 0 { 5 } else { req.samples };
    let strength = if req.strength == 0.0 { 1.0 } else { req.strength.clamp(0.0, 1.0) };
    let protect = req.skin_protect.clamp(0.0, 1.0);
    let before = clip_stats(source, samples)?;
    let mut result = ColorMatchResult {
        action: action.into(),
        output: req.output.clone(),
        gains: [1.0, 1.0, 1.0],
        spread_before: Some(before.spread),
        stats_before: Some(before.clone()),
        notes: vec![format!(
            "multi-frame stats: {} frame(s), trimmed mean (clipped/near-black excluded)",
            before.frames)],
        ..Default::default()
    };
    if action == "stats" {
        let info = probe_media(source)?;
        result.width = info.width;
        result.height = info.height;
        result.duration_ms = info.duration_ms;
        result.verified = true;
        return Ok(result);
    }
    if req.output.trim().is_empty() {
        return Err(inp(format!("color-match: {action} needs output path")));
    }
    let output = Path::new(&req.output);
    match action {
        "white-balance" => {
            let (gains, cap) = gray_world_gains(&before, strength, req.anchor_green);
            result.gains = gains;
            result.notes.push(format!(
                "gray-world gains r={:.3} g={:.3} b={:.3} strength={strength} highlight-cap={cap:.3} anchor_green={} (assumes average scene is neutral)",
                gains[0], gains[1], gains[2], req.anchor_green));
            render_lut(source, output, "wb", move |rgb| {
                with_skin_protect(rgb, protect, |p| [
                    soft_shoulder(p[0] * gains[0]),
                    soft_shoulder(p[1] * gains[1]),
                    soft_shoulder(p[2] * gains[2]),
                ])
            })?;
        }
        "kelvin" => {
            let kelvin = if req.kelvin == 0.0 { 6500.0 } else { req.kelvin };
            if !(1000.0..=20000.0).contains(&kelvin) {
                return Err(inp(format!("color-match: kelvin {kelvin} outside 1000..=20000")));
            }
            let gains = kelvin_gains(kelvin, req.tint);
            result.gains = gains;
            result.notes.push(format!(
                "kelvin {kelvin:.0}K tint {} gains r={:.3} g={:.3} b={:.3} (approximation, not measured WB)",
                req.tint, gains[0], gains[1], gains[2]));
            render_lut(source, output, "kelvin", move |rgb| {
                with_skin_protect(rgb, protect, |p| [
                    soft_shoulder(p[0] * gains[0]),
                    soft_shoulder(p[1] * gains[1]),
                    soft_shoulder(p[2] * gains[2]),
                ])
            })?;
        }
        "match" => {
            let ref_s = req.reference.as_deref().filter(|s| !s.trim().is_empty())
                .ok_or_else(|| inp("color-match: match needs reference clip"))?;
            let reference = clip_stats(Path::new(ref_s), samples)?;
            let mut affine = [[1.0f64, 0.0f64]; 3];
            for c in 0..3 {
                let a_raw = if before.std[c] > 1e-6 {
                    (reference.std[c] / before.std[c]).clamp(0.5, 2.0)
                } else { 1.0 };
                let a = 1.0 + (a_raw - 1.0) * strength;
                let b = (reference.mean[c] - a_raw * before.mean[c]) * strength;
                affine[c] = [a, b];
            }
            result.match_affine = Some(affine);
            result.mean_delta_before = Some(mean_delta(&before, &reference));
            result.stats_reference = Some(reference);
            result.notes.push(format!(
                "multi-frame match affine {affine:?} strength={strength} skin_protect={protect} (global moments, not per-shot)"));
            let render_affine = |affine: [[f64; 2]; 3]| {
                render_lut(source, output, "match", move |rgb| {
                    with_skin_protect(rgb, protect, |p| [
                        soft_shoulder(p[0] * affine[0][0] + affine[0][1]),
                        soft_shoulder(p[1] * affine[1][0] + affine[1][1]),
                        soft_shoulder(p[2] * affine[2][0] + affine[2][1]),
                    ])
                })
            };
            render_affine(affine)?;
            // Corrective second pass: shoulder/clipping/trimmed
            // stats skew the first affine; measure the written
            // file and compose a correction when still off.
            let reference = result.stats_reference.clone().unwrap();
            let mid = clip_stats(output, samples)?;
            let mid_delta = mean_delta(&mid, &reference);
            if mid_delta > 0.02 {
                let mut composed = affine;
                for c in 0..3 {
                    let a2 = if mid.std[c] > 1e-6 {
                        (reference.std[c] / mid.std[c]).clamp(0.7, 1.4)
                    } else { 1.0 };
                    let b2 = reference.mean[c] - a2 * mid.mean[c];
                    composed[c] = [a2 * affine[c][0], a2 * affine[c][1] + b2];
                }
                render_affine(composed)?;
                result.match_affine = Some(composed);
                result.notes.push(format!(
                    "corrective second pass composed (mid delta {mid_delta:.4})"));
            }
        }
        "skin-protect" => {
            let sat = if req.saturation == 0.0 { 0.5 } else { req.saturation.clamp(0.0, 3.0) };
            let shift = req.hue_shift_deg.clamp(-180.0, 180.0);
            let protect = if protect == 0.0 { 1.0 } else { protect };
            result.notes.push(format!(
                "saturation x{sat} hue shift {shift}deg attenuated on skin hues (protect={protect}); hue band only, no detection"));
            render_lut(source, output, "skin", move |rgb| {
                with_skin_protect(rgb, protect, |p| {
                    let (h, s, v) = rgb_to_hsv(p[0], p[1], p[2]);
                    hsv_to_rgb(h + shift, (s * sat).clamp(0.0, 1.0), v)
                })
            })?;
        }
        _ => unreachable!(),
    }
    if protect > 0.0 && action != "skin-protect" {
        result.notes.push(format!(
            "skin-hue protect {protect} applied (hue band ~25deg, not detection)"));
    }
    let src_info = probe_media(source)?;
    let out_info = probe_media(output)?;
    let after = clip_stats(output, samples)?;
    result.spread_after = Some(after.spread);
    if let Some(reference) = &result.stats_reference {
        result.mean_delta_after = Some(mean_delta(&after, reference));
    }
    result.stats_after = Some(after);
    result.width = out_info.width;
    result.height = out_info.height;
    result.duration_ms = out_info.duration_ms;
    result.verified = out_info.width == src_info.width
        && out_info.height == src_info.height
        && (out_info.duration_ms as i64 - src_info.duration_ms as i64).abs() <= 250;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stats(mean: [f64; 3], p99: [f64; 3]) -> ClipStats {
        ClipStats {
            frames: 5, mean, std: [0.2; 3], p99,
            luma_mean: 0.5,
            spread: mean.iter().cloned().fold(f64::MIN, f64::max)
                - mean.iter().cloned().fold(f64::MAX, f64::min),
        }
    }

    #[test]
    fn gray_world_converges_and_caps() {
        // Warm cast means from prep proof (177/131/72 of 255).
        let s = stats([177.63 / 255.0, 131.33 / 255.0, 72.22 / 255.0], [0.85, 0.8, 0.5]);
        let (gains, cap) = gray_world_gains(&s, 1.0, false);
        assert_eq!(cap, 1.0);
        let corrected = [s.mean[0] * gains[0], s.mean[1] * gains[1], s.mean[2] * gains[2]];
        let spread = corrected.iter().cloned().fold(f64::MIN, f64::max)
            - corrected.iter().cloned().fold(f64::MAX, f64::min);
        assert!(spread < 0.001, "spread {spread}");
        // Highlight cap engages when p99*gain would clip.
        let s2 = stats([0.7, 0.5, 0.3], [0.99, 0.99, 0.9]);
        let (g2, cap2) = gray_world_gains(&s2, 1.0, false);
        assert!(cap2 < 1.0);
        assert!(s2.p99[2] * g2[2] <= 0.981);
        // Green anchor keeps g gain at 1.
        let (g3, _) = gray_world_gains(&s, 1.0, true);
        assert!((g3[1] - 1.0).abs() < 0.2);
    }

    #[test]
    fn skin_weight_band() {
        let skin = [0xC6 as f64 / 255.0, 0x88 as f64 / 255.0, 0x63 as f64 / 255.0];
        assert!(skin_weight(skin) > 0.8, "{}", skin_weight(skin));
        assert!(skin_weight([0.2, 0.7, 0.3]) < 0.05);
        assert!(skin_weight([0.2, 0.3, 0.7]) < 0.05);
        assert!(skin_weight([0.5, 0.5, 0.5]) < 0.05, "neutral stays neutral");
        // Protected pixel barely moves under desaturation.
        let out = with_skin_protect(skin, 1.0, |p| {
            let (h, s, v) = rgb_to_hsv(p[0], p[1], p[2]);
            hsv_to_rgb(h, s * 0.5, v)
        });
        for c in 0..3 { assert!((out[c] - skin[c]).abs() < 0.03); }
    }

    #[test]
    fn kelvin_and_shoulder() {
        let neutral = kelvin_gains(6500.0, 0.0);
        for g in neutral { assert!((g - 1.0).abs() < 0.02, "{neutral:?}"); }
        let warm = kelvin_gains(3200.0, 0.0);
        assert!(warm[2] > warm[0], "warm light needs blue gain: {warm:?}");
        assert_eq!(soft_shoulder(0.5), 0.5);
        assert!(soft_shoulder(1.7) < 1.0 && soft_shoulder(1.7) > 0.99);
    }

    #[test]
    fn unknown_action_refused() {
        let req = ColorMatchRequest { action: "bogus".into(), ..Default::default() };
        assert!(run_color_match(&req).is_err());
        let req = ColorMatchRequest { action: "match".into(), source: Some("/nope.mp4".into()), ..Default::default() };
        assert!(run_color_match(&req).is_err());
    }
}
