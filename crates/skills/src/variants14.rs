//! Wave 14 templated variant families. Same honesty rule as
//! waves 11-13: every cell is a real executable native skill whose
//! artifact encodes the grid axes (computed lower-third SVG,
//! calendar SVG with real weekday math, analog clock SVG with real
//! hand angles), the suite executes every variant, and per-family
//! outputs are proven all-distinct. Presets are things a user
//! actually picks: a name-card position and palette, a month
//! calendar, a clock face style.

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

/// Lower-third name cards: position x palette x canvas x accent
/// bar side. 4 x 6 x 2 x 4 = 192 computed SVGs.
fn lower_thirds() -> Vec<Arc<dyn Skill>> {
    let positions = ["bottom-left", "bottom-center", "top-left", "top-center"];
    let palettes: &[(&str, &str, &str)] = &[
        ("ocean", "#0369a1", "#e0f2fe"),
        ("sunset", "#dc2626", "#fee2e2"),
        ("forest", "#166534", "#dcfce7"),
        ("royal", "#6d28d9", "#ede9fe"),
        ("amber", "#b45309", "#fef3c7"),
        ("slate", "#334155", "#e2e8f0"),
    ];
    let canvases: &[(&str, u32, u32)] = &[("hd", 1280, 720), ("fullhd", 1920, 1080)];
    let bars = ["left", "right", "top", "bottom"];
    let mut out = Vec::new();
    for position in positions {
        for (palette_name, dark, light) in palettes {
            for (canvas_name, width, height) in canvases {
                for bar in bars {
                    let id = format!(
                        "overlay.lower-third.{position}-{palette_name}-{canvas_name}-bar-{bar}");
                    let d = descriptor(
                        &id,
                        &format!("Lower third {position} ({palette_name}, {canvas_name})"),
                        "media/effects-color-audio",
                        &format!(
                            "Computed lower-third name-card SVG at {position} in the \
                             {palette_name} palette on a {width}x{height} canvas with a \
                             {bar} accent bar. Optional inputs name and role set the text."),
                        vec![Port::opt("name", PortType::Text, "Name text"),
                             Port::opt("role", PortType::Text, "Role text")],
                        vec![Port::req("svg", PortType::Svg, "Lower-third SVG"),
                             Port::req("applied", PortType::Json, "Preset parameters")],
                        &["overlay", "lower-third", "svg", palette_name],
                        json!({}),
                    );
                    let (dark, light) = (dark.to_string(), light.to_string());
                    out.push(variant(d, "lower-third-svg", move |input| {
                        let name = input.get("name").and_then(Value::as_str)
                            .unwrap_or("Ali Hekmati");
                        let role = input.get("role").and_then(Value::as_str)
                            .unwrap_or("Shop Owner");
                        let (w, h) = (*width as f64, *height as f64);
                        let card_w = w * 0.42;
                        let card_h = h * 0.14;
                        let x = if position.ends_with("center") {
                            (w - card_w) / 2.0
                        } else {
                            w * 0.05
                        };
                        let y = if position.starts_with("top") {
                            h * 0.06
                        } else {
                            h - card_h - h * 0.08
                        };
                        let bar_rect = match bar {
                            "right" => format!(
                                "<rect x=\"{:.0}\" y=\"{y:.0}\" width=\"10\" height=\"{card_h:.0}\" fill=\"{light}\"/>",
                                x + card_w - 10.0),
                            "top" => format!(
                                "<rect x=\"{x:.0}\" y=\"{y:.0}\" width=\"{card_w:.0}\" height=\"10\" fill=\"{light}\"/>"),
                            "bottom" => format!(
                                "<rect x=\"{x:.0}\" y=\"{:.0}\" width=\"{card_w:.0}\" height=\"10\" fill=\"{light}\"/>",
                                y + card_h - 10.0),
                            _ => format!(
                                "<rect x=\"{x:.0}\" y=\"{y:.0}\" width=\"10\" height=\"{card_h:.0}\" fill=\"{light}\"/>"),
                        };
                        let svg = format!(
                            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}\" \
                             height=\"{height}\" viewBox=\"0 0 {width} {height}\">\
                             <rect x=\"{x:.0}\" y=\"{y:.0}\" width=\"{card_w:.0}\" \
                             height=\"{card_h:.0}\" rx=\"12\" fill=\"{dark}\" opacity=\"0.94\"/>\
                             {bar_rect}\
                             <text x=\"{:.0}\" y=\"{:.0}\" font-family=\"Arial\" \
                             font-size=\"{:.0}\" font-weight=\"bold\" fill=\"#ffffff\">{}</text>\
                             <text x=\"{:.0}\" y=\"{:.0}\" font-family=\"Arial\" \
                             font-size=\"{:.0}\" fill=\"{light}\">{}</text></svg>",
                            x + 34.0, y + card_h * 0.45, h * 0.042, xml_escape(name),
                            x + 34.0, y + card_h * 0.78, h * 0.03, xml_escape(role));
                        Ok(json!({"svg": svg, "applied": {
                            "position": position, "palette": palette_name,
                            "canvas": canvas_name, "width": width, "height": height,
                            "bar": bar}}))
                    }));
                }
            }
        }
    }
    out
}

/// Days from civil date (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = ((m + 9) % 12) as i64;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// Month calendars: month x year x palette.
/// 12 x 5 x 4 = 240 computed calendar SVGs with real weekday math.
fn calendars() -> Vec<Arc<dyn Skill>> {
    const MONTHS: &[&str] = &["january", "february", "march", "april", "may", "june",
        "july", "august", "september", "october", "november", "december"];
    let palettes: &[(&str, &str, &str)] = &[
        ("ocean", "#0369a1", "#f0f9ff"),
        ("sunset", "#dc2626", "#fff7ed"),
        ("forest", "#166534", "#f0fdf4"),
        ("royal", "#6d28d9", "#faf5ff"),
    ];
    let mut out = Vec::new();
    for (month_index, month_name) in MONTHS.iter().enumerate() {
        let month = month_index as u32 + 1;
        for year in 2024..=2028i64 {
            for (palette_name, dark, light) in palettes {
                let id = format!("calendar.month.{month_name}-{year}-{palette_name}");
                let title = format!("{} {}", {
                    let mut chars = month_name.chars();
                    match chars.next() {
                        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                        None => String::new(),
                    }
                }, year);
                let d = descriptor(
                    &id,
                    &format!("Calendar {title} ({palette_name})"),
                    "data",
                    &format!(
                        "Computed month calendar SVG for {title} in the {palette_name} \
                         palette, Monday-first, with correct weekday placement. \
                         Optional input highlight_day marks one day."),
                    vec![Port::opt("highlight_day", PortType::Number, "Day to highlight")],
                    vec![Port::req("svg", PortType::Svg, "Calendar SVG"),
                         Port::req("applied", PortType::Json, "Preset parameters")],
                    &["calendar", "month", "svg", palette_name],
                    json!({}),
                );
                let (dark, light) = (dark.to_string(), light.to_string());
                out.push(variant(d, "calendar-svg", move |input| {
                    let highlight = input.get("highlight_day")
                        .and_then(Value::as_f64).unwrap_or(0.0) as u32;
                    let first_days = days_from_civil(year, month, 1);
                    // Epoch day 0 was a Thursday; Monday = 0 here.
                    let first_weekday = (first_days + 3).rem_euclid(7) as u32;
                    let (next_year, next_month) = if month == 12 {
                        (year + 1, 1)
                    } else {
                        (year, month + 1)
                    };
                    let days_in_month = (days_from_civil(next_year, next_month, 1)
                        - first_days) as u32;
                    let (cell_w, cell_h) = (64.0, 52.0);
                    let width = cell_w * 7.0 + 20.0;
                    let rows = (first_weekday + days_in_month + 6) / 7;
                    let height = 92.0 + rows as f64 * cell_h + 10.0;
                    let mut svg = format!(
                        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width:.0}\" \
                         height=\"{height:.0}\" viewBox=\"0 0 {width:.0} {height:.0}\">\
                         <rect width=\"{width:.0}\" height=\"{height:.0}\" fill=\"{light}\"/>\
                         <text x=\"{:.0}\" y=\"40\" font-family=\"Arial\" font-size=\"26\" \
                         font-weight=\"bold\" fill=\"{dark}\" text-anchor=\"middle\">{title}</text>",
                        width / 2.0);
                    for (i, weekday) in ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
                        .iter().enumerate() {
                        svg.push_str(&format!(
                            "<text x=\"{:.0}\" y=\"72\" font-family=\"Arial\" font-size=\"15\" \
                             font-weight=\"bold\" fill=\"{dark}\" text-anchor=\"middle\">{weekday}</text>",
                            10.0 + i as f64 * cell_w + cell_w / 2.0));
                    }
                    for day in 1..=days_in_month {
                        let slot = first_weekday + day - 1;
                        let (col, row) = (slot % 7, slot / 7);
                        let cx = 10.0 + col as f64 * cell_w + cell_w / 2.0;
                        let cy = 92.0 + row as f64 * cell_h + cell_h / 2.0;
                        if day == highlight {
                            svg.push_str(&format!(
                                "<circle cx=\"{cx:.0}\" cy=\"{cy:.0}\" r=\"20\" fill=\"{dark}\"/>"));
                        }
                        svg.push_str(&format!(
                            "<text x=\"{cx:.0}\" y=\"{:.0}\" font-family=\"Arial\" \
                             font-size=\"17\" fill=\"{}\" text-anchor=\"middle\">{day}</text>",
                            cy + 6.0,
                            if day == highlight { "#ffffff" } else { "#1f2937" }));
                    }
                    svg.push_str("</svg>");
                    Ok(json!({"svg": svg, "applied": {
                        "month": month, "year": year, "palette": palette_name,
                        "days_in_month": days_in_month,
                        "first_weekday_monday0": first_weekday}}))
                }));
            }
        }
    }
    out
}

/// Analog clocks: hour x minute (5-minute steps) x style.
/// 12 x 12 x 3 = 432 computed clock SVGs with real hand angles.
fn clocks() -> Vec<Arc<dyn Skill>> {
    let styles: &[(&str, &str, &str, &str)] = &[
        ("classic", "#111827", "#ffffff", "#dc2626"),
        ("ocean", "#0369a1", "#f0f9ff", "#f59e0b"),
        ("forest", "#166534", "#f0fdf4", "#b45309"),
    ];
    let mut out = Vec::new();
    for hour in 0..12u32 {
        for minute_step in 0..12u32 {
            let minute = minute_step * 5;
            for (style_name, dark, light, accent) in styles {
                let id = format!("clock.analog.h{hour:02}m{minute:02}-{style_name}");
                let d = descriptor(
                    &id,
                    &format!("Analog clock {hour:02}:{minute:02} ({style_name})"),
                    "timing",
                    &format!(
                        "Computed analog clock SVG showing {hour:02}:{minute:02} in the \
                         {style_name} style with correct hour and minute hand angles. \
                         Optional input size sets the canvas edge in px."),
                    vec![Port::opt("size", PortType::Number, "Canvas edge px")],
                    vec![Port::req("svg", PortType::Svg, "Clock SVG"),
                         Port::req("applied", PortType::Json, "Preset parameters")],
                    &["clock", "analog", "svg", style_name],
                    json!({}),
                );
                let (dark, light, accent) =
                    (dark.to_string(), light.to_string(), accent.to_string());
                out.push(variant(d, "clock-svg", move |input| {
                    let size = input.get("size").and_then(Value::as_f64)
                        .unwrap_or(320.0).clamp(80.0, 1200.0);
                    let center = size / 2.0;
                    let radius = size * 0.46;
                    let minute_angle = minute as f64 * 6.0;
                    let hour_angle = hour as f64 * 30.0 + minute as f64 * 0.5;
                    let hand = |angle_deg: f64, length: f64| -> (f64, f64) {
                        let rad = (angle_deg - 90.0).to_radians();
                        (center + length * rad.cos(), center + length * rad.sin())
                    };
                    let (hx, hy) = hand(hour_angle, radius * 0.55);
                    let (mx, my) = hand(minute_angle, radius * 0.82);
                    let mut ticks = String::new();
                    for tick in 0..12 {
                        let (x1, y1) = hand(tick as f64 * 30.0, radius * 0.88);
                        let (x2, y2) = hand(tick as f64 * 30.0, radius * 0.97);
                        ticks.push_str(&format!(
                            "<line x1=\"{x1:.1}\" y1=\"{y1:.1}\" x2=\"{x2:.1}\" y2=\"{y2:.1}\" \
                             stroke=\"{dark}\" stroke-width=\"{:.1}\"/>",
                            size * 0.012));
                    }
                    let svg = format!(
                        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{size:.0}\" \
                         height=\"{size:.0}\" viewBox=\"0 0 {size:.0} {size:.0}\">\
                         <circle cx=\"{center:.0}\" cy=\"{center:.0}\" r=\"{radius:.0}\" \
                         fill=\"{light}\" stroke=\"{dark}\" stroke-width=\"{:.0}\"/>{ticks}\
                         <line x1=\"{center:.0}\" y1=\"{center:.0}\" x2=\"{hx:.1}\" y2=\"{hy:.1}\" \
                         stroke=\"{dark}\" stroke-width=\"{:.1}\" stroke-linecap=\"round\"/>\
                         <line x1=\"{center:.0}\" y1=\"{center:.0}\" x2=\"{mx:.1}\" y2=\"{my:.1}\" \
                         stroke=\"{accent}\" stroke-width=\"{:.1}\" stroke-linecap=\"round\"/>\
                         <circle cx=\"{center:.0}\" cy=\"{center:.0}\" r=\"{:.1}\" fill=\"{dark}\"/></svg>",
                        size * 0.02, size * 0.03, size * 0.018, size * 0.025);
                    Ok(json!({"svg": svg, "applied": {
                        "hour": hour, "minute": minute, "style": style_name,
                        "hour_angle_deg": round3(hour_angle),
                        "minute_angle_deg": round3(minute_angle)}}))
                }));
            }
        }
    }
    out
}

/// Every wave-14 variant skill, all families.
/// 192 + 240 + 432 = 864.
pub fn variant_skills_wave14() -> Vec<Arc<dyn Skill>> {
    let mut out = Vec::new();
    out.extend(lower_thirds());
    out.extend(calendars());
    out.extend(clocks());
    out
}
