//! Multi-round-21 Round BJ: product 360 spin / unboxing /
//! spec cards, native Rust. Caller product photos (a turntable
//! sequence for a true spin, or one photo for a labelled
//! pseudo-spin), caller unboxing chapters over caller photos,
//! caller spec name/value pairs. Prices/specs are never
//! invented; empty caller material refuses by name.

use crate::frameio;
use crate::raster::{check_canvas, ease_in_out, ease_out, encode_rgba, Canvas};
use crate::render_util::{inp, probe_media, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SpinChapter {
    pub title: String,
    #[serde(default)]
    pub description: String,
    /// Caller photo for this chapter (optional).
    #[serde(default)]
    pub photo: String,
    #[serde(default)]
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SpecItem {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProductSpinRequest {
    /// spin | unboxing | specs | full
    pub action: String,
    #[serde(default)]
    pub output: String,
    /// Turntable photo sequence (true 360) or one photo
    /// (labelled pseudo-spin).
    #[serde(default)]
    pub frames: Vec<String>,
    /// Directory of turntable photos (natural sort) instead of
    /// an explicit frames list.
    #[serde(default)]
    pub frames_dir: String,
    #[serde(default)]
    pub product_name: String,
    #[serde(default)]
    pub tagline: String,
    #[serde(default)]
    pub price: String,
    #[serde(default)]
    pub chapters: Vec<SpinChapter>,
    #[serde(default)]
    pub specs: Vec<SpecItem>,
    /// Full rotations during the spin segment (0 = 1).
    #[serde(default)]
    pub rotations: f64,
    /// Reverse the turntable direction.
    #[serde(default)]
    pub reverse: bool,
    /// studio | dark | minimal
    #[serde(default)]
    pub style: String,
    #[serde(default)]
    pub audio_path: Option<String>,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default)]
    pub fps: u32,
    #[serde(default)]
    pub fa_digits: bool,
}

impl Default for ProductSpinRequest {
    fn default() -> Self {
        Self {
            action: "full".into(), output: String::new(), frames: Vec::new(),
            frames_dir: String::new(), product_name: String::new(),
            tagline: String::new(), price: String::new(), chapters: Vec::new(),
            specs: Vec::new(), rotations: 0.0, reverse: false,
            style: String::new(), audio_path: None, width: 0, height: 0,
            duration_ms: 0, fps: 0, fa_digits: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProductSpinResult {
    pub action: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub frames: u32,
    pub photos: u32,
    pub chapters: u32,
    pub specs: u32,
    pub pseudo_spin: bool,
    pub verified: bool,
    pub notes: Vec<String>,
}

/// Turntable frame index at progress 0..1 for `count` photos
/// and `rotations` full turns. Wraps; reverse flips direction.
pub fn spin_index(progress: f64, count: usize, rotations: f64, reverse: bool) -> usize {
    if count == 0 { return 0; }
    let turns = if rotations > 0.0 { rotations } else { 1.0 };
    let mut pos = progress.clamp(0.0, 1.0) * turns * count as f64;
    if reverse { pos = count as f64 - pos; }
    let idx = pos.floor() as i64;
    idx.rem_euclid(count as i64) as usize
}

/// Pseudo-spin horizontal squash for a single photo:
/// |cos| of the turn angle, floored so the product never
/// vanishes edge-on. Labelled approximation, not 3D.
pub fn pseudo_squash(progress: f64, rotations: f64) -> f64 {
    let turns = if rotations > 0.0 { rotations } else { 1.0 };
    let a = progress.clamp(0.0, 1.0) * turns * std::f64::consts::TAU;
    a.cos().abs().max(0.18)
}

struct Style { bg: [u8; 4], panel: [u8; 3], ink: [u8; 3], muted: [u8; 3], accent: [u8; 3] }

fn style_colors(style: &str) -> Result<Style> {
    Ok(match style {
        "" | "studio" => Style { bg: [22, 26, 34, 255], panel: [34, 40, 52], ink: [245, 247, 250], muted: [170, 180, 195], accent: [255, 190, 70] },
        "dark" => Style { bg: [10, 10, 14, 255], panel: [24, 24, 32], ink: [250, 250, 252], muted: [160, 160, 175], accent: [120, 220, 255] },
        "minimal" => Style { bg: [246, 247, 249, 255], panel: [255, 255, 255], ink: [28, 32, 40], muted: [110, 118, 130], accent: [30, 110, 220] },
        other => return Err(inp(format!("unknown style {other:?} (studio|dark|minimal)"))),
    })
}

struct Loaded { rgba: Vec<u8>, w: u32, h: u32 }

fn load_image(path: &Path) -> Result<Loaded> {
    if !path.is_file() {
        return Err(inp(format!("photo not found: {}", path.display())));
    }
    let probe = frameio::probe(path)?;
    if probe.width == 0 || probe.height == 0 {
        return Err(inp(format!("photo {} has no image stream", path.display())));
    }
    let (w, h) = frameio::working_size(probe.width, probe.height, 1400, 1400);
    let (w, h) = (w.max(2), h.max(2));
    Ok(Loaded { rgba: frameio::decode_rgba_image(path, w, h)?, w, h })
}

fn collect_frames(req: &ProductSpinRequest) -> Result<Vec<String>> {
    let mut frames = req.frames.clone();
    if frames.is_empty() && !req.frames_dir.trim().is_empty() {
        let dir = Path::new(&req.frames_dir);
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .map_err(|e| inp(format!("frames_dir {}: {e}", dir.display())))?
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| {
                p.extension().and_then(|x| x.to_str())
                    .map(|x| matches!(x.to_ascii_lowercase().as_str(),
                        "png" | "jpg" | "jpeg" | "webp" | "bmp"))
                    .unwrap_or(false)
            })
            .map(|p| p.display().to_string())
            .collect();
        names.sort_by(|a, b| {
            let key = |s: &String| {
                s.chars().filter(|c| c.is_ascii_digit()).collect::<String>()
                    .parse::<u64>().unwrap_or(0)
            };
            key(a).cmp(&key(b)).then_with(|| a.cmp(b))
        });
        frames = names;
    }
    Ok(frames)
}

pub fn run_product_spin(req: &ProductSpinRequest) -> Result<ProductSpinResult> {
    let action = req.action.trim().to_ascii_lowercase();
    if !matches!(action.as_str(), "spin" | "unboxing" | "specs" | "full") {
        return Err(inp(format!(
            "unknown product-spin action {:?} (spin|unboxing|specs|full)", req.action)));
    }
    if req.output.trim().is_empty() {
        return Err(inp(format!("product-spin {action} needs output")));
    }
    if req.chapters.len() > 24 || req.specs.len() > 24 {
        return Err(inp("product-spin caps: chapters 24, specs 24"));
    }
    for c in &req.chapters {
        if c.title.trim().is_empty() {
            return Err(inp("unboxing chapter needs a title (caller data)"));
        }
    }
    for s in &req.specs {
        if s.name.trim().is_empty() || s.value.trim().is_empty() {
            return Err(inp("spec item needs name and value (caller data; specs are never invented)"));
        }
    }
    if req.rotations != 0.0 && !(0.1..=10.0).contains(&req.rotations) {
        return Err(inp("rotations outside 0.1..=10"));
    }
    let frame_paths = collect_frames(req)?;
    if frame_paths.len() > 720 {
        return Err(inp("product-spin caps: turntable frames 720"));
    }
    let show_spin = matches!(action.as_str(), "spin" | "full");
    let show_unbox = matches!(action.as_str(), "unboxing" | "full") && !req.chapters.is_empty();
    let show_specs = matches!(action.as_str(), "specs" | "full") && !req.specs.is_empty();
    if show_spin && frame_paths.is_empty() {
        return Err(inp("product-spin spin needs frames[] or frames_dir (caller turntable photos)"));
    }
    if action == "unboxing" && req.chapters.is_empty() {
        return Err(inp("product-spin unboxing needs chapters[] (caller titles)"));
    }
    if action == "specs" && req.specs.is_empty() {
        return Err(inp("product-spin specs needs specs[] (caller name/value pairs)"));
    }
    let style_name = if req.style.is_empty() { "studio" } else { &req.style };
    let st = style_colors(style_name)?;
    let pseudo = frame_paths.len() == 1;

    let photos: Vec<Loaded> = if show_spin {
        frame_paths.iter().map(|p| load_image(Path::new(p))).collect::<Result<Vec<_>>>()?
    } else { Vec::new() };
    let chapter_photos: Vec<Option<Loaded>> = req.chapters.iter()
        .map(|c| if c.photo.trim().is_empty() { Ok(None) }
             else { load_image(Path::new(&c.photo)).map(Some) })
        .collect::<Result<Vec<_>>>()?;

    let spin_ms = if show_spin { 6000 } else { 0 };
    let chapter_ms: Vec<u64> = req.chapters.iter()
        .map(|c| if c.duration_ms == 0 { 3000 } else { c.duration_ms.clamp(800, 30_000) })
        .collect();
    let unbox_ms: u64 = if show_unbox { chapter_ms.iter().sum() } else { 0 };
    let specs_ms = if show_specs { 5000 } else { 0 };
    let planned = if req.duration_ms > 0 { req.duration_ms }
        else { (spin_ms + unbox_ms + specs_ms).max(4000) };
    let (w, h, duration_ms, fps) = check_canvas(
        if req.width == 0 { 1280 } else { req.width },
        if req.height == 0 { 720 } else { req.height },
        planned.max(500),
        if req.fps == 0 { 30 } else { req.fps },
    )?;
    let frames = (duration_ms * fps as u64 / 1000).max(1) as u32;
    let total_seg = (spin_ms + unbox_ms + specs_ms).max(1);
    let scale = duration_ms as f64 / total_seg as f64;
    let spin_seg = (spin_ms as f64 * scale) as u64;
    let unbox_seg = (unbox_ms as f64 * scale) as u64;

    let name = if req.product_name.trim().is_empty() { "Product".to_string() }
        else { req.product_name.clone() };
    let tagline = req.tagline.clone();
    let price = req.price.clone();
    let chapters = req.chapters.clone();
    let specs = req.specs.clone();
    let rotations = req.rotations;
    let reverse = req.reverse;
    let fa = req.fa_digits;
    let num = move |s: String| if fa { crate::dataviz::fa_digits(&s) } else { s };
    let output = PathBuf::from(&req.output);
    let audio = req.audio_path.as_deref()
        .filter(|s| !s.trim().is_empty()).map(PathBuf::from);
    if let Some(a) = &audio {
        if !a.is_file() {
            return Err(inp(format!("audio not found: {}", a.display())));
        }
    }
    encode_rgba(&output, w, h, fps, frames, false, "", audio.as_deref(), |frame| {
        let ms = frame as u64 * 1000 / fps as u64;
        let (fw, fh) = (w as f32, h as f32);
        let mut cv = Canvas::new(w, h, st.bg);
        // Studio floor glow.
        cv.ellipse_ring(fw / 2.0, fh * 0.86, fw * 0.30, fh * 0.055, fh * 0.02, st.accent, 0.35);
        cv.text(&name, fw / 2.0, fh * 0.085, (fh * 0.06).clamp(26.0, 84.0), st.ink);
        if !tagline.trim().is_empty() {
            cv.text(&tagline, fw / 2.0, fh * 0.145, (fh * 0.034).clamp(15.0, 48.0), st.muted);
        }
        if show_spin && ms < spin_seg && !photos.is_empty() {
            let prog = ms as f64 / spin_seg.max(1) as f64;
            let eased = ease_in_out(prog);
            if pseudo {
                let p = &photos[0];
                let squash = pseudo_squash(eased, rotations) as f32;
                let half = fw * 0.30 * squash;
                cv.blit_rgba(&p.rgba, p.w, p.h,
                    fw / 2.0 - half, fh * 0.20, fw / 2.0 + half, fh * 0.82,
                    "contain", 1.0, 0.0, 0.0, 1.0);
            } else {
                let idx = spin_index(eased, photos.len(), rotations, reverse);
                let p = &photos[idx];
                cv.blit_rgba(&p.rgba, p.w, p.h,
                    fw * 0.18, fh * 0.18, fw * 0.82, fh * 0.84,
                    "contain", 1.0, 0.0, 0.0, 1.0);
                let deg = ((eased * if rotations > 0.0 { rotations } else { 1.0 } * 360.0) % 360.0) as u32;
                cv.text(&num(format!("{deg}°")), fw / 2.0, fh * 0.915,
                        (fh * 0.036).clamp(16.0, 50.0), st.accent);
            }
            if !price.trim().is_empty() {
                let label = num(price.clone());
                let tw = cv.text_width(&label, (fh * 0.05).clamp(22.0, 70.0));
                cv.rounded_rect(fw * 0.94 - tw - fw * 0.04, fh * 0.78,
                                fw * 0.94, fh * 0.90, 16.0, st.accent, 0.95);
                cv.text(&label, fw * 0.94 - tw / 2.0 - fw * 0.02, fh * 0.84,
                        (fh * 0.05).clamp(22.0, 70.0), [24, 22, 18]);
            }
            return cv.px;
        }
        let ms2 = ms - spin_seg;
        if show_unbox && ms2 < unbox_seg {
            // Find chapter by scaled cumulative time.
            let mut acc = 0u64;
            let mut ci = chapters.len() - 1;
            let mut local = 0.0f64;
            for (i, &d) in chapter_ms.iter().enumerate() {
                let seg = (d as f64 * scale) as u64;
                if ms2 < acc + seg {
                    ci = i;
                    local = (ms2 - acc) as f64 / seg.max(1) as f64;
                    break;
                }
                acc += seg;
            }
            if let Some(Some(p)) = chapter_photos.get(ci) {
                let zoom = 1.0 + 0.08 * ease_out(local);
                cv.blit_rgba(&p.rgba, p.w, p.h, fw * 0.06, fh * 0.18,
                             fw * 0.62, fh * 0.86, "cover", zoom, 0.0, 0.0, 1.0);
            } else {
                cv.rounded_rect(fw * 0.06, fh * 0.18, fw * 0.62, fh * 0.86, 20.0, st.panel, 0.96);
                cv.text("UNBOXING", fw * 0.34, fh * 0.52,
                        (fh * 0.07).clamp(30.0, 96.0), st.accent);
            }
            let slide = ease_out((local * 3.0).min(1.0)) as f32;
            let x = fw * (0.66 + 0.03 * (1.0 - slide));
            cv.text(&num(format!("{} / {}", ci + 1, chapters.len())), x + fw * 0.13,
                    fh * 0.30, (fh * 0.034).clamp(15.0, 48.0), st.accent);
            cv.text(&chapters[ci].title, x + fw * 0.13, fh * 0.42,
                    (fh * 0.055).clamp(24.0, 76.0), st.ink);
            if !chapters[ci].description.trim().is_empty() {
                cv.text(&chapters[ci].description, x + fw * 0.13, fh * 0.54,
                        (fh * 0.034).clamp(15.0, 48.0), st.muted);
            }
            // Chapter progress segments.
            for i in 0..chapters.len() {
                let sx = fw * 0.06 + fw * 0.88 * i as f32 / chapters.len() as f32;
                let ex = fw * 0.06 + fw * 0.88 * (i + 1) as f32 / chapters.len() as f32;
                let a = if i < ci { 0.95 } else if i == ci { 0.35 + 0.6 * local as f32 } else { 0.25 };
                cv.rounded_rect(sx + 3.0, fh * 0.925, ex - 3.0, fh * 0.945, 4.0, st.accent, a);
            }
            return cv.px;
        }
        // Spec cards.
        let ms3 = ms - spin_seg - unbox_seg;
        let specs_seg = (specs_ms as f64 * scale).max(1.0);
        let prog = (ms3 as f64 / specs_seg).clamp(0.0, 1.0);
        if !photos.is_empty() {
            let p = &photos[0];
            cv.blit_rgba(&p.rgba, p.w, p.h, fw * 0.04, fh * 0.20,
                         fw * 0.40, fh * 0.84, "contain", 1.0, 0.0, 0.0, 1.0);
        }
        let shown = ((prog * specs.len() as f64 * 1.25).ceil() as usize)
            .min(specs.len());
        let row_h = fh * 0.62 / specs.len().max(1) as f32;
        for (i, s) in specs.iter().take(shown).enumerate() {
            let y = fh * 0.24 + row_h * i as f32;
            let pop = ease_out(((prog * specs.len() as f64 * 1.25) - i as f64).clamp(0.0, 1.0)) as f32;
            cv.rounded_rect(fw * 0.44, y, fw * (0.44 + 0.50 * pop), y + row_h * 0.82,
                            12.0, st.panel, 0.96);
            cv.disc(fw * 0.475, y + row_h * 0.41, (fh * 0.016).clamp(7.0, 22.0), st.accent, 1.0);
            let size = (row_h * 0.42).clamp(15.0, 52.0);
            let name_w = cv.text_width(&s.name, size);
            cv.text(&s.name, fw * 0.51 + name_w / 2.0, y + row_h * 0.41, size, st.muted);
            let value = num(s.value.clone());
            let val_w = cv.text_width(&value, size);
            cv.text(&value, fw * 0.92 - val_w / 2.0, y + row_h * 0.41, size, st.ink);
        }
        if !price.trim().is_empty() {
            cv.text(&num(price.clone()), fw / 2.0, fh * 0.93,
                    (fh * 0.05).clamp(22.0, 70.0), st.accent);
        }
        cv.px
    })?;
    let info = probe_media(&output)?;
    let mut notes = vec![
        "caller photos/specs/price only; nothing invented".into(),
    ];
    if pseudo && show_spin {
        notes.push("single photo: labelled pseudo-spin squash, not a true 360".into());
    }
    if show_spin && !pseudo {
        notes.push(format!("true turntable spin over {} caller photos", photos.len()));
    }
    Ok(ProductSpinResult {
        action, output: output.display().to_string(),
        width: info.width, height: info.height,
        duration_ms: info.duration_ms, frames,
        photos: frame_paths.len() as u32,
        chapters: req.chapters.len() as u32,
        specs: req.specs.len() as u32,
        pseudo_spin: pseudo && show_spin,
        verified: info.width == w && info.height == h
            && (info.duration_ms as i64 - duration_ms as i64).abs() <= 700,
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spin_math_and_refusals() {
        assert_eq!(spin_index(0.0, 36, 1.0, false), 0);
        assert_eq!(spin_index(0.5, 36, 1.0, false), 18);
        assert_eq!(spin_index(0.25, 36, 2.0, false), 18);
        assert_eq!(spin_index(0.0, 36, 1.0, true), 0);
        assert_eq!(spin_index(0.5, 36, 1.0, true), 18);
        assert!((pseudo_squash(0.0, 1.0) - 1.0).abs() < 0.01);
        assert!((pseudo_squash(0.25, 1.0) - 0.18).abs() < 0.01);
        for req in [
            ProductSpinRequest { action: "spin".into(), output: "o.mp4".into(), ..Default::default() },
            ProductSpinRequest { action: "specs".into(), output: "o.mp4".into(), ..Default::default() },
            ProductSpinRequest { action: "unboxing".into(), output: "o.mp4".into(), ..Default::default() },
            ProductSpinRequest { action: "bogus".into(), output: "o.mp4".into(), ..Default::default() },
        ] {
            assert!(run_product_spin(&req).is_err());
        }
    }
}
