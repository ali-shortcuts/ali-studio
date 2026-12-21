//! Multi-round-4 Round L: scaling — upscale/downscale quality
//! modes, classical (non-AI) super-resolution, and aspect-fill
//! blurred bars.
//!
//! `resize`/`upscale`/`downscale` scale with a chosen resampling
//! algorithm (lanczos/spline/bicubic/bilinear/area/gauss/sinc/
//! neighbor), optional denoise-before-scale (hqdn3d/nlmeans) and
//! post sharpen (unsharp). `superres` is the classical chain —
//! denoise, spline/lanczos upscale, detail sharpen — labelled
//! NOT AI everywhere: it cannot invent detail a model would.
//! `fit` letterboxes onto a canvas (pad colour), `fill-crop`
//! centre-crops to the target aspect, and `blur-bars` fills the
//! frame with a blurred, darkened copy behind the fitted video
//! (the vertical-video look).
//!
//! Honest limits: resampling quality is ffmpeg swscale; nlmeans
//! is slow at large sizes; blur-bars background is the same
//! frame blurred, not an outpainted extension.

use crate::driver_common::DriverError;
use crate::render_util::{
    encode_args, even, inp, output_path, preserve_color_suffix, probe_media, require_filter,
    run_ffmpeg, source_path, MediaInfo, Result,
};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScaleRequest {
    /// resize | upscale | downscale | superres | fit | fill-crop | blur-bars
    pub action: String,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub output: String,
    /// Target size (0 = derive from scale / keep aspect).
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    /// Scale factor 0.1..=8 (0 = derive from width/height;
    /// upscale/superres default 2, downscale default 0.5).
    #[serde(default)]
    pub scale: f64,
    /// Resampling: lanczos | spline | bicubic | bilinear | area |
    /// gauss | sinc | neighbor (default lanczos; superres spline).
    #[serde(default)]
    pub algorithm: String,
    /// Post-scale sharpen amount 0..=5 (unsharp luma; 0 = off,
    /// superres default 0.8).
    #[serde(default)]
    pub sharpen: f64,
    /// Denoise before scaling: none | hqdn3d | nlmeans
    /// (superres default hqdn3d).
    #[serde(default)]
    pub denoise: String,
    /// Denoise strength 0..=10 (0 = preset default).
    #[serde(default)]
    pub denoise_strength: f64,
    /// fit: pad colour RRGGBB (default 000000).
    #[serde(default)]
    pub pad_color: String,
    /// blur-bars: background blur sigma 1..=60 (0 = 24) and
    /// darken 0..=1 (0 = 0.25).
    #[serde(default)]
    pub blur_sigma: f64,
    #[serde(default)]
    pub darken: f64,
}

impl Default for ScaleRequest {
    fn default() -> Self {
        Self {
            action: "resize".into(),
            source: None,
            output: String::new(),
            width: 0,
            height: 0,
            scale: 0.0,
            algorithm: String::new(),
            sharpen: 0.0,
            denoise: String::new(),
            denoise_strength: 0.0,
            pad_color: String::new(),
            blur_sigma: 0.0,
            darken: 0.0,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ScaleResult {
    pub action: String,
    pub output: String,
    pub source_width: u32,
    pub source_height: u32,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub scale_x: f64,
    pub scale_y: f64,
    pub algorithm: String,
    pub verified: bool,
    pub notes: Vec<String>,
}

fn algorithm(req: &ScaleRequest) -> Result<&'static str> {
    match req.algorithm.trim().to_ascii_lowercase().as_str() {
        "" => Ok(if req.action == "superres" { "spline" } else { "lanczos" }),
        "lanczos" => Ok("lanczos"),
        "spline" => Ok("spline"),
        "bicubic" => Ok("bicubic"),
        "bilinear" => Ok("bilinear"),
        "area" => Ok("area"),
        "gauss" => Ok("gauss"),
        "sinc" => Ok("sinc"),
        "neighbor" | "nearest" => Ok("neighbor"),
        other => Err(inp(format!(
            "unknown scale algorithm {other:?} (lanczos|spline|bicubic|bilinear|area|gauss|sinc|neighbor)"
        ))),
    }
}

fn validate(req: &ScaleRequest) -> Result<()> {
    if req.width > 7680 || req.height > 4320 {
        return Err(inp(format!(
            "target {}x{} too large (max 7680x4320)",
            req.width, req.height
        )));
    }
    if req.scale != 0.0 && (!req.scale.is_finite() || !(0.1..=8.0).contains(&req.scale)) {
        return Err(inp(format!("scale {} outside 0.1..=8", req.scale)));
    }
    if !(0.0..=5.0).contains(&req.sharpen) {
        return Err(inp(format!("sharpen {} outside 0..=5", req.sharpen)));
    }
    if !(0.0..=10.0).contains(&req.denoise_strength) {
        return Err(inp(format!(
            "denoise_strength {} outside 0..=10",
            req.denoise_strength
        )));
    }
    if req.blur_sigma != 0.0 && !(1.0..=60.0).contains(&req.blur_sigma) {
        return Err(inp(format!("blur_sigma {} outside 1..=60", req.blur_sigma)));
    }
    if !(0.0..=1.0).contains(&req.darken) {
        return Err(inp(format!("darken {} outside 0..=1", req.darken)));
    }
    match req.denoise.trim().to_ascii_lowercase().as_str() {
        "" | "none" | "hqdn3d" | "nlmeans" => Ok(()),
        other => Err(inp(format!(
            "unknown denoise {other:?} (none|hqdn3d|nlmeans)"
        ))),
    }
}

fn denoise_filter(req: &ScaleRequest) -> Result<Option<String>> {
    let denoise_lc = req.denoise.trim().to_ascii_lowercase();
    let mode = match denoise_lc.as_str() {
        "" => {
            if req.action == "superres" {
                "hqdn3d"
            } else {
                "none"
            }
        }
        m => m,
    };
    let s = req.denoise_strength;
    match mode {
        "none" => Ok(None),
        "hqdn3d" => {
            require_filter("hqdn3d", "denoise-before-scale")?;
            let l = if s == 0.0 { 4.0 } else { s * 2.0 };
            Ok(Some(format!(
                "hqdn3d=luma_spatial={l:.2}:chroma_spatial={:.2}:luma_tmp={:.2}:chroma_tmp={:.2}",
                l * 0.75,
                l * 1.5,
                l
            )))
        }
        _ => {
            require_filter("nlmeans", "denoise-before-scale")?;
            let strength = if s == 0.0 { 6.0 } else { s };
            Ok(Some(format!("nlmeans=s={strength:.2}:p=7:r=15")))
        }
    }
}

/// Resolve target size from width/height/scale + action defaults.
/// Aspect is preserved unless both width and height are given
/// (resize/upscale/downscale/superres stretch then, labelled).
fn target_size(req: &ScaleRequest, src: &MediaInfo) -> Result<(u32, u32, bool)> {
    let (sw, sh) = (src.width as f64, src.height as f64);
    let stretched = req.width > 0 && req.height > 0;
    let (w, h) = if stretched {
        (req.width, req.height)
    } else if req.width > 0 {
        (req.width, (sh * req.width as f64 / sw).round() as u32)
    } else if req.height > 0 {
        ((sw * req.height as f64 / sh).round() as u32, req.height)
    } else {
        let factor = if req.scale > 0.0 {
            req.scale
        } else {
            match req.action.as_str() {
                "upscale" | "superres" => 2.0,
                "downscale" => 0.5,
                "fit" | "fill-crop" | "blur-bars" => {
                    return Err(inp(format!(
                        "{} needs width and height (the canvas)",
                        req.action
                    )))
                }
                _ => {
                    return Err(inp(
                        "resize needs width, height or scale".to_string(),
                    ))
                }
            }
        };
        (
            (sw * factor).round() as u32,
            (sh * factor).round() as u32,
        )
    };
    if w == 0 || h == 0 || w > 7680 || h > 4320 {
        return Err(inp(format!("resolved target {w}x{h} out of range")));
    }
    Ok((even(w), even(h), stretched))
}

fn sharpen_filter(amount: f64) -> Option<String> {
    if amount > 0.0 {
        Some(format!("unsharp=5:5:{amount:.3}:5:5:0"))
    } else {
        None
    }
}

pub fn run_scale(req: &ScaleRequest) -> Result<ScaleResult> {
    validate(req)?;
    let algo = algorithm(req)?;
    let source = source_path(&req.source, &req.action)?;
    let src = probe_media(&source)?;
    if src.width == 0 || src.height == 0 {
        return Err(DriverError::Unsupported(format!(
            "no video stream in {}",
            source.display()
        )));
    }
    let output = output_path(&source, &req.output, &req.action)?;
    let (tw, th, stretched) = target_size(req, &src)?;
    let mut notes: Vec<String> = Vec::new();
    let denoise = denoise_filter(req)?;
    let sharpen = if req.sharpen > 0.0 {
        req.sharpen
    } else if req.action == "superres" {
        0.8
    } else {
        0.0
    };

    let filter = match req.action.as_str() {
        "resize" | "upscale" | "downscale" | "superres" => {
            let sx = tw as f64 / src.width as f64;
            if req.action == "upscale" && sx <= 1.0 {
                return Err(inp(format!(
                    "upscale target {tw}x{th} is not larger than source {}x{} (use downscale/resize)",
                    src.width, src.height
                )));
            }
            if req.action == "downscale" && sx >= 1.0 {
                return Err(inp(format!(
                    "downscale target {tw}x{th} is not smaller than source {}x{} (use upscale/resize)",
                    src.width, src.height
                )));
            }
            if req.action == "superres" && sx <= 1.0 {
                return Err(inp(
                    "superres target must be larger than the source".to_string(),
                ));
            }
            let mut parts: Vec<String> = Vec::new();
            if let Some(d) = &denoise {
                parts.push(d.clone());
                notes.push("denoise before scaling (noise is not magnified)".into());
            }
            parts.push(format!("scale={tw}:{th}:flags={algo}"));
            if req.action == "superres" && crate::decorate::ffmpeg_has_filter("cas") {
                // Prep recipe: gentle CAS before light unsharp.
                parts.push("cas=strength=0.5".into());
            }
            if let Some(s) = sharpen_filter(sharpen) {
                parts.push(s);
            }
            if stretched {
                notes.push("both width and height given: aspect stretched to the exact target (labelled)".into());
            }
            if req.action == "superres" {
                notes.push(
                    "classical super-resolution (denoise + spline/lanczos + sharpen) — NOT AI, no detail is invented".into(),
                );
            } else {
                notes.push(format!("{algo} resampling (ffmpeg swscale)"));
            }
            parts.join(",")
        }
        "fit" => {
            let color = {
                let c = req.pad_color.trim().trim_start_matches('#');
                if c.is_empty() {
                    "000000".to_string()
                } else if c.len() == 6 && c.chars().all(|x| x.is_ascii_hexdigit()) {
                    c.to_ascii_uppercase()
                } else {
                    return Err(inp(format!("pad_color {c:?} is not RRGGBB hex")));
                }
            };
            let mut parts: Vec<String> = Vec::new();
            if let Some(d) = &denoise {
                parts.push(d.clone());
            }
            parts.push(format!(
                "scale={tw}:{th}:force_original_aspect_ratio=decrease:flags={algo},\
                 pad={tw}:{th}:(ow-iw)/2:(oh-ih)/2:color=0x{color},setsar=1"
            ));
            if let Some(s) = sharpen_filter(sharpen) {
                parts.push(s);
            }
            notes.push(format!(
                "fit inside {tw}x{th} preserving aspect, pad colour #{color}"
            ));
            parts.join(",")
        }
        "fill-crop" => {
            let mut parts: Vec<String> = Vec::new();
            if let Some(d) = &denoise {
                parts.push(d.clone());
            }
            parts.push(format!(
                "scale={tw}:{th}:force_original_aspect_ratio=increase:flags={algo},\
                 crop={tw}:{th},setsar=1"
            ));
            if let Some(s) = sharpen_filter(sharpen) {
                parts.push(s);
            }
            notes.push(format!(
                "fill {tw}x{th}: scale to cover then centre-crop (edges are cut, labelled)"
            ));
            parts.join(",")
        }
        "blur-bars" => {
            require_filter("gblur", "blur bars")?;
            let sigma = if req.blur_sigma == 0.0 { 24.0 } else { req.blur_sigma };
            let darken = if req.darken == 0.0 { 0.25 } else { req.darken };
            let brightness = -darken * 0.5;
            // Split: background fills + blurs + darkens, foreground
            // fits inside; overlay centred. filter_complex form.
            notes.push(format!(
                "blurred aspect-fill bars: background is the same frame scaled to cover, gblur sigma {sigma:.0}, darkened {darken:.2} (not outpainting)"
            ));
            let fg_denoise = denoise
                .as_ref()
                .map(|d| format!("{d},"))
                .unwrap_or_default();
            let fg_sharpen = sharpen_filter(sharpen)
                .map(|s| format!(",{s}"))
                .unwrap_or_default();
            let color = preserve_color_suffix(&src);
            let complex = format!(
                "[0:v]split=2[bg][fg];\
                 [bg]scale={tw}:{th}:force_original_aspect_ratio=increase:flags={algo},crop={tw}:{th},gblur=sigma={sigma:.1},eq=brightness={brightness:.3}[bgb];\
                 [fg]{fg_denoise}scale={tw}:{th}:force_original_aspect_ratio=decrease:flags={algo}{fg_sharpen}[fgs];\
                 [bgb][fgs]overlay=(W-w)/2:(H-h)/2,setsar=1{color}[v]"
            );
            return render_complex(req, &source, &src, &output, &complex, tw, th, algo, notes);
        }
        other => {
            return Err(inp(format!(
                "unknown scale action {other:?} (resize|upscale|downscale|superres|fit|fill-crop|blur-bars)"
            )))
        }
    };

    let filter = format!("{filter}{}", preserve_color_suffix(&src));
    if src.is_hdr() {
        notes.push(
            "source is HDR: output is 8-bit yuv420p without HDR tags — tonemap first (hdr tonemap) for correct SDR colour".into(),
        );
    }
    let args = encode_args(
        &source, &filter, "libx264", "yuv420p", &[],
        src.has_audio, None, true, &output,
    );
    run_ffmpeg(&args, &format!("scale {}", req.action))?;
    finish(req, &src, &output, tw, th, algo, notes)
}

#[allow(clippy::too_many_arguments)]
fn render_complex(
    req: &ScaleRequest,
    source: &Path,
    src: &MediaInfo,
    output: &Path,
    complex: &str,
    tw: u32,
    th: u32,
    algo: &str,
    notes: Vec<String>,
) -> Result<ScaleResult> {
    let mut args: Vec<String> = vec![
        "-y".into(), "-v".into(), "error".into(),
        "-i".into(), source.to_string_lossy().into_owned(),
        "-filter_complex".into(), complex.to_string(),
        "-map".into(), "[v]".into(),
    ];
    if src.has_audio {
        args.extend(["-map".into(), "0:a".into()]);
    }
    args.extend([
        "-c:v".into(), "libx264".into(),
        "-preset".into(), "veryfast".into(),
        "-pix_fmt".into(), "yuv420p".into(),
    ]);
    if src.has_audio {
        args.extend(["-c:a".into(), "aac".into(), "-b:a".into(), "192k".into()]);
    } else {
        args.push("-an".into());
    }
    args.push(output.to_string_lossy().into_owned());
    run_ffmpeg(&args, &format!("scale {}", req.action))?;
    finish(req, src, output, tw, th, algo, notes)
}

fn finish(
    req: &ScaleRequest,
    src: &MediaInfo,
    output: &Path,
    tw: u32,
    th: u32,
    algo: &str,
    mut notes: Vec<String>,
) -> Result<ScaleResult> {
    let out = probe_media(output)?;
    let verified = out.width == tw
        && out.height == th
        && (out.duration_ms as i64 - src.duration_ms as i64).abs() <= 350;
    notes.push(format!(
        "measured {}x{} -> {}x{} ({:.3}x / {:.3}x), {} ms",
        src.width,
        src.height,
        out.width,
        out.height,
        out.width as f64 / src.width as f64,
        out.height as f64 / src.height as f64,
        out.duration_ms
    ));
    Ok(ScaleResult {
        action: req.action.clone(),
        output: output.display().to_string(),
        source_width: src.width,
        source_height: src.height,
        width: out.width,
        height: out.height,
        duration_ms: out.duration_ms,
        scale_x: out.width as f64 / src.width as f64,
        scale_y: out.height as f64 / src.height as f64,
        algorithm: algo.into(),
        verified,
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn src() -> MediaInfo {
        MediaInfo { width: 320, height: 180, duration_ms: 2000, ..Default::default() }
    }

    #[test]
    fn target_resolution() {
        let mut r = ScaleRequest::default();
        r.action = "upscale".into();
        assert_eq!(target_size(&r, &src()).unwrap(), (640, 360, false));
        r.width = 1080;
        r.height = 1920;
        assert_eq!(target_size(&r, &src()).unwrap(), (1080, 1920, true));
        r.height = 0;
        assert_eq!(target_size(&r, &src()).unwrap().0, 1080);
        r.width = 0;
        r.action = "fit".into();
        assert!(target_size(&r, &src()).is_err());
    }

    #[test]
    fn algorithm_defaults_and_refusal() {
        let mut r = ScaleRequest::default();
        assert_eq!(algorithm(&r).unwrap(), "lanczos");
        r.action = "superres".into();
        assert_eq!(algorithm(&r).unwrap(), "spline");
        r.algorithm = "ai".into();
        assert_eq!(algorithm(&r).unwrap_err().mcp_kind(), "input");
    }
}
