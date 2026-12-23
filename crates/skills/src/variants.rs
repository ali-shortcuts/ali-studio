//! Templated variant skills: parameter grids where every cell is a
//! real, executable native skill (a caption style, an ffmpeg filter
//! preset, a loudness target, ...), not a renamed copy. Each
//! variant's primary artifact - ASS style line, filter graph, SVG,
//! adjusted cues - encodes every grid axis, and the test suite
//! executes *every* variant and proves all outputs in a family are
//! distinct. Only those executed variants are counted as tested;
//! the count report breaks them out per family so the number can
//! never hide behind a single inflated total.

use crate::native::{cues_from_value, cues_to_value, descriptor, opt_str, round3, xml_escape};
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

fn sample_cues() -> Value {
    json!([
        {"start": 0, "end": 1.2, "text": "Welcome"},
        {"start": 1.3, "end": 3.0,
         "text": "Today we build a small shop database together step by step and check every total"}
    ])
}

/// Caption ASS styles: font x alignment (all 9 ASS positions) x
/// size x colour palette. Output is the exact ASS Style line plus a
/// ready dialogue line for the input text.
fn caption_styles() -> Vec<Arc<dyn Skill>> {
    let fonts = ["Arial", "Verdana", "Tahoma", "Georgia", "Impact", "Courier New"];
    // ASS alignment: 1-3 bottom row, 4-6 middle, 7-9 top (left/center/right).
    let positions = [
        (1, "bottom-left"), (2, "bottom-center"), (3, "bottom-right"),
        (4, "middle-left"), (5, "middle-center"), (6, "middle-right"),
        (7, "top-left"), (8, "top-center"), (9, "top-right"),
    ];
    let sizes = [32, 40, 48, 56, 64];
    // (name, primary ASS colour &HAABBGGRR, outline colour)
    let palettes = [
        ("white-on-black", "&H00FFFFFF", "&H00000000"),
        ("yellow-on-black", "&H0000FFFF", "&H00000000"),
        ("cyan-on-black", "&H00FFFF00", "&H00000000"),
        ("green-on-black", "&H0000FF00", "&H00000000"),
        ("orange-on-black", "&H000080FF", "&H00000000"),
        ("pink-on-black", "&H00FF80FF", "&H00000000"),
        ("black-on-white", "&H00000000", "&H00FFFFFF"),
        ("white-on-blue", "&H00FFFFFF", "&H00FF0000"),
    ];
    let mut out = Vec::new();
    for font in fonts {
        for (alignment, position) in positions {
            for size in sizes {
                for (palette, primary, outline) in palettes {
                    let font_id = font.to_lowercase().replace(' ', "-");
                    let id = format!("caption.style.{font_id}-{position}-{size}-{palette}");
                    let style = format!(
                        "Default,{font},{size},{primary},&H000000FF,{outline},&H64000000,\
                         0,0,0,0,100,100,0,0,1,2,0,{alignment},40,40,40,1"
                    );
                    let d = descriptor(
                        &id,
                        &format!("Caption style {font} {position} {size} {palette}"),
                        "media/speech-captions",
                        &format!(
                            "ASS caption style: {font} {size}px, {position} (alignment {alignment}), \
                             {palette} palette. Emits the Style line and a styled dialogue line."
                        ),
                        vec![Port::opt("text", PortType::Text, "Caption text for the dialogue line")],
                        vec![
                            Port::req("ass_style", PortType::Text, "ASS Style line body"),
                            Port::req("dialogue", PortType::Text, "ASS Dialogue line"),
                        ],
                        &["caption", "subtitle", "ass", "style", position, palette],
                        json!({"text": "Welcome to the channel"}),
                    );
                    out.push(variant(d, "caption-style", move |input| {
                        let text = opt_str(input, "text", "Caption text");
                        Ok(json!({
                            "ass_style": style.clone(),
                            "dialogue": format!(
                                "Dialogue: 0,0:00:00.00,0:00:02.00,Default,,0,0,0,,{}",
                                text.replace('{', "\\{")
                            ),
                        }))
                    }));
                }
            }
        }
    }
    out
}

/// Video export presets: resolution x fps x pixel format x colour
/// tweak, as one ffmpeg filter chain.
fn video_presets() -> Vec<Arc<dyn Skill>> {
    let resolutions = [
        ("426x240", 426, 240), ("640x360", 640, 360), ("854x480", 854, 480),
        ("1280x720", 1280, 720), ("1920x1080", 1920, 1080), ("2560x1440", 2560, 1440),
        ("1080x1920", 1080, 1920), ("1080x1080", 1080, 1080),
    ];
    let fps_list = [24, 25, 30, 50, 60];
    let formats = ["yuv420p", "yuv422p", "yuv444p", "nv12"];
    // (name, eq filter fragment)
    let tweaks = [
        ("neutral", "eq=brightness=0:contrast=1:saturation=1"),
        ("vivid", "eq=brightness=0.02:contrast=1.08:saturation=1.25"),
        ("soft", "eq=brightness=0.03:contrast=0.95:saturation=0.9"),
        ("warm", "eq=brightness=0.01:contrast=1.03:saturation=1.1:gamma_r=1.05:gamma_b=0.95"),
        ("cool", "eq=brightness=0.01:contrast=1.03:saturation=1.05:gamma_r=0.95:gamma_b=1.05"),
        ("mono", "hue=s=0,eq=contrast=1.1"),
    ];
    let mut out = Vec::new();
    for (res_name, w, h) in resolutions {
        for fps in fps_list {
            for format in formats {
                for (tweak, eq) in tweaks {
                    let id = format!("video.preset.{res_name}-{fps}fps-{format}-{tweak}");
                    let graph = format!(
                        "scale={w}:{h}:force_original_aspect_ratio=decrease,\
                         pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,setsar=1,fps={fps},{eq},format={format}"
                    );
                    let d = descriptor(
                        &id,
                        &format!("Video preset {res_name} {fps}fps {format} {tweak}"),
                        "media/core-engine",
                        &format!(
                            "ffmpeg filter chain exporting {res_name} at {fps} fps, {format} \
                             pixel format, {tweak} colour tweak (letterboxed, square pixels)."
                        ),
                        vec![],
                        vec![Port::req("filter_graph", PortType::FilterGraph, "ffmpeg -vf chain")],
                        &["video", "preset", "export", "ffmpeg", tweak],
                        json!({}),
                    );
                    out.push(variant(d, "video-preset", move |_| {
                        Ok(json!({"filter_graph": graph.clone()}))
                    }));
                }
            }
        }
    }
    out
}

/// Subtitle timing profiles: max CPS x min duration x max duration
/// x min gap. Executes the real reflow over the input cues.
fn subtitle_timing() -> Vec<Arc<dyn Skill>> {
    let cps_list = [12, 14, 16, 18, 20, 22, 25, 28];
    let min_durs = [0.8, 1.0, 1.2, 1.5, 2.0];
    let max_durs = [4.0, 5.0, 6.0, 7.0, 8.0];
    let gaps = [0.04, 0.08, 0.12, 0.2];
    let mut out = Vec::new();
    for cps in cps_list {
        for min_dur in min_durs {
            for max_dur in max_durs {
                for gap in gaps {
                    let id = format!(
                        "subtitle.timing.cps{cps}-min{}-max{}-gap{}",
                        (min_dur * 10.0) as i64,
                        max_dur as i64,
                        (gap * 100.0) as i64
                    );
                    let d = descriptor(
                        &id,
                        &format!("Subtitle timing CPS {cps} min {min_dur}s max {max_dur}s gap {gap}s"),
                        "media/speech-captions",
                        &format!(
                            "Reflow cue timing to at most {cps} characters per second, \
                             {min_dur}s minimum and {max_dur}s maximum cue duration, \
                             {gap}s minimum gap between cues."
                        ),
                        vec![Port::req("cues", PortType::Cues, "Cues to reflow")],
                        vec![
                            Port::req("cues", PortType::Cues, "Reflowed cues"),
                            Port::req("applied", PortType::Json, "Applied timing profile"),
                        ],
                        &["subtitle", "caption", "timing", "cps"],
                        json!({"cues": sample_cues()}),
                    );
                    out.push(variant(d, "subtitle-timing", move |input| {
                        let cues = cues_from_value(input.get("cues").unwrap_or(&Value::Null))?;
                        let mut adjusted: Vec<(f64, f64, String)> = Vec::new();
                        let mut cursor = 0.0f64;
                        for (start, _end, text) in cues {
                            let start = start.max(cursor);
                            let needed = text.chars().count() as f64 / cps as f64;
                            let duration = needed.clamp(min_dur, max_dur);
                            let end = start + duration;
                            cursor = end + gap;
                            adjusted.push((start, end, text));
                        }
                        Ok(json!({
                            "cues": cues_to_value(&adjusted),
                            "applied": {"max_cps": cps, "min_duration_s": min_dur,
                                        "max_duration_s": max_dur, "min_gap_s": gap},
                        }))
                    }));
                }
            }
        }
    }
    out
}

/// Single-band audio EQ: centre frequency x gain x bandwidth, as an
/// ffmpeg `equalizer` filter.
fn audio_eq() -> Vec<Arc<dyn Skill>> {
    let freqs = [60, 100, 200, 400, 800, 1000, 2000, 3000, 4000, 6000, 8000, 12000];
    let gains: Vec<i64> = (-12..=12).step_by(2).collect();
    let widths = [0.5, 1.0, 1.5, 2.0];
    let mut out = Vec::new();
    for freq in freqs {
        for gain in &gains {
            for width in widths {
                let gain = *gain;
                let sign = if gain < 0 { "cut" } else if gain > 0 { "boost" } else { "flat" };
                let id = format!(
                    "audio.eq.{freq}hz-{sign}{}-w{}",
                    gain.abs(),
                    (width * 10.0) as i64
                );
                let graph =
                    format!("equalizer=f={freq}:width_type=o:width={width}:g={gain}");
                let d = descriptor(
                    &id,
                    &format!("Audio EQ {freq} Hz {gain:+} dB width {width}"),
                    "media/effects-color-audio",
                    &format!(
                        "Single-band peaking EQ at {freq} Hz, {gain:+} dB, {width} octave \
                         bandwidth (ffmpeg equalizer filter)."
                    ),
                    vec![],
                    vec![Port::req("filter_graph", PortType::FilterGraph, "ffmpeg -af chain")],
                    &["audio", "eq", "equalizer", "ffmpeg"],
                    json!({}),
                );
                out.push(variant(d, "audio-eq", move |_| {
                    Ok(json!({"filter_graph": graph.clone()}))
                }));
            }
        }
    }
    out
}

/// Frame fit: crop-to-aspect at 9 anchor positions, and
/// pad-to-aspect at 9 positions x 6 pad colours.
fn frame_fit() -> Vec<Arc<dyn Skill>> {
    let aspects = [
        ("16-9", 16, 9), ("9-16", 9, 16), ("1-1", 1, 1), ("4-3", 4, 3),
        ("3-4", 3, 4), ("21-9", 21, 9), ("4-5", 4, 5), ("2-1", 2, 1),
    ];
    // (name, x fraction expression, y fraction expression)
    let anchors = [
        ("top-left", "0", "0"), ("top-center", "(iw-ow)/2", "0"),
        ("top-right", "iw-ow", "0"), ("middle-left", "0", "(ih-oh)/2"),
        ("center", "(iw-ow)/2", "(ih-oh)/2"), ("middle-right", "iw-ow", "(ih-oh)/2"),
        ("bottom-left", "0", "ih-oh"), ("bottom-center", "(iw-ow)/2", "ih-oh"),
        ("bottom-right", "iw-ow", "ih-oh"),
    ];
    let pad_colors = ["black", "white", "0x101828", "0x1D2939", "0x344054", "0xF2F4F7"];
    // Pad anchors are the mirror image of crop anchors: pad places
    // the smaller input inside the output box.
    let pad_anchors = [
        ("top-left", "0", "0"), ("top-center", "(ow-iw)/2", "0"),
        ("top-right", "ow-iw", "0"), ("middle-left", "0", "(oh-ih)/2"),
        ("center", "(ow-iw)/2", "(oh-ih)/2"), ("middle-right", "ow-iw", "(oh-ih)/2"),
        ("bottom-left", "0", "oh-ih"), ("bottom-center", "(ow-iw)/2", "oh-ih"),
        ("bottom-right", "ow-iw", "oh-ih"),
    ];
    let mut out = Vec::new();
    for (aspect, aw, ah) in aspects {
        // Even target box with the requested aspect, 1080 tall.
        let target_w = ((1080 * aw / ah) / 2) * 2;
        for (anchor, x, y) in anchors {
            let id = format!("video.crop.{aspect}-{anchor}");
            // Largest aw:ah rectangle inside the input, anchored.
            let graph = format!(
                "crop='min(iw,ih*{aw}/{ah})':'min(ih,iw*{ah}/{aw})':'{x}':'{y}',setsar=1"
            );
            let d = descriptor(
                &id,
                &format!("Crop to {aspect} anchored {anchor}"),
                "media/core-engine",
                &format!("Crop video to a {aspect} aspect ratio anchored at {anchor} (ffmpeg crop filter)."),
                vec![],
                vec![Port::req("filter_graph", PortType::FilterGraph, "ffmpeg -vf chain")],
                &["video", "crop", "aspect", "ffmpeg", anchor],
                json!({}),
            );
            out.push(variant(d, "frame-fit-crop", move |_| {
                Ok(json!({"filter_graph": graph.clone()}))
            }));
        }
        for (anchor, x, y) in pad_anchors {
            for color in pad_colors {
                let color_id = color.trim_start_matches("0x").to_lowercase();
                let id = format!("video.pad.{aspect}-{anchor}-{color_id}");
                let graph = format!(
                    "scale={target_w}:1080:force_original_aspect_ratio=decrease,                     pad={target_w}:1080:'{x}':'{y}':color={color},setsar=1"
                );
                let d = descriptor(
                    &id,
                    &format!("Pad to {aspect} anchored {anchor} on {color}"),
                    "media/core-engine",
                    &format!(
                        "Letterbox/pillarbox video to {aspect} anchored at {anchor} \
                         with {color} bars (ffmpeg scale+pad filters)."
                    ),
                    vec![],
                    vec![Port::req("filter_graph", PortType::FilterGraph, "ffmpeg -vf chain")],
                    &["video", "pad", "aspect", "ffmpeg", anchor],
                    json!({}),
                );
                out.push(variant(d, "frame-fit-pad", move |_| {
                    Ok(json!({"filter_graph": graph.clone()}))
                }));
            }
        }
    }
    out
}

/// Title cards: layout x palette x headline size x alignment, as a
/// generated SVG with the input title.
fn title_cards() -> Vec<Arc<dyn Skill>> {
    // (name, text x fraction, text y fraction, accent bar?)
    let layouts = [
        ("centered", 0.5, 0.5, false),
        ("lower-third", 0.5, 0.78, true),
        ("upper-third", 0.5, 0.24, true),
        ("left-block", 0.08, 0.5, true),
        ("right-block", 0.92, 0.5, true),
        ("bottom-band", 0.5, 0.88, true),
    ];
    // (name, background, foreground, accent)
    let palettes = [
        ("midnight", "#101828", "#FFFFFF", "#FDB022"),
        ("paper", "#FFFFFF", "#101828", "#175CD3"),
        ("forest", "#052E16", "#ECFDF5", "#34D399"),
        ("sunset", "#431407", "#FFF7ED", "#FB923C"),
        ("royal", "#1E1B4B", "#EEF2FF", "#818CF8"),
        ("rose", "#4C0519", "#FFF1F2", "#FB7185"),
        ("slate", "#1D2939", "#F9FAFB", "#98A2B3"),
        ("sand", "#FEF3C7", "#451A03", "#D97706"),
    ];
    let sizes = [48, 64, 80, 96, 112];
    let aligns = [("left", "start"), ("center", "middle"), ("right", "end")];
    let mut out = Vec::new();
    for (layout, x_frac, y_frac, bar) in layouts {
        for (palette, bg, fg, accent) in palettes {
            for size in sizes {
                for (align, anchor) in aligns {
                    let id = format!("media.title-card.{layout}-{palette}-{size}-{align}");
                    let d = descriptor(
                        &id,
                        &format!("Title card {layout} {palette} {size}px {align}"),
                        "media/content-generator",
                        &format!(
                            "Generate a 1920x1080 title-card SVG: {layout} layout, {palette} \
                             palette, {size}px headline, {align} aligned."
                        ),
                        vec![Port::opt("title", PortType::Text, "Headline text")],
                        vec![Port::req("svg", PortType::Svg, "Title-card SVG")],
                        &["title", "card", "svg", "thumbnail", palette, layout],
                        json!({"title": "Build a Shop Database"}),
                    );
                    out.push(variant(d, "title-card", move |input| {
                        let title = opt_str(input, "title", "Title");
                        let x = (1920.0 * x_frac) as i64;
                        let y = (1080.0 * y_frac) as i64;
                        let bar_svg = if bar {
                            format!(
                                "<rect x=\"0\" y=\"{}\" width=\"1920\" height=\"14\" fill=\"{accent}\"/>",
                                y + size / 2 + 24
                            )
                        } else {
                            String::new()
                        };
                        Ok(json!({"svg": format!(
                            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1920\" height=\"1080\" viewBox=\"0 0 1920 1080\">\
                             <rect width=\"1920\" height=\"1080\" fill=\"{bg}\"/>{bar_svg}\
                             <text x=\"{x}\" y=\"{y}\" font-family=\"Arial, sans-serif\" font-size=\"{size}\" \
                             font-weight=\"bold\" fill=\"{fg}\" text-anchor=\"{anchor}\">{}</text></svg>",
                            xml_escape(title)
                        )}))
                    }));
                }
            }
        }
    }
    out
}

/// Colour grade presets: brightness x contrast x saturation x gamma
/// as an ffmpeg `eq` filter (all inside eq's valid ranges).
fn color_grades() -> Vec<Arc<dyn Skill>> {
    let brightness = [-0.1, -0.05, 0.0, 0.05, 0.1];
    let contrast = [0.9, 0.95, 1.0, 1.05, 1.1];
    let saturation = [0.8, 0.9, 1.0, 1.15, 1.3];
    let gamma = [0.9, 1.0, 1.1];
    let mut out = Vec::new();
    for b in brightness {
        for c in contrast {
            for s in saturation {
                for g in gamma {
                    let id = format!(
                        "video.grade.b{}-c{}-s{}-g{}",
                        ((b + 0.1) * 100.0) as i64,
                        (c * 100.0) as i64,
                        (s * 100.0) as i64,
                        (g * 100.0) as i64
                    );
                    let graph = format!(
                        "eq=brightness={b}:contrast={c}:saturation={s}:gamma={g}"
                    );
                    let d = descriptor(
                        &id,
                        &format!("Colour grade b{b} c{c} s{s} g{g}"),
                        "media/effects-color-audio",
                        &format!(
                            "ffmpeg eq colour grade: brightness {b}, contrast {c}, \
                             saturation {s}, gamma {g}."
                        ),
                        vec![],
                        vec![Port::req("filter_graph", PortType::FilterGraph, "ffmpeg -vf chain")],
                        &["video", "grade", "color", "eq", "ffmpeg"],
                        json!({}),
                    );
                    out.push(variant(d, "color-grade", move |_| {
                        Ok(json!({"filter_graph": graph.clone()}))
                    }));
                }
            }
        }
    }
    out
}

/// Watermark/logo overlay: 9 positions x opacity x scale, as an
/// ffmpeg overlay filter_complex fragment.
fn watermark_overlays() -> Vec<Arc<dyn Skill>> {
    let positions = [
        ("top-left", "24", "24"), ("top-center", "(W-w)/2", "24"),
        ("top-right", "W-w-24", "24"), ("middle-left", "24", "(H-h)/2"),
        ("center", "(W-w)/2", "(H-h)/2"), ("middle-right", "W-w-24", "(H-h)/2"),
        ("bottom-left", "24", "H-h-24"), ("bottom-center", "(W-w)/2", "H-h-24"),
        ("bottom-right", "W-w-24", "H-h-24"),
    ];
    let opacities = [0.3, 0.5, 0.7, 0.85, 1.0];
    let scales = [0.08, 0.12, 0.16, 0.2, 0.28];
    let mut out = Vec::new();
    for (position, x, y) in positions {
        for opacity in opacities {
            for scale in scales {
                let id = format!(
                    "video.watermark.{position}-o{}-s{}",
                    (opacity * 100.0) as i64,
                    (scale * 100.0) as i64
                );
                let graph = format!(
                    "[1:v]scale=iw*{scale}:-1,format=rgba,colorchannelmixer=aa={opacity}[wm];\
                     [0:v][wm]overlay={x}:{y}"
                );
                let d = descriptor(
                    &id,
                    &format!("Watermark {position} opacity {opacity} scale {scale}"),
                    "media/effects-color-audio",
                    &format!(
                        "Overlay a logo/watermark at {position}, {opacity} opacity, \
                         scaled to {scale} of its width (ffmpeg overlay filter_complex; \
                         input 0 is video, input 1 is the logo)."
                    ),
                    vec![],
                    vec![Port::req("filter_graph", PortType::FilterGraph, "filter_complex fragment")],
                    &["video", "watermark", "logo", "overlay", "ffmpeg", position],
                    json!({}),
                );
                out.push(variant(d, "watermark-overlay", move |_| {
                    Ok(json!({"filter_graph": graph.clone()}))
                }));
            }
        }
    }
    out
}

/// Loudness normalization targets: integrated LUFS x true peak x
/// loudness range, as an ffmpeg `loudnorm` filter (single-pass
/// form; two-pass measurement stays with the media engine).
fn loudnorm_targets() -> Vec<Arc<dyn Skill>> {
    let integrated: Vec<i64> = (-23..=-15).collect();
    let true_peaks: [f64; 5] = [-3.0, -2.0, -1.5, -1.0, -0.5];
    let ranges = [5, 7, 9, 11, 13];
    let mut out = Vec::new();
    for i in &integrated {
        for tp in true_peaks {
            for lra in ranges {
                let i = *i;
                let id = format!(
                    "audio.loudnorm.i{}-tp{}-lra{lra}",
                    i.abs(),
                    (tp.abs() * 10.0) as i64
                );
                let graph = format!("loudnorm=I={i}:TP={tp}:LRA={lra}");
                let d = descriptor(
                    &id,
                    &format!("Loudnorm {i} LUFS TP {tp} LRA {lra}"),
                    "media/effects-color-audio",
                    &format!(
                        "Normalize loudness to {i} LUFS integrated, {tp} dBTP true peak, \
                         {lra} LU loudness range (ffmpeg loudnorm filter)."
                    ),
                    vec![],
                    vec![Port::req("filter_graph", PortType::FilterGraph, "ffmpeg -af chain")],
                    &["audio", "loudness", "loudnorm", "ffmpeg"],
                    json!({}),
                );
                out.push(variant(d, "loudnorm-target", move |_| {
                    Ok(json!({"filter_graph": graph.clone()}))
                }));
            }
        }
    }
    out
}

/// xfade transitions: every common ffmpeg xfade type x duration.
fn xfade_transitions() -> Vec<Arc<dyn Skill>> {
    let transitions = [
        "fade", "fadeblack", "fadewhite", "dissolve", "wipeleft", "wiperight",
        "wipeup", "wipedown", "slideleft", "slideright", "slideup", "slidedown",
        "circleopen", "circleclose", "rectcrop", "distance", "radial",
        "smoothleft", "smoothright", "pixelize",
    ];
    let durations = [0.25, 0.5, 0.75, 1.0, 1.5, 2.0];
    let mut out = Vec::new();
    for transition in transitions {
        for duration in durations {
            let id = format!(
                "video.transition.{transition}-{}ms",
                (duration * 1000.0) as i64
            );
            let d = descriptor(
                &id,
                &format!("Transition {transition} {duration}s"),
                "media/editing-pipeline",
                &format!(
                    "Join two clips with the ffmpeg xfade '{transition}' transition over \
                     {duration}s; offset comes from the first clip's duration input."
                ),
                vec![Port::opt("offset_s", PortType::Number, "Transition start offset seconds (default 4.5)")],
                vec![Port::req("filter_graph", PortType::FilterGraph, "filter_complex fragment")],
                &["video", "transition", "xfade", "editing", "ffmpeg", transition],
                json!({"offset_s": 4.5}),
            );
            out.push(variant(d, "xfade-transition", move |input| {
                let offset = input
                    .get("offset_s")
                    .and_then(Value::as_f64)
                    .unwrap_or(4.5);
                Ok(json!({"filter_graph": format!(
                    "[0:v][1:v]xfade=transition={transition}:duration={duration}:offset={}[vout]",
                    round3(offset)
                )}))
            }));
        }
    }
    out
}

/// Burned-in text (drawtext): 9 positions x font size x box opacity.
fn drawtext_overlays() -> Vec<Arc<dyn Skill>> {
    let positions = [
        ("top-left", "24", "24"), ("top-center", "(w-text_w)/2", "24"),
        ("top-right", "w-text_w-24", "24"), ("middle-left", "24", "(h-text_h)/2"),
        ("center", "(w-text_w)/2", "(h-text_h)/2"),
        ("middle-right", "w-text_w-24", "(h-text_h)/2"),
        ("bottom-left", "24", "h-text_h-24"),
        ("bottom-center", "(w-text_w)/2", "h-text_h-24"),
        ("bottom-right", "w-text_w-24", "h-text_h-24"),
    ];
    let sizes = [24, 32, 40, 48, 64, 80];
    let box_opacities = [0.0, 0.3, 0.5, 0.7, 0.9];
    let mut out = Vec::new();
    for (position, x, y) in positions {
        for size in sizes {
            for opacity in box_opacities {
                let id = format!(
                    "video.drawtext.{position}-{size}-box{}",
                    (opacity * 100.0) as i64
                );
                let d = descriptor(
                    &id,
                    &format!("Draw text {position} {size}px box {opacity}"),
                    "media/effects-color-audio",
                    &format!(
                        "Burn text into video at {position}, {size}px, background box \
                         opacity {opacity} (ffmpeg drawtext filter)."
                    ),
                    vec![Port::opt("text", PortType::Text, "Text to draw")],
                    vec![Port::req("filter_graph", PortType::FilterGraph, "ffmpeg -vf chain")],
                    &["video", "drawtext", "overlay", "ffmpeg", position],
                    json!({"text": "Shop Database"}),
                );
                out.push(variant(d, "drawtext-overlay", move |input| {
                    let text = opt_str(input, "text", "Text")
                        .replace('\\', "\\\\")
                        .replace(':', "\\:")
                        .replace('\'', "\\'");
                    let box_part = if opacity > 0.0 {
                        format!(":box=1:boxcolor=black@{opacity}:boxborderw=12")
                    } else {
                        String::new()
                    };
                    Ok(json!({"filter_graph": format!(
                        "drawtext=text='{text}':fontsize={size}:fontcolor=white:x={x}:y={y}{box_part}"
                    )}))
                }));
            }
        }
    }
    out
}

/// Speed changes: factor x pitch mode (atempo chain preserving
/// pitch, or asetrate shifting pitch), with matching setpts video.
fn speed_changes() -> Vec<Arc<dyn Skill>> {
    let factors = [
        0.25, 0.33, 0.5, 0.6, 0.67, 0.75, 0.8, 0.9, 1.1, 1.25, 1.33, 1.5, 1.75,
        2.0, 2.5, 3.0, 4.0, 5.0, 6.0, 8.0, 10.0, 12.0, 16.0, 20.0, 30.0,
    ];
    let modes = ["preserve-pitch", "shift-pitch"];
    let mut out = Vec::new();
    for factor in factors {
        for mode in modes {
            let id = format!(
                "media.speed.{}x-{mode}",
                format!("{factor}").replace('.', "-")
            );
            let d = descriptor(
                &id,
                &format!("Speed {factor}x {mode}"),
                "media/editing-pipeline",
                &format!(
                    "Change playback speed to {factor}x with {mode} audio \
                     (setpts video plus atempo/asetrate audio filters)."
                ),
                vec![],
                vec![
                    Port::req("video_filter", PortType::FilterGraph, "setpts video filter"),
                    Port::req("audio_filter", PortType::FilterGraph, "Audio tempo filter"),
                ],
                &["video", "audio", "speed", "retime", "ffmpeg"],
                json!({}),
            );
            out.push(variant(d, "speed-change", move |_| {
                let audio = if mode == "preserve-pitch" {
                    let mut f = factor;
                    let mut stages = Vec::new();
                    while f > 2.0 {
                        stages.push("atempo=2.0".to_string());
                        f /= 2.0;
                    }
                    while f < 0.5 {
                        stages.push("atempo=0.5".to_string());
                        f /= 0.5;
                    }
                    stages.push(format!("atempo={}", round3(f)));
                    stages.join(",")
                } else {
                    format!("asetrate=48000*{factor},aresample=48000")
                };
                Ok(json!({
                    "video_filter": format!("setpts={}*PTS", round3(1.0 / factor)),
                    "audio_filter": audio,
                }))
            }));
        }
    }
    out
}

/// Every templated variant skill, all families.
pub fn variant_skills() -> Vec<Arc<dyn Skill>> {
    let mut out = Vec::new();
    out.extend(caption_styles());
    out.extend(video_presets());
    out.extend(subtitle_timing());
    out.extend(audio_eq());
    out.extend(frame_fit());
    out.extend(title_cards());
    out.extend(color_grades());
    out.extend(watermark_overlays());
    out.extend(loudnorm_targets());
    out.extend(xfade_transitions());
    out.extend(drawtext_overlays());
    out.extend(speed_changes());
    out
}
