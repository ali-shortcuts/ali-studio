//! Wave 13 skills depth: more engine-driven seeds converted to
//! native, plus new hand-written native families (text / code /
//! data / math / finance / geo / media transforms).
//!
//! Conversion target: `media/animation-motion`, the largest
//! remaining engine-driven family after wave 12 (42 of 155 media
//! seeds). The 20 converted here are the authoring/generation
//! tools whose deliverable is an artifact this crate can really
//! produce standalone: Lottie JSON, standalone HTML/CSS/JS,
//! SVG/SMIL, generated GSAP/Anime.js/Three.js/Manim code, chart /
//! route / comic / weather-card SVG, stick-figure and frame
//! keyframes, stop-motion timing manifests. Rendering those
//! artifacts to video, and the external-editor / renderer tools
//! (Blender VSE, Krita, OpenToonz, Remotion, Rive, ...), stay
//! engine-driven and are labelled as such in every descriptor.
//! Four `media/media-management` seeds whose work is a pure
//! function over caller data are converted too.
//!
//! Clean-room note: artifact formats (Lottie JSON shape, SVG,
//! SMIL, HTML/CSS) are public specifications; generated library
//! code (GSAP, Anime.js, Three.js, Manim) is text emitted from
//! our own templates - no library code is bundled or copied, and
//! descriptors say the library is supplied by the caller.

use crate::native::{
    base64_decode, base64_encode, cues_from_value, descriptor, opt_f64, opt_str, req_arr,
    req_f64, req_str, round3, xml_escape,
};
use crate::{ClosureSkill, Port, PortType, Skill, SkillDescriptor, SkillError};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

fn skill(
    d: SkillDescriptor,
    f: impl Fn(&Value) -> Result<Value, SkillError> + Send + Sync + 'static,
) -> Arc<dyn Skill> {
    Arc::new(ClosureSkill::new(d, f))
}

/// Descriptor for a converted seed: same id, `args` in, `result`
/// out, native and tested (same shape as wave 12 conversions).
fn converted(
    id: &str,
    name: &str,
    category: &str,
    description: &str,
    tags: &[&str],
    example_args: Value,
) -> SkillDescriptor {
    let mut all_tags: Vec<&str> = tags.to_vec();
    all_tags.push("converted-native");
    descriptor(
        id,
        name,
        category,
        description,
        vec![Port::req("args", PortType::Json, "Arguments object (documented in the description)")],
        vec![Port::req("result", PortType::Json, "Native result object")],
        &all_tags,
        json!({"args": example_args}),
    )
}

fn args<'a>(input: &'a Value) -> Result<&'a Map<String, Value>, SkillError> {
    input
        .get("args")
        .and_then(Value::as_object)
        .ok_or_else(|| SkillError::invalid_input("missing object input 'args'"))
}

fn a_str<'a>(a: &'a Map<String, Value>, field: &str, default: &'a str) -> &'a str {
    a.get(field).and_then(Value::as_str).unwrap_or(default)
}
fn a_f64(a: &Map<String, Value>, field: &str, default: f64) -> f64 {
    a.get(field).and_then(Value::as_f64).unwrap_or(default)
}
fn a_arr<'a>(a: &'a Map<String, Value>, field: &str) -> Option<&'a Vec<Value>> {
    a.get(field).and_then(Value::as_array)
}

pub(crate) const PALETTE: &[&str] = &[
    "#2563eb", "#dc2626", "#059669", "#d97706", "#7c3aed", "#0891b2", "#db2777", "#65a30d",
];

pub(crate) fn valid_color(s: &str, fallback: &str) -> String {
    let ok = s.len() == 7
        && s.starts_with('#')
        && s[1..].chars().all(|c| c.is_ascii_hexdigit());
    if ok { s.to_string() } else { fallback.to_string() }
}

/// Scene/element list from args.scenes|elements|points, else a
/// three-scene default built from args.title. Each item is
/// normalized to {text, duration_s, color}.
fn scenes(a: &Map<String, Value>) -> Vec<(String, f64, String)> {
    for field in ["scenes", "elements", "points", "steps"] {
        if let Some(items) = a_arr(a, field) {
            if !items.is_empty() {
                return items
                    .iter()
                    .enumerate()
                    .map(|(i, item)| {
                        let text = item
                            .as_str()
                            .map(|s| s.to_string())
                            .or_else(|| {
                                item.get("text")
                                    .or_else(|| item.get("label"))
                                    .or_else(|| item.get("title"))
                                    .and_then(Value::as_str)
                                    .map(|s| s.to_string())
                            })
                            .unwrap_or_else(|| format!("Scene {}", i + 1));
                        let duration = item
                            .get("duration_s")
                            .and_then(Value::as_f64)
                            .unwrap_or(2.0)
                            .clamp(0.1, 600.0);
                        let color = valid_color(
                            item.get("color").and_then(Value::as_str).unwrap_or(""),
                            PALETTE[i % PALETTE.len()],
                        );
                        (text, duration, color)
                    })
                    .collect();
            }
        }
    }
    let title = a_str(a, "title", "Untitled");
    vec![
        (title.to_string(), 2.0, PALETTE[0].to_string()),
        ("Main point".to_string(), 3.0, PALETTE[2].to_string()),
        ("Closing".to_string(), 2.0, PALETTE[3].to_string()),
    ]
}

/// Ids converted from engine-driven seeds to native in wave 13.
/// `seed.rs` filters these (and the wave-12 list) out of the
/// engine seed list.
pub const CONVERTED_TO_NATIVE_WAVE13: &[&str] = &[
    // media/animation-motion authoring tools (20 of 42).
    "media.motion-skills",
    "media.frame-motion",
    "media.explainer-canvas",
    "media.html-anim",
    "media.lottie-author",
    "media.stickman",
    "media.hyperframes",
    "media.gsap-timeline",
    "media.vector-motion",
    "media.scene-3d",
    "media.threejs",
    "media.manim",
    "media.animejs",
    "media.dataviz",
    "media.map-route",
    "media.whiteboard",
    "media.stopmotion",
    "media.comic",
    "media.weather-cards",
    "media.draw-anim",
    // media/media-management pure functions (4).
    "media.media",
    "media.plugins",
    "media.smart-local",
    "media.family-archive",
];

/// Bar/line/pie SVG chart from (label, value) data. Shared by the
/// dataviz conversion and the chart-svg variant family.
pub(crate) fn chart_svg(
    chart: &str,
    title: &str,
    data: &[(String, f64)],
    colors: &[&str],
    width: u32,
    height: u32,
) -> String {
    let (w, h) = (width as f64, height as f64);
    let max = data.iter().map(|(_, v)| v.abs()).fold(0.0f64, f64::max).max(1.0);
    let mut svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}\" height=\"{height}\" \
         viewBox=\"0 0 {width} {height}\"><rect width=\"{width}\" height=\"{height}\" fill=\"#ffffff\"/>\
         <text x=\"{}\" y=\"28\" font-family=\"Arial\" font-size=\"20\" font-weight=\"bold\" \
         text-anchor=\"middle\" fill=\"#111827\">{}</text>",
        w / 2.0,
        xml_escape(title)
    );
    let (plot_x, plot_y, plot_w, plot_h) = (50.0, 45.0, w - 70.0, h - 95.0);
    match chart {
        "line" => {
            let step = if data.len() > 1 { plot_w / (data.len() - 1) as f64 } else { plot_w };
            let points: Vec<String> = data
                .iter()
                .enumerate()
                .map(|(i, (_, v))| {
                    format!("{:.1},{:.1}", plot_x + i as f64 * step,
                            plot_y + plot_h - (v.abs() / max) * plot_h)
                })
                .collect();
            svg.push_str(&format!(
                "<polyline fill=\"none\" stroke=\"{}\" stroke-width=\"3\" points=\"{}\"/>",
                colors[0],
                points.join(" ")
            ));
            for (i, (label, v)) in data.iter().enumerate() {
                let x = plot_x + i as f64 * step;
                let y = plot_y + plot_h - (v.abs() / max) * plot_h;
                svg.push_str(&format!(
                    "<circle cx=\"{x:.1}\" cy=\"{y:.1}\" r=\"4\" fill=\"{}\"/>\
                     <text x=\"{x:.1}\" y=\"{:.1}\" font-family=\"Arial\" font-size=\"11\" \
                     text-anchor=\"middle\" fill=\"#374151\">{} {}</text>",
                    colors[i % colors.len()],
                    h - 18.0,
                    xml_escape(label),
                    round3(*v)
                ));
            }
        }
        "pie" => {
            let total: f64 = data.iter().map(|(_, v)| v.abs()).sum::<f64>().max(1.0);
            let (cx, cy, r) = (w / 2.0 - 60.0, h / 2.0 + 15.0, (h / 2.0 - 55.0).max(30.0));
            let mut angle = -90.0f64;
            for (i, (label, v)) in data.iter().enumerate() {
                let sweep = v.abs() / total * 360.0;
                let (a0, a1) = (angle.to_radians(), (angle + sweep).to_radians());
                let large = if sweep > 180.0 { 1 } else { 0 };
                svg.push_str(&format!(
                    "<path d=\"M {cx:.1} {cy:.1} L {:.1} {:.1} A {r:.1} {r:.1} 0 {large} 1 {:.1} {:.1} Z\" \
                     fill=\"{}\"/>",
                    cx + r * a0.cos(), cy + r * a0.sin(),
                    cx + r * a1.cos(), cy + r * a1.sin(),
                    colors[i % colors.len()]
                ));
                svg.push_str(&format!(
                    "<rect x=\"{:.1}\" y=\"{:.1}\" width=\"12\" height=\"12\" fill=\"{}\"/>\
                     <text x=\"{:.1}\" y=\"{:.1}\" font-family=\"Arial\" font-size=\"12\" \
                     fill=\"#374151\">{} ({:.1}%)</text>",
                    w - 150.0, 60.0 + i as f64 * 22.0, colors[i % colors.len()],
                    w - 132.0, 71.0 + i as f64 * 22.0,
                    xml_escape(label), v.abs() / total * 100.0
                ));
                angle += sweep;
            }
        }
        _ => {
            // bar (default)
            let slot = plot_w / data.len().max(1) as f64;
            for (i, (label, v)) in data.iter().enumerate() {
                let bar_h = (v.abs() / max) * plot_h;
                let x = plot_x + i as f64 * slot + slot * 0.15;
                svg.push_str(&format!(
                    "<rect x=\"{x:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{bar_h:.1}\" fill=\"{}\"/>\
                     <text x=\"{:.1}\" y=\"{:.1}\" font-family=\"Arial\" font-size=\"11\" \
                     text-anchor=\"middle\" fill=\"#374151\">{} {}</text>",
                    plot_y + plot_h - bar_h,
                    slot * 0.7,
                    colors[i % colors.len()],
                    x + slot * 0.35,
                    h - 18.0,
                    xml_escape(label),
                    round3(*v)
                ));
            }
        }
    }
    svg.push_str("</svg>");
    svg
}

fn data_pairs(a: &Map<String, Value>) -> Result<Vec<(String, f64)>, SkillError> {
    let items = a_arr(a, "data")
        .ok_or_else(|| SkillError::invalid_input("args.data must be [{label, value}]"))?;
    if items.is_empty() {
        return Err(SkillError::invalid_input("args.data must not be empty"));
    }
    Ok(items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            (
                item.get("label").and_then(Value::as_str)
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| format!("Item {}", i + 1)),
                item.get("value").and_then(Value::as_f64).unwrap_or(0.0),
            )
        })
        .collect())
}

pub fn converted_skills_wave13() -> Vec<Arc<dyn Skill>> {
    let mut v: Vec<Arc<dyn Skill>> = Vec::new();
    let anim = "media/animation-motion";
    let mgmt = "media/media-management";
    let note = "Rendering to video stays engine-driven.";

    v.push(skill(
        converted("media.motion-skills", "Motion preset keyframes", anim,
            "Native: sample a named motion preset (args.preset fade|slide-up|slide-left|zoom|spin|pulse|bounce) into timed keyframes at args.fps over args.duration_s.",
            &["media", "motion", "preset", "keyframes"],
            json!({"preset": "slide-up", "duration_s": 0.8, "fps": 24})),
        |input| {
            let a = args(input)?;
            let preset = a_str(a, "preset", "fade").to_string();
            let duration = a_f64(a, "duration_s", 0.8).clamp(0.05, 30.0);
            let fps = a_f64(a, "fps", 24.0).clamp(1.0, 120.0);
            let steps = ((duration * fps).round() as usize).max(1);
            let mut keyframes = Vec::new();
            for i in 0..=steps {
                let t = i as f64 / steps as f64;
                let ease = 1.0 - (1.0 - t).powi(3);
                let (mut x, mut y, mut scale, mut rotation, mut opacity) =
                    (0.0, 0.0, 1.0, 0.0, 1.0);
                match preset.as_str() {
                    "fade" => opacity = ease,
                    "slide-up" => { y = 60.0 * (1.0 - ease); opacity = ease; }
                    "slide-left" => { x = 60.0 * (1.0 - ease); opacity = ease; }
                    "zoom" => { scale = 0.6 + 0.4 * ease; opacity = ease; }
                    "spin" => rotation = 360.0 * ease,
                    "pulse" => scale = 1.0 + 0.15 * (t * std::f64::consts::PI * 2.0).sin(),
                    "bounce" => y = -50.0 * (t * std::f64::consts::PI).sin().abs()
                        * (1.0 - t * 0.5),
                    other => return Err(SkillError::invalid_input(format!(
                        "unknown preset '{other}' (fade|slide-up|slide-left|zoom|spin|pulse|bounce)"))),
                }
                keyframes.push(json!({"time_s": round3(t * duration), "x": round3(x),
                    "y": round3(y), "scale": round3(scale), "rotation_deg": round3(rotation),
                    "opacity": round3(opacity)}));
            }
            Ok(json!({"result": {"preset": preset, "duration_s": duration, "fps": fps,
                "keyframes": keyframes}}))
        },
    ));

    v.push(skill(
        converted("media.frame-motion", "Frame motion interpolation", anim,
            "Native: interpolate a transform from args.from to args.to ({x,y,scale,rotation_deg,opacity}) over args.frames frames with ease-in-out, one transform per frame.",
            &["media", "motion", "frames", "interpolate"],
            json!({"from": {"x": 0, "y": 40, "scale": 0.8, "opacity": 0},
                   "to": {"x": 120, "y": 0, "scale": 1.0, "opacity": 1}, "frames": 12})),
        |input| {
            let a = args(input)?;
            let frames = a_f64(a, "frames", 24.0).clamp(2.0, 10000.0) as usize;
            let get = |side: &str, field: &str, default: f64| {
                a.get(side).and_then(|o| o.get(field)).and_then(Value::as_f64).unwrap_or(default)
            };
            let fields = [("x", 0.0), ("y", 0.0), ("scale", 1.0),
                          ("rotation_deg", 0.0), ("opacity", 1.0)];
            let mut out = Vec::new();
            for i in 0..frames {
                let t = i as f64 / (frames - 1) as f64;
                let e = t * t * (3.0 - 2.0 * t);
                let mut frame = json!({"frame": i, "t": round3(t)});
                for (field, default) in fields {
                    let (from, to) = (get("from", field, default), get("to", field, default));
                    frame[field] = json!(round3(from + (to - from) * e));
                }
                out.push(frame);
            }
            Ok(json!({"result": {"frame_count": frames, "frames": out}}))
        },
    ));

    v.push(skill(
        converted("media.explainer-canvas", "Explainer canvas HTML", anim,
            &format!("Native: build a standalone HTML canvas explainer from args.scenes [{{text,duration_s,color}}] (or args.title) that plays scenes in sequence. {note}"),
            &["media", "explainer", "canvas", "html"],
            json!({"title": "How a shop database works",
                   "scenes": [{"text": "Plan the tables", "duration_s": 2},
                              {"text": "Enter products", "duration_s": 2},
                              {"text": "Record sales", "duration_s": 2}]})),
        |input| {
            let a = args(input)?;
            let scenes = scenes(a);
            let width = a_f64(a, "width", 1280.0).clamp(320.0, 3840.0) as u32;
            let height = a_f64(a, "height", 720.0).clamp(240.0, 2160.0) as u32;
            let total: f64 = scenes.iter().map(|s| s.1).sum();
            let js_scenes = serde_json::to_string(&scenes.iter().map(|(text, dur, color)| {
                json!({"text": text, "duration_s": dur, "color": color})
            }).collect::<Vec<_>>()).unwrap();
            let html = format!(
                "<!DOCTYPE html><html><head><meta charset=\"utf-8\">\
                 <title>{}</title></head><body style=\"margin:0;background:#111827\">\
                 <canvas id=\"c\" width=\"{width}\" height=\"{height}\"></canvas><script>\
                 const scenes={js_scenes};const ctx=document.getElementById('c').getContext('2d');\
                 let start=performance.now();function draw(now){{\
                 let t=(now-start)/1000,acc=0,scene=scenes[scenes.length-1];\
                 for(const s of scenes){{if(t<acc+s.duration_s){{scene=s;break;}}acc+=s.duration_s;}}\
                 ctx.fillStyle='#111827';ctx.fillRect(0,0,{width},{height});\
                 ctx.fillStyle=scene.color;ctx.fillRect(0,{height}-12,{width},12);\
                 ctx.fillStyle='#ffffff';ctx.font='bold 54px Arial';ctx.textAlign='center';\
                 ctx.fillText(scene.text,{width}/2,{height}/2);\
                 if(t<{total})requestAnimationFrame(draw);}}requestAnimationFrame(draw);\
                 </script></body></html>",
                xml_escape(a_str(a, "title", "Explainer"))
            );
            Ok(json!({"result": {"html": html, "scene_count": scenes.len(),
                "total_duration_s": round3(total), "width": width, "height": height}}))
        },
    ));

    v.push(skill(
        converted("media.html-anim", "HTML animation title card", anim,
            &format!("Native: build a standalone HTML/CSS animated title card from args.title, args.subtitle, args.color and args.duration_s. {note}"),
            &["media", "html", "animation", "title"],
            json!({"title": "Shop Database", "subtitle": "Step by step",
                   "color": "#2563eb", "duration_s": 3})),
        |input| {
            let a = args(input)?;
            let title = a_str(a, "title", "Untitled");
            let subtitle = a_str(a, "subtitle", "");
            let color = valid_color(a_str(a, "color", ""), PALETTE[0]);
            let duration = a_f64(a, "duration_s", 3.0).clamp(0.5, 60.0);
            let html = format!(
                "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>{}</title><style>\
                 body{{margin:0;display:flex;align-items:center;justify-content:center;\
                 height:100vh;background:#0f172a;font-family:Arial,sans-serif}}\
                 .card{{text-align:center;animation:rise {duration}s ease-out both}}\
                 h1{{color:#ffffff;font-size:64px;margin:0}}\
                 .bar{{height:6px;background:{color};margin:18px auto;width:220px;\
                 animation:grow {duration}s ease-out both}}\
                 p{{color:#cbd5e1;font-size:26px;margin:0}}\
                 @keyframes rise{{from{{opacity:0;transform:translateY(40px)}}\
                 to{{opacity:1;transform:none}}}}\
                 @keyframes grow{{from{{width:0}}to{{width:220px}}}}\
                 </style></head><body><div class=\"card\"><h1>{}</h1>\
                 <div class=\"bar\"></div><p>{}</p></div></body></html>",
                xml_escape(title), xml_escape(title), xml_escape(subtitle)
            );
            Ok(json!({"result": {"html": html, "duration_s": duration}}))
        },
    ));

    v.push(skill(
        converted("media.lottie-author", "Author Lottie animation", anim,
            "Native: author a Lottie JSON animation (public format) with an animated shape and text layer from args.title, args.width/height/fps/duration_s/color. Playback/rendering stays with the caller's player or engine.",
            &["media", "lottie", "animation", "author"],
            json!({"title": "Welcome", "width": 640, "height": 360, "fps": 30,
                   "duration_s": 2, "color": "#2563eb"})),
        |input| {
            let a = args(input)?;
            let title = a_str(a, "title", "Welcome").to_string();
            let (width, height) = (a_f64(a, "width", 640.0).clamp(16.0, 4096.0),
                                   a_f64(a, "height", 360.0).clamp(16.0, 4096.0));
            let fps = a_f64(a, "fps", 30.0).clamp(1.0, 120.0);
            let frames = (a_f64(a, "duration_s", 2.0).clamp(0.1, 120.0) * fps).round();
            let color = valid_color(a_str(a, "color", ""), PALETTE[0]);
            let rgb: Vec<f64> = (0..3).map(|i| {
                u8::from_str_radix(&color[1 + i * 2..3 + i * 2], 16).unwrap_or(0) as f64 / 255.0
            }).collect();
            let key = |t: f64, s: Value| json!({"t": t, "s": s,
                "i": {"x": [0.42], "y": [1.0]}, "o": {"x": [0.58], "y": [0.0]}});
            let lottie = json!({
                "v": "5.7.4", "fr": fps, "ip": 0, "op": frames,
                "w": width, "h": height, "nm": title, "ddd": 0, "assets": [],
                "layers": [
                    {"ddd": 0, "ind": 1, "ty": 5, "nm": "title", "sr": 1,
                     "ks": {"o": {"a": 1, "k": [key(0.0, json!([0])), key(frames * 0.4, json!([100]))]},
                            "r": {"a": 0, "k": 0},
                            "p": {"a": 1, "k": [key(0.0, json!([width / 2.0, height / 2.0 + 40.0, 0])),
                                                key(frames * 0.4, json!([width / 2.0, height / 2.0, 0]))]},
                            "a": {"a": 0, "k": [0, 0, 0]}, "s": {"a": 0, "k": [100, 100, 100]}},
                     "ao": 0,
                     "t": {"d": {"k": [{"s": {"s": 48, "f": "Arial", "t": title,
                        "j": 2, "tr": 0, "lh": 56, "ls": 0, "fc": [1, 1, 1]}, "t": 0}]},
                        "p": {}, "m": {"g": 1, "a": {"a": 0, "k": [0, 0]}}},
                     "ip": 0, "op": frames, "st": 0, "bm": 0},
                    {"ddd": 0, "ind": 2, "ty": 4, "nm": "bar", "sr": 1,
                     "ks": {"o": {"a": 0, "k": 100}, "r": {"a": 0, "k": 0},
                            "p": {"a": 0, "k": [width / 2.0, height / 2.0 + 44.0, 0]},
                            "a": {"a": 0, "k": [0, 0, 0]},
                            "s": {"a": 1, "k": [key(0.0, json!([0, 100, 100])),
                                                key(frames * 0.6, json!([100, 100, 100]))]}},
                     "ao": 0,
                     "shapes": [{"ty": "gr", "nm": "bar-group", "it": [
                        {"ty": "rc", "d": 1, "s": {"a": 0, "k": [220, 8]},
                         "p": {"a": 0, "k": [0, 0]}, "r": {"a": 0, "k": 4}},
                        {"ty": "fl", "c": {"a": 0, "k": [rgb[0], rgb[1], rgb[2], 1]},
                         "o": {"a": 0, "k": 100}, "r": 1},
                        {"ty": "tr", "p": {"a": 0, "k": [0, 0]}, "a": {"a": 0, "k": [0, 0]},
                         "s": {"a": 0, "k": [100, 100]}, "r": {"a": 0, "k": 0},
                         "o": {"a": 0, "k": 100}}]}],
                     "ip": 0, "op": frames, "st": 0, "bm": 0}
                ]
            });
            Ok(json!({"result": {"lottie": lottie, "frame_count": frames, "fps": fps}}))
        },
    ));

    v.push(skill(
        converted("media.stickman", "Stick figure animation frames", anim,
            "Native: compute stick-figure joint coordinates and SVG frames for args.action walk|wave|jump over args.frames frames.",
            &["media", "stickman", "animation", "svg"],
            json!({"action": "walk", "frames": 8})),
        |input| {
            let a = args(input)?;
            let action = a_str(a, "action", "walk").to_string();
            if !["walk", "wave", "jump"].contains(&action.as_str()) {
                return Err(SkillError::invalid_input(
                    "action must be walk|wave|jump"));
            }
            let frames = a_f64(a, "frames", 8.0).clamp(2.0, 240.0) as usize;
            let mut out = Vec::new();
            for i in 0..frames {
                let phase = i as f64 / frames as f64 * std::f64::consts::TAU;
                let (hip_y, swing) = match action.as_str() {
                    "walk" => (110.0 + 3.0 * (phase * 2.0).sin().abs(), 28.0 * phase.sin()),
                    "jump" => (110.0 - 45.0 * phase.sin().max(0.0), 10.0 * phase.sin()),
                    _ => (110.0, 0.0), // wave
                };
                let shoulder = (100.0, hip_y - 45.0);
                let hand_r = if action == "wave" {
                    (100.0 + 38.0, shoulder.1 - 30.0 + 12.0 * phase.sin())
                } else {
                    (100.0 - swing, hip_y - 5.0)
                };
                let joints = json!({
                    "head": [100.0, round3(shoulder.1 - 22.0)],
                    "shoulder": [shoulder.0, round3(shoulder.1)],
                    "hip": [100.0, round3(hip_y)],
                    "hand_left": [round3(100.0 + swing), round3(hip_y - 5.0)],
                    "hand_right": [round3(hand_r.0), round3(hand_r.1)],
                    "foot_left": [round3(100.0 - swing), 165.0],
                    "foot_right": [round3(100.0 + swing), 165.0],
                });
                let line = |p: &Value, q: &Value| format!(
                    "<line x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\" stroke=\"#111827\" stroke-width=\"5\" stroke-linecap=\"round\"/>",
                    p[0], p[1], q[0], q[1]);
                let svg = format!(
                    "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"200\" height=\"200\" viewBox=\"0 0 200 200\">\
                     <circle cx=\"{}\" cy=\"{}\" r=\"16\" fill=\"none\" stroke=\"#111827\" stroke-width=\"5\"/>{}{}{}{}{}</svg>",
                    joints["head"][0], joints["head"][1],
                    line(&joints["shoulder"], &joints["hip"]),
                    line(&joints["shoulder"], &joints["hand_left"]),
                    line(&joints["shoulder"], &joints["hand_right"]),
                    line(&joints["hip"], &joints["foot_left"]),
                    line(&joints["hip"], &joints["foot_right"]));
                out.push(json!({"frame": i, "joints": joints, "svg": svg}));
            }
            Ok(json!({"result": {"action": action, "frame_count": frames, "frames": out}}))
        },
    ));

    v.push(skill(
        converted("media.hyperframes", "HTML scene composition", anim,
            &format!("Native: build a timed HTML scene composition (one absolutely positioned clip div per scene with data-start/data-duration) from args.scenes. {note}"),
            &["media", "html", "composition", "scenes"],
            json!({"scenes": [{"text": "Opening", "duration_s": 2},
                              {"text": "Main", "duration_s": 4},
                              {"text": "Closing", "duration_s": 2}]})),
        |input| {
            let a = args(input)?;
            let scenes = scenes(a);
            let mut start = 0.0;
            let mut clips = String::new();
            let mut timing = Vec::new();
            for (i, (text, duration, color)) in scenes.iter().enumerate() {
                clips.push_str(&format!(
                    "<div class=\"clip\" data-start=\"{}\" data-duration=\"{}\" \
                     style=\"position:absolute;inset:0;display:flex;align-items:center;\
                     justify-content:center;background:#0f172a;color:#ffffff;\
                     font:700 56px Arial;border-bottom:10px solid {color}\">{}</div>",
                    round3(start), round3(*duration), xml_escape(text)));
                timing.push(json!({"index": i, "text": text, "start_s": round3(start),
                    "duration_s": round3(*duration)}));
                start += duration;
            }
            let html = format!(
                "<!DOCTYPE html><html><head><meta charset=\"utf-8\"></head>\
                 <body style=\"margin:0\"><div id=\"composition\" \
                 data-width=\"1280\" data-height=\"720\" data-duration=\"{}\" \
                 style=\"position:relative;width:1280px;height:720px;overflow:hidden\">\
                 {clips}</div></body></html>", round3(start));
            Ok(json!({"result": {"html": html, "total_duration_s": round3(start),
                "clips": timing}}))
        },
    ));

    v.push(skill(
        converted("media.gsap-timeline", "GSAP timeline code", anim,
            "Native: generate GSAP timeline JavaScript from args.elements [{selector,text,duration_s,x,y,opacity}]. The GSAP library itself is supplied by the caller; no library code is bundled.",
            &["media", "gsap", "timeline", "code"],
            json!({"elements": [{"selector": "#title", "duration_s": 0.8, "y": 40, "opacity": 0},
                                {"selector": "#subtitle", "duration_s": 0.6, "y": 20, "opacity": 0}]})),
        |input| {
            let a = args(input)?;
            let elements = a_arr(a, "elements")
                .ok_or_else(|| SkillError::invalid_input("args.elements required"))?;
            if elements.is_empty() {
                return Err(SkillError::invalid_input("args.elements must not be empty"));
            }
            let mut code = String::from("const tl = gsap.timeline({defaults: {ease: \"power3.out\"}});\n");
            let mut total = 0.0;
            for el in elements {
                let selector = el.get("selector").and_then(Value::as_str).unwrap_or(".el");
                let duration = el.get("duration_s").and_then(Value::as_f64).unwrap_or(0.6);
                total += duration;
                code.push_str(&format!(
                    "tl.from({}, {{duration: {}, x: {}, y: {}, opacity: {}}});\n",
                    serde_json::to_string(selector).unwrap(), round3(duration),
                    round3(el.get("x").and_then(Value::as_f64).unwrap_or(0.0)),
                    round3(el.get("y").and_then(Value::as_f64).unwrap_or(0.0)),
                    round3(el.get("opacity").and_then(Value::as_f64).unwrap_or(0.0))));
            }
            Ok(json!({"result": {"code": code, "language": "javascript",
                "library": "gsap (caller-supplied)", "total_duration_s": round3(total)}}))
        },
    ));

    v.push(skill(
        converted("media.vector-motion", "Vector motion SVG", anim,
            &format!("Native: build an animated SVG (SMIL) from args.shapes [{{kind circle|rect, x,y,size,color,dx,dy,duration_s}}]. {note}"),
            &["media", "vector", "svg", "smil"],
            json!({"shapes": [{"kind": "circle", "x": 80, "y": 100, "size": 30,
                               "color": "#2563eb", "dx": 300, "dy": 0, "duration_s": 2},
                              {"kind": "rect", "x": 80, "y": 200, "size": 44,
                               "color": "#dc2626", "dx": 240, "dy": -40, "duration_s": 3}]})),
        |input| {
            let a = args(input)?;
            let shapes = a_arr(a, "shapes")
                .ok_or_else(|| SkillError::invalid_input("args.shapes required"))?;
            if shapes.is_empty() {
                return Err(SkillError::invalid_input("args.shapes must not be empty"));
            }
            let mut body = String::new();
            for (i, s) in shapes.iter().enumerate() {
                let kind = s.get("kind").and_then(Value::as_str).unwrap_or("circle");
                let (x, y, size) = (
                    s.get("x").and_then(Value::as_f64).unwrap_or(80.0),
                    s.get("y").and_then(Value::as_f64).unwrap_or(100.0),
                    s.get("size").and_then(Value::as_f64).unwrap_or(30.0).clamp(2.0, 400.0));
                let color = valid_color(s.get("color").and_then(Value::as_str).unwrap_or(""),
                    PALETTE[i % PALETTE.len()]);
                let (dx, dy, dur) = (
                    s.get("dx").and_then(Value::as_f64).unwrap_or(200.0),
                    s.get("dy").and_then(Value::as_f64).unwrap_or(0.0),
                    s.get("duration_s").and_then(Value::as_f64).unwrap_or(2.0).clamp(0.1, 60.0));
                let shape = if kind == "rect" {
                    format!("<rect x=\"{}\" y=\"{}\" width=\"{size}\" height=\"{size}\" rx=\"6\" fill=\"{color}\">",
                        x - size / 2.0, y - size / 2.0)
                } else {
                    format!("<circle cx=\"{x}\" cy=\"{y}\" r=\"{}\" fill=\"{color}\">", size / 2.0)
                };
                let close = if kind == "rect" { "</rect>" } else { "</circle>" };
                body.push_str(&format!(
                    "{shape}<animateTransform attributeName=\"transform\" type=\"translate\" \
                     from=\"0 0\" to=\"{dx} {dy}\" dur=\"{dur}s\" repeatCount=\"indefinite\" \
                     additive=\"sum\"/>{close}"));
            }
            let svg = format!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"640\" height=\"360\" \
                 viewBox=\"0 0 640 360\"><rect width=\"640\" height=\"360\" fill=\"#f8fafc\"/>{body}</svg>");
            Ok(json!({"result": {"svg": svg, "shape_count": shapes.len()}}))
        },
    ));

    v.push(skill(
        converted("media.scene-3d", "3D scene layout and preview", anim,
            "Native: lay out a simple 3D scene from args.objects [{kind box|sphere|cone, x,y,z,size,color}] and render an isometric SVG preview with painter ordering. Photoreal 3D rendering (Blender) stays engine-driven.",
            &["media", "3d", "scene", "preview"],
            json!({"objects": [{"kind": "box", "x": 0, "y": 0, "z": 0, "size": 2, "color": "#2563eb"},
                               {"kind": "sphere", "x": 3, "y": 0, "z": 1, "size": 1.2, "color": "#dc2626"},
                               {"kind": "cone", "x": -3, "y": 0, "z": 0, "size": 1.5, "color": "#059669"}]})),
        |input| {
            let a = args(input)?;
            let objects = a_arr(a, "objects")
                .ok_or_else(|| SkillError::invalid_input("args.objects required"))?;
            if objects.is_empty() {
                return Err(SkillError::invalid_input("args.objects must not be empty"));
            }
            // Isometric projection: screen x from (x-z), y from (x+z)/2 - height.
            let project = |x: f64, y: f64, z: f64| {
                (320.0 + (x - z) * 36.0, 250.0 + (x + z) * 18.0 - y * 36.0)
            };
            let mut sorted: Vec<&Value> = objects.iter().collect();
            sorted.sort_by(|p, q| {
                let depth = |o: &Value| o.get("x").and_then(Value::as_f64).unwrap_or(0.0)
                    + o.get("z").and_then(Value::as_f64).unwrap_or(0.0);
                depth(p).partial_cmp(&depth(q)).unwrap_or(std::cmp::Ordering::Equal)
            });
            let mut body = String::new();
            let mut placed = Vec::new();
            for (i, o) in sorted.iter().enumerate() {
                let kind = o.get("kind").and_then(Value::as_str).unwrap_or("box");
                let (x, y, z, size) = (
                    o.get("x").and_then(Value::as_f64).unwrap_or(0.0),
                    o.get("y").and_then(Value::as_f64).unwrap_or(0.0),
                    o.get("z").and_then(Value::as_f64).unwrap_or(0.0),
                    o.get("size").and_then(Value::as_f64).unwrap_or(1.0).clamp(0.1, 20.0));
                let color = valid_color(o.get("color").and_then(Value::as_str).unwrap_or(""),
                    PALETTE[i % PALETTE.len()]);
                let (sx, sy) = project(x, y, z);
                let r = size * 26.0;
                body.push_str(&match kind {
                    "sphere" => format!("<circle cx=\"{sx:.1}\" cy=\"{:.1}\" r=\"{r:.1}\" fill=\"{color}\"/>", sy - r),
                    "cone" => format!("<polygon points=\"{sx:.1},{:.1} {:.1},{sy:.1} {:.1},{sy:.1}\" fill=\"{color}\"/>",
                        sy - r * 2.0, sx - r, sx + r),
                    _ => format!("<rect x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{:.1}\" fill=\"{color}\"/>",
                        sx - r, sy - r * 2.0, r * 2.0, r * 2.0),
                });
                placed.push(json!({"kind": kind, "x": x, "y": y, "z": z, "size": size,
                    "screen_x": round3(sx), "screen_y": round3(sy)}));
            }
            let svg = format!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"640\" height=\"400\" \
                 viewBox=\"0 0 640 400\"><rect width=\"640\" height=\"400\" fill=\"#f1f5f9\"/>{body}</svg>");
            Ok(json!({"result": {"svg_preview": svg, "objects": placed,
                "projection": "isometric preview; photoreal rendering stays engine-driven (Blender)"}}))
        },
    ));

    v.push(skill(
        converted("media.threejs", "Three.js scene code", anim,
            "Native: generate Three.js scene JavaScript from args.objects [{kind box|sphere|cone, x,y,z,size,color}] and args.title. The Three.js library is supplied by the caller; no library code is bundled.",
            &["media", "threejs", "3d", "code"],
            json!({"title": "Product spin",
                   "objects": [{"kind": "box", "x": 0, "y": 0, "z": 0, "size": 1.6, "color": "#2563eb"},
                               {"kind": "sphere", "x": 2.4, "y": 0.4, "z": 0, "size": 0.8, "color": "#dc2626"}]})),
        |input| {
            let a = args(input)?;
            let objects = a_arr(a, "objects")
                .ok_or_else(|| SkillError::invalid_input("args.objects required"))?;
            if objects.is_empty() {
                return Err(SkillError::invalid_input("args.objects must not be empty"));
            }
            let mut code = format!(
                "// {} - generated scene; import three from your own bundle.\n\
                 import * as THREE from 'three';\n\
                 const scene = new THREE.Scene();\n\
                 const camera = new THREE.PerspectiveCamera(45, 16 / 9, 0.1, 100);\n\
                 camera.position.set(4, 3, 7); camera.lookAt(0, 0, 0);\n\
                 const renderer = new THREE.WebGLRenderer({{antialias: true}});\n\
                 renderer.setSize(1280, 720); document.body.appendChild(renderer.domElement);\n\
                 scene.add(new THREE.AmbientLight(0xffffff, 0.7));\n\
                 const sun = new THREE.DirectionalLight(0xffffff, 1.4);\n\
                 sun.position.set(5, 8, 4); scene.add(sun);\n",
                a_str(a, "title", "Scene").replace('\n', " "));
            for (i, o) in objects.iter().enumerate() {
                let kind = o.get("kind").and_then(Value::as_str).unwrap_or("box");
                let size = o.get("size").and_then(Value::as_f64).unwrap_or(1.0);
                let color = valid_color(o.get("color").and_then(Value::as_str).unwrap_or(""),
                    PALETTE[i % PALETTE.len()]);
                let geometry = match kind {
                    "sphere" => format!("new THREE.SphereGeometry({size}, 32, 24)"),
                    "cone" => format!("new THREE.ConeGeometry({size}, {}, 32)", size * 2.0),
                    _ => format!("new THREE.BoxGeometry({size}, {size}, {size})"),
                };
                code.push_str(&format!(
                    "const mesh{i} = new THREE.Mesh({geometry}, \
                     new THREE.MeshStandardMaterial({{color: 0x{}}}) );\n\
                     mesh{i}.position.set({}, {}, {}); scene.add(mesh{i});\n",
                    &color[1..],
                    o.get("x").and_then(Value::as_f64).unwrap_or(0.0),
                    o.get("y").and_then(Value::as_f64).unwrap_or(0.0),
                    o.get("z").and_then(Value::as_f64).unwrap_or(0.0)));
            }
            code.push_str(
                "const clock = new THREE.Clock();\n\
                 renderer.setAnimationLoop(() => { const t = clock.getElapsedTime();\n\
                 scene.rotation.y = t * 0.4; renderer.render(scene, camera); });\n");
            Ok(json!({"result": {"code": code, "language": "javascript",
                "library": "three (caller-supplied)", "object_count": objects.len()}}))
        },
    ));

    v.push(skill(
        converted("media.manim", "Manim scene code", anim,
            "Native: generate Manim (Python) scene code from args.title, args.equation and args.points. Manim itself is supplied by the caller; rendering stays with Manim/FFmpeg.",
            &["media", "manim", "math", "code"],
            json!({"title": "Pythagoras", "equation": "a^2 + b^2 = c^2",
                   "points": ["Draw the triangle", "Square each side", "Compare areas"]})),
        |input| {
            let a = args(input)?;
            let title = a_str(a, "title", "Scene");
            let equation = a_str(a, "equation", "");
            let scenes = scenes(a);
            let class_name: String = title.chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == ' ')
                .collect::<String>().split_whitespace()
                .map(|w| {
                    let mut chars = w.chars();
                    match chars.next() {
                        Some(first) => first.to_ascii_uppercase().to_string()
                            + &chars.as_str().to_lowercase(),
                        None => String::new(),
                    }
                }).collect();
            let class_name = if class_name.is_empty() { "GeneratedScene".into() } else { class_name };
            let mut code = format!(
                "# Generated Manim scene; manim is supplied by the caller.\n\
                 from manim import *\n\n\nclass {class_name}(Scene):\n    def construct(self):\n\
                 \x20       title = Text({}, font_size=44)\n\
                 \x20       self.play(Write(title))\n",
                serde_json::to_string(title).unwrap());
            if !equation.is_empty() {
                code.push_str(&format!(
                    "        equation = MathTex({})\n        equation.next_to(title, DOWN)\n\
                     \x20       self.play(Write(equation))\n",
                    serde_json::to_string(equation).unwrap()));
            }
            for (text, duration, _) in &scenes {
                if text == title { continue; }
                code.push_str(&format!(
                    "        line = Text({}, font_size=32)\n\
                     \x20       line.next_to(title, DOWN, buff=1.6)\n\
                     \x20       self.play(FadeIn(line), run_time={})\n\
                     \x20       self.wait(0.4)\n        self.play(FadeOut(line))\n",
                    serde_json::to_string(text).unwrap(), round3(*duration)));
            }
            Ok(json!({"result": {"code": code, "language": "python",
                "library": "manim (caller-supplied)", "class_name": class_name}}))
        },
    ));

    v.push(skill(
        converted("media.animejs", "Anime.js animation code", anim,
            "Native: generate Anime.js JavaScript from args.elements [{selector,duration_s,x,y,scale,opacity}]. The Anime.js library is supplied by the caller; no library code is bundled.",
            &["media", "animejs", "animation", "code"],
            json!({"elements": [{"selector": ".card", "duration_s": 0.9, "y": 30, "opacity": 0},
                                {"selector": ".badge", "duration_s": 0.6, "scale": 0.5, "opacity": 0}]})),
        |input| {
            let a = args(input)?;
            let elements = a_arr(a, "elements")
                .ok_or_else(|| SkillError::invalid_input("args.elements required"))?;
            if elements.is_empty() {
                return Err(SkillError::invalid_input("args.elements must not be empty"));
            }
            let mut code = String::from(
                "// Generated animation; anime.js is supplied by the caller.\n\
                 import anime from 'animejs';\n");
            let mut delay = 0.0f64;
            for el in elements {
                let duration = el.get("duration_s").and_then(Value::as_f64).unwrap_or(0.8);
                code.push_str(&format!(
                    "anime({{targets: {}, translateX: [{}, 0], translateY: [{}, 0], \
                     scale: [{}, 1], opacity: [{}, 1], duration: {}, delay: {}, \
                     easing: 'easeOutCubic'}});\n",
                    serde_json::to_string(
                        el.get("selector").and_then(Value::as_str).unwrap_or(".el")).unwrap(),
                    round3(el.get("x").and_then(Value::as_f64).unwrap_or(0.0)),
                    round3(el.get("y").and_then(Value::as_f64).unwrap_or(0.0)),
                    round3(el.get("scale").and_then(Value::as_f64).unwrap_or(1.0)),
                    round3(el.get("opacity").and_then(Value::as_f64).unwrap_or(0.0)),
                    (duration * 1000.0).round() as i64,
                    (delay * 1000.0).round() as i64));
                delay += duration * 0.6;
            }
            Ok(json!({"result": {"code": code, "language": "javascript",
                "library": "animejs (caller-supplied)"}}))
        },
    ));

    v.push(skill(
        converted("media.dataviz", "Data visualization SVG", anim,
            &format!("Native: build a bar/line/pie SVG chart from args.data [{{label,value}}], args.chart and args.title. {note}"),
            &["media", "dataviz", "chart", "svg"],
            json!({"title": "Monthly sales", "chart": "bar",
                   "data": [{"label": "Jan", "value": 12}, {"label": "Feb", "value": 19},
                            {"label": "Mar", "value": 15}, {"label": "Apr", "value": 24}]})),
        |input| {
            let a = args(input)?;
            let data = data_pairs(a)?;
            let chart = a_str(a, "chart", "bar");
            if !["bar", "line", "pie"].contains(&chart) {
                return Err(SkillError::invalid_input("chart must be bar|line|pie"));
            }
            let width = a_f64(a, "width", 800.0).clamp(320.0, 3840.0) as u32;
            let height = a_f64(a, "height", 500.0).clamp(240.0, 2160.0) as u32;
            let svg = chart_svg(chart, a_str(a, "title", "Chart"), &data, PALETTE, width, height);
            let total: f64 = data.iter().map(|(_, v)| v).sum();
            Ok(json!({"result": {"svg": svg, "chart": chart, "total": round3(total),
                "max": round3(data.iter().map(|(_, v)| *v).fold(f64::MIN, f64::max))}}))
        },
    ));

    v.push(skill(
        converted("media.map-route", "Map route SVG and distance", anim,
            "Native: project args.points [{name,lat,lon}] to an SVG route (equirectangular, no map tiles downloaded) with haversine segment and total distances.",
            &["media", "map", "route", "svg"],
            json!({"points": [{"name": "Kabul", "lat": 34.53, "lon": 69.17},
                              {"name": "Jalalabad", "lat": 34.43, "lon": 70.45},
                              {"name": "Peshawar", "lat": 34.01, "lon": 71.58}]})),
        |input| {
            let a = args(input)?;
            let points = a_arr(a, "points")
                .ok_or_else(|| SkillError::invalid_input("args.points required"))?;
            if points.len() < 2 {
                return Err(SkillError::invalid_input("args.points needs at least 2 points"));
            }
            let coords: Vec<(String, f64, f64)> = points.iter().enumerate().map(|(i, p)| {
                (p.get("name").and_then(Value::as_str).map(|s| s.to_string())
                    .unwrap_or_else(|| format!("Point {}", i + 1)),
                 p.get("lat").and_then(Value::as_f64).unwrap_or(0.0),
                 p.get("lon").and_then(Value::as_f64).unwrap_or(0.0))
            }).collect();
            for (_, lat, lon) in &coords {
                if !(-90.0..=90.0).contains(lat) || !(-180.0..=180.0).contains(lon) {
                    return Err(SkillError::invalid_input("lat/lon out of range"));
                }
            }
            let (min_lat, max_lat) = coords.iter().map(|c| c.1)
                .fold((f64::MAX, f64::MIN), |(lo, hi), v| (lo.min(v), hi.max(v)));
            let (min_lon, max_lon) = coords.iter().map(|c| c.2)
                .fold((f64::MAX, f64::MIN), |(lo, hi), v| (lo.min(v), hi.max(v)));
            let span_lat = (max_lat - min_lat).max(0.01);
            let span_lon = (max_lon - min_lon).max(0.01);
            let project = |lat: f64, lon: f64| (
                60.0 + (lon - min_lon) / span_lon * 680.0,
                440.0 - (lat - min_lat) / span_lat * 380.0);
            let mut body = String::new();
            let polyline: Vec<String> = coords.iter()
                .map(|(_, lat, lon)| { let (x, y) = project(*lat, *lon); format!("{x:.1},{y:.1}") })
                .collect();
            body.push_str(&format!(
                "<polyline fill=\"none\" stroke=\"#2563eb\" stroke-width=\"4\" points=\"{}\"/>",
                polyline.join(" ")));
            let mut segments = Vec::new();
            let mut total_km = 0.0;
            for pair in coords.windows(2) {
                let km = haversine_km(pair[0].1, pair[0].2, pair[1].1, pair[1].2);
                total_km += km;
                segments.push(json!({"from": pair[0].0, "to": pair[1].0,
                    "distance_km": round3(km)}));
            }
            for (name, lat, lon) in &coords {
                let (x, y) = project(*lat, *lon);
                body.push_str(&format!(
                    "<circle cx=\"{x:.1}\" cy=\"{y:.1}\" r=\"7\" fill=\"#dc2626\"/>\
                     <text x=\"{:.1}\" y=\"{:.1}\" font-family=\"Arial\" font-size=\"15\" \
                     fill=\"#111827\">{}</text>", x + 12.0, y - 10.0, xml_escape(name)));
            }
            let svg = format!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"800\" height=\"500\" \
                 viewBox=\"0 0 800 500\"><rect width=\"800\" height=\"500\" fill=\"#eef6ee\"/>{body}</svg>");
            Ok(json!({"result": {"svg": svg, "segments": segments,
                "total_distance_km": round3(total_km),
                "note": "drawn route only; no map tiles are downloaded"}}))
        },
    ));

    v.push(skill(
        converted("media.whiteboard", "Whiteboard sequence SVG", anim,
            &format!("Native: lay out args.steps as a whiteboard panel sequence SVG with draw order and per-step timing. {note}"),
            &["media", "whiteboard", "svg", "steps"],
            json!({"title": "How it works",
                   "steps": ["Collect the data", "Clean the table", "Build the report"]})),
        |input| {
            let a = args(input)?;
            let scenes = scenes(a);
            let cols = (scenes.len() as f64).sqrt().ceil() as usize;
            let rows = scenes.len().div_ceil(cols);
            let (pw, ph) = (360.0, 220.0);
            let width = cols as f64 * pw + 40.0;
            let height = rows as f64 * ph + 90.0;
            let mut body = format!(
                "<text x=\"{}\" y=\"42\" font-family=\"Arial\" font-size=\"28\" font-weight=\"bold\" \
                 text-anchor=\"middle\" fill=\"#111827\">{}</text>",
                width / 2.0, xml_escape(a_str(a, "title", "Whiteboard")));
            let mut timing = Vec::new();
            let mut start = 0.0;
            for (i, (text, duration, color)) in scenes.iter().enumerate() {
                let x = 20.0 + (i % cols) as f64 * pw;
                let y = 60.0 + (i / cols) as f64 * ph;
                body.push_str(&format!(
                    "<rect x=\"{x}\" y=\"{y}\" width=\"{}\" height=\"{}\" rx=\"10\" fill=\"#ffffff\" \
                     stroke=\"{color}\" stroke-width=\"3\" stroke-dasharray=\"8 5\"/>\
                     <circle cx=\"{}\" cy=\"{}\" r=\"17\" fill=\"{color}\"/>\
                     <text x=\"{}\" y=\"{}\" font-family=\"Arial\" font-size=\"16\" font-weight=\"bold\" \
                     text-anchor=\"middle\" fill=\"#ffffff\">{}</text>\
                     <text x=\"{}\" y=\"{}\" font-family=\"Arial\" font-size=\"20\" \
                     text-anchor=\"middle\" fill=\"#111827\">{}</text>",
                    pw - 16.0, ph - 16.0, x + 30.0, y + 30.0, x + 30.0, y + 36.0, i + 1,
                    x + pw / 2.0, y + ph / 2.0, xml_escape(text)));
                timing.push(json!({"step": i + 1, "text": text, "start_s": round3(start),
                    "duration_s": round3(*duration)}));
                start += duration;
            }
            let svg = format!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}\" height=\"{height}\" \
                 viewBox=\"0 0 {width} {height}\"><rect width=\"{width}\" height=\"{height}\" \
                 fill=\"#f8fafc\"/>{body}</svg>");
            Ok(json!({"result": {"svg": svg, "steps": timing,
                "total_duration_s": round3(start)}}))
        },
    ));

    v.push(skill(
        converted("media.stopmotion", "Stop-motion timing manifest", anim,
            "Native: build a stop-motion timing manifest from args.frame_count (or args.frame_names), args.fps and args.hold_frames: per-frame timecodes, total duration and onion-skin pairs. Capturing frames stays with the camera/engine.",
            &["media", "stopmotion", "timing", "manifest"],
            json!({"frame_count": 48, "fps": 12, "hold_frames": 2})),
        |input| {
            let a = args(input)?;
            let names: Vec<String> = a_arr(a, "frame_names")
                .map(|items| items.iter()
                    .map(|n| n.as_str().unwrap_or("frame").to_string()).collect())
                .unwrap_or_default();
            let count = if !names.is_empty() { names.len() }
                else { a_f64(a, "frame_count", 24.0).clamp(1.0, 100000.0) as usize };
            let fps = a_f64(a, "fps", 12.0).clamp(1.0, 60.0);
            let hold = a_f64(a, "hold_frames", 1.0).clamp(1.0, 12.0) as usize;
            let frame_s = hold as f64 / fps;
            let frames: Vec<Value> = (0..count).map(|i| json!({
                "index": i,
                "name": names.get(i).cloned().unwrap_or_else(|| format!("frame-{:04}", i + 1)),
                "start_s": round3(i as f64 * frame_s),
                "duration_s": round3(frame_s),
                "onion_skin_previous": if i == 0 { Value::Null } else { json!(i - 1) },
            })).collect();
            Ok(json!({"result": {"frame_count": count, "fps": fps, "hold_frames": hold,
                "total_duration_s": round3(count as f64 * frame_s), "frames": frames}}))
        },
    ));

    v.push(skill(
        converted("media.comic", "Comic panel SVG", anim,
            &format!("Native: lay out args.panels [{{caption,scene,color}}] as a comic strip SVG grid. {note}"),
            &["media", "comic", "svg", "panels"],
            json!({"title": "The Shop", "panels": [
                {"caption": "Ali opens the shop", "scene": "Morning"},
                {"caption": "A customer arrives", "scene": "Noon"},
                {"caption": "Sales are recorded", "scene": "Evening"},
                {"caption": "The day closes well", "scene": "Night"}]})),
        |input| {
            let a = args(input)?;
            let panels = a_arr(a, "panels")
                .ok_or_else(|| SkillError::invalid_input("args.panels required"))?;
            if panels.is_empty() {
                return Err(SkillError::invalid_input("args.panels must not be empty"));
            }
            let cols = a_f64(a, "columns", 2.0).clamp(1.0, 6.0) as usize;
            let rows = panels.len().div_ceil(cols);
            let (pw, ph) = (380.0, 300.0);
            let width = cols as f64 * pw + 30.0;
            let height = rows as f64 * ph + 80.0;
            let mut body = format!(
                "<text x=\"{}\" y=\"40\" font-family=\"Arial\" font-size=\"28\" font-weight=\"bold\" \
                 text-anchor=\"middle\" fill=\"#111827\">{}</text>",
                width / 2.0, xml_escape(a_str(a, "title", "Comic")));
            for (i, panel) in panels.iter().enumerate() {
                let x = 15.0 + (i % cols) as f64 * pw;
                let y = 60.0 + (i / cols) as f64 * ph;
                let color = valid_color(panel.get("color").and_then(Value::as_str).unwrap_or(""),
                    PALETTE[i % PALETTE.len()]);
                let caption = panel.get("caption").and_then(Value::as_str).unwrap_or("");
                let scene = panel.get("scene").and_then(Value::as_str).unwrap_or("");
                body.push_str(&format!(
                    "<rect x=\"{x}\" y=\"{y}\" width=\"{}\" height=\"{}\" fill=\"{color}\" \
                     fill-opacity=\"0.18\" stroke=\"#111827\" stroke-width=\"3\"/>\
                     <circle cx=\"{}\" cy=\"{}\" r=\"34\" fill=\"{color}\"/>\
                     <text x=\"{}\" y=\"{}\" font-family=\"Arial\" font-size=\"15\" fill=\"#374151\">{}</text>\
                     <rect x=\"{x}\" y=\"{}\" width=\"{}\" height=\"52\" fill=\"#ffffff\" \
                     stroke=\"#111827\" stroke-width=\"2\"/>\
                     <text x=\"{}\" y=\"{}\" font-family=\"Arial\" font-size=\"17\" \
                     text-anchor=\"middle\" fill=\"#111827\">{}</text>",
                    pw - 14.0, ph - 14.0, x + pw / 2.0, y + 105.0,
                    x + 14.0, y + 26.0, xml_escape(scene),
                    y + ph - 66.0, pw - 14.0,
                    x + pw / 2.0, y + ph - 34.0, xml_escape(caption)));
            }
            let svg = format!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}\" height=\"{height}\" \
                 viewBox=\"0 0 {width} {height}\"><rect width=\"{width}\" height=\"{height}\" \
                 fill=\"#ffffff\"/>{body}</svg>");
            Ok(json!({"result": {"svg": svg, "panel_count": panels.len(),
                "columns": cols, "rows": rows}}))
        },
    ));

    v.push(skill(
        converted("media.weather-cards", "Weather cards SVG", anim,
            &format!("Native: build weather card SVG from caller-supplied args.days [{{day,condition sunny|cloudy|rain|snow,temp_c,low_c}}]. No forecast is fetched or invented. {note}"),
            &["media", "weather", "cards", "svg"],
            json!({"city": "Kabul", "days": [
                {"day": "Mon", "condition": "sunny", "temp_c": 18, "low_c": 7},
                {"day": "Tue", "condition": "rain", "temp_c": 12, "low_c": 5},
                {"day": "Wed", "condition": "snow", "temp_c": 2, "low_c": -4}]})),
        |input| {
            let a = args(input)?;
            let days = a_arr(a, "days")
                .ok_or_else(|| SkillError::invalid_input("args.days required"))?;
            if days.is_empty() {
                return Err(SkillError::invalid_input("args.days must not be empty"));
            }
            let width = days.len() as f64 * 190.0 + 30.0;
            let mut body = format!(
                "<text x=\"{}\" y=\"40\" font-family=\"Arial\" font-size=\"26\" font-weight=\"bold\" \
                 text-anchor=\"middle\" fill=\"#111827\">{}</text>",
                width / 2.0, xml_escape(a_str(a, "city", "Weather")));
            for (i, day) in days.iter().enumerate() {
                let x = 15.0 + i as f64 * 190.0;
                let condition = day.get("condition").and_then(Value::as_str).unwrap_or("sunny");
                let icon = match condition {
                    "sunny" => format!("<circle cx=\"{}\" cy=\"130\" r=\"30\" fill=\"#f59e0b\"/>", x + 88.0),
                    "cloudy" => format!(
                        "<ellipse cx=\"{}\" cy=\"135\" rx=\"42\" ry=\"24\" fill=\"#94a3b8\"/>\
                         <ellipse cx=\"{}\" cy=\"120\" rx=\"30\" ry=\"22\" fill=\"#cbd5e1\"/>",
                        x + 88.0, x + 70.0),
                    "rain" => format!(
                        "<ellipse cx=\"{}\" cy=\"118\" rx=\"42\" ry=\"24\" fill=\"#94a3b8\"/>{}",
                        x + 88.0,
                        (0..4).map(|k| format!(
                            "<line x1=\"{}\" y1=\"152\" x2=\"{}\" y2=\"176\" stroke=\"#2563eb\" stroke-width=\"4\"/>",
                            x + 55.0 + k as f64 * 22.0, x + 48.0 + k as f64 * 22.0))
                            .collect::<String>()),
                    "snow" => format!(
                        "<ellipse cx=\"{}\" cy=\"118\" rx=\"42\" ry=\"24\" fill=\"#cbd5e1\"/>{}",
                        x + 88.0,
                        (0..4).map(|k| format!(
                            "<circle cx=\"{}\" cy=\"{}\" r=\"4\" fill=\"#38bdf8\"/>",
                            x + 55.0 + k as f64 * 22.0, 158.0 + (k % 2) as f64 * 16.0))
                            .collect::<String>()),
                    other => return Err(SkillError::invalid_input(format!(
                        "unknown condition '{other}' (sunny|cloudy|rain|snow)"))),
                };
                body.push_str(&format!(
                    "<rect x=\"{x}\" y=\"60\" width=\"176\" height=\"220\" rx=\"14\" fill=\"#f8fafc\" \
                     stroke=\"#e2e8f0\" stroke-width=\"2\"/>{icon}\
                     <text x=\"{}\" y=\"92\" font-family=\"Arial\" font-size=\"19\" font-weight=\"bold\" \
                     text-anchor=\"middle\" fill=\"#111827\">{}</text>\
                     <text x=\"{}\" y=\"228\" font-family=\"Arial\" font-size=\"26\" font-weight=\"bold\" \
                     text-anchor=\"middle\" fill=\"#111827\">{} C</text>\
                     <text x=\"{}\" y=\"256\" font-family=\"Arial\" font-size=\"15\" \
                     text-anchor=\"middle\" fill=\"#64748b\">low {} C</text>",
                    x + 88.0,
                    xml_escape(day.get("day").and_then(Value::as_str).unwrap_or("")),
                    x + 88.0, day.get("temp_c").and_then(Value::as_f64).unwrap_or(0.0),
                    x + 88.0, day.get("low_c").and_then(Value::as_f64).unwrap_or(0.0)));
            }
            let svg = format!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}\" height=\"310\" \
                 viewBox=\"0 0 {width} 310\"><rect width=\"{width}\" height=\"310\" \
                 fill=\"#ffffff\"/>{body}</svg>");
            Ok(json!({"result": {"svg": svg, "day_count": days.len(),
                "note": "caller-supplied forecast data; nothing fetched"}}))
        },
    ));

    v.push(skill(
        converted("media.draw-anim", "Draw-on path animation SVG", anim,
            &format!("Native: build a draw-on SVG animation for args.path (SVG path data) over args.duration_s with args.color and args.stroke_width. {note}"),
            &["media", "draw", "svg", "path"],
            json!({"path": "M 40 160 C 140 40, 260 280, 380 120 S 560 60, 600 160",
                   "duration_s": 3, "color": "#2563eb", "stroke_width": 5})),
        |input| {
            let a = args(input)?;
            let path = a_str(a, "path", "");
            if path.trim().is_empty()
                || !path.chars().all(|c| c.is_ascii_alphanumeric()
                    || " .,+-".contains(c)) {
                return Err(SkillError::invalid_input(
                    "args.path must be SVG path data (letters, numbers, commas, dots, signs)"));
            }
            let duration = a_f64(a, "duration_s", 3.0).clamp(0.1, 120.0);
            let color = valid_color(a_str(a, "color", ""), PALETTE[0]);
            let stroke = a_f64(a, "stroke_width", 5.0).clamp(1.0, 40.0);
            let svg = format!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"640\" height=\"320\" \
                 viewBox=\"0 0 640 320\"><rect width=\"640\" height=\"320\" fill=\"#ffffff\"/>\
                 <path d=\"{path}\" fill=\"none\" stroke=\"{color}\" stroke-width=\"{stroke}\" \
                 stroke-linecap=\"round\" pathLength=\"100\" stroke-dasharray=\"100\" \
                 stroke-dashoffset=\"100\"><animate attributeName=\"stroke-dashoffset\" \
                 from=\"100\" to=\"0\" dur=\"{duration}s\" fill=\"freeze\"/></path></svg>");
            Ok(json!({"result": {"svg": svg, "duration_s": duration}}))
        },
    ));

    // -- media-management pure functions -----------------------------------
    v.push(skill(
        converted("media.media", "Media catalogue query", mgmt,
            "Native: filter/sort a caller-supplied asset catalogue args.assets [{name,kind,size_bytes,duration_s,tags}] by args.query/kind/tag and summarize totals. No files are scanned.",
            &["media", "catalogue", "assets", "query"],
            json!({"query": "shop", "assets": [
                {"name": "shop-intro.mp4", "kind": "video", "size_bytes": 5000000, "duration_s": 12, "tags": ["shop"]},
                {"name": "logo.png", "kind": "image", "size_bytes": 40000, "tags": ["brand"]},
                {"name": "shop-voice.wav", "kind": "audio", "size_bytes": 900000, "duration_s": 30, "tags": ["shop"]}]})),
        |input| {
            let a = args(input)?;
            let assets = a_arr(a, "assets")
                .ok_or_else(|| SkillError::invalid_input("args.assets required"))?;
            let query = a_str(a, "query", "").to_lowercase();
            let kind = a_str(a, "kind", "");
            let tag = a_str(a, "tag", "");
            let mut matched: Vec<Value> = assets.iter().filter(|asset| {
                let name = asset.get("name").and_then(Value::as_str).unwrap_or("");
                (query.is_empty() || name.to_lowercase().contains(&query))
                    && (kind.is_empty()
                        || asset.get("kind").and_then(Value::as_str) == Some(kind))
                    && (tag.is_empty() || asset.get("tags").and_then(Value::as_array)
                        .map(|tags| tags.iter().any(|t| t.as_str() == Some(tag)))
                        .unwrap_or(false))
            }).cloned().collect();
            matched.sort_by(|x, y| x.get("name").and_then(Value::as_str).unwrap_or("")
                .cmp(y.get("name").and_then(Value::as_str).unwrap_or("")));
            let total_bytes: f64 = matched.iter()
                .map(|asset| asset.get("size_bytes").and_then(Value::as_f64).unwrap_or(0.0)).sum();
            let total_duration: f64 = matched.iter()
                .map(|asset| asset.get("duration_s").and_then(Value::as_f64).unwrap_or(0.0)).sum();
            Ok(json!({"result": {"matched": matched.len(), "assets": matched,
                "total_bytes": total_bytes, "total_duration_s": round3(total_duration)}}))
        },
    ));

    v.push(skill(
        converted("media.plugins", "Plugin manifest validation", mgmt,
            "Native: validate a plugin manifest args.manifest {name,version,entry,permissions[]} against the allowed permission set and report issues. Nothing is installed or executed.",
            &["media", "plugins", "manifest", "validate"],
            json!({"manifest": {"name": "caption-style-pack", "version": "0.1",
                                "entry": "plugin.json",
                                "permissions": ["read-assets", "write-output"]}})),
        |input| {
            let a = args(input)?;
            let manifest = a.get("manifest").and_then(Value::as_object)
                .ok_or_else(|| SkillError::invalid_input("args.manifest object required"))?;
            let allowed = ["read-assets", "write-output", "network", "read-config"];
            let mut issues = Vec::new();
            let name = manifest.get("name").and_then(Value::as_str).unwrap_or("");
            if name.is_empty() || !name.chars().all(|c| c.is_ascii_lowercase()
                || c.is_ascii_digit() || c == '-') {
                issues.push("name must be lowercase letters, digits and dashes".to_string());
            }
            let version = manifest.get("version").and_then(Value::as_str).unwrap_or("");
            let parts: Vec<&str> = version.split('.').collect();
            if parts.len() != 2 || parts.iter().any(|p| p.parse::<u32>().is_err()) {
                issues.push("version must be two numbers, e.g. 0.1".to_string());
            }
            if manifest.get("entry").and_then(Value::as_str).unwrap_or("").is_empty() {
                issues.push("entry is required".to_string());
            }
            let permissions: Vec<String> = manifest.get("permissions")
                .and_then(Value::as_array)
                .map(|items| items.iter()
                    .filter_map(|p| p.as_str().map(|s| s.to_string())).collect())
                .unwrap_or_default();
            for permission in &permissions {
                if !allowed.contains(&permission.as_str()) {
                    issues.push(format!("unknown permission '{permission}'"));
                }
            }
            Ok(json!({"result": {"valid": issues.is_empty(), "issues": issues,
                "name": name, "permissions": permissions,
                "note": "validation only; nothing installed or executed"}}))
        },
    ));

    v.push(skill(
        converted("media.smart-local", "Local vs cloud routing decision", mgmt,
            "Native: decide local vs cloud execution from args {task,privacy,offline,local_models[],cloud_available} with scored reasons. Pure decision; nothing is run or sent.",
            &["media", "local", "routing", "privacy"],
            json!({"task": "transcribe", "privacy": "high", "offline": false,
                   "local_models": ["whisper-small"], "cloud_available": true})),
        |input| {
            let a = args(input)?;
            let privacy = a_str(a, "privacy", "normal");
            let offline = a.get("offline").and_then(Value::as_bool).unwrap_or(false);
            let local_models: Vec<String> = a_arr(a, "local_models")
                .map(|items| items.iter()
                    .filter_map(|m| m.as_str().map(|s| s.to_string())).collect())
                .unwrap_or_default();
            let cloud = a.get("cloud_available").and_then(Value::as_bool).unwrap_or(false);
            let mut reasons = Vec::new();
            let route = if offline {
                reasons.push("offline: cloud is unreachable".to_string());
                if local_models.is_empty() { "unavailable" } else { "local" }
            } else if privacy == "high" && !local_models.is_empty() {
                reasons.push("high privacy and a local model exists".to_string());
                "local"
            } else if !local_models.is_empty() && !cloud {
                reasons.push("no cloud route available".to_string());
                "local"
            } else if cloud {
                reasons.push("cloud available and no local-only constraint".to_string());
                "cloud"
            } else if !local_models.is_empty() {
                reasons.push("only local models available".to_string());
                "local"
            } else {
                reasons.push("no local model and no cloud route".to_string());
                "unavailable"
            };
            Ok(json!({"result": {"task": a_str(a, "task", ""), "route": route,
                "local_model": local_models.first().cloned().unwrap_or_default(),
                "reasons": reasons}}))
        },
    ));

    v.push(skill(
        converted("media.family-archive", "Family archive manifest", mgmt,
            "Native: group caller-supplied args.files [{name,size_bytes,modified}] by year and extension with totals and duplicate-name detection. No files are read or moved.",
            &["media", "archive", "family", "manifest"],
            json!({"files": [
                {"name": "birthday.mp4", "size_bytes": 80000000, "modified": "2024-05-01"},
                {"name": "birthday.mp4", "size_bytes": 80000000, "modified": "2024-05-02"},
                {"name": "school.jpg", "size_bytes": 2000000, "modified": "2025-09-10"}]})),
        |input| {
            let a = args(input)?;
            let files = a_arr(a, "files")
                .ok_or_else(|| SkillError::invalid_input("args.files required"))?;
            if files.is_empty() {
                return Err(SkillError::invalid_input("args.files must not be empty"));
            }
            let mut by_year: BTreeMap<String, (usize, f64)> = BTreeMap::new();
            let mut by_ext: BTreeMap<String, usize> = BTreeMap::new();
            let mut names: HashMap<String, usize> = HashMap::new();
            let mut total_bytes = 0.0;
            for file in files {
                let name = file.get("name").and_then(Value::as_str).unwrap_or("");
                let size = file.get("size_bytes").and_then(Value::as_f64).unwrap_or(0.0);
                total_bytes += size;
                let year = file.get("modified").and_then(Value::as_str)
                    .and_then(|d| d.get(0..4)).unwrap_or("unknown").to_string();
                let entry = by_year.entry(year).or_insert((0, 0.0));
                entry.0 += 1;
                entry.1 += size;
                let ext = name.rsplit('.').next().unwrap_or("").to_lowercase();
                *by_ext.entry(ext).or_insert(0) += 1;
                *names.entry(name.to_string()).or_insert(0) += 1;
            }
            let duplicates: Vec<String> = names.into_iter()
                .filter(|(_, n)| *n > 1).map(|(name, _)| name).collect();
            Ok(json!({"result": {
                "file_count": files.len(), "total_bytes": total_bytes,
                "by_year": by_year.iter().map(|(year, (count, bytes))|
                    json!({"year": year, "count": count, "bytes": bytes})).collect::<Vec<_>>(),
                "by_extension": by_ext, "duplicate_names": duplicates}}))
        },
    ));

    v
}

pub(crate) fn haversine_km(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let r = 6371.0088;
    let (p1, p2) = (lat1.to_radians(), lat2.to_radians());
    let dp = (lat2 - lat1).to_radians();
    let dl = (lon2 - lon1).to_radians();
    let h = (dp / 2.0).sin().powi(2) + p1.cos() * p2.cos() * (dl / 2.0).sin().powi(2);
    2.0 * r * h.sqrt().asin()
}

// ---------------------------------------------------------------------------
// New hand-written native skills (wave 13): text / code / data /
// math / finance / geo / time / media transforms. Every skill is
// a real pure function (or native engines-crate media work) with
// a canonical example the suite executes.
// ---------------------------------------------------------------------------

fn hand(
    id: &str, name: &str, category: &str, description: &str,
    inputs: Vec<Port>, outputs: Vec<Port>, tags: &[&str], example: Value,
    f: impl Fn(&Value) -> Result<Value, SkillError> + Send + Sync + 'static,
) -> Arc<dyn Skill> {
    skill(descriptor(id, name, category, description, inputs, outputs, tags, example), f)
}

fn text_in() -> Vec<Port> {
    vec![Port::req("text", PortType::Text, "Input text")]
}
fn result_out() -> Vec<Port> {
    vec![Port::req("result", PortType::Json, "Result object")]
}

fn words_of(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    for c in text.chars() {
        if c.is_ascii_alphanumeric() {
            current.push(c);
        } else if c.is_uppercase() && !current.is_empty()
            && current.chars().last().map(|p| p.is_lowercase()).unwrap_or(false)
        {
            words.push(current.to_lowercase());
            current = c.to_string();
        } else if !current.is_empty() {
            words.push(current.to_lowercase());
            current = String::new();
        }
    }
    if !current.is_empty() {
        words.push(current.to_lowercase());
    }
    words
}

/// Days from civil date (Howard Hinnant's algorithm), and inverse.
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = ((m + 9) % 12) as i64;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}
fn parse_date(s: &str) -> Result<(i64, u32, u32), SkillError> {
    let parts: Vec<&str> = s.split('-').collect();
    if parts.len() != 3 {
        return Err(SkillError::invalid_input("date must be YYYY-MM-DD"));
    }
    let y: i64 = parts[0].parse().map_err(|_| SkillError::invalid_input("bad year"))?;
    let m: u32 = parts[1].parse().map_err(|_| SkillError::invalid_input("bad month"))?;
    let d: u32 = parts[2].parse().map_err(|_| SkillError::invalid_input("bad day"))?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return Err(SkillError::invalid_input("month/day out of range"));
    }
    // Round-trip rejects impossible dates such as 2026-02-31.
    if civil_from_days(days_from_civil(y, m, d)) != (y, m, d) {
        return Err(SkillError::invalid_input("not a real calendar date"));
    }
    Ok((y, m, d))
}
fn fmt_date(y: i64, m: u32, d: u32) -> String {
    format!("{y:04}-{m:02}-{d:02}")
}
const WEEKDAYS: &[&str] = &["Thursday", "Friday", "Saturday", "Sunday", "Monday",
    "Tuesday", "Wednesday"]; // epoch day 0 = Thursday

fn rows_of(input: &Value, field: &str) -> Result<Vec<Map<String, Value>>, SkillError> {
    let items = req_arr(input, field)?;
    let mut rows = Vec::new();
    for item in items {
        rows.push(item.as_object().cloned()
            .ok_or_else(|| SkillError::invalid_input(format!("{field} must be objects")))?);
    }
    Ok(rows)
}

pub fn depth13_skills() -> Vec<Arc<dyn Skill>> {
    let mut v: Vec<Arc<dyn Skill>> = Vec::new();

    // -- text --------------------------------------------------------------
    v.push(hand("text.case-convert", "Case conversion", "text",
        "Convert text between snake_case, kebab-case, camelCase, PascalCase, UPPER_SNAKE, Title Case, lower and UPPER.",
        text_in(), result_out(), &["text", "case", "convert"],
        json!({"text": "shop database builder"}),
        |input| {
            let words = words_of(req_str(input, "text")?);
            if words.is_empty() {
                return Err(SkillError::invalid_input("text has no words"));
            }
            let cap = |w: &str| {
                let mut chars = w.chars();
                match chars.next() {
                    Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
                    None => String::new(),
                }
            };
            Ok(json!({"result": {
                "snake_case": words.join("_"),
                "kebab_case": words.join("-"),
                "camel_case": words[0].clone()
                    + &words[1..].iter().map(|w| cap(w)).collect::<String>(),
                "pascal_case": words.iter().map(|w| cap(w)).collect::<String>(),
                "upper_snake": words.join("_").to_uppercase(),
                "title_case": words.iter().map(|w| cap(w)).collect::<Vec<_>>().join(" "),
                "lower": words.join(" "),
                "upper": words.join(" ").to_uppercase(),
            }}))
        }));

    v.push(hand("text.extract-contacts", "Extract emails, URLs and hashtags", "text",
        "Extract email addresses, URLs and hashtags from text (pattern scan, deduplicated, order preserved).",
        text_in(), result_out(), &["text", "extract", "email", "url"],
        json!({"text": "Mail ali@example.com or see https://example.com/shop #database #shop"}),
        |input| {
            let text = req_str(input, "text")?;
            let (mut emails, mut urls, mut hashtags) = (Vec::new(), Vec::new(), Vec::new());
            for token in text.split_whitespace() {
                let clean = token.trim_matches(|c: char| ".,;:!?()[]<>\"'".contains(c));
                if clean.contains('@') && clean.rsplit('@').next()
                    .map(|d| d.contains('.')).unwrap_or(false) {
                    if !emails.contains(&clean.to_string()) { emails.push(clean.to_string()); }
                } else if clean.starts_with("http://") || clean.starts_with("https://")
                    || clean.starts_with("www.") {
                    if !urls.contains(&clean.to_string()) { urls.push(clean.to_string()); }
                } else if clean.starts_with('#') && clean.len() > 1 {
                    if !hashtags.contains(&clean.to_string()) { hashtags.push(clean.to_string()); }
                }
            }
            Ok(json!({"result": {"emails": emails, "urls": urls, "hashtags": hashtags}}))
        }));

    v.push(hand("text.markdown-strip", "Strip Markdown formatting", "text",
        "Remove Markdown headings, emphasis, links, images, code fences and list markers, keeping the plain text.",
        text_in(), result_out(), &["text", "markdown", "strip"],
        json!({"text": "# Title\n\nSome **bold** and [a link](https://example.com).\n\n- item one\n- item two"}),
        |input| {
            let text = req_str(input, "text")?;
            let mut out_lines = Vec::new();
            let mut in_fence = false;
            for line in text.lines() {
                let trimmed = line.trim();
                if trimmed.starts_with("```") {
                    in_fence = !in_fence;
                    continue;
                }
                if in_fence {
                    out_lines.push(line.to_string());
                    continue;
                }
                let mut s = trimmed.trim_start_matches('#').trim().to_string();
                for marker in ["- ", "* ", "+ ", "> "] {
                    if let Some(rest) = s.strip_prefix(marker) {
                        s = rest.to_string();
                        break;
                    }
                }
                // [label](url) -> label ; ![alt](url) -> alt
                loop {
                    let Some(open) = s.find('[') else { break };
                    let Some(close) = s[open..].find("](") else { break };
                    let Some(end) = s[open + close..].find(')') else { break };
                    let label = s[open + 1..open + close].to_string();
                    let start = if open > 0 && s.as_bytes()[open - 1] == b'!' { open - 1 } else { open };
                    s = format!("{}{}{}", &s[..start], label, &s[open + close + end + 1..]);
                }
                let s: String = s.chars().filter(|c| !"**__`~".contains(*c)).collect();
                out_lines.push(s);
            }
            let plain = out_lines.join("\n");
            Ok(json!({"result": {"text": plain.trim(),
                "word_count": plain.split_whitespace().count()}}))
        }));

    v.push(hand("text.html-escape", "HTML escape and unescape", "text",
        "Escape text for HTML (mode escape, default) or unescape HTML entities (mode unescape).",
        vec![Port::req("text", PortType::Text, "Input text"),
             Port::opt("mode", PortType::Text, "escape|unescape")],
        result_out(), &["text", "html", "escape"],
        json!({"text": "Fish & Chips <b>\"fresh\"</b>"}),
        |input| {
            let text = req_str(input, "text")?;
            let mode = opt_str(input, "mode", "escape");
            let out = match mode {
                "escape" => text.replace('&', "&amp;").replace('<', "&lt;")
                    .replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;"),
                "unescape" => text.replace("&lt;", "<").replace("&gt;", ">")
                    .replace("&quot;", "\"").replace("&#39;", "'")
                    .replace("&apos;", "'").replace("&amp;", "&"),
                other => return Err(SkillError::invalid_input(
                    format!("mode must be escape|unescape, got '{other}'"))),
            };
            Ok(json!({"result": {"text": out, "mode": mode}}))
        }));

    v.push(hand("text.ngrams", "Word n-gram frequencies", "text",
        "Count word n-grams (n from 1 to 4) in text, most frequent first.",
        vec![Port::req("text", PortType::Text, "Input text"),
             Port::opt("n", PortType::Number, "Gram size 1..4 (default 2)"),
             Port::opt("limit", PortType::Number, "Max grams returned (default 20)")],
        result_out(), &["text", "ngram", "frequency"],
        json!({"text": "the shop sells goods and the shop records sales", "n": 2}),
        |input| {
            let words = words_of(req_str(input, "text")?);
            let n = opt_f64(input, "n", 2.0).clamp(1.0, 4.0) as usize;
            let limit = opt_f64(input, "limit", 20.0).clamp(1.0, 500.0) as usize;
            if words.len() < n {
                return Err(SkillError::invalid_input("text has fewer words than n"));
            }
            let mut counts: HashMap<String, usize> = HashMap::new();
            for gram in words.windows(n) {
                *counts.entry(gram.join(" ")).or_insert(0) += 1;
            }
            let mut ranked: Vec<(String, usize)> = counts.into_iter().collect();
            ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
            ranked.truncate(limit);
            Ok(json!({"result": {"n": n, "word_count": words.len(),
                "ngrams": ranked.iter().map(|(gram, count)|
                    json!({"gram": gram, "count": count})).collect::<Vec<_>>()}}))
        }));

    v.push(hand("text.truncate", "Smart truncate", "text",
        "Truncate text to max_chars at a word boundary, adding an ellipsis marker when cut.",
        vec![Port::req("text", PortType::Text, "Input text"),
             Port::req("max_chars", PortType::Number, "Maximum characters")],
        result_out(), &["text", "truncate"],
        json!({"text": "Building a small shop database step by step in Excel", "max_chars": 24}),
        |input| {
            let text = req_str(input, "text")?;
            let max = req_f64(input, "max_chars")?;
            if max < 4.0 {
                return Err(SkillError::invalid_input("max_chars must be at least 4"));
            }
            let max = max as usize;
            if text.chars().count() <= max {
                return Ok(json!({"result": {"text": text, "truncated": false}}));
            }
            let budget = max - 3;
            let mut cut = String::new();
            for word in text.split_whitespace() {
                let candidate = if cut.is_empty() { word.to_string() }
                    else { format!("{cut} {word}") };
                if candidate.chars().count() > budget { break; }
                cut = candidate;
            }
            if cut.is_empty() {
                cut = text.chars().take(budget).collect();
            }
            Ok(json!({"result": {"text": format!("{cut}..."), "truncated": true}}))
        }));

    // -- code --------------------------------------------------------------
    v.push(hand("code.cron-describe", "Describe cron schedule", "code",
        "Parse a 5-field cron expression (minute hour day month weekday; supports *, */n, a-b, lists), describe it, and compute the next runs after a reference date-time (YYYY-MM-DDTHH:MM).",
        vec![Port::req("cron", PortType::Text, "Cron expression"),
             Port::opt("after", PortType::Text, "Reference YYYY-MM-DDTHH:MM"),
             Port::opt("count", PortType::Number, "Next runs to list (default 3)")],
        result_out(), &["code", "cron", "schedule"],
        json!({"cron": "30 9 * * 1-5", "after": "2026-12-22T08:00", "count": 3}),
        |input| {
            let cron = req_str(input, "cron")?;
            let fields: Vec<&str> = cron.split_whitespace().collect();
            if fields.len() != 5 {
                return Err(SkillError::invalid_input("cron needs 5 fields"));
            }
            let ranges = [(0, 59), (0, 23), (1, 31), (1, 12), (0, 6)];
            let parse_field = |field: &str, lo: i64, hi: i64| -> Result<HashSet<i64>, SkillError> {
                let mut values = HashSet::new();
                for part in field.split(',') {
                    let (base, step) = match part.split_once('/') {
                        Some((base, step)) => (base, step.parse::<i64>()
                            .map_err(|_| SkillError::invalid_input("bad cron step"))?),
                        None => (part, 1),
                    };
                    if step <= 0 {
                        return Err(SkillError::invalid_input("cron step must be positive"));
                    }
                    let (from, to) = if base == "*" {
                        (lo, hi)
                    } else if let Some((a, b)) = base.split_once('-') {
                        (a.parse().map_err(|_| SkillError::invalid_input("bad cron range"))?,
                         b.parse().map_err(|_| SkillError::invalid_input("bad cron range"))?)
                    } else {
                        let single: i64 = base.parse()
                            .map_err(|_| SkillError::invalid_input("bad cron value"))?;
                        (single, if part.contains('/') { hi } else { single })
                    };
                    if from < lo || to > hi || from > to {
                        return Err(SkillError::invalid_input("cron value out of range"));
                    }
                    let mut value = from;
                    while value <= to {
                        values.insert(value);
                        value += step;
                    }
                }
                Ok(values)
            };
            let sets: Vec<HashSet<i64>> = fields.iter().zip(ranges.iter())
                .map(|(field, (lo, hi))| parse_field(field, *lo, *hi))
                .collect::<Result<_, _>>()?;
            let after = opt_str(input, "after", "2026-01-01T00:00");
            let (date_part, time_part) = after.split_once('T')
                .ok_or_else(|| SkillError::invalid_input("after must be YYYY-MM-DDTHH:MM"))?;
            let (y, m, d) = parse_date(date_part)?;
            let (hh, mm) = time_part.split_once(':')
                .ok_or_else(|| SkillError::invalid_input("after must be YYYY-MM-DDTHH:MM"))?;
            let start = days_from_civil(y, m, d) * 1440
                + hh.parse::<i64>().map_err(|_| SkillError::invalid_input("bad hour"))? * 60
                + mm.parse::<i64>().map_err(|_| SkillError::invalid_input("bad minute"))?;
            let count = opt_f64(input, "count", 3.0).clamp(1.0, 50.0) as usize;
            let mut next = Vec::new();
            let mut t = start + 1;
            while next.len() < count && t < start + 366 * 1440 {
                let days = t.div_euclid(1440);
                let minute_of_day = t.rem_euclid(1440);
                let (cy, cm, cd) = civil_from_days(days);
                // Cron weekday: Sunday=0. Epoch day 0 was Thursday (=4).
                let weekday = (days.rem_euclid(7) + 4) % 7;
                let dom_restricted = fields[2] != "*";
                let dow_restricted = fields[4] != "*";
                let day_ok = if dom_restricted && dow_restricted {
                    sets[2].contains(&(cd as i64)) || sets[4].contains(&weekday)
                } else {
                    sets[2].contains(&(cd as i64)) && sets[4].contains(&weekday)
                };
                if sets[0].contains(&(minute_of_day % 60))
                    && sets[1].contains(&(minute_of_day / 60))
                    && sets[3].contains(&(cm as i64)) && day_ok {
                    next.push(format!("{}T{:02}:{:02}",
                        fmt_date(cy, cm, cd), minute_of_day / 60, minute_of_day % 60));
                }
                t += 1;
            }
            if next.is_empty() {
                return Err(SkillError::invalid_input("no run within a year"));
            }
            Ok(json!({"result": {"cron": cron, "next_runs": next,
                "fields": {"minute": fields[0], "hour": fields[1], "day": fields[2],
                           "month": fields[3], "weekday": fields[4]}}}))
        }));

    v.push(hand("code.env-parse", "Parse .env text", "code",
        "Parse .env style KEY=value lines (quotes, export prefix, comments) into an object with warnings for malformed lines.",
        text_in(), result_out(), &["code", "env", "parse", "config"],
        json!({"text": "# settings\nexport HOST=localhost\nPORT=8080\nNAME=\"My Shop\"\nBAD LINE"}),
        |input| {
            let text = req_str(input, "text")?;
            let mut values = Map::new();
            let mut warnings = Vec::new();
            for (i, line) in text.lines().enumerate() {
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') { continue; }
                let line = line.strip_prefix("export ").unwrap_or(line);
                match line.split_once('=') {
                    Some((key, value)) if !key.trim().is_empty() => {
                        let mut value = value.trim().to_string();
                        if value.len() >= 2
                            && ((value.starts_with('"') && value.ends_with('"'))
                                || (value.starts_with('\'') && value.ends_with('\''))) {
                            value = value[1..value.len() - 1].to_string();
                        }
                        values.insert(key.trim().to_string(), json!(value));
                    }
                    _ => warnings.push(format!("line {} is not KEY=value", i + 1)),
                }
            }
            Ok(json!({"result": {"values": values, "warnings": warnings}}))
        }));

    v.push(hand("code.ini-parse", "Parse INI text", "code",
        "Parse INI text ([section] key=value, ; and # comments) into nested objects.",
        text_in(), result_out(), &["code", "ini", "parse", "config"],
        json!({"text": "[shop]\nname = Corner Shop\ncurrency = AFN\n[display]\ntheme = dark"}),
        |input| {
            let text = req_str(input, "text")?;
            let mut root = Map::new();
            let mut section = "default".to_string();
            let mut warnings = Vec::new();
            for (i, raw) in text.lines().enumerate() {
                let line = raw.trim();
                if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
                    continue;
                }
                if line.starts_with('[') && line.ends_with(']') {
                    section = line[1..line.len() - 1].trim().to_string();
                    root.entry(section.clone()).or_insert_with(|| json!({}));
                    continue;
                }
                match line.split_once('=') {
                    Some((key, value)) => {
                        let entry = root.entry(section.clone()).or_insert_with(|| json!({}));
                        if let Some(obj) = entry.as_object_mut() {
                            obj.insert(key.trim().to_string(), json!(value.trim()));
                        }
                    }
                    None => warnings.push(format!("line {} is not key=value", i + 1)),
                }
            }
            Ok(json!({"result": {"sections": root, "warnings": warnings}}))
        }));

    v.push(hand("code.line-stats", "Source line statistics", "code",
        "Count total/blank/comment/code lines for a language comment style (//, #, --, <!-- -->).",
        vec![Port::req("text", PortType::Text, "Source text"),
             Port::opt("comment", PortType::Text, "Line comment marker (default //)")],
        result_out(), &["code", "lines", "stats"],
        json!({"text": "// header\nfn main() {\n    // greet\n    println!(\"hi\");\n}\n", "comment": "//"}),
        |input| {
            let text = req_str(input, "text")?;
            let marker = opt_str(input, "comment", "//");
            let (mut blank, mut comment, mut code) = (0usize, 0usize, 0usize);
            for line in text.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    blank += 1;
                } else if trimmed.starts_with(marker) {
                    comment += 1;
                } else {
                    code += 1;
                }
            }
            Ok(json!({"result": {"total": blank + comment + code, "blank": blank,
                "comment": comment, "code": code}}))
        }));

    v.push(hand("code.indent-convert", "Convert indentation", "code",
        "Detect leading indentation (tabs or spaces) and convert it to the requested style/size.",
        vec![Port::req("text", PortType::Text, "Source text"),
             Port::opt("to", PortType::Text, "tabs|spaces (default spaces)"),
             Port::opt("size", PortType::Number, "Spaces per level (default 4)")],
        result_out(), &["code", "indent", "format"],
        json!({"text": "fn main() {\n\tprintln!(\"hi\");\n\tif true {\n\t\tprintln!(\"yes\");\n\t}\n}",
               "to": "spaces", "size": 2}),
        |input| {
            let text = req_str(input, "text")?;
            let to = opt_str(input, "to", "spaces");
            let size = opt_f64(input, "size", 4.0).clamp(1.0, 16.0) as usize;
            if !["tabs", "spaces"].contains(&to) {
                return Err(SkillError::invalid_input("to must be tabs|spaces"));
            }
            let mut converted = Vec::new();
            for line in text.lines() {
                let mut level = 0usize;
                let mut rest = line;
                loop {
                    if let Some(stripped) = rest.strip_prefix('\t') {
                        level += 1;
                        rest = stripped;
                    } else if rest.starts_with(&" ".repeat(size)) {
                        level += 1;
                        rest = &rest[size..];
                    } else if rest.starts_with("    ") {
                        level += 1;
                        rest = &rest[4..];
                    } else if rest.starts_with("  ") && size == 2 {
                        level += 1;
                        rest = &rest[2..];
                    } else {
                        break;
                    }
                }
                let indent = if to == "tabs" {
                    "\t".repeat(level)
                } else {
                    " ".repeat(level * size)
                };
                converted.push(format!("{indent}{rest}"));
            }
            Ok(json!({"result": {"text": converted.join("\n"), "to": to, "size": size}}))
        }));

    v.push(hand("code.regex-escape", "Escape regex literal", "code",
        "Escape a literal string for safe use inside a regular expression.",
        text_in(), result_out(), &["code", "regex", "escape"],
        json!({"text": "price (USD) 10.50 + tax?"}),
        |input| {
            let text = req_str(input, "text")?;
            let escaped: String = text.chars().flat_map(|c| {
                if ".+*?()|[]{}^$#&-~\\".contains(c) {
                    vec!['\\', c]
                } else {
                    vec![c]
                }
            }).collect();
            Ok(json!({"result": {"escaped": escaped}}))
        }));

    v.push(hand("code.uuid-inspect", "Inspect UUID", "code",
        "Validate a UUID and report its version and variant.",
        vec![Port::req("uuid", PortType::Text, "UUID text")],
        result_out(), &["code", "uuid", "validate"],
        json!({"uuid": "550e8400-e29b-41d4-a716-446655440000"}),
        |input| {
            let uuid = req_str(input, "uuid")?.trim().to_lowercase();
            let parts: Vec<&str> = uuid.split('-').collect();
            let lengths = [8usize, 4, 4, 4, 12];
            let valid_shape = parts.len() == 5
                && parts.iter().zip(lengths.iter())
                    .all(|(p, len)| p.len() == *len
                        && p.chars().all(|c| c.is_ascii_hexdigit()));
            if !valid_shape {
                return Ok(json!({"result": {"valid": false,
                    "reason": "not 8-4-4-4-12 hexadecimal groups"}}));
            }
            let version = parts[2].chars().next().unwrap().to_digit(16).unwrap();
            let variant_digit = parts[3].chars().next().unwrap();
            let variant = match variant_digit {
                '8' | '9' | 'a' | 'b' => "RFC 4122",
                'c' | 'd' => "Microsoft",
                '0'..='7' => "NCS",
                _ => "future",
            };
            Ok(json!({"result": {"valid": true, "version": version,
                "variant": variant, "nil": uuid.chars().all(|c| c == '0' || c == '-')}}))
        }));

    v.push(hand("code.semver-range", "Semver range check", "code",
        "Check whether a version satisfies a range: exact, ^x.y.z, ~x.y.z, >=, >, <=, <, or space-separated AND of those.",
        vec![Port::req("version", PortType::Text, "Version x.y.z"),
             Port::req("range", PortType::Text, "Range expression")],
        result_out(), &["code", "semver", "version"],
        json!({"version": "1.4.2", "range": "^1.2.0"}),
        |input| {
            let parse = |s: &str| -> Result<(u64, u64, u64), SkillError> {
                let core = s.trim().trim_start_matches('v')
                    .split('-').next().unwrap_or("");
                let mut nums = core.split('.').map(|p| p.parse::<u64>()
                    .map_err(|_| SkillError::invalid_input("bad version number")));
                Ok((nums.next().transpose()?.unwrap_or(0),
                    nums.next().transpose()?.unwrap_or(0),
                    nums.next().transpose()?.unwrap_or(0)))
            };
            let version = parse(req_str(input, "version")?)?;
            let range = req_str(input, "range")?;
            let mut satisfied = true;
            let mut checks = Vec::new();
            for term in range.split_whitespace() {
                let (op, target) = if let Some(t) = term.strip_prefix(">=") {
                    (">=", parse(t)?)
                } else if let Some(t) = term.strip_prefix("<=") {
                    ("<=", parse(t)?)
                } else if let Some(t) = term.strip_prefix('>') {
                    (">", parse(t)?)
                } else if let Some(t) = term.strip_prefix('<') {
                    ("<", parse(t)?)
                } else if let Some(t) = term.strip_prefix('^') {
                    ("^", parse(t)?)
                } else if let Some(t) = term.strip_prefix('~') {
                    ("~", parse(t)?)
                } else if let Some(t) = term.strip_prefix('=') {
                    ("=", parse(t)?)
                } else {
                    ("=", parse(term)?)
                };
                let ok = match op {
                    ">=" => version >= target,
                    "<=" => version <= target,
                    ">" => version > target,
                    "<" => version < target,
                    "=" => version == target,
                    "^" => version >= target
                        && if target.0 > 0 { version.0 == target.0 }
                           else if target.1 > 0 { version.0 == 0 && version.1 == target.1 }
                           else { version == target },
                    "~" => version >= target && version.0 == target.0
                        && version.1 == target.1,
                    _ => false,
                };
                checks.push(json!({"term": term, "satisfied": ok}));
                satisfied &= ok;
            }
            Ok(json!({"result": {"satisfied": satisfied, "checks": checks}}))
        }));

    // -- data --------------------------------------------------------------
    v.push(hand("data.json-diff", "JSON diff", "data",
        "Deep-diff two JSON values: added, removed and changed paths with before/after values.",
        vec![Port::req("before", PortType::Json, "Before value"),
             Port::req("after", PortType::Json, "After value")],
        result_out(), &["data", "json", "diff"],
        json!({"before": {"name": "shop", "price": 10, "tags": ["a"]},
               "after": {"name": "shop", "price": 12, "stock": 5}}),
        |input| {
            fn diff(path: &str, before: &Value, after: &Value, out: &mut Vec<Value>) {
                match (before, after) {
                    (Value::Object(b), Value::Object(a)) => {
                        for (key, value) in b {
                            let child = if path.is_empty() { key.clone() }
                                else { format!("{path}.{key}") };
                            match a.get(key) {
                                Some(other) => diff(&child, value, other, out),
                                None => out.push(json!({"path": child, "change": "removed",
                                    "before": value})),
                            }
                        }
                        for (key, value) in a {
                            if !b.contains_key(key) {
                                let child = if path.is_empty() { key.clone() }
                                    else { format!("{path}.{key}") };
                                out.push(json!({"path": child, "change": "added",
                                    "after": value}));
                            }
                        }
                    }
                    (Value::Array(b), Value::Array(a)) => {
                        for i in 0..b.len().max(a.len()) {
                            let child = format!("{path}[{i}]");
                            match (b.get(i), a.get(i)) {
                                (Some(x), Some(y)) => diff(&child, x, y, out),
                                (Some(x), None) => out.push(json!({"path": child,
                                    "change": "removed", "before": x})),
                                (None, Some(y)) => out.push(json!({"path": child,
                                    "change": "added", "after": y})),
                                (None, None) => {}
                            }
                        }
                    }
                    _ => {
                        if before != after {
                            out.push(json!({"path": if path.is_empty() { "$" } else { path },
                                "change": "changed", "before": before, "after": after}));
                        }
                    }
                }
            }
            let before = input.get("before").cloned().unwrap_or(Value::Null);
            let after = input.get("after").cloned().unwrap_or(Value::Null);
            let mut changes = Vec::new();
            diff("", &before, &after, &mut changes);
            Ok(json!({"result": {"change_count": changes.len(), "changes": changes}}))
        }));

    v.push(hand("data.json-sort-keys", "Canonical JSON", "data",
        "Serialize a JSON value canonically: object keys sorted at every depth, compact separators.",
        vec![Port::req("value", PortType::Json, "JSON value")],
        result_out(), &["data", "json", "canonical", "sort"],
        json!({"value": {"b": 1, "a": {"d": 4, "c": 3}}}),
        |input| {
            fn canonical(value: &Value) -> Value {
                match value {
                    Value::Object(map) => {
                        let sorted: BTreeMap<&String, &Value> = map.iter().collect();
                        let mut out = Map::new();
                        for (key, item) in sorted {
                            out.insert(key.clone(), canonical(item));
                        }
                        Value::Object(out)
                    }
                    Value::Array(items) =>
                        Value::Array(items.iter().map(canonical).collect()),
                    other => other.clone(),
                }
            }
            let value = input.get("value").cloned().unwrap_or(Value::Null);
            let sorted = canonical(&value);
            Ok(json!({"result": {"value": sorted,
                "canonical": serde_json::to_string(&sorted).unwrap()}}))
        }));

    v.push(hand("data.table-group-aggregate", "Group and aggregate table", "data",
        "Group rows by a key field and aggregate a numeric field (count, sum, average, min, max per group).",
        vec![Port::req("rows", PortType::Json, "Array of row objects"),
             Port::req("group_by", PortType::Text, "Key field"),
             Port::opt("value", PortType::Text, "Numeric field to aggregate")],
        result_out(), &["data", "table", "group", "aggregate"],
        json!({"group_by": "category", "value": "amount", "rows": [
            {"category": "food", "amount": 30}, {"category": "food", "amount": 20},
            {"category": "fuel", "amount": 50}]}),
        |input| {
            let rows = rows_of(input, "rows")?;
            let group_by = req_str(input, "group_by")?;
            let value_field = opt_str(input, "value", "");
            let mut groups: BTreeMap<String, Vec<f64>> = BTreeMap::new();
            for row in &rows {
                let key = row.get(group_by).map(|v| match v {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                }).unwrap_or_else(|| "(missing)".to_string());
                let value = if value_field.is_empty() { 1.0 } else {
                    row.get(value_field).and_then(Value::as_f64).unwrap_or(0.0)
                };
                groups.entry(key).or_default().push(value);
            }
            let out: Vec<Value> = groups.iter().map(|(key, values)| {
                let sum: f64 = values.iter().sum();
                json!({"group": key, "count": values.len(), "sum": round3(sum),
                    "average": round3(sum / values.len() as f64),
                    "min": round3(values.iter().cloned().fold(f64::MAX, f64::min)),
                    "max": round3(values.iter().cloned().fold(f64::MIN, f64::max))})
            }).collect();
            Ok(json!({"result": {"groups": out, "group_count": out.len()}}))
        }));

    v.push(hand("data.table-join", "Join two tables", "data",
        "Inner or left join of left/right row arrays on a shared key field.",
        vec![Port::req("left", PortType::Json, "Left rows"),
             Port::req("right", PortType::Json, "Right rows"),
             Port::req("key", PortType::Text, "Join key field"),
             Port::opt("how", PortType::Text, "inner|left (default inner)")],
        result_out(), &["data", "table", "join"],
        json!({"key": "id", "how": "left",
               "left": [{"id": 1, "name": "Ali"}, {"id": 2, "name": "Sara"}],
               "right": [{"id": 1, "city": "Kabul"}]}),
        |input| {
            let left = rows_of(input, "left")?;
            let right = rows_of(input, "right")?;
            let key = req_str(input, "key")?;
            let how = opt_str(input, "how", "inner");
            if !["inner", "left"].contains(&how) {
                return Err(SkillError::invalid_input("how must be inner|left"));
            }
            let mut index: HashMap<String, Vec<&Map<String, Value>>> = HashMap::new();
            for row in &right {
                if let Some(k) = row.get(key) {
                    index.entry(k.to_string()).or_default().push(row);
                }
            }
            let mut joined = Vec::new();
            for row in &left {
                let matches = row.get(key)
                    .and_then(|k| index.get(&k.to_string()));
                match matches {
                    Some(matches) => {
                        for other in matches {
                            let mut merged = row.clone();
                            for (field, value) in other.iter() {
                                if field != key {
                                    merged.insert(field.clone(), value.clone());
                                }
                            }
                            joined.push(Value::Object(merged));
                        }
                    }
                    None if how == "left" => joined.push(Value::Object(row.clone())),
                    None => {}
                }
            }
            Ok(json!({"result": {"rows": joined, "row_count": joined.len()}}))
        }));

    v.push(hand("data.table-filter-sort", "Filter and sort table", "data",
        "Filter rows by field/operator/value (eq|ne|gt|gte|lt|lte|contains), then sort by a field and limit.",
        vec![Port::req("rows", PortType::Json, "Array of row objects"),
             Port::opt("field", PortType::Text, "Filter field"),
             Port::opt("op", PortType::Text, "Operator"),
             Port::opt("value", PortType::Json, "Filter value"),
             Port::opt("sort_by", PortType::Text, "Sort field"),
             Port::opt("descending", PortType::Bool, "Sort descending"),
             Port::opt("limit", PortType::Number, "Max rows")],
        result_out(), &["data", "table", "filter", "sort"],
        json!({"field": "amount", "op": "gte", "value": 20, "sort_by": "amount",
               "descending": true,
               "rows": [{"name": "a", "amount": 10}, {"name": "b", "amount": 30},
                        {"name": "c", "amount": 20}]}),
        |input| {
            let rows = rows_of(input, "rows")?;
            let field = opt_str(input, "field", "");
            let op = opt_str(input, "op", "eq");
            let target = input.get("value").cloned().unwrap_or(Value::Null);
            let mut kept: Vec<Map<String, Value>> = rows.into_iter().filter(|row| {
                if field.is_empty() { return true; }
                let Some(value) = row.get(field) else { return false };
                match op {
                    "eq" => *value == target,
                    "ne" => *value != target,
                    "contains" => value.as_str().zip(target.as_str())
                        .map(|(a, b)| a.contains(b)).unwrap_or(false),
                    _ => {
                        let (Some(a), Some(b)) = (value.as_f64(), target.as_f64())
                            else { return false };
                        match op {
                            "gt" => a > b,
                            "gte" => a >= b,
                            "lt" => a < b,
                            "lte" => a <= b,
                            _ => false,
                        }
                    }
                }
            }).collect();
            let sort_by = opt_str(input, "sort_by", "");
            if !sort_by.is_empty() {
                kept.sort_by(|a, b| {
                    let (x, y) = (a.get(sort_by), b.get(sort_by));
                    let order = match (x.and_then(Value::as_f64), y.and_then(Value::as_f64)) {
                        (Some(p), Some(q)) =>
                            p.partial_cmp(&q).unwrap_or(std::cmp::Ordering::Equal),
                        _ => x.map(|v| v.to_string()).unwrap_or_default()
                            .cmp(&y.map(|v| v.to_string()).unwrap_or_default()),
                    };
                    if input.get("descending").and_then(Value::as_bool).unwrap_or(false) {
                        order.reverse()
                    } else {
                        order
                    }
                });
            }
            if let Some(limit) = input.get("limit").and_then(Value::as_f64) {
                kept.truncate(limit.max(0.0) as usize);
            }
            Ok(json!({"result": {"rows": kept, "row_count": kept.len()}}))
        }));

    v.push(hand("data.table-pivot", "Pivot table", "data",
        "Pivot rows into a matrix: distinct row-key values x column-key values, summing a numeric value field.",
        vec![Port::req("rows", PortType::Json, "Array of row objects"),
             Port::req("row_key", PortType::Text, "Row key field"),
             Port::req("column_key", PortType::Text, "Column key field"),
             Port::req("value", PortType::Text, "Numeric value field")],
        result_out(), &["data", "table", "pivot"],
        json!({"row_key": "shop", "column_key": "month", "value": "sales", "rows": [
            {"shop": "A", "month": "Jan", "sales": 10},
            {"shop": "A", "month": "Feb", "sales": 14},
            {"shop": "B", "month": "Jan", "sales": 7}]}),
        |input| {
            let rows = rows_of(input, "rows")?;
            let row_key = req_str(input, "row_key")?;
            let column_key = req_str(input, "column_key")?;
            let value_field = req_str(input, "value")?;
            let label = |row: &Map<String, Value>, field: &str| {
                row.get(field).map(|v| match v {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                }).unwrap_or_else(|| "(missing)".to_string())
            };
            let mut row_labels: Vec<String> = Vec::new();
            let mut column_labels: Vec<String> = Vec::new();
            let mut cells: HashMap<(String, String), f64> = HashMap::new();
            for row in &rows {
                let (r, c) = (label(row, row_key), label(row, column_key));
                if !row_labels.contains(&r) { row_labels.push(r.clone()); }
                if !column_labels.contains(&c) { column_labels.push(c.clone()); }
                *cells.entry((r, c)).or_insert(0.0) +=
                    row.get(value_field).and_then(Value::as_f64).unwrap_or(0.0);
            }
            let matrix: Vec<Value> = row_labels.iter().map(|r| {
                let mut obj = Map::new();
                obj.insert(row_key.to_string(), json!(r));
                let mut total = 0.0;
                for c in &column_labels {
                    let value = cells.get(&(r.clone(), c.clone())).copied().unwrap_or(0.0);
                    total += value;
                    obj.insert(c.clone(), json!(round3(value)));
                }
                obj.insert("total".to_string(), json!(round3(total)));
                Value::Object(obj)
            }).collect();
            Ok(json!({"result": {"columns": column_labels, "rows": matrix}}))
        }));

    v.push(hand("data.unit-convert", "Unit conversion", "data",
        "Convert between length (mm|cm|m|km|in|ft|mi), mass (g|kg|t|oz|lb), temperature (c|f|k), data (b|kb|mb|gb|tb) and time (s|min|h|day) units.",
        vec![Port::req("value", PortType::Number, "Value"),
             Port::req("from", PortType::Text, "From unit"),
             Port::req("to", PortType::Text, "To unit")],
        result_out(), &["data", "unit", "convert"],
        json!({"value": 5, "from": "km", "to": "mi"}),
        |input| {
            let value = req_f64(input, "value")?;
            let from = req_str(input, "from")?.to_lowercase();
            let to = req_str(input, "to")?.to_lowercase();
            let groups: &[(&str, &[(&str, f64)])] = &[
                ("length", &[("mm", 0.001), ("cm", 0.01), ("m", 1.0), ("km", 1000.0),
                             ("in", 0.0254), ("ft", 0.3048), ("mi", 1609.344)]),
                ("mass", &[("g", 0.001), ("kg", 1.0), ("t", 1000.0),
                           ("oz", 0.028349523125), ("lb", 0.45359237)]),
                ("data", &[("b", 1.0), ("kb", 1000.0), ("mb", 1e6), ("gb", 1e9), ("tb", 1e12)]),
                ("time", &[("s", 1.0), ("min", 60.0), ("h", 3600.0), ("day", 86400.0)]),
            ];
            if ["c", "f", "k"].contains(&from.as_str())
                && ["c", "f", "k"].contains(&to.as_str()) {
                let celsius = match from.as_str() {
                    "c" => value,
                    "f" => (value - 32.0) * 5.0 / 9.0,
                    _ => value - 273.15,
                };
                let converted = match to.as_str() {
                    "c" => celsius,
                    "f" => celsius * 9.0 / 5.0 + 32.0,
                    _ => celsius + 273.15,
                };
                return Ok(json!({"result": {"value": round3(converted),
                    "from": from, "to": to, "kind": "temperature"}}));
            }
            for (kind, units) in groups {
                let factor = |unit: &str| units.iter()
                    .find(|(name, _)| *name == unit).map(|(_, f)| *f);
                if let (Some(a), Some(b)) = (factor(&from), factor(&to)) {
                    return Ok(json!({"result": {"value": round3(value * a / b),
                        "from": from, "to": to, "kind": kind}}));
                }
            }
            Err(SkillError::invalid_input(format!(
                "cannot convert {from} to {to} (different or unknown units)")))
        }));

    v.push(hand("data.date-arithmetic", "Date arithmetic", "data",
        "Add days to a date, diff two dates, and report weekday (proleptic Gregorian calendar).",
        vec![Port::req("date", PortType::Text, "Date YYYY-MM-DD"),
             Port::opt("add_days", PortType::Number, "Days to add"),
             Port::opt("other", PortType::Text, "Second date for diff")],
        result_out(), &["data", "date", "calendar"],
        json!({"date": "2026-12-22", "add_days": 10, "other": "2027-01-01"}),
        |input| {
            let (y, m, d) = parse_date(req_str(input, "date")?)?;
            let days = days_from_civil(y, m, d);
            let add = opt_f64(input, "add_days", 0.0) as i64;
            let (ry, rm, rd) = civil_from_days(days + add);
            let mut result = json!({
                "date": fmt_date(y, m, d),
                "weekday": WEEKDAYS[days.rem_euclid(7) as usize],
                "result_date": fmt_date(ry, rm, rd),
                "result_weekday": WEEKDAYS[(days + add).rem_euclid(7) as usize],
            });
            if let Some(other) = input.get("other").and_then(Value::as_str) {
                let (oy, om, od) = parse_date(other)?;
                result["diff_days"] = json!(days_from_civil(oy, om, od) - days);
            }
            Ok(json!({"result": result}))
        }));

    v.push(hand("time.business-days", "Business day arithmetic", "timing",
        "Add business days (skipping weekends and optional holidays list) to a date, and count business days between two dates.",
        vec![Port::req("date", PortType::Text, "Start date YYYY-MM-DD"),
             Port::opt("add", PortType::Number, "Business days to add"),
             Port::opt("holidays", PortType::Json, "Holiday dates [YYYY-MM-DD]"),
             Port::opt("other", PortType::Text, "End date for counting")],
        result_out(), &["time", "business", "calendar"],
        json!({"date": "2026-12-24", "add": 3, "holidays": ["2026-12-25"]}),
        |input| {
            let (y, m, d) = parse_date(req_str(input, "date")?)?;
            let holidays: HashSet<i64> = input.get("holidays")
                .and_then(Value::as_array)
                .map(|items| items.iter().filter_map(|h| h.as_str())
                    .filter_map(|h| parse_date(h).ok())
                    .map(|(hy, hm, hd)| days_from_civil(hy, hm, hd)).collect())
                .unwrap_or_default();
            let is_business = |days: i64| {
                // Epoch day 0 Thursday; weekend = Saturday/Sunday.
                let weekday = days.rem_euclid(7); // 0 Thu,1 Fri,2 Sat,3 Sun,4 Mon,5 Tue,6 Wed
                weekday != 2 && weekday != 3 && !holidays.contains(&days)
            };
            let start = days_from_civil(y, m, d);
            let add = opt_f64(input, "add", 0.0) as i64;
            let step = if add >= 0 { 1 } else { -1 };
            let mut remaining = add.abs();
            let mut current = start;
            while remaining > 0 {
                current += step;
                if is_business(current) {
                    remaining -= 1;
                }
            }
            let (ry, rm, rd) = civil_from_days(current);
            let mut result = json!({"date": fmt_date(y, m, d),
                "result_date": fmt_date(ry, rm, rd),
                "result_weekday": WEEKDAYS[current.rem_euclid(7) as usize]});
            if let Some(other) = input.get("other").and_then(Value::as_str) {
                let (oy, om, od) = parse_date(other)?;
                let end = days_from_civil(oy, om, od);
                let (lo, hi) = if start <= end { (start, end) } else { (end, start) };
                let count = (lo + 1..=hi).filter(|day| is_business(*day)).count() as i64;
                result["business_days_between"] =
                    json!(if start <= end { count } else { -count });
            }
            Ok(json!({"result": result}))
        }));

    v.push(hand("data.hex-codec", "Hex encode and decode", "data",
        "Encode text to hex or decode hex to text (mode encode|decode).",
        vec![Port::req("text", PortType::Text, "Text or hex"),
             Port::opt("mode", PortType::Text, "encode|decode")],
        result_out(), &["data", "hex", "codec"],
        json!({"text": "shop", "mode": "encode"}),
        |input| {
            let text = req_str(input, "text")?;
            let mode = opt_str(input, "mode", "encode");
            let out = match mode {
                "encode" => text.bytes().map(|b| format!("{b:02x}")).collect::<String>(),
                "decode" => {
                    let clean: String = text.chars()
                        .filter(|c| !c.is_whitespace()).collect();
                    if clean.len() % 2 != 0 {
                        return Err(SkillError::invalid_input("hex length must be even"));
                    }
                    let bytes: Result<Vec<u8>, _> = (0..clean.len()).step_by(2)
                        .map(|i| u8::from_str_radix(&clean[i..i + 2], 16)).collect();
                    let bytes = bytes.map_err(|_| SkillError::invalid_input("bad hex"))?;
                    String::from_utf8(bytes)
                        .map_err(|_| SkillError::invalid_input("hex is not valid UTF-8 text"))?
                }
                other => return Err(SkillError::invalid_input(
                    format!("mode must be encode|decode, got '{other}'"))),
            };
            Ok(json!({"result": {"text": out, "mode": mode}}))
        }));

    v.push(hand("data.base32-codec", "Base32 encode and decode", "data",
        "RFC 4648 base32 encode/decode of text (mode encode|decode).",
        vec![Port::req("text", PortType::Text, "Text or base32"),
             Port::opt("mode", PortType::Text, "encode|decode")],
        result_out(), &["data", "base32", "codec"],
        json!({"text": "shop", "mode": "encode"}),
        |input| {
            const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
            let text = req_str(input, "text")?;
            let mode = opt_str(input, "mode", "encode");
            let out = match mode {
                "encode" => {
                    let mut encoded = String::new();
                    for chunk in text.as_bytes().chunks(5) {
                        let mut buffer = [0u8; 5];
                        buffer[..chunk.len()].copy_from_slice(chunk);
                        let bits = u64::from_be_bytes(
                            [0, 0, 0, buffer[0], buffer[1], buffer[2], buffer[3], buffer[4]]);
                        let chars = match chunk.len() {
                            1 => 2, 2 => 4, 3 => 5, 4 => 7, _ => 8,
                        };
                        for i in 0..8 {
                            if i < chars {
                                encoded.push(ALPHABET
                                    [((bits >> (35 - i * 5)) & 31) as usize] as char);
                            } else {
                                encoded.push('=');
                            }
                        }
                    }
                    encoded
                }
                "decode" => {
                    let clean: String = text.chars()
                        .filter(|c| *c != '=' && !c.is_whitespace())
                        .collect::<String>().to_uppercase();
                    let mut bytes = Vec::new();
                    for chunk in clean.as_bytes().chunks(8) {
                        let mut bits: u64 = 0;
                        for (i, c) in chunk.iter().enumerate() {
                            let value = ALPHABET.iter().position(|a| a == c)
                                .ok_or_else(|| SkillError::invalid_input("bad base32"))?;
                            bits |= (value as u64) << (35 - i * 5);
                        }
                        let byte_count = match chunk.len() {
                            2 => 1, 4 => 2, 5 => 3, 7 => 4, 8 => 5,
                            _ => return Err(SkillError::invalid_input("bad base32 length")),
                        };
                        for i in 0..byte_count {
                            bytes.push((bits >> (32 - i * 8)) as u8);
                        }
                    }
                    String::from_utf8(bytes)
                        .map_err(|_| SkillError::invalid_input("base32 is not UTF-8 text"))?
                }
                other => return Err(SkillError::invalid_input(
                    format!("mode must be encode|decode, got '{other}'"))),
            };
            Ok(json!({"result": {"text": out, "mode": mode}}))
        }));

    // -- math / finance / geo ---------------------------------------------
    v.push(hand("math.expression", "Evaluate math expression", "data/math",
        "Safely evaluate an arithmetic expression (+ - * / % ^, parentheses, sqrt/abs/floor/ceil/round/min/max, pi, e). No code execution.",
        vec![Port::req("expression", PortType::Text, "Expression")],
        result_out(), &["math", "expression", "calculator"],
        json!({"expression": "(12 + 8) * sqrt(9) / 4"}),
        |input| {
            let expression = req_str(input, "expression")?;
            let tokens: Vec<char> = expression.chars()
                .filter(|c| !c.is_whitespace()).collect();
            struct Parser<'a> { tokens: &'a [char], pos: usize }
            impl Parser<'_> {
                fn peek(&self) -> Option<char> { self.tokens.get(self.pos).copied() }
                fn eat(&mut self, c: char) -> bool {
                    if self.peek() == Some(c) { self.pos += 1; true } else { false }
                }
                fn expr(&mut self) -> Result<f64, SkillError> {
                    let mut value = self.term()?;
                    loop {
                        if self.eat('+') { value += self.term()?; }
                        else if self.eat('-') { value -= self.term()?; }
                        else { return Ok(value); }
                    }
                }
                fn term(&mut self) -> Result<f64, SkillError> {
                    let mut value = self.power()?;
                    loop {
                        if self.eat('*') { value *= self.power()?; }
                        else if self.eat('/') {
                            let divisor = self.power()?;
                            if divisor == 0.0 {
                                return Err(SkillError::invalid_input("division by zero"));
                            }
                            value /= divisor;
                        } else if self.eat('%') { value %= self.power()?; }
                        else { return Ok(value); }
                    }
                }
                fn power(&mut self) -> Result<f64, SkillError> {
                    let base = self.atom()?;
                    if self.eat('^') {
                        Ok(base.powf(self.power()?))
                    } else {
                        Ok(base)
                    }
                }
                fn atom(&mut self) -> Result<f64, SkillError> {
                    if self.eat('-') { return Ok(-self.atom()?); }
                    if self.eat('(') {
                        let value = self.expr()?;
                        if !self.eat(')') {
                            return Err(SkillError::invalid_input("missing closing parenthesis"));
                        }
                        return Ok(value);
                    }
                    let start = self.pos;
                    while self.peek().map(|c| c.is_ascii_alphabetic()).unwrap_or(false) {
                        self.pos += 1;
                    }
                    if self.pos > start {
                        let name: String = self.tokens[start..self.pos].iter().collect();
                        match name.as_str() {
                            "pi" => return Ok(std::f64::consts::PI),
                            "e" => return Ok(std::f64::consts::E),
                            _ => {}
                        }
                        if !self.eat('(') {
                            return Err(SkillError::invalid_input(
                                format!("unknown name '{name}'")));
                        }
                        let mut args = vec![self.expr()?];
                        while self.eat(',') {
                            args.push(self.expr()?);
                        }
                        if !self.eat(')') {
                            return Err(SkillError::invalid_input("missing closing parenthesis"));
                        }
                        return match name.as_str() {
                            "sqrt" => Ok(args[0].sqrt()),
                            "abs" => Ok(args[0].abs()),
                            "floor" => Ok(args[0].floor()),
                            "ceil" => Ok(args[0].ceil()),
                            "round" => Ok(args[0].round()),
                            "min" => Ok(args.iter().cloned().fold(f64::MAX, f64::min)),
                            "max" => Ok(args.iter().cloned().fold(f64::MIN, f64::max)),
                            _ => Err(SkillError::invalid_input(
                                format!("unknown function '{name}'"))),
                        };
                    }
                    let start = self.pos;
                    while self.peek()
                        .map(|c| c.is_ascii_digit() || c == '.').unwrap_or(false) {
                        self.pos += 1;
                    }
                    if self.pos == start {
                        return Err(SkillError::invalid_input("expected a number"));
                    }
                    self.tokens[start..self.pos].iter().collect::<String>()
                        .parse::<f64>()
                        .map_err(|_| SkillError::invalid_input("bad number"))
                }
            }
            let mut parser = Parser { tokens: &tokens, pos: 0 };
            let value = parser.expr()?;
            if parser.pos != tokens.len() {
                return Err(SkillError::invalid_input("trailing characters in expression"));
            }
            if !value.is_finite() {
                return Err(SkillError::invalid_input("result is not finite"));
            }
            Ok(json!({"result": {"value": round3(value), "expression": expression}}))
        }));

    v.push(hand("finance.loan", "Loan amortization", "data/finance",
        "Monthly payment, total interest and amortization schedule (capped rows) for a fixed-rate loan.",
        vec![Port::req("principal", PortType::Number, "Loan principal"),
             Port::req("annual_rate_percent", PortType::Number, "Annual rate %"),
             Port::req("months", PortType::Number, "Term in months")],
        result_out(), &["finance", "loan", "amortization"],
        json!({"principal": 100000, "annual_rate_percent": 12, "months": 12}),
        |input| {
            let principal = req_f64(input, "principal")?;
            let rate = req_f64(input, "annual_rate_percent")? / 100.0 / 12.0;
            let months = req_f64(input, "months")?;
            if principal <= 0.0 || months < 1.0 || months > 600.0 || rate < 0.0 {
                return Err(SkillError::invalid_input(
                    "principal > 0, months 1..600, rate >= 0 required"));
            }
            let months = months as usize;
            let payment = if rate == 0.0 {
                principal / months as f64
            } else {
                principal * rate / (1.0 - (1.0 + rate).powi(-(months as i32)))
            };
            let mut balance = principal;
            let mut schedule = Vec::new();
            let mut total_interest = 0.0;
            for month in 1..=months {
                let interest = balance * rate;
                let principal_part = (payment - interest).min(balance);
                balance = (balance - principal_part).max(0.0);
                total_interest += interest;
                if schedule.len() < 60 || month == months {
                    schedule.push(json!({"month": month,
                        "payment": round3(principal_part + interest),
                        "interest": round3(interest),
                        "principal": round3(principal_part),
                        "balance": round3(balance)}));
                }
            }
            Ok(json!({"result": {"monthly_payment": round3(payment),
                "total_interest": round3(total_interest),
                "total_paid": round3(principal + total_interest),
                "schedule": schedule,
                "schedule_truncated": months > 61}}))
        }));

    v.push(hand("finance.compound", "Compound growth", "data/finance",
        "Future value with compound interest and optional monthly contribution, with yearly balances.",
        vec![Port::req("principal", PortType::Number, "Starting amount"),
             Port::req("annual_rate_percent", PortType::Number, "Annual rate %"),
             Port::req("years", PortType::Number, "Years"),
             Port::opt("monthly_contribution", PortType::Number, "Monthly contribution")],
        result_out(), &["finance", "compound", "savings"],
        json!({"principal": 10000, "annual_rate_percent": 8, "years": 5,
               "monthly_contribution": 100}),
        |input| {
            let principal = req_f64(input, "principal")?;
            let rate = req_f64(input, "annual_rate_percent")? / 100.0 / 12.0;
            let years = req_f64(input, "years")?;
            if principal < 0.0 || !(0.0..=100.0).contains(&years) {
                return Err(SkillError::invalid_input("principal >= 0, years 0..100"));
            }
            let contribution = opt_f64(input, "monthly_contribution", 0.0);
            let mut balance = principal;
            let mut yearly = Vec::new();
            for month in 1..=(years * 12.0).round() as usize {
                balance = balance * (1.0 + rate) + contribution;
                if month % 12 == 0 {
                    yearly.push(json!({"year": month / 12, "balance": round3(balance)}));
                }
            }
            let contributed = principal + contribution * (years * 12.0).round();
            Ok(json!({"result": {"future_value": round3(balance),
                "contributed": round3(contributed),
                "growth": round3(balance - contributed), "yearly": yearly}}))
        }));

    v.push(hand("geo.distance-bearing", "Distance and bearing", "data/geo",
        "Haversine distance, initial bearing and midpoint between two lat/lon points.",
        vec![Port::req("from", PortType::Json, "{lat, lon}"),
             Port::req("to", PortType::Json, "{lat, lon}")],
        result_out(), &["geo", "distance", "bearing"],
        json!({"from": {"lat": 34.53, "lon": 69.17}, "to": {"lat": 34.43, "lon": 70.45}}),
        |input| {
            let point = |field: &str| -> Result<(f64, f64), SkillError> {
                let obj = input.get(field).and_then(Value::as_object)
                    .ok_or_else(|| SkillError::invalid_input(format!("{field} {{lat,lon}} required")))?;
                let lat = obj.get("lat").and_then(Value::as_f64)
                    .ok_or_else(|| SkillError::invalid_input("lat required"))?;
                let lon = obj.get("lon").and_then(Value::as_f64)
                    .ok_or_else(|| SkillError::invalid_input("lon required"))?;
                if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
                    return Err(SkillError::invalid_input("lat/lon out of range"));
                }
                Ok((lat, lon))
            };
            let (lat1, lon1) = point("from")?;
            let (lat2, lon2) = point("to")?;
            let (p1, p2) = (lat1.to_radians(), lat2.to_radians());
            let dl = (lon2 - lon1).to_radians();
            let y = dl.sin() * p2.cos();
            let x = p1.cos() * p2.sin() - p1.sin() * p2.cos() * dl.cos();
            let bearing = (y.atan2(x).to_degrees() + 360.0) % 360.0;
            let bx = p2.cos() * dl.cos();
            let by = p2.cos() * dl.sin();
            let mid_lat = (p1.sin() + p2.sin())
                .atan2(((p1.cos() + bx).powi(2) + by.powi(2)).sqrt());
            let mid_lon = lon1.to_radians() + by.atan2(p1.cos() + bx);
            Ok(json!({"result": {
                "distance_km": round3(haversine_km(lat1, lon1, lat2, lon2)),
                "bearing_deg": round3(bearing),
                "midpoint": {"lat": round3(mid_lat.to_degrees()),
                             "lon": round3(mid_lon.to_degrees())}}}))
        }));

    v.push(hand("geo.coordinate-convert", "Coordinate format conversion", "data/geo",
        "Convert decimal degrees to degrees/minutes/seconds and back for lat/lon.",
        vec![Port::req("lat", PortType::Number, "Latitude decimal"),
             Port::req("lon", PortType::Number, "Longitude decimal")],
        result_out(), &["geo", "coordinate", "dms"],
        json!({"lat": 34.5289, "lon": 69.1723}),
        |input| {
            let lat = req_f64(input, "lat")?;
            let lon = req_f64(input, "lon")?;
            if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
                return Err(SkillError::invalid_input("lat/lon out of range"));
            }
            let dms = |value: f64, positive: &str, negative: &str| {
                let hemisphere = if value >= 0.0 { positive } else { negative };
                let abs = value.abs();
                let degrees = abs.floor();
                let minutes_full = (abs - degrees) * 60.0;
                let minutes = minutes_full.floor();
                let seconds = (minutes_full - minutes) * 60.0;
                json!({"degrees": degrees, "minutes": minutes,
                    "seconds": round3(seconds), "hemisphere": hemisphere,
                    "text": format!("{} {}' {:.2}\" {}", degrees, minutes, seconds, hemisphere)})
            };
            Ok(json!({"result": {"lat": dms(lat, "N", "S"), "lon": dms(lon, "E", "W")}}))
        }));

    v.push(hand("stats.zscore", "Z-scores and percentiles", "data/stats",
        "Z-score and percentile rank for each value in a numeric array.",
        vec![Port::req("values", PortType::Json, "Array of numbers")],
        result_out(), &["stats", "zscore", "percentile"],
        json!({"values": [10, 12, 12, 15, 20, 25]}),
        |input| {
            let items = req_arr(input, "values")?;
            let values: Vec<f64> = items.iter().filter_map(Value::as_f64).collect();
            if values.len() != items.len() || values.len() < 2 {
                return Err(SkillError::invalid_input("values must be at least 2 numbers"));
            }
            let mean = values.iter().sum::<f64>() / values.len() as f64;
            let variance = values.iter()
                .map(|v| (v - mean).powi(2)).sum::<f64>() / values.len() as f64;
            let std = variance.sqrt();
            let out: Vec<Value> = values.iter().map(|v| {
                let below = values.iter().filter(|other| *other < v).count();
                let equal = values.iter().filter(|other| *other == v).count();
                json!({"value": v,
                    "zscore": if std == 0.0 { 0.0 } else { round3((v - mean) / std) },
                    "percentile": round3(
                        (below as f64 + 0.5 * equal as f64) / values.len() as f64 * 100.0)})
            }).collect();
            Ok(json!({"result": {"mean": round3(mean), "std_dev": round3(std),
                "values": out}}))
        }));

    // -- media (native engines slice) --------------------------------------
    let sample_ppm = {
        let mut bytes = b"P6\n4 2\n255\n".to_vec();
        bytes.extend_from_slice(&[255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255,
                                  0, 0, 0, 128, 128, 128, 255, 255, 0, 0, 255, 255]);
        base64_encode(&bytes)
    };
    v.push(hand("image.png-encode-native", "Encode PNG natively", "media/content-generator",
        "Native: decode a PPM/BMP image (base64) and encode it as a valid PNG (stored-deflate, larger files) returned as base64. PNG decoding stays engine-driven.",
        vec![Port::req("image_base64", PortType::Text, "PPM/BMP image, base64")],
        vec![Port::req("png_base64", PortType::Text, "PNG image, base64"),
             Port::req("report", PortType::Json, "Size report")],
        &["image", "png", "encode", "native"],
        json!({"image_base64": sample_ppm.clone()}),
        |input| {
            let bytes = base64_decode(req_str(input, "image_base64")?).ok_or_else(|| SkillError::invalid_input("invalid base64 input"))?;
            let image = unified_engines::image::parse_image(&bytes)
                .map_err(|e| SkillError::invalid_input(e.message))?;
            let png = unified_engines::image::encode_png(&image)
                .map_err(|e| SkillError::invalid_input(e.message))?;
            Ok(json!({"png_base64": base64_encode(&png),
                "report": {"width": image.width, "height": image.height,
                           "png_bytes": png.len(), "encoding": "stored-deflate"}}))
        }));

    v.push(hand("image.histogram-native", "Image histogram natively", "media/effects-color-audio",
        "Native: per-channel histogram summary (mean, min, max, clipped counts, 16-bin distribution) of a PPM/BMP image (base64).",
        vec![Port::req("image_base64", PortType::Text, "PPM/BMP image, base64")],
        result_out(), &["image", "histogram", "native"],
        json!({"image_base64": sample_ppm.clone()}),
        |input| {
            let bytes = base64_decode(req_str(input, "image_base64")?).ok_or_else(|| SkillError::invalid_input("invalid base64 input"))?;
            let image = unified_engines::image::parse_image(&bytes)
                .map_err(|e| SkillError::invalid_input(e.message))?;
            let hist = unified_engines::image::histogram(&image);
            let channels: Vec<Value> = ["red", "green", "blue"].iter().enumerate()
                .map(|(c, name)| {
                    let total: u32 = hist[c].iter().sum();
                    let mean = hist[c].iter().enumerate()
                        .map(|(value, count)| value as f64 * *count as f64).sum::<f64>()
                        / total.max(1) as f64;
                    let bins: Vec<u32> = (0..16)
                        .map(|bin| hist[c][bin * 16..bin * 16 + 16].iter().sum()).collect();
                    json!({"channel": name, "mean": round3(mean),
                        "clipped_black": hist[c][0], "clipped_white": hist[c][255],
                        "bins16": bins})
                }).collect();
            Ok(json!({"result": {"width": image.width, "height": image.height,
                "channels": channels}}))
        }));

    v.push(hand("image.palette-native", "Extract image palette natively", "media/effects-color-audio",
        "Native: dominant colours (hex + share) of a PPM/BMP image (base64) by colour quantization.",
        vec![Port::req("image_base64", PortType::Text, "PPM/BMP image, base64"),
             Port::opt("limit", PortType::Number, "Colours to return (default 5)")],
        result_out(), &["image", "palette", "color", "native"],
        json!({"image_base64": sample_ppm.clone(), "limit": 4}),
        |input| {
            let bytes = base64_decode(req_str(input, "image_base64")?).ok_or_else(|| SkillError::invalid_input("invalid base64 input"))?;
            let image = unified_engines::image::parse_image(&bytes)
                .map_err(|e| SkillError::invalid_input(e.message))?;
            let limit = opt_f64(input, "limit", 5.0).clamp(1.0, 32.0) as usize;
            let total = image.pixels.len().max(1) as f64;
            let colors: Vec<Value> = unified_engines::image::palette(&image, limit)
                .iter().map(|(rgb, count)| json!({
                    "hex": format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2]),
                    "rgb": rgb, "pixels": count,
                    "share": round3(*count as f64 / total)})).collect();
            Ok(json!({"result": {"colors": colors}}))
        }));

    v.push(hand("audio.tone-synthesize", "Synthesize tone WAV", "media/effects-color-audio",
        "Native: synthesize a sine/square/triangle/sawtooth tone WAV (base64) at a frequency, duration and sample rate.",
        vec![Port::req("frequency_hz", PortType::Number, "Frequency 20..20000"),
             Port::opt("duration_s", PortType::Number, "Duration (default 0.5)"),
             Port::opt("waveform", PortType::Text, "sine|square|triangle|sawtooth"),
             Port::opt("sample_rate", PortType::Number, "Sample rate (default 8000)")],
        vec![Port::req("wav_base64", PortType::Text, "WAV audio, base64"),
             Port::req("report", PortType::Json, "Tone report")],
        &["audio", "tone", "synthesize", "wav"],
        json!({"frequency_hz": 440, "duration_s": 0.25, "waveform": "sine"}),
        |input| {
            let frequency = req_f64(input, "frequency_hz")?;
            let duration = opt_f64(input, "duration_s", 0.5);
            let waveform = opt_str(input, "waveform", "sine");
            let rate = opt_f64(input, "sample_rate", 8000.0).clamp(1000.0, 48000.0) as u32;
            let wav = unified_engines::wav::synthesize_tone(
                frequency, duration, rate, waveform, 0.5)
                .map_err(|e| SkillError::invalid_input(e.message))?;
            let bytes = unified_engines::wav::encode_wav_pcm16(&wav);
            Ok(json!({"wav_base64": base64_encode(&bytes),
                "report": {"frequency_hz": frequency, "duration_s": duration,
                           "waveform": waveform, "sample_rate": rate,
                           "frames": wav.frames()}}))
        }));

    v.push(hand("audio.spectrum-native", "WAV spectrum peaks natively", "media/effects-color-audio",
        "Native: dominant frequency peaks of a WAV file (base64) by Hann-windowed DFT over the mono mixdown.",
        vec![Port::req("wav_base64", PortType::Text, "WAV audio, base64"),
             Port::opt("limit", PortType::Number, "Peaks to return (default 5)")],
        result_out(), &["audio", "spectrum", "fft", "native"],
        json!({"wav_base64": base64_encode(&unified_engines::wav::encode_wav_pcm16(
            &unified_engines::wav::synthesize_tone(440.0, 0.25, 8000, "sine", 0.5).unwrap()))}),
        |input| {
            let bytes = base64_decode(req_str(input, "wav_base64")?).ok_or_else(|| SkillError::invalid_input("invalid base64 input"))?;
            let wav = unified_engines::wav::parse_wav(&bytes)
                .map_err(|e| SkillError::invalid_input(e.message))?;
            let limit = opt_f64(input, "limit", 5.0).clamp(1.0, 32.0) as usize;
            let peaks: Vec<Value> = unified_engines::wav::spectrum_peaks(&wav, limit)
                .iter().map(|(freq, mag)| json!({
                    "frequency_hz": round3(*freq), "relative_magnitude": round3(*mag)}))
                .collect();
            Ok(json!({"result": {"peaks": peaks, "sample_rate": wav.sample_rate,
                "duration_s": round3(wav.duration_s())}}))
        }));

    v.push(hand("subtitle.reading-rate", "Subtitle reading rate check", "media/speech-captions",
        "Check subtitle cues against a characters-per-second limit; flag fast cues and suggest minimum durations.",
        vec![Port::req("cues", PortType::Cues, "Cues [{start,end,text}]"),
             Port::opt("max_cps", PortType::Number, "Max chars/second (default 20)")],
        result_out(), &["subtitle", "reading", "cps", "qc"],
        json!({"cues": [{"start": 0, "end": 1, "text": "This cue is far too fast to read comfortably"},
                        {"start": 2, "end": 5, "text": "This one is fine"}],
               "max_cps": 20}),
        |input| {
            let cues = cues_from_value(input.get("cues").unwrap_or(&Value::Null))?;
            let max_cps = opt_f64(input, "max_cps", 20.0).clamp(5.0, 60.0);
            let mut flagged = Vec::new();
            for (i, (start, end, text)) in cues.iter().enumerate() {
                let chars = text.chars().count() as f64;
                let cps = chars / (end - start);
                if cps > max_cps {
                    flagged.push(json!({"index": i, "start": round3(*start),
                        "cps": round3(cps), "chars": chars,
                        "min_duration_s": round3(chars / max_cps), "text": text}));
                }
            }
            Ok(json!({"result": {"cue_count": cues.len(), "max_cps": max_cps,
                "flagged_count": flagged.len(), "flagged": flagged}}))
        }));

    // -- section helpers ---------------------------------------------------
    v.push(hand("news.cluster-headlines", "Cluster similar headlines", "news",
        "Cluster headlines by shared significant words (Jaccard similarity) so near-duplicate stories group together.",
        vec![Port::req("headlines", PortType::Json, "Array of headline strings"),
             Port::opt("threshold", PortType::Number, "Similarity 0..1 (default 0.4)")],
        result_out(), &["news", "headline", "cluster"],
        json!({"headlines": ["Road to Kabul reopens after snow",
                             "Kabul road reopens after heavy snow",
                             "Shop prices rise in the market"]}),
        |input| {
            let items = req_arr(input, "headlines")?;
            let headlines: Vec<String> = items.iter()
                .filter_map(|h| h.as_str().map(|s| s.to_string())).collect();
            if headlines.len() != items.len() || headlines.is_empty() {
                return Err(SkillError::invalid_input("headlines must be non-empty strings"));
            }
            let threshold = opt_f64(input, "threshold", 0.4).clamp(0.05, 1.0);
            let stop = ["the", "a", "an", "to", "of", "in", "on", "after", "and", "is"];
            let sets: Vec<HashSet<String>> = headlines.iter().map(|h| {
                words_of(h).into_iter().filter(|w| !stop.contains(&w.as_str())).collect()
            }).collect();
            let mut assigned = vec![false; headlines.len()];
            let mut clusters = Vec::new();
            for i in 0..headlines.len() {
                if assigned[i] { continue; }
                assigned[i] = true;
                let mut cluster = vec![headlines[i].clone()];
                for j in i + 1..headlines.len() {
                    if assigned[j] { continue; }
                    let intersection = sets[i].intersection(&sets[j]).count() as f64;
                    let union = sets[i].union(&sets[j]).count() as f64;
                    if union > 0.0 && intersection / union >= threshold {
                        assigned[j] = true;
                        cluster.push(headlines[j].clone());
                    }
                }
                clusters.push(json!({"representative": cluster[0], "headlines": cluster}));
            }
            Ok(json!({"result": {"cluster_count": clusters.len(), "clusters": clusters}}))
        }));

    v.push(hand("scanner.subnet-split", "Split subnet", "scanner",
        "Split a CIDR network into equal subnets of a longer prefix, listing network/broadcast/usable range for each.",
        vec![Port::req("cidr", PortType::Text, "Network CIDR, e.g. 192.168.0.0/24"),
             Port::req("new_prefix", PortType::Number, "New prefix length")],
        result_out(), &["scanner", "subnet", "cidr", "network"],
        json!({"cidr": "192.168.0.0/24", "new_prefix": 26}),
        |input| {
            let cidr = req_str(input, "cidr")?;
            let (addr, prefix) = cidr.split_once('/')
                .ok_or_else(|| SkillError::invalid_input("cidr must be a.b.c.d/prefix"))?;
            let prefix: u32 = prefix.parse()
                .map_err(|_| SkillError::invalid_input("bad prefix"))?;
            let new_prefix = req_f64(input, "new_prefix")? as u32;
            if prefix > 32 || new_prefix <= prefix || new_prefix > 30 {
                return Err(SkillError::invalid_input(
                    "new_prefix must be greater than the network prefix and at most 30"));
            }
            let octets: Vec<u32> = addr.split('.')
                .map(|p| p.parse::<u32>().map_err(|_| SkillError::invalid_input("bad address")))
                .collect::<Result<_, _>>()?;
            if octets.len() != 4 || octets.iter().any(|o| *o > 255) {
                return Err(SkillError::invalid_input("bad IPv4 address"));
            }
            let ip = (octets[0] << 24) | (octets[1] << 16) | (octets[2] << 8) | octets[3];
            let mask = if prefix == 0 { 0 } else { u32::MAX << (32 - prefix) };
            let network = ip & mask;
            let count = 1usize << (new_prefix - prefix);
            if count > 1024 {
                return Err(SkillError::invalid_input("refusing to list more than 1024 subnets"));
            }
            let size = 1u32 << (32 - new_prefix);
            let fmt = |value: u32| format!("{}.{}.{}.{}",
                value >> 24, (value >> 16) & 255, (value >> 8) & 255, value & 255);
            let subnets: Vec<Value> = (0..count).map(|i| {
                let base = network + i as u32 * size;
                json!({"cidr": format!("{}/{new_prefix}", fmt(base)),
                    "network": fmt(base), "broadcast": fmt(base + size - 1),
                    "first_usable": fmt(base + 1), "last_usable": fmt(base + size - 2),
                    "usable_hosts": size - 2})
            }).collect();
            Ok(json!({"result": {"subnet_count": count, "subnets": subnets}}))
        }));

    v.push(hand("core.log-parse", "Parse log lines", "core",
        "Parse log text: count lines by level (ERROR/WARN/INFO/DEBUG), collect error messages and the time span when timestamps are present.",
        text_in(), result_out(), &["core", "log", "parse"],
        json!({"text": "2026-12-22T09:00:01 INFO started\n2026-12-22T09:01:00 WARN slow disk\n2026-12-22T09:02:00 ERROR render failed\n2026-12-22T09:03:00 INFO done"}),
        |input| {
            let text = req_str(input, "text")?;
            let mut counts: BTreeMap<String, usize> = BTreeMap::new();
            let mut errors = Vec::new();
            let mut timestamps = Vec::new();
            for line in text.lines() {
                if line.trim().is_empty() { continue; }
                let level = ["ERROR", "WARN", "WARNING", "INFO", "DEBUG", "TRACE"]
                    .iter().find(|level| line.contains(**level))
                    .map(|level| if *level == "WARNING" { "WARN" } else { level })
                    .unwrap_or("OTHER");
                *counts.entry(level.to_string()).or_insert(0) += 1;
                if level == "ERROR" {
                    errors.push(line.trim().to_string());
                }
                if let Some(first) = line.split_whitespace().next() {
                    if first.len() >= 19 && first.as_bytes().get(4) == Some(&b'-') {
                        timestamps.push(first.to_string());
                    }
                }
            }
            Ok(json!({"result": {"line_count": counts.values().sum::<usize>(),
                "by_level": counts, "errors": errors,
                "first_timestamp": timestamps.first().cloned().unwrap_or_default(),
                "last_timestamp": timestamps.last().cloned().unwrap_or_default()}}))
        }));

    v
}

/// Every wave-13 native skill: converted seeds + new hand-written.
pub fn wave13_skills() -> Vec<Arc<dyn Skill>> {
    let mut out = converted_skills_wave13();
    out.extend(depth13_skills());
    out
}
