//! Multi-round-21 Round BI: virtual background studio, native
//! Rust. Caller green/blue-screen clip composited over a caller
//! plate (image/video), a blurred plate, or its own blurred
//! frame; relight is a classical approximation (eq +
//! colorbalance + vignette), labelled — no segmentation model,
//! no weights. Keying reuses the proven greenscreen chain
//! (yuva444p chromakey -> matte refine -> despill after key).

use crate::greenscreen::{run_greenscreen, GreenscreenRequest};
use crate::render_util::{encode_args, inp, probe_media, run_ffmpeg, source_path, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VirtualBgRequest {
    /// plate | blur | relight | full
    pub action: String,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub output: String,
    /// Caller background plate image/video. Required for
    /// `plate`; `blur` without a plate blurs the source frame
    /// itself behind the keyed subject (labelled).
    #[serde(default)]
    pub plate_path: Option<String>,
    /// Key colour RRGGBB (default 00FF00; "auto" samples corner).
    #[serde(default)]
    pub key_color: String,
    /// chromakey similarity (0 = 0.10).
    #[serde(default)]
    pub similarity: f64,
    /// chromakey blend (0 = 0.10).
    #[serde(default)]
    pub blend: f64,
    /// Despill strength 0..=1 (default 1; -1 = off).
    #[serde(default)]
    pub despill: f64,
    /// Plate blur sigma for `blur`/`full` (0 = 14).
    #[serde(default)]
    pub blur_sigma: f64,
    /// Light wrap strength 0..=1 (0 = off).
    #[serde(default)]
    pub light_wrap: f64,
    /// warm | cool | studio | sunset | night (relight preset).
    #[serde(default)]
    pub relight: String,
    /// Relight intensity 0..=1 (0 = 0.7 when a preset is set).
    #[serde(default)]
    pub intensity: f64,
    /// Manual temperature -1 (cool) .. 1 (warm); adds to preset.
    #[serde(default)]
    pub temperature: f64,
    /// Manual brightness -0.5..0.5 added after preset.
    #[serde(default)]
    pub brightness: f64,
    /// Vignette strength 0..=1 (0 = preset default).
    #[serde(default)]
    pub vignette: f64,
    #[serde(default)]
    pub title: String,
}

impl Default for VirtualBgRequest {
    fn default() -> Self {
        Self {
            action: "full".into(), source: None, output: String::new(),
            plate_path: None, key_color: String::new(), similarity: 0.0,
            blend: 0.0, despill: 0.0, blur_sigma: 0.0, light_wrap: 0.0,
            relight: String::new(), intensity: 0.0, temperature: 0.0,
            brightness: 0.0, vignette: 0.0, title: String::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VirtualBgResult {
    pub action: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub verified: bool,
    pub key_color: String,
    pub subject_percent: f64,
    pub relight: String,
    pub notes: Vec<String>,
}

/// Relight approximation filter chain for a preset + manual
/// offsets. Pure and unit-tested; values are classical colour
/// moves, not a lighting model.
pub fn relight_filter(preset: &str, intensity: f64, temperature: f64,
                      brightness: f64, vignette: f64) -> Result<String> {
    // (brightness, contrast, saturation, gamma, temp, vignette)
    let base = match preset {
        "" | "studio" => (0.03, 1.06, 1.05, 1.02, 0.0, 0.25),
        "warm" => (0.04, 1.04, 1.10, 1.03, 0.55, 0.30),
        "cool" => (0.02, 1.07, 0.96, 1.00, -0.55, 0.25),
        "sunset" => (0.02, 1.08, 1.18, 1.04, 0.85, 0.45),
        "night" => (-0.10, 1.10, 0.88, 0.96, -0.35, 0.65),
        other => return Err(inp(format!(
            "unknown relight preset {other:?} (warm|cool|studio|sunset|night)"))),
    };
    let k = if intensity == 0.0 { 0.7 } else { intensity };
    if !(0.0..=1.0).contains(&k) || !(-1.0..=1.0).contains(&temperature)
        || !(-0.5..=0.5).contains(&brightness) || !(0.0..=1.0).contains(&vignette) {
        return Err(inp("relight ranges: intensity/vignette 0..=1, temperature -1..=1, brightness -0.5..=0.5"));
    }
    let b = base.0 * k + brightness;
    let c = 1.0 + (base.1 - 1.0) * k;
    let s = 1.0 + (base.2 - 1.0) * k;
    let g = 1.0 + (base.3 - 1.0) * k;
    let temp = (base.4 * k + temperature).clamp(-1.0, 1.0);
    // Warm: lift reds, pull blues (shadows/mids/highs alike,
    // scaled down for highlights so whites stay plausible).
    let rs = temp * 0.18;
    let bs = -temp * 0.18;
    let vig = if vignette > 0.0 { vignette } else { base.5 * k };
    let angle = std::f64::consts::PI / 2.0 * (1.0 - vig * 0.55);
    Ok(format!(
        "eq=brightness={b:.4}:contrast={c:.4}:saturation={s:.4}:gamma={g:.4},\
         colorbalance=rs={rs:.4}:bs={bs:.4}:rm={:.4}:bm={:.4}:rh={:.4}:bh={:.4},\
         vignette=angle={angle:.4}",
        rs * 0.8, bs * 0.8, rs * 0.45, bs * 0.45))
}

fn relight_pass(input: &PathBuf, output: &PathBuf, filter: &str) -> Result<()> {
    let info = probe_media(input)?;
    let args = encode_args(input, filter, "libx264", "yuv420p",
        &["-crf".into(), "18".into()], info.has_audio, None, true, output);
    run_ffmpeg(&args, "virtual-bg relight")
}

pub fn run_virtual_bg(req: &VirtualBgRequest) -> Result<VirtualBgResult> {
    let action = req.action.trim().to_ascii_lowercase();
    if !matches!(action.as_str(), "plate" | "blur" | "relight" | "full") {
        return Err(inp(format!(
            "unknown virtual-bg action {:?} (plate|blur|relight|full)", req.action)));
    }
    let source = source_path(&req.source, &action)?;
    if req.output.trim().is_empty() {
        return Err(inp(format!("virtual-bg {action} needs output")));
    }
    let output = PathBuf::from(&req.output);
    crate::driver_common::check_input_output(&source, &output)?;
    if let Some(parent) = output.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| inp(format!("create output dir {}: {e}", parent.display())))?;
    }
    let plate = req.plate_path.as_deref()
        .filter(|s| !s.trim().is_empty()).map(|s| s.to_string());
    if action == "plate" && plate.is_none() {
        return Err(inp("virtual-bg plate needs plate_path (caller background image/video; nothing is generated)"));
    }
    if let Some(p) = &plate {
        if !PathBuf::from(p).is_file() {
            return Err(inp(format!("plate not found: {p}")));
        }
    }
    let preset = if req.relight.is_empty() { "studio" } else { &req.relight };
    let filter = relight_filter(preset, req.intensity, req.temperature,
                                req.brightness, req.vignette)?;
    let mut notes = vec![
        "chroma key only (green/blue screen, even lighting); no segmentation model".into(),
        "relight is a classical eq/colorbalance/vignette approximation, not a lighting model".into(),
    ];
    if !req.title.trim().is_empty() {
        notes.push(format!("title: {}", req.title.trim()));
    }

    // Relight-only with no plate: grade the source as-is.
    if action == "relight" && plate.is_none() {
        relight_pass(&source, &output, &filter)?;
        let info = probe_media(&output)?;
        let src = probe_media(&source)?;
        notes.push("relight applied to source directly (no plate, no keying)".into());
        return Ok(VirtualBgResult {
            action, output: output.display().to_string(),
            width: info.width, height: info.height,
            duration_ms: info.duration_ms,
            verified: info.width == src.width
                && (info.duration_ms as i64 - src.duration_ms as i64).abs() <= 500,
            relight: preset.into(), notes, ..Default::default()
        });
    }

    // Composite via the proven greenscreen chain.
    let blur_sigma = if req.blur_sigma == 0.0 { 14.0 } else { req.blur_sigma };
    let (gs_action, gs_plate) = match action.as_str() {
        "plate" => ("key", plate.clone()),
        "blur" => match &plate {
            Some(p) => ("blur-bg", Some(p.clone())),
            None => {
                // Prep-lane proof: blurred green screen stays
                // green at saturation 1; desaturate the blurred
                // source plate to a neutral room tone first.
                notes.push("no plate: source blurred + desaturated behind the keyed subject (green cast removed)".into());
                let bg_tmp = {
                    let mut b = output.clone();
                    b.set_extension("vbg-bg-tmp.mp4");
                    b
                };
                let info = probe_media(&source)?;
                let args = encode_args(&source,
                    &format!("gblur=sigma={blur_sigma:.2}:steps=2,eq=brightness=-0.04:saturation=0.15"),
                    "libx264", "yuv420p", &["-crf".into(), "18".into()],
                    false, None, false, &bg_tmp);
                let _ = info;
                run_ffmpeg(&args, "virtual-bg blurred source plate")?;
                ("blur-bg", Some(bg_tmp.display().to_string()))
            }
        },
        // relight with plate / full: key over plate (blurred
        // plate for full when blur_sigma explicitly set).
        _ => {
            if action == "full" && req.blur_sigma > 0.0 {
                ("blur-bg", plate.clone().or_else(|| Some(source.display().to_string())))
            } else {
                ("key", plate.clone())
            }
        }
    };
    let want_relight = matches!(action.as_str(), "relight" | "full");
    let composite_out = if want_relight {
        let mut tmp = output.clone();
        tmp.set_extension("vbg-tmp.mp4");
        tmp
    } else {
        output.clone()
    };
    let gs = run_greenscreen(&GreenscreenRequest {
        action: gs_action.into(),
        source: Some(source.display().to_string()),
        output: composite_out.display().to_string(),
        plate_path: gs_plate.clone(),
        key_color: req.key_color.clone(),
        similarity: req.similarity,
        blend: req.blend,
        despill: req.despill,
        blur_sigma,
        light_wrap: req.light_wrap,
        ..Default::default()
    })?;
    if let Some(p) = &gs_plate {
        if p.ends_with("vbg-bg-tmp.mp4") {
            let _ = std::fs::remove_file(p);
        }
    }
    notes.extend(gs.notes.iter().cloned());
    if want_relight {
        let r = relight_pass(&composite_out, &output, &filter);
        let _ = std::fs::remove_file(&composite_out);
        r?;
        notes.push(format!("relight preset {preset} applied after composite"));
    }
    let info = probe_media(&output)?;
    Ok(VirtualBgResult {
        action, output: output.display().to_string(),
        width: info.width, height: info.height,
        duration_ms: info.duration_ms,
        verified: gs.verified && info.width == gs.width,
        key_color: gs.key_color,
        subject_percent: gs.subject_percent,
        relight: if want_relight { preset.into() } else { String::new() },
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relight_presets_and_refusals() {
        let warm = relight_filter("warm", 1.0, 0.0, 0.0, 0.0).unwrap();
        let cool = relight_filter("cool", 1.0, 0.0, 0.0, 0.0).unwrap();
        assert!(warm.contains("rs=0.0990"), "{warm}");
        assert!(cool.contains("rs=-0.0990"), "{cool}");
        assert!(warm.contains("eq=") && warm.contains("vignette="));
        // Manual temperature can cancel a warm preset.
        let flat = relight_filter("warm", 1.0, -0.55, 0.0, 0.0).unwrap();
        assert!(flat.contains("rs=0.0000"), "{flat}");
        for (p, i, t, b, v) in [("bogus", 0.0, 0.0, 0.0, 0.0),
                                 ("warm", 2.0, 0.0, 0.0, 0.0),
                                 ("warm", 0.0, 3.0, 0.0, 0.0),
                                 ("warm", 0.0, 0.0, 1.0, 0.0)] {
            assert!(relight_filter(p, i, t, b, v).is_err());
        }
        for req in [
            VirtualBgRequest { action: "bogus".into(), ..Default::default() },
            VirtualBgRequest { action: "plate".into(),
                source: Some("nope.mp4".into()), output: "o.mp4".into(),
                ..Default::default() },
        ] {
            assert!(run_virtual_bg(&req).is_err());
        }
    }
}
