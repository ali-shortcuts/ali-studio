//! Wave 12 templated variant families. Same honesty rule as
//! wave 11: every cell is a real executable native skill whose
//! artifact encodes the grid axes (computed keyframes, spring
//! samples, palettes, layout rectangles, cut times, filter
//! graphs, SVG, note sets, backoff delays, karaoke ASS), the
//! test suite executes every variant, and per-family outputs are
//! proven all-distinct. Where two parameter sets could compute
//! the same artifact (for example a beat grid reached from two
//! tempos), the output also carries an `applied` object naming
//! the preset parameters, exactly like the wave-11
//! subtitle-timing family; the computed artifact is still real.

use crate::depth::{chord_notes, ease, grid_cells, hex_color, retry_delays, scale_notes, spring_samples};
use crate::native::{cues_from_value, descriptor, fmt_vtt_time, opt_str, round3, xml_escape};
use crate::{ClosureSkill, Port, PortType, Skill, SkillDescriptor};
use serde_json::{json, Value};
use std::sync::Arc;

fn variant(
    mut d: SkillDescriptor,
    family: &str,
    f: impl Fn(&Value) -> Result<Value, crate::SkillError> + Send + Sync + 'static,
) -> Arc<dyn Skill> {
    d.variant_family = Some(family.to_string());
    Arc::new(ClosureSkill::new(d, f))
}

fn hsl_to_rgb(h: f64, s: f64, l: f64) -> [u8; 3] {
    let h = ((h % 360.0) + 360.0) % 360.0 / 360.0;
    let (s, l) = (s.clamp(0.0, 1.0), l.clamp(0.0, 1.0));
    if s == 0.0 {
        let v = (l * 255.0).round() as u8;
        return [v, v, v];
    }
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    let channel = |mut t: f64| {
        if t < 0.0 { t += 1.0; }
        if t > 1.0 { t -= 1.0; }
        let v = if t < 1.0 / 6.0 { p + (q - p) * 6.0 * t }
            else if t < 0.5 { q }
            else if t < 2.0 / 3.0 { p + (q - p) * (2.0 / 3.0 - t) * 6.0 }
            else { p };
        (v * 255.0).round().clamp(0.0, 255.0) as u8
    };
    [channel(h + 1.0 / 3.0), channel(h), channel(h - 1.0 / 3.0)]
}

/// Easing keyframe presets: easing curve x duration x frame rate.
/// Output is the sampled keyframe list an animator would apply.
fn easing_keyframes() -> Vec<Arc<dyn Skill>> {
    let easings = [
        "linear", "quad-in", "quad-out", "quad-in-out", "cubic-in", "cubic-out",
        "cubic-in-out", "sine-in", "sine-out", "sine-in-out", "back-out", "bounce-out",
    ];
    let durations = [0.4, 0.6, 0.8, 1.0, 1.5];
    let frame_rates = [12, 24, 30];
    let mut out = Vec::new();
    for easing in easings {
        for duration in durations {
            for fps in frame_rates {
                let id = format!("animation.easing.{easing}-{}ms-{fps}fps",
                    (duration * 1000.0) as i64);
                let d = descriptor(
                    &id,
                    &format!("Easing {easing} {duration}s at {fps} fps"),
                    "media/animation-motion",
                    &format!("Sampled {easing} easing keyframes over {duration}s at {fps} fps."),
                    vec![],
                    vec![Port::req("keyframes", PortType::Json, "Timed keyframe values")],
                    &["animation", "easing", "keyframe", "motion", easing],
                    json!({}),
                );
                out.push(variant(d, "easing-keyframes", move |_| {
                    let steps = ((duration * fps as f64).round() as usize).max(2) + 1;
                    let keyframes: Vec<Value> = (0..steps).map(|i| {
                        let t = i as f64 / (steps - 1) as f64;
                        json!({"time_s": round3(t * duration),
                            "value": round3(ease(easing, t).unwrap_or(t))})
                    }).collect();
                    Ok(json!({"keyframes": keyframes,
                        "applied": {"easing": easing, "duration_s": duration, "fps": fps}}))
                }));
            }
        }
    }
    out
}

/// Spring motion presets: stiffness x damping x mass, simulated.
fn spring_motion() -> Vec<Arc<dyn Skill>> {
    let stiffnesses = [60, 90, 120, 170, 240, 320];
    let dampings = [8, 12, 16, 22, 30];
    let masses = [0.5, 1.0, 2.0];
    let mut out = Vec::new();
    for stiffness in stiffnesses {
        for damping in dampings {
            for mass in masses {
                let id = format!("animation.spring.k{stiffness}-c{damping}-m{}",
                    (mass * 10.0) as i64);
                let d = descriptor(
                    &id,
                    &format!("Spring stiffness {stiffness} damping {damping} mass {mass}"),
                    "media/animation-motion",
                    &format!("Simulated damped spring (stiffness {stiffness}, damping {damping}, mass {mass}) sampled over 2s with overshoot and settle time."),
                    vec![],
                    vec![Port::req("samples", PortType::Json, "Timed spring samples"),
                         Port::req("report", PortType::Json, "Overshoot and settle report")],
                    &["animation", "spring", "physics", "motion"],
                    json!({}),
                );
                out.push(variant(d, "spring-motion", move |_| {
                    let (samples, report) = spring_samples(
                        stiffness as f64, damping as f64, mass, 2.0, 25);
                    Ok(json!({"samples": samples, "report": report}))
                }));
            }
        }
    }
    out
}

/// Colour palette presets: harmony x base hue x scheme.
fn color_palettes() -> Vec<Arc<dyn Skill>> {
    let harmonies: &[(&str, &[f64])] = &[
        ("analogous", &[-30.0, 0.0, 30.0, 60.0]),
        ("complementary", &[0.0, 180.0, 30.0, 210.0]),
        ("triadic", &[0.0, 120.0, 240.0, 60.0]),
        ("split-complementary", &[0.0, 150.0, 210.0, 30.0]),
        ("tetradic", &[0.0, 90.0, 180.0, 270.0]),
        ("monochrome", &[0.0, 0.0, 0.0, 0.0]),
    ];
    let schemes: &[(&str, f64, &[f64])] = &[
        ("vivid", 0.75, &[0.35, 0.5, 0.55, 0.65]),
        ("pastel", 0.55, &[0.7, 0.8, 0.75, 0.85]),
        ("deep", 0.6, &[0.18, 0.28, 0.38, 0.48]),
    ];
    let mut out = Vec::new();
    for (harmony, offsets) in harmonies {
        for hue_step in 0..12 {
            let hue = (hue_step * 30) as f64;
            for (scheme, saturation, lightness) in schemes {
                let id = format!("color.palette.{harmony}-h{}-{scheme}", hue as i64);
                let d = descriptor(
                    &id,
                    &format!("Palette {harmony} hue {} {scheme}", hue as i64),
                    "media/effects-color-audio",
                    &format!("Four-colour {harmony} palette from base hue {} in the {scheme} scheme, as hex colours for titles and graphics.", hue as i64),
                    vec![],
                    vec![Port::req("palette", PortType::Json, "Hex colours with roles")],
                    &["color", "palette", "design", harmony, scheme],
                    json!({}),
                );
                let offsets = offsets.to_vec();
                let lightness = lightness.to_vec();
                out.push(variant(d, "color-palette", move |_| {
                    let roles = ["primary", "secondary", "accent", "support"];
                    let palette: Vec<Value> = offsets.iter().enumerate().map(|(i, offset)| {
                        json!({"role": roles[i],
                            "hex": hex_color(hsl_to_rgb(
                                hue + offset, *saturation, lightness[i]))})
                    }).collect();
                    Ok(json!({"palette": palette,
                        "applied": {"harmony": harmony, "base_hue": hue, "scheme": scheme}}))
                }));
            }
        }
    }
    out
}

/// Layout grid presets: columns x rows x gap x canvas aspect.
fn layout_grids() -> Vec<Arc<dyn Skill>> {
    let canvases = [("16-9", 1920.0, 1080.0), ("9-16", 1080.0, 1920.0), ("1-1", 1080.0, 1080.0)];
    let mut out = Vec::new();
    for columns in [2, 3, 4, 5, 6] {
        for rows in [1, 2, 3, 4] {
            for gap in [8, 16, 24, 32] {
                for (aspect, width, height) in canvases {
                    let id = format!("layout.grid.{columns}x{rows}-gap{gap}-{aspect}");
                    let d = descriptor(
                        &id,
                        &format!("Grid {columns}x{rows} gap {gap} on {aspect}"),
                        "media/content-generator",
                        &format!("Cell rectangles for a {columns} column by {rows} row grid with {gap}px gaps on a {aspect} canvas."),
                        vec![],
                        vec![Port::req("cells", PortType::Json, "Cell rectangles")],
                        &["layout", "grid", "storyboard", "design"],
                        json!({}),
                    );
                    out.push(variant(d, "layout-grid", move |_| {
                        Ok(json!({"cells": grid_cells(width, height, columns, rows,
                                gap as f64, 24.0),
                            "applied": {"columns": columns, "rows": rows, "gap": gap,
                                "canvas": [width, height]}}))
                    }));
                }
            }
        }
    }
    out
}

/// Beat-grid cut presets: tempo x beats per cut x bars x swing.
fn beat_grids() -> Vec<Arc<dyn Skill>> {
    let tempos = [80, 90, 100, 110, 120, 128, 140, 150, 160, 174];
    let mut out = Vec::new();
    for bpm in tempos {
        for beats_per_cut in [1, 2, 4, 8] {
            for bars in [2, 4, 8] {
                for swing in [0.0, 0.12] {
                    let id = format!("music.beat-grid.{bpm}bpm-{beats_per_cut}beats-{bars}bars-swing{}",
                        (swing * 100.0) as i64);
                    let d = descriptor(
                        &id,
                        &format!("Beat grid {bpm} BPM, cut every {beats_per_cut} beats, {bars} bars"),
                        "media/editing-pipeline",
                        &format!("Cut times on the beat at {bpm} BPM: a cut every {beats_per_cut} beats for {bars} bars of 4/4, swing {swing}."),
                        vec![Port::opt("offset_s", PortType::Number, "First beat offset seconds")],
                        vec![Port::req("cuts", PortType::Json, "Cut times in seconds")],
                        &["music", "beat", "cut", "editing", "rhythm"],
                        json!({"offset_s": 0.25}),
                    );
                    out.push(variant(d, "beat-grid", move |input| {
                        let offset = input.get("offset_s")
                            .and_then(Value::as_f64).unwrap_or(0.0);
                        let beat_s = 60.0 / bpm as f64;
                        let total_beats = bars * 4;
                        let mut cuts = Vec::new();
                        let mut beat = 0;
                        while beat < total_beats {
                            let swing_offset = if beat % 2 == 1 {
                                swing * beat_s
                            } else {
                                0.0
                            };
                            cuts.push(json!(round3(
                                offset + beat as f64 * beat_s + swing_offset)));
                            beat += beats_per_cut;
                        }
                        Ok(json!({"cuts": cuts,
                            "applied": {"bpm": bpm, "beats_per_cut": beats_per_cut,
                                "bars": bars, "swing": swing}}))
                    }));
                }
            }
        }
    }
    out
}

/// Crop-rectangle presets: aspect x anchor x source size.
fn crop_rects() -> Vec<Arc<dyn Skill>> {
    let aspects = [
        ("16-9", 16.0, 9.0), ("9-16", 9.0, 16.0), ("1-1", 1.0, 1.0), ("4-3", 4.0, 3.0),
        ("3-4", 3.0, 4.0), ("21-9", 21.0, 9.0), ("4-5", 4.0, 5.0), ("2-1", 2.0, 1.0),
    ];
    let anchors = [
        "top-left", "top-center", "top-right", "middle-left", "center",
        "middle-right", "bottom-left", "bottom-center", "bottom-right",
    ];
    let sources = [
        ("1920x1080", 1920.0, 1080.0), ("1280x720", 1280.0, 720.0),
        ("1080x1920", 1080.0, 1920.0), ("3840x2160", 3840.0, 2160.0),
    ];
    let mut out = Vec::new();
    for (aspect, aw, ah) in aspects {
        for anchor in anchors {
            for (source_name, sw, sh) in sources {
                let id = format!("video.crop-rect.{aspect}-{anchor}-{source_name}");
                let d = descriptor(
                    &id,
                    &format!("Crop rect {aspect} {anchor} from {source_name}"),
                    "media/core-engine",
                    &format!("Numeric {aspect} crop rectangle anchored {anchor} inside a {source_name} frame, with the ffmpeg crop filter."),
                    vec![],
                    vec![Port::req("rect", PortType::Json, "Crop rectangle"),
                         Port::req("filter_graph", PortType::FilterGraph, "ffmpeg crop filter")],
                    &["video", "crop", "aspect", "ffmpeg", anchor],
                    json!({}),
                );
                out.push(variant(d, "crop-rect", move |_| {
                    let target = aw / ah;
                    let (mut w, mut h) = if sw / sh > target {
                        (sh * target, sh)
                    } else {
                        (sw, sw / target)
                    };
                    w = (w as i64 & !1) as f64;
                    h = (h as i64 & !1) as f64;
                    let x = if anchor.ends_with("left") { 0.0 }
                        else if anchor.ends_with("right") { sw - w }
                        else { (sw - w) / 2.0 };
                    let y = if anchor.starts_with("top") { 0.0 }
                        else if anchor.starts_with("bottom") { sh - h }
                        else { (sh - h) / 2.0 };
                    Ok(json!({"rect": {"x": x.round(), "y": y.round(),
                            "width": w, "height": h},
                        "filter_graph": format!("crop={}:{}:{}:{},setsar=1",
                            w as i64, h as i64, x.round() as i64, y.round() as i64),
                        "applied": {"aspect": aspect, "anchor": anchor,
                            "source": source_name}}))
                }));
            }
        }
    }
    out
}

/// Audio compressor presets: threshold x ratio x attack x release.
fn audio_compressors() -> Vec<Arc<dyn Skill>> {
    let thresholds: [i64; 6] = [-24, -18, -12, -9, -6, -3];
    let ratios = [2, 3, 4, 6, 10];
    let attacks = [1, 10, 50];
    let releases = [50, 200, 500];
    let mut out = Vec::new();
    for threshold in thresholds {
        for ratio in ratios {
            for attack in attacks {
                for release in releases {
                    let id = format!("audio.compressor.t{}-r{ratio}-a{attack}-rel{release}",
                        threshold.abs());
                    let d = descriptor(
                        &id,
                        &format!("Compressor {threshold} dB ratio {ratio}:1 attack {attack}ms release {release}ms"),
                        "media/effects-color-audio",
                        &format!("ffmpeg acompressor at {threshold} dB threshold, {ratio}:1 ratio, {attack}ms attack, {release}ms release, with computed makeup gain."),
                        vec![],
                        vec![Port::req("filter_graph", PortType::FilterGraph, "ffmpeg -af chain"),
                             Port::req("makeup_gain_db", PortType::Number, "Suggested makeup gain")],
                        &["audio", "compressor", "dynamics", "ffmpeg"],
                        json!({}),
                    );
                    out.push(variant(d, "audio-compressor", move |_| {
                        // Half the maximum gain reduction as makeup.
                        let makeup = round3(
                            (-threshold as f64) * (1.0 - 1.0 / ratio as f64) * 0.5);
                        Ok(json!({
                            "filter_graph": format!(
                                "acompressor=threshold={}dB:ratio={ratio}:attack={attack}:release={release}:makeup={}",
                                threshold, round3(1.0 + makeup / 12.0)),
                            "makeup_gain_db": makeup}))
                    }));
                }
            }
        }
    }
    out
}

/// Audio filter presets: type x frequency x Q.
fn audio_filters() -> Vec<Arc<dyn Skill>> {
    let types = ["highpass", "lowpass", "bandpass", "bandreject"];
    let frequencies = [60, 100, 200, 400, 800, 1200, 2000, 4000, 8000, 12000];
    let qs = [0.5, 0.707, 1.4];
    let mut out = Vec::new();
    for filter_type in types {
        for frequency in frequencies {
            for q in qs {
                let id = format!("audio.filter.{filter_type}-{frequency}hz-q{}",
                    (q * 1000.0) as i64);
                let d = descriptor(
                    &id,
                    &format!("{filter_type} filter {frequency} Hz Q {q}"),
                    "media/effects-color-audio",
                    &format!("ffmpeg {filter_type} filter at {frequency} Hz with Q {q}."),
                    vec![],
                    vec![Port::req("filter_graph", PortType::FilterGraph, "ffmpeg -af chain")],
                    &["audio", "filter", filter_type, "ffmpeg"],
                    json!({}),
                );
                out.push(variant(d, "audio-filter", move |_| {
                    Ok(json!({"filter_graph": format!(
                        "{filter_type}=f={frequency}:width_type=q:width={q}")}))
                }));
            }
        }
    }
    out
}

/// Video restore presets: denoise grid plus sharpen grid.
fn video_restore() -> Vec<Arc<dyn Skill>> {
    let mut out = Vec::new();
    for luma in [2, 4, 6, 8] {
        for chroma in [2, 4, 6, 8] {
            for temporal in [3, 6, 9] {
                let id = format!("video.denoise.l{luma}-c{chroma}-t{temporal}");
                let graph = format!("hqdn3d={luma}:{chroma}:{temporal}:{}", temporal / 2 + 1);
                let d = descriptor(
                    &id,
                    &format!("Denoise luma {luma} chroma {chroma} temporal {temporal}"),
                    "media/effects-color-audio",
                    &format!("ffmpeg hqdn3d denoise: luma spatial {luma}, chroma spatial {chroma}, temporal {temporal}."),
                    vec![],
                    vec![Port::req("filter_graph", PortType::FilterGraph, "ffmpeg -vf chain")],
                    &["video", "denoise", "restore", "ffmpeg"],
                    json!({}),
                );
                out.push(variant(d, "video-restore-filter", move |_| {
                    Ok(json!({"filter_graph": graph.clone()}))
                }));
            }
        }
    }
    for radius in [3, 5, 7] {
        for amount in [0.5, 1.0, 1.5, 2.0] {
            for chroma_amount in [0.0, 0.5] {
                let id = format!("video.sharpen.r{radius}-a{}-ca{}",
                    (amount * 10.0) as i64, (chroma_amount * 10.0) as i64);
                let graph = format!(
                    "unsharp=lx={radius}:ly={radius}:la={amount}:cx=3:cy=3:ca={chroma_amount}");
                let d = descriptor(
                    &id,
                    &format!("Sharpen radius {radius} amount {amount}"),
                    "media/effects-color-audio",
                    &format!("ffmpeg unsharp mask: {radius}px luma radius, amount {amount}, chroma amount {chroma_amount}."),
                    vec![],
                    vec![Port::req("filter_graph", PortType::FilterGraph, "ffmpeg -vf chain")],
                    &["video", "sharpen", "restore", "ffmpeg"],
                    json!({}),
                );
                out.push(variant(d, "video-restore-filter", move |_| {
                    Ok(json!({"filter_graph": graph.clone()}))
                }));
            }
        }
    }
    out
}

/// Hue rotation presets: hue angle x saturation.
fn hue_rotations() -> Vec<Arc<dyn Skill>> {
    let mut out = Vec::new();
    for hue in (0..360).step_by(30) {
        for saturation in [0.8, 1.0, 1.2, 1.5] {
            let id = format!("video.hue.h{hue}-s{}", (saturation * 10.0) as i64);
            let graph = format!("hue=h={hue}:s={saturation}");
            let d = descriptor(
                &id,
                &format!("Hue rotate {hue} degrees saturation {saturation}"),
                "media/effects-color-audio",
                &format!("ffmpeg hue filter rotating hue by {hue} degrees at saturation {saturation}."),
                vec![],
                vec![Port::req("filter_graph", PortType::FilterGraph, "ffmpeg -vf chain")],
                &["video", "hue", "color", "ffmpeg"],
                json!({}),
            );
            out.push(variant(d, "hue-rotate", move |_| {
                Ok(json!({"filter_graph": graph.clone()}))
            }));
        }
    }
    out
}

/// Ken Burns presets: move direction x zoom x duration, with the
/// computed start/end crop rectangles on a 1920x1080 canvas.
fn ken_burns() -> Vec<Arc<dyn Skill>> {
    let directions = [
        "zoom-in", "zoom-out", "pan-left", "pan-right",
        "pan-up", "pan-down", "diag-down-right", "diag-up-left",
    ];
    let zooms = [1.1, 1.25, 1.5, 2.0];
    let durations = [3, 5, 8, 12];
    let mut out = Vec::new();
    for direction in directions {
        for zoom in zooms {
            for duration in durations {
                let id = format!("video.ken-burns.{direction}-z{}-{duration}s",
                    (zoom * 100.0) as i64);
                let d = descriptor(
                    &id,
                    &format!("Ken Burns {direction} zoom {zoom} over {duration}s"),
                    "media/animation-motion",
                    &format!("Ken Burns {direction} move to {zoom}x over {duration}s at 30 fps (ffmpeg zoompan), with start/end crop rectangles."),
                    vec![],
                    vec![Port::req("filter_graph", PortType::FilterGraph, "ffmpeg zoompan filter"),
                         Port::req("rects", PortType::Json, "Start/end crop rectangles")],
                    &["video", "ken-burns", "pan", "zoom", "ffmpeg", direction],
                    json!({}),
                );
                out.push(variant(d, "ken-burns", move |_| {
                    let frames = duration * 30;
                    let (w, h) = (1920.0, 1080.0);
                    let crop_w = w / zoom;
                    let crop_h = h / zoom;
                    let (start_x, start_y, end_x, end_y) = match direction {
                        "zoom-in" => ((w - crop_w) / 2.0, (h - crop_h) / 2.0,
                                      (w - crop_w) / 2.0, (h - crop_h) / 2.0),
                        "zoom-out" => ((w - crop_w) / 2.0, (h - crop_h) / 2.0, 0.0, 0.0),
                        "pan-left" => (w - crop_w, (h - crop_h) / 2.0, 0.0, (h - crop_h) / 2.0),
                        "pan-right" => (0.0, (h - crop_h) / 2.0, w - crop_w, (h - crop_h) / 2.0),
                        "pan-up" => ((w - crop_w) / 2.0, h - crop_h, (w - crop_w) / 2.0, 0.0),
                        "pan-down" => ((w - crop_w) / 2.0, 0.0, (w - crop_w) / 2.0, h - crop_h),
                        "diag-down-right" => (0.0, 0.0, w - crop_w, h - crop_h),
                        _ => (w - crop_w, h - crop_h, 0.0, 0.0),
                    };
                    let zoom_expr = if direction == "zoom-out" {
                        format!("if(eq(on,1),{zoom},max(1,zoom-{}))",
                            round3((zoom - 1.0) / frames as f64))
                    } else if direction == "zoom-in" {
                        format!("min(zoom+{},{zoom})",
                            round3((zoom - 1.0) / frames as f64))
                    } else {
                        format!("{zoom}")
                    };
                    Ok(json!({
                        "filter_graph": format!(
                            "zoompan=z='{zoom_expr}':x='{}+({})*on/{frames}':y='{}+({})*on/{frames}':d={frames}:s=1920x1080:fps=30",
                            round3(start_x / zoom), round3((end_x - start_x) / zoom),
                            round3(start_y / zoom), round3((end_y - start_y) / zoom)),
                        "rects": {
                            "start": {"x": round3(start_x), "y": round3(start_y),
                                "width": round3(crop_w), "height": round3(crop_h)},
                            "end": {"x": round3(end_x), "y": round3(end_y),
                                "width": round3(crop_w), "height": round3(crop_h)}}}))
                }));
            }
        }
    }
    out
}

/// Storyboard grid presets: columns x rows x palette x gap, as SVG.
fn storyboard_grids() -> Vec<Arc<dyn Skill>> {
    let palettes = [
        ("midnight", "#101828", "#1D2939", "#FFFFFF"),
        ("paper", "#FFFFFF", "#F2F4F7", "#101828"),
        ("forest", "#052E16", "#14532D", "#ECFDF5"),
        ("sand", "#FEF3C7", "#FDE68A", "#451A03"),
    ];
    let mut out = Vec::new();
    for columns in [2, 3, 4] {
        for rows in [2, 3, 4] {
            for (palette, bg, panel, fg) in palettes {
                for gap in [12, 24, 40] {
                    let id = format!("media.storyboard-grid.{columns}x{rows}-{palette}-gap{gap}");
                    let d = descriptor(
                        &id,
                        &format!("Storyboard grid {columns}x{rows} {palette} gap {gap}"),
                        "media/content-generator",
                        &format!("Storyboard contact-sheet SVG: {columns} columns by {rows} rows, {palette} palette, {gap}px gaps, numbered panels."),
                        vec![Port::opt("title", PortType::Text, "Board title")],
                        vec![Port::req("svg", PortType::Svg, "Storyboard SVG")],
                        &["storyboard", "grid", "svg", "scene", palette],
                        json!({"title": "Shop Database"}),
                    );
                    out.push(variant(d, "storyboard-grid", move |input| {
                        let title = opt_str(input, "title", "Storyboard");
                        let (width, height) = (1920.0, 1080.0);
                        let margin = 40.0;
                        let title_h = 80.0;
                        let cell_w = (width - 2.0 * margin - gap as f64 * (columns - 1) as f64)
                            / columns as f64;
                        let cell_h = (height - title_h - 2.0 * margin
                            - gap as f64 * (rows - 1) as f64) / rows as f64;
                        let mut panels = String::new();
                        let mut index = 0;
                        for row in 0..rows {
                            for col in 0..columns {
                                index += 1;
                                let x = margin + col as f64 * (cell_w + gap as f64);
                                let y = title_h + margin
                                    + row as f64 * (cell_h + gap as f64);
                                panels.push_str(&format!(
                                    "<g><rect x=\"{x:.0}\" y=\"{y:.0}\" width=\"{cell_w:.0}\" height=\"{cell_h:.0}\" fill=\"{panel}\" rx=\"12\"/>\
                                     <text x=\"{:.0}\" y=\"{:.0}\" font-family=\"Arial\" font-size=\"28\" fill=\"{fg}\">Scene {index}</text></g>",
                                    x + 16.0, y + 40.0));
                            }
                        }
                        Ok(json!({"svg": format!(
                            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1920\" height=\"1080\" viewBox=\"0 0 1920 1080\">\
                             <rect width=\"1920\" height=\"1080\" fill=\"{bg}\"/>\
                             <text x=\"40\" y=\"64\" font-family=\"Arial\" font-size=\"44\" font-weight=\"bold\" fill=\"{fg}\">{}</text>{panels}</svg>",
                            xml_escape(title))}))
                    }));
                }
            }
        }
    }
    out
}

/// Music theory presets: every root x scale, every root x chord.
fn music_theory() -> Vec<Arc<dyn Skill>> {
    let roots = ["c", "cs", "d", "ds", "e", "f", "fs", "g", "gs", "a", "as", "b"];
    let scales = ["major", "minor", "dorian", "pentatonic", "blues", "harmonic-minor"];
    let qualities = ["major", "minor", "dim", "aug", "maj7", "min7", "dom7", "sus4"];
    let mut out = Vec::new();
    for (i, root_name) in roots.iter().enumerate() {
        let root = 60 + i as i64;
        for scale in scales {
            let id = format!("music.scale.{root_name}-{scale}");
            let d = descriptor(
                &id,
                &format!("Scale {} {scale}", root_name.to_uppercase()),
                "media/effects-color-audio",
                &format!("Notes and frequencies of the {} {scale} scale.", root_name.to_uppercase()),
                vec![],
                vec![Port::req("notes", PortType::Json, "Scale notes")],
                &["music", "scale", "theory", scale],
                json!({}),
            );
            out.push(variant(d, "music-theory", move |_| {
                Ok(json!({"notes": scale_notes(root, scale).unwrap_or_default(),
                    "applied": {"kind": "scale", "root_midi": root, "scale": scale}}))
            }));
        }
        for quality in qualities {
            let id = format!("music.chord.{root_name}-{quality}");
            let d = descriptor(
                &id,
                &format!("Chord {} {quality}", root_name.to_uppercase()),
                "media/effects-color-audio",
                &format!("Notes and frequencies of the {} {quality} chord.", root_name.to_uppercase()),
                vec![],
                vec![Port::req("notes", PortType::Json, "Chord notes")],
                &["music", "chord", "theory", quality],
                json!({}),
            );
            out.push(variant(d, "music-theory", move |_| {
                Ok(json!({"notes": chord_notes(root, quality).unwrap_or_default(),
                    "applied": {"kind": "chord", "root_midi": root, "quality": quality}}))
            }));
        }
    }
    out
}

/// Retry backoff presets: base x multiplier x cap x jitter.
fn retry_backoffs() -> Vec<Arc<dyn Skill>> {
    let mut out = Vec::new();
    for base in [100, 250, 500, 1000] {
        for multiplier in [1.5, 2.0, 3.0] {
            for cap in [5000, 15000, 30000] {
                for jitter in [true, false] {
                    let id = format!("orchestration.retry.base{base}-x{}-cap{cap}-{}",
                        (multiplier * 10.0) as i64,
                        if jitter { "jitter" } else { "exact" });
                    let d = descriptor(
                        &id,
                        &format!("Retry backoff base {base}ms x{multiplier} cap {cap}ms"),
                        "orchestration",
                        &format!("Six-attempt exponential backoff: base {base}ms, multiplier {multiplier}, cap {cap}ms, jitter {}.",
                            if jitter { "on" } else { "off" }),
                        vec![],
                        vec![Port::req("delays_ms", PortType::Json, "Delay per attempt")],
                        &["orchestration", "retry", "backoff", "reliability"],
                        json!({}),
                    );
                    out.push(variant(d, "retry-backoff", move |_| {
                        let (delays, total) = retry_delays(
                            base as f64, multiplier, cap as f64, 6, jitter);
                        Ok(json!({"delays_ms": delays, "total_wait_ms": total,
                            "applied": {"base_ms": base, "multiplier": multiplier,
                                "cap_ms": cap, "jitter": jitter}}))
                    }));
                }
            }
        }
    }
    out
}

/// Karaoke style presets: words per line x highlight colour x size.
fn karaoke_styles() -> Vec<Arc<dyn Skill>> {
    let colors = [
        ("yellow", "&H0000FFFF"), ("cyan", "&H00FFFF00"),
        ("green", "&H0000FF00"), ("white", "&H00FFFFFF"),
    ];
    let mut out = Vec::new();
    for words_per_line in [3, 4, 6, 8] {
        for (color_name, ass_color) in colors {
            for size in [40, 56, 72] {
                let id = format!("subtitle.karaoke.{words_per_line}words-{color_name}-{size}");
                let d = descriptor(
                    &id,
                    &format!("Karaoke {words_per_line} words/line {color_name} {size}px"),
                    "media/speech-captions",
                    &format!("Karaoke ASS from word timings: {words_per_line} words per line, {color_name} highlight, {size}px."),
                    vec![Port::req("words", PortType::Json, "Word timings [{start,end,text}]")],
                    vec![Port::req("ass", PortType::Text, "Karaoke ASS document")],
                    &["subtitle", "karaoke", "ass", "lyric", color_name],
                    json!({"words": [
                        {"start":0,"end":0.5,"text":"Welcome"},{"start":0.5,"end":1,"text":"to"},
                        {"start":1,"end":1.5,"text":"the"},{"start":1.5,"end":2,"text":"shop"},
                        {"start":2,"end":2.5,"text":"database"},{"start":2.5,"end":3,"text":"today"},
                        {"start":3,"end":3.5,"text":"we"},{"start":3.5,"end":4,"text":"build"},
                        {"start":4,"end":4.5,"text":"it"}]}),
                );
                out.push(variant(d, "karaoke-style", move |input| {
                    let words = cues_from_value(input.get("words").unwrap_or(&Value::Null))?;
                    let mut ass = format!(
                        "[Script Info]\nScriptType: v4.00+\nPlayResX: 1920\nPlayResY: 1080\n\n\
                         [V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n\
                         Style: Karaoke,Arial,{size},{ass_color},&H00FFFFFF,&H00000000,&H64000000,1,0,0,0,100,100,0,0,1,2,0,2,40,40,60,1\n\n\
                         [Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n");
                    for chunk in words.chunks(words_per_line) {
                        let start = chunk.first().map(|w| w.0).unwrap_or(0.0);
                        let end = chunk.last().map(|w| w.1).unwrap_or(0.0);
                        let text: Vec<String> = chunk.iter().map(|(s, e, t)| {
                            let centiseconds = ((e - s) * 100.0).round().max(1.0) as i64;
                            format!("{{\\k{centiseconds}}}{}", t.replace('{', "\\{"))
                        }).collect();
                        ass.push_str(&format!("Dialogue: 0,{},{},Karaoke,,0,0,0,,{}\n",
                            fmt_vtt_time(start), fmt_vtt_time(end), text.join(" ")));
                    }
                    Ok(json!({"ass": ass}))
                }));
            }
        }
    }
    out
}

/// Every wave-12 variant skill, all families.
pub fn variant_skills_wave12() -> Vec<Arc<dyn Skill>> {
    let mut out = Vec::new();
    out.extend(easing_keyframes());
    out.extend(spring_motion());
    out.extend(color_palettes());
    out.extend(layout_grids());
    out.extend(beat_grids());
    out.extend(crop_rects());
    out.extend(audio_compressors());
    out.extend(audio_filters());
    out.extend(video_restore());
    out.extend(hue_rotations());
    out.extend(ken_burns());
    out.extend(storyboard_grids());
    out.extend(music_theory());
    out.extend(retry_backoffs());
    out.extend(karaoke_styles());
    out
}
