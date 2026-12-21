//! Native Rust particles + VFX (particles/VFX round).
//!
//! No GPU, no browser, no shader engine: an original CPU
//! particle simulator + per-pixel effect passes render
//! - particles: fire / sparkles / snow / confetti presets
//!   (emitter keyframes, gravity, wind, turbulence, seeded
//!   deterministic RNG) over a caller clip, a solid/gradient
//!   background, or transparent (alpha),
//! - light leaks + lens flare (procedural radial gradients,
//!   screen/additive blend, animated light position),
//! - glitch (deterministic slice offsets + RGB shift + block
//!   corruption), RGB split, scanlines, VHS (chroma smear,
//!   tracking band, line jitter), film grain, anime speed lines.
//! Frames are composited in Rust; ffmpeg only decodes the
//! optional source clip (rawvideo pipe) and encodes the result
//! (MP4, alpha MOV qtrle / WebM VP9, PNG still / sequence),
//! ffprobe-verified. MP4 has no alpha: transparent+mp4 is
//! refused by name. VP9 alpha is runtime-probed: some ffmpeg
//! builds silently drop it (measured yuv420p), and then the
//! render refuses `unsupported` instead of faking alpha.

use crate::driver_common::DriverError;
use crate::vector_motion::{encode_png, parse_color};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

const MAX_FRAMES: u64 = 3600;
const MAX_PARTICLES: u32 = 20_000;

fn inp(m: impl Into<String>) -> DriverError {
    DriverError::Input(m.into())
}

// ------------------------------------------------------------------ rng

/// Deterministic xorshift64* — same seed, same render, always.
pub struct Rng(u64);
impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(if seed == 0 { 0x9E37_79B9_7F4A_7C15 } else { seed })
    }
    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    /// Uniform in [0,1).
    pub fn f32(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }
    pub fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.f32()
    }
}

/// Stateless hash noise for per-pixel / per-line effects:
/// deterministic in (seed, frame, x, y) with no sim state.
fn hash01(seed: u64, a: u64, b: u64, c: u64) -> f32 {
    let mut x = seed
        ^ a.wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ b.wrapping_mul(0xBF58_476D_1CE4_E5B9)
        ^ c.wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 30;
    x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 31;
    (x >> 40) as f32 / (1u64 << 24) as f32
}

// ---------------------------------------------------------------- request

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmitterKey {
    pub at_ms: u64,
    /// Normalised emitter centre, 0..1 across the frame.
    #[serde(default = "default_half")]
    pub x: f32,
    #[serde(default = "default_half")]
    pub y: f32,
    /// Emission-rate multiplier at this key.
    #[serde(default = "default_one")]
    pub rate: f32,
}
fn default_half() -> f32 {
    0.5
}
fn default_one() -> f32 {
    1.0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VfxRequest {
    /// particles | light-leak | flare | glitch | rgb-split |
    /// scanlines | vhs | film-grain | speed-lines
    pub action: String,
    /// particles preset: fire | sparkles | snow | confetti
    #[serde(default = "default_preset")]
    pub preset: String,
    /// Optional clip to composite over / process. Absent =
    /// background colour (or transparent when `transparent`).
    #[serde(default)]
    pub source: Option<String>,
    pub output: String,
    #[serde(default = "default_w")]
    pub width: u32,
    #[serde(default = "default_h")]
    pub height: u32,
    #[serde(default = "default_fps")]
    pub fps: u32,
    #[serde(default = "default_duration")]
    pub duration_ms: u64,
    /// Single-frame time for PNG output.
    #[serde(default)]
    pub at_ms: u64,
    /// Background colour when no source (default near-black).
    #[serde(default)]
    pub background: Option<String>,
    /// Alpha output: .webm (VP9) / .mov (qtrle) / .png only;
    /// .mp4 refused (no alpha channel).
    #[serde(default)]
    pub transparent: bool,
    #[serde(default = "default_seed")]
    pub seed: u64,
    /// Effect strength 0..2 (1 = preset default).
    #[serde(default = "default_one")]
    pub intensity: f32,
    /// Particle budget (preset default when 0).
    #[serde(default)]
    pub count: u32,
    /// Gravity px/s^2, +down (preset default when absent).
    #[serde(default)]
    pub gravity: Option<f32>,
    /// Wind px/s^2 [x, y] added to every particle.
    #[serde(default)]
    pub wind: [f32; 2],
    /// Emitter / light-position keyframes (normalised x/y).
    #[serde(default)]
    pub emitter_keys: Vec<EmitterKey>,
    /// Tint override for particles / leak / flare / speed lines.
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub frames_dir: Option<String>,
}
fn default_preset() -> String {
    "fire".into()
}
fn default_w() -> u32 {
    1280
}
fn default_h() -> u32 {
    720
}
fn default_fps() -> u32 {
    30
}
fn default_duration() -> u64 {
    3000
}
fn default_seed() -> u64 {
    42
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VfxResult {
    pub output: String,
    pub action: String,
    pub preset: Option<String>,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub frames: u64,
    pub duration_ms: u64,
    pub measured_ms: Option<u64>,
    pub verified: bool,
    pub renderer: String,
    /// "clip" | "background" | "transparent"
    pub base: String,
    pub peak_particles: usize,
    pub unsupported: Vec<String>,
    pub frames_dir: Option<String>,
}

// ------------------------------------------------------------------ frame

struct Frame {
    w: u32,
    h: u32,
    px: Vec<u8>, // RGBA8
}
impl Frame {
    fn filled(w: u32, h: u32, rgba: [u8; 4]) -> Frame {
        let mut px = vec![0u8; (w * h * 4) as usize];
        for c in px.chunks_exact_mut(4) {
            c.copy_from_slice(&rgba);
        }
        Frame { w, h, px }
    }
    /// Vertical gradient background (top -> bottom).
    fn gradient(w: u32, h: u32, top: [f32; 3], bottom: [f32; 3]) -> Frame {
        let mut px = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            let t = if h > 1 { y as f32 / (h - 1) as f32 } else { 0.0 };
            let c = [
                ((top[0] + (bottom[0] - top[0]) * t) * 255.0) as u8,
                ((top[1] + (bottom[1] - top[1]) * t) * 255.0) as u8,
                ((top[2] + (bottom[2] - top[2]) * t) * 255.0) as u8,
                255,
            ];
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                px[i..i + 4].copy_from_slice(&c);
            }
        }
        Frame { w, h, px }
    }
    /// Test pattern so pixel effects are visible without a clip.
    fn test_pattern(w: u32, h: u32) -> Frame {
        let mut f = Frame::gradient(w, h, [0.10, 0.12, 0.22], [0.03, 0.04, 0.08]);
        let bars = [
            [0.85, 0.25, 0.20],
            [0.95, 0.60, 0.15],
            [0.95, 0.85, 0.25],
            [0.30, 0.75, 0.35],
            [0.20, 0.55, 0.90],
            [0.55, 0.35, 0.85],
        ];
        let bw = (w as f32 * 0.8) / bars.len() as f32;
        let (x0, y0) = (w as f32 * 0.1, h as f32 * 0.3);
        let bh = h as f32 * 0.4;
        for (i, c) in bars.iter().enumerate() {
            f.fill_rect(
                x0 + i as f32 * bw,
                y0,
                bw * 0.92,
                bh,
                [c[0], c[1], c[2], 1.0],
            );
        }
        f
    }
    fn fill_rect(&mut self, x: f32, y: f32, w: f32, h: f32, rgba: [f32; 4]) {
        let (x0, y0) = (x.floor() as i32, y.floor() as i32);
        let (x1, y1) = ((x + w).ceil() as i32, (y + h).ceil() as i32);
        for yy in y0.max(0)..y1.min(self.h as i32) {
            for xx in x0.max(0)..x1.min(self.w as i32) {
                self.blend(xx as u32, yy as u32, rgba, Blend::Normal);
            }
        }
    }
    fn blend(&mut self, x: u32, y: u32, src: [f32; 4], mode: Blend) {
        let i = ((y * self.w + x) * 4) as usize;
        let a = src[3].clamp(0.0, 1.0);
        for c in 0..3 {
            let d = self.px[i + c] as f32 / 255.0;
            let s = src[c].clamp(0.0, 1.0);
            let out = match mode {
                Blend::Normal => s * a + d * (1.0 - a),
                Blend::Add => d + s * a,
                Blend::Screen => 1.0 - (1.0 - d) * (1.0 - s * a),
            };
            self.px[i + c] = (out.clamp(0.0, 1.0) * 255.0).round() as u8;
        }
        // Alpha: normal source-over; additive/screen keep the
        // stronger coverage so transparent renders accumulate.
        let da = self.px[i + 3] as f32 / 255.0;
        let oa = match mode {
            Blend::Normal => a + da * (1.0 - a),
            _ => da.max(a),
        };
        self.px[i + 3] = (oa.clamp(0.0, 1.0) * 255.0).round() as u8;
    }
    /// Soft radial sprite (quadratic falloff).
    fn sprite(&mut self, cx: f32, cy: f32, r: f32, rgba: [f32; 4], mode: Blend) {
        if r <= 0.05 || rgba[3] <= 0.0 {
            return;
        }
        let (x0, x1) = ((cx - r).floor() as i32, (cx + r).ceil() as i32);
        let (y0, y1) = ((cy - r).floor() as i32, (cy + r).ceil() as i32);
        for yy in y0.max(0)..y1.min(self.h as i32) {
            for xx in x0.max(0)..x1.min(self.w as i32) {
                let dx = xx as f32 + 0.5 - cx;
                let dy = yy as f32 + 0.5 - cy;
                let d2 = (dx * dx + dy * dy) / (r * r);
                if d2 < 1.0 {
                    let fall = (1.0 - d2) * (1.0 - d2);
                    self.blend(
                        xx as u32,
                        yy as u32,
                        [rgba[0], rgba[1], rgba[2], rgba[3] * fall],
                        mode,
                    );
                }
            }
        }
    }
    /// Rotated rectangle (confetti), scanline filled.
    fn quad(&mut self, cx: f32, cy: f32, w: f32, h: f32, angle: f32, rgba: [f32; 4]) {
        let (sin, cos) = angle.sin_cos();
        let r = (w * w + h * h).sqrt() / 2.0;
        let (x0, x1) = ((cx - r).floor() as i32, (cx + r).ceil() as i32);
        let (y0, y1) = ((cy - r).floor() as i32, (cy + r).ceil() as i32);
        for yy in y0.max(0)..y1.min(self.h as i32) {
            for xx in x0.max(0)..x1.min(self.w as i32) {
                let dx = xx as f32 + 0.5 - cx;
                let dy = yy as f32 + 0.5 - cy;
                let lx = dx * cos + dy * sin;
                let ly = -dx * sin + dy * cos;
                if lx.abs() <= w / 2.0 && ly.abs() <= h / 2.0 {
                    self.blend(xx as u32, yy as u32, rgba, Blend::Normal);
                }
            }
        }
    }
    /// Thick line segment (speed lines, sparkle arms).
    fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, width: f32, rgba: [f32; 4], mode: Blend) {
        let steps = ((x1 - x0).hypot(y1 - y0) / 2.0).ceil().max(1.0) as u32;
        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            self.sprite(
                x0 + (x1 - x0) * t,
                y0 + (y1 - y0) * t,
                width / 2.0,
                rgba,
                mode,
            );
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Blend {
    Normal,
    Add,
    Screen,
}

fn color_of(s: &Option<String>, fallback: [f32; 3]) -> Result<[f32; 3], DriverError> {
    match s {
        None => Ok(fallback),
        Some(v) => parse_color(v)
            .map(|c| [c.r, c.g, c.b])
            .ok_or_else(|| inp(format!("bad colour {v:?}"))),
    }
}

// ---------------------------------------------------------------- particles

#[derive(Clone)]
struct Particle {
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    age: f32,
    life: f32,
    size: f32,
    seed: f32,
    hue_pick: f32,
    angle: f32,
    spin: f32,
}

struct Preset {
    default_count: u32,
    gravity: f32,
    drag: f32,
    turbulence: f32,
}

fn preset_of(name: &str) -> Result<Preset, DriverError> {
    Ok(match name {
        "fire" => Preset { default_count: 700, gravity: -260.0, drag: 0.6, turbulence: 60.0 },
        "sparkles" => Preset { default_count: 220, gravity: 18.0, drag: 0.4, turbulence: 8.0 },
        "snow" => Preset { default_count: 650, gravity: 55.0, drag: 0.9, turbulence: 26.0 },
        "confetti" => Preset { default_count: 420, gravity: 330.0, drag: 0.55, turbulence: 30.0 },
        other => {
            return Err(inp(format!(
                "particles preset {other:?} (fire|sparkles|snow|confetti)"
            )))
        }
    })
}

const CONFETTI_PALETTE: [[f32; 3]; 7] = [
    [0.95, 0.30, 0.35],
    [0.98, 0.65, 0.15],
    [0.98, 0.88, 0.25],
    [0.35, 0.80, 0.40],
    [0.25, 0.60, 0.95],
    [0.60, 0.40, 0.90],
    [0.95, 0.45, 0.75],
];

/// Fire colour ramp by life fraction: white-hot -> yellow ->
/// orange -> deep red -> smoke-dark.
fn fire_ramp(t: f32) -> [f32; 3] {
    let stops = [
        (0.0, [1.0, 0.98, 0.90]),
        (0.25, [1.0, 0.80, 0.30]),
        (0.55, [0.98, 0.45, 0.10]),
        (0.85, [0.75, 0.16, 0.04]),
        (1.0, [0.25, 0.05, 0.03]),
    ];
    for w in stops.windows(2) {
        if t <= w[1].0 {
            let k = (t - w[0].0) / (w[1].0 - w[0].0).max(1e-6);
            return [
                w[0].1[0] + (w[1].1[0] - w[0].1[0]) * k,
                w[0].1[1] + (w[1].1[1] - w[0].1[1]) * k,
                w[0].1[2] + (w[1].1[2] - w[0].1[2]) * k,
            ];
        }
    }
    stops[stops.len() - 1].1
}

/// Emitter position/rate at time t (linear between keys; preset
/// default position when no keys are given).
fn emitter_at(keys: &[EmitterKey], default: (f32, f32), t_s: f32) -> (f32, f32, f32) {
    if keys.is_empty() {
        return (default.0, default.1, 1.0);
    }
    let at_ms = (t_s * 1000.0) as u64;
    if at_ms <= keys[0].at_ms {
        return (keys[0].x, keys[0].y, keys[0].rate);
    }
    let last = &keys[keys.len() - 1];
    if at_ms >= last.at_ms {
        return (last.x, last.y, last.rate);
    }
    for w in keys.windows(2) {
        if at_ms >= w[0].at_ms && at_ms <= w[1].at_ms {
            let span = (w[1].at_ms - w[0].at_ms).max(1) as f32;
            let k = (at_ms - w[0].at_ms) as f32 / span;
            return (
                w[0].x + (w[1].x - w[0].x) * k,
                w[0].y + (w[1].y - w[0].y) * k,
                w[0].rate + (w[1].rate - w[0].rate) * k,
            );
        }
    }
    (last.x, last.y, last.rate)
}

struct Sim {
    preset_name: String,
    preset: Preset,
    particles: Vec<Particle>,
    budget: usize,
    gravity: f32,
    wind: [f32; 2],
    intensity: f32,
    tint: Option<[f32; 3]>,
    keys: Vec<EmitterKey>,
    rng: Rng,
    spawn_acc: f32,
    time: f32,
    peak: usize,
}

impl Sim {
    fn default_emitter(&self) -> (f32, f32) {
        match self.preset_name.as_str() {
            "fire" => (0.5, 0.96),
            "snow" | "confetti" => (0.5, -0.04),
            _ => (0.5, 0.5),
        }
    }
    fn spawn(&mut self, w: f32, h: f32, prewarm: bool) {
        let (ex, ey, _) = emitter_at(&self.keys, self.default_emitter(), self.time);
        let r = &mut self.rng;
        let unit = (w.min(h) / 720.0).max(0.35);
        let p = match self.preset_name.as_str() {
            "fire" => Particle {
                x: ex * w + r.range(-0.16, 0.16) * w,
                y: ey * h + r.range(-6.0, 6.0),
                vx: r.range(-22.0, 22.0) * unit,
                vy: r.range(-190.0, -110.0) * unit,
                age: 0.0,
                life: r.range(0.7, 1.6),
                size: r.range(16.0, 42.0) * unit,
                seed: r.f32(),
                hue_pick: r.f32(),
                angle: 0.0,
                spin: 0.0,
            },
            "sparkles" => Particle {
                x: if self.keys.is_empty() {
                    r.range(0.0, w)
                } else {
                    ex * w + r.range(-0.22, 0.22) * w
                },
                y: if self.keys.is_empty() {
                    r.range(0.0, h)
                } else {
                    ey * h + r.range(-0.22, 0.22) * h
                },
                vx: r.range(-14.0, 14.0) * unit,
                vy: r.range(-10.0, 16.0) * unit,
                age: 0.0,
                life: r.range(0.6, 1.8),
                size: r.range(5.0, 15.0) * unit,
                seed: r.f32(),
                hue_pick: r.f32(),
                angle: 0.0,
                spin: 0.0,
            },
            "snow" => Particle {
                x: if self.keys.is_empty() {
                    r.range(-0.05, 1.05) * w
                } else {
                    ex * w + r.range(-0.3, 0.3) * w
                },
                y: ey * h + r.range(-30.0, 0.0),
                vx: r.range(-16.0, 16.0) * unit,
                vy: r.range(38.0, 95.0) * unit,
                age: 0.0,
                life: r.range(4.0, 9.0),
                size: r.range(2.2, 6.5) * unit,
                seed: r.f32(),
                hue_pick: r.f32(),
                angle: 0.0,
                spin: 0.0,
            },
            _ => Particle {
                // confetti
                x: if self.keys.is_empty() {
                    r.range(0.0, w)
                } else {
                    ex * w + r.range(-0.25, 0.25) * w
                },
                y: ey * h + r.range(-40.0, 0.0),
                vx: r.range(-70.0, 70.0) * unit,
                vy: r.range(10.0, 90.0) * unit,
                age: 0.0,
                life: r.range(2.5, 5.0),
                size: r.range(6.0, 13.0) * unit,
                seed: r.f32(),
                hue_pick: r.f32(),
                angle: r.range(0.0, std::f32::consts::TAU),
                spin: r.range(-7.0, 7.0),
            },
        };
        let mut p = p;
        if prewarm {
            // Scatter through the volume so frame 0 is already
            // alive instead of an empty emitter ramp.
            let frac = r.f32();
            p.age = p.life * frac;
            p.x += p.vx * p.age * 0.7;
            p.y += p.vy * p.age * 0.7
                + 0.5 * self.gravity * p.age * p.age * 0.35;
            if self.preset_name == "snow" || self.preset_name == "confetti" {
                p.y = r.range(0.0, h);
            }
            if self.preset_name == "fire" {
                p.y = ey * h - r.f32() * h * 0.55;
            }
        }
        self.particles.push(p);
    }
    fn step(&mut self, w: u32, h: u32, dt: f32) {
        let (wf, hf) = (w as f32, h as f32);
        let (_, _, rate) = emitter_at(&self.keys, self.default_emitter(), self.time);
        // Emission fills toward the budget over ~0.8 s, scaled
        // by keyframe rate; dead particles are replaced.
        let want = (self.budget as f32 * rate.clamp(0.0, 4.0)) as usize;
        self.spawn_acc += (self.budget as f32 / 0.8) * rate.clamp(0.0, 4.0) * dt;
        let mut to_spawn = self.spawn_acc.floor() as usize;
        self.spawn_acc -= to_spawn as f32;
        if self.particles.len() < want {
            to_spawn = to_spawn.max(1);
        }
        for _ in 0..to_spawn {
            if self.particles.len() >= want.max(1) && self.time > 0.0 {
                break;
            }
            self.spawn(wf, hf, false);
        }
        let drag_k = (-self.preset.drag * dt).exp();
        let turb = self.preset.turbulence;
        for p in &mut self.particles {
            p.age += dt;
            let sway = (self.time * 2.1 + p.seed * 40.0).sin() * turb;
            p.vx = (p.vx + (self.wind[0] + sway) * dt) * drag_k;
            p.vy = (p.vy + (self.gravity + self.wind[1]) * dt) * drag_k;
            if self.preset_name == "snow" {
                // Terminal velocity: flakes drift, never plummet.
                p.vy = p.vy.min(130.0 * (hf / 720.0).max(0.4));
            }
            if self.preset_name == "confetti" {
                p.vy = p.vy.min(210.0 * (hf / 720.0).max(0.4));
                p.vx += (self.time * 5.0 + p.seed * 30.0).sin() * 130.0 * dt;
            }
            p.x += p.vx * dt;
            p.y += p.vy * dt;
            p.angle += p.spin * dt;
        }
        self.particles.retain(|p| {
            p.age < p.life
                && p.x > -80.0
                && p.x < wf + 80.0
                && p.y > -120.0
                && p.y < hf + 80.0
        });
        self.peak = self.peak.max(self.particles.len());
        self.time += dt;
    }
    fn draw(&self, f: &mut Frame) {
        let inten = self.intensity;
        for p in &self.particles {
            let t = (p.age / p.life).clamp(0.0, 1.0);
            let fade = (t * 6.0).min(1.0) * (1.0 - t).powf(0.7);
            match self.preset_name.as_str() {
                "fire" => {
                    let c = self.tint.unwrap_or_else(|| fire_ramp(t));
                    let size = p.size * (0.55 + 0.9 * t) * inten.sqrt();
                    f.sprite(p.x, p.y, size, [c[0], c[1], c[2], 0.34 * fade * inten], Blend::Add);
                    f.sprite(p.x, p.y, size * 0.45, [1.0, 0.92, 0.75, 0.30 * fade * inten], Blend::Add);
                }
                "sparkles" => {
                    let twinkle = (0.5 + 0.5 * (self.time * 9.0 + p.seed * 60.0).sin()).powf(2.0);
                    let c = self.tint.unwrap_or([1.0, 0.90, 0.62]);
                    let a = fade * twinkle * inten;
                    let arm = p.size * (0.7 + 0.6 * twinkle);
                    f.sprite(p.x, p.y, p.size * 0.55, [c[0], c[1], c[2], 0.55 * a], Blend::Add);
                    f.line(p.x - arm, p.y, p.x + arm, p.y, 2.2, [c[0], c[1], c[2], 0.8 * a], Blend::Add);
                    f.line(p.x, p.y - arm, p.x, p.y + arm, 2.2, [c[0], c[1], c[2], 0.8 * a], Blend::Add);
                }
                "snow" => {
                    let c = self.tint.unwrap_or([0.96, 0.98, 1.0]);
                    let depth = 0.45 + 0.55 * p.seed;
                    f.sprite(p.x, p.y, p.size, [c[0], c[1], c[2], 0.85 * depth * fade.min(1.0) * inten], Blend::Normal);
                }
                _ => {
                    // confetti: flutter foreshortens the quad.
                    let c = self.tint.unwrap_or_else(|| {
                        CONFETTI_PALETTE[(p.hue_pick * 7.0) as usize % 7]
                    });
                    let flutter = (self.time * 6.0 + p.seed * 50.0).cos().abs();
                    let shade = 0.55 + 0.45 * flutter;
                    f.quad(
                        p.x,
                        p.y,
                        p.size,
                        p.size * 0.62 * (0.25 + 0.75 * flutter),
                        p.angle,
                        [c[0] * shade, c[1] * shade, c[2] * shade, (fade * 1.6).min(1.0) * inten],
                    );
                }
            }
        }
    }
}

// ------------------------------------------------------- light leak / flare

fn light_pos(req: &VfxRequest, t: f32, default: (f32, f32)) -> (f32, f32) {
    let (x, y, _) = emitter_at(&req.emitter_keys, default, t);
    (x, y)
}

/// Warm film light leak: two drifting radial gradients (amber +
/// magenta edge) screen-blended, pulsing slowly. Deterministic.
fn apply_light_leak(f: &mut Frame, req: &VfxRequest, t: f32) {
    let (w, h) = (f.w as f32, f.h as f32);
    let drift = if req.emitter_keys.is_empty() {
        (0.88 + 0.10 * (t * 0.35).sin(), 0.12 + 0.08 * (t * 0.27).cos())
    } else {
        light_pos(req, t, (0.88, 0.12))
    };
    let pulse = 0.72 + 0.28 * (t * 1.7).sin();
    let inten = req.intensity * pulse;
    let warm = color_of(&req.color, [1.0, 0.55, 0.22]).unwrap_or([1.0, 0.55, 0.22]);
    let r = w.max(h) * 0.85;
    f.sprite(drift.0 * w, drift.1 * h, r, [warm[0], warm[1], warm[2], 0.55 * inten], Blend::Screen);
    f.sprite(
        (1.0 - drift.0) * w * 0.7,
        (0.25 + 0.1 * (t * 0.4).sin()) * h,
        r * 0.7,
        [0.85, 0.25, 0.45, 0.30 * inten],
        Blend::Screen,
    );
    // Hot core near the leak source.
    f.sprite(drift.0 * w, drift.1 * h, r * 0.28, [1.0, 0.85, 0.60, 0.65 * inten], Blend::Screen);
}

/// Lens flare: bright core + halo + anamorphic streak + ghost
/// discs along the axis through frame centre.
fn apply_flare(f: &mut Frame, req: &VfxRequest, t: f32) {
    let (w, h) = (f.w as f32, f.h as f32);
    let pos = if req.emitter_keys.is_empty() {
        (0.72 + 0.06 * (t * 0.5).sin(), 0.28 + 0.05 * (t * 0.4).cos())
    } else {
        light_pos(req, t, (0.72, 0.28))
    };
    let (lx, ly) = (pos.0 * w, pos.1 * h);
    let inten = req.intensity;
    let c = color_of(&req.color, [0.75, 0.85, 1.0]).unwrap_or([0.75, 0.85, 1.0]);
    let unit = w.min(h);
    // Ghosts between light and centre, mirrored past it.
    let (cx, cy) = (w / 2.0, h / 2.0);
    for (k, r_frac, a) in [
        (0.35f32, 0.055f32, 0.20f32),
        (0.65, 0.035, 0.26),
        (1.15, 0.075, 0.16),
        (1.55, 0.045, 0.22),
        (2.0, 0.10, 0.12),
    ] {
        let gx = lx + (cx - lx) * k;
        let gy = ly + (cy - ly) * k;
        f.sprite(gx, gy, unit * r_frac, [c[0], c[1], c[2], a * inten], Blend::Add);
        // Ring edge: brighter rim via a second smaller dark-ish
        // pass is skipped; a thin bright ring reads better.
        f.sprite(gx, gy, unit * r_frac * 0.82, [c[0] * 0.4, c[1] * 0.4, c[2] * 0.4, a * 0.5 * inten], Blend::Add);
    }
    // Halo + core + streak.
    f.sprite(lx, ly, unit * 0.30, [c[0], c[1], c[2], 0.35 * inten], Blend::Add);
    f.sprite(lx, ly, unit * 0.10, [1.0, 1.0, 1.0, 0.85 * inten], Blend::Add);
    f.sprite(lx, ly, unit * 0.035, [1.0, 1.0, 1.0, 1.0 * inten], Blend::Add);
    f.line(lx - w * 0.42, ly, lx + w * 0.42, ly, unit * 0.012, [c[0], c[1], c[2], 0.55 * inten], Blend::Add);
    f.line(lx - w * 0.20, ly, lx + w * 0.20, ly, unit * 0.03, [1.0, 1.0, 1.0, 0.35 * inten], Blend::Add);
}

// ------------------------------------------------------------ pixel effects

fn shift_rows(f: &mut Frame, seed: u64, frame_idx: u64, intensity: f32) {
    // Glitch slices: bands of rows offset horizontally, some
    // frames clean (bursty), deterministic per frame.
    let burst = hash01(seed, frame_idx, 7, 1);
    if burst > 0.35 + 0.45 * intensity.min(1.5) {
        return;
    }
    let (w, h) = (f.w as usize, f.h as usize);
    let src = f.px.clone();
    let slices = 3 + (hash01(seed, frame_idx, 8, 2) * 7.0 * intensity) as usize;
    for s in 0..slices {
        let y0 = (hash01(seed, frame_idx, 100 + s as u64, 3) * h as f32) as usize;
        let band = 2 + (hash01(seed, frame_idx, 200 + s as u64, 4) * h as f32 * 0.08) as usize;
        let shift = ((hash01(seed, frame_idx, 300 + s as u64, 5) - 0.5)
            * 90.0
            * intensity) as i32;
        for y in y0..(y0 + band).min(h) {
            for x in 0..w {
                let sx = (x as i32 - shift).rem_euclid(w as i32) as usize;
                let (di, si) = ((y * w + x) * 4, (y * w + sx) * 4);
                f.px[di..di + 4].copy_from_slice(&src[si..si + 4]);
            }
        }
    }
    // Block corruption: a few rectangles get channel-swapped /
    // inverted colour.
    let blocks = (hash01(seed, frame_idx, 9, 6) * 4.0 * intensity) as usize;
    for b in 0..blocks {
        let bx = (hash01(seed, frame_idx, 400 + b as u64, 7) * w as f32) as usize;
        let by = (hash01(seed, frame_idx, 500 + b as u64, 8) * h as f32) as usize;
        let bw = 20 + (hash01(seed, frame_idx, 600 + b as u64, 9) * w as f32 * 0.25) as usize;
        let bh = 4 + (hash01(seed, frame_idx, 700 + b as u64, 10) * 26.0) as usize;
        for y in by..(by + bh).min(h) {
            for x in bx..(bx + bw).min(w) {
                let i = (y * w + x) * 4;
                let (r, g, bl) = (f.px[i], f.px[i + 1], f.px[i + 2]);
                f.px[i] = bl;
                f.px[i + 1] = 255 - g;
                f.px[i + 2] = r;
            }
        }
    }
}

fn rgb_split(f: &mut Frame, dx: i32, dy: i32) {
    if dx == 0 && dy == 0 {
        return;
    }
    let (w, h) = (f.w as i32, f.h as i32);
    let src = f.px.clone();
    for y in 0..h {
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            let rx = (x - dx).clamp(0, w - 1);
            let ry = (y - dy).clamp(0, h - 1);
            let bx = (x + dx).clamp(0, w - 1);
            let by = (y + dy).clamp(0, h - 1);
            f.px[i] = src[((ry * w + rx) * 4) as usize];
            f.px[i + 2] = src[((by * w + bx) * 4 + 2) as usize];
        }
    }
}

fn scanlines(f: &mut Frame, t: f32, intensity: f32, rolling: bool) {
    let (w, h) = (f.w as usize, f.h as usize);
    let dark = (0.42 * intensity).clamp(0.0, 0.85);
    let roll_y = ((t * 0.13) % 1.2 - 0.1) * h as f32;
    for y in 0..h {
        let mut k = if y % 2 == 1 { 1.0 - dark } else { 1.0 };
        if rolling {
            let d = (y as f32 - roll_y).abs();
            if d < h as f32 * 0.06 {
                k *= 1.0 + 0.25 * intensity * (1.0 - d / (h as f32 * 0.06));
            }
        }
        if (k - 1.0).abs() < 1e-4 {
            continue;
        }
        for x in 0..w {
            let i = (y * w + x) * 4;
            for c in 0..3 {
                f.px[i + c] = (f.px[i + c] as f32 * k).clamp(0.0, 255.0) as u8;
            }
        }
    }
}

fn film_grain(f: &mut Frame, seed: u64, frame_idx: u64, intensity: f32, colour: bool) {
    let amp = 34.0 * intensity;
    let (w, h) = (f.w as u64, f.h as u64);
    for y in 0..h {
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            if f.px[i + 3] == 0 {
                continue;
            }
            let n = hash01(seed, frame_idx, x, y) - 0.5;
            for c in 0..3 {
                let nc = if colour {
                    hash01(seed ^ 0x51AB, frame_idx, x * 3 + c as u64, y) - 0.5
                } else {
                    n
                };
                f.px[i + c] =
                    (f.px[i + c] as f32 + nc * 2.0 * amp).clamp(0.0, 255.0) as u8;
            }
        }
    }
}

fn vhs(f: &mut Frame, req: &VfxRequest, t: f32, frame_idx: u64) {
    let (w, h) = (f.w as usize, f.h as usize);
    let inten = req.intensity;
    // Chroma smear: horizontal 5-tap blur on R/B, luma kept.
    let src = f.px.clone();
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) * 4;
            for c in [0usize, 2] {
                let mut acc = 0f32;
                let mut wsum = 0f32;
                for (off, wt) in [(-3i32, 1.0f32), (-1, 2.0), (0, 3.0), (1, 2.0), (3, 1.0)] {
                    let sx = (x as i32 + off).clamp(0, w as i32 - 1) as usize;
                    acc += src[(y * w + sx) * 4 + c] as f32 * wt;
                    wsum += wt;
                }
                let blurred = acc / wsum;
                f.px[i + c] =
                    (src[i + c] as f32 * (1.0 - 0.65 * inten.min(1.0)) + blurred * 0.65 * inten.min(1.0))
                        .clamp(0.0, 255.0) as u8;
            }
            // Slight desaturation + lifted blacks (tape look).
            let (r, g, b) = (f.px[i] as f32, f.px[i + 1] as f32, f.px[i + 2] as f32);
            let luma = 0.299 * r + 0.587 * g + 0.114 * b;
            let sat = 1.0 - 0.30 * inten.min(1.0);
            f.px[i] = (luma + (r - luma) * sat + 10.0).clamp(0.0, 255.0) as u8;
            f.px[i + 1] = (luma + (g - luma) * sat + 10.0).clamp(0.0, 255.0) as u8;
            f.px[i + 2] = (luma + (b - luma) * sat + 12.0).clamp(0.0, 255.0) as u8;
        }
    }
    // Line jitter: small per-row horizontal wobble.
    let src = f.px.clone();
    for y in 0..h {
        let j = ((hash01(req.seed, frame_idx, y as u64, 21) - 0.5) * 5.0 * inten) as i32;
        if j == 0 {
            continue;
        }
        for x in 0..w {
            let sx = (x as i32 - j).rem_euclid(w as i32) as usize;
            let (di, si) = ((y * w + x) * 4, (y * w + sx) * 4);
            f.px[di..di + 4].copy_from_slice(&src[si..si + 4]);
        }
    }
    // Tracking band: noisy bright strip drifting down.
    let band_y = ((t * 0.07) % 1.15 - 0.05) * h as f32;
    let band_h = h as f32 * 0.05;
    for y in 0..h {
        let d = (y as f32 - band_y).abs();
        if d < band_h {
            let k = (1.0 - d / band_h) * inten.min(1.5);
            for x in 0..w {
                let i = (y * w + x) * 4;
                let n = hash01(req.seed ^ 0x77, frame_idx, x as u64, y as u64);
                for c in 0..3 {
                    let v = f.px[i + c] as f32;
                    f.px[i + c] = (v + (n * 255.0 - v) * 0.55 * k).clamp(0.0, 255.0) as u8;
                }
            }
        }
    }
    scanlines(f, t, 0.55 * inten, false);
    film_grain(f, req.seed ^ 0xBEEF, frame_idx, 0.45 * inten, true);
}

fn speed_lines(f: &mut Frame, req: &VfxRequest, t: f32, frame_idx: u64) {
    let (w, h) = (f.w as f32, f.h as f32);
    let (cx, cy) = (w / 2.0, h / 2.0);
    let c = color_of(&req.color, [1.0, 1.0, 1.0]).unwrap_or([1.0, 1.0, 1.0]);
    let count = 90;
    let max_r = (w * w + h * h).sqrt() / 2.0;
    for i in 0..count {
        // Each line cycles outward; phase from hash so the
        // pattern is deterministic per seed, animated by t.
        let ang = hash01(req.seed, i, 31, 1) * std::f32::consts::TAU;
        let speed = 0.55 + hash01(req.seed, i, 32, 2) * 0.8;
        let phase = (hash01(req.seed, i, 33, 3) + t * speed) % 1.0;
        let r0 = max_r * (0.16 + 0.84 * phase);
        let len = max_r * (0.10 + 0.30 * phase) * req.intensity.min(1.6);
        let alpha = (phase * std::f32::consts::PI).sin() * 0.85 * req.intensity.min(1.4);
        if alpha <= 0.02 {
            continue;
        }
        // Slight angular jitter per frame = hand-drawn energy.
        let jitter = (hash01(req.seed, frame_idx, i, 34) - 0.5) * 0.012;
        let (s2, c2) = (ang + jitter).sin_cos();
        f.line(
            cx + c2 * r0,
            cy + s2 * r0,
            cx + c2 * (r0 + len),
            cy + s2 * (r0 + len),
            2.6,
            [c[0], c[1], c[2], alpha],
            Blend::Normal,
        );
    }
}

// ------------------------------------------------------------- io pipeline

fn probe(path: &Path) -> (Option<u64>, bool) {
    let dur = Command::new("ffprobe")
        .args(["-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0"])
        .arg(path)
        .output()
        .ok()
        .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse::<f64>().ok())
        .map(|s| (s * 1000.0).round() as u64);
    let has_audio = Command::new("ffprobe")
        .args([
            "-v", "error", "-select_streams", "a", "-show_entries",
            "stream=codec_type", "-of", "csv=p=0",
        ])
        .arg(path)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).contains("audio"))
        .unwrap_or(false);
    (dur, has_audio)
}

struct SourceClip {
    child: Child,
    frame_bytes: usize,
    last: Option<Vec<u8>>,
}
impl SourceClip {
    fn open(source: &str, w: u32, h: u32, fps: u32) -> Result<SourceClip, DriverError> {
        if !Path::new(source).exists() {
            return Err(inp(format!("vfx source not found: {source}")));
        }
        let child = Command::new("ffmpeg")
            .args(["-v", "error", "-stream_loop", "-1", "-i"])
            .arg(source)
            .args([
                "-vf",
                &format!("fps={fps},scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h}"),
                "-f", "rawvideo", "-pix_fmt", "rgba", "pipe:1",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| DriverError::MissingTool(format!("ffmpeg: {e}")))?;
        Ok(SourceClip {
            child,
            frame_bytes: (w * h * 4) as usize,
            last: None,
        })
    }
    fn next_frame(&mut self) -> Option<Vec<u8>> {
        let mut buf = vec![0u8; self.frame_bytes];
        let stdout = self.child.stdout.as_mut()?;
        match stdout.read_exact(&mut buf) {
            Ok(()) => {
                self.last = Some(buf.clone());
                Some(buf)
            }
            Err(_) => self.last.clone(),
        }
    }
}
impl Drop for SourceClip {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

enum OutKind {
    Png,
    Mp4,
    WebmAlpha,
    MovAlpha,
}

fn out_kind(output: &str, transparent: bool) -> Result<OutKind, DriverError> {
    let lower = output.to_ascii_lowercase();
    if lower.ends_with(".png") {
        Ok(OutKind::Png)
    } else if lower.ends_with(".webm") {
        Ok(OutKind::WebmAlpha)
    } else if lower.ends_with(".mov") {
        Ok(OutKind::MovAlpha)
    } else if lower.ends_with(".mp4") || lower.ends_with(".m4v") {
        if transparent {
            Err(inp(
                "transparent output needs .webm (VP9 alpha), .mov (qtrle alpha) or .png; MP4 has no alpha channel",
            ))
        } else {
            Ok(OutKind::Mp4)
        }
    } else {
        Err(inp(format!(
            "vfx output {output:?}: use .mp4, .webm, .mov or .png"
        )))
    }
}

struct Sink {
    kind_is_png: bool,
    output: PathBuf,
    w: u32,
    h: u32,
    frames_dir: Option<PathBuf>,
    written: u64,
    child: Option<Child>,
}
impl Sink {
    fn open(
        req: &VfxRequest,
        kind: &OutKind,
        audio_source: Option<&str>,
    ) -> Result<Sink, DriverError> {
        let out = PathBuf::from(&req.output);
        if let Some(parent) = out.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| inp(format!("{}: {e}", parent.display())))?;
            }
        }
        let fd = req.frames_dir.as_ref().map(PathBuf::from);
        if let Some(d) = &fd {
            std::fs::create_dir_all(d)
                .map_err(|e| inp(format!("{}: {e}", d.display())))?;
        }
        let (w, h, fps) = (req.width, req.height, req.fps);
        let child = match kind {
            OutKind::Png => None,
            _ => {
                let mut cmd = Command::new("ffmpeg");
                cmd.args([
                    "-y", "-v", "error",
                    "-f", "rawvideo", "-pix_fmt", "rgba",
                    "-s", &format!("{w}x{h}"),
                    "-r", &fps.to_string(),
                    "-i", "-",
                ]);
                let dur_s = format!("{:.3}", req.duration_ms as f64 / 1000.0);
                match kind {
                    OutKind::Mp4 => {
                        let (ew, eh) = (w - w % 2, h - h % 2);
                        if ew == 0 || eh == 0 {
                            return Err(inp("mp4 canvas too small"));
                        }
                        if let Some(src) = audio_source {
                            cmd.args(["-stream_loop", "-1", "-i"]).arg(src);
                            cmd.args([
                                "-map", "0:v", "-map", "1:a?",
                                "-vf", &format!("scale={ew}:{eh}"),
                                "-c:v", "libx264", "-pix_fmt", "yuv420p",
                                "-c:a", "aac", "-t", &dur_s,
                                "-r", &fps.to_string(),
                            ]);
                        } else {
                            cmd.args([
                                "-vf", &format!("scale={ew}:{eh}"),
                                "-c:v", "libx264", "-pix_fmt", "yuv420p",
                                "-r", &fps.to_string(),
                            ]);
                        }
                    }
                    OutKind::WebmAlpha => {
                        cmd.args([
                            "-c:v", "libvpx-vp9", "-pix_fmt", "yuva420p",
                            "-b:v", "0", "-crf", "28",
                            "-r", &fps.to_string(),
                        ]);
                    }
                    OutKind::MovAlpha => {
                        cmd.args(["-c:v", "qtrle", "-pix_fmt", "argb", "-r", &fps.to_string()]);
                    }
                    OutKind::Png => unreachable!(),
                }
                let c = cmd
                    .arg(&out)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped())
                    .spawn()
                    .map_err(|e| DriverError::MissingTool(format!("ffmpeg: {e}")))?;
                Some(c)
            }
        };
        Ok(Sink {
            kind_is_png: matches!(kind, OutKind::Png),
            output: out,
            w,
            h,
            frames_dir: fd,
            written: 0,
            child,
        })
    }
    fn push(&mut self, rgba: &[u8]) -> Result<(), DriverError> {
        if let Some(d) = &self.frames_dir {
            let p = d.join(format!("frame_{:04}.png", self.written));
            std::fs::write(&p, encode_png(self.w, self.h, rgba))
                .map_err(|e| inp(format!("{}: {e}", p.display())))?;
        }
        if let Some(child) = &mut self.child {
            let stdin = child
                .stdin
                .as_mut()
                .ok_or_else(|| inp("ffmpeg stdin closed"))?;
            stdin
                .write_all(rgba)
                .map_err(|e| DriverError::FfmpegError(format!("ffmpeg pipe: {e}")))?;
        } else if self.kind_is_png {
            std::fs::write(&self.output, encode_png(self.w, self.h, rgba))
                .map_err(|e| inp(format!("{}: {e}", self.output.display())))?;
        }
        self.written += 1;
        Ok(())
    }
    fn finish(mut self) -> Result<u64, DriverError> {
        if let Some(mut child) = self.child.take() {
            drop(child.stdin.take());
            let out = child
                .wait_with_output()
                .map_err(|e| DriverError::FfmpegError(e.to_string()))?;
            if !out.status.success() {
                return Err(DriverError::FfmpegError(format!(
                    "ffmpeg encode failed: {}",
                    String::from_utf8_lossy(&out.stderr)
                        .chars()
                        .take(400)
                        .collect::<String>()
                )));
            }
        }
        Ok(self.written)
    }
}

// ------------------------------------------------------------------ render

const ACTIONS: [&str; 9] = [
    "particles",
    "light-leak",
    "flare",
    "glitch",
    "rgb-split",
    "scanlines",
    "vhs",
    "film-grain",
    "speed-lines",
];

/// Measured VP9-alpha capability of the installed ffmpeg:
/// encode 2 tiny alpha frames and check the probed pix_fmt.
/// Some builds silently drop alpha (yuv420p) — never fake it.
fn vp9_alpha_works() -> bool {
    let tmp = std::env::temp_dir().join(format!(
        "ali-vfx-alpha-probe-{}.webm",
        std::process::id()
    ));
    let enc = Command::new("ffmpeg")
        .args([
            "-y", "-v", "error",
            "-f", "lavfi", "-i",
            "color=c=red@0.5:size=64x64:rate=30:duration=0.1,format=rgba",
            "-c:v", "libvpx-vp9", "-pix_fmt", "yuva420p",
            "-b:v", "0", "-crf", "28",
        ])
        .arg(&tmp)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !enc {
        return false;
    }
    let ok = Command::new("ffprobe")
        .args(["-v", "error", "-show_entries", "stream=pix_fmt", "-of", "csv=p=0"])
        .arg(&tmp)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).contains("yuva"))
        .unwrap_or(false);
    let _ = std::fs::remove_file(&tmp);
    ok
}

pub fn render_vfx(req: &VfxRequest) -> Result<VfxResult, DriverError> {
    if !ACTIONS.contains(&req.action.as_str()) {
        return Err(inp(format!(
            "vfx action {:?} ({})",
            req.action,
            ACTIONS.join("|")
        )));
    }
    if req.width == 0 || req.height == 0 || req.width > 3840 || req.height > 3840 {
        return Err(inp(format!(
            "canvas {}x{} outside 1..=3840",
            req.width, req.height
        )));
    }
    if !(1..=120).contains(&req.fps) {
        return Err(inp(format!("fps {} outside 1..=120", req.fps)));
    }
    if !(0.0..=2.0).contains(&req.intensity) || !req.intensity.is_finite() {
        return Err(inp("intensity outside 0..=2"));
    }
    if req.count > MAX_PARTICLES {
        return Err(inp(format!("count over {MAX_PARTICLES} cap")));
    }
    if let Some(g) = req.gravity {
        if !g.is_finite() || g.abs() > 4000.0 {
            return Err(inp("gravity outside -4000..=4000"));
        }
    }
    if req.wind.iter().any(|v| !v.is_finite() || v.abs() > 4000.0) {
        return Err(inp("wind outside -4000..=4000"));
    }
    let mut keys = req.emitter_keys.clone();
    keys.sort_by_key(|k| k.at_ms);
    for k in &keys {
        if !(0.0..=1.0).contains(&k.x) || !(0.0..=1.0).contains(&k.y) {
            return Err(inp("emitter key x/y outside 0..=1"));
        }
        if !(0.0..=4.0).contains(&k.rate) {
            return Err(inp("emitter key rate outside 0..=4"));
        }
    }
    if req.transparent && req.source.is_some() {
        return Err(inp(
            "transparent render has no source clip; drop source or transparent",
        ));
    }
    let kind = out_kind(&req.output, req.transparent)?;
    if req.transparent && matches!(kind, OutKind::WebmAlpha) && !vp9_alpha_works() {
        return Err(DriverError::Unsupported(
            "this ffmpeg drops VP9 alpha (measured pix_fmt yuv420p); use .mov (qtrle alpha) or .png sequence for transparent output".into(),
        ));
    }
    let is_png = matches!(kind, OutKind::Png);
    let frames = if is_png {
        1
    } else {
        ((req.duration_ms as f64 / 1000.0) * req.fps as f64)
            .round()
            .max(1.0) as u64
    };
    if frames > MAX_FRAMES {
        return Err(inp(format!(
            "{frames} frames over the {MAX_FRAMES} cap; shorten duration or fps"
        )));
    }

    let bg = color_of(&req.background, [0.04, 0.04, 0.07])?;
    let tint = match &req.color {
        Some(c) => Some(color_of(&Some(c.clone()), [1.0, 1.0, 1.0])?),
        None => None,
    };

    let mut sim = if req.action == "particles" {
        let preset = preset_of(&req.preset)?;
        let budget = if req.count > 0 {
            req.count
        } else {
            preset.default_count
        } as usize;
        let mut s = Sim {
            preset_name: req.preset.clone(),
            gravity: req.gravity.unwrap_or(preset.gravity),
            preset,
            particles: Vec::new(),
            budget,
            wind: req.wind,
            intensity: req.intensity,
            tint,
            keys: keys.clone(),
            rng: Rng::new(req.seed),
            spawn_acc: 0.0,
            time: 0.0,
            peak: 0,
        };
        // Prewarm so the first frame is already alive.
        for _ in 0..budget {
            s.spawn(req.width as f32, req.height as f32, true);
        }
        s.peak = s.particles.len();
        Some(s)
    } else {
        None
    };

    let mut clip = match &req.source {
        Some(src) => Some(SourceClip::open(src, req.width, req.height, req.fps)?),
        None => None,
    };
    let audio_source = match (&req.source, &kind) {
        (Some(src), OutKind::Mp4) => {
            let (_, has_audio) = probe(Path::new(src));
            if has_audio {
                Some(src.as_str())
            } else {
                None
            }
        }
        _ => None,
    };
    let mut sink = Sink::open(req, &kind, audio_source)?;
    let dt = 1.0 / req.fps as f32;
    let start_frame = if is_png {
        (req.at_ms as f32 / 1000.0 * req.fps as f32).round() as u64
    } else {
        0
    };
    // For a PNG still, fast-forward the sim / clip to at_ms.
    if is_png {
        if let Some(s) = &mut sim {
            for _ in 0..start_frame.min(MAX_FRAMES) {
                s.step(req.width, req.height, dt);
            }
        }
        if let Some(c) = &mut clip {
            for _ in 0..start_frame.min(MAX_FRAMES) {
                let _ = c.next_frame();
            }
        }
    }

    let pixel_action = matches!(
        req.action.as_str(),
        "glitch" | "rgb-split" | "scanlines" | "vhs" | "film-grain"
    );
    for i in 0..frames {
        let frame_idx = start_frame + i;
        let t = frame_idx as f32 * dt;
        let mut f = if let Some(c) = &mut clip {
            match c.next_frame() {
                Some(px) => Frame { w: req.width, h: req.height, px },
                None => {
                    return Err(DriverError::FfmpegError(format!(
                        "could not decode source clip {}",
                        req.source.as_deref().unwrap_or("")
                    )))
                }
            }
        } else if req.transparent {
            Frame::filled(req.width, req.height, [0, 0, 0, 0])
        } else if pixel_action {
            Frame::test_pattern(req.width, req.height)
        } else {
            Frame::gradient(
                req.width,
                req.height,
                [bg[0] * 1.6, bg[1] * 1.6, bg[2] * 1.8],
                bg,
            )
        };
        match req.action.as_str() {
            "particles" => {
                let s = sim.as_mut().expect("sim built for particles");
                if i > 0 || !is_png {
                    s.step(req.width, req.height, dt);
                }
                s.draw(&mut f);
            }
            "light-leak" => apply_light_leak(&mut f, req, t),
            "flare" => apply_flare(&mut f, req, t),
            "glitch" => {
                shift_rows(&mut f, req.seed, frame_idx, req.intensity);
                let dx = ((hash01(req.seed, frame_idx, 41, 1) - 0.5)
                    * 26.0
                    * req.intensity) as i32;
                rgb_split(&mut f, dx, 0);
                film_grain(&mut f, req.seed ^ 0x6A, frame_idx, 0.35 * req.intensity, true);
            }
            "rgb-split" => {
                let base = 7.0 * req.intensity;
                let dx = (base * (0.7 + 0.3 * (t * 2.3).sin())).round() as i32;
                rgb_split(&mut f, dx, (dx as f32 * 0.35).round() as i32);
            }
            "scanlines" => scanlines(&mut f, t, req.intensity, true),
            "vhs" => vhs(&mut f, req, t, frame_idx),
            "film-grain" => {
                film_grain(&mut f, req.seed, frame_idx, req.intensity, false)
            }
            "speed-lines" => speed_lines(&mut f, req, t, frame_idx),
            _ => unreachable!(),
        }
        sink.push(&f.px)?;
    }
    let written = sink.finish()?;
    let duration_ms = if is_png { 0 } else { req.duration_ms };
    let measured = if duration_ms > 0 {
        probe(Path::new(&req.output)).0
    } else {
        None
    };
    let verified = match measured {
        Some(m) => (m as i64 - duration_ms as i64).abs() <= 150,
        None => duration_ms == 0 && Path::new(&req.output).exists(),
    };
    Ok(VfxResult {
        output: req.output.clone(),
        action: req.action.clone(),
        preset: if req.action == "particles" {
            Some(req.preset.clone())
        } else {
            None
        },
        width: req.width,
        height: req.height,
        fps: req.fps,
        frames: written,
        duration_ms,
        measured_ms: measured,
        verified,
        renderer: "native Rust CPU particles/VFX (no GPU/browser)".into(),
        base: if req.source.is_some() {
            "clip".into()
        } else if req.transparent {
            "transparent".into()
        } else {
            "background".into()
        },
        peak_particles: sim.map(|s| s.peak).unwrap_or(0),
        unsupported: Vec::new(),
        frames_dir: req.frames_dir.clone(),
    })
}

// ------------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;

    fn req(action: &str) -> VfxRequest {
        serde_json::from_value(serde_json::json!({
            "action": action, "output": "out.mp4",
            "width": 320, "height": 180, "fps": 30, "duration_ms": 500
        }))
        .unwrap()
    }

    #[test]
    fn rng_is_deterministic() {
        let mut a = Rng::new(7);
        let mut b = Rng::new(7);
        for _ in 0..100 {
            assert_eq!(a.next_u64(), b.next_u64());
        }
        let mut c = Rng::new(8);
        assert_ne!(Rng::new(7).next_u64(), c.next_u64());
    }

    #[test]
    fn fire_ramp_endpoints() {
        assert_eq!(fire_ramp(0.0), [1.0, 0.98, 0.90]);
        let end = fire_ramp(1.0);
        assert!(end[0] < 0.3 && end[2] < 0.1);
    }

    #[test]
    fn emitter_keys_interpolate() {
        let keys = vec![
            EmitterKey { at_ms: 0, x: 0.1, y: 0.9, rate: 1.0 },
            EmitterKey { at_ms: 1000, x: 0.9, y: 0.1, rate: 2.0 },
        ];
        let (x, y, rate) = emitter_at(&keys, (0.5, 0.5), 0.5);
        assert!((x - 0.5).abs() < 1e-6 && (y - 0.5).abs() < 1e-6);
        assert!((rate - 1.5).abs() < 1e-6);
        let (x, _, _) = emitter_at(&keys, (0.5, 0.5), 5.0);
        assert!((x - 0.9).abs() < 1e-6);
    }

    #[test]
    fn sim_spawns_and_dies() {
        let mut r = req("particles");
        r.preset = "snow".into();
        let preset = preset_of("snow").unwrap();
        let mut s = Sim {
            preset_name: "snow".into(),
            gravity: preset.gravity,
            preset,
            particles: Vec::new(),
            budget: 100,
            wind: [0.0, 0.0],
            intensity: 1.0,
            tint: None,
            keys: Vec::new(),
            rng: Rng::new(3),
            spawn_acc: 0.0,
            time: 0.0,
            peak: 0,
        };
        for _ in 0..100 {
            s.spawn(320.0, 180.0, true);
        }
        for _ in 0..60 {
            s.step(320, 180, 1.0 / 30.0);
        }
        assert!(s.peak >= 90, "peak {}", s.peak);
        assert!(!s.particles.is_empty());
        let mut f = Frame::filled(320, 180, [0, 0, 0, 255]);
        s.draw(&mut f);
        assert!(f.px.iter().any(|&v| v > 40), "snow drew nothing");
    }

    #[test]
    fn glitch_is_deterministic_and_changes_pixels() {
        let mut a = Frame::test_pattern(160, 90);
        let mut b = Frame::test_pattern(160, 90);
        shift_rows(&mut a, 42, 10, 1.2);
        shift_rows(&mut b, 42, 10, 1.2);
        assert_eq!(a.px, b.px);
        let plain = Frame::test_pattern(160, 90);
        // At least one of a run of frames must differ (bursty).
        let mut changed = a.px != plain.px;
        for i in 0..12 {
            let mut g = Frame::test_pattern(160, 90);
            shift_rows(&mut g, 42, i, 1.2);
            changed |= g.px != plain.px;
        }
        assert!(changed);
    }

    #[test]
    fn validation_refusals() {
        let mut r = req("particles");
        r.preset = "lava".into();
        assert_eq!(render_vfx(&r).unwrap_err().mcp_kind(), "input");
        let mut r = req("glitch");
        r.transparent = true; // mp4 + alpha
        assert_eq!(render_vfx(&r).unwrap_err().mcp_kind(), "input");
        let r = req("warp");
        assert_eq!(render_vfx(&r).unwrap_err().mcp_kind(), "input");
        let mut r = req("particles");
        r.count = MAX_PARTICLES + 1;
        assert_eq!(render_vfx(&r).unwrap_err().mcp_kind(), "input");
        let mut r = req("particles");
        r.source = Some("nope.mp4".into());
        r.transparent = true;
        r.output = "out.webm".into();
        assert_eq!(render_vfx(&r).unwrap_err().mcp_kind(), "input");
    }
}
