//! Multi-round-14 Round AN: animation studio pro, native Rust.
//!
//! Caller 2D bone rig (forward kinematics over caller bones and
//! pose keys), lip-sync mouth shapes from caller timings, and a
//! procedural walk cycle. Nothing is detected or transcribed:
//! bones, cues and timings are caller data; the built-in
//! humanoid rig is a labelled template when no bones are given.

use crate::driver_common::check_input_output;
use crate::frameio;
use crate::raster::{check_canvas, ease_in_out, encode_rgba, Canvas};
use crate::render_util::{inp, probe_media, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PoseKey {
    pub at_ms: u64,
    pub angle_deg: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Bone {
    pub name: String,
    /// Parent bone name; empty = root (attached at character origin).
    #[serde(default)]
    pub parent: String,
    /// Length in character units (character height ~ 3.2 units).
    pub length: f64,
    /// Rest angle, degrees, 0 = pointing down, + = clockwise.
    #[serde(default)]
    pub angle_deg: f64,
    /// Limb thickness in character units (0 = default).
    #[serde(default)]
    pub width: f64,
    /// RRGGBB colour (empty = palette cycle).
    #[serde(default)]
    pub color: String,
    /// Optional caller sprite image drawn along the bone.
    #[serde(default)]
    pub image: String,
    #[serde(default)]
    pub keys: Vec<PoseKey>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MouthCue {
    pub start_ms: u64,
    pub end_ms: u64,
    /// A|E|I|O|U|M|F|L|rest (empty = derive from text first letter).
    #[serde(default)]
    pub shape: String,
    #[serde(default)]
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnimStudioRequest {
    /// rig | lip-sync | walk | full
    pub action: String,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub audio_path: Option<String>,
    #[serde(default)]
    pub background: Option<String>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub bones: Vec<Bone>,
    #[serde(default)]
    pub cues: Vec<MouthCue>,
    /// Walk speed multiplier (0 = 1.0).
    #[serde(default)]
    pub walk_speed: f64,
    /// Stride length in character units (0 = 0.9).
    #[serde(default)]
    pub stride: f64,
    /// studio | paper | night
    #[serde(default)]
    pub style: String,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default)]
    pub fps: u32,
    #[serde(default)]
    pub fa_digits: bool,
}

impl Default for AnimStudioRequest {
    fn default() -> Self {
        Self {
            action: "full".into(), output: String::new(), audio_path: None,
            background: None, title: String::new(), bones: Vec::new(),
            cues: Vec::new(), walk_speed: 0.0, stride: 0.0,
            style: String::new(), width: 0, height: 0, duration_ms: 0,
            fps: 0, fa_digits: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AnimStudioResult {
    pub action: String,
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub frames: u32,
    pub bones: u32,
    pub cues: u32,
    pub shapes_used: Vec<String>,
    pub walk_cycles: f64,
    pub template_rig: bool,
    pub style: String,
    pub verified: bool,
    pub notes: Vec<String>,
}

struct Palette { bg: [u8; 3], ground: [u8; 3], panel: [u8; 3], ink: [u8; 3], skin: [u8; 3], a: [u8; 3], b: [u8; 3] }

fn palette(style: &str) -> Result<Palette> {
    Ok(match style {
        "" | "studio" => Palette { bg: [26, 30, 46], ground: [38, 44, 66], panel: [34, 40, 60], ink: [245, 247, 255], skin: [244, 194, 154], a: [255, 170, 66], b: [92, 200, 255] },
        "paper" => Palette { bg: [246, 242, 232], ground: [232, 224, 206], panel: [255, 252, 246], ink: [36, 36, 44], skin: [244, 194, 154], a: [220, 92, 60], b: [42, 110, 220] },
        "night" => Palette { bg: [10, 12, 26], ground: [18, 22, 40], panel: [20, 24, 44], ink: [235, 240, 255], skin: [238, 186, 146], a: [255, 205, 84], b: [170, 130, 255] },
        other => return Err(inp(format!("unknown style {other:?} (studio|paper|night)"))),
    })
}

/// Built-in humanoid template rig (labelled; caller bones win).
/// Angles: 0 = down, + clockwise. Root "hips" points up (-180)
/// to "chest", head above chest, arms/legs hang from chest/hips.
pub fn template_bones() -> Vec<Bone> {
    let b = |name: &str, parent: &str, length: f64, angle: f64, width: f64, color: &str| Bone {
        name: name.into(), parent: parent.into(), length, angle_deg: angle,
        width, color: color.into(), image: String::new(), keys: Vec::new(),
    };
    vec![
        b("pelvis", "", 0.02, 180.0, 0.26, "33415E"),
        b("hips", "pelvis", 0.55, 0.0, 0.27, "3A5A8C"),
        b("chest", "hips", 0.55, 0.0, 0.29, "2E7CC4"),
        b("head", "chest", 0.42, 0.0, 0.30, "F4C29A"),
        b("arm_l", "chest", 0.52, 148.0, 0.15, "2E7CC4"),
        b("forearm_l", "arm_l", 0.46, 10.0, 0.12, "F4C29A"),
        b("arm_r", "chest", 0.52, -148.0, 0.15, "2568A8"),
        b("forearm_r", "arm_r", 0.46, -10.0, 0.12, "E8B088"),
        b("leg_l", "pelvis", 0.72, 180.0 + 8.0, 0.19, "42557A"),
        b("shin_l", "leg_l", 0.70, -6.0, 0.15, "42557A"),
        b("leg_r", "pelvis", 0.72, 180.0 - 8.0, 0.19, "2A3550"),
        b("shin_r", "leg_r", 0.70, 6.0, 0.15, "2A3550"),
    ]
}

/// Pure pose interpolation: caller keys, smoothstep between,
/// edge hold outside. No keys = rest angle.
pub fn bone_angle_at(bone: &Bone, at_ms: u64) -> f64 {
    if bone.keys.is_empty() {
        return bone.angle_deg;
    }
    let mut keys = bone.keys.clone();
    keys.sort_by_key(|k| k.at_ms);
    if at_ms <= keys[0].at_ms {
        return keys[0].angle_deg;
    }
    for w in keys.windows(2) {
        if at_ms >= w[0].at_ms && at_ms <= w[1].at_ms {
            let span = (w[1].at_ms - w[0].at_ms).max(1) as f64;
            let f = ease_in_out((at_ms - w[0].at_ms) as f64 / span);
            return w[0].angle_deg + (w[1].angle_deg - w[0].angle_deg) * f;
        }
    }
    keys.last().unwrap().angle_deg
}

/// Pure forward kinematics: returns (start, end) per bone in
/// character units, origin at root start, y down. Angles are
/// relative to parent direction; 0 = parent direction, and the
/// root direction is its own angle measured from straight down.
pub fn forward_kinematics(
    bones: &[Bone],
    angles: &HashMap<String, f64>,
) -> Result<Vec<((f64, f64), (f64, f64))>> {
    let index: HashMap<&str, usize> = bones.iter().enumerate()
        .map(|(i, b)| (b.name.as_str(), i)).collect();
    let mut out: Vec<Option<((f64, f64), (f64, f64), f64)>> = vec![None; bones.len()];
    fn solve(
        i: usize,
        bones: &[Bone],
        index: &HashMap<&str, usize>,
        angles: &HashMap<String, f64>,
        out: &mut Vec<Option<((f64, f64), (f64, f64), f64)>>,
        depth: usize,
    ) -> Result<((f64, f64), (f64, f64), f64)> {
        if let Some(v) = out[i] {
            return Ok(v);
        }
        if depth > 64 {
            return Err(inp(format!("anim-studio bone cycle at {:?}", bones[i].name)));
        }
        let bone = &bones[i];
        let rel = angles.get(&bone.name).copied().unwrap_or(bone.angle_deg);
        let (start, dir) = if bone.parent.trim().is_empty() {
            ((0.0, 0.0), rel)
        } else {
            let pi = index.get(bone.parent.as_str()).copied().ok_or_else(|| {
                inp(format!("anim-studio bone {:?} parent {:?} not found", bone.name, bone.parent))
            })?;
            let (_, parent_end, parent_dir) = solve(pi, bones, index, angles, out, depth + 1)?;
            (parent_end, parent_dir + rel)
        };
        let rad = dir.to_radians();
        // 0 deg = straight down (+y), + clockwise => x = sin, y = cos.
        let end = (start.0 + bone.length * rad.sin(), start.1 + bone.length * rad.cos());
        let v = (start, end, dir);
        out[i] = Some(v);
        Ok(v)
    }
    let mut result = Vec::with_capacity(bones.len());
    for i in 0..bones.len() {
        let (s, e, _) = solve(i, bones, &index, angles, &mut out, 0)?;
        result.push((s, e));
    }
    Ok(result)
}

/// Mouth shape for a cue: explicit shape wins; else first
/// letter of caller text maps to a viseme class (labelled
/// approximation, never transcription).
pub fn cue_shape(cue: &MouthCue) -> String {
    let s = cue.shape.trim().to_ascii_uppercase();
    if matches!(s.as_str(), "A" | "E" | "I" | "O" | "U" | "M" | "F" | "L" | "REST") {
        return if s == "REST" { "rest".into() } else { s };
    }
    let first = cue.text.trim().chars().next().unwrap_or(' ');
    match first.to_ascii_lowercase() {
        'a' => "A", 'e' => "E", 'i' | 'y' => "I", 'o' => "O",
        'u' | 'w' => "U", 'm' | 'b' | 'p' => "M",
        'f' | 'v' => "F", 'l' => "L",
        '\u{627}' | '\u{622}' => "A", '\u{648}' => "O", '\u{6cc}' => "I",
        '\u{645}' | '\u{628}' | '\u{67e}' => "M", '\u{641}' => "F", '\u{644}' => "L",
        _ => "E",
    }.into()
}

/// Pure walk-cycle pose offsets (degrees) at phase 0..1.
/// Returns (leg_l, shin_l, leg_r, shin_r, arm_l, arm_r, bob).
pub fn walk_pose(phase: f64, stride: f64) -> (f64, f64, f64, f64, f64, f64, f64) {
    let p = phase.fract();
    let swing = (p * std::f64::consts::TAU).sin();
    let swing_r = ((p + 0.5) * std::f64::consts::TAU).sin();
    let amp = 26.0 * stride.clamp(0.2, 2.0);
    // Knees bend most while the leg swings forward.
    let knee = |s: f64| (-s).max(0.0) * 38.0 * stride.clamp(0.2, 2.0);
    let bob = -((p * 2.0 * std::f64::consts::TAU).cos() * 0.5 + 0.5) * 0.07;
    (
        swing * amp,
        knee(swing),
        swing_r * amp,
        knee(swing_r),
        swing_r * amp * 0.7,
        swing * amp * 0.7,
        bob,
    )
}

fn hex_color(s: &str, fallback: [u8; 3]) -> [u8; 3] {
    frameio::parse_hex_color(s).unwrap_or(fallback)
}

fn draw_mouth(cv: &mut Canvas, cx: f32, cy: f32, r: f32, shape: &str, ink: [u8; 3]) {
    let dark = [90, 32, 40];
    match shape {
        "A" => { // wide open
            cv.disc(cx, cy, r * 0.42, dark, 1.0);
            cv.rect(cx - r * 0.30, cy - r * 0.42, cx + r * 0.30, cy - r * 0.18, [255, 255, 255], 1.0);
        }
        "O" | "U" => {
            let rr = if shape == "O" { r * 0.30 } else { r * 0.20 };
            cv.disc(cx, cy, rr, dark, 1.0);
            cv.ring(cx, cy, rr, r * 0.07, ink, 0.8);
        }
        "E" | "I" => { // wide, teeth
            let wdt = if shape == "E" { 0.52 } else { 0.62 };
            cv.rounded_rect(cx - r * wdt, cy - r * 0.16, cx + r * wdt, cy + r * 0.16,
                r * 0.14, [255, 255, 255], 1.0);
            cv.line(cx - r * wdt, cy, cx + r * wdt, cy, r * 0.05, ink, 0.9);
        }
        "F" => { // teeth on lip
            cv.rounded_rect(cx - r * 0.42, cy - r * 0.20, cx + r * 0.42, cy + r * 0.04,
                r * 0.08, [255, 255, 255], 1.0);
            cv.line(cx - r * 0.46, cy + r * 0.10, cx + r * 0.46, cy + r * 0.10, r * 0.10, ink, 1.0);
        }
        "L" => { // tongue up
            cv.disc(cx, cy + r * 0.08, r * 0.34, dark, 1.0);
            cv.disc(cx, cy - r * 0.05, r * 0.20, [240, 120, 140], 1.0);
        }
        "M" => { // lips closed
            cv.line(cx - r * 0.42, cy, cx + r * 0.42, cy, r * 0.09, ink, 1.0);
        }
        _ => { // rest: gentle smile
            cv.line(cx - r * 0.34, cy - r * 0.05, cx, cy + r * 0.10, r * 0.07, ink, 1.0);
            cv.line(cx, cy + r * 0.10, cx + r * 0.34, cy - r * 0.05, r * 0.07, ink, 1.0);
        }
    }
}

pub fn run_anim_studio(req: &AnimStudioRequest) -> Result<AnimStudioResult> {
    let action = req.action.as_str();
    if !matches!(action, "rig" | "lip-sync" | "walk" | "full") {
        return Err(inp(format!(
            "unknown anim-studio action {action:?} (rig|lip-sync|walk|full)"
        )));
    }
    if req.output.trim().is_empty() {
        return Err(inp("anim-studio needs output"));
    }
    let style_name = if req.style.is_empty() { "studio" } else { &req.style };
    let pal = palette(style_name)?;
    let output = PathBuf::from(&req.output);

    let template_rig = req.bones.is_empty();
    let bones = if template_rig { template_bones() } else { req.bones.clone() };
    if bones.len() > 128 {
        return Err(inp("anim-studio bones cap 128"));
    }
    let mut names = std::collections::HashSet::new();
    for bone in &bones {
        if bone.name.trim().is_empty() || !names.insert(bone.name.clone()) {
            return Err(inp(format!("anim-studio bone name {:?} empty or duplicated", bone.name)));
        }
        if !(0.01..=10.0).contains(&bone.length) || !bone.angle_deg.is_finite() {
            return Err(inp(format!("anim-studio bone {:?} length/angle out of range", bone.name)));
        }
        if bone.keys.len() > 500 {
            return Err(inp("anim-studio pose keys cap 500 per bone"));
        }
    }
    // Validate hierarchy once (cycle / missing parent).
    forward_kinematics(&bones, &HashMap::new())?;

    if action == "lip-sync" && req.cues.is_empty() {
        return Err(inp(
            "anim-studio lip-sync needs caller cues[] timings (nothing is transcribed)",
        ));
    }
    if req.cues.len() > 5000 {
        return Err(inp("anim-studio cues cap 5000"));
    }
    let mut cues = req.cues.clone();
    cues.sort_by_key(|c| c.start_ms);
    for c in &cues {
        if c.end_ms <= c.start_ms {
            return Err(inp("anim-studio cue needs end_ms > start_ms"));
        }
    }
    let walk_speed = if req.walk_speed == 0.0 { 1.0 } else { req.walk_speed };
    if !(0.1..=4.0).contains(&walk_speed) {
        return Err(inp("anim-studio walk_speed outside 0.1..=4"));
    }
    let stride = if req.stride == 0.0 { 0.9 } else { req.stride };
    if !(0.1..=2.5).contains(&stride) {
        return Err(inp("anim-studio stride outside 0.1..=2.5"));
    }

    let (w, h, fps) = {
        let (w, h, _, fps) = check_canvas(
            if req.width == 0 { 1280 } else { req.width },
            if req.height == 0 { 720 } else { req.height },
            4000,
            if req.fps == 0 { 30 } else { req.fps },
        )?;
        (w, h, fps)
    };
    let cues_ms = cues.iter().map(|c| c.end_ms).max().unwrap_or(0);
    let default_ms = match action {
        "lip-sync" => cues_ms.max(3000),
        "walk" => 6000,
        "rig" => 6000,
        _ => cues_ms.max(8000),
    };
    let want_ms = if req.duration_ms > 0 { req.duration_ms } else { default_ms };
    let (_, _, duration_ms, _) = check_canvas(w, h, want_ms.clamp(500, 300_000), fps)?;
    let frames = ((duration_ms as f64 * fps as f64) / 1000.0).round().max(1.0) as u32;

    let mut bg_img: Option<Vec<u8>> = None;
    if let Some(bg) = req.background.as_deref().filter(|s| !s.trim().is_empty()) {
        let p = PathBuf::from(bg);
        if !p.is_file() {
            return Err(inp(format!("background {} not found", p.display())));
        }
        check_input_output(&p, &output)?;
        bg_img = Some(frameio::decode_rgba_image(&p, w, h)?);
    }
    // Caller bone sprites, decoded square and drawn along bone.
    let mut sprites: HashMap<String, Vec<u8>> = HashMap::new();
    for bone in &bones {
        if !bone.image.trim().is_empty() {
            let p = PathBuf::from(&bone.image);
            if !p.is_file() {
                return Err(inp(format!("bone sprite {} not found", p.display())));
            }
            check_input_output(&p, &output)?;
            sprites.insert(bone.name.clone(), frameio::decode_rgba_image(&p, 256, 256)?);
        }
    }
    let audio_path = req.audio_path.as_deref()
        .filter(|s| !s.trim().is_empty()).map(Path::new);
    if let Some(p) = audio_path {
        if !p.is_file() {
            return Err(inp(format!("audio {} not found", p.display())));
        }
        check_input_output(p, &output)?;
    }

    let shapes_used: Vec<String> = {
        let mut v: Vec<String> = cues.iter().map(cue_shape).collect();
        v.sort();
        v.dedup();
        v
    };
    let cycle_ms = 1100.0 / walk_speed;
    let walk_cycles = if matches!(action, "walk" | "full") {
        duration_ms as f64 / cycle_ms
    } else {
        0.0
    };
    let mut notes = vec![
        "bones, pose keys and mouth cues are caller data; nothing detected or transcribed".into(),
    ];
    if template_rig {
        notes.push("built-in humanoid template rig used (no caller bones supplied)".into());
    }
    if cues.iter().any(|c| c.shape.trim().is_empty()) {
        notes.push("mouth shape derived from caller text first letter (viseme approximation)".into());
    }

    let action_owned = action.to_string();
    let title = req.title.clone();
    let render = |frame: u32| -> Vec<u8> {
        let at_ms = frame as u64 * 1000 / fps.max(1) as u64;
        let mut cv = Canvas::new(w, h, [pal.bg[0], pal.bg[1], pal.bg[2], 255]);
        if let Some(bg) = &bg_img {
            cv.blit_rgba(bg, w, h, 0.0, 0.0, w as f32, h as f32, "cover", 1.0, 0.0, 0.0, 1.0);
        } else {
            // Studio backdrop: soft vertical gradient + floor.
            for y in 0..h {
                let f = y as f32 / h.max(1) as f32;
                cv.rect(0.0, y as f32, w as f32, y as f32 + 1.0, pal.panel, 0.35 * (1.0 - f));
            }
            cv.rect(0.0, h as f32 * 0.84, w as f32, h as f32, pal.ground, 1.0);
            cv.line(0.0, h as f32 * 0.84, w as f32, h as f32 * 0.84, 3.0, pal.a, 0.8);
        }

        // Pose angles: caller keys, then walk cycle overrides
        // the named limb bones when walking.
        let mut angles: HashMap<String, f64> = bones.iter()
            .map(|b| (b.name.clone(), bone_angle_at(b, at_ms)))
            .collect();
        let walking = matches!(action_owned.as_str(), "walk" | "full");
        let phase = (at_ms as f64 / cycle_ms).fract();
        let (ll, sl, lr, sr, al, ar, bob) = walk_pose(phase, stride);
        if walking {
            // Template leg rest angles point down via parent
            // chain; walk offsets are relative swings.
            let set = |angles: &mut HashMap<String, f64>, name: &str, delta: f64| {
                if let Some(v) = angles.get_mut(name) {
                    *v += delta;
                }
            };
            set(&mut angles, "leg_l", ll);
            set(&mut angles, "shin_l", sl);
            set(&mut angles, "leg_r", lr);
            set(&mut angles, "shin_r", sr);
            set(&mut angles, "arm_l", al);
            set(&mut angles, "arm_r", ar);
        }
        let joints = forward_kinematics(&bones, &angles)
            .unwrap_or_else(|_| vec![((0.0, 0.0), (0.0, 0.0)); bones.len()]);

        // Character placement: scale so ~3.4 units tall fits,
        // feet near floor line, gentle travel when walking.
        let unit = h as f32 * 0.255;
        let travel = if walking {
            ((at_ms as f64 / duration_ms.max(1) as f64) - 0.5) as f32 * w as f32 * 0.36
        } else {
            0.0
        };
        let origin_x = w as f32 / 2.0 + travel;
        // Root start is hips; legs reach ~1.42 units below it.
        let origin_y = h as f32 * 0.84 - 1.48 * unit + (bob as f32) * unit;
        let to_px = |p: (f64, f64)| -> (f32, f32) {
            (origin_x + p.0 as f32 * unit, origin_y + p.1 as f32 * unit)
        };

        // Ground shadow + scrolling ground marks when walking.
        cv.ellipse_ring(origin_x, h as f32 * 0.865, unit * 0.55, unit * 0.10,
            unit * 0.10, [0, 0, 0], 0.35);
        if walking {
            let scroll = (at_ms as f32 / 1000.0) * walk_speed as f32 * unit * 1.4;
            for i in 0..14 {
                let x = ((i as f32 * w as f32 / 7.0 - scroll) % (w as f32 * 1.15)
                    + w as f32 * 1.15) % (w as f32 * 1.15) - w as f32 * 0.07;
                cv.line(x, h as f32 * 0.905, x + unit * 0.35, h as f32 * 0.905,
                    4.0, pal.ink, 0.35);
            }
        }

        // Bones back-to-front: legs/arms far side first by name.
        let order = |name: &str| match name {
            n if n.ends_with("_r") => 0,
            n if n.ends_with("_l") => 2,
            _ => 1,
        };
        let mut draw_idx: Vec<usize> = (0..bones.len()).collect();
        draw_idx.sort_by_key(|&i| order(&bones[i].name));
        let fallback_colors = [pal.a, pal.b, [120, 220, 140], [255, 120, 160]];
        let mut head_center: Option<(f32, f32, f32)> = None;
        for &i in &draw_idx {
            let bone = &bones[i];
            let (s, e) = joints[i];
            let (sx, sy) = to_px(s);
            let (ex, ey) = to_px(e);
            let width_units = if bone.width > 0.0 { bone.width } else { 0.16 };
            let thick = (width_units as f32 * unit).max(3.0);
            let color = hex_color(&bone.color, fallback_colors[i % fallback_colors.len()]);
            if let Some(sprite) = sprites.get(&bone.name) {
                let size = (bone.length as f32 * unit).max(thick * 2.0);
                cv.blit_rgba(sprite, 256, 256,
                    (sx + ex) / 2.0 - size / 2.0, (sy + ey) / 2.0 - size / 2.0,
                    (sx + ex) / 2.0 + size / 2.0, (sy + ey) / 2.0 + size / 2.0,
                    "contain", 1.0, 0.0, 0.0, 1.0);
            } else if bone.name == "head" {
                let r = (bone.length as f32 * unit * 0.62).max(14.0);
                let cx = (sx + ex) / 2.0;
                let cy = (sy + ey) / 2.0;
                cv.disc(cx, cy, r, pal.skin, 1.0);
                // Hair cap: dark disc high, skin disc lower
                // leaves only the top crescent.
                cv.disc(cx, cy - r * 0.34, r * 0.86, [70, 48, 36], 1.0);
                cv.disc(cx, cy + r * 0.10, r * 0.88, pal.skin, 1.0);
                cv.ring(cx, cy, r, 3.0, color, 0.55);
                head_center = Some((cx, cy, r));
            } else {
                cv.line(sx, sy, ex, ey, thick, color, 1.0);
                cv.disc(sx, sy, thick * 0.52, color, 1.0);
                cv.disc(ex, ey, thick * 0.46, color, 1.0);
            }
            // Joint dots (rig view) in rig action.
            if action_owned == "rig" {
                cv.disc(sx, sy, 5.0, [255, 255, 255], 0.95);
                cv.disc(ex, ey, 4.0, pal.a, 0.95);
            }
        }
        // Face: eyes + mouth (lip-sync shape or rest).
        if let Some((cx, cy, r)) = head_center {
            let blink = (at_ms % 3400) > 3250;
            for dx in [-0.34f32, 0.34] {
                if blink {
                    cv.line(cx + dx * r - r * 0.12, cy - r * 0.08,
                        cx + dx * r + r * 0.12, cy - r * 0.08, r * 0.06, pal.ink, 1.0);
                } else {
                    cv.disc(cx + dx * r, cy - r * 0.08, r * 0.09, [30, 30, 40], 1.0);
                }
            }
            let shape = cues.iter()
                .find(|c| at_ms >= c.start_ms && at_ms < c.end_ms)
                .map(cue_shape)
                .unwrap_or_else(|| "rest".into());
            draw_mouth(&mut cv, cx, cy + r * 0.38, r, &shape, [120, 60, 60]);
            // Active cue caption.
            if let Some(cue) = cues.iter().find(|c| at_ms >= c.start_ms && at_ms < c.end_ms) {
                if !cue.text.trim().is_empty() {
                    cv.rounded_rect(w as f32 * 0.18, h as f32 * 0.885,
                        w as f32 * 0.82, h as f32 * 0.965, 14.0, pal.panel, 0.92);
                    cv.text(&cue.text, w as f32 / 2.0, h as f32 * 0.925,
                        (h as f32 * 0.042).clamp(18.0, 48.0), pal.ink);
                }
            }
        }

        if at_ms < 2600 && !title.trim().is_empty() {
            cv.rounded_rect(w as f32 * 0.24, h as f32 * 0.025,
                w as f32 * 0.76, h as f32 * 0.105, 14.0, pal.panel, 0.90);
            cv.text(&title, w as f32 / 2.0, h as f32 * 0.065,
                (h as f32 * 0.045).clamp(20.0, 56.0), pal.ink);
        }
        cv.px
    };

    encode_rgba(&output, w, h, fps, frames, false, "qtrle", audio_path, render)?;
    let info = probe_media(&output)?;
    Ok(AnimStudioResult {
        action: action.into(),
        output: output.display().to_string(),
        width: info.width,
        height: info.height,
        duration_ms: info.duration_ms,
        frames,
        bones: bones.len() as u32,
        cues: cues.len() as u32,
        shapes_used,
        walk_cycles,
        template_rig,
        style: style_name.into(),
        verified: info.width == w && info.height == h
            && (info.duration_ms as i64 - duration_ms as i64).abs() <= 700,
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fk_and_pose_math() {
        let bones = template_bones();
        let joints = forward_kinematics(&bones, &HashMap::new()).unwrap();
        let head = joints.iter().zip(&bones).find(|(_, b)| b.name == "head").unwrap().0;
        // Head end is above hips origin (negative y).
        assert!(head.1.1 < -1.2, "head end y {}", head.1.1);
        let leg = joints.iter().zip(&bones).find(|(_, b)| b.name == "shin_l").unwrap().0;
        assert!(leg.1.1 > 1.2, "foot y {}", leg.1.1);
        // Cycle refused.
        let cyclic = vec![
            Bone { name: "a".into(), parent: "b".into(), length: 1.0, ..Default::default() },
            Bone { name: "b".into(), parent: "a".into(), length: 1.0, ..Default::default() },
        ];
        assert!(forward_kinematics(&cyclic, &HashMap::new()).is_err());
        // Pose keys interpolate.
        let bone = Bone {
            name: "x".into(), length: 1.0, angle_deg: 0.0,
            keys: vec![
                PoseKey { at_ms: 0, angle_deg: 0.0 },
                PoseKey { at_ms: 1000, angle_deg: 90.0 },
            ],
            ..Default::default()
        };
        assert!((bone_angle_at(&bone, 500) - 45.0).abs() < 1.0);
        assert_eq!(bone_angle_at(&bone, 5000), 90.0);
    }

    #[test]
    fn walk_and_mouth_shapes() {
        let (ll, _, lr, ..) = walk_pose(0.25, 0.9);
        assert!(ll > 15.0 && lr < -15.0, "legs oppose: {ll} {lr}");
        assert_eq!(cue_shape(&MouthCue { text: "Hello".into(), ..Default::default() }), "E");
        assert_eq!(cue_shape(&MouthCue { text: "\u{645}\u{627}\u{62f}\u{631}".into(), ..Default::default() }), "M");
        assert_eq!(cue_shape(&MouthCue { shape: "o".into(), ..Default::default() }), "O");
        let no_cues = run_anim_studio(&AnimStudioRequest {
            action: "lip-sync".into(), output: "x.mp4".into(), ..Default::default()
        });
        assert!(format!("{:?}", no_cues.unwrap_err()).contains("caller cues"));
    }
}
