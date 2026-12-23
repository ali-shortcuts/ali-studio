//! Wave 15 templated variant families. Same honesty rule as
//! waves 11-14: every cell is a real executable native skill whose
//! artifact encodes the grid axes (computed progress-bar SVG,
//! badge SVG, waveform-bars SVG), the suite executes every
//! variant, and per-family outputs are proven all-distinct.
//! Presets are things a user actually picks: a progress position
//! and fill, a badge shape and palette, a waveform style.

use crate::native::{descriptor, round3, xml_escape};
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

const PALETTES: &[(&str, &str, &str)] = &[
    ("ocean", "#0369a1", "#e0f2fe"),
    ("sunset", "#dc2626", "#fee2e2"),
    ("forest", "#166534", "#dcfce7"),
    ("royal", "#6d28d9", "#ede9fe"),
    ("amber", "#b45309", "#fef3c7"),
    ("slate", "#334155", "#e2e8f0"),
];

/// Progress bars: position x palette x percent (0..100 step 10).
/// 3 x 6 x 11 = 198 computed SVGs.
fn progress_bars() -> Vec<Arc<dyn Skill>> {
    let positions = ["bottom", "top", "center"];
    let mut out = Vec::new();
    for position in positions {
        for (palette_name, dark, light) in PALETTES {
            for percent in (0..=100).step_by(10) {
                let id = format!("overlay.progress-bar.{position}-{palette_name}-p{percent}");
                let d = descriptor(
                    &id,
                    &format!("Progress bar {position} ({palette_name}, {percent}%)"),
                    "media/effects-color-audio",
                    &format!(
                        "Computed progress-bar SVG at {position} in the {palette_name} \
                         palette filled to {percent} percent. Optional input label \
                         sets the text."),
                    vec![Port::opt("label", PortType::Text, "Label text")],
                    vec![Port::req("svg", PortType::Svg, "Progress-bar SVG"),
                         Port::req("applied", PortType::Json, "Preset parameters")],
                    &["overlay", "progress-bar", "svg", palette_name],
                    json!({}),
                );
                let (dark, light) = (dark.to_string(), light.to_string());
                out.push(variant(d, "progress-bar-svg", move |input| {
                    let label = input.get("label").and_then(Value::as_str)
                        .unwrap_or("Progress");
                    let (w, h) = (1280.0f64, 720.0f64);
                    let bar_w = w * 0.8;
                    let bar_h = 28.0;
                    let x = (w - bar_w) / 2.0;
                    let y = match position {
                        "top" => h * 0.08,
                        "center" => (h - bar_h) / 2.0,
                        _ => h - bar_h - h * 0.08,
                    };
                    let fill_w = bar_w * percent as f64 / 100.0;
                    let svg = format!(
                        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1280\" height=\"720\" viewBox=\"0 0 1280 720\">\
                         <rect x=\"{x:.0}\" y=\"{y:.0}\" width=\"{bar_w:.0}\" height=\"{bar_h:.0}\" rx=\"14\" fill=\"{light}\"/>\
                         <rect x=\"{x:.0}\" y=\"{y:.0}\" width=\"{fill_w:.0}\" height=\"{bar_h:.0}\" rx=\"14\" fill=\"{dark}\"/>\
                         <text x=\"640\" y=\"{:.0}\" font-family=\"Arial\" font-size=\"30\" font-weight=\"bold\" fill=\"{dark}\" text-anchor=\"middle\">{} {percent}%</text></svg>",
                        y - 16.0, xml_escape(label));
                    Ok(json!({"svg": svg, "applied": {
                        "position": position, "palette": palette_name,
                        "percent": percent, "fill_width_px": round3(fill_w)}}))
                }));
            }
        }
    }
    out
}

/// Badges: shape x palette x size x border. 4 x 6 x 3 x 2 = 144
/// computed SVGs.
fn badges() -> Vec<Arc<dyn Skill>> {
    let shapes = ["pill", "rect", "circle", "ribbon"];
    let sizes: &[(&str, f64)] = &[("small", 0.7), ("medium", 1.0), ("large", 1.4)];
    let borders = ["plain", "outlined"];
    let mut out = Vec::new();
    for shape in shapes {
        for (palette_name, dark, light) in PALETTES {
            for (size_name, scale) in sizes {
                for border in borders {
                    let id = format!("overlay.badge.{shape}-{palette_name}-{size_name}-{border}");
                    let d = descriptor(
                        &id,
                        &format!("Badge {shape} ({palette_name}, {size_name}, {border})"),
                        "media/effects-color-audio",
                        &format!(
                            "Computed {shape} badge SVG in the {palette_name} palette, \
                             {size_name} size, {border} border. Optional input text \
                             sets the badge text."),
                        vec![Port::opt("text", PortType::Text, "Badge text")],
                        vec![Port::req("svg", PortType::Svg, "Badge SVG"),
                             Port::req("applied", PortType::Json, "Preset parameters")],
                        &["overlay", "badge", "svg", palette_name],
                        json!({}),
                    );
                    let (dark, light) = (dark.to_string(), light.to_string());
                    out.push(variant(d, "badge-svg", move |input| {
                        let text = input.get("text").and_then(Value::as_str)
                            .unwrap_or("NEW");
                        let w = 320.0 * scale;
                        let h = 120.0 * scale;
                        let stroke = if border == "outlined" {
                            format!(" stroke=\"{light}\" stroke-width=\"{:.0}\"", 6.0 * scale)
                        } else {
                            String::new()
                        };
                        let body = match shape {
                            "circle" => format!(
                                "<circle cx=\"{:.0}\" cy=\"{:.0}\" r=\"{:.0}\" fill=\"{dark}\"{stroke}/>",
                                w / 2.0, h / 2.0, h / 2.0),
                            "ribbon" => format!(
                                "<polygon points=\"0,0 {w:.0},0 {:.0},{:.0} {w:.0},{h:.0} 0,{h:.0} {:.0},{:.0}\" fill=\"{dark}\"{stroke}/>",
                                w - 24.0 * scale, h / 2.0, 24.0 * scale, h / 2.0),
                            "rect" => format!(
                                "<rect width=\"{w:.0}\" height=\"{h:.0}\" rx=\"8\" fill=\"{dark}\"{stroke}/>"),
                            _ => format!(
                                "<rect width=\"{w:.0}\" height=\"{h:.0}\" rx=\"{:.0}\" fill=\"{dark}\"{stroke}/>",
                                h / 2.0),
                        };
                        let svg = format!(
                            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w:.0}\" height=\"{h:.0}\" viewBox=\"0 0 {w:.0} {h:.0}\">\
                             {body}<text x=\"{:.0}\" y=\"{:.0}\" font-family=\"Arial\" font-size=\"{:.0}\" font-weight=\"bold\" fill=\"#ffffff\" text-anchor=\"middle\">{}</text></svg>",
                            w / 2.0, h / 2.0 + 14.0 * scale, 40.0 * scale,
                            xml_escape(text));
                        Ok(json!({"svg": svg, "applied": {
                            "shape": shape, "palette": palette_name,
                            "size": size_name, "border": border,
                            "width": round3(w), "height": round3(h)}}))
                    }));
                }
            }
        }
    }
    out
}

/// Waveform bars: bar count x palette x style x pattern seed.
/// 4 x 6 x 3 x 4 = 288 computed SVGs. Bar heights are a
/// deterministic function of the seed, so each cell differs.
fn waveform_bars() -> Vec<Arc<dyn Skill>> {
    let counts = [16usize, 24, 32, 48];
    let styles = ["rounded", "flat", "mirror"];
    let mut out = Vec::new();
    for count in counts {
        for (palette_name, dark, light) in PALETTES {
            for style in styles {
                for seed in 1..=4usize {
                    let id = format!(
                        "overlay.waveform-bars.n{count}-{palette_name}-{style}-s{seed}");
                    let d = descriptor(
                        &id,
                        &format!("Waveform bars {count} ({palette_name}, {style}, seed {seed})"),
                        "media/effects-color-audio",
                        &format!(
                            "Computed waveform-bars SVG with {count} bars in the \
                             {palette_name} palette, {style} style, pattern seed {seed}."),
                        vec![],
                        vec![Port::req("svg", PortType::Svg, "Waveform SVG"),
                             Port::req("applied", PortType::Json, "Preset parameters")],
                        &["overlay", "waveform", "svg", palette_name],
                        json!({}),
                    );
                    let (dark, light) = (dark.to_string(), light.to_string());
                    out.push(variant(d, "waveform-bars-svg", move |_input| {
                        let (w, h) = (1280.0f64, 360.0f64);
                        let slot = w / count as f64;
                        let bar_w = slot * 0.6;
                        let mut rects = String::new();
                        let mut heights = Vec::new();
                        for i in 0..count {
                            // Deterministic pseudo-waveform from seed + index.
                            let phase = (i as f64 * 0.7) + (seed as f64 * 1.3);
                            let amp = 0.25 + 0.75 * (phase.sin() * 0.5 + 0.5)
                                * ((i as f64 * 0.23 + seed as f64).cos() * 0.5 + 0.5);
                            let bar_h = (h * 0.9 * amp).max(6.0);
                            heights.push(round3(bar_h));
                            let x = i as f64 * slot + (slot - bar_w) / 2.0;
                            let (y, rx) = match style {
                                "mirror" => ((h - bar_h) / 2.0, bar_w / 2.0),
                                "flat" => (h - bar_h, 0.0),
                                _ => (h - bar_h, bar_w / 2.0),
                            };
                            rects.push_str(&format!(
                                "<rect x=\"{x:.1}\" y=\"{y:.1}\" width=\"{bar_w:.1}\" height=\"{bar_h:.1}\" rx=\"{rx:.1}\" fill=\"{dark}\"/>"));
                        }
                        let svg = format!(
                            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1280\" height=\"360\" viewBox=\"0 0 1280 360\">\
                             <rect width=\"1280\" height=\"360\" fill=\"{light}\"/>{rects}</svg>");
                        Ok(json!({"svg": svg, "applied": {
                            "bar_count": count, "palette": palette_name,
                            "style": style, "seed": seed, "heights": heights}}))
                    }));
                }
            }
        }
    }
    out
}

/// Every wave-15 variant skill: 198 + 144 + 288 = 630.
pub fn variant_skills_wave15() -> Vec<Arc<dyn Skill>> {
    let mut out = progress_bars();
    out.extend(badges());
    out.extend(waveform_bars());
    out
}
