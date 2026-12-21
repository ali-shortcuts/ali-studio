//! Multi-round-7 Round U: real-estate / product tour, native
//! Rust. Caller photos walkthrough with Ken Burns motion,
//! room/product labels, price + feature cards, contact outro,
//! and a floorplan segment where caller markers light up in
//! sequence with a connecting path. All data caller-supplied
//! (photos, price, features, marker positions) — nothing
//! invented, no map/tiles downloaded. Music carried.

use crate::driver_common::check_input_output;
use crate::frameio;
use crate::raster::{check_canvas, ease_in_out, ease_out, encode_rgba, Canvas};
use crate::render_util::{inp, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TourPhoto {
    pub path: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FloorMarker {
    /// Normalised 0..1 on the floorplan image.
    pub x: f64,
    pub y: f64,
    #[serde(default)]
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TourRequest {
    /// render | floorplan | full
    pub action: String,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub photos: Vec<TourPhoto>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub subtitle: String,
    #[serde(default)]
    pub price: String,
    #[serde(default)]
    pub currency: String,
    #[serde(default)]
    pub features: Vec<String>,
    #[serde(default)]
    pub contact: String,
    #[serde(default)]
    pub floorplan_path: Option<String>,
    #[serde(default)]
    pub markers: Vec<FloorMarker>,
    #[serde(default)]
    pub audio_path: Option<String>,
    /// modern | luxury | minimal
    #[serde(default)]
    pub style: String,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default)]
    pub fps: u32,
    #[serde(default)]
    pub photo_ms: u64,
    #[serde(default)]
    pub fa_digits: bool,
}

impl Default for TourRequest {
    fn default() -> Self {
        Self {
            action: "full".into(),
            output: String::new(),
            photos: Vec::new(),
            title: String::new(),
            subtitle: String::new(),
            price: String::new(),
            currency: String::new(),
            features: Vec::new(),
            contact: String::new(),
            floorplan_path: None,
            markers: Vec::new(),
            audio_path: None,
            style: String::new(),
            width: 0,
            height: 0,
            fps: 0,
            photo_ms: 0,
            fa_digits: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TourResult {
    pub action: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub frames: u32,
    pub photos: u32,
    pub markers: u32,
    pub style: String,
    pub verified: bool,
    pub notes: Vec<String>,
}

struct Style {
    bg: [u8; 4],
    panel: [u8; 3],
    ink: [u8; 3],
    accent: [u8; 3],
}

fn style_colors(style: &str) -> Result<Style> {
    Ok(match style {
        "" | "modern" => Style {
            bg: [16, 20, 28, 255],
            panel: [24, 30, 42],
            ink: [245, 247, 250],
            accent: [45, 190, 160],
        },
        "luxury" => Style {
            bg: [18, 16, 14, 255],
            panel: [34, 30, 24],
            ink: [250, 244, 230],
            accent: [201, 162, 75],
        },
        "minimal" => Style {
            bg: [248, 248, 246, 255],
            panel: [255, 255, 255],
            ink: [30, 32, 38],
            accent: [40, 90, 200],
        },
        other => {
            return Err(inp(format!(
                "unknown style {other:?} (modern|luxury|minimal)"
            )))
        }
    })
}

/// Marker activation times: evenly spaced across segment.
pub fn marker_times(count: usize, segment_ms: u64) -> Vec<u64> {
    if count == 0 {
        return Vec::new();
    }
    (0..count)
        .map(|i| segment_ms * (i as u64 + 1) / (count as u64 + 1))
        .collect()
}

struct LoadedPhoto {
    rgba: Vec<u8>,
    w: u32,
    h: u32,
    label: String,
    description: String,
    duration_ms: u64,
}

fn load_photo(p: &TourPhoto, def_ms: u64) -> Result<LoadedPhoto> {
    let path = Path::new(&p.path);
    if !path.exists() {
        return Err(inp(format!("photo {} not found", path.display())));
    }
    let probe = frameio::probe(path)?;
    if probe.width == 0 || probe.height == 0 {
        return Err(inp(format!("photo {} has no image stream", path.display())));
    }
    // Decode at up to 1600px for Ken Burns headroom.
    let (w, h) = frameio::working_size(probe.width, probe.height, 1600, 1600);
    let (w, h) = if w < probe.width.min(1600) {
        (probe.width.min(1600) & !1, probe.height.min(1600) & !1)
    } else {
        (w, h)
    };
    let rgba = frameio::decode_rgba_image(path, w.max(2), h.max(2))?;
    Ok(LoadedPhoto {
        rgba,
        w: w.max(2),
        h: h.max(2),
        label: p.label.clone(),
        description: p.description.clone(),
        duration_ms: if p.duration_ms == 0 { def_ms } else { p.duration_ms },
    })
}

#[allow(clippy::too_many_arguments)]
fn draw_label_card(
    cv: &mut Canvas,
    st: &Style,
    label: &str,
    description: &str,
    index: usize,
    total: usize,
    progress: f64,
) {
    if label.trim().is_empty() && description.trim().is_empty() {
        return;
    }
    let (w, h) = (cv.w as f32, cv.h as f32);
    let slide = ease_out((progress * 4.0).min(1.0)) as f32;
    let size = (h * 0.052).clamp(20.0, 56.0);
    let desc_size = size * 0.62;
    let label_w = cv.text_width(label, size);
    let desc_w = if description.is_empty() {
        0.0
    } else {
        cv.text_width(description, desc_size)
    };
    let card_w = (label_w.max(desc_w) + size * 2.4).min(w * 0.9);
    let card_h = if description.is_empty() {
        size * 1.9
    } else {
        size * 2.9
    };
    let x0 = w * 0.05 - (1.0 - slide) * card_w;
    let y1 = h * 0.94;
    let y0 = y1 - card_h;
    cv.rounded_rect(x0, y0, x0 + card_w, y1, size * 0.35, st.panel, 0.88);
    cv.rect(x0, y0, x0 + 7.0, y1, st.accent, 1.0);
    // Counter chip.
    let counter = format!("{} / {}", index + 1, total);
    cv.text(&counter, x0 + card_w - size * 1.1, y0 + size * 0.55, size * 0.55, st.accent);
    cv.text(label, x0 + size * 0.9 + label_w / 2.0, y0 + size * 0.95, size, st.ink);
    if !description.is_empty() {
        cv.text(
            description,
            x0 + size * 0.9 + desc_w / 2.0,
            y0 + size * 2.15,
            desc_size,
            st.ink,
        );
    }
}

pub fn run_tour(req: &TourRequest) -> Result<TourResult> {
    match req.action.as_str() {
        "render" | "floorplan" | "full" => {}
        other => {
            return Err(inp(format!(
                "unknown tour action {other:?} (render|floorplan|full)"
            )))
        }
    }
    if req.output.trim().is_empty() {
        return Err(inp("tour needs output"));
    }
    let style_name = if req.style.is_empty() { "modern" } else { &req.style };
    let st = style_colors(style_name)?;
    let output = PathBuf::from(&req.output);
    let want_photos = req.action != "floorplan";
    let want_floor = req.action != "render";
    if want_photos && req.photos.is_empty() {
        return Err(inp(
            "tour needs photos[] (caller photos, never invented)",
        ));
    }
    if req.photos.len() > 64 {
        return Err(inp("tour photos cap 64"));
    }
    if req.features.len() > 24 {
        return Err(inp("tour features cap 24"));
    }
    if req.markers.len() > 64 {
        return Err(inp("tour markers cap 64"));
    }
    for m in &req.markers {
        if !(0.0..=1.0).contains(&m.x) || !(0.0..=1.0).contains(&m.y) {
            return Err(inp(format!(
                "marker {:?} at ({}, {}) outside normalised 0..1",
                m.label, m.x, m.y
            )));
        }
    }
    let floor_path = req.floorplan_path.clone().filter(|s| !s.trim().is_empty());
    if want_floor && floor_path.is_none() {
        return Err(inp(
            "tour floorplan/full needs floorplan_path (caller floorplan image)",
        ));
    }
    if want_floor && req.markers.is_empty() {
        return Err(inp(
            "tour floorplan needs markers[] (caller positions, never detected)",
        ));
    }
    let def_photo_ms = if req.photo_ms == 0 { 3000 } else { req.photo_ms };
    let mut photos = Vec::new();
    if want_photos {
        for p in &req.photos {
            check_input_output(Path::new(&p.path), &output)?;
            photos.push(load_photo(p, def_photo_ms)?);
        }
    }
    let floor_img = match &floor_path {
        Some(p) if want_floor => {
            check_input_output(Path::new(p), &output)?;
            let path = Path::new(p);
            if !path.exists() {
                return Err(inp(format!("floorplan {} not found", path.display())));
            }
            let probe = frameio::probe(path)?;
            let (w, h) = frameio::working_size(probe.width.max(2), probe.height.max(2), 1600, 1600);
            Some((frameio::decode_rgba_image(path, w, h)?, w, h))
        }
        _ => None,
    };
    // Timeline: intro 1.6s (if title) + photos + floorplan
    // 1.2s/marker (min 3s) + outro 1.8s (price/contact).
    let intro_ms = if req.title.trim().is_empty() { 0 } else { 1600 };
    let photos_ms: u64 = photos.iter().map(|p| p.duration_ms).sum();
    let floor_ms = if floor_img.is_some() {
        (req.markers.len() as u64 * 1200).max(3000)
    } else {
        0
    };
    let outro_ms = if req.price.trim().is_empty() && req.contact.trim().is_empty() {
        0
    } else {
        2000
    };
    let total_ms = intro_ms + photos_ms + floor_ms + outro_ms;
    let (w, h, duration_ms, fps) = check_canvas(
        if req.width == 0 { 1280 } else { req.width },
        if req.height == 0 { 720 } else { req.height },
        total_ms,
        if req.fps == 0 { 30 } else { req.fps },
    )?;
    let frames = (duration_ms * fps as u64 / 1000).max(1) as u32;
    let mut photo_starts = Vec::new();
    let mut acc = intro_ms;
    for p in &photos {
        photo_starts.push(acc);
        acc += p.duration_ms;
    }
    let floor_start = intro_ms + photos_ms;
    let outro_start = floor_start + floor_ms;
    let marker_at = marker_times(req.markers.len(), floor_ms);
    let title = req.title.clone();
    let subtitle = req.subtitle.clone();
    let price = if req.fa_digits {
        crate::dataviz::fa_digits(&req.price)
    } else {
        req.price.clone()
    };
    let currency = req.currency.clone();
    let features = req.features.clone();
    let contact = req.contact.clone();
    let markers = req.markers.clone();
    let audio = req
        .audio_path
        .as_ref()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from);
    if let Some(a) = &audio {
        if !a.exists() {
            return Err(inp(format!("audio {} not found", a.display())));
        }
    }
    let n_photos = photos.len();
    encode_rgba(
        &output,
        w,
        h,
        fps,
        frames,
        false,
        "",
        audio.as_deref(),
        |frame| {
            let ms = frame as u64 * 1000 / fps as u64;
            let mut cv = Canvas::new(w, h, st.bg);
            let (fw, fh) = (w as f32, h as f32);
            if ms < intro_ms {
                // Intro card over first photo (dimmed) or bg.
                if let Some(p) = photos.first() {
                    cv.blit_rgba(&p.rgba, p.w, p.h, 0.0, 0.0, fw, fh, "cover", 1.05, 0.0, 0.0, 1.0);
                    cv.rect(0.0, 0.0, fw, fh, [0, 0, 0], 0.45);
                }
                let p = ease_out(ms as f64 / intro_ms.max(1) as f64) as f32;
                let size = (fh * 0.085).clamp(28.0, 84.0);
                cv.text(&title, fw / 2.0, fh * (0.44 - 0.04 * (1.0 - p)), size, st.ink);
                cv.line(fw * 0.42, fh * 0.52, fw * 0.58, fh * 0.52, 5.0, st.accent, p);
                if !subtitle.trim().is_empty() {
                    cv.text(&subtitle, fw / 2.0, fh * 0.60, size * 0.5, st.ink);
                }
                if !price.trim().is_empty() {
                    let label = format!("{price} {currency}").trim().to_string();
                    let ps = size * 0.62;
                    let pw = cv.text_width(&label, ps) + ps * 1.6;
                    cv.rounded_rect(fw / 2.0 - pw / 2.0, fh * 0.68, fw / 2.0 + pw / 2.0, fh * 0.68 + ps * 1.7, ps * 0.5, st.accent, 0.95 * p);
                    cv.text(&label, fw / 2.0, fh * 0.68 + ps * 0.88, ps, [255, 255, 255]);
                }
            } else if ms < floor_start && n_photos > 0 {
                // Photo segment with crossfade + Ken Burns.
                let mut idx = n_photos - 1;
                for i in 0..n_photos {
                    if ms < photo_starts[i] + photos[i].duration_ms {
                        idx = i;
                        break;
                    }
                }
                let local = ms - photo_starts[idx];
                let prog = local as f64 / photos[idx].duration_ms.max(1) as f64;
                let dir = if idx % 2 == 0 { 1.0 } else { -1.0 };
                let zoom = 1.0 + 0.14 * ease_in_out(prog);
                let pan = dir * (prog - 0.5) * 0.7;
                let p = &photos[idx];
                cv.blit_rgba(&p.rgba, p.w, p.h, 0.0, 0.0, fw, fh, "cover", zoom, pan, 0.0, 1.0);
                // Crossfade from previous at segment start.
                if idx > 0 && local < 450 {
                    let prev = &photos[idx - 1];
                    let a = 1.0 - local as f32 / 450.0;
                    cv.blit_rgba(&prev.rgba, prev.w, prev.h, 0.0, 0.0, fw, fh, "cover", 1.14, -dir * 0.35, 0.0, a);
                }
                draw_label_card(&mut cv, &st, &p.label, &p.description, idx, n_photos, prog);
                // Feature chips on first photo segment.
                if idx == 0 && !features.is_empty() {
                    let size = (fh * 0.038).clamp(15.0, 34.0);
                    let mut x = fw * 0.05;
                    let y = fh * 0.07;
                    for (i, f) in features.iter().take(6).enumerate() {
                        let appear = ease_out(((prog * 3.0) - i as f64 * 0.35).clamp(0.0, 1.0)) as f32;
                        if appear <= 0.0 {
                            continue;
                        }
                        let tw = cv.text_width(f, size) + size * 1.4;
                        if x + tw > fw * 0.96 {
                            break;
                        }
                        cv.rounded_rect(x, y, x + tw, y + size * 1.8, size * 0.9, st.panel, 0.85 * appear);
                        cv.disc(x + size * 0.55, y + size * 0.9, size * 0.22, st.accent, appear);
                        cv.text(f, x + tw / 2.0 + size * 0.3, y + size * 0.92, size, st.ink);
                        x += tw + size * 0.5;
                    }
                }
                // Progress segments.
                let seg_w = fw * 0.9 / n_photos as f32;
                for i in 0..n_photos {
                    let x0 = fw * 0.05 + i as f32 * seg_w;
                    cv.rounded_rect(x0, fh * 0.025, x0 + seg_w - 6.0, fh * 0.025 + 6.0, 3.0, [255, 255, 255], 0.35);
                    let fill = if i < idx {
                        1.0
                    } else if i == idx {
                        prog as f32
                    } else {
                        0.0
                    };
                    if fill > 0.0 {
                        cv.rounded_rect(x0, fh * 0.025, x0 + (seg_w - 6.0) * fill, fh * 0.025 + 6.0, 3.0, st.accent, 1.0);
                    }
                }
            } else if ms < outro_start {
                // Floorplan segment.
                if let Some((img, iw, ih)) = &floor_img {
                    let local = ms - floor_start;
                    cv.blit_rgba(img, *iw, *ih, fw * 0.04, fh * 0.10, fw * 0.96, fh * 0.94, "contain", 1.0, 0.0, 0.0, 1.0);
                    // Contain rect for marker mapping.
                    let s = ((fw * 0.92) / *iw as f32).min((fh * 0.84) / *ih as f32);
                    let (dw, dh) = (*iw as f32 * s, *ih as f32 * s);
                    let (dx, dy) = (fw * 0.04 + (fw * 0.92 - dw) / 2.0, fh * 0.10 + (fh * 0.84 - dh) / 2.0);
                    let size = (fh * 0.05).clamp(18.0, 44.0);
                    cv.text("Floorplan", fw / 2.0, fh * 0.055, size, st.ink);
                    // Path between activated markers.
                    let active: Vec<usize> = (0..markers.len())
                        .filter(|&i| local >= marker_at[i])
                        .collect();
                    for pair in active.windows(2) {
                        let a = &markers[pair[0]];
                        let b = &markers[pair[1]];
                        cv.line(
                            dx + a.x as f32 * dw,
                            dy + a.y as f32 * dh,
                            dx + b.x as f32 * dw,
                            dy + b.y as f32 * dh,
                            4.0,
                            st.accent,
                            0.85,
                        );
                    }
                    for (i, m) in markers.iter().enumerate() {
                        let (mx, my) = (dx + m.x as f32 * dw, dy + m.y as f32 * dh);
                        if local >= marker_at[i] {
                            let age = (local - marker_at[i]) as f64;
                            let pulse = 1.0 + 0.6 * (-age / 350.0).exp() as f32;
                            cv.disc(mx, my, size * 0.42 * pulse, st.accent, 0.35);
                            cv.disc(mx, my, size * 0.34, st.accent, 1.0);
                            cv.text(&format!("{}", i + 1), mx, my, size * 0.5, [255, 255, 255]);
                            if !m.label.trim().is_empty() {
                                let lw = cv.text_width(&m.label, size * 0.62);
                                cv.rounded_rect(mx - lw / 2.0 - 12.0, my - size * 1.55, mx + lw / 2.0 + 12.0, my - size * 0.62, size * 0.3, st.panel, 0.9);
                                cv.text(&m.label, mx, my - size * 1.08, size * 0.62, st.ink);
                            }
                        } else {
                            cv.ring(mx, my, size * 0.3, 3.0, st.accent, 0.45);
                        }
                    }
                }
            } else {
                // Outro: price + features + contact.
                if let Some(p) = photos.last() {
                    cv.blit_rgba(&p.rgba, p.w, p.h, 0.0, 0.0, fw, fh, "cover", 1.08, 0.0, 0.0, 1.0);
                    cv.rect(0.0, 0.0, fw, fh, [0, 0, 0], 0.55);
                }
                let local = ms - outro_start;
                let p = ease_out((local as f64 / 700.0).min(1.0)) as f32;
                let size = (fh * 0.07).clamp(24.0, 68.0);
                if !title.trim().is_empty() {
                    cv.text(&title, fw / 2.0, fh * 0.26, size, st.ink);
                }
                if !price.trim().is_empty() {
                    let label = format!("{price} {currency}").trim().to_string();
                    cv.text(&label, fw / 2.0, fh * 0.42, size * 1.25, st.accent);
                }
                // Feature grid (2 columns).
                let fsize = (fh * 0.04).clamp(16.0, 36.0);
                for (i, f) in features.iter().take(8).enumerate() {
                    let appear = ease_out(((local as f64 / 900.0) - i as f64 * 0.12).clamp(0.0, 1.0)) as f32;
                    if appear <= 0.0 {
                        continue;
                    }
                    let col = (i % 2) as f32;
                    let row = (i / 2) as f32;
                    let x = fw * (0.30 + col * 0.40);
                    let y = fh * 0.56 + row * fsize * 1.9;
                    cv.disc(x - fsize * 0.9, y, fsize * 0.24, st.accent, appear);
                    let tw = cv.text_width(f, fsize);
                    cv.text(f, x + tw / 2.0, y, fsize, st.ink);
                }
                if !contact.trim().is_empty() {
                    let cs = size * 0.62;
                    let cw2 = cv.text_width(&contact, cs) + cs * 1.8;
                    cv.rounded_rect(fw / 2.0 - cw2 / 2.0, fh * 0.86, fw / 2.0 + cw2 / 2.0, fh * 0.86 + cs * 1.8, cs * 0.9, st.accent, 0.95 * p);
                    cv.text(&contact, fw / 2.0, fh * 0.86 + cs * 0.92, cs, [255, 255, 255]);
                }
            }
            cv.px
        },
    )?;
    let info = crate::render_util::probe_media(&output)?;
    Ok(TourResult {
        action: req.action.clone(),
        output: output.display().to_string(),
        width: info.width,
        height: info.height,
        duration_ms: info.duration_ms,
        frames,
        photos: n_photos as u32,
        markers: req.markers.len() as u32,
        style: style_name.to_string(),
        verified: info.width == w
            && info.height == h
            && (info.duration_ms as i64 - duration_ms as i64).abs() <= 700,
        notes: vec![
            "caller photos/price/features/markers only, never invented".into(),
            format!(
                "timeline intro {intro_ms}ms + photos {photos_ms}ms + floorplan {floor_ms}ms + outro {outro_ms}ms"
            ),
            "floorplan markers light in caller order with connecting path".into(),
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marker_timing_and_refusals() {
        assert_eq!(marker_times(3, 4000), vec![1000, 2000, 3000]);
        assert!(marker_times(0, 4000).is_empty());
        assert!(style_colors("luxury").is_ok());
        assert!(style_colors("neon").is_err());
        let req = TourRequest {
            action: "full".into(),
            output: "o.mp4".into(),
            ..Default::default()
        };
        assert!(run_tour(&req).is_err()); // no photos
        let req = TourRequest {
            action: "floorplan".into(),
            output: "o.mp4".into(),
            floorplan_path: Some("plan.png".into()),
            markers: vec![FloorMarker { x: 1.5, y: 0.5, label: "x".into() }],
            ..Default::default()
        };
        assert!(run_tour(&req).is_err()); // marker out of range
    }
}
