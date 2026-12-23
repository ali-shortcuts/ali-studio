//! Native Rust vector / motion renderer (vector-motion round).
//!
//! No browser, no JavaScript, no external rasteriser: an original
//! scanline rasteriser (2x supersampling) renders
//! - an SVG subset (rect/circle/ellipse/line/polyline/polygon/path,
//!   groups, transforms, fill/stroke/opacity, linear/radial
//!   gradients, `<text>`, SMIL `<animate>`/`<animateTransform>`),
//! - a Lottie JSON subset (shape/solid/null/text/precomp layers,
//!   groups, rect/ellipse/path/polystar, fill/stroke, animated
//!   transforms + path vertices + colours with bezier easing),
//! - animated text with the bundled Liberation Sans (OFL, Latin) via ab_glyph
//!   outlines + Persian reshape/bidi (display order only).
//! Frames go to a PNG (single frame), a PNG sequence directory, or
//! an MP4 via an ffmpeg rawvideo pipe (the only subprocess; the
//! rasterisation itself is pure Rust). Unsupported features are
//! collected by name in the result, never silently faked.

use crate::driver_common::DriverError;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const MAX_INPUT_BYTES: u64 = 16 * 1024 * 1024;
const MAX_DIM: u32 = 3840;
const MAX_FRAMES: u64 = 3600;
const SS: u32 = 2; // supersampling factor

fn inp(m: impl Into<String>) -> DriverError {
    DriverError::Input(m.into())
}

// ---------------------------------------------------------------- colour

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}
impl Color {
    pub const BLACK: Color = Color { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
    pub const WHITE: Color = Color { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
    pub const TRANSPARENT: Color = Color { r: 0.0, g: 0.0, b: 0.0, a: 0.0 };
    fn with_alpha(self, a: f32) -> Color {
        Color { a: (self.a * a).clamp(0.0, 1.0), ..self }
    }
    fn lerp(self, o: Color, t: f32) -> Color {
        Color {
            r: self.r + (o.r - self.r) * t,
            g: self.g + (o.g - self.g) * t,
            b: self.b + (o.b - self.b) * t,
            a: self.a + (o.a - self.a) * t,
        }
    }
}

pub fn parse_color(s: &str) -> Option<Color> {
    let s = s.trim().to_ascii_lowercase();
    if s == "none" || s == "transparent" {
        return Some(Color::TRANSPARENT);
    }
    let named = match s.as_str() {
        "black" => Some((0, 0, 0)),
        "white" => Some((255, 255, 255)),
        "red" => Some((255, 0, 0)),
        "green" => Some((0, 128, 0)),
        "lime" => Some((0, 255, 0)),
        "blue" => Some((0, 0, 255)),
        "yellow" => Some((255, 255, 0)),
        "orange" => Some((255, 165, 0)),
        "purple" => Some((128, 0, 128)),
        "pink" => Some((255, 192, 203)),
        "cyan" | "aqua" => Some((0, 255, 255)),
        "magenta" | "fuchsia" => Some((255, 0, 255)),
        "gray" | "grey" => Some((128, 128, 128)),
        "silver" => Some((192, 192, 192)),
        "maroon" => Some((128, 0, 0)),
        "olive" => Some((128, 128, 0)),
        "navy" => Some((0, 0, 128)),
        "teal" => Some((0, 128, 128)),
        "gold" => Some((255, 215, 0)),
        "brown" => Some((165, 42, 42)),
        "coral" => Some((255, 127, 80)),
        "salmon" => Some((250, 128, 114)),
        "khaki" => Some((240, 230, 140)),
        "beige" => Some((245, 245, 220)),
        "ivory" => Some((255, 255, 240)),
        "turquoise" => Some((64, 224, 208)),
        "violet" => Some((238, 130, 238)),
        "indigo" => Some((75, 0, 130)),
        "crimson" => Some((220, 20, 60)),
        "tomato" => Some((255, 99, 71)),
        "skyblue" => Some((135, 206, 235)),
        "steelblue" => Some((70, 130, 180)),
        "seagreen" => Some((46, 139, 87)),
        "darkblue" => Some((0, 0, 139)),
        "darkgreen" => Some((0, 100, 0)),
        "darkred" => Some((139, 0, 0)),
        "lightblue" => Some((173, 216, 230)),
        "lightgreen" => Some((144, 238, 144)),
        "hotpink" => Some((255, 105, 180)),
        "royalblue" => Some((65, 105, 225)),
        "forestgreen" => Some((34, 139, 34)),
        "slategray" | "slategrey" => Some((112, 128, 144)),
        "dimgray" | "dimgrey" => Some((105, 105, 105)),
        "amber" => Some((255, 191, 0)),
        _ => None,
    };
    if let Some((r, g, b)) = named {
        return Some(Color { r: r as f32 / 255.0, g: g as f32 / 255.0, b: b as f32 / 255.0, a: 1.0 });
    }
    if let Some(hex) = s.strip_prefix('#') {
        let v = |i: usize, n: usize| u8::from_str_radix(&hex[i..i + n], 16).ok();
        return match hex.len() {
            3 => Some(Color {
                r: v(0, 1)? as f32 * 17.0 / 255.0,
                g: v(1, 1)? as f32 * 17.0 / 255.0,
                b: v(2, 1)? as f32 * 17.0 / 255.0,
                a: 1.0,
            }),
            4 => Some(Color {
                r: v(0, 1)? as f32 * 17.0 / 255.0,
                g: v(1, 1)? as f32 * 17.0 / 255.0,
                b: v(2, 1)? as f32 * 17.0 / 255.0,
                a: v(3, 1)? as f32 * 17.0 / 255.0,
            }),
            6 => Some(Color {
                r: v(0, 2)? as f32 / 255.0,
                g: v(2, 2)? as f32 / 255.0,
                b: v(4, 2)? as f32 / 255.0,
                a: 1.0,
            }),
            8 => Some(Color {
                r: v(0, 2)? as f32 / 255.0,
                g: v(2, 2)? as f32 / 255.0,
                b: v(4, 2)? as f32 / 255.0,
                a: v(6, 2)? as f32 / 255.0,
            }),
            _ => None,
        };
    }
    for (name, alpha) in [("rgba(", true), ("rgb(", false)] {
        if let Some(inner) = s.strip_prefix(name).and_then(|x| x.strip_suffix(')')) {
            let parts: Vec<&str> = inner.split(|c| c == ',' || c == '/' || c == ' ').filter(|p| !p.is_empty()).collect();
            if parts.len() < 3 {
                return None;
            }
            let ch = |p: &str| -> Option<f32> {
                if let Some(pc) = p.strip_suffix('%') {
                    pc.parse::<f32>().ok().map(|v| v / 100.0)
                } else {
                    p.parse::<f32>().ok().map(|v| v / 255.0)
                }
            };
            let a = if alpha && parts.len() > 3 {
                let p = parts[3];
                if let Some(pc) = p.strip_suffix('%') {
                    pc.parse::<f32>().ok()? / 100.0
                } else {
                    p.parse::<f32>().ok()?
                }
            } else {
                1.0
            };
            return Some(Color { r: ch(parts[0])?, g: ch(parts[1])?, b: ch(parts[2])?, a: a.clamp(0.0, 1.0) });
        }
    }
    None
}

// ---------------------------------------------------------------- geometry

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pt {
    pub x: f32,
    pub y: f32,
}
impl Pt {
    fn new(x: f32, y: f32) -> Pt {
        Pt { x, y }
    }
    fn lerp(self, o: Pt, t: f32) -> Pt {
        Pt::new(self.x + (o.x - self.x) * t, self.y + (o.y - self.y) * t)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Transform {
    pub a: f32,
    pub b: f32,
    pub c: f32,
    pub d: f32,
    pub e: f32,
    pub f: f32,
}
impl Transform {
    pub fn identity() -> Transform {
        Transform { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 }
    }
    pub fn translate(x: f32, y: f32) -> Transform {
        Transform { e: x, f: y, ..Transform::identity() }
    }
    pub fn scale(x: f32, y: f32) -> Transform {
        Transform { a: x, d: y, ..Transform::identity() }
    }
    pub fn rotate(deg: f32) -> Transform {
        let r = deg.to_radians();
        Transform { a: r.cos(), b: r.sin(), c: -r.sin(), d: r.cos(), e: 0.0, f: 0.0 }
    }
    /// self ∘ o  (apply o first, then self)
    pub fn mul(self, o: Transform) -> Transform {
        Transform {
            a: self.a * o.a + self.c * o.b,
            b: self.b * o.a + self.d * o.b,
            c: self.a * o.c + self.c * o.d,
            d: self.b * o.c + self.d * o.d,
            e: self.a * o.e + self.c * o.f + self.e,
            f: self.b * o.e + self.d * o.f + self.f,
        }
    }
    pub fn apply(self, p: Pt) -> Pt {
        Pt::new(self.a * p.x + self.c * p.y + self.e, self.b * p.x + self.d * p.y + self.f)
    }
    fn scale_factor(self) -> f32 {
        ((self.a * self.a + self.b * self.b).sqrt() + (self.c * self.c + self.d * self.d).sqrt()) / 2.0
    }
}

fn parse_numbers(s: &str) -> Vec<f32> {
    let mut out = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i] as char;
        if c.is_ascii_digit() || c == '-' || c == '+' || c == '.' {
            let start = i;
            if c == '-' || c == '+' {
                i += 1;
            }
            let mut seen_dot = false;
            let mut seen_exp = false;
            while i < bytes.len() {
                let ch = bytes[i] as char;
                if ch.is_ascii_digit() {
                    i += 1;
                } else if ch == '.' && !seen_dot && !seen_exp {
                    seen_dot = true;
                    i += 1;
                } else if (ch == 'e' || ch == 'E') && !seen_exp && i > start {
                    seen_exp = true;
                    i += 1;
                    if i < bytes.len() && (bytes[i] == b'-' || bytes[i] == b'+') {
                        i += 1;
                    }
                } else {
                    break;
                }
            }
            if let Ok(v) = s[start..i].parse::<f32>() {
                if v.is_finite() {
                    out.push(v);
                }
            }
        } else {
            i += 1;
        }
    }
    out
}

pub fn parse_transform(s: &str) -> Transform {
    let mut result = Transform::identity();
    let lower = s.to_ascii_lowercase();
    let mut rest = lower.as_str();
    while let Some(open) = rest.find('(') {
        let name_full = &rest[..open];
        let name = name_full
            .rsplit(|c: char| !(c.is_ascii_alphabetic()))
            .next()
            .unwrap_or("");
        let Some(close) = rest[open..].find(')') else { break };
        let nums = parse_numbers(&rest[open + 1..open + close]);
        let t = match name {
            "translate" => Transform::translate(
                nums.first().copied().unwrap_or(0.0),
                nums.get(1).copied().unwrap_or(0.0),
            ),
            "scale" => Transform::scale(
                nums.first().copied().unwrap_or(1.0),
                nums.get(1).copied().unwrap_or_else(|| nums.first().copied().unwrap_or(1.0)),
            ),
            "rotate" => {
                let deg = nums.first().copied().unwrap_or(0.0);
                if nums.len() >= 3 {
                    Transform::translate(nums[1], nums[2])
                        .mul(Transform::rotate(deg))
                        .mul(Transform::translate(-nums[1], -nums[2]))
                } else {
                    Transform::rotate(deg)
                }
            }
            "matrix" if nums.len() >= 6 => Transform {
                a: nums[0],
                b: nums[1],
                c: nums[2],
                d: nums[3],
                e: nums[4],
                f: nums[5],
            },
            "skewx" => {
                let mut t = Transform::identity();
                t.c = nums.first().copied().unwrap_or(0.0).to_radians().tan();
                t
            }
            "skewy" => {
                let mut t = Transform::identity();
                t.b = nums.first().copied().unwrap_or(0.0).to_radians().tan();
                t
            }
            _ => Transform::identity(),
        };
        result = result.mul(t);
        rest = &rest[open + close + 1..];
    }
    result
}

fn cubic(p0: Pt, p1: Pt, p2: Pt, p3: Pt, out: &mut Vec<Pt>) {
    let dist = (p3.x - p0.x).hypot(p3.y - p0.y);
    let steps = ((dist / 4.0) as usize).clamp(8, 64);
    for i in 1..=steps {
        let t = i as f32 / steps as f32;
        let u = 1.0 - t;
        out.push(Pt::new(
            u * u * u * p0.x + 3.0 * u * u * t * p1.x + 3.0 * u * t * t * p2.x + t * t * t * p3.x,
            u * u * u * p0.y + 3.0 * u * u * t * p1.y + 3.0 * u * t * t * p2.y + t * t * t * p3.y,
        ));
    }
}
fn quad(p0: Pt, p1: Pt, p2: Pt, out: &mut Vec<Pt>) {
    let dist = (p2.x - p0.x).hypot(p2.y - p0.y);
    let steps = ((dist / 4.0) as usize).clamp(8, 48);
    for i in 1..=steps {
        let t = i as f32 / steps as f32;
        let u = 1.0 - t;
        out.push(Pt::new(
            u * u * p0.x + 2.0 * u * t * p1.x + t * t * p2.x,
            u * u * p0.y + 2.0 * u * t * p1.y + t * t * p2.y,
        ));
    }
}

/// One subpath: points + closed flag.
#[derive(Debug, Clone)]
pub struct SubPath {
    pub pts: Vec<Pt>,
    pub closed: bool,
}

/// Parse an SVG path `d`. Arc (A) is approximated as a line to the
/// endpoint and reported via `unsupported`.
pub fn parse_path(d: &str, unsupported: &mut BTreeSet<String>) -> Vec<SubPath> {
    #[derive(Clone, Copy, PartialEq)]
    enum Tok {
        Cmd(char),
        Num(f32),
    }
    let mut toks = Vec::new();
    let bytes = d.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i] as char;
        if c.is_ascii_alphabetic() {
            toks.push(Tok::Cmd(c));
            i += 1;
        } else if c.is_ascii_digit() || c == '-' || c == '+' || c == '.' {
            let start = i;
            if c == '-' || c == '+' {
                i += 1;
            }
            let mut dot = false;
            let mut exp = false;
            while i < bytes.len() {
                let ch = bytes[i] as char;
                if ch.is_ascii_digit() {
                    i += 1;
                } else if ch == '.' && !dot && !exp {
                    dot = true;
                    i += 1;
                } else if (ch == 'e' || ch == 'E') && !exp {
                    exp = true;
                    i += 1;
                    if i < bytes.len() && (bytes[i] == b'-' || bytes[i] == b'+') {
                        i += 1;
                    }
                } else {
                    break;
                }
            }
            if let Ok(v) = d[start..i].parse::<f32>() {
                toks.push(Tok::Num(v));
            }
        } else {
            i += 1;
        }
    }
    let mut paths: Vec<SubPath> = Vec::new();
    let mut cur: Vec<Pt> = Vec::new();
    let mut pos = Pt::new(0.0, 0.0);
    let mut start_pt = pos;
    let mut prev_cmd = ' ';
    let mut prev_ctrl: Option<Pt> = None;
    let mut idx = 0usize;
    let take = |toks: &Vec<Tok>, idx: &mut usize, n: usize| -> Option<Vec<f32>> {
        let mut v = Vec::new();
        for _ in 0..n {
            match toks.get(*idx) {
                Some(Tok::Num(x)) => {
                    v.push(*x);
                    *idx += 1;
                }
                _ => return None,
            }
        }
        Some(v)
    };
    let flush = |paths: &mut Vec<SubPath>, cur: &mut Vec<Pt>, closed: bool| {
        if cur.len() >= 2 {
            paths.push(SubPath { pts: std::mem::take(cur), closed });
        } else {
            cur.clear();
        }
    };
    while idx < toks.len() {
        let cmd = match toks[idx] {
            Tok::Cmd(c) => {
                idx += 1;
                c
            }
            Tok::Num(_) => {
                // implicit repeat; M becomes L
                match prev_cmd {
                    'M' => 'L',
                    'm' => 'l',
                    c => c,
                }
            }
        };
        if cmd == ' ' {
            break;
        }
        prev_cmd = cmd;
        let rel = cmd.is_ascii_lowercase();
        let base = if rel { pos } else { Pt::new(0.0, 0.0) };
        match cmd.to_ascii_uppercase() {
            'M' => {
                let Some(v) = take(&toks, &mut idx, 2) else { break };
                flush(&mut paths, &mut cur, false);
                pos = Pt::new(base.x + v[0], base.y + v[1]);
                start_pt = pos;
                cur.push(pos);
                prev_ctrl = None;
            }
            'L' => {
                let Some(v) = take(&toks, &mut idx, 2) else { break };
                pos = Pt::new(base.x + v[0], base.y + v[1]);
                if cur.is_empty() {
                    cur.push(start_pt);
                }
                cur.push(pos);
                prev_ctrl = None;
            }
            'H' => {
                let Some(v) = take(&toks, &mut idx, 1) else { break };
                pos = Pt::new(base.x + v[0], pos.y);
                cur.push(pos);
                prev_ctrl = None;
            }
            'V' => {
                let Some(v) = take(&toks, &mut idx, 1) else { break };
                pos = Pt::new(pos.x, base.y + v[0]);
                cur.push(pos);
                prev_ctrl = None;
            }
            'C' => {
                let Some(v) = take(&toks, &mut idx, 6) else { break };
                let p1 = Pt::new(base.x + v[0], base.y + v[1]);
                let p2 = Pt::new(base.x + v[2], base.y + v[3]);
                let p3 = Pt::new(base.x + v[4], base.y + v[5]);
                if cur.is_empty() {
                    cur.push(pos);
                }
                cubic(pos, p1, p2, p3, &mut cur);
                prev_ctrl = Some(p2);
                pos = p3;
            }
            'S' => {
                let Some(v) = take(&toks, &mut idx, 4) else { break };
                let p1 = prev_ctrl.map(|c| Pt::new(2.0 * pos.x - c.x, 2.0 * pos.y - c.y)).unwrap_or(pos);
                let p2 = Pt::new(base.x + v[0], base.y + v[1]);
                let p3 = Pt::new(base.x + v[2], base.y + v[3]);
                if cur.is_empty() {
                    cur.push(pos);
                }
                cubic(pos, p1, p2, p3, &mut cur);
                prev_ctrl = Some(p2);
                pos = p3;
            }
            'Q' => {
                let Some(v) = take(&toks, &mut idx, 4) else { break };
                let p1 = Pt::new(base.x + v[0], base.y + v[1]);
                let p2 = Pt::new(base.x + v[2], base.y + v[3]);
                if cur.is_empty() {
                    cur.push(pos);
                }
                quad(pos, p1, p2, &mut cur);
                prev_ctrl = Some(p1);
                pos = p2;
            }
            'T' => {
                let Some(v) = take(&toks, &mut idx, 2) else { break };
                let p1 = prev_ctrl.map(|c| Pt::new(2.0 * pos.x - c.x, 2.0 * pos.y - c.y)).unwrap_or(pos);
                let p2 = Pt::new(base.x + v[0], base.y + v[1]);
                if cur.is_empty() {
                    cur.push(pos);
                }
                quad(pos, p1, p2, &mut cur);
                prev_ctrl = Some(p1);
                pos = p2;
            }
            'A' => {
                let Some(v) = take(&toks, &mut idx, 7) else { break };
                unsupported.insert("svg arc path segment (approximated as line)".into());
                pos = Pt::new(base.x + v[5], base.y + v[6]);
                cur.push(pos);
                prev_ctrl = None;
            }
            'Z' => {
                pos = start_pt;
                flush(&mut paths, &mut cur, true);
                prev_ctrl = None;
            }
            _ => {
                unsupported.insert(format!("svg path command {cmd}"));
                break;
            }
        }
    }
    flush(&mut paths, &mut cur, false);
    paths
}

fn ellipse_pts(cx: f32, cy: f32, rx: f32, ry: f32) -> Vec<Pt> {
    let steps = 64;
    (0..steps)
        .map(|i| {
            let a = i as f32 / steps as f32 * std::f32::consts::TAU;
            Pt::new(cx + rx * a.cos(), cy + ry * a.sin())
        })
        .collect()
}
fn rect_pts(x: f32, y: f32, w: f32, h: f32, rx: f32, ry: f32) -> Vec<Pt> {
    if rx <= 0.0 || ry <= 0.0 {
        return vec![Pt::new(x, y), Pt::new(x + w, y), Pt::new(x + w, y + h), Pt::new(x, y + h)];
    }
    let rx = rx.min(w / 2.0);
    let ry = ry.min(h / 2.0);
    let mut pts = Vec::new();
    for (cx, cy, a0) in [
        (x + w - rx, y + ry, -90.0f32),
        (x + w - rx, y + h - ry, 0.0),
        (x + rx, y + h - ry, 90.0),
        (x + rx, y + ry, 180.0),
    ] {
        for i in 0..=8 {
            let a = (a0 + i as f32 * 90.0 / 8.0).to_radians();
            pts.push(Pt::new(cx + rx * a.cos(), cy + ry * a.sin()));
        }
    }
    pts
}

// ---------------------------------------------------------------- canvas

#[derive(Debug, Clone)]
pub enum Paint {
    Solid(Color),
    Linear { x1: f32, y1: f32, x2: f32, y2: f32, stops: Vec<(f32, Color)>, bbox: bool },
    Radial { cx: f32, cy: f32, r: f32, stops: Vec<(f32, Color)>, bbox: bool },
}
impl Paint {
    fn color_at(&self, p: Pt, bbox: (f32, f32, f32, f32)) -> Color {
        match self {
            Paint::Solid(c) => *c,
            Paint::Linear { x1, y1, x2, y2, stops, bbox: bb } => {
                let (mut ax, mut ay, mut bx, mut by) = (*x1, *y1, *x2, *y2);
                if *bb {
                    ax = bbox.0 + x1 * (bbox.2 - bbox.0);
                    ay = bbox.1 + y1 * (bbox.3 - bbox.1);
                    bx = bbox.0 + x2 * (bbox.2 - bbox.0);
                    by = bbox.1 + y2 * (bbox.3 - bbox.1);
                }
                let dx = bx - ax;
                let dy = by - ay;
                let len2 = dx * dx + dy * dy;
                let t = if len2 <= 0.0 { 0.0 } else { ((p.x - ax) * dx + (p.y - ay) * dy) / len2 };
                sample_stops(stops, t)
            }
            Paint::Radial { cx, cy, r, stops, bbox: bb } => {
                let (mut ccx, mut ccy, mut rr) = (*cx, *cy, *r);
                if *bb {
                    ccx = bbox.0 + cx * (bbox.2 - bbox.0);
                    ccy = bbox.1 + cy * (bbox.3 - bbox.1);
                    rr = r * (bbox.2 - bbox.0).max(bbox.3 - bbox.1);
                }
                let t = if rr <= 0.0 { 1.0 } else { (p.x - ccx).hypot(p.y - ccy) / rr };
                sample_stops(stops, t)
            }
        }
    }
    fn with_alpha(&self, a: f32) -> Paint {
        match self {
            Paint::Solid(c) => Paint::Solid(c.with_alpha(a)),
            Paint::Linear { x1, y1, x2, y2, stops, bbox } => Paint::Linear {
                x1: *x1,
                y1: *y1,
                x2: *x2,
                y2: *y2,
                stops: stops.iter().map(|(t, c)| (*t, c.with_alpha(a))).collect(),
                bbox: *bbox,
            },
            Paint::Radial { cx, cy, r, stops, bbox } => Paint::Radial {
                cx: *cx,
                cy: *cy,
                r: *r,
                stops: stops.iter().map(|(t, c)| (*t, c.with_alpha(a))).collect(),
                bbox: *bbox,
            },
        }
    }
}
fn sample_stops(stops: &[(f32, Color)], t: f32) -> Color {
    if stops.is_empty() {
        return Color::TRANSPARENT;
    }
    let t = t.clamp(0.0, 1.0);
    if t <= stops[0].0 {
        return stops[0].1;
    }
    for w in stops.windows(2) {
        if t <= w[1].0 {
            let span = (w[1].0 - w[0].0).max(1e-6);
            return w[0].1.lerp(w[1].1, (t - w[0].0) / span);
        }
    }
    stops[stops.len() - 1].1
}

pub struct Canvas {
    pub w: u32,
    pub h: u32,
    /// RGBA f32 premultiplied? No: straight alpha, values 0..1.
    px: Vec<[f32; 4]>,
}
impl Canvas {
    pub fn new(w: u32, h: u32, bg: Color) -> Canvas {
        Canvas { w, h, px: vec![[bg.r, bg.g, bg.b, bg.a]; (w * h) as usize] }
    }
    fn blend(&mut self, x: i32, y: i32, c: Color) {
        if x < 0 || y < 0 || x >= self.w as i32 || y >= self.h as i32 || c.a <= 0.0 {
            return;
        }
        let i = (y as u32 * self.w + x as u32) as usize;
        let d = self.px[i];
        let sa = c.a.clamp(0.0, 1.0);
        let da = d[3];
        let oa = sa + da * (1.0 - sa);
        if oa <= 0.0 {
            return;
        }
        for k in 0..3 {
            let sc = [c.r, c.g, c.b][k];
            self.px[i][k] = (sc * sa + d[k] * da * (1.0 - sa)) / oa;
        }
        self.px[i][3] = oa;
    }
    /// Fill polygons (device space). even_odd selects fill rule.
    pub fn fill(&mut self, paths: &[SubPath], paint: &Paint, even_odd: bool) {
        let mut bbox = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for sp in paths {
            for p in &sp.pts {
                bbox.0 = bbox.0.min(p.x);
                bbox.1 = bbox.1.min(p.y);
                bbox.2 = bbox.2.max(p.x);
                bbox.3 = bbox.3.max(p.y);
            }
        }
        if bbox.0 == f32::MAX {
            return;
        }
        let y0 = bbox.1.floor().max(0.0) as i32;
        let y1 = bbox.3.ceil().min(self.h as f32) as i32;
        // edges: (x1,y1,x2,y2,dir)
        let mut edges: Vec<(f32, f32, f32, f32, i32)> = Vec::new();
        for sp in paths {
            let n = sp.pts.len();
            if n < 2 {
                continue;
            }
            for i in 0..n {
                let a = sp.pts[i];
                let b = sp.pts[(i + 1) % n];
                if (a.y - b.y).abs() < 1e-9 {
                    continue;
                }
                let dir = if b.y > a.y { 1 } else { -1 };
                edges.push((a.x, a.y, b.x, b.y, dir));
            }
        }
        for y in y0..y1 {
            let cy = y as f32 + 0.5;
            let mut hits: Vec<(f32, i32)> = Vec::new();
            for (x1, ey1, x2, ey2, dir) in &edges {
                let (lo, hi) = if ey1 < ey2 { (*ey1, *ey2) } else { (*ey2, *ey1) };
                if cy >= lo && cy < hi {
                    let t = (cy - ey1) / (ey2 - ey1);
                    hits.push((x1 + t * (x2 - x1), *dir));
                }
            }
            if hits.is_empty() {
                continue;
            }
            hits.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
            let mut winding = 0i32;
            let mut inside_from: Option<f32> = None;
            for (hx, dir) in &hits {
                let was = if even_odd { winding % 2 != 0 } else { winding != 0 };
                winding += dir;
                let now = if even_odd { winding % 2 != 0 } else { winding != 0 };
                if !was && now {
                    inside_from = Some(*hx);
                } else if was && !now {
                    if let Some(xa) = inside_from.take() {
                        self.fill_span(y, xa, *hx, paint, bbox);
                    }
                }
            }
        }
    }
    fn fill_span(&mut self, y: i32, xa: f32, xb: f32, paint: &Paint, bbox: (f32, f32, f32, f32)) {
        let x0 = xa.floor().max(0.0) as i32;
        let x1 = xb.ceil().min(self.w as f32) as i32;
        for x in x0..x1 {
            // horizontal coverage for AA at edges (vertical handled by SS)
            let cov = ((x as f32 + 1.0).min(xb) - (x as f32).max(xa)).clamp(0.0, 1.0);
            if cov <= 0.0 {
                continue;
            }
            let c = paint.color_at(Pt::new(x as f32 + 0.5, y as f32 + 0.5), bbox);
            self.blend(x, y, c.with_alpha(cov));
        }
    }
    pub fn stroke(&mut self, paths: &[SubPath], paint: &Paint, width: f32) {
        if width <= 0.0 {
            return;
        }
        let half = width / 2.0;
        for sp in paths {
            let n = sp.pts.len();
            if n < 2 {
                continue;
            }
            let segs = if sp.closed { n } else { n - 1 };
            let mut quads: Vec<SubPath> = Vec::new();
            for i in 0..segs {
                let a = sp.pts[i];
                let b = sp.pts[(i + 1) % n];
                let dx = b.x - a.x;
                let dy = b.y - a.y;
                let len = dx.hypot(dy);
                if len < 1e-6 {
                    continue;
                }
                let nx = -dy / len * half;
                let ny = dx / len * half;
                quads.push(SubPath {
                    pts: vec![
                        Pt::new(a.x + nx, a.y + ny),
                        Pt::new(b.x + nx, b.y + ny),
                        Pt::new(b.x - nx, b.y - ny),
                        Pt::new(a.x - nx, a.y - ny),
                    ],
                    closed: true,
                });
                // round join/cap
                quads.push(SubPath { pts: ellipse_pts(b.x, b.y, half, half), closed: true });
            }
            if !sp.closed {
                quads.push(SubPath { pts: ellipse_pts(sp.pts[0].x, sp.pts[0].y, half, half), closed: true });
            }
            // Fill each piece separately: overlapping quads/joins in one
            // nonzero-winding pass can cancel where orientations differ,
            // which showed as a dotted stroke.
            for piece in &quads {
                self.fill(std::slice::from_ref(piece), paint, false);
            }
        }
    }
    /// Downsample by SS and return RGBA8.
    pub fn to_rgba8(&self) -> Vec<u8> {
        let ow = self.w / SS;
        let oh = self.h / SS;
        let mut out = vec![0u8; (ow * oh * 4) as usize];
        for y in 0..oh {
            for x in 0..ow {
                let mut acc = [0f32; 4];
                for dy in 0..SS {
                    for dx in 0..SS {
                        let p = self.px[((y * SS + dy) * self.w + x * SS + dx) as usize];
                        // premultiply for correct averaging
                        acc[0] += p[0] * p[3];
                        acc[1] += p[1] * p[3];
                        acc[2] += p[2] * p[3];
                        acc[3] += p[3];
                    }
                }
                let n = (SS * SS) as f32;
                let a = acc[3] / n;
                let i = ((y * ow + x) * 4) as usize;
                if a > 0.0 {
                    out[i] = (acc[0] / n / a * 255.0).round().clamp(0.0, 255.0) as u8;
                    out[i + 1] = (acc[1] / n / a * 255.0).round().clamp(0.0, 255.0) as u8;
                    out[i + 2] = (acc[2] / n / a * 255.0).round().clamp(0.0, 255.0) as u8;
                }
                out[i + 3] = (a * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
        out
    }
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let rgba = self.to_rgba8();
        let ow = self.w / SS;
        let i = ((y * ow + x) * 4) as usize;
        [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
    }
}

// PNG encoder: stored (uncompressed) zlib blocks — valid PNG, no deps.
fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}
fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &x in data {
        a = (a + x as u32) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}
pub fn encode_png(w: u32, h: u32, rgba: &[u8]) -> Vec<u8> {
    let mut raw = Vec::with_capacity((w * h * 4 + h) as usize);
    for y in 0..h {
        raw.push(0u8);
        raw.extend_from_slice(&rgba[(y * w * 4) as usize..((y + 1) * w * 4) as usize]);
    }
    let mut zlib = vec![0x78u8, 0x01];
    let mut chunks = raw.chunks(65535).peekable();
    while let Some(chunk) = chunks.next() {
        let last = chunks.peek().is_none();
        zlib.push(if last { 1 } else { 0 });
        let len = chunk.len() as u16;
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(chunk);
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());
    let mut png = vec![137u8, 80, 78, 71, 13, 10, 26, 10];
    let chunk = |png: &mut Vec<u8>, name: &[u8; 4], data: &[u8]| {
        png.extend_from_slice(&(data.len() as u32).to_be_bytes());
        png.extend_from_slice(name);
        png.extend_from_slice(data);
        let mut crc_data = name.to_vec();
        crc_data.extend_from_slice(data);
        png.extend_from_slice(&crc32(&crc_data).to_be_bytes());
    };
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    chunk(&mut png, b"IHDR", &ihdr);
    chunk(&mut png, b"IDAT", &zlib);
    chunk(&mut png, b"IEND", &[]);
    png
}

// ---------------------------------------------------------------- requests

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VectorRequest {
    pub source: String,
    pub output: String,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    #[serde(default = "default_fps")]
    pub fps: u32,
    /// MP4 duration; default = source animation duration or 2000ms.
    #[serde(default)]
    pub duration_ms: Option<u64>,
    /// Single-frame time for PNG output.
    #[serde(default)]
    pub at_ms: u64,
    #[serde(default)]
    pub background: Option<String>,
    /// Also write frame_%04d.png sequence here.
    #[serde(default)]
    pub frames_dir: Option<String>,
}
fn default_fps() -> u32 {
    30
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TextAnimRequest {
    pub text: String,
    pub output: String,
    #[serde(default = "default_text_w")]
    pub width: u32,
    #[serde(default = "default_text_h")]
    pub height: u32,
    #[serde(default = "default_fps")]
    pub fps: u32,
    #[serde(default = "default_text_dur")]
    pub duration_ms: u64,
    /// fade | slide | typewriter | pop | wave | none
    #[serde(default = "default_effect")]
    pub effect: String,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub background: Option<String>,
    #[serde(default)]
    pub font_size: Option<f32>,
    /// Caller font file; default bundled Liberation Sans.
    #[serde(default)]
    pub font_path: Option<String>,
    #[serde(default)]
    pub frames_dir: Option<String>,
}
fn default_text_w() -> u32 {
    1280
}
fn default_text_h() -> u32 {
    720
}
fn default_text_dur() -> u64 {
    2000
}
fn default_effect() -> String {
    "fade".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VectorResult {
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub frames: u64,
    pub duration_ms: u64,
    pub measured_ms: Option<u64>,
    pub verified: bool,
    pub renderer: String,
    pub unsupported: Vec<String>,
    pub frames_dir: Option<String>,
}

fn read_bounded(path: &Path) -> Result<String, DriverError> {
    let meta = std::fs::metadata(path).map_err(|e| inp(format!("{}: {e}", path.display())))?;
    if meta.len() > MAX_INPUT_BYTES {
        return Err(inp(format!("{} is {} bytes, over the 16 MiB vector input cap", path.display(), meta.len())));
    }
    std::fs::read_to_string(path).map_err(|e| inp(format!("{}: {e}", path.display())))
}

fn check_dims(w: u32, h: u32) -> Result<(), DriverError> {
    if w == 0 || h == 0 || w > MAX_DIM || h > MAX_DIM {
        return Err(inp(format!("canvas {w}x{h} outside 1..={MAX_DIM}")));
    }
    Ok(())
}

struct FrameSink {
    output: PathBuf,
    w: u32,
    h: u32,
    frames_dir: Option<PathBuf>,
    written: u64,
    child: Option<std::process::Child>,
}
impl FrameSink {
    fn open(output: &str, w: u32, h: u32, fps: u32, frames_dir: Option<&str>) -> Result<FrameSink, DriverError> {
        check_dims(w, h)?;
        if !(1..=120).contains(&fps) {
            return Err(inp(format!("fps {fps} outside 1..=120")));
        }
        let out = PathBuf::from(output);
        if let Some(parent) = out.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|e| inp(format!("{}: {e}", parent.display())))?;
            }
        }
        let fd = frames_dir.map(PathBuf::from);
        if let Some(d) = &fd {
            std::fs::create_dir_all(d).map_err(|e| inp(format!("{}: {e}", d.display())))?;
        }
        let is_png = out.extension().map(|e| e.eq_ignore_ascii_case("png")).unwrap_or(false);
        let child = if is_png {
            None
        } else {
            let (ew, eh) = (w - w % 2, h - h % 2);
            if ew == 0 || eh == 0 {
                return Err(inp("mp4 canvas too small"));
            }
            let c = Command::new("ffmpeg")
                .args([
                    "-y", "-v", "error",
                    "-f", "rawvideo", "-pix_fmt", "rgba",
                    "-s", &format!("{w}x{h}"),
                    "-r", &fps.to_string(),
                    "-i", "-",
                    "-vf", &format!("scale={ew}:{eh}"),
                    "-c:v", "libx264", "-pix_fmt", "yuv420p",
                    "-r", &fps.to_string(),
                ])
                .arg(&out)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| DriverError::MissingTool(format!("ffmpeg: {e}")))?;
            Some(c)
        };
        Ok(FrameSink { output: out, w, h, frames_dir: fd, written: 0, child })
    }
    fn is_png(&self) -> bool {
        self.child.is_none()
    }
    fn push(&mut self, rgba: &[u8]) -> Result<(), DriverError> {
        if let Some(d) = &self.frames_dir {
            let p = d.join(format!("frame_{:04}.png", self.written));
            std::fs::write(&p, encode_png(self.w, self.h, rgba))
                .map_err(|e| inp(format!("{}: {e}", p.display())))?;
        }
        if let Some(child) = &mut self.child {
            let stdin = child.stdin.as_mut().ok_or_else(|| inp("ffmpeg stdin closed"))?;
            stdin.write_all(rgba).map_err(|e| DriverError::FfmpegError(format!("ffmpeg pipe: {e}")))?;
        } else {
            std::fs::write(&self.output, encode_png(self.w, self.h, rgba))
                .map_err(|e| inp(format!("{}: {e}", self.output.display())))?;
        }
        self.written += 1;
        Ok(())
    }
    fn finish(mut self) -> Result<u64, DriverError> {
        if let Some(mut child) = self.child.take() {
            drop(child.stdin.take());
            let out = child.wait_with_output().map_err(|e| DriverError::FfmpegError(e.to_string()))?;
            if !out.status.success() {
                return Err(DriverError::FfmpegError(format!(
                    "ffmpeg encode failed: {}",
                    String::from_utf8_lossy(&out.stderr).chars().take(400).collect::<String>()
                )));
            }
        }
        Ok(self.written)
    }
}

fn probe_duration_ms(path: &Path) -> Option<u64> {
    let out = Command::new("ffprobe")
        .args(["-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0"])
        .arg(path)
        .output()
        .ok()?;
    let s = String::from_utf8_lossy(&out.stdout);
    s.trim().parse::<f64>().ok().map(|d| (d * 1000.0).round() as u64)
}

fn render_frames<F>(
    output: &str,
    w: u32,
    h: u32,
    fps: u32,
    duration_ms: u64,
    at_ms: u64,
    frames_dir: Option<&str>,
    renderer: &str,
    unsupported: BTreeSet<String>,
    mut frame_fn: F,
) -> Result<VectorResult, DriverError>
where
    F: FnMut(f32) -> Canvas,
{
    render_rgba_frames(
        output, w, h, fps, duration_ms, at_ms, frames_dir, renderer, unsupported,
        |t| frame_fn(t).to_rgba8(),
    )
}

/// Shared frame sink for native renderers (vector-motion + scene3d):
/// frame_fn returns RGBA8 at w*h. PNG = single frame at at_ms,
/// otherwise MP4 via ffmpeg rawvideo pipe + ffprobe verification.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_rgba_frames<F>(
    output: &str,
    w: u32,
    h: u32,
    fps: u32,
    duration_ms: u64,
    at_ms: u64,
    frames_dir: Option<&str>,
    renderer: &str,
    unsupported: BTreeSet<String>,
    mut frame_fn: F,
) -> Result<VectorResult, DriverError>
where
    F: FnMut(f32) -> Vec<u8>,
{
    let mut sink = FrameSink::open(output, w, h, fps, frames_dir)?;
    let (frames, dur) = if sink.is_png() {
        let rgba = frame_fn(at_ms as f32 / 1000.0);
        sink.push(&rgba)?;
        (1u64, 0u64)
    } else {
        let frames = ((duration_ms as f64 / 1000.0) * fps as f64).round().max(1.0) as u64;
        if frames > MAX_FRAMES {
            return Err(inp(format!("{frames} frames over the {MAX_FRAMES} cap; shorten duration or fps")));
        }
        for i in 0..frames {
            let t = i as f32 / fps as f32;
            let rgba = frame_fn(t);
            sink.push(&rgba)?;
        }
        (frames, duration_ms)
    };
    let written = sink.finish()?;
    let measured = if dur > 0 { probe_duration_ms(Path::new(output)) } else { None };
    let verified = match measured {
        Some(m) => (m as i64 - dur as i64).abs() <= 150,
        None => dur == 0 && Path::new(output).exists(),
    };
    Ok(VectorResult {
        output: output.to_string(),
        width: w,
        height: h,
        fps,
        frames: written.max(frames),
        duration_ms: dur,
        measured_ms: measured,
        verified,
        renderer: renderer.to_string(),
        unsupported: unsupported.into_iter().collect(),
        frames_dir: frames_dir.map(|s| s.to_string()),
    })
}

// ---------------------------------------------------------------- text

const BUNDLED_FONT: &[u8] = include_bytes!("../assets/LiberationSans-Regular.ttf");

/// Arabic-script presentation forms by codepoint: (letter,
/// [isolated, initial, medial, final]), 0 = form does not exist.
/// Numeric Unicode data only — no Arabic-script string bytes are
/// compiled into the binary (English-only build rule). The former
/// arabic_reshaper dependency stored these as string tables and
/// failed the english-gate artifact scan; shaping behaviour for
/// fa/ps text is preserved by `reshape_arabic` below.
const PRESENTATION_FORMS: &[(u32, [u32; 4])] = &[
    (0x0621, [0xfe80, 0, 0, 0]),
    (0x0622, [0xfe81, 0, 0, 0xfe82]),
    (0x0623, [0xfe83, 0, 0, 0xfe84]),
    (0x0624, [0xfe85, 0, 0, 0xfe86]),
    (0x0625, [0xfe87, 0, 0, 0xfe88]),
    (0x0626, [0xfe89, 0xfe8b, 0xfe8c, 0xfe8a]),
    (0x0627, [0xfe8d, 0, 0, 0xfe8e]),
    (0x0628, [0xfe8f, 0xfe91, 0xfe92, 0xfe90]),
    (0x0629, [0xfe93, 0, 0, 0xfe94]),
    (0x062a, [0xfe95, 0xfe97, 0xfe98, 0xfe96]),
    (0x062b, [0xfe99, 0xfe9b, 0xfe9c, 0xfe9a]),
    (0x062c, [0xfe9d, 0xfe9f, 0xfea0, 0xfe9e]),
    (0x062d, [0xfea1, 0xfea3, 0xfea4, 0xfea2]),
    (0x062e, [0xfea5, 0xfea7, 0xfea8, 0xfea6]),
    (0x062f, [0xfea9, 0, 0, 0xfeaa]),
    (0x0630, [0xfeab, 0, 0, 0xfeac]),
    (0x0631, [0xfead, 0, 0, 0xfeae]),
    (0x0632, [0xfeaf, 0, 0, 0xfeb0]),
    (0x0633, [0xfeb1, 0xfeb3, 0xfeb4, 0xfeb2]),
    (0x0634, [0xfeb5, 0xfeb7, 0xfeb8, 0xfeb6]),
    (0x0635, [0xfeb9, 0xfebb, 0xfebc, 0xfeba]),
    (0x0636, [0xfebd, 0xfebf, 0xfec0, 0xfebe]),
    (0x0637, [0xfec1, 0xfec3, 0xfec4, 0xfec2]),
    (0x0638, [0xfec5, 0xfec7, 0xfec8, 0xfec6]),
    (0x0639, [0xfec9, 0xfecb, 0xfecc, 0xfeca]),
    (0x063a, [0xfecd, 0xfecf, 0xfed0, 0xfece]),
    (0x0641, [0xfed1, 0xfed3, 0xfed4, 0xfed2]),
    (0x0642, [0xfed5, 0xfed7, 0xfed8, 0xfed6]),
    (0x0643, [0xfed9, 0xfedb, 0xfedc, 0xfeda]),
    (0x0644, [0xfedd, 0xfedf, 0xfee0, 0xfede]),
    (0x0645, [0xfee1, 0xfee3, 0xfee4, 0xfee2]),
    (0x0646, [0xfee5, 0xfee7, 0xfee8, 0xfee6]),
    (0x0647, [0xfee9, 0xfeeb, 0xfeec, 0xfeea]),
    (0x0648, [0xfeed, 0, 0, 0xfeee]),
    (0x0649, [0xfeef, 0xfbe8, 0xfbe9, 0xfef0]),
    (0x064a, [0xfef1, 0xfef3, 0xfef4, 0xfef2]),
    (0x0671, [0xfb50, 0, 0, 0xfb51]),
    (0x0677, [0xfbdd, 0, 0, 0]),
    (0x0679, [0xfb66, 0xfb68, 0xfb69, 0xfb67]),
    (0x067a, [0xfb5e, 0xfb60, 0xfb61, 0xfb5f]),
    (0x067b, [0xfb52, 0xfb54, 0xfb55, 0xfb53]),
    (0x067e, [0xfb56, 0xfb58, 0xfb59, 0xfb57]),
    (0x067f, [0xfb62, 0xfb64, 0xfb65, 0xfb63]),
    (0x0680, [0xfb5a, 0xfb5c, 0xfb5d, 0xfb5b]),
    (0x0683, [0xfb76, 0xfb78, 0xfb79, 0xfb77]),
    (0x0684, [0xfb72, 0xfb74, 0xfb75, 0xfb73]),
    (0x0686, [0xfb7a, 0xfb7c, 0xfb7d, 0xfb7b]),
    (0x0687, [0xfb7e, 0xfb80, 0xfb81, 0xfb7f]),
    (0x0688, [0xfb88, 0, 0, 0xfb89]),
    (0x068c, [0xfb84, 0, 0, 0xfb85]),
    (0x068d, [0xfb82, 0, 0, 0xfb83]),
    (0x068e, [0xfb86, 0, 0, 0xfb87]),
    (0x0691, [0xfb8c, 0, 0, 0xfb8d]),
    (0x0698, [0xfb8a, 0, 0, 0xfb8b]),
    (0x06a4, [0xfb6a, 0xfb6c, 0xfb6d, 0xfb6b]),
    (0x06a6, [0xfb6e, 0xfb70, 0xfb71, 0xfb6f]),
    (0x06a9, [0xfb8e, 0xfb90, 0xfb91, 0xfb8f]),
    (0x06ad, [0xfbd3, 0xfbd5, 0xfbd6, 0xfbd4]),
    (0x06af, [0xfb92, 0xfb94, 0xfb95, 0xfb93]),
    (0x06b1, [0xfb9a, 0xfb9c, 0xfb9d, 0xfb9b]),
    (0x06b3, [0xfb96, 0xfb98, 0xfb99, 0xfb97]),
    (0x06ba, [0xfb9e, 0, 0, 0xfb9f]),
    (0x06bb, [0xfba0, 0xfba2, 0xfba3, 0xfba1]),
    (0x06be, [0xfbaa, 0xfbac, 0xfbad, 0xfbab]),
    (0x06c0, [0xfba4, 0, 0, 0xfba5]),
    (0x06c1, [0xfba6, 0xfba8, 0xfba9, 0xfba7]),
    (0x06c5, [0xfbe0, 0, 0, 0xfbe1]),
    (0x06c6, [0xfbd9, 0, 0, 0xfbda]),
    (0x06c7, [0xfbd7, 0, 0, 0xfbd8]),
    (0x06c8, [0xfbdb, 0, 0, 0xfbdc]),
    (0x06c9, [0xfbe2, 0, 0, 0xfbe3]),
    (0x06cb, [0xfbde, 0, 0, 0xfbdf]),
    (0x06cc, [0xfbfc, 0xfbfe, 0xfbff, 0xfbfd]),
    (0x06d0, [0xfbe4, 0xfbe6, 0xfbe7, 0xfbe5]),
    (0x06d2, [0xfbae, 0, 0, 0xfbaf]),
    (0x06d3, [0xfbb0, 0, 0, 0xfbb1]),
];

fn presentation_forms(c: char) -> Option<[u32; 4]> {
    PRESENTATION_FORMS
        .iter()
        .find(|(base, _)| *base == c as u32)
        .map(|(_, forms)| *forms)
}

/// Combining marks that do not break joining (harakat etc.).
fn joining_transparent(c: char) -> bool {
    matches!(c as u32, 0x064b..=0x0652 | 0x0670 | 0x0654 | 0x0655)
}

/// Reshape Arabic-script text to presentation forms for display
/// (logical order preserved; `shape_display` then applies bidi
/// reordering). Joining is decided from the form table: a letter
/// with initial/medial forms joins to the next letter, a letter
/// with a final form joins to the previous one. ZWNJ breaks joining,
/// ZWJ forces it, tatweel joins both sides, and the lam-alef
/// ligatures are formed. Letters without presentation forms in
/// Unicode (e.g. Pashto-specific letters) pass through unchanged,
/// exactly as with the former reshaper dependency.
pub fn reshape_arabic(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let joins_to_next = |i: usize| -> bool {
        // Does chars[i] connect to the following letter?
        match chars[i] {
            '\u{200d}' => true,                    // ZWJ
            '\u{0640}' => true,                    // tatweel
            c => presentation_forms(c).map(|f| f[1] != 0 || f[2] != 0).unwrap_or(false),
        }
    };
    let joins_to_prev = |i: usize| -> bool {
        match chars[i] {
            '\u{200d}' => true,
            '\u{0640}' => true,
            c => presentation_forms(c).map(|f| f[3] != 0).unwrap_or(false),
        }
    };
    let prev_joining = |i: usize| -> bool {
        let mut j = i;
        while j > 0 {
            j -= 1;
            let c = chars[j];
            if joining_transparent(c) {
                continue;
            }
            if c == '\u{200c}' {
                return false; // ZWNJ breaks the join
            }
            return joins_to_next(j) && joins_to_prev(i);
        }
        false
    };
    let next_joining = |i: usize| -> bool {
        let mut j = i + 1;
        while j < chars.len() {
            let c = chars[j];
            if joining_transparent(c) {
                j += 1;
                continue;
            }
            if c == '\u{200c}' {
                return false;
            }
            return joins_to_next(i) && joins_to_prev(j);
        }
        false
    };
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\u{200c}' || c == '\u{200d}' {
            i += 1; // display-only: joiners have no glyph here
            continue;
        }
        // Lam-alef ligature (isolated/final presentation forms).
        if c as u32 == 0x0644 && i + 1 < chars.len() {
            let ligature = match chars[i + 1] as u32 {
                0x0622 => Some((0xfef5, 0xfef6)),
                0x0623 => Some((0xfef7, 0xfef8)),
                0x0625 => Some((0xfef9, 0xfefa)),
                0x0627 => Some((0xfefb, 0xfefc)),
                _ => None,
            };
            if let Some((isolated, final_form)) = ligature {
                let cp = if prev_joining(i) { final_form } else { isolated };
                out.push(char::from_u32(cp).unwrap_or(c));
                i += 2;
                continue;
            }
        }
        match presentation_forms(c) {
            Some(forms) => {
                let prev = prev_joining(i);
                let next = next_joining(i);
                let cp = if prev && next && forms[2] != 0 {
                    forms[2] // medial
                } else if prev && forms[3] != 0 {
                    forms[3] // final
                } else if next && forms[1] != 0 {
                    forms[1] // initial
                } else if forms[0] != 0 {
                    forms[0] // isolated
                } else {
                    c as u32
                };
                out.push(char::from_u32(cp).unwrap_or(c));
            }
            None => out.push(c),
        }
        i += 1;
    }
    out
}

/// Logical -> visual order with presentation forms (Persian/Arabic).
/// Display only; Latin passes through bidi reordering unchanged.
pub fn shape_display(logical: &str) -> String {
    logical
        .lines()
        .map(|line| {
            let reshaped = reshape_arabic(line);
            let bidi = unicode_bidi::BidiInfo::new(&reshaped, None);
            match bidi.paragraphs.first() {
                Some(para) => bidi.reorder_line(para, para.range.clone()).into_owned(),
                None => reshaped,
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

struct GlyphRun {
    font_data: Vec<u8>,
}
impl GlyphRun {
    fn load(font_path: Option<&str>) -> Result<GlyphRun, DriverError> {
        match font_path {
            Some(p) => {
                let data = std::fs::read(p).map_err(|e| inp(format!("font {p}: {e}")))?;
                if data.len() as u64 > MAX_INPUT_BYTES {
                    return Err(inp("font file over 16 MiB cap"));
                }
                // validate
                ab_glyph::FontRef::try_from_slice(&data)
                    .map_err(|e| inp(format!("font {p}: {e}")))?;
                Ok(GlyphRun { font_data: data })
            }
            None => Ok(GlyphRun { font_data: BUNDLED_FONT.to_vec() }),
        }
    }
    /// Draw one line centred at (cx, cy); returns drawn width.
    /// `reveal` 0..1 = fraction of glyphs shown (typewriter),
    /// `alpha` overall, `dx/dy` offset, `scale_mul` pop, `wave` px.
    #[allow(clippy::too_many_arguments)]
    fn draw_line(
        &self,
        canvas: &mut Canvas,
        text: &str,
        cx: f32,
        cy: f32,
        size: f32,
        color: Color,
        alpha: f32,
        dx: f32,
        dy: f32,
        scale_mul: f32,
        reveal: f32,
        wave: f32,
        time_s: f32,
    ) -> f32 {
        use ab_glyph::{Font, ScaleFont};
        let Ok(font) = ab_glyph::FontRef::try_from_slice(&self.font_data) else {
            return 0.0;
        };
        let scale = ab_glyph::PxScale::from(size * scale_mul * SS as f32);
        let scaled = font.as_scaled(scale);
        let shaped = shape_display(text);
        let chars: Vec<char> = shaped.chars().collect();
        let show = ((chars.len() as f32) * reveal.clamp(0.0, 1.0)).ceil() as usize;
        let mut widths = Vec::new();
        let mut total = 0f32;
        let mut prev: Option<ab_glyph::GlyphId> = None;
        for ch in &chars {
            let id = font.glyph_id(*ch);
            let mut adv = scaled.h_advance(id);
            if let Some(p) = prev {
                adv += scaled.kern(p, id);
            }
            widths.push(adv);
            total += adv;
            prev = Some(id);
        }
        let mut pen_x = cx * SS as f32 - total / 2.0 + dx * SS as f32;
        let baseline = cy * SS as f32 + scaled.ascent() / 2.0 + dy * SS as f32;
        for (i, ch) in chars.iter().enumerate() {
            let adv = widths[i];
            if i < show && !ch.is_whitespace() {
                let wave_dy = if wave > 0.0 {
                    (time_s * 6.0 + i as f32 * 0.7).sin() * wave * SS as f32
                } else {
                    0.0
                };
                let glyph = font.glyph_id(*ch).with_scale_and_position(
                    scale,
                    ab_glyph::point(pen_x, baseline + wave_dy),
                );
                if let Some(outlined) = font.outline_glyph(glyph) {
                    let bounds = outlined.px_bounds();
                    let c = color.with_alpha(alpha);
                    outlined.draw(|gx, gy, cov| {
                        let x = bounds.min.x as i32 + gx as i32;
                        let y = bounds.min.y as i32 + gy as i32;
                        canvas.blend(x, y, c.with_alpha(cov));
                    });
                }
            }
            pen_x += adv;
        }
        total / SS as f32
    }
    fn measure(&self, text: &str, size: f32) -> f32 {
        use ab_glyph::{Font, ScaleFont};
        let Ok(font) = ab_glyph::FontRef::try_from_slice(&self.font_data) else {
            return 0.0;
        };
        let scaled = font.as_scaled(ab_glyph::PxScale::from(size));
        let shaped = shape_display(text);
        let mut total = 0f32;
        let mut prev = None;
        for ch in shaped.chars() {
            let id = font.glyph_id(ch);
            total += scaled.h_advance(id);
            if let Some(p) = prev {
                total += scaled.kern(p, id);
            }
            prev = Some(id);
        }
        total
    }
}

fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}
fn ease_in_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub fn render_text_animation(req: &TextAnimRequest) -> Result<VectorResult, DriverError> {
    if req.text.trim().is_empty() {
        return Err(inp("text is empty"));
    }
    check_dims(req.width, req.height)?;
    let effect = req.effect.to_ascii_lowercase();
    if !["fade", "slide", "typewriter", "pop", "wave", "none"].contains(&effect.as_str()) {
        return Err(inp(format!("unknown text effect {:?} (fade|slide|typewriter|pop|wave|none)", req.effect)));
    }
    let glyphs = GlyphRun::load(req.font_path.as_deref())?;
    let color = req
        .color
        .as_deref()
        .map(|c| parse_color(c).ok_or_else(|| inp(format!("bad color {c:?}"))))
        .transpose()?
        .unwrap_or(Color::WHITE);
    let bg = req
        .background
        .as_deref()
        .map(|c| parse_color(c).ok_or_else(|| inp(format!("bad background {c:?}"))))
        .transpose()?
        .unwrap_or(Color { r: 0.05, g: 0.05, b: 0.08, a: 1.0 });
    let lines: Vec<&str> = req.text.lines().collect();
    let font_size = req.font_size.unwrap_or_else(|| {
        // fit longest line to 85% width, cap by height
        let mut size = req.height as f32 * 0.22;
        for line in &lines {
            let w = glyphs.measure(line, size);
            if w > req.width as f32 * 0.85 && w > 0.0 {
                size *= req.width as f32 * 0.85 / w;
            }
        }
        size.clamp(10.0, 400.0)
    });
    let dur_s = (req.duration_ms.max(1) as f32) / 1000.0;
    let (w, h) = (req.width, req.height);
    render_frames(
        &req.output,
        w,
        h,
        req.fps,
        req.duration_ms,
        0,
        req.frames_dir.as_deref(),
        "native-rust ab_glyph Liberation Sans text animation (no browser)",
        BTreeSet::new(),
        |t| {
            let mut canvas = Canvas::new(w * SS, h * SS, bg);
            let p = (t / dur_s).clamp(0.0, 1.0);
            let intro = ease_out((p / 0.35).clamp(0.0, 1.0));
            let (alpha, dx, dy, scale_mul, reveal, wave) = match effect.as_str() {
                "fade" => (intro, 0.0, 0.0, 1.0, 1.0, 0.0),
                "slide" => (intro, (1.0 - intro) * w as f32 * 0.25, 0.0, 1.0, 1.0, 0.0),
                "typewriter" => (1.0, 0.0, 0.0, 1.0, ease_in_out((p / 0.7).clamp(0.0, 1.0)), 0.0),
                "pop" => {
                    let s = 0.6 + 0.4 * ease_out((p / 0.3).clamp(0.0, 1.0))
                        + if p > 0.3 && p < 0.45 { ((p - 0.3) / 0.15 * std::f32::consts::PI).sin() * 0.06 } else { 0.0 };
                    (intro, 0.0, 0.0, s, 1.0, 0.0)
                }
                "wave" => (intro, 0.0, 0.0, 1.0, 1.0, font_size * 0.08),
                _ => (1.0, 0.0, 0.0, 1.0, 1.0, 0.0),
            };
            let line_h = font_size * 1.35;
            let start_y = h as f32 / 2.0 - line_h * (lines.len() as f32 - 1.0) / 2.0;
            for (i, line) in lines.iter().enumerate() {
                glyphs.draw_line(
                    &mut canvas,
                    line,
                    w as f32 / 2.0,
                    start_y + i as f32 * line_h,
                    font_size,
                    color,
                    alpha,
                    dx,
                    dy,
                    scale_mul,
                    reveal,
                    wave,
                    t,
                );
            }
            canvas
        },
    )
}

// ---------------------------------------------------------------- SVG

#[derive(Debug, Clone, Default)]
struct SvgNode {
    tag: String,
    attrs: BTreeMap<String, String>,
    children: Vec<SvgNode>,
    text: String,
}

fn xml_unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

fn parse_svg(src: &str) -> Result<SvgNode, DriverError> {
    let bytes = src.as_bytes();
    let mut i = 0usize;
    let mut stack: Vec<SvgNode> = vec![SvgNode { tag: "#root".into(), ..Default::default() }];
    let mut depth = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            if src[i..].starts_with("<!--") {
                match src[i..].find("-->") {
                    Some(e) => i += e + 3,
                    None => break,
                }
                continue;
            }
            if src[i..].starts_with("<?") || src[i..].starts_with("<!") {
                match src[i..].find('>') {
                    Some(e) => i += e + 1,
                    None => break,
                }
                continue;
            }
            let Some(end) = src[i..].find('>') else {
                return Err(inp("svg: unterminated tag"));
            };
            let inside = &src[i + 1..i + end];
            i += end + 1;
            if let Some(name) = inside.strip_prefix('/') {
                let name = name.trim().to_ascii_lowercase();
                if stack.len() > 1 {
                    let node = stack.pop().unwrap();
                    depth = depth.saturating_sub(1);
                    if node.tag != name {
                        // tolerate mismatched close by still attaching
                    }
                    stack.last_mut().unwrap().children.push(node);
                }
                continue;
            }
            let self_close = inside.trim_end().ends_with('/');
            let inside = inside.trim_end().strip_suffix('/').unwrap_or(inside);
            let mut parts = inside.splitn(2, |c: char| c.is_whitespace());
            let tag = parts.next().unwrap_or("").to_ascii_lowercase();
            if tag.is_empty() {
                continue;
            }
            let attr_src = parts.next().unwrap_or("");
            let mut attrs = BTreeMap::new();
            let ab = attr_src.as_bytes();
            let mut j = 0usize;
            while j < ab.len() {
                while j < ab.len() && (ab[j] as char).is_whitespace() {
                    j += 1;
                }
                if j >= ab.len() {
                    break;
                }
                let name_start = j;
                while j < ab.len() && !(ab[j] as char).is_whitespace() && ab[j] != b'=' {
                    j += 1;
                }
                let name = attr_src[name_start..j].to_ascii_lowercase();
                while j < ab.len() && (ab[j] as char).is_whitespace() {
                    j += 1;
                }
                let mut value = String::new();
                if j < ab.len() && ab[j] == b'=' {
                    j += 1;
                    while j < ab.len() && (ab[j] as char).is_whitespace() {
                        j += 1;
                    }
                    if j < ab.len() && (ab[j] == b'"' || ab[j] == b'\'') {
                        let q = ab[j];
                        j += 1;
                        let vs = j;
                        while j < ab.len() && ab[j] != q {
                            j += 1;
                        }
                        value = attr_src[vs..j].to_string();
                        j += 1;
                    } else {
                        let vs = j;
                        while j < ab.len() && !(ab[j] as char).is_whitespace() {
                            j += 1;
                        }
                        value = attr_src[vs..j].to_string();
                    }
                }
                if !name.is_empty() {
                    attrs.insert(name, xml_unescape(&value));
                }
            }
            let node = SvgNode { tag, attrs, children: Vec::new(), text: String::new() };
            if self_close {
                stack.last_mut().unwrap().children.push(node);
            } else {
                depth += 1;
                if depth > 128 {
                    return Err(inp("svg: nesting deeper than 128"));
                }
                stack.push(node);
            }
        } else {
            let start = i;
            while i < bytes.len() && bytes[i] != b'<' {
                i += 1;
            }
            let text = xml_unescape(&src[start..i]);
            if !text.trim().is_empty() {
                stack.last_mut().unwrap().text.push_str(&text);
            }
        }
    }
    while stack.len() > 1 {
        let node = stack.pop().unwrap();
        stack.last_mut().unwrap().children.push(node);
    }
    let root = stack.pop().unwrap();
    root.children
        .into_iter()
        .find(|n| n.tag == "svg")
        .ok_or_else(|| inp("svg: no <svg> root element"))
}

#[derive(Debug, Clone)]
struct Style {
    fill: Option<Paint>,
    stroke: Option<Paint>,
    stroke_width: f32,
    opacity: f32,
    fill_opacity: f32,
    stroke_opacity: f32,
    even_odd: bool,
    font_size: f32,
    display_none: bool,
}
impl Default for Style {
    fn default() -> Self {
        Style {
            fill: Some(Paint::Solid(Color::BLACK)),
            stroke: None,
            stroke_width: 1.0,
            opacity: 1.0,
            fill_opacity: 1.0,
            stroke_opacity: 1.0,
            even_odd: false,
            font_size: 16.0,
            display_none: false,
        }
    }
}

struct SvgCtx {
    gradients: BTreeMap<String, Paint>,
    unsupported: BTreeSet<String>,
    glyphs: GlyphRun,
}

fn style_attr<'a>(node: &'a SvgNode, style_map: &'a BTreeMap<String, String>, name: &str) -> Option<&'a str> {
    style_map.get(name).map(|s| s.as_str()).or_else(|| node.attrs.get(name).map(|s| s.as_str()))
}

fn parse_style_map(node: &SvgNode) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    if let Some(style) = node.attrs.get("style") {
        for decl in style.split(';') {
            if let Some((k, v)) = decl.split_once(':') {
                map.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
            }
        }
    }
    map
}

fn paint_from(value: &str, ctx: &SvgCtx) -> Option<Option<Paint>> {
    let v = value.trim();
    if v.eq_ignore_ascii_case("none") {
        return Some(None);
    }
    if let Some(id) = v.strip_prefix("url(#").and_then(|s| s.strip_suffix(')')) {
        return ctx.gradients.get(id.trim()).cloned().map(Some);
    }
    parse_color(v).map(|c| Some(Paint::Solid(c)))
}

fn num_attr(node: &SvgNode, name: &str, default: f32) -> f32 {
    node.attrs
        .get(name)
        .and_then(|v| parse_numbers(v).first().copied())
        .unwrap_or(default)
}

fn collect_gradients(node: &SvgNode, ctx: &mut SvgCtx) {
    if node.tag == "lineargradient" || node.tag == "radialgradient" {
        if let Some(id) = node.attrs.get("id") {
            let mut stops: Vec<(f32, Color)> = Vec::new();
            for child in &node.children {
                if child.tag == "stop" {
                    let sm = parse_style_map(child);
                    let offset_raw = child.attrs.get("offset").cloned().unwrap_or_default();
                    let offset = if let Some(pc) = offset_raw.strip_suffix('%') {
                        pc.parse::<f32>().unwrap_or(0.0) / 100.0
                    } else {
                        offset_raw.parse::<f32>().unwrap_or(0.0)
                    };
                    let color_s = style_attr(child, &sm, "stop-color").unwrap_or("black");
                    let mut color = parse_color(color_s).unwrap_or(Color::BLACK);
                    if let Some(op) = style_attr(child, &sm, "stop-opacity") {
                        color.a *= op.parse::<f32>().unwrap_or(1.0);
                    }
                    stops.push((offset.clamp(0.0, 1.0), color));
                }
            }
            stops.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
            let bbox = node
                .attrs
                .get("gradientunits")
                .map(|u| !u.eq_ignore_ascii_case("userSpaceOnUse"))
                .unwrap_or(true);
            let frac = |name: &str, d: f32| -> f32 {
                match node.attrs.get(name) {
                    Some(v) if v.trim().ends_with('%') => {
                        v.trim().strip_suffix('%').and_then(|x| x.parse::<f32>().ok()).map(|x| x / 100.0).unwrap_or(d)
                    }
                    Some(v) => parse_numbers(v).first().copied().unwrap_or(d),
                    None => d,
                }
            };
            let paint = if node.tag == "lineargradient" {
                Paint::Linear {
                    x1: frac("x1", 0.0),
                    y1: frac("y1", 0.0),
                    x2: frac("x2", 1.0),
                    y2: frac("y2", 0.0),
                    stops,
                    bbox,
                }
            } else {
                Paint::Radial {
                    cx: frac("cx", 0.5),
                    cy: frac("cy", 0.5),
                    r: frac("r", 0.5),
                    stops,
                    bbox,
                }
            };
            ctx.gradients.insert(id.clone(), paint);
        }
    }
    for child in &node.children {
        collect_gradients(child, ctx);
    }
}

/// SMIL timing: returns local progress 0..1 or None if not active.
fn smil_progress(node: &SvgNode, t: f32) -> Option<f32> {
    let parse_dur = |s: &str| -> f32 {
        let s = s.trim();
        if let Some(v) = s.strip_suffix("ms") {
            v.parse::<f32>().unwrap_or(0.0) / 1000.0
        } else if let Some(v) = s.strip_suffix('s') {
            v.parse::<f32>().unwrap_or(0.0)
        } else if let Some(v) = s.strip_suffix("min") {
            v.parse::<f32>().unwrap_or(0.0) * 60.0
        } else {
            s.parse::<f32>().unwrap_or(0.0)
        }
    };
    let begin = node.attrs.get("begin").map(|b| parse_dur(b.split(';').next().unwrap_or("0"))).unwrap_or(0.0);
    let dur = node.attrs.get("dur").map(|d| parse_dur(d)).unwrap_or(0.0);
    if dur <= 0.0 || t < begin {
        return None;
    }
    let elapsed = t - begin;
    let repeat = node.attrs.get("repeatcount").map(|r| r.trim().to_ascii_lowercase());
    let total = match repeat.as_deref() {
        Some("indefinite") => f32::INFINITY,
        Some(r) => r.parse::<f32>().unwrap_or(1.0) * dur,
        None => dur,
    };
    if elapsed >= total {
        if node.attrs.get("fill").map(|f| f.eq_ignore_ascii_case("freeze")).unwrap_or(false) {
            return Some(1.0);
        }
        return None;
    }
    Some((elapsed % dur) / dur)
}

fn smil_values(node: &SvgNode) -> Vec<String> {
    if let Some(values) = node.attrs.get("values") {
        values.split(';').map(|v| v.trim().to_string()).collect()
    } else if let (Some(from), Some(to)) = (node.attrs.get("from"), node.attrs.get("to")) {
        vec![from.clone(), to.clone()]
    } else if let Some(to) = node.attrs.get("to") {
        vec![to.clone()]
    } else {
        Vec::new()
    }
}

fn interp_values(values: &[String], p: f32) -> Option<f32> {
    let nums: Vec<f32> = values.iter().filter_map(|v| parse_numbers(v).first().copied()).collect();
    if nums.is_empty() {
        return None;
    }
    if nums.len() == 1 {
        return Some(nums[0]);
    }
    let pos = p.clamp(0.0, 1.0) * (nums.len() - 1) as f32;
    let i = (pos.floor() as usize).min(nums.len() - 2);
    Some(nums[i] + (nums[i + 1] - nums[i]) * (pos - i as f32))
}

fn render_svg_node(
    node: &SvgNode,
    t: f32,
    transform: Transform,
    style: &Style,
    canvas: &mut Canvas,
    ctx: &mut SvgCtx,
) {
    // animated attribute overrides
    let mut attr_over: BTreeMap<String, f32> = BTreeMap::new();
    let mut anim_transform = Transform::identity();
    let mut has_anim_transform = false;
    for child in &node.children {
        if child.tag == "animate" {
            if child.attrs.get("attributename").map(|a| a.eq_ignore_ascii_case("fill") || a.eq_ignore_ascii_case("stroke")).unwrap_or(false) {
                ctx.unsupported.insert("svg animate fill/stroke colour".into());
            }
            if child.attrs.get("calcmode").map(|c| c.eq_ignore_ascii_case("spline")).unwrap_or(false) {
                ctx.unsupported.insert("svg SMIL spline calcMode (linear interpolation used)".into());
            }
            if let (Some(attr), Some(p)) = (child.attrs.get("attributename"), smil_progress(child, t)) {
                if let Some(v) = interp_values(&smil_values(child), p) {
                    attr_over.insert(attr.to_ascii_lowercase(), v);
                }
            }
        } else if child.tag == "animatetransform" {
            if let Some(p) = smil_progress(child, t) {
                let values = smil_values(child);
                if !values.is_empty() {
                    let kind = child.attrs.get("type").map(|s| s.to_ascii_lowercase()).unwrap_or_else(|| "translate".into());
                    let pos = p.clamp(0.0, 1.0) * (values.len().max(1) - 1) as f32;
                    let i = (pos.floor() as usize).min(values.len().saturating_sub(2));
                    let frac = pos - i as f32;
                    let a = parse_numbers(&values[i]);
                    let b = parse_numbers(values.get(i + 1).unwrap_or(&values[i]));
                    let mix = |k: usize, d: f32| {
                        let av = a.get(k).copied().unwrap_or(d);
                        let bv = b.get(k).copied().unwrap_or(av);
                        av + (bv - av) * frac
                    };
                    anim_transform = match kind.as_str() {
                        "scale" => Transform::scale(mix(0, 1.0), mix(1, mix(0, 1.0))),
                        "rotate" => {
                            let deg = mix(0, 0.0);
                            if a.len() >= 3 {
                                Transform::translate(mix(1, 0.0), mix(2, 0.0))
                                    .mul(Transform::rotate(deg))
                                    .mul(Transform::translate(-mix(1, 0.0), -mix(2, 0.0)))
                            } else {
                                Transform::rotate(deg)
                            }
                        }
                        _ => Transform::translate(mix(0, 0.0), mix(1, 0.0)),
                    };
                    has_anim_transform = true;
                }
            }
        } else if child.tag == "animatemotion" || child.tag == "set" {
            ctx.unsupported.insert(format!("svg <{}>", child.tag));
        }
    }
    let get = |name: &str, default: f32| -> f32 {
        attr_over.get(name).copied().unwrap_or_else(|| num_attr(node, name, default))
    };
    // style
    let sm = parse_style_map(node);
    let mut st = style.clone();
    if let Some(v) = style_attr(node, &sm, "fill") {
        match paint_from(v, ctx) {
            Some(p) => st.fill = p,
            None => { ctx.unsupported.insert(format!("svg fill {v:?}")); }
        }
    }
    if let Some(v) = style_attr(node, &sm, "stroke") {
        match paint_from(v, ctx) {
            Some(p) => st.stroke = p,
            None => { ctx.unsupported.insert(format!("svg stroke {v:?}")); }
        }
    }
    if let Some(v) = style_attr(node, &sm, "stroke-width") {
        st.stroke_width = parse_numbers(v).first().copied().unwrap_or(st.stroke_width);
    }
    if let Some(v) = style_attr(node, &sm, "opacity") {
        st.opacity *= v.parse::<f32>().unwrap_or(1.0);
    }
    if let Some(v) = attr_over.get("opacity") {
        st.opacity = style.opacity * v;
    }
    if let Some(v) = style_attr(node, &sm, "fill-opacity") {
        st.fill_opacity = v.parse::<f32>().unwrap_or(1.0);
    }
    if let Some(v) = style_attr(node, &sm, "stroke-opacity") {
        st.stroke_opacity = v.parse::<f32>().unwrap_or(1.0);
    }
    if let Some(v) = style_attr(node, &sm, "fill-rule") {
        st.even_odd = v.eq_ignore_ascii_case("evenodd");
    }
    if let Some(v) = style_attr(node, &sm, "font-size") {
        st.font_size = parse_numbers(v).first().copied().unwrap_or(st.font_size);
    }
    if style_attr(node, &sm, "display").map(|v| v.eq_ignore_ascii_case("none")).unwrap_or(false)
        || style_attr(node, &sm, "visibility").map(|v| v.eq_ignore_ascii_case("hidden")).unwrap_or(false)
    {
        st.display_none = true;
    }
    if node.attrs.contains_key("filter") || sm.contains_key("filter") {
        ctx.unsupported.insert("svg filter".into());
    }
    if node.attrs.contains_key("clip-path") || sm.contains_key("clip-path") {
        ctx.unsupported.insert("svg clip-path".into());
    }
    if node.attrs.contains_key("mask") {
        ctx.unsupported.insert("svg mask".into());
    }
    if st.display_none {
        return;
    }
    let mut xf = transform;
    if let Some(tr) = node.attrs.get("transform") {
        xf = xf.mul(parse_transform(tr));
    }
    if has_anim_transform {
        xf = xf.mul(anim_transform);
    }
    let draw_paths = |canvas: &mut Canvas, ctx: &mut SvgCtx, paths: Vec<SubPath>, st: &Style, xf: Transform| {
        let device: Vec<SubPath> = paths
            .into_iter()
            .map(|sp| SubPath { pts: sp.pts.iter().map(|p| xf.apply(*p)).collect(), closed: sp.closed })
            .collect();
        if let Some(fill) = &st.fill {
            canvas.fill(&device, &fill.with_alpha(st.opacity * st.fill_opacity), st.even_odd);
        }
        if let Some(stroke) = &st.stroke {
            let w = st.stroke_width * xf.scale_factor();
            canvas.stroke(&device, &stroke.with_alpha(st.opacity * st.stroke_opacity), w);
        }
        let _ = ctx;
    };
    match node.tag.as_str() {
        "svg" | "g" | "a" | "switch" => {
            for child in &node.children {
                render_svg_node(child, t, xf, &st, canvas, ctx);
            }
        }
        "defs" | "title" | "desc" | "metadata" | "style" | "lineargradient" | "radialgradient"
        | "animate" | "animatetransform" | "animatemotion" | "set" => {}
        "rect" => {
            let (x, y) = (get("x", 0.0), get("y", 0.0));
            let (w, h) = (get("width", 0.0), get("height", 0.0));
            let rx = get("rx", get("ry", 0.0));
            let ry = get("ry", rx);
            if w > 0.0 && h > 0.0 {
                draw_paths(canvas, ctx, vec![SubPath { pts: rect_pts(x, y, w, h, rx, ry), closed: true }], &st, xf);
            }
        }
        "circle" => {
            let r = get("r", 0.0);
            if r > 0.0 {
                draw_paths(canvas, ctx, vec![SubPath { pts: ellipse_pts(get("cx", 0.0), get("cy", 0.0), r, r), closed: true }], &st, xf);
            }
        }
        "ellipse" => {
            let (rx, ry) = (get("rx", 0.0), get("ry", 0.0));
            if rx > 0.0 && ry > 0.0 {
                draw_paths(canvas, ctx, vec![SubPath { pts: ellipse_pts(get("cx", 0.0), get("cy", 0.0), rx, ry), closed: true }], &st, xf);
            }
        }
        "line" => {
            draw_paths(
                canvas,
                ctx,
                vec![SubPath {
                    pts: vec![Pt::new(get("x1", 0.0), get("y1", 0.0)), Pt::new(get("x2", 0.0), get("y2", 0.0))],
                    closed: false,
                }],
                &st,
                xf,
            );
        }
        "polyline" | "polygon" => {
            if let Some(points) = node.attrs.get("points") {
                let nums = parse_numbers(points);
                let pts: Vec<Pt> = nums.chunks_exact(2).map(|c| Pt::new(c[0], c[1])).collect();
                if pts.len() >= 2 {
                    draw_paths(canvas, ctx, vec![SubPath { pts, closed: node.tag == "polygon" }], &st, xf);
                }
            }
        }
        "path" => {
            if let Some(d) = node.attrs.get("d") {
                let paths = parse_path(d, &mut ctx.unsupported);
                draw_paths(canvas, ctx, paths, &st, xf);
            }
        }
        "text" | "tspan" => {
            let text = if node.text.trim().is_empty() {
                node.children.iter().map(|c| c.text.clone()).collect::<Vec<_>>().join("")
            } else {
                node.text.clone()
            };
            let text = text.trim().to_string();
            if !text.is_empty() {
                let anchor = style_attr(node, &sm, "text-anchor").unwrap_or("start").to_ascii_lowercase();
                let pos = xf.apply(Pt::new(get("x", 0.0), get("y", 0.0)));
                let size = st.font_size * xf.scale_factor() / SS as f32;
                let width = ctx.glyphs.measure(&text, size);
                let cx = match anchor.as_str() {
                    "middle" => pos.x / SS as f32,
                    "end" => pos.x / SS as f32 - width / 2.0,
                    _ => pos.x / SS as f32 + width / 2.0,
                };
                let color = match &st.fill {
                    Some(Paint::Solid(c)) => *c,
                    _ => Color::BLACK,
                };
                // SVG y is baseline; draw_line centres vertically
                let cy = pos.y / SS as f32 - size * 0.35;
                ctx.glyphs.draw_line(canvas, &text, cx, cy, size, color, st.opacity, 0.0, 0.0, 1.0, 1.0, 0.0, t);
            }
        }
        "image" => { ctx.unsupported.insert("svg <image> (embedded raster)".into()); }
        "use" => { ctx.unsupported.insert("svg <use>".into()); }
        "pattern" => { ctx.unsupported.insert("svg <pattern>".into()); }
        other => { ctx.unsupported.insert(format!("svg <{other}>")); }
    }
}

fn svg_animation_duration(node: &SvgNode) -> f32 {
    let mut max = 0f32;
    if node.tag == "animate" || node.tag == "animatetransform" {
        let dur = node
            .attrs
            .get("dur")
            .map(|d| {
                let d = d.trim();
                if let Some(v) = d.strip_suffix("ms") {
                    v.parse::<f32>().unwrap_or(0.0) / 1000.0
                } else if let Some(v) = d.strip_suffix('s') {
                    v.parse::<f32>().unwrap_or(0.0)
                } else {
                    d.parse::<f32>().unwrap_or(0.0)
                }
            })
            .unwrap_or(0.0);
        let repeat = node.attrs.get("repeatcount").map(|r| r.trim().to_ascii_lowercase());
        let total = match repeat.as_deref() {
            Some("indefinite") => dur, // one cycle
            Some(r) => dur * r.parse::<f32>().unwrap_or(1.0),
            None => dur,
        };
        max = max.max(total);
    }
    for child in &node.children {
        max = max.max(svg_animation_duration(child));
    }
    max
}

pub fn render_svg(req: &VectorRequest) -> Result<VectorResult, DriverError> {
    let src = read_bounded(Path::new(&req.source))?;
    let root = parse_svg(&src)?;
    let view_box = root.attrs.get("viewbox").map(|v| parse_numbers(v));
    let (vb_x, vb_y, vb_w, vb_h) = match &view_box {
        Some(v) if v.len() >= 4 && v[2] > 0.0 && v[3] > 0.0 => (v[0], v[1], v[2], v[3]),
        _ => (
            0.0,
            0.0,
            num_attr(&root, "width", 640.0).max(1.0),
            num_attr(&root, "height", 480.0).max(1.0),
        ),
    };
    let w = req.width.unwrap_or_else(|| vb_w.round().clamp(2.0, MAX_DIM as f32) as u32);
    let h = req.height.unwrap_or_else(|| (w as f32 * vb_h / vb_w).round().clamp(2.0, MAX_DIM as f32) as u32);
    check_dims(w, h)?;
    let bg = req
        .background
        .as_deref()
        .map(|c| parse_color(c).ok_or_else(|| inp(format!("bad background {c:?}"))))
        .transpose()?
        .unwrap_or(Color::WHITE);
    let anim_dur = svg_animation_duration(&root);
    let duration_ms = req
        .duration_ms
        .unwrap_or_else(|| if anim_dur > 0.0 { (anim_dur * 1000.0).round() as u64 } else { 2000 });
    let glyphs = GlyphRun::load(None)?;
    // First pass to collect unsupported names deterministically.
    let mut ctx = SvgCtx { gradients: BTreeMap::new(), unsupported: BTreeSet::new(), glyphs };
    collect_gradients(&root, &mut ctx);
    let base_xf = Transform::scale(w as f32 * SS as f32 / vb_w, h as f32 * SS as f32 / vb_h)
        .mul(Transform::translate(-vb_x, -vb_y));
    {
        let mut probe = Canvas::new(2, 2, bg);
        render_svg_node(&root, 0.0, base_xf, &Style::default(), &mut probe, &mut ctx);
    }
    let unsupported = ctx.unsupported.clone();
    render_frames(
        &req.output,
        w,
        h,
        req.fps,
        duration_ms,
        req.at_ms,
        req.frames_dir.as_deref(),
        "native-rust SVG subset rasteriser (no browser)",
        unsupported,
        |t| {
            let mut canvas = Canvas::new(w * SS, h * SS, bg);
            render_svg_node(&root, t, base_xf, &Style::default(), &mut canvas, &mut ctx);
            canvas
        },
    )
}

// ---------------------------------------------------------------- Lottie

use serde_json::Value;

fn jnum(v: &Value) -> Option<f32> {
    v.as_f64().map(|x| x as f32)
}
fn jarr(v: &Value) -> Vec<f32> {
    match v {
        Value::Array(a) => a.iter().filter_map(jnum).collect(),
        _ => jnum(v).into_iter().collect(),
    }
}

/// Cubic-bezier easing: given x progress, solve for y.
fn bezier_ease(x1: f32, y1: f32, x2: f32, y2: f32, x: f32) -> f32 {
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    let sample = |t: f32, a: f32, b: f32| {
        let u = 1.0 - t;
        3.0 * u * u * t * a + 3.0 * u * t * t * b + t * t * t
    };
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    let mut t = x;
    for _ in 0..24 {
        let cx = sample(t, x1, x2);
        if (cx - x).abs() < 1e-5 {
            break;
        }
        if cx < x {
            lo = t;
        } else {
            hi = t;
        }
        t = (lo + hi) / 2.0;
    }
    sample(t, y1, y2)
}

/// Evaluate an animated property at frame `f`; returns value vector.
fn lottie_prop(prop: &Value, f: f32) -> Vec<f32> {
    if prop.is_number() || prop.is_array() {
        return jarr(prop);
    }
    let animated = prop.get("a").and_then(jnum).unwrap_or(0.0) >= 1.0;
    let k = match prop.get("k") {
        Some(k) => k,
        None => return Vec::new(),
    };
    if !animated {
        return jarr(k);
    }
    let Some(keys) = k.as_array() else { return jarr(k) };
    if keys.is_empty() {
        return Vec::new();
    }
    let kt = |key: &Value| key.get("t").and_then(jnum).unwrap_or(0.0);
    if f <= kt(&keys[0]) {
        return keys[0].get("s").map(jarr).unwrap_or_default();
    }
    for pair in keys.windows(2) {
        let (k0, k1) = (&pair[0], &pair[1]);
        let (t0, t1) = (kt(k0), kt(k1));
        if f >= t0 && f < t1 {
            let s = k0.get("s").map(jarr).unwrap_or_default();
            if k0.get("h").and_then(jnum).unwrap_or(0.0) >= 1.0 {
                return s;
            }
            let e = k0
                .get("e")
                .map(jarr)
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| k1.get("s").map(jarr).unwrap_or_default());
            let mut p = if t1 > t0 { (f - t0) / (t1 - t0) } else { 1.0 };
            // easing tangents: o of k0, i of k1 (per-dimension, use first)
            let o = k0.get("o");
            let i = k1.get("i");
            if let (Some(o), Some(i)) = (o, i) {
                let ox = o.get("x").map(jarr).and_then(|v| v.first().copied()).unwrap_or(0.0);
                let oy = o.get("y").map(jarr).and_then(|v| v.first().copied()).unwrap_or(0.0);
                let ix = i.get("x").map(jarr).and_then(|v| v.first().copied()).unwrap_or(1.0);
                let iy = i.get("y").map(jarr).and_then(|v| v.first().copied()).unwrap_or(1.0);
                p = bezier_ease(ox, oy, ix, iy, p);
            }
            let n = s.len().max(e.len());
            return (0..n)
                .map(|idx| {
                    let a = s.get(idx).copied().unwrap_or(0.0);
                    let b = e.get(idx).copied().unwrap_or(a);
                    a + (b - a) * p
                })
                .collect();
        }
    }
    let last = &keys[keys.len() - 1];
    last.get("s").map(jarr).unwrap_or_default()
}

fn lottie_color(prop: &Value, f: f32) -> Color {
    let v = lottie_prop(prop, f);
    Color {
        r: v.first().copied().unwrap_or(0.0).clamp(0.0, 1.0),
        g: v.get(1).copied().unwrap_or(0.0).clamp(0.0, 1.0),
        b: v.get(2).copied().unwrap_or(0.0).clamp(0.0, 1.0),
        a: v.get(3).copied().unwrap_or(1.0).clamp(0.0, 1.0),
    }
}

fn lottie_transform(ks: &Value, f: f32) -> (Transform, f32) {
    let anchor = ks.get("a").map(|p| lottie_prop(p, f)).unwrap_or_default();
    let pos = ks.get("p").map(|p| lottie_prop(p, f)).unwrap_or_default();
    let scale = ks.get("s").map(|p| lottie_prop(p, f)).unwrap_or_else(|| vec![100.0, 100.0]);
    let rot = ks.get("r").map(|p| lottie_prop(p, f)).unwrap_or_default();
    let opacity = ks.get("o").map(|p| lottie_prop(p, f)).unwrap_or_else(|| vec![100.0]);
    let xf = Transform::translate(
        pos.first().copied().unwrap_or(0.0),
        pos.get(1).copied().unwrap_or(0.0),
    )
    .mul(Transform::rotate(rot.first().copied().unwrap_or(0.0)))
    .mul(Transform::scale(
        scale.first().copied().unwrap_or(100.0) / 100.0,
        scale.get(1).copied().unwrap_or_else(|| scale.first().copied().unwrap_or(100.0)) / 100.0,
    ))
    .mul(Transform::translate(
        -anchor.first().copied().unwrap_or(0.0),
        -anchor.get(1).copied().unwrap_or(0.0),
    ));
    (xf, (opacity.first().copied().unwrap_or(100.0) / 100.0).clamp(0.0, 1.0))
}

struct LottieCtx {
    assets: BTreeMap<String, Value>,
    unsupported: BTreeSet<String>,
    glyphs: GlyphRun,
}

/// Collect shape geometry from a Lottie shape item list.
/// Returns paths in local space with their paint ops applied in order:
/// we render immediately because fill/stroke follow geometry in `it`.
fn render_lottie_shapes(
    items: &[Value],
    f: f32,
    xf: Transform,
    opacity: f32,
    canvas: &mut Canvas,
    ctx: &mut LottieCtx,
) {
    // Lottie group: geometry items first, then fill/stroke apply to all
    // geometry in the same group; nested groups have own transform.
    let mut paths: Vec<SubPath> = Vec::new();
    let mut fill: Option<(Color, f32)> = None;
    let mut stroke: Option<(Color, f32, f32)> = None; // color, width, opacity
    for item in items {
        let ty = item.get("ty").and_then(|v| v.as_str()).unwrap_or("");
        match ty {
            "gr" => {
                if let Some(it) = item.get("it").and_then(|v| v.as_array()) {
                    render_lottie_shapes(it, f, xf, opacity, canvas, ctx);
                }
            }
            "tr" => {
                // group transform applied once below via group_xf
            }
            "rc" => {
                let p = item.get("p").map(|v| lottie_prop(v, f)).unwrap_or_default();
                let s = item.get("s").map(|v| lottie_prop(v, f)).unwrap_or_default();
                let r = item.get("r").map(|v| lottie_prop(v, f)).unwrap_or_default();
                let (w, h) = (s.first().copied().unwrap_or(0.0), s.get(1).copied().unwrap_or(0.0));
                let (cx, cy) = (p.first().copied().unwrap_or(0.0), p.get(1).copied().unwrap_or(0.0));
                let rad = r.first().copied().unwrap_or(0.0);
                paths.push(SubPath { pts: rect_pts(cx - w / 2.0, cy - h / 2.0, w, h, rad, rad), closed: true });
            }
            "el" => {
                let p = item.get("p").map(|v| lottie_prop(v, f)).unwrap_or_default();
                let s = item.get("s").map(|v| lottie_prop(v, f)).unwrap_or_default();
                paths.push(SubPath {
                    pts: ellipse_pts(
                        p.first().copied().unwrap_or(0.0),
                        p.get(1).copied().unwrap_or(0.0),
                        s.first().copied().unwrap_or(0.0) / 2.0,
                        s.get(1).copied().unwrap_or(0.0) / 2.0,
                    ),
                    closed: true,
                });
            }
            "sh" => {
                if let Some(ks) = item.get("ks") {
                    paths.push(lottie_path_shape(ks, f));
                }
            }
            "sr" => {
                // polystar
                let pt = item.get("pt").map(|v| lottie_prop(v, f)).unwrap_or_default();
                let p = item.get("p").map(|v| lottie_prop(v, f)).unwrap_or_default();
                let orr = item.get("or").map(|v| lottie_prop(v, f)).unwrap_or_default();
                let ir = item.get("ir").map(|v| lottie_prop(v, f)).unwrap_or_default();
                let rot = item.get("r").map(|v| lottie_prop(v, f)).unwrap_or_default();
                let points = pt.first().copied().unwrap_or(5.0).round().max(3.0) as usize;
                let (cx, cy) = (p.first().copied().unwrap_or(0.0), p.get(1).copied().unwrap_or(0.0));
                let outer = orr.first().copied().unwrap_or(0.0);
                let inner = ir.first().copied().unwrap_or(outer);
                let star = item.get("sy").and_then(jnum).unwrap_or(1.0) < 2.0;
                let mut pts = Vec::new();
                let total = if star { points * 2 } else { points };
                for i in 0..total {
                    let a = (rot.first().copied().unwrap_or(0.0) - 90.0
                        + i as f32 * 360.0 / total as f32)
                        .to_radians();
                    let rad = if star && i % 2 == 1 { inner } else { outer };
                    pts.push(Pt::new(cx + rad * a.cos(), cy + rad * a.sin()));
                }
                paths.push(SubPath { pts, closed: true });
            }
            "fl" => {
                let c = item.get("c").map(|v| lottie_color(v, f)).unwrap_or(Color::BLACK);
                let o = item.get("o").map(|v| lottie_prop(v, f)).unwrap_or_else(|| vec![100.0]);
                fill = Some((c, o.first().copied().unwrap_or(100.0) / 100.0));
            }
            "st" => {
                let c = item.get("c").map(|v| lottie_color(v, f)).unwrap_or(Color::BLACK);
                let o = item.get("o").map(|v| lottie_prop(v, f)).unwrap_or_else(|| vec![100.0]);
                let w = item.get("w").map(|v| lottie_prop(v, f)).unwrap_or_else(|| vec![1.0]);
                stroke = Some((c, w.first().copied().unwrap_or(1.0), o.first().copied().unwrap_or(100.0) / 100.0));
                if item.get("d").is_some() {
                    ctx.unsupported.insert("lottie dashed stroke".into());
                }
            }
            "gf" => { ctx.unsupported.insert("lottie gradient fill".into()); }
            "gs" => { ctx.unsupported.insert("lottie gradient stroke".into()); }
            "tm" => { ctx.unsupported.insert("lottie trim paths".into()); }
            "rp" => { ctx.unsupported.insert("lottie repeater".into()); }
            "mm" => { ctx.unsupported.insert("lottie merge paths".into()); }
            "rd" => { ctx.unsupported.insert("lottie rounded corners".into()); }
            other => { ctx.unsupported.insert(format!("lottie shape item {other:?}")); }
        }
    }
    if paths.is_empty() {
        return;
    }
    // Group transform: a trailing "tr" item transforms the group.
    let mut group_xf = xf;
    let mut group_op = opacity;
    for item in items {
        if item.get("ty").and_then(|v| v.as_str()) == Some("tr") {
            let (txf, top) = lottie_transform(item, f);
            group_xf = xf.mul(txf);
            group_op = opacity * top;
        }
    }
    let device: Vec<SubPath> = paths
        .into_iter()
        .map(|sp| SubPath { pts: sp.pts.iter().map(|p| group_xf.apply(*p)).collect(), closed: sp.closed })
        .collect();
    if let Some((c, o)) = fill {
        canvas.fill(&device, &Paint::Solid(c.with_alpha(group_op * o)), false);
    }
    if let Some((c, w, o)) = stroke {
        canvas.stroke(&device, &Paint::Solid(c.with_alpha(group_op * o)), w * group_xf.scale_factor());
    }
}

fn lottie_path_shape(ks: &Value, f: f32) -> SubPath {
    // ks.k is either a shape object or keyframes of shape objects.
    let shape = if ks.get("a").and_then(jnum).unwrap_or(0.0) >= 1.0 {
        let keys = ks.get("k").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        if keys.is_empty() {
            return SubPath { pts: Vec::new(), closed: false };
        }
        let kt = |key: &Value| key.get("t").and_then(jnum).unwrap_or(0.0);
        let mut chosen = keys[keys.len() - 1].get("s").and_then(|s| s.as_array()).and_then(|a| a.first()).cloned();
        let mut interp: Option<(Value, Value, f32)> = None;
        if f <= kt(&keys[0]) {
            chosen = keys[0].get("s").and_then(|s| s.as_array()).and_then(|a| a.first()).cloned();
        } else {
            for pair in keys.windows(2) {
                let (t0, t1) = (kt(&pair[0]), kt(&pair[1]));
                if f >= t0 && f < t1 {
                    let s0 = pair[0].get("s").and_then(|s| s.as_array()).and_then(|a| a.first()).cloned();
                    let s1 = pair[1].get("s").and_then(|s| s.as_array()).and_then(|a| a.first()).cloned();
                    if let (Some(a), Some(b)) = (s0, s1) {
                        let mut p = if t1 > t0 { (f - t0) / (t1 - t0) } else { 1.0 };
                        if let (Some(o), Some(i)) = (pair[0].get("o"), pair[1].get("i")) {
                            let ox = o.get("x").map(jarr).and_then(|v| v.first().copied()).unwrap_or(0.0);
                            let oy = o.get("y").map(jarr).and_then(|v| v.first().copied()).unwrap_or(0.0);
                            let ix = i.get("x").map(jarr).and_then(|v| v.first().copied()).unwrap_or(1.0);
                            let iy = i.get("y").map(jarr).and_then(|v| v.first().copied()).unwrap_or(1.0);
                            p = bezier_ease(ox, oy, ix, iy, p);
                        }
                        interp = Some((a, b, p));
                    }
                    break;
                }
            }
        }
        if let Some((a, b, p)) = interp {
            return interp_lottie_path(&a, &b, p);
        }
        chosen.unwrap_or(Value::Null)
    } else {
        ks.get("k").cloned().unwrap_or(Value::Null)
    };
    shape_to_subpath(&shape)
}

fn shape_points(shape: &Value) -> (Vec<Pt>, Vec<Pt>, Vec<Pt>, bool) {
    let pts = |key: &str| -> Vec<Pt> {
        shape
            .get(key)
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .map(|p| {
                        let v = jarr(p);
                        Pt::new(v.first().copied().unwrap_or(0.0), v.get(1).copied().unwrap_or(0.0))
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    (
        pts("v"),
        pts("i"),
        pts("o"),
        shape.get("c").and_then(|v| v.as_bool()).unwrap_or(false),
    )
}

fn build_subpath(v: &[Pt], ins: &[Pt], outs: &[Pt], closed: bool) -> SubPath {
    if v.is_empty() {
        return SubPath { pts: Vec::new(), closed };
    }
    let mut pts = vec![v[0]];
    let n = v.len();
    let segs = if closed { n } else { n - 1 };
    for i in 0..segs {
        let a = v[i];
        let b = v[(i + 1) % n];
        let o = outs.get(i).copied().unwrap_or(Pt::new(0.0, 0.0));
        let inn = ins.get((i + 1) % n).copied().unwrap_or(Pt::new(0.0, 0.0));
        if o.x == 0.0 && o.y == 0.0 && inn.x == 0.0 && inn.y == 0.0 {
            pts.push(b);
        } else {
            cubic(a, Pt::new(a.x + o.x, a.y + o.y), Pt::new(b.x + inn.x, b.y + inn.y), b, &mut pts);
        }
    }
    SubPath { pts, closed }
}

fn shape_to_subpath(shape: &Value) -> SubPath {
    let (v, i, o, c) = shape_points(shape);
    build_subpath(&v, &i, &o, c)
}

fn interp_lottie_path(a: &Value, b: &Value, p: f32) -> SubPath {
    let (va, ia, oa, ca) = shape_points(a);
    let (vb, ib, ob, _) = shape_points(b);
    if va.len() != vb.len() {
        return build_subpath(&va, &ia, &oa, ca);
    }
    let mix = |x: &[Pt], y: &[Pt]| -> Vec<Pt> {
        x.iter()
            .enumerate()
            .map(|(i, p0)| p0.lerp(y.get(i).copied().unwrap_or(*p0), p))
            .collect()
    };
    build_subpath(&mix(&va, &vb), &mix(&ia, &ib), &mix(&oa, &ob), ca)
}

fn render_lottie_layers(
    layers: &[Value],
    f: f32,
    xf: Transform,
    opacity: f32,
    canvas: &mut Canvas,
    ctx: &mut LottieCtx,
    depth: usize,
) {
    if depth > 8 {
        ctx.unsupported.insert("lottie precomp nesting > 8".into());
        return;
    }
    // parent transforms by ind
    let by_ind: BTreeMap<i64, &Value> = layers
        .iter()
        .filter_map(|l| l.get("ind").and_then(|v| v.as_i64()).map(|ind| (ind, l)))
        .collect();
    let layer_xf = |layer: &Value, ctx: &mut LottieCtx| -> (Transform, f32) {
        let mut chain: Vec<&Value> = vec![layer];
        let mut cur = layer;
        for _ in 0..16 {
            match cur.get("parent").and_then(|v| v.as_i64()) {
                Some(p) => match by_ind.get(&p) {
                    Some(parent) => {
                        chain.push(parent);
                        cur = parent;
                    }
                    None => break,
                },
                None => break,
            }
        }
        let mut xf = Transform::identity();
        let mut op = 1.0f32;
        for l in chain.iter().rev() {
            if let Some(ks) = l.get("ks") {
                let (t, o) = lottie_transform(ks, f);
                xf = xf.mul(t);
                op *= o;
            }
        }
        let _ = ctx;
        (xf, op)
    };
    // Lottie paints first layer on top: render in reverse order.
    for layer in layers.iter().rev() {
        let ip = layer.get("ip").and_then(jnum).unwrap_or(0.0);
        let op = layer.get("op").and_then(jnum).unwrap_or(f32::MAX);
        let st = layer.get("st").and_then(jnum).unwrap_or(0.0);
        if f < ip || f >= op {
            continue;
        }
        if layer.get("hd").and_then(|v| v.as_bool()).unwrap_or(false) {
            continue;
        }
        if layer.get("tt").is_some() {
            ctx.unsupported.insert("lottie track matte".into());
        }
        if layer.get("masksProperties").is_some() {
            ctx.unsupported.insert("lottie layer mask".into());
        }
        if layer.get("ef").is_some() {
            ctx.unsupported.insert("lottie layer effects".into());
        }
        let (lxf, lop) = layer_xf(layer, ctx);
        let total_xf = xf.mul(lxf);
        let total_op = opacity * lop;
        let ty = layer.get("ty").and_then(jnum).unwrap_or(-1.0) as i64;
        match ty {
            4 => {
                if let Some(shapes) = layer.get("shapes").and_then(|v| v.as_array()) {
                    render_lottie_shapes(shapes, f - st, total_xf, total_op, canvas, ctx);
                }
            }
            3 => {} // null layer: transform only
            1 => {
                // solid
                let w = layer.get("sw").and_then(jnum).unwrap_or(0.0);
                let h = layer.get("sh").and_then(jnum).unwrap_or(0.0);
                let color = layer
                    .get("sc")
                    .and_then(|v| v.as_str())
                    .and_then(parse_color)
                    .unwrap_or(Color::BLACK);
                let sp = SubPath { pts: rect_pts(0.0, 0.0, w, h, 0.0, 0.0), closed: true };
                let device = SubPath {
                    pts: sp.pts.iter().map(|p| total_xf.apply(*p)).collect(),
                    closed: true,
                };
                canvas.fill(&[device], &Paint::Solid(color.with_alpha(total_op)), false);
            }
            5 => {
                // text layer
                let doc = layer
                    .get("t")
                    .and_then(|t| t.get("d"))
                    .and_then(|d| d.get("k"))
                    .and_then(|k| k.as_array())
                    .and_then(|a| a.first())
                    .and_then(|k| k.get("s"));
                if let Some(doc) = doc {
                    let text = doc.get("t").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    let size = doc.get("s").and_then(jnum).unwrap_or(32.0);
                    let fc = doc.get("fc").map(jarr).unwrap_or_else(|| vec![0.0, 0.0, 0.0]);
                    let color = Color {
                        r: fc.first().copied().unwrap_or(0.0),
                        g: fc.get(1).copied().unwrap_or(0.0),
                        b: fc.get(2).copied().unwrap_or(0.0),
                        a: 1.0,
                    };
                    let pos = total_xf.apply(Pt::new(0.0, 0.0));
                    let dev_size = size * total_xf.scale_factor() / SS as f32;
                    let width = ctx.glyphs.measure(&text, dev_size);
                    ctx.glyphs.draw_line(
                        canvas,
                        &text,
                        pos.x / SS as f32 + width / 2.0,
                        pos.y / SS as f32 - dev_size * 0.35,
                        dev_size,
                        color,
                        total_op,
                        0.0,
                        0.0,
                        1.0,
                        1.0,
                        0.0,
                        f,
                    );
                }
            }
            0 => {
                // precomp
                if let Some(ref_id) = layer.get("refId").and_then(|v| v.as_str()) {
                    if let Some(asset) = ctx.assets.get(ref_id).cloned() {
                        if let Some(sub) = asset.get("layers").and_then(|v| v.as_array()) {
                            render_lottie_layers(sub, f - st, total_xf, total_op, canvas, ctx, depth + 1);
                        }
                    } else {
                        ctx.unsupported.insert(format!("lottie precomp asset {ref_id:?} missing"));
                    }
                }
            }
            2 => { ctx.unsupported.insert("lottie image layer".into()); }
            other => { ctx.unsupported.insert(format!("lottie layer type {other}")); }
        }
    }
}

pub fn render_lottie(req: &VectorRequest) -> Result<VectorResult, DriverError> {
    let src = read_bounded(Path::new(&req.source))?;
    let doc: Value = serde_json::from_str(&src).map_err(|e| inp(format!("lottie json: {e}")))?;
    let comp_w = doc.get("w").and_then(jnum).unwrap_or(640.0);
    let comp_h = doc.get("h").and_then(jnum).unwrap_or(480.0);
    let fr = doc.get("fr").and_then(jnum).unwrap_or(30.0);
    let ip = doc.get("ip").and_then(jnum).unwrap_or(0.0);
    let op = doc.get("op").and_then(jnum).unwrap_or(ip + fr * 2.0);
    if comp_w <= 0.0 || comp_h <= 0.0 || fr <= 0.0 || op <= ip {
        return Err(inp("lottie: bad w/h/fr/ip/op"));
    }
    let layers = doc
        .get("layers")
        .and_then(|v| v.as_array())
        .cloned()
        .ok_or_else(|| inp("lottie: no layers array"))?;
    let w = req.width.unwrap_or_else(|| comp_w.round().clamp(2.0, MAX_DIM as f32) as u32);
    let h = req.height.unwrap_or_else(|| (w as f32 * comp_h / comp_w).round().clamp(2.0, MAX_DIM as f32) as u32);
    check_dims(w, h)?;
    let bg = req
        .background
        .as_deref()
        .map(|c| parse_color(c).ok_or_else(|| inp(format!("bad background {c:?}"))))
        .transpose()?
        .unwrap_or(Color::WHITE);
    let comp_duration_ms = ((op - ip) / fr * 1000.0).round() as u64;
    let duration_ms = req.duration_ms.unwrap_or(comp_duration_ms);
    let mut assets = BTreeMap::new();
    if let Some(list) = doc.get("assets").and_then(|v| v.as_array()) {
        for asset in list {
            if let Some(id) = asset.get("id").and_then(|v| v.as_str()) {
                assets.insert(id.to_string(), asset.clone());
            }
        }
    }
    let glyphs = GlyphRun::load(None)?;
    let mut ctx = LottieCtx { assets, unsupported: BTreeSet::new(), glyphs };
    let base_xf = Transform::scale(w as f32 * SS as f32 / comp_w, h as f32 * SS as f32 / comp_h);
    {
        let mut probe = Canvas::new(2, 2, bg);
        render_lottie_layers(&layers, ip, base_xf, 1.0, &mut probe, &mut ctx, 0);
    }
    let unsupported = ctx.unsupported.clone();
    render_frames(
        &req.output,
        w,
        h,
        req.fps,
        duration_ms,
        req.at_ms,
        req.frames_dir.as_deref(),
        "native-rust Lottie subset renderer (no browser)",
        unsupported,
        |t| {
            // map output time onto comp frames, looping the comp
            let comp_t = (t * fr) % (op - ip).max(1.0);
            let f = ip + comp_t;
            let mut canvas = Canvas::new(w * SS, h * SS, bg);
            render_lottie_layers(&layers, f, base_xf, 1.0, &mut canvas, &mut ctx, 0);
            canvas
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ali-vector-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(name)
    }

    #[test]
    fn color_parse() {
        assert_eq!(parse_color("#f00").unwrap().r, 1.0);
        assert_eq!(parse_color("#ff000080").unwrap().a, 128.0 / 255.0);
        assert_eq!(parse_color("rgb(0,128,255)").unwrap().g, 128.0 / 255.0);
        assert!(parse_color("none").unwrap().a == 0.0);
        assert!(parse_color("bogus").is_none());
    }

    #[test]
    fn png_encoder_valid_header() {
        let png = encode_png(2, 2, &[255, 0, 0, 255].repeat(4));
        assert_eq!(&png[..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
        assert!(png.windows(4).any(|w| w == b"IHDR"));
        assert!(png.windows(4).any(|w| w == b"IEND"));
    }

    #[test]
    fn svg_rect_circle_pixels() {
        let src = tmp("a.svg");
        std::fs::write(
            &src,
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100">
              <rect x="0" y="0" width="100" height="100" fill="#0000ff"/>
              <circle cx="50" cy="50" r="20" fill="#ff0000"/>
            </svg>"##,
        )
        .unwrap();
        let out = tmp("a.png");
        let r = render_svg(&VectorRequest {
            source: src.to_string_lossy().into(),
            output: out.to_string_lossy().into(),
            width: Some(100),
            height: Some(100),
            fps: 30,
            duration_ms: None,
            at_ms: 0,
            background: None,
            frames_dir: None,
        })
        .unwrap();
        assert!(r.verified);
        // decode via our own canvas path: re-render and sample
        let doc = parse_svg(&std::fs::read_to_string(&src).unwrap()).unwrap();
        let mut ctx = SvgCtx {
            gradients: BTreeMap::new(),
            unsupported: BTreeSet::new(),
            glyphs: GlyphRun::load(None).unwrap(),
        };
        collect_gradients(&doc, &mut ctx);
        let mut canvas = Canvas::new(100 * SS, 100 * SS, Color::WHITE);
        let xf = Transform::scale(SS as f32, SS as f32);
        render_svg_node(&doc, 0.0, xf, &Style::default(), &mut canvas, &mut ctx);
        assert_eq!(canvas.pixel(50, 50), [255, 0, 0, 255]);
        assert_eq!(canvas.pixel(2, 2), [0, 0, 255, 255]);
    }

    #[test]
    fn svg_smil_moves_circle() {
        let src = tmp("anim.svg");
        std::fs::write(
            &src,
            r##"<svg viewBox="0 0 100 100"><rect width="100" height="100" fill="white"/>
            <circle cy="50" r="10" fill="red"><animate attributeName="cx" values="10;90" dur="2s" repeatCount="indefinite"/></circle></svg>"##,
        )
        .unwrap();
        let doc = parse_svg(&std::fs::read_to_string(&src).unwrap()).unwrap();
        assert!((svg_animation_duration(&doc) - 2.0).abs() < 0.01);
        let sample = |t: f32, x: u32| {
            let mut ctx = SvgCtx {
                gradients: BTreeMap::new(),
                unsupported: BTreeSet::new(),
                glyphs: GlyphRun::load(None).unwrap(),
            };
            let mut canvas = Canvas::new(100 * SS, 100 * SS, Color::WHITE);
            render_svg_node(&doc, t, Transform::scale(SS as f32, SS as f32), &Style::default(), &mut canvas, &mut ctx);
            canvas.pixel(x, 50)
        };
        assert_eq!(sample(0.0, 10)[0], 255);
        assert_eq!(sample(0.0, 90), [255, 255, 255, 255]);
        assert_eq!(sample(1.9, 86)[0], 255);
    }

    #[test]
    fn lottie_keyframe_easing_and_render() {
        // prop easing midpoint
        let prop: Value = serde_json::json!({"a":1,"k":[
            {"t":0,"s":[0],"e":[100],"o":{"x":[0.42],"y":[0]}},
            {"t":10,"s":[100],"i":{"x":[0.58],"y":[1]}}
        ]});
        let mid = lottie_prop(&prop, 5.0)[0];
        assert!((mid - 50.0).abs() < 2.0, "mid {mid}");
        assert_eq!(lottie_prop(&prop, 0.0)[0], 0.0);
        assert_eq!(lottie_prop(&prop, 10.0)[0], 100.0);

        let src = tmp("a.json");
        std::fs::write(
            &src,
            serde_json::json!({
                "v":"5.7","fr":30,"ip":0,"op":60,"w":200,"h":200,
                "layers":[{
                    "ty":4,"ind":1,"ip":0,"op":60,
                    "ks":{"o":{"a":0,"k":100},"r":{"a":0,"k":0},
                          "p":{"a":1,"k":[{"t":0,"s":[20,100,0],"e":[180,100,0],"o":{"x":[0.42],"y":[0]}},{"t":60,"s":[180,100,0],"i":{"x":[0.58],"y":[1]}}]},
                          "a":{"a":0,"k":[0,0,0]},"s":{"a":0,"k":[100,100,100]}},
                    "shapes":[{"ty":"gr","it":[
                        {"ty":"el","p":{"a":0,"k":[0,0]},"s":{"a":0,"k":[40,40]}},
                        {"ty":"fl","c":{"a":0,"k":[1,0,0,1]},"o":{"a":0,"k":100}},
                        {"ty":"tr","p":{"a":0,"k":[0,0]},"a":{"a":0,"k":[0,0]},"s":{"a":0,"k":[100,100]},"r":{"a":0,"k":0},"o":{"a":0,"k":100}}
                    ]}]
                }]
            })
            .to_string(),
        )
        .unwrap();
        let out = tmp("lottie.png");
        let r = render_lottie(&VectorRequest {
            source: src.to_string_lossy().into(),
            output: out.to_string_lossy().into(),
            width: Some(200),
            height: Some(200),
            fps: 30,
            duration_ms: None,
            at_ms: 0,
            background: Some("#ffffff".into()),
            frames_dir: None,
        })
        .unwrap();
        assert!(r.verified);
        assert!(out.exists());
    }

    #[test]
    fn text_animation_fa_and_en() {
        for (name, text) in [("en", "Ali Studio"), ("fa", "\u{639}\u{644}\u{6cc} \u{627}\u{633}\u{62a}\u{648}\u{62f}\u{6cc}\u{648}")] {
            let out = tmp(&format!("text-{name}.png"));
            let r = render_text_animation(&TextAnimRequest {
                text: text.into(),
                output: out.to_string_lossy().into(),
                width: 640,
                height: 360,
                fps: 30,
                duration_ms: 1000,
                effect: "fade".into(),
                color: Some("#ffffff".into()),
                background: Some("#101018".into()),
                font_size: None,
                font_path: None,
                frames_dir: None,
            })
            .unwrap();
            assert!(r.verified, "{name}");
            let bytes = std::fs::read(&out).unwrap();
            assert!(bytes.len() > 1000);
        }
        // shaping changes Persian to presentation forms
        let shaped = shape_display("\u{633}\u{644}\u{627}\u{645}");
        assert_ne!(shaped, "\u{633}\u{644}\u{627}\u{645}");
        assert_eq!(shape_display("Hello"), "Hello");
        // Own codepoint-table reshaper (no Arabic-script string
        // tables in the binary): initial/medial/final selection,
        // lam-alef ligature, ZWNJ break. Codepoints only here.
        // beh-yeh: initial beh + final yeh.
        assert_eq!(reshape_arabic("\u{628}\u{6cc}"), "\u{fe91}\u{fbfd}");
        // seen-lam-alef-meem: initial seen, final lam-alef, isolated meem.
        assert_eq!(
            reshape_arabic("\u{633}\u{644}\u{627}\u{645}"),
            "\u{feb3}\u{fefc}\u{fee1}"
        );
        // ZWNJ breaks joining: both letters isolated.
        assert_eq!(
            reshape_arabic("\u{628}\u{200c}\u{628}"),
            "\u{fe8f}\u{fe8f}"
        );
        // Latin and digits pass through untouched.
        assert_eq!(reshape_arabic("Kabul 34"), "Kabul 34");
    }

    #[test]
    fn bad_inputs_refused() {
        let src = tmp("bad.svg");
        std::fs::write(&src, "<html></html>").unwrap();
        let err = render_svg(&VectorRequest {
            source: src.to_string_lossy().into(),
            output: tmp("bad.png").to_string_lossy().into(),
            width: None,
            height: None,
            fps: 30,
            duration_ms: None,
            at_ms: 0,
            background: None,
            frames_dir: None,
        })
        .unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
        let err = render_text_animation(&TextAnimRequest {
            text: "x".into(),
            output: tmp("x.png").to_string_lossy().into(),
            width: 100,
            height: 100,
            fps: 30,
            duration_ms: 100,
            effect: "sparkle".into(),
            color: None,
            background: None,
            font_size: None,
            font_path: None,
            frames_dir: None,
        })
        .unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }
}
