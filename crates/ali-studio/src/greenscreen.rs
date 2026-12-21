//! Multi-round-3 Round I: green-screen studio.
//!
//! Proven filter chain (work/multi-round-3/prep-ffmpeg):
//! `format=yuva444p,chromakey` (similarity ~0.1 — the ffmpeg
//! default 0.01 does not key exact sRGB green; 444 avoids
//! chroma-subsampled green fringe) -> matte refine
//! (alphaextract -> erosion choke xN -> gblur feather ->
//! alphamerge; chromakey alpha expands 1px, one erosion
//! cancels it) -> `despill` AFTER the key (despill first
//! turns pure green black and destroys the key; alpha=0 so
//! the matte is untouched) -> overlay on caller plate ->
//! optional light wrap (inner edge band maskedmerge toward
//! the blurred plate).
//!
//! Actions: `key` (replace background with caller plate, or
//! transparent .mov qtrle alpha without a plate), `blur-bg`
//! (plate blurred behind the keyed subject — virtual
//! background), `matte` (alpha as gray video/PNG), `sample`
//! (measure key colour at a point). No model, no weights.
//!
//! Honest limits: chroma keying only (even lighting matters),
//! despill is ffmpeg's approximation, light wrap is a
//! masked blur mix, plate is scaled/cropped to frame.

use crate::driver_common::{check_input_output, run_with_timeout, DriverError};
use crate::frameio::{inp, parse_hex_color, probe};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

type Result<T> = std::result::Result<T, DriverError>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GreenscreenRequest {
    /// key | blur-bg | matte | sample
    pub action: String,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub output: String,
    /// Background plate image/video (key/blur-bg).
    #[serde(default)]
    pub plate_path: Option<String>,
    /// Key colour RRGGBB (default 00FF00; "auto" samples the
    /// top-left corner of frame 0).
    #[serde(default)]
    pub key_color: String,
    /// green | blue (despill type; default from key colour).
    #[serde(default)]
    pub key_type: String,
    /// chromakey similarity (0 = 0.10).
    #[serde(default)]
    pub similarity: f64,
    /// chromakey blend (0 = 0.10).
    #[serde(default)]
    pub blend: f64,
    /// Despill strength 0..=1 (default 1; -1 = off).
    #[serde(default)]
    pub despill: f64,
    /// Matte choke: erosion passes (default 1; -1 = none).
    #[serde(default)]
    pub choke: i32,
    /// Matte feather gblur sigma (0 = 1.2; -1 = none).
    #[serde(default)]
    pub feather: f64,
    /// Light wrap strength 0..=1 (0 = off).
    #[serde(default)]
    pub light_wrap: f64,
    /// blur-bg plate blur sigma (0 = 12).
    #[serde(default)]
    pub blur_sigma: f64,
    /// sample: normalised point (default top-left corner).
    #[serde(default)]
    pub sample_x: f64,
    #[serde(default)]
    pub sample_y: f64,
}

impl Default for GreenscreenRequest {
    fn default() -> Self {
        Self {
            action: "key".into(),
            source: None,
            output: String::new(),
            plate_path: None,
            key_color: String::new(),
            key_type: String::new(),
            similarity: 0.0,
            blend: 0.0,
            despill: 0.0,
            choke: 0,
            feather: 0.0,
            light_wrap: 0.0,
            blur_sigma: 0.0,
            sample_x: 0.0,
            sample_y: 0.0,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GreenscreenResult {
    pub action: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub verified: bool,
    pub key_color: String,
    /// % of frame-0 pixels keyed opaque (subject coverage).
    pub subject_percent: f64,
    pub notes: Vec<String>,
}

fn validate(req: &GreenscreenRequest) -> Result<()> {
    if req.similarity != 0.0 && !(0.001..=1.0).contains(&req.similarity) {
        return Err(inp(format!("similarity {} outside 0.001..=1", req.similarity)));
    }
    if req.blend != 0.0 && !(0.0..=1.0).contains(&req.blend) {
        return Err(inp(format!("blend {} outside 0..=1", req.blend)));
    }
    if !(-1.0..=1.0).contains(&req.despill) {
        return Err(inp(format!("despill {} outside -1..=1", req.despill)));
    }
    if !(-1..=8).contains(&req.choke) {
        return Err(inp(format!("choke {} outside -1..=8", req.choke)));
    }
    if req.feather != 0.0 && !(-1.0..=10.0).contains(&req.feather) {
        return Err(inp(format!("feather {} outside -1..=10", req.feather)));
    }
    if !(0.0..=1.0).contains(&req.light_wrap) {
        return Err(inp(format!("light_wrap {} outside 0..=1", req.light_wrap)));
    }
    if req.blur_sigma != 0.0 && !(0.5..=100.0).contains(&req.blur_sigma) {
        return Err(inp(format!("blur_sigma {} outside 0.5..=100", req.blur_sigma)));
    }
    for (n, v) in [("sample_x", req.sample_x), ("sample_y", req.sample_y)] {
        if !(0.0..=1.0).contains(&v) {
            return Err(inp(format!("{n} {v} outside 0..=1")));
        }
    }
    Ok(())
}

/// Sample one pixel (frame 0) via a 1x1 crop raw pipe.
fn sample_pixel(source: &PathBuf, x: f64, y: f64, w: u32, h: u32) -> Result<[u8; 3]> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    let px = ((x * (w - 1) as f64).round() as u32).min(w.saturating_sub(2));
    let py = ((y * (h - 1) as f64).round() as u32).min(h.saturating_sub(2));
    let mut child = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(source)
        .args([
            "-frames:v", "1",
            "-vf", &format!("crop=2:2:{px}:{py},format=rgb24"),
            "-f", "rawvideo", "-pix_fmt", "rgb24", "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| DriverError::MissingTool(format!("ffmpeg: {e}")))?;
    let mut buf = Vec::new();
    if let Some(stdout) = child.stdout.as_mut() {
        let _ = stdout.read_to_end(&mut buf);
    }
    let status = child.wait().map_err(|e| inp(format!("ffmpeg sample: {e}")))?;
    if !status.success() || buf.len() < 3 {
        return Err(DriverError::FfmpegError("sample pixel decode failed".into()));
    }
    Ok([buf[0], buf[1], buf[2]])
}

struct Params {
    key_hex: String,
    key_type: String,
    similarity: f64,
    blend: f64,
    despill_mix: Option<f64>,
    choke: usize,
    feather: Option<f64>,
}

fn params(req: &GreenscreenRequest, source: &PathBuf, w: u32, h: u32) -> Result<Params> {
    let key_hex = match req.key_color.trim().to_ascii_lowercase().as_str() {
        "" => "00ff00".to_string(),
        "auto" => {
            let [r, g, b] = sample_pixel(source, 0.02, 0.02, w, h)?;
            format!("{r:02x}{g:02x}{b:02x}")
        }
        other => {
            let c = parse_hex_color(other)
                .ok_or_else(|| inp(format!("key_color {:?} is not RRGGBB hex or \"auto\"", req.key_color)))?;
            format!("{:02x}{:02x}{:02x}", c[0], c[1], c[2])
        }
    };
    let key_type = match req.key_type.trim().to_ascii_lowercase().as_str() {
        "" => {
            let c = parse_hex_color(&key_hex).unwrap_or([0, 255, 0]);
            if c[2] > c[1] { "blue".into() } else { "green".into() }
        }
        "green" | "blue" => req.key_type.trim().to_ascii_lowercase(),
        other => return Err(inp(format!("unknown key_type {other:?} (green|blue)"))),
    };
    Ok(Params {
        key_hex,
        key_type,
        similarity: if req.similarity == 0.0 { 0.10 } else { req.similarity },
        blend: if req.blend == 0.0 { 0.10 } else { req.blend },
        despill_mix: if req.despill < 0.0 {
            None
        } else if req.despill == 0.0 {
            Some(1.0)
        } else {
            Some(req.despill)
        },
        choke: if req.choke < 0 { 0 } else if req.choke == 0 { 1 } else { req.choke as usize },
        feather: if req.feather < 0.0 {
            None
        } else if req.feather == 0.0 {
            Some(1.2)
        } else {
            Some(req.feather)
        },
    })
}

/// Keyed-foreground filter chain producing RGBA with refined
/// matte + despill. `input_label` -> `output_label`.
fn fg_chain(p: &Params, input_label: &str, output_label: &str) -> String {
    let key = format!(
        "format=yuva444p,chromakey=color=0x{}:similarity={:.4}:blend={:.4}",
        p.key_hex, p.similarity, p.blend
    );
    let mut matte_ops = String::new();
    for _ in 0..p.choke {
        matte_ops.push_str(",erosion");
    }
    if let Some(sigma) = p.feather {
        matte_ops.push_str(&format!(",gblur=sigma={sigma:.2}"));
    }
    let despill = match p.despill_mix {
        Some(mix) => format!(",despill=type={}:mix={mix:.3}:expand=0.5", p.key_type),
        None => String::new(),
    };
    if matte_ops.is_empty() {
        format!("[{input_label}]{key}{despill},format=rgba[{output_label}]")
    } else {
        format!(
            "[{input_label}]{key},split[gs_a][gs_b];[gs_b]alphaextract{matte_ops}[gs_m];[gs_a][gs_m]alphamerge{despill},format=rgba[{output_label}]"
        )
    }
}

/// Subject coverage % on frame 0 from the refined matte.
fn subject_percent(source: &PathBuf, p: &Params) -> f64 {
    use std::io::Read;
    use std::process::{Command, Stdio};
    let chain = fg_chain(p, "0:v", "gs_fg");
    let graph = format!("{chain};[gs_fg]alphaextract,format=gray[gs_out]");
    let mut child = match Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(source)
        .args([
            "-frames:v", "1",
            "-filter_complex", &graph,
            "-map", "[gs_out]",
            "-f", "rawvideo", "-pix_fmt", "gray", "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(c) => c,
        Err(_) => return 0.0,
    };
    let mut buf = Vec::new();
    if let Some(stdout) = child.stdout.as_mut() {
        let _ = stdout.read_to_end(&mut buf);
    }
    let _ = child.wait();
    if buf.is_empty() {
        return 0.0;
    }
    let opaque = buf.iter().filter(|v| **v > 127).count();
    opaque as f64 * 100.0 / buf.len() as f64
}

fn is_image(path: &PathBuf) -> bool {
    let lower = path.to_string_lossy().to_ascii_lowercase();
    [".png", ".jpg", ".jpeg", ".webp", ".bmp", ".tif", ".tiff"]
        .iter()
        .any(|e| lower.ends_with(e))
}

pub fn run_greenscreen(req: &GreenscreenRequest) -> Result<GreenscreenResult> {
    validate(req)?;
    let source = req
        .source
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| inp(format!("greenscreen action {:?} needs source", req.action)))?;
    if !source.is_file() {
        return Err(inp(format!("source not found: {}", source.display())));
    }
    let action = req.action.trim().to_ascii_lowercase();
    let p0 = probe(&source)?;
    if p0.width == 0 || p0.height == 0 {
        return Err(DriverError::Unsupported(format!("no video stream in {}", source.display())));
    }
    let (w, h) = (p0.width, p0.height);

    if action == "sample" {
        let [r, g, b] = sample_pixel(&source, req.sample_x, req.sample_y, w, h)?;
        return Ok(GreenscreenResult {
            action: req.action.clone(),
            width: w,
            height: h,
            duration_ms: p0.duration_ms,
            verified: true,
            key_color: format!("{r:02x}{g:02x}{b:02x}"),
            notes: vec![format!(
                "sampled frame-0 pixel at ({:.2},{:.2})",
                req.sample_x, req.sample_y
            )],
            ..Default::default()
        });
    }
    if !["key", "blur-bg", "matte"].contains(&action.as_str()) {
        return Err(inp(format!(
            "unknown greenscreen action {:?} (key|blur-bg|matte|sample)",
            req.action
        )));
    }
    if req.output.trim().is_empty() {
        return Err(inp(format!("greenscreen {action} needs output")));
    }
    let output = PathBuf::from(&req.output);
    check_input_output(&source, &output)?;
    let p = params(req, &source, w, h)?;
    let subject = subject_percent(&source, &p);

    let plate = match &req.plate_path {
        Some(s) if !s.trim().is_empty() => {
            let path = PathBuf::from(s);
            if !path.is_file() {
                return Err(inp(format!("plate not found: {s}")));
            }
            Some(path)
        }
        _ => None,
    };
    if action == "blur-bg" && plate.is_none() {
        return Err(inp(
            "blur-bg needs plate_path (the blurred virtual background); blurring the green screen itself is not a virtual background",
        ));
    }
    let transparent_mov = action == "key"
        && plate.is_none()
        && output.to_string_lossy().to_ascii_lowercase().ends_with(".mov");
    if action == "key" && plate.is_none() && !transparent_mov {
        return Err(inp(
            "key needs plate_path, or a .mov output for transparent qtrle alpha (MP4 has no alpha)",
        ));
    }

    // Build filtergraph.
    let mut graph = String::new();
    let mut args: Vec<String> = vec![
        "-y".into(), "-v".into(), "error".into(),
        "-i".into(), source.to_string_lossy().into_owned(),
    ];
    if let Some(plate_path) = &plate {
        if is_image(plate_path) {
            args.extend(["-loop".into(), "1".into()]);
        } else {
            args.extend(["-stream_loop".into(), "-1".into()]);
        }
        args.extend(["-i".into(), plate_path.to_string_lossy().into_owned()]);
    }

    if action == "matte" {
        graph.push_str(&fg_chain(&p, "0:v", "gs_fg"));
        graph.push_str(";[gs_fg]alphaextract,format=gray[gs_out]");
    } else if transparent_mov {
        graph.push_str(&fg_chain(&p, "0:v", "gs_out"));
    } else {
        // Plate scaled/cropped to frame; optional blur.
        let blur = if action == "blur-bg" {
            let sigma = if req.blur_sigma == 0.0 { 12.0 } else { req.blur_sigma };
            format!(",gblur=sigma={sigma:.2}")
        } else {
            String::new()
        };
        graph.push_str(&format!(
            "[1:v]scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h},setsar=1{blur},format=rgba[gs_plate];"
        ));
        graph.push_str(&fg_chain(&p, "0:v", "gs_fg"));
        if req.light_wrap > 0.0 {
            // Inner edge band: alpha minus eroded alpha, scaled
            // by strength, becomes the alpha of the blurred
            // plate overlaid on the comp (light wrap). Note:
            // maskedmerge=planes=7 on RGBA mixed the whole
            // frame in testing (centre pixel 50% plate despite
            // a zero mask there), so alphamerge+overlay is used.
            graph.push_str(&format!(
                ";[gs_fg]split=3[gs_f1][gs_a1][gs_a2];\
                 [gs_a1]alphaextract,erosion,erosion[gs_ero];\
                 [gs_a2]alphaextract[gs_alp];\
                 [gs_alp][gs_ero]blend=all_mode=subtract,format=gray,lut=y='min(255\\,val*{:.3})'[gs_mask];\
                 [gs_plate]split[gs_p1][gs_p2];[gs_p2]gblur=sigma=10,format=rgba[gs_blur];\
                 [gs_blur][gs_mask]alphamerge[gs_wrap];\
                 [gs_p1][gs_f1]overlay=format=rgb,format=rgba[gs_comp];\
                 [gs_comp][gs_wrap]overlay=format=auto[gs_out]",
                req.light_wrap * 2.0
            ));
        } else {
            graph.push_str(";[gs_plate][gs_fg]overlay=format=auto[gs_out]");
        }
    }

    args.extend([
        "-filter_complex".into(), graph,
        "-map".into(), "[gs_out]".into(),
    ]);
    if transparent_mov {
        args.extend(["-c:v".into(), "qtrle".into(), "-pix_fmt".into(), "argb".into()]);
    } else if action == "matte"
        && output.to_string_lossy().to_ascii_lowercase().ends_with(".png")
    {
        args.extend(["-frames:v".into(), "1".into(), "-c:v".into(), "png".into()]);
    } else {
        args.extend([
            "-c:v".into(), "libx264".into(), "-preset".into(), "veryfast".into(),
            "-crf".into(), "18".into(), "-pix_fmt".into(), "yuv420p".into(),
        ]);
    }
    if p0.has_audio && action != "matte" {
        args.extend([
            "-map".into(), "0:a?".into(),
            "-c:a".into(), "aac".into(), "-b:a".into(), "192k".into(),
            "-shortest".into(),
        ]);
    } else {
        args.push("-an".into());
    }
    // Plate images loop forever; cap output at source duration.
    let matte_png = action == "matte"
        && output.to_string_lossy().to_ascii_lowercase().ends_with(".png");
    if !matte_png && p0.duration_ms > 0 {
        args.extend(["-t".into(), format!("{:.3}", p0.duration_ms as f64 / 1000.0)]);
    }
    args.push(output.to_string_lossy().into_owned());

    let (code, _out, err) = run_with_timeout("ffmpeg", &args, None, 1800, None)?;
    if code != 0 {
        let tail: String = err.chars().rev().take(700).collect::<String>().chars().rev().collect();
        return Err(DriverError::FfmpegError(format!("ffmpeg greenscreen exit {code}: {tail}")));
    }
    let out_probe = probe(&output)?;
    let mut notes = vec![
        format!(
            "key 0x{} similarity {:.3} blend {:.3}, choke {} erosion, feather {}, despill {}",
            p.key_hex,
            p.similarity,
            p.blend,
            p.choke,
            p.feather.map(|f| format!("sigma {f:.1}")).unwrap_or_else(|| "off".into()),
            p.despill_mix.map(|m| format!("{} mix {m:.2} (after key)", p.key_type)).unwrap_or_else(|| "off".into())
        ),
        "yuva444p keying (no chroma-subsampled fringe); chroma key only, even lighting matters".into(),
    ];
    if req.light_wrap > 0.0 && action == "key" {
        notes.push(format!("light wrap {:.2} inner-edge masked blur mix", req.light_wrap));
    }
    if transparent_mov {
        notes.push("transparent qtrle alpha .mov (no plate)".into());
    }
    Ok(GreenscreenResult {
        action: req.action.clone(),
        output: output.display().to_string(),
        width: out_probe.width,
        height: out_probe.height,
        duration_ms: out_probe.duration_ms,
        verified: out_probe.width == w
            && (action == "matte" && output.to_string_lossy().to_ascii_lowercase().ends_with(".png")
                || (out_probe.duration_ms as i64 - p0.duration_ms as i64).abs() <= 400),
        key_color: p.key_hex.clone(),
        subject_percent: subject,
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_params() -> Params {
        Params {
            key_hex: "00ff00".into(),
            key_type: "green".into(),
            similarity: 0.1,
            blend: 0.1,
            despill_mix: Some(1.0),
            choke: 1,
            feather: Some(1.2),
        }
    }

    #[test]
    fn fg_chain_order_key_refine_despill() {
        let g = fg_chain(&test_params(), "0:v", "out");
        let key_at = g.find("chromakey").unwrap();
        let erode_at = g.find("erosion").unwrap();
        let despill_at = g.find("despill").unwrap();
        assert!(key_at < erode_at && erode_at < despill_at, "{g}");
        assert!(g.contains("yuva444p"));
        assert!(g.contains("alphaextract") && g.contains("alphamerge"));
    }

    #[test]
    fn fg_chain_minimal() {
        let mut p = test_params();
        p.choke = 0;
        p.feather = None;
        p.despill_mix = None;
        let g = fg_chain(&p, "0:v", "out");
        assert!(!g.contains("despill") && !g.contains("erosion"), "{g}");
    }

    #[test]
    fn validation_refusals() {
        let mut r = GreenscreenRequest::default();
        r.similarity = 5.0;
        assert_eq!(run_greenscreen(&r).unwrap_err().mcp_kind(), "input");
        let mut r = GreenscreenRequest::default();
        r.action = "bogus".into();
        r.source = Some("/nonexistent.mp4".into());
        assert!(run_greenscreen(&r).is_err());
    }
}
