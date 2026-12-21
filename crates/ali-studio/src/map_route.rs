//! Multi-round-6 Round P: map route animation, native Rust.
//!
//! Caller GPX / GeoJSON / inline coordinates are projected
//! (equirectangular with cos(mean-lat) aspect correction) and
//! drawn on a procedural "drawn map" style — graticule,
//! contour-ish rings, compass, scale bar — with an animated
//! route reveal, travelling head marker, waypoint pins,
//! distance / elevation counters. NO map tiles are downloaded
//! (no network); the background is a stylised drawing, never
//! presented as real cartography. Distances are haversine
//! over caller coordinates; elevation only when caller data
//! carries it.

use crate::dataviz::fa_digits;
use crate::driver_common::check_input_output;
use crate::frameio;
use crate::raster::{check_canvas, ease_in_out, encode_rgba, read_bounded_text, Canvas};
use crate::render_util::{inp, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Coord {
    pub lat: f64,
    pub lon: f64,
    #[serde(default)]
    pub ele: Option<f64>,
    #[serde(default)]
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MapRouteRequest {
    /// route | info
    pub action: String,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub coords: Vec<Coord>,
    #[serde(default)]
    pub gpx_path: Option<String>,
    #[serde(default)]
    pub geojson_path: Option<String>,
    /// Extra labelled pins (not part of the route line).
    #[serde(default)]
    pub markers: Vec<Coord>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub subtitle: String,
    /// dark | light | terrain | blueprint
    #[serde(default)]
    pub style: String,
    #[serde(default)]
    pub route_color: String,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default)]
    pub fps: u32,
    /// Camera follows the route head (zoomed) instead of
    /// fitting the whole route.
    #[serde(default)]
    pub follow: bool,
    /// Follow zoom factor over fit (default 2.5).
    #[serde(default)]
    pub follow_zoom: f64,
    #[serde(default)]
    pub fa_digits: bool,
    /// Show distance counter (default true).
    #[serde(default)]
    pub show_distance: Option<bool>,
    /// Optional audio carried into the MP4.
    #[serde(default)]
    pub audio_path: Option<String>,
}

impl Default for MapRouteRequest {
    fn default() -> Self {
        Self {
            action: "route".into(),
            output: String::new(),
            coords: Vec::new(),
            gpx_path: None,
            geojson_path: None,
            markers: Vec::new(),
            title: String::new(),
            subtitle: String::new(),
            style: String::new(),
            route_color: String::new(),
            width: 0,
            height: 0,
            duration_ms: 0,
            fps: 0,
            follow: false,
            follow_zoom: 0.0,
            fa_digits: false,
            show_distance: None,
            audio_path: None,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MapRouteResult {
    pub action: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub frames: u32,
    pub points: u32,
    pub markers: u32,
    pub distance_m: f64,
    pub elevation_gain_m: Option<f64>,
    pub bbox: [f64; 4], // min_lat, min_lon, max_lat, max_lon
    pub style: String,
    pub verified: bool,
    pub notes: Vec<String>,
}

pub fn haversine_m(a: &Coord, b: &Coord) -> f64 {
    let r = 6_371_008.8f64;
    let dlat = (b.lat - a.lat).to_radians();
    let dlon = (b.lon - a.lon).to_radians();
    let lat1 = a.lat.to_radians();
    let lat2 = b.lat.to_radians();
    let h = (dlat / 2.0).sin().powi(2) + lat1.cos() * lat2.cos() * (dlon / 2.0).sin().powi(2);
    2.0 * r * h.sqrt().min(1.0).asin()
}

pub fn route_distance_m(coords: &[Coord]) -> f64 {
    coords.windows(2).map(|w| haversine_m(&w[0], &w[1])).sum()
}

pub fn elevation_gain_m(coords: &[Coord]) -> Option<f64> {
    let mut gain = 0.0;
    let mut any = false;
    for w in coords.windows(2) {
        if let (Some(a), Some(b)) = (w[0].ele, w[1].ele) {
            any = true;
            if b > a {
                gain += b - a;
            }
        }
    }
    if any {
        Some(gain)
    } else {
        None
    }
}

fn attr(tag: &str, name: &str) -> Option<f64> {
    // lat=".." or lat='..'
    let pat = format!("{name}=");
    let pos = tag.find(&pat)? + pat.len();
    let rest = &tag[pos..];
    let quote = rest.chars().next()?;
    if quote != '"' && quote != '\'' {
        return None;
    }
    let end = rest[1..].find(quote)? + 1;
    rest[1..end].parse().ok()
}

/// Minimal GPX reader: trkpt / rtept / wpt with lat/lon attrs
/// and optional <ele> / <name> children. Track points win;
/// route points next; waypoints last.
pub fn parse_gpx(text: &str) -> Result<Vec<Coord>> {
    if text.contains("<!DOCTYPE") || text.contains("<!ENTITY") {
        return Err(inp("gpx with DOCTYPE/ENTITY refused (XXE guard)"));
    }
    for kind in ["trkpt", "rtept", "wpt"] {
        let mut coords = Vec::new();
        let mut rest = text;
        let open = format!("<{kind}");
        while let Some(pos) = rest.find(&open) {
            let after = &rest[pos..];
            let Some(tag_end) = after.find('>') else { break };
            let tag = &after[..tag_end];
            let (Some(lat), Some(lon)) = (attr(tag, "lat"), attr(tag, "lon")) else {
                rest = &after[tag_end + 1..];
                continue;
            };
            let self_closing = tag.ends_with('/');
            let mut ele = None;
            let mut label = String::new();
            let mut advance = tag_end + 1;
            if !self_closing {
                let close = format!("</{kind}>");
                if let Some(cpos) = after.find(&close) {
                    let inner = &after[tag_end + 1..cpos];
                    if let Some(e) = inner
                        .split("<ele>")
                        .nth(1)
                        .and_then(|s| s.split("</ele>").next())
                    {
                        ele = e.trim().parse().ok();
                    }
                    if let Some(n) = inner
                        .split("<name>")
                        .nth(1)
                        .and_then(|s| s.split("</name>").next())
                    {
                        label = n.trim().to_string();
                    }
                    advance = cpos + close.len();
                }
            }
            coords.push(Coord { lat, lon, ele, label });
            rest = &after[advance..];
        }
        if coords.len() >= 2 {
            return Ok(coords);
        }
        if !coords.is_empty() && kind == "wpt" {
            return Ok(coords);
        }
    }
    Err(inp("gpx has no trkpt/rtept/wpt coordinates"))
}

/// GeoJSON: LineString / MultiLineString / Feature /
/// FeatureCollection / Point list. Coordinates are [lon,lat]
/// per spec; a third element is elevation.
pub fn parse_geojson(text: &str) -> Result<Vec<Coord>> {
    let v: serde_json::Value =
        serde_json::from_str(text).map_err(|e| inp(format!("geojson: {e}")))?;
    let mut coords = Vec::new();
    fn push_line(arr: &[serde_json::Value], out: &mut Vec<Coord>) {
        for p in arr {
            if let Some(a) = p.as_array() {
                if a.len() >= 2 {
                    if let (Some(lon), Some(lat)) = (a[0].as_f64(), a[1].as_f64()) {
                        out.push(Coord {
                            lat,
                            lon,
                            ele: a.get(2).and_then(|e| e.as_f64()),
                            label: String::new(),
                        });
                    }
                }
            }
        }
    }
    fn walk(v: &serde_json::Value, out: &mut Vec<Coord>) {
        match v["type"].as_str() {
            Some("LineString") => {
                if let Some(a) = v["coordinates"].as_array() {
                    push_line(a, out);
                }
            }
            Some("MultiLineString") => {
                if let Some(lines) = v["coordinates"].as_array() {
                    for line in lines {
                        if let Some(a) = line.as_array() {
                            push_line(a, out);
                        }
                    }
                }
            }
            Some("Point") => {
                if let Some(a) = v["coordinates"].as_array() {
                    push_line(std::slice::from_ref(&serde_json::Value::Array(a.clone())), out);
                }
            }
            Some("Feature") => {
                let before = out.len();
                walk(&v["geometry"], out);
                if let Some(name) = v["properties"]["name"].as_str() {
                    if out.len() > before {
                        out[before].label = name.to_string();
                    }
                }
            }
            Some("FeatureCollection") => {
                if let Some(features) = v["features"].as_array() {
                    for f in features {
                        walk(f, out);
                    }
                }
            }
            Some("GeometryCollection") => {
                if let Some(geoms) = v["geometries"].as_array() {
                    for g in geoms {
                        walk(g, out);
                    }
                }
            }
            _ => {
                // Bare coordinate array.
                if let Some(a) = v.as_array() {
                    push_line(a, out);
                }
            }
        }
    }
    walk(&v, &mut coords);
    if coords.is_empty() {
        return Err(inp(
            "geojson has no LineString/MultiLineString/Point coordinates",
        ));
    }
    Ok(coords)
}

fn load_coords(req: &MapRouteRequest) -> Result<Vec<Coord>> {
    let mut coords = req.coords.clone();
    if let Some(p) = &req.gpx_path {
        coords.extend(parse_gpx(&read_bounded_text(Path::new(p), 16 * 1024 * 1024)?)?);
    }
    if let Some(p) = &req.geojson_path {
        coords.extend(parse_geojson(&read_bounded_text(
            Path::new(p),
            16 * 1024 * 1024,
        )?)?);
    }
    if coords.len() < 2 {
        return Err(inp(
            "map route needs at least 2 coordinates (coords[] / gpx_path / geojson_path; never invented)",
        ));
    }
    if coords.len() > 20_000 {
        return Err(inp(format!(
            "{} coordinates exceeds cap 20000",
            coords.len()
        )));
    }
    for w in coords.windows(2) {
        if (w[1].lon - w[0].lon).abs() > 180.0 {
            return Err(inp(
                "route crosses the antimeridian (lon jump > 180); split it first",
            ));
        }
    }
    for c in coords.iter().chain(req.markers.iter()) {
        if !c.lat.is_finite() || !c.lon.is_finite() || c.lat.abs() > 90.0 || c.lon.abs() > 180.0 {
            return Err(inp(format!(
                "coordinate lat={} lon={} outside valid range",
                c.lat, c.lon
            )));
        }
    }
    Ok(coords)
}

struct Style {
    bg: [u8; 3],
    land: [u8; 3],
    grid: [u8; 3],
    text: [u8; 3],
    muted: [u8; 3],
    route: [u8; 3],
}

fn style(name: &str) -> Result<Style> {
    Ok(match name {
        "" | "dark" => Style {
            bg: [16, 22, 34],
            land: [24, 34, 48],
            grid: [52, 68, 92],
            text: [240, 244, 250],
            muted: [160, 175, 195],
            route: [245, 166, 35],
        },
        "light" => Style {
            bg: [238, 240, 234],
            land: [226, 232, 214],
            grid: [190, 198, 188],
            text: [28, 34, 40],
            muted: [100, 110, 118],
            route: [214, 48, 49],
        },
        "terrain" => Style {
            bg: [30, 44, 34],
            land: [42, 62, 44],
            grid: [74, 102, 76],
            text: [242, 246, 238],
            muted: [170, 190, 168],
            route: [255, 209, 102],
        },
        "blueprint" => Style {
            bg: [18, 52, 102],
            land: [22, 62, 118],
            grid: [90, 140, 200],
            text: [235, 244, 255],
            muted: [160, 195, 235],
            route: [255, 255, 255],
        },
        other => {
            return Err(inp(format!(
                "unknown map style {other:?} (dark|light|terrain|blueprint)"
            )))
        }
    })
}

pub fn fmt_distance(m: f64, fa: bool) -> String {
    let s = if m < 1000.0 {
        format!("{m:.0} m")
    } else if m < 100_000.0 {
        format!("{:.2} km", m / 1000.0)
    } else {
        format!("{:.0} km", m / 1000.0)
    };
    if fa {
        fa_digits(&s)
    } else {
        s
    }
}

pub fn run_map_route(req: &MapRouteRequest) -> Result<MapRouteResult> {
    match req.action.as_str() {
        "route" | "info" => {}
        other => return Err(inp(format!("unknown map-route action {other:?} (route|info)"))),
    }
    let coords = load_coords(req)?;
    let distance = route_distance_m(&coords);
    let gain = elevation_gain_m(&coords);
    let bbox = [
        coords.iter().map(|c| c.lat).fold(f64::INFINITY, f64::min),
        coords.iter().map(|c| c.lon).fold(f64::INFINITY, f64::min),
        coords.iter().map(|c| c.lat).fold(f64::NEG_INFINITY, f64::max),
        coords.iter().map(|c| c.lon).fold(f64::NEG_INFINITY, f64::max),
    ];
    let style_name = if req.style.is_empty() {
        "dark".to_string()
    } else {
        req.style.clone()
    };
    let st = style(&style_name)?;
    if req.action == "info" {
        return Ok(MapRouteResult {
            action: "info".into(),
            points: coords.len() as u32,
            markers: req.markers.len() as u32,
            distance_m: distance,
            elevation_gain_m: gain,
            bbox,
            style: style_name,
            verified: true,
            notes: vec![
                "haversine over caller coordinates; no tiles downloaded".into(),
            ],
            ..Default::default()
        });
    }
    if req.output.trim().is_empty() {
        return Err(inp("map-route route needs output"));
    }
    let output = PathBuf::from(&req.output);
    for p in [&req.gpx_path, &req.geojson_path, &req.audio_path]
        .into_iter()
        .flatten()
    {
        check_input_output(Path::new(p), &output)?;
    }
    let (w, h, duration_ms, fps) = check_canvas(req.width, req.height, req.duration_ms, req.fps)?;
    let route_color = if req.route_color.is_empty() {
        st.route
    } else {
        frameio::parse_hex_color(&req.route_color)
            .ok_or_else(|| inp(format!("route_color {:?} is not RRGGBB", req.route_color)))?
    };
    let frames = ((duration_ms as f64 * fps as f64) / 1000.0).round() as u32;
    let show_distance = req.show_distance.unwrap_or(true);
    let follow_zoom = if req.follow_zoom > 0.0 {
        req.follow_zoom.clamp(1.2, 8.0)
    } else {
        2.5
    };

    // Project: x = lon*cos(mean_lat), y = -lat. Fit bbox of
    // route+markers into the plot area with margin.
    let mean_lat = (bbox[0] + bbox[2]) / 2.0;
    let kx = mean_lat.to_radians().cos().max(0.05);
    let proj = |c: &Coord| -> (f64, f64) { (c.lon * kx, -c.lat) };
    let pts: Vec<(f64, f64)> = coords.iter().map(&proj).collect();
    let marker_pts: Vec<(f64, f64)> = req.markers.iter().map(&proj).collect();
    // Cumulative distance fraction per point for reveal/head.
    let mut cum = vec![0.0f64; coords.len()];
    for i in 1..coords.len() {
        cum[i] = cum[i - 1] + haversine_m(&coords[i - 1], &coords[i]);
    }
    let total = cum[cum.len() - 1].max(1e-9);
    // Degenerate route (all same point): nudge so fit works.
    let (mut min_x, mut min_y) = (f64::INFINITY, f64::INFINITY);
    let (mut max_x, mut max_y) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
    for p in pts.iter().chain(marker_pts.iter()) {
        min_x = min_x.min(p.0);
        max_x = max_x.max(p.0);
        min_y = min_y.min(p.1);
        max_y = max_y.max(p.1);
    }
    if max_x - min_x < 1e-6 {
        min_x -= 0.001;
        max_x += 0.001;
    }
    if max_y - min_y < 1e-6 {
        min_y -= 0.001;
        max_y += 0.001;
    }
    let title_h = if req.title.is_empty() {
        h as f32 * 0.04
    } else {
        h as f32 * 0.15
    };
    let plot = (
        w as f32 * 0.07,
        title_h,
        w as f32 * 0.93,
        h as f32 * 0.88,
    );
    let scale_fit = ((plot.2 - plot.0) as f64 / (max_x - min_x))
        .min((plot.3 - plot.1) as f64 / (max_y - min_y));
    // Centre the fitted bbox in the plot.
    let cx_fit = (min_x + max_x) / 2.0;
    let cy_fit = (min_y + max_y) / 2.0;
    let to_px = |p: (f64, f64), centre: (f64, f64), scale: f64| -> (f32, f32) {
        (
            ((plot.0 + plot.2) / 2.0) as f32 + ((p.0 - centre.0) * scale) as f32,
            ((plot.1 + plot.3) / 2.0) as f32 + ((p.1 - centre.1) * scale) as f32,
        )
    };
    // Head position at reveal fraction (by distance).
    let head_at = |frac: f64| -> ((f64, f64), f64) {
        let target = frac.clamp(0.0, 1.0) * total;
        let mut i = 1;
        while i < cum.len() - 1 && cum[i] < target {
            i += 1;
        }
        let seg = (cum[i] - cum[i - 1]).max(1e-9);
        let f = ((target - cum[i - 1]) / seg).clamp(0.0, 1.0);
        (
            (
                pts[i - 1].0 + (pts[i].0 - pts[i - 1].0) * f,
                pts[i - 1].1 + (pts[i].1 - pts[i - 1].1) * f,
            ),
            target,
        )
    };
    // Graticule spacing: nice degree steps covering bbox.
    let span_deg = (bbox[3] - bbox[1]).max(bbox[2] - bbox[0]);
    let grat = [0.001, 0.002, 0.005, 0.01, 0.02, 0.05, 0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0]
        .into_iter()
        .find(|s| span_deg / s <= 8.0)
        .unwrap_or(10.0);

    let render = |frame: u32| -> Vec<u8> {
        let t = frame as f64 / frames.max(1) as f64;
        // Reveal over 80%, hold 20% (head pulse at end).
        let reveal = ease_in_out((t / 0.8).clamp(0.0, 1.0));
        let (head, travelled) = head_at(reveal);
        let (centre, scale) = if req.follow {
            // Ease camera from fit centre to head.
            let f = ease_in_out((t / 0.25).clamp(0.0, 1.0));
            (
                (
                    cx_fit + (head.0 - cx_fit) * f,
                    cy_fit + (head.1 - cy_fit) * f,
                ),
                scale_fit * (1.0 + (follow_zoom - 1.0) * f),
            )
        } else {
            ((cx_fit, cy_fit), scale_fit)
        };
        let mut cv = Canvas::new(w, h, [st.bg[0], st.bg[1], st.bg[2], 255]);
        // Land panel + graticule.
        cv.rect(plot.0 - 14.0, plot.1 - 10.0, plot.2 + 14.0, plot.3 + 10.0, st.land, 1.0);
        let mut lon = (bbox[1] / grat).floor() * grat;
        while lon <= bbox[3] + grat {
            let a = to_px((lon * kx, -bbox[0]), centre, scale);
            let b = to_px((lon * kx, -bbox[2]), centre, scale);
            cv.line(a.0, plot.1 - 10.0, b.0, plot.3 + 10.0, 1.0, st.grid, 0.55);
            lon += grat;
        }
        let mut lat = (bbox[0] / grat).floor() * grat;
        while lat <= bbox[2] + grat {
            let a = to_px((bbox[1] * kx, -lat), centre, scale);
            cv.line(plot.0 - 14.0, a.1, plot.2 + 14.0, a.1, 1.0, st.grid, 0.55);
            lat += grat;
        }
        // Full route faint, travelled route bright with glow.
        let px_pts: Vec<(f32, f32)> = pts.iter().map(|p| to_px(*p, centre, scale)).collect();
        let thick = (h as f32 / 140.0).clamp(3.0, 9.0);
        let stride = (px_pts.len() / 2000).max(1);
        let faint: Vec<(f32, f32)> = px_pts.iter().step_by(stride).cloned().collect();
        cv.polyline(&faint, thick, st.muted, 0.45);
        let head_px = to_px(head, centre, scale);
        let mut travelled_pts: Vec<(f32, f32)> = Vec::new();
        for (i, p) in px_pts.iter().enumerate() {
            if cum[i] <= travelled {
                travelled_pts.push(*p);
            } else {
                break;
            }
        }
        travelled_pts.push(head_px);
        let travelled_pts: Vec<(f32, f32)> =
            travelled_pts.iter().step_by(stride).cloned().collect();
        cv.polyline(&travelled_pts, thick * 2.6, route_color, 0.25);
        cv.polyline(&travelled_pts, thick, route_color, 1.0);
        // Start/end pins + labels.
        let pin = |cv: &mut Canvas, p: (f32, f32), color: [u8; 3], label: &str| {
            cv.disc(p.0, p.1, thick * 1.5, [255, 255, 255], 1.0);
            cv.disc(p.0, p.1, thick * 1.05, color, 1.0);
            if !label.is_empty() {
                cv.text(label, p.0, p.1 - thick * 3.2, (w as f32 / 52.0).clamp(13.0, 30.0), st.text);
            }
        };
        pin(&mut cv, px_pts[0], [52, 199, 123], &coords[0].label);
        pin(
            &mut cv,
            *px_pts.last().unwrap(),
            [255, 99, 132],
            &coords[coords.len() - 1].label,
        );
        for (i, m) in req.markers.iter().enumerate() {
            let p = to_px(marker_pts[i], centre, scale);
            pin(&mut cv, p, [64, 156, 255], &m.label);
        }
        // Travelling head with pulse.
        let pulse = 1.0 + 0.35 * ((t * 6.0 * std::f64::consts::PI).sin() as f32);
        cv.disc(head_px.0, head_px.1, thick * 2.0 * pulse, route_color, 0.35);
        cv.disc(head_px.0, head_px.1, thick * 1.15, [255, 255, 255], 1.0);
        cv.disc(head_px.0, head_px.1, thick * 0.8, route_color, 1.0);
        // Compass.
        let (nx, ny) = (w as f32 * 0.945, h as f32 * 0.10);
        cv.ring(nx, ny, h as f32 * 0.035, 2.0, st.muted, 0.9);
        cv.triangle(
            [
                (nx, ny - h as f32 * 0.032),
                (nx - h as f32 * 0.012, ny),
                (nx + h as f32 * 0.012, ny),
            ],
            route_color,
            1.0,
        );
        cv.text("N", nx, ny - h as f32 * 0.055, (w as f32 / 56.0).clamp(12.0, 26.0), st.text);
        // Scale bar: pick a nice ground length ~18% of width.
        // px per metre at centre latitude.
        let m_per_deg_lon = 111_320.0 * kx;
        let px_per_m = scale * kx / m_per_deg_lon.max(1.0);
        let target_m = (w as f64 * 0.18) / px_per_m.max(1e-9);
        let nice = [10.0, 20.0, 50.0, 100.0, 200.0, 500.0, 1000.0, 2000.0, 5000.0, 10000.0, 20000.0, 50000.0, 100000.0, 200000.0, 500000.0]
            .into_iter()
            .min_by(|a, b| (a - target_m).abs().partial_cmp(&(b - target_m).abs()).unwrap())
            .unwrap_or(1000.0);
        let bar_px = (nice * px_per_m) as f32;
        let (bx, by) = (plot.0, h as f32 * 0.945);
        cv.rect(bx, by, bx + bar_px / 2.0, by + 6.0, st.text, 0.95);
        cv.rect(bx + bar_px / 2.0, by, bx + bar_px, by + 6.0, st.muted, 0.95);
        cv.text(
            &fmt_distance(nice, req.fa_digits),
            bx + bar_px / 2.0,
            by - 14.0,
            (w as f32 / 60.0).clamp(11.0, 24.0),
            st.muted,
        );
        // Title / counters.
        if !req.title.is_empty() {
            cv.text(&req.title, w as f32 / 2.0, h as f32 * 0.065, (w as f32 / 26.0).clamp(22.0, 56.0), st.text);
        }
        if !req.subtitle.is_empty() {
            cv.text(&req.subtitle, w as f32 / 2.0, h as f32 * 0.115, (w as f32 / 44.0).clamp(14.0, 32.0), st.muted);
        }
        if show_distance {
            let mut counter = fmt_distance(travelled, req.fa_digits);
            if let Some(g) = gain {
                let gtxt = format!("  ↑{} m", (g * reveal).round() as i64);
                counter.push_str(&if req.fa_digits { fa_digits(&gtxt) } else { gtxt });
            }
            cv.text(&counter, w as f32 * 0.86, h as f32 * 0.945, (w as f32 / 34.0).clamp(16.0, 40.0), route_color);
        }
        cv.px
    };

    encode_rgba(
        &output,
        w,
        h,
        fps,
        frames,
        false,
        "qtrle",
        req.audio_path.as_deref().map(Path::new),
        render,
    )?;
    let info = crate::render_util::probe_media(&output)?;
    Ok(MapRouteResult {
        action: "route".into(),
        output: output.display().to_string(),
        width: info.width,
        height: info.height,
        duration_ms: info.duration_ms,
        frames,
        points: coords.len() as u32,
        markers: req.markers.len() as u32,
        distance_m: distance,
        elevation_gain_m: gain,
        bbox,
        style: style_name,
        verified: info.width == w
            && info.height == h
            && (info.duration_ms as i64 - duration_ms as i64).abs() <= 500,
        notes: vec![
            "drawn map style (graticule/compass/scale bar); no tiles downloaded, not real cartography".into(),
            "haversine distance over caller coordinates".into(),
            if req.follow {
                format!("follow camera zoom {follow_zoom:.1}x")
            } else {
                "fit whole route".into()
            },
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpx_and_geojson_parse() {
        let gpx = r#"<?xml version="1.0"?><gpx><trk><trkseg>
          <trkpt lat="34.5328" lon="69.1655"><ele>1791</ele><name>Kabul</name></trkpt>
          <trkpt lat="34.6000" lon="69.2000"><ele>1850</ele></trkpt>
          <trkpt lat="34.7000" lon="69.3000"/>
        </trkseg></trk></gpx>"#;
        let pts = parse_gpx(gpx).unwrap();
        assert_eq!(pts.len(), 3);
        assert_eq!(pts[0].label, "Kabul");
        assert_eq!(pts[0].ele, Some(1791.0));
        let gj = r#"{"type":"Feature","properties":{"name":"Start"},
          "geometry":{"type":"LineString","coordinates":[[69.1655,34.5328,1791],[69.3,34.7]]}}"#;
        let pts = parse_geojson(gj).unwrap();
        assert_eq!(pts.len(), 2);
        assert!((pts[0].lat - 34.5328).abs() < 1e-9);
        assert_eq!(pts[0].label, "Start");
        assert!(parse_gpx("<gpx></gpx>").is_err());
        assert!(parse_geojson("{}").is_err());
    }

    #[test]
    fn haversine_known() {
        // Kabul -> Jalalabad approx 130 km straight line.
        let a = Coord { lat: 34.5328, lon: 69.1655, ele: None, label: String::new() };
        let b = Coord { lat: 34.4342, lon: 70.4478, ele: None, label: String::new() };
        let d = haversine_m(&a, &b);
        assert!((110_000.0..140_000.0).contains(&d), "d={d}");
        assert_eq!(fmt_distance(850.0, false), "850 m");
        assert_eq!(fmt_distance(12_340.0, false), "12.34 km");
    }
}
