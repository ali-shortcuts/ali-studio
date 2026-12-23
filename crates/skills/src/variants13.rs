//! Wave 13 templated variant families. Same honesty rule as
//! waves 11/12: every cell is a real executable native skill
//! whose artifact encodes the grid axes (computed SVG charts,
//! CSS animations, icon/pattern SVG, synthesized tone WAVs,
//! formatted tables), the suite executes every variant, and
//! per-family outputs are proven all-distinct. Presets are
//! things a user actually picks: a chart style, a CSS entrance
//! effect, an icon, a notification tone, a background pattern,
//! a table export format.

use crate::depth13::chart_svg;
use crate::native::{base64_encode, descriptor, round3, xml_escape};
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

/// Chart presets: chart type x dataset x palette x size.
/// 3 x 8 x 4 x 3 = 288 computed SVG charts.
fn chart_svgs() -> Vec<Arc<dyn Skill>> {
    let datasets: &[(&str, &str, &[(&str, f64)])] = &[
        ("monthly-sales", "Monthly sales",
         &[("Jan", 12.0), ("Feb", 19.0), ("Mar", 15.0), ("Apr", 24.0), ("May", 21.0)]),
        ("weekly-visitors", "Weekly visitors",
         &[("Mon", 40.0), ("Tue", 55.0), ("Wed", 48.0), ("Thu", 62.0), ("Fri", 80.0)]),
        ("product-share", "Product share",
         &[("Food", 45.0), ("Fuel", 25.0), ("Home", 18.0), ("Other", 12.0)]),
        ("rainfall", "Rainfall mm",
         &[("Jan", 30.0), ("Feb", 22.0), ("Mar", 40.0), ("Apr", 55.0), ("May", 35.0)]),
        ("study-hours", "Study hours",
         &[("Math", 6.0), ("English", 4.0), ("Science", 5.0), ("History", 3.0)]),
        ("budget-split", "Budget split",
         &[("Rent", 35.0), ("Food", 30.0), ("Travel", 15.0), ("Savings", 20.0)]),
        ("temperature", "Temperature C",
         &[("Mon", 14.0), ("Tue", 17.0), ("Wed", 15.0), ("Thu", 19.0), ("Fri", 22.0)]),
        ("team-tasks", "Team tasks done",
         &[("Ali", 18.0), ("Sara", 22.0), ("Omar", 15.0), ("Laila", 20.0)]),
    ];
    let palettes: &[(&str, &[&str])] = &[
        ("ocean", &["#0369a1", "#0891b2", "#0d9488", "#65a30d", "#ca8a04"]),
        ("sunset", &["#dc2626", "#ea580c", "#d97706", "#db2777", "#7c3aed"]),
        ("forest", &["#166534", "#15803d", "#65a30d", "#a16207", "#0f766e"]),
        ("mono", &["#111827", "#374151", "#6b7280", "#9ca3af", "#d1d5db"]),
    ];
    let sizes: &[(&str, u32, u32)] = &[
        ("small", 560, 360), ("medium", 800, 500), ("wide", 1100, 540),
    ];
    let mut out = Vec::new();
    for chart in ["bar", "line", "pie"] {
        for (dataset_id, title, data) in datasets {
            for (palette_name, colors) in palettes {
                for (size_name, width, height) in sizes {
                    let id = format!("dataviz.chart.{chart}-{dataset_id}-{palette_name}-{size_name}");
                    let d = descriptor(
                        &id,
                        &format!("{chart} chart {title} ({palette_name}, {size_name})"),
                        "media/animation-motion",
                        &format!("Computed {chart} SVG chart of {title} in the {palette_name} palette at {width}x{height}. Optional input title overrides the heading."),
                        vec![Port::opt("title", PortType::Text, "Heading override")],
                        vec![Port::req("svg", PortType::Svg, "Chart SVG"),
                             Port::req("applied", PortType::Json, "Preset parameters")],
                        &["dataviz", "chart", "svg", chart, palette_name],
                        json!({}),
                    );
                    let data: Vec<(String, f64)> = data.iter()
                        .map(|(label, value)| (label.to_string(), *value)).collect();
                    let colors: Vec<&str> = colors.to_vec();
                    out.push(variant(d, "chart-svg", move |input| {
                        let heading = input.get("title").and_then(Value::as_str)
                            .unwrap_or(title);
                        let svg = chart_svg(chart, heading, &data, &colors, *width, *height);
                        Ok(json!({"svg": svg, "applied": {"chart": chart,
                            "dataset": dataset_id, "palette": palette_name,
                            "width": width, "height": height}}))
                    }));
                }
            }
        }
    }
    out
}

/// CSS entrance effects: effect x duration x easing x iteration.
/// 8 x 4 x 3 x 2 = 192 computed CSS snippets.
fn css_animations() -> Vec<Arc<dyn Skill>> {
    let effects: &[(&str, &str, &str)] = &[
        ("fade-in", "opacity:0", "opacity:1"),
        ("slide-up", "opacity:0;transform:translateY(40px)", "opacity:1;transform:none"),
        ("slide-left", "opacity:0;transform:translateX(60px)", "opacity:1;transform:none"),
        ("zoom-in", "opacity:0;transform:scale(0.7)", "opacity:1;transform:scale(1)"),
        ("spin-in", "opacity:0;transform:rotate(-90deg) scale(0.8)",
         "opacity:1;transform:none"),
        ("pulse", "transform:scale(1)", "transform:scale(1.08)"),
        ("bounce", "transform:translateY(0)", "transform:translateY(-24px)"),
        ("blur-in", "opacity:0;filter:blur(12px)", "opacity:1;filter:blur(0)"),
    ];
    let durations = [0.3, 0.6, 1.0, 1.6];
    let easings = ["ease-out", "ease-in-out", "cubic-bezier(0.22,1,0.36,1)"];
    let iterations = [("once", "1", "both"), ("loop", "infinite", "alternate")];
    let mut out = Vec::new();
    for (effect, from, to) in effects {
        for duration in durations {
            for (easing_index, &easing) in easings.iter().enumerate() {
                for (iteration_name, iteration, fill) in iterations {
                    let id = format!("animation.css.{effect}-{}ms-easing{}-{iteration_name}",
                        (duration * 1000.0) as i64, easing_index + 1);
                    let d = descriptor(
                        &id,
                        &format!("CSS {effect} {duration}s {iteration_name}"),
                        "media/animation-motion",
                        &format!("CSS keyframes for a {effect} effect over {duration}s with {easing}, {iteration_name}."),
                        vec![Port::opt("selector", PortType::Text, "CSS selector (default .animate)")],
                        vec![Port::req("css", PortType::Text, "CSS snippet"),
                             Port::req("applied", PortType::Json, "Preset parameters")],
                        &["animation", "css", "effect", effect],
                        json!({}),
                    );
                    out.push(variant(d, "css-animation", move |input| {
                        let selector = input.get("selector").and_then(Value::as_str)
                            .unwrap_or(".animate");
                        let name = format!("kf-{effect}");
                        let css = format!(
                            "@keyframes {name} {{\n  from {{ {from}; }}\n  to {{ {to}; }}\n}}\n\
                             {selector} {{\n  animation: {name} {duration}s {easing} \
                             {iteration} {fill};\n}}\n");
                        Ok(json!({"css": css, "applied": {"effect": effect,
                            "duration_s": duration, "easing": easing,
                            "iteration": iteration_name}}))
                    }));
                }
            }
        }
    }
    out
}

/// Icon presets: shape x colour x size = 8 x 6 x 3 = 144 SVG icons.
fn icon_svgs() -> Vec<Arc<dyn Skill>> {
    let shapes = ["circle", "rounded-square", "triangle", "diamond",
                  "star", "hexagon", "plus", "arrow-right"];
    let colors: &[(&str, &str)] = &[
        ("blue", "#2563eb"), ("red", "#dc2626"), ("green", "#059669"),
        ("amber", "#d97706"), ("violet", "#7c3aed"), ("slate", "#475569"),
    ];
    let sizes = [24u32, 48, 96];
    let mut out = Vec::new();
    for shape in shapes {
        for (color_name, color) in colors {
            for size in sizes {
                let id = format!("media.icon.{shape}-{color_name}-{size}");
                let d = descriptor(
                    &id,
                    &format!("{shape} icon {color_name} {size}px"),
                    "media/content-generator",
                    &format!("Computed {shape} SVG icon in {color_name} at {size}px."),
                    vec![],
                    vec![Port::req("svg", PortType::Svg, "Icon SVG"),
                         Port::req("applied", PortType::Json, "Preset parameters")],
                    &["icon", "svg", shape, color_name],
                    json!({}),
                );
                out.push(variant(d, "icon-svg", move |_| {
                    let s = size as f64;
                    let c = s / 2.0;
                    let r = s * 0.42;
                    let polygon = |points: &[(f64, f64)]| {
                        let pts: Vec<String> = points.iter()
                            .map(|(x, y)| format!("{:.1},{:.1}", c + x * r, c + y * r))
                            .collect();
                        format!("<polygon points=\"{}\" fill=\"{color}\"/>", pts.join(" "))
                    };
                    let body = match shape {
                        "circle" => format!(
                            "<circle cx=\"{c}\" cy=\"{c}\" r=\"{r}\" fill=\"{color}\"/>"),
                        "rounded-square" => format!(
                            "<rect x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{:.1}\" \
                             rx=\"{:.1}\" fill=\"{color}\"/>",
                            c - r, c - r, r * 2.0, r * 2.0, r * 0.3),
                        "triangle" => polygon(&[(0.0, -1.0), (0.9, 0.8), (-0.9, 0.8)]),
                        "diamond" => polygon(&[(0.0, -1.0), (0.75, 0.0), (0.0, 1.0), (-0.75, 0.0)]),
                        "star" => {
                            let mut points = Vec::new();
                            for i in 0..10 {
                                let angle = -std::f64::consts::FRAC_PI_2
                                    + i as f64 * std::f64::consts::PI / 5.0;
                                let radius = if i % 2 == 0 { 1.0 } else { 0.45 };
                                points.push((radius * angle.cos(), radius * angle.sin()));
                            }
                            polygon(&points)
                        }
                        "hexagon" => {
                            let points: Vec<(f64, f64)> = (0..6).map(|i| {
                                let angle = i as f64 * std::f64::consts::PI / 3.0;
                                (angle.cos(), angle.sin())
                            }).collect();
                            polygon(&points)
                        }
                        "plus" => polygon(&[
                            (-0.3, -1.0), (0.3, -1.0), (0.3, -0.3), (1.0, -0.3),
                            (1.0, 0.3), (0.3, 0.3), (0.3, 1.0), (-0.3, 1.0),
                            (-0.3, 0.3), (-1.0, 0.3), (-1.0, -0.3), (-0.3, -0.3)]),
                        _ => polygon(&[ // arrow-right
                            (-1.0, -0.35), (0.25, -0.35), (0.25, -0.85), (1.0, 0.0),
                            (0.25, 0.85), (0.25, 0.35), (-1.0, 0.35)]),
                    };
                    let svg = format!(
                        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{size}\" \
                         height=\"{size}\" viewBox=\"0 0 {size} {size}\">{body}</svg>");
                    Ok(json!({"svg": svg, "applied": {"shape": shape,
                        "color": color, "size": size}}))
                }));
            }
        }
    }
    out
}

/// Notification tones: note x octave x waveform = 12 x 3 x 3 = 108
/// synthesized WAV tones (0.3 s, 8 kHz), base64.
fn tone_wavs() -> Vec<Arc<dyn Skill>> {
    let notes = ["c", "c-sharp", "d", "d-sharp", "e", "f",
                 "f-sharp", "g", "g-sharp", "a", "a-sharp", "b"];
    let waveforms = ["sine", "triangle", "square"];
    let mut out = Vec::new();
    for (index, &note) in notes.iter().enumerate() {
        for octave in [4, 5, 6] {
            for waveform in waveforms {
                let midi = 12 * (octave + 1) + index as i32;
                let frequency = 440.0 * 2f64.powf((midi - 69) as f64 / 12.0);
                let id = format!("audio.tone.{note}{octave}-{waveform}");
                let d = descriptor(
                    &id,
                    &format!("Tone {note}{octave} {waveform}"),
                    "media/effects-color-audio",
                    &format!("Synthesized {waveform} tone at {:.1} Hz ({note}{octave}), 0.3 s WAV.", frequency),
                    vec![],
                    vec![Port::req("wav_base64", PortType::Text, "WAV audio, base64"),
                         Port::req("applied", PortType::Json, "Preset parameters")],
                    &["audio", "tone", "wav", waveform],
                    json!({}),
                );
                out.push(variant(d, "tone-wav", move |_| {
                    let wav = unified_engines::wav::synthesize_tone(
                        frequency, 0.3, 8000, waveform, 0.5)
                        .map_err(|e| crate::SkillError::invalid_input(e.message))?;
                    let bytes = unified_engines::wav::encode_wav_pcm16(&wav);
                    Ok(json!({"wav_base64": base64_encode(&bytes),
                        "applied": {"note": note, "octave": octave,
                            "waveform": waveform,
                            "frequency_hz": round3(frequency)}}))
                }));
            }
        }
    }
    out
}

/// Background patterns: pattern x colour pair x tile size
/// = 6 x 6 x 4 = 144 SVG patterns.
fn pattern_svgs() -> Vec<Arc<dyn Skill>> {
    let patterns = ["dots", "grid", "diagonal", "cross", "waves", "triangles"];
    let pairs: &[(&str, &str, &str)] = &[
        ("blue-white", "#2563eb", "#eff6ff"),
        ("red-white", "#dc2626", "#fef2f2"),
        ("green-cream", "#059669", "#fefce8"),
        ("amber-dark", "#d97706", "#1c1917"),
        ("violet-white", "#7c3aed", "#f5f3ff"),
        ("slate-white", "#475569", "#f8fafc"),
    ];
    let tiles = [16u32, 24, 36, 54];
    let mut out = Vec::new();
    for pattern in patterns {
        for (pair_name, fg, bg) in pairs {
            for tile in tiles {
                let id = format!("media.pattern.{pattern}-{pair_name}-{tile}");
                let d = descriptor(
                    &id,
                    &format!("{pattern} pattern {pair_name} {tile}px tile"),
                    "media/content-generator",
                    &format!("Computed {pattern} SVG background pattern ({pair_name}, {tile}px tile)."),
                    vec![],
                    vec![Port::req("svg", PortType::Svg, "Pattern SVG"),
                         Port::req("applied", PortType::Json, "Preset parameters")],
                    &["pattern", "svg", "background", pattern],
                    json!({}),
                );
                out.push(variant(d, "pattern-svg", move |_| {
                    let t = tile as f64;
                    let motif = match pattern {
                        "dots" => format!(
                            "<circle cx=\"{}\" cy=\"{}\" r=\"{:.1}\" fill=\"{fg}\"/>",
                            t / 2.0, t / 2.0, t * 0.16),
                        "grid" => format!(
                            "<path d=\"M {t} 0 H 0 V {t}\" fill=\"none\" stroke=\"{fg}\" \
                             stroke-width=\"1.5\"/>"),
                        "diagonal" => format!(
                            "<path d=\"M 0 {t} L {t} 0\" stroke=\"{fg}\" stroke-width=\"2.5\"/>"),
                        "cross" => format!(
                            "<path d=\"M {} {} H {} M {} {} V {}\" stroke=\"{fg}\" \
                             stroke-width=\"2.5\"/>",
                            t * 0.3, t / 2.0, t * 0.7, t / 2.0, t * 0.3, t * 0.7),
                        "waves" => format!(
                            "<path d=\"M 0 {} Q {} {} {} {} T {t} {}\" fill=\"none\" \
                             stroke=\"{fg}\" stroke-width=\"2.5\"/>",
                            t / 2.0, t * 0.25, t * 0.15, t / 2.0, t / 2.0, t / 2.0),
                        _ => format!( // triangles
                            "<polygon points=\"{},{} {},{} {},{}\" fill=\"{fg}\"/>",
                            t / 2.0, t * 0.2, t * 0.85, t * 0.8, t * 0.15, t * 0.8),
                    };
                    let svg = format!(
                        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{}\" height=\"{}\" \
                         viewBox=\"0 0 {} {}\"><defs><pattern id=\"p\" width=\"{tile}\" \
                         height=\"{tile}\" patternUnits=\"userSpaceOnUse\">\
                         <rect width=\"{tile}\" height=\"{tile}\" fill=\"{bg}\"/>{motif}\
                         </pattern></defs><rect width=\"{}\" height=\"{}\" fill=\"url(#p)\"/></svg>",
                        tile * 8, tile * 8, tile * 8, tile * 8, tile * 8, tile * 8);
                    Ok(json!({"svg": svg, "applied": {"pattern": pattern,
                        "foreground": fg, "background": bg, "tile": tile}}))
                }));
            }
        }
    }
    out
}

/// Table export formats: format x dataset x header style
/// = 5 x 8 x 2 = 80 formatted tables.
fn table_formats() -> Vec<Arc<dyn Skill>> {
    let datasets: &[(&str, &[&str], &[&[&str]])] = &[
        ("products", &["Product", "Price", "Stock"],
         &[&["Rice 5kg", "450", "32"], &["Oil 1L", "180", "57"], &["Tea 500g", "260", "19"]]),
        ("students", &["Name", "Score", "Grade"],
         &[&["Ali", "92", "A"], &["Sara", "88", "B"], &["Omar", "76", "C"]]),
        ("cities", &["City", "Population", "Province"],
         &[&["Kabul", "4600000", "Kabul"], &["Herat", "570000", "Herat"],
           &["Kandahar", "650000", "Kandahar"]]),
        ("expenses", &["Item", "Amount", "Month"],
         &[&["Rent", "12000", "Jan"], &["Fuel", "3500", "Jan"], &["Food", "8000", "Jan"]]),
        ("schedule", &["Day", "Task", "Owner"],
         &[&["Mon", "Inventory", "Ali"], &["Tue", "Orders", "Sara"],
           &["Wed", "Delivery", "Omar"]]),
        ("inventory", &["SKU", "Item", "Qty"],
         &[&["A100", "Notebook", "140"], &["A101", "Pen", "900"], &["B200", "Bag", "45"]]),
        ("results", &["Team", "Wins", "Losses"],
         &[&["Red", "9", "3"], &["Blue", "7", "5"], &["Green", "5", "7"]]),
        ("contacts", &["Name", "Role", "City"],
         &[&["Ali", "Owner", "Kabul"], &["Sara", "Clerk", "Herat"],
           &["Omar", "Driver", "Kabul"]]),
    ];
    let formats = ["markdown", "csv", "tsv", "html", "json"];
    let mut out = Vec::new();
    for format in formats {
        for (dataset_id, headers, rows) in datasets {
            for header in [true, false] {
                let header_name = if header { "with-header" } else { "no-header" };
                let id = format!("data.table.{format}-{dataset_id}-{header_name}");
                let d = descriptor(
                    &id,
                    &format!("{format} table {dataset_id} {header_name}"),
                    "data",
                    &format!("The {dataset_id} table formatted as {format} ({header_name})."),
                    vec![],
                    vec![Port::req("table", PortType::Text, "Formatted table"),
                         Port::req("applied", PortType::Json, "Preset parameters")],
                    &["data", "table", format, dataset_id],
                    json!({}),
                );
                out.push(variant(d, "table-format", move |_| {
                    let table = match format {
                        "markdown" => {
                            let mut lines = Vec::new();
                            if header {
                                lines.push(format!("| {} |", headers.join(" | ")));
                                lines.push(format!("|{}|",
                                    headers.iter().map(|_| " --- ").collect::<Vec<_>>().join("|")));
                            }
                            for &row in rows.iter() {
                                lines.push(format!("| {} |", row.join(" | ")));
                            }
                            lines.join("\n")
                        }
                        "csv" | "tsv" => {
                            let sep = if format == "csv" { "," } else { "\t" };
                            let mut lines = Vec::new();
                            if header {
                                lines.push(headers.join(sep));
                            }
                            for &row in rows.iter() {
                                lines.push(row.join(sep));
                            }
                            lines.join("\n")
                        }
                        "html" => {
                            let mut html = String::from("<table>\n");
                            if header {
                                html.push_str(&format!("<thead><tr>{}</tr></thead>\n",
                                    headers.iter()
                                        .map(|h| format!("<th>{}</th>", xml_escape(h)))
                                        .collect::<String>()));
                            }
                            html.push_str("<tbody>\n");
                            for &row in rows.iter() {
                                html.push_str(&format!("<tr>{}</tr>\n",
                                    row.iter()
                                        .map(|cell| format!("<td>{}</td>", xml_escape(cell)))
                                        .collect::<String>()));
                            }
                            html.push_str("</tbody>\n</table>");
                            html
                        }
                        _ => { // json
                            if header {
                                let objects: Vec<Value> = rows.iter().map(|row| {
                                    let mut obj = serde_json::Map::new();
                                    for (h, cell) in headers.iter().zip(row.iter()) {
                                        obj.insert(h.to_string(), json!(cell));
                                    }
                                    Value::Object(obj)
                                }).collect();
                                serde_json::to_string_pretty(&objects).unwrap()
                            } else {
                                serde_json::to_string_pretty(rows).unwrap()
                            }
                        }
                    };
                    Ok(json!({"table": table, "applied": {"format": format,
                        "dataset": dataset_id, "header": header}}))
                }));
            }
        }
    }
    out
}

/// Every wave-13 variant skill, all families.
/// 288 + 192 + 144 + 108 + 144 + 80 = 956.
pub fn variant_skills_wave13() -> Vec<Arc<dyn Skill>> {
    let mut out = Vec::new();
    out.extend(chart_svgs());
    out.extend(css_animations());
    out.extend(icon_svgs());
    out.extend(tone_wavs());
    out.extend(pattern_svgs());
    out.extend(table_formats());
    out
}

