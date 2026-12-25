//! Filter-graph model (wave 17): parse FFmpeg-style filter graph
//! syntax into a typed graph, validate labels/arity against a
//! registry, render it back to FFmpeg syntax for the labelled
//! engine fallback, and execute the native subset directly on
//! decoded frames / PCM audio.
//!
//! Example graphs that execute natively:
//! `scale=320:240,fps=30,eq=saturation=1.2`
//! `[0:v]trim=start=1:end=4,setpts=PTS-STARTPTS[v];[v][1:v]overlay=10:10[out]`
//! `[0:v][1:v]xfade=transition=fade:duration=1:offset=3[out]`
//! `volume=-6dB,atempo=1.5,aresample=48000`
//! `[0:a][1:a]amix=inputs=2[aout]`
//!
//! Wave 20: the registry is 64/64 native equivalents (loudnorm
//! and vidstabdetect were the last two engine-only rows).
//! Approximations are labelled per filter in the registry notes;
//! unknown filters refuse with a clear label instead of silently
//! approximating.

use crate::image::{self, Image};
use crate::native_audio::{self, BiquadKind};
use crate::native_frames::{self, Frame, InterpolateMode, VideoClip};
use crate::native_media::err;
use crate::wav::{self, Wav};
use crate::{EResult, Execution};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FilterArg {
    pub key: Option<String>,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FilterNode {
    pub name: String,
    pub args: Vec<FilterArg>,
}

impl FilterNode {
    pub fn get(&self, key: &str) -> Option<&str> {
        self.args
            .iter()
            .find(|a| a.key.as_deref() == Some(key))
            .map(|a| a.value.as_str())
    }
    pub fn positional(&self, index: usize) -> Option<&str> {
        self.args
            .iter()
            .filter(|a| a.key.is_none())
            .nth(index)
            .map(|a| a.value.as_str())
    }
    pub fn arg_or(&self, key: &str, positional: usize) -> Option<&str> {
        self.get(key).or_else(|| self.positional(positional))
    }
    fn f64_arg(&self, key: &str, positional: usize, default: f64) -> EResult<f64> {
        match self.arg_or(key, positional) {
            Some(v) => parse_number(v)
                .ok_or_else(|| err(format!("filter {}: bad number '{v}'", self.name))),
            None => Ok(default),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FilterChain {
    pub inputs: Vec<String>,
    pub nodes: Vec<FilterNode>,
    pub outputs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FilterGraph {
    pub chains: Vec<FilterChain>,
}

fn parse_number(s: &str) -> Option<f64> {
    let s = s.trim();
    if let Some(rest) = s.strip_suffix("dB") {
        return rest.parse().ok();
    }
    match s {
        "PI" => Some(std::f64::consts::PI),
        _ => s.parse().ok(),
    }
}

/// Split on `sep` respecting single quotes and backslash escapes.
fn split_top_level(s: &str, sep: char) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut in_quote = false;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                current.push(c);
                if let Some(next) = chars.next() {
                    current.push(next);
                }
            }
            '\'' => {
                in_quote = !in_quote;
                current.push(c);
            }
            c if c == sep && !in_quote => {
                parts.push(current.clone());
                current.clear();
            }
            c => current.push(c),
        }
    }
    parts.push(current);
    parts
}

fn unquote(s: &str) -> String {
    let s = s.trim();
    let inner = if s.len() >= 2 && s.starts_with('\'') && s.ends_with('\'') {
        &s[1..s.len() - 1]
    } else {
        s
    };
    // Resolve backslash escapes used by filter syntax.
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(next) = chars.next() {
                out.push(next);
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn parse_node(text: &str) -> EResult<FilterNode> {
    let text = text.trim();
    if text.is_empty() {
        return Err(err("filter graph: empty filter in chain"));
    }
    let (name, arg_text) = match text.split_once('=') {
        Some((n, a)) => (n.trim().to_ascii_lowercase(), Some(a)),
        None => (text.to_ascii_lowercase(), None),
    };
    if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(err(format!("filter graph: bad filter name '{name}'")));
    }
    let mut args = Vec::new();
    if let Some(arg_text) = arg_text {
        for part in split_top_level(arg_text, ':') {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            // key=value, but values may contain '=' when quoted;
            // only treat as key when the left side is a bare word
            // and this is not an expression like setpts=2*PTS.
            match part.split_once('=') {
                Some((k, v))
                    if k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                        && !k.is_empty()
                        && v.chars().next().map(|c| c.is_ascii_alphabetic() || c == '\'' || c == '/' || c == '.' || c.is_ascii_digit() || c == '-').unwrap_or(false)
                        && name != "setpts"
                        && name != "asetpts" =>
                {
                    args.push(FilterArg { key: Some(k.to_string()), value: unquote(v) });
                }
                _ => args.push(FilterArg { key: None, value: unquote(part) }),
            }
        }
    }
    Ok(FilterNode { name, args })
}

/// Parse a filter graph: chains separated by `;`, filters by `,`,
/// labels in `[brackets]` at chain starts/ends.
pub fn parse_filter_graph(text: &str) -> EResult<FilterGraph> {
    let mut chains = Vec::new();
    for chain_text in split_top_level(text, ';') {
        let chain_text = chain_text.trim();
        if chain_text.is_empty() {
            continue;
        }
        // Leading labels.
        let mut rest = chain_text;
        let mut inputs = Vec::new();
        while rest.starts_with('[') {
            let close = rest
                .find(']')
                .ok_or_else(|| err("filter graph: unclosed input label"))?;
            inputs.push(rest[1..close].to_string());
            rest = rest[close + 1..].trim_start();
        }
        // Trailing labels (after the last filter).
        let mut outputs = Vec::new();
        let mut body = rest;
        if body.ends_with(']') {
            // Find where trailing label group starts: scan from
            // the end collecting [...] groups.
            let mut end = body.len();
            let mut labels = Vec::new();
            while end > 0 && body[..end].ends_with(']') {
                let open = body[..end]
                    .rfind('[')
                    .ok_or_else(|| err("filter graph: unclosed output label"))?;
                labels.push(body[open + 1..end - 1].to_string());
                end = open;
            }
            labels.reverse();
            outputs = labels;
            body = body[..end].trim_end();
        }
        if body.is_empty() {
            return Err(err("filter graph: chain without filters"));
        }
        let nodes = split_top_level(body, ',')
            .iter()
            .map(|n| parse_node(n))
            .collect::<EResult<Vec<_>>>()?;
        chains.push(FilterChain { inputs, nodes, outputs });
    }
    if chains.is_empty() {
        return Err(err("filter graph: empty graph"));
    }
    Ok(FilterGraph { chains })
}

fn escape_value(value: &str) -> String {
    if value.chars().any(|c| matches!(c, ':' | ',' | ';' | '[' | ']' | '\'' | ' ')) {
        format!("'{}'", value.replace('\\', "\\\\").replace('\'', "\\'"))
    } else {
        value.to_string()
    }
}

impl FilterGraph {
    /// Render back to FFmpeg filter-graph syntax (for the
    /// labelled engine fallback path).
    pub fn to_ffmpeg_string(&self) -> String {
        self.chains
            .iter()
            .map(|chain| {
                let mut s = String::new();
                for label in &chain.inputs {
                    s.push_str(&format!("[{label}]"));
                }
                let nodes: Vec<String> = chain
                    .nodes
                    .iter()
                    .map(|node| {
                        if node.args.is_empty() {
                            node.name.clone()
                        } else {
                            let args: Vec<String> = node
                                .args
                                .iter()
                                .map(|a| match &a.key {
                                    Some(k) => format!("{k}={}", escape_value(&a.value)),
                                    None => escape_value(&a.value),
                                })
                                .collect();
                            format!("{}={}", node.name, args.join(":"))
                        }
                    })
                    .collect();
                s.push_str(&nodes.join(","));
                for label in &chain.outputs {
                    s.push_str(&format!("[{label}]"));
                }
                s
            })
            .collect::<Vec<_>>()
            .join(";")
    }

    /// Validate against the registry and label flow. `external`
    /// labels are the graph inputs the caller will supply
    /// (stream specifiers like `0:v` are always external).
    pub fn validate(&self, external: &[&str]) -> EResult<Vec<GraphNodeReport>> {
        let registry = filter_registry();
        let mut defined: Vec<String> = external.iter().map(|s| s.to_string()).collect();
        let mut reports = Vec::new();
        for chain in &self.chains {
            for label in &chain.inputs {
                let is_stream = label
                    .split(':')
                    .next()
                    .map(|head| head.chars().all(|c| c.is_ascii_digit()) && !head.is_empty())
                    .unwrap_or(false);
                if !is_stream && !defined.contains(label) {
                    return Err(err(format!(
                        "filter graph: input label [{label}] is not defined by an earlier chain or supplied externally"
                    )));
                }
            }
            for node in &chain.nodes {
                let spec = registry.iter().find(|s| s.name == node.name);
                match spec {
                    Some(spec) => reports.push(GraphNodeReport {
                        filter: node.name.clone(),
                        execution: if spec.native {
                            Execution::NativeRust
                        } else {
                            Execution::EngineDriven { engine: "ffmpeg".into() }
                        },
                        notes: spec.notes.clone(),
                    }),
                    None => {
                        return Err(err(format!(
                            "filter graph: unknown filter '{}' (not in the native registry; \
                             route the whole graph to ffmpeg if it is a real FFmpeg filter)",
                            node.name
                        )))
                    }
                }
            }
            for label in &chain.outputs {
                if defined.contains(label) && !external.contains(&label.as_str()) {
                    return Err(err(format!(
                        "filter graph: output label [{label}] defined twice"
                    )));
                }
                defined.push(label.clone());
            }
        }
        Ok(reports)
    }

    /// True when every node has a native implementation.
    pub fn all_native(&self) -> bool {
        let registry = filter_registry();
        self.chains.iter().flat_map(|c| c.nodes.iter()).all(|node| {
            registry.iter().find(|s| s.name == node.name).map(|s| s.native).unwrap_or(false)
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GraphNodeReport {
    pub filter: String,
    pub execution: Execution,
    pub notes: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FilterSpec {
    pub name: String,
    /// "video" | "audio"
    pub media: String,
    pub native: bool,
    pub notes: String,
}

/// Registry of most-used FFmpeg filters and their native status.
pub fn filter_registry() -> Vec<FilterSpec> {
    let v = |name: &str, native: bool, notes: &str| FilterSpec {
        name: name.into(),
        media: "video".into(),
        native,
        notes: notes.into(),
    };
    let a = |name: &str, native: bool, notes: &str| FilterSpec {
        name: name.into(),
        media: "audio".into(),
        native,
        notes: notes.into(),
    };
    vec![
        v("scale", true, "bilinear resize; iw/ih expressions supported"),
        v("crop", true, "rectangle crop with expressions"),
        v("pad", true, "canvas pad with colour"),
        v("hflip", true, ""), v("vflip", true, ""),
        v("transpose", true, "90-degree steps"),
        v("rotate", true, "multiples of 90 degrees natively; arbitrary angle routes to ffmpeg"),
        v("format", true, "rgb24/gray pixel-format conversion"),
        v("fps", true, "nearest-frame drop/duplicate"),
        v("trim", true, "frame-accurate on decoded frames"),
        v("setpts", true, "factor*PTS, PTS/factor, PTS-STARTPTS"),
        v("eq", true, "brightness/contrast/saturation"),
        v("hue", true, "YIQ hue rotation"),
        v("negate", true, "invert"),
        v("boxblur", true, "separable box blur"),
        v("gblur", true, "box-blur approximation of gaussian"),
        v("unsharp", true, "blur-subtract sharpen approximation"),
        v("fade", true, "fade to/from black"),
        v("drawbox", true, "rectangle"),
        v("drawtext", true, "native bitmap font; styled text routes to ffmpeg/libfreetype"),
        v("subtitles", true, "plain SRT/WebVTT burn-in with native font; styled ASS routes to libass"),
        v("vignette", true, "radial darkening approximation"),
        v("overlay", true, "constant-alpha composite"),
        v("xfade", true, "cross-dissolve transition"),
        v("hstack", true, ""), v("vstack", true, ""),
        v("concat", true, "decoded-clip concat (matching size/fps)"),
        v("split", true, "duplicate stream"),
        v("blend", true, "cross-dissolve two clips"),
        v("minterpolate", true, "native blend/motion-compensated interpolation (own algorithm)"),
        v("reverse", true, ""),
        v("thumbnail", true, "sharpest frame in window"),
        v("null", true, "passthrough"),
        v("deshake", true, "wave18 native equivalent: integer-translation trajectory smoothing + crop; rotation stays engine work"),
        v("vidstabdetect", true, "wave20 native equivalent: block-matching translation trajectory + smoothed correction transforms (result=path writes them); rotation/rolling-shutter stays engine work"),
        v("nlmeans", true, "wave18 native equivalent: patch non-local means, bounded 512x512"),
        v("hqdn3d", true, "wave18 native equivalent: edge-preserving spatial + temporal denoise"),
        v("chromakey", true, "wave18 native: RGB-distance alpha mask, composite over colour/background"),
        v("curves", true, "wave18 native: presets + master/r/g/b points, linear interpolation (FFmpeg spline differs slightly)"),
        v("lut3d", true, "wave18 native: .cube parse + trilinear apply (FFmpeg default tetrahedral)"),
        v("zscale", true, "wave18 native subset: scale + Reinhard tonemap; zimg primaries/matrix conversion stays engine work"),
        a("volume", true, "linear or dB gain"),
        a("afade", true, ""),
        a("atempo", true, "WSOLA time-stretch"),
        a("aresample", true, "linear resample; mastering quality routes to ffmpeg"),
        a("amix", true, "fixed-gain mix"),
        a("acrossfade", true, "equal-power crossfade"),
        a("aecho", true, "feedback delay"),
        a("equalizer", true, "RBJ peaking biquad"),
        a("lowpass", true, "RBJ biquad"),
        a("highpass", true, "RBJ biquad"),
        a("bass", true, "low shelf"),
        a("treble", true, "high shelf"),
        a("pan", true, "mono mixdown / stereo balance subset"),
        a("areverse", true, ""),
        a("atrim", true, ""),
        a("asetpts", true, "timestamp rebase (no sample change)"),
        a("sidechaincompress", true, "envelope-follower ducking equivalent"),
        a("silenceremove", true, "leading/trailing silence trim"),
        a("anull", true, "passthrough"),
        a("loudnorm", true, "wave20 native equivalent: BS.1770-style gated measure + peak-safe linear/dynamic gain (I/TP/LRA/linear); ffmpeg loudnorm remains the reference meter"),
        a("dynaudnorm", true, "wave18 native equivalent: smoothed frame-RMS dynamic normalisation (not LUFS)"),
        a("afftdn", true, "wave18 native equivalent: own-FFT spectral gating"),
        a("rubberband", true, "wave18 native subset: WSOLA tempo + semitone pitch shift; below Rubber Band quality on polyphony"),
    ]
}

// ---------------------------------------------------------- expressions

/// Tiny arithmetic evaluator for scale/crop expressions:
/// numbers, iw/ih/in_w/in_h, + - * / and parentheses.
pub fn eval_expr(expr: &str, iw: f64, ih: f64) -> EResult<f64> {
    let expr = expr
        .replace("in_w", "iw")
        .replace("in_h", "ih")
        .replace("iw", &iw.to_string())
        .replace("ih", &ih.to_string());
    let chars: Vec<char> = expr.chars().collect();
    let mut pos = 0usize;
    fn parse_expr(chars: &[char], pos: &mut usize) -> EResult<f64> {
        let mut value = parse_term(chars, pos)?;
        loop {
            skip_ws(chars, pos);
            match chars.get(*pos) {
                Some('+') => {
                    *pos += 1;
                    value += parse_term(chars, pos)?;
                }
                Some('-') => {
                    *pos += 1;
                    value -= parse_term(chars, pos)?;
                }
                _ => break,
            }
        }
        Ok(value)
    }
    fn parse_term(chars: &[char], pos: &mut usize) -> EResult<f64> {
        let mut value = parse_factor(chars, pos)?;
        loop {
            skip_ws(chars, pos);
            match chars.get(*pos) {
                Some('*') => {
                    *pos += 1;
                    value *= parse_factor(chars, pos)?;
                }
                Some('/') => {
                    *pos += 1;
                    let d = parse_factor(chars, pos)?;
                    if d == 0.0 {
                        return Err(err("filter expression: division by zero"));
                    }
                    value /= d;
                }
                _ => break,
            }
        }
        Ok(value)
    }
    fn parse_factor(chars: &[char], pos: &mut usize) -> EResult<f64> {
        skip_ws(chars, pos);
        match chars.get(*pos) {
            Some('(') => {
                *pos += 1;
                let v = parse_expr(chars, pos)?;
                skip_ws(chars, pos);
                if chars.get(*pos) != Some(&')') {
                    return Err(err("filter expression: missing )"));
                }
                *pos += 1;
                Ok(v)
            }
            Some('-') => {
                *pos += 1;
                Ok(-parse_factor(chars, pos)?)
            }
            Some(_) => {
                let start = *pos;
                while *pos < chars.len()
                    && (chars[*pos].is_ascii_digit() || chars[*pos] == '.')
                {
                    *pos += 1;
                }
                let text: String = chars[start..*pos].iter().collect();
                text.parse::<f64>()
                    .map_err(|_| err(format!("filter expression: bad number '{text}'")))
            }
            None => Err(err("filter expression: unexpected end")),
        }
    }
    fn skip_ws(chars: &[char], pos: &mut usize) {
        while *pos < chars.len() && chars[*pos] == ' ' {
            *pos += 1;
        }
    }
    let value = parse_expr(&chars, &mut pos)?;
    skip_ws(&chars, &mut pos);
    if pos != chars.len() {
        return Err(err(format!("filter expression: trailing characters in '{expr}'")));
    }
    Ok(value)
}

fn parse_color(s: &str) -> [u8; 3] {
    match s.to_ascii_lowercase().as_str() {
        "black" => [0, 0, 0],
        "white" => [255, 255, 255],
        "red" => [255, 0, 0],
        "green" => [0, 255, 0],
        "blue" => [0, 0, 255],
        "yellow" => [255, 255, 0],
        "gray" | "grey" => [128, 128, 128],
        other => {
            if let Some(hex) = other.strip_prefix("0x") {
                if hex.len() >= 6 {
                    let v = u32::from_str_radix(&hex[..6], 16).unwrap_or(0);
                    return [(v >> 16) as u8, (v >> 8) as u8, v as u8];
                }
            }
            [0, 0, 0]
        }
    }
}

// ------------------------------------------------------- video execution

fn apply_video_node(clip: VideoClip, node: &FilterNode) -> EResult<VideoClip> {
    let (iw, ih) = (clip.width as f64, clip.height as f64);
    match node.name.as_str() {
        "null" => Ok(clip),
        "scale" => {
            let w_expr = node.arg_or("w", 0).unwrap_or("-2");
            let h_expr = node.arg_or("h", 1).unwrap_or("-2");
            let mut w = eval_expr(w_expr, iw, ih)?;
            let mut h = eval_expr(h_expr, iw, ih)?;
            if w < 0.0 && h < 0.0 {
                return Err(err("scale needs at least one positive dimension"));
            }
            if w < 0.0 {
                w = iw * h / ih;
                if w_expr == "-2" {
                    w = (w / 2.0).round() * 2.0;
                }
            }
            if h < 0.0 {
                h = ih * w / iw;
                if h_expr == "-2" {
                    h = (h / 2.0).round() * 2.0;
                }
            }
            native_frames::scale_clip(&clip, (w.round() as u32).max(1), (h.round() as u32).max(1))
        }
        "crop" => {
            let w = eval_expr(node.arg_or("w", 0).unwrap_or("iw"), iw, ih)? as u32;
            let h = eval_expr(node.arg_or("h", 1).unwrap_or("ih"), iw, ih)? as u32;
            let x = node
                .arg_or("x", 2)
                .map(|e| eval_expr(e, iw, ih))
                .transpose()?
                .unwrap_or(((iw - w as f64) / 2.0).max(0.0)) as u32;
            let y = node
                .arg_or("y", 3)
                .map(|e| eval_expr(e, iw, ih))
                .transpose()?
                .unwrap_or(((ih - h as f64) / 2.0).max(0.0)) as u32;
            native_frames::map_frames(&clip, &|img| image::crop(img, x, y, w, h))
        }
        "pad" => {
            let w = eval_expr(node.arg_or("w", 0).unwrap_or("iw"), iw, ih)? as u32;
            let h = eval_expr(node.arg_or("h", 1).unwrap_or("ih"), iw, ih)? as u32;
            let x = node.arg_or("x", 2).map(|e| eval_expr(e, iw, ih)).transpose()?.unwrap_or(0.0) as u32;
            let y = node.arg_or("y", 3).map(|e| eval_expr(e, iw, ih)).transpose()?.unwrap_or(0.0) as u32;
            let color = parse_color(node.arg_or("color", 4).unwrap_or("black"));
            native_frames::map_frames(&clip, &|img| native_frames::pad(img, w, h, x, y, color))
        }
        "hflip" => native_frames::map_frames(&clip, &|img| Ok(image::flip_horizontal(img))),
        "vflip" => native_frames::map_frames(&clip, &|img| Ok(image::flip_vertical(img))),
        "transpose" => {
            let dir = node.arg_or("dir", 0).unwrap_or("1");
            native_frames::map_frames(&clip, &|img| {
                Ok(match dir {
                    "0" | "2" => image::rotate90(&image::rotate90(&image::rotate90(img))),
                    _ => image::rotate90(img),
                })
            })
        }
        "rotate" => {
            let angle = node.arg_or("angle", 0).unwrap_or("0");
            let radians = if angle.contains("PI") {
                eval_expr(&angle.replace("PI", &std::f64::consts::PI.to_string()), iw, ih)?
            } else {
                angle.parse::<f64>().map_err(|_| err("rotate: bad angle"))?
            };
            let quarter = (radians / (std::f64::consts::PI / 2.0)).round();
            if (radians - quarter * std::f64::consts::PI / 2.0).abs() > 0.01 {
                return Err(err(
                    "rotate: arbitrary angles route to ffmpeg; native supports 90-degree steps",
                ));
            }
            let steps = ((quarter as i32) % 4 + 4) % 4;
            native_frames::map_frames(&clip, &|img| {
                let mut out = img.clone();
                for _ in 0..steps {
                    out = image::rotate90(&out);
                }
                Ok(out)
            })
        }
        "format" => {
            let fmt = node.arg_or("pix_fmts", 0).unwrap_or("rgb24");
            match fmt {
                "rgb24" | "bgr24" | "yuv420p" => Ok(clip),
                "gray" | "gray8" => {
                    native_frames::map_frames(&clip, &|img| Ok(image::grayscale(img)))
                }
                other => Err(err(format!(
                    "format={other} routes to ffmpeg; native formats: rgb24, gray"
                ))),
            }
        }
        "fps" => {
            let fps = node.f64_arg("fps", 0, clip.fps)?;
            native_frames::fps_convert(&clip, fps)
        }
        "trim" => {
            let start = node.f64_arg("start", 0, 0.0)?;
            let end = node.f64_arg("end", 1, clip.duration_s())?;
            native_frames::trim_clip(&clip, start, end)
        }
        "setpts" => {
            let expr = node.positional(0).unwrap_or("PTS-STARTPTS");
            if expr.contains("STARTPTS") {
                let base = clip.frames.first().map(|f| f.pts_s).unwrap_or(0.0);
                let frames = clip
                    .frames
                    .iter()
                    .map(|f| Frame { image: f.image.clone(), pts_s: f.pts_s - base })
                    .collect();
                VideoClip::new(clip.fps, frames)
            } else if let Some(factor) = expr.strip_suffix("*PTS") {
                let factor: f64 = factor.parse().map_err(|_| err("setpts: bad factor"))?;
                native_frames::retime_clip(&clip, factor)
            } else if let Some(divisor) = expr.strip_prefix("PTS/") {
                let divisor: f64 = divisor.parse().map_err(|_| err("setpts: bad divisor"))?;
                if divisor == 0.0 {
                    return Err(err("setpts: division by zero"));
                }
                native_frames::retime_clip(&clip, 1.0 / divisor)
            } else {
                Err(err(format!(
                    "setpts expression '{expr}' routes to ffmpeg; native: N*PTS, PTS/N, PTS-STARTPTS"
                )))
            }
        }
        "eq" => {
            let brightness = node.f64_arg("brightness", 0, 0.0)?;
            let contrast = node.f64_arg("contrast", 1, 1.0)?;
            let saturation = node.f64_arg("saturation", 2, 1.0)?;
            native_frames::map_frames(&clip, &|img| {
                Ok(native_frames::saturation(
                    &image::adjust(img, brightness, contrast),
                    saturation,
                ))
            })
        }
        "hue" => {
            let degrees = node.f64_arg("h", 0, 0.0)?;
            let saturation = node.f64_arg("s", 1, 1.0)?;
            native_frames::map_frames(&clip, &|img| {
                Ok(native_frames::saturation(
                    &native_frames::hue_rotate(img, degrees),
                    saturation,
                ))
            })
        }
        "negate" => native_frames::map_frames(&clip, &|img| Ok(native_frames::invert(img))),
        "boxblur" | "gblur" => {
            let radius = node
                .arg_or("lr", 0)
                .or_else(|| node.get("sigma"))
                .map(|v| v.parse::<f64>().unwrap_or(2.0))
                .unwrap_or(2.0)
                .round()
                .clamp(0.0, 32.0) as u32;
            native_frames::map_frames(&clip, &|img| Ok(native_frames::box_blur(img, radius)))
        }
        "unsharp" => {
            let amount = node.f64_arg("la", 2, 1.0)?;
            native_frames::map_frames(&clip, &|img| Ok(native_frames::sharpen(img, amount)))
        }
        "fade" => {
            let kind = node.arg_or("t", 0).unwrap_or("in");
            let start = node.f64_arg("st", 1, 0.0)?;
            let duration = node.f64_arg("d", 2, 1.0)?.max(0.01);
            let fps = clip.fps;
            let frames = clip
                .frames
                .iter()
                .map(|frame| {
                    let t = frame.pts_s;
                    let factor = match kind {
                        "out" => {
                            if t < start {
                                1.0
                            } else {
                                (1.0 - (t - start) / duration).clamp(0.0, 1.0)
                            }
                        }
                        _ => {
                            if t < start {
                                0.0
                            } else {
                                ((t - start) / duration).clamp(0.0, 1.0)
                            }
                        }
                    };
                    Frame { image: native_frames::fade_factor(&frame.image, factor), pts_s: t }
                })
                .collect();
            VideoClip::new(fps, frames)
        }
        "drawbox" => {
            let x = eval_expr(node.arg_or("x", 0).unwrap_or("0"), iw, ih)? as u32;
            let y = eval_expr(node.arg_or("y", 1).unwrap_or("0"), iw, ih)? as u32;
            let w = eval_expr(node.arg_or("w", 2).unwrap_or("iw"), iw, ih)? as u32;
            let h = eval_expr(node.arg_or("h", 3).unwrap_or("ih"), iw, ih)? as u32;
            let color = parse_color(node.arg_or("color", 4).unwrap_or("black"));
            let thickness = node
                .arg_or("t", 5)
                .map(|v| if v == "fill" { 0 } else { v.parse().unwrap_or(1) })
                .unwrap_or(1);
            native_frames::map_frames(&clip, &|img| {
                Ok(native_frames::draw_box(img, x, y, w, h, color, thickness))
            })
        }
        "drawtext" => {
            let text = node.get("text").unwrap_or("").to_string();
            let fontsize = node.f64_arg("fontsize", 1, 24.0)?;
            let scale = ((fontsize / 7.0).round() as u32).max(1);
            let x = node.get("x").map(|e| eval_expr(e, iw, ih)).transpose()?.unwrap_or(10.0) as u32;
            let y = node.get("y").map(|e| eval_expr(e, iw, ih)).transpose()?.unwrap_or(10.0) as u32;
            let color = parse_color(node.get("fontcolor").unwrap_or("white"));
            native_frames::map_frames(&clip, &|img| {
                Ok(native_frames::draw_text(img, &text, x, y, scale, color))
            })
        }
        "subtitles" => {
            let path = node
                .arg_or("filename", 0)
                .ok_or_else(|| err("subtitles filter needs a filename"))?;
            let text = std::fs::read_to_string(path)
                .map_err(|e| err(format!("subtitles: cannot read {path}: {e}")))?;
            let cues = if path.to_ascii_lowercase().ends_with(".vtt") {
                crate::subtitles::parse_vtt(&text)?
            } else {
                crate::subtitles::parse_srt(&text)?
            };
            native_frames::burn_subtitles(&clip, &cues)
        }
        "vignette" => {
            let strength = node.f64_arg("angle", 0, 0.5)?.clamp(0.0, 1.0);
            native_frames::map_frames(&clip, &|img| Ok(native_frames::vignette(img, strength)))
        }
        "minterpolate" => {
            let fps = node.f64_arg("fps", 0, clip.fps * 2.0)?;
            let mode = match node.get("mi_mode").unwrap_or("mci") {
                "blend" => InterpolateMode::Blend,
                "dup" => InterpolateMode::Duplicate,
                _ => InterpolateMode::Motion,
            };
            native_frames::interpolate_clip(&clip, fps, mode)
        }
        "reverse" => native_frames::reverse_clip(&clip),
        "thumbnail" => {
            let (image, _) = native_frames::best_thumbnail(&clip, 0.0, clip.duration_s())?;
            VideoClip::new(clip.fps, vec![Frame { image, pts_s: 0.0 }])
        }
        "curves" => {
            let parse_points = |text: &str| -> EResult<Vec<(f64, f64)>> {
                text.split_whitespace()
                    .map(|pair| {
                        let mut it = pair.split('/');
                        let x: f64 = it.next().and_then(|v| v.parse().ok()).ok_or_else(|| err("curves: bad point"))?;
                        let y: f64 = it.next().and_then(|v| v.parse().ok()).ok_or_else(|| err("curves: bad point"))?;
                        Ok((x, y))
                    })
                    .collect()
            };
            let master = match node.get("preset") {
                Some(name) => native_frames::curves_preset(name)
                    .ok_or_else(|| err(format!("curves: unknown preset '{name}'")))?,
                None => match node.get("m").or_else(|| node.get("master")) {
                    Some(text) => parse_points(text)?,
                    None => vec![(0.0, 0.0), (1.0, 1.0)],
                },
            };
            let chan = |key: &str| -> EResult<Option<Vec<(f64, f64)>>> {
                node.get(key).map(parse_points).transpose()
            };
            let (r, g, b) = (chan("r")?, chan("g")?, chan("b")?);
            native_frames::map_frames(&clip, &|img| {
                native_frames::curves(img, &master, r.as_deref(), g.as_deref(), b.as_deref())
            })
        }
        "chromakey" => {
            let key = parse_color(node.arg_or("color", 0).unwrap_or("green"));
            let similarity = node.f64_arg("similarity", 1, 0.1)?;
            let blend = node.f64_arg("blend", 2, 0.1)?;
            let bg = parse_color(node.get("background").unwrap_or("black"));
            native_frames::map_frames(&clip, &|img| {
                native_frames::chromakey_over(img, None, bg, key, similarity, blend)
            })
        }
        "lut3d" => {
            let path = node
                .arg_or("file", 0)
                .ok_or_else(|| err("lut3d needs file=<path.cube>"))?;
            let text = std::fs::read_to_string(path)
                .map_err(|e| err(format!("lut3d: cannot read {path}: {e}")))?;
            let lut = native_frames::parse_cube_lut(&text)?;
            native_frames::map_frames(&clip, &|img| Ok(native_frames::apply_lut3d(img, &lut)))
        }
        "hqdn3d" => {
            let strength = (node.f64_arg("luma_spatial", 0, 4.0)? / 8.0).clamp(0.0, 1.0);
            native_frames::hqdn3d_clip(&clip, strength)
        }
        "nlmeans" => {
            let strength = node.f64_arg("s", 0, 1.0)?;
            native_frames::map_frames(&clip, &|img| native_frames::nlmeans(img, strength, 2))
        }
        "deshake" => {
            let margin = node.f64_arg("margin", 0, 8.0)? as u32;
            native_frames::deshake_clip(&clip, margin, 8)
        }
        "vidstabdetect" => {
            // Detect half of two-pass stabilisation: frames pass
            // through unchanged (as in FFmpeg), transforms are the
            // product. result=path writes them; shakiness/accuracy
            // map onto search radius / smoothing window.
            let shakiness = node.f64_arg("shakiness", 1, 5.0)?.clamp(1.0, 10.0);
            let search = (4.0 + shakiness * 2.0) as i32;
            let report = crate::wave20::vidstab_detect(&clip, search, 5)?;
            if let Some(result) = node.get("result").or_else(|| node.positional(0)) {
                crate::wave20::write_transforms(&report, std::path::Path::new(result))?;
            }
            Ok(clip)
        }
        "zscale" => {
            let w = eval_expr(node.arg_or("w", 0).unwrap_or("iw"), iw, ih)? as u32;
            let h = eval_expr(node.arg_or("h", 1).unwrap_or("ih"), iw, ih)? as u32;
            let exposure = node.f64_arg("exposure", 2, 1.0)?;
            native_frames::zscale_tonemap_clip(&clip, w.max(1), h.max(1), exposure)
        }
        other => Err(err(format!(
            "filter '{other}' has no native execution; route this graph to ffmpeg (labelled engine-driven)"
        ))),
    }
}

fn is_binary_video(name: &str) -> bool {
    matches!(name, "overlay" | "xfade" | "hstack" | "vstack" | "concat" | "blend")
}

fn apply_binary_video(a: VideoClip, b: VideoClip, node: &FilterNode) -> EResult<VideoClip> {
    match node.name.as_str() {
        "overlay" => {
            let x = node.arg_or("x", 0).map(|e| eval_expr(e, a.width as f64, a.height as f64)).transpose()?.unwrap_or(0.0) as i32;
            let y = node.arg_or("y", 1).map(|e| eval_expr(e, a.width as f64, a.height as f64)).transpose()?.unwrap_or(0.0) as i32;
            native_frames::overlay_clips(&a, &b, x, y, 1.0)
        }
        "xfade" => {
            let duration = node.f64_arg("duration", 1, 1.0)?;
            // offset is honoured by trimming a to offset+duration
            // first when it is shorter than a's full length.
            let a = match node.get("offset") {
                Some(offset) => {
                    let offset: f64 = offset.parse().map_err(|_| err("xfade: bad offset"))?;
                    if offset + duration < a.duration_s() {
                        native_frames::trim_clip(&a, 0.0, offset + duration)?
                    } else {
                        a
                    }
                }
                None => a,
            };
            native_frames::xfade_clips(&a, &b, duration)
        }
        "hstack" => native_frames::hstack(&a, &b),
        "vstack" => native_frames::vstack(&a, &b),
        "concat" => native_frames::concat_clips(&[a, b]),
        "blend" => {
            let n = a.frames.len().min(b.frames.len());
            let frames = (0..n)
                .map(|i| {
                    Ok(Frame {
                        image: native_frames::blend_images(
                            &a.frames[i].image,
                            &b.frames[i].image,
                            0.5,
                        )?,
                        pts_s: a.frames[i].pts_s,
                    })
                })
                .collect::<EResult<Vec<_>>>()?;
            VideoClip::new(a.fps, frames)
        }
        other => Err(err(format!("filter '{other}' is not a two-input video filter"))),
    }
}

/// Execute a video filter graph natively. Inputs are addressed
/// by label (`0:v`, `in`, ...); outputs are returned by label
/// (unlabelled final chain -> `out`).
pub fn execute_video_graph(
    graph: &FilterGraph,
    inputs: HashMap<String, VideoClip>,
) -> EResult<HashMap<String, VideoClip>> {
    let mut streams = inputs;
    for chain in &graph.chains {
        // Resolve chain inputs.
        let mut resolved: Vec<VideoClip> = Vec::new();
        if chain.inputs.is_empty() {
            let clip = streams
                .get("in")
                .or_else(|| streams.get("0:v"))
                .or_else(|| streams.values().next())
                .cloned()
                .ok_or_else(|| err("filter graph: no input clip supplied"))?;
            resolved.push(clip);
        } else {
            for label in &chain.inputs {
                let clip = streams
                    .get(label)
                    .cloned()
                    .ok_or_else(|| err(format!("filter graph: input [{label}] not supplied")))?;
                resolved.push(clip);
            }
        }
        // split duplicates its single input to every output.
        if chain.nodes.len() == 1 && chain.nodes[0].name == "split" {
            for label in &chain.outputs {
                streams.insert(label.clone(), resolved[0].clone());
            }
            continue;
        }
        let mut current: Option<VideoClip> = None;
        let mut node_iter = chain.nodes.iter().peekable();
        if let Some(first) = node_iter.peek() {
            if is_binary_video(&first.name) {
                if resolved.len() < 2 {
                    return Err(err(format!(
                        "filter {} needs two inputs, chain supplies {}",
                        first.name,
                        resolved.len()
                    )));
                }
                let node = node_iter.next().unwrap();
                current = Some(apply_binary_video(
                    resolved[0].clone(),
                    resolved[1].clone(),
                    node,
                )?);
            }
        }
        let mut clip = current.unwrap_or_else(|| resolved[0].clone());
        for node in node_iter {
            clip = apply_video_node(clip, node)?;
        }
        if chain.outputs.is_empty() {
            streams.insert("out".into(), clip);
        } else {
            for label in &chain.outputs {
                streams.insert(label.clone(), clip.clone());
            }
        }
    }
    Ok(streams)
}

/// Convenience: apply one chain string to one clip.
pub fn apply_video_chain(clip: VideoClip, chain_text: &str) -> EResult<VideoClip> {
    let graph = parse_filter_graph(chain_text)?;
    let mut inputs = HashMap::new();
    inputs.insert("in".to_string(), clip);
    let mut out = execute_video_graph(&graph, inputs)?;
    out.remove("out")
        .ok_or_else(|| err("filter chain produced no output"))
}

// ------------------------------------------------------- audio execution

fn apply_audio_node(wav: Wav, node: &FilterNode) -> EResult<Wav> {
    match node.name.as_str() {
        "anull" | "asetpts" => Ok(wav),
        "volume" => {
            let raw = node.arg_or("volume", 0).unwrap_or("1");
            if let Some(db) = raw.strip_suffix("dB") {
                let db: f64 = db.parse().map_err(|_| err("volume: bad dB value"))?;
                Ok(wav::gain_db(&wav, db).0)
            } else {
                let factor: f64 = raw.parse().map_err(|_| err("volume: bad value"))?;
                if factor <= 0.0 {
                    return Err(err("volume factor must be positive"));
                }
                Ok(wav::gain_db(&wav, 20.0 * factor.log10()).0)
            }
        }
        "afade" => {
            let kind = node.arg_or("t", 0).unwrap_or("in");
            let start = node.f64_arg("st", 1, 0.0)?;
            let duration = node.f64_arg("d", 2, 1.0)?;
            let _ = start;
            match kind {
                "out" => wav::fade(&wav, 0.0, duration),
                _ => wav::fade(&wav, duration, 0.0),
            }
        }
        "atempo" => {
            let factor = node.f64_arg("tempo", 0, 1.0)?;
            native_audio::atempo_wsola(&wav, factor)
        }
        "aresample" => {
            let rate = node.f64_arg("sample_rate", 0, wav.sample_rate as f64)? as u32;
            wav::resample_linear(&wav, rate)
        }
        "aecho" => {
            // aecho=in_gain:out_gain:delays_ms:decays
            let delay = node.positional(2).and_then(|v| v.split('|').next()).and_then(|v| v.parse().ok()).unwrap_or(500.0);
            let decay = node.positional(3).and_then(|v| v.split('|').next()).and_then(|v| v.parse().ok()).unwrap_or(0.5);
            native_audio::echo(&wav, delay, decay, 0.5)
        }
        "equalizer" => {
            let freq = node.f64_arg("f", 0, 1000.0)?;
            let gain = node.f64_arg("g", 3, 0.0)?;
            native_audio::biquad(&wav, BiquadKind::Peaking, freq, 1.0, gain)
        }
        "lowpass" => {
            let freq = node.f64_arg("f", 0, 3000.0)?;
            native_audio::biquad(&wav, BiquadKind::LowPass, freq, 0.707, 0.0)
        }
        "highpass" => {
            let freq = node.f64_arg("f", 0, 200.0)?;
            native_audio::biquad(&wav, BiquadKind::HighPass, freq, 0.707, 0.0)
        }
        "bass" => {
            let gain = node.f64_arg("g", 0, 0.0)?;
            native_audio::biquad(&wav, BiquadKind::LowShelf, 100.0, 0.707, gain)
        }
        "treble" => {
            let gain = node.f64_arg("g", 0, 0.0)?;
            native_audio::biquad(&wav, BiquadKind::HighShelf, 8000.0, 0.707, gain)
        }
        "pan" => {
            let spec = node.positional(0).unwrap_or("");
            if spec.starts_with("mono") {
                Ok(wav::to_mono(&wav))
            } else if let Ok(pan) = spec.parse::<f64>() {
                native_audio::pan_stereo(&wav, pan)
            } else {
                Err(err("pan: native subset is pan=mono or pan=<balance -1..1>; complex pan law routes to ffmpeg"))
            }
        }
        "areverse" => Ok(native_audio::reverse(&wav)),
        "atrim" => {
            let start = node.f64_arg("start", 0, 0.0)?;
            let end = node.f64_arg("end", 1, wav.duration_s())?;
            wav::trim(&wav, start, end)
        }
        "silenceremove" => {
            let threshold = node
                .get("start_threshold")
                .and_then(|v| v.trim_end_matches("dB").parse::<f64>().ok())
                .unwrap_or(-50.0);
            native_audio::trim_silence(&wav, threshold)
        }
        "dynaudnorm" => {
            let frame_ms = node.f64_arg("f", 0, 500.0)?;
            let max_gain = node.f64_arg("m", 2, 12.0)?;
            native_audio::dynaudnorm(&wav, frame_ms, -18.0, max_gain)
        }
        "afftdn" => {
            let floor = node.f64_arg("nf", 0, -25.0)?;
            let reduction = node.f64_arg("nr", 1, 12.0)?;
            native_audio::afftdn(&wav, floor, reduction)
        }
        "rubberband" => {
            let tempo = node.f64_arg("tempo", 0, 1.0)?;
            let pitch = node.f64_arg("pitch", 1, 1.0)?;
            let semitones = if pitch > 0.0 { 12.0 * pitch.log2() } else { 0.0 };
            native_audio::rubberband(&wav, tempo, semitones)
        }
        "loudnorm" => {
            // Wave20 native equivalent. measured_* (second-pass
            // FFmpeg style) is honoured when supplied: gain is then
            // derived from the caller's measurement, capped by TP.
            let target = node.f64_arg("I", 0, -24.0)?;
            let ceiling = node.f64_arg("TP", 1, -2.0)?;
            let lra = node.f64_arg("LRA", 2, 7.0)?;
            let linear = node.get("linear").map(|v| v != "false" && v != "0").unwrap_or(true);
            if let Some(measured_i) = node.get("measured_I").and_then(|v| v.parse::<f64>().ok()) {
                let measured_tp = node
                    .get("measured_TP")
                    .and_then(|v| v.parse::<f64>().ok())
                    .unwrap_or(ceiling);
                let gain = (target - measured_i).min(ceiling - measured_tp);
                Ok(wav::gain_db(&wav, gain).0)
            } else {
                Ok(crate::wave20::loudnorm_native(&wav, target, ceiling, lra, linear)?.0)
            }
        }
        other => Err(err(format!(
            "audio filter '{other}' has no native execution; route this graph to ffmpeg"
        ))),
    }
}

fn is_binary_audio(name: &str) -> bool {
    matches!(name, "amix" | "acrossfade" | "sidechaincompress")
}

fn apply_binary_audio(a: Wav, b: Wav, node: &FilterNode) -> EResult<Wav> {
    match node.name.as_str() {
        "amix" => Ok(native_audio::mix(&[(&a, 0.0), (&b, 0.0)])?.0),
        "acrossfade" => {
            let duration = node.f64_arg("d", 0, 1.0)?;
            native_audio::acrossfade(&a, &b, duration)
        }
        "sidechaincompress" => {
            // FFmpeg order: [main][sidechain] -> ducked main.
            let threshold = node.f64_arg("threshold", 0, 0.125)?;
            let ratio = node.f64_arg("ratio", 1, 8.0)?;
            let attack = node.f64_arg("attack", 2, 20.0)?;
            let release = node.f64_arg("release", 3, 300.0)?;
            let (mixed, _) = native_audio::duck_native(&b, &a, 0.0, threshold, ratio, attack, release)?;
            // Remove the sidechain (voice) to return ducked main only.
            let mut samples = mixed.samples.clone();
            for (i, s) in samples.iter_mut().enumerate() {
                *s = (*s - b.samples.get(i).copied().unwrap_or(0.0)).clamp(-1.0, 1.0);
            }
            Ok(Wav { sample_rate: mixed.sample_rate, channels: mixed.channels, samples })
        }
        other => Err(err(format!("filter '{other}' is not a two-input audio filter"))),
    }
}

/// Execute an audio filter graph natively (labels as video).
pub fn execute_audio_graph(
    graph: &FilterGraph,
    inputs: HashMap<String, Wav>,
) -> EResult<HashMap<String, Wav>> {
    let mut streams = inputs;
    for chain in &graph.chains {
        let mut resolved: Vec<Wav> = Vec::new();
        if chain.inputs.is_empty() {
            let wav = streams
                .get("in")
                .or_else(|| streams.get("0:a"))
                .or_else(|| streams.values().next())
                .cloned()
                .ok_or_else(|| err("audio filter graph: no input supplied"))?;
            resolved.push(wav);
        } else {
            for label in &chain.inputs {
                resolved.push(
                    streams
                        .get(label)
                        .cloned()
                        .ok_or_else(|| err(format!("audio filter graph: input [{label}] not supplied")))?,
                );
            }
        }
        if chain.nodes.len() == 1 && chain.nodes[0].name == "asplit" {
            for label in &chain.outputs {
                streams.insert(label.clone(), resolved[0].clone());
            }
            continue;
        }
        let mut node_iter = chain.nodes.iter().peekable();
        let mut current: Option<Wav> = None;
        if let Some(first) = node_iter.peek() {
            if is_binary_audio(&first.name) {
                if resolved.len() < 2 {
                    return Err(err(format!("filter {} needs two inputs", first.name)));
                }
                let node = node_iter.next().unwrap();
                current = Some(apply_binary_audio(resolved[0].clone(), resolved[1].clone(), node)?);
            }
        }
        let mut wav = current.unwrap_or_else(|| resolved[0].clone());
        for node in node_iter {
            wav = apply_audio_node(wav, node)?;
        }
        if chain.outputs.is_empty() {
            streams.insert("out".into(), wav);
        } else {
            for label in &chain.outputs {
                streams.insert(label.clone(), wav.clone());
            }
        }
    }
    Ok(streams)
}

pub fn apply_audio_chain(wav: Wav, chain_text: &str) -> EResult<Wav> {
    let graph = parse_filter_graph(chain_text)?;
    let mut inputs = HashMap::new();
    inputs.insert("in".to_string(), wav);
    let mut out = execute_audio_graph(&graph, inputs)?;
    out.remove("out").ok_or_else(|| err("audio filter chain produced no output"))
}

/// Unused-import guard for Image in type positions above.
#[allow(dead_code)]
fn _image_marker(_: &Image) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(w: u32, h: u32, n: usize, color: [u8; 3]) -> VideoClip {
        VideoClip::new(
            10.0,
            (0..n)
                .map(|i| Frame {
                    image: Image::new(w, h, color).unwrap(),
                    pts_s: i as f64 / 10.0,
                })
                .collect(),
        )
        .unwrap()
    }

    #[test]
    fn parse_validate_render_roundtrip() {
        let graph =
            parse_filter_graph("[0:v]scale=320:-2,fps=30[v];[v][1:v]overlay=10:10[out]")
                .unwrap();
        assert_eq!(graph.chains.len(), 2);
        assert_eq!(graph.chains[0].inputs, vec!["0:v"]);
        assert_eq!(graph.chains[0].outputs, vec!["v"]);
        assert_eq!(graph.chains[1].nodes[0].name, "overlay");
        let rendered = graph.to_ffmpeg_string();
        assert!(rendered.contains("scale=320:-2"), "{rendered}");
        assert!(graph.all_native());
        let reports = graph.validate(&["1:v"]).unwrap();
        assert!(reports.iter().all(|r| r.execution.is_native()));
        assert!(parse_filter_graph("[nope]scale=10:10[out]").unwrap().validate(&[]).is_err());
        assert!(parse_filter_graph("nosuchfilter=1").unwrap().validate(&[]).is_err());
        let loud = parse_filter_graph("loudnorm=I=-16").unwrap();
        assert!(loud.all_native(), "wave20: loudnorm native equivalent");
    }

    #[test]
    fn execute_video_and_audio_chains() {
        let out = apply_video_chain(
            clip(64, 48, 10, [200, 100, 50]),
            "scale=32:-2,eq=saturation=0,fps=20",
        )
        .unwrap();
        assert_eq!((out.width, out.height), (32, 24));
        assert_eq!(out.frames.len(), 20);
        // Gray: channels equal after saturation=0.
        let p = out.frames[0].image.pixels[0];
        assert_eq!(p[0], p[1]);
        let graph = parse_filter_graph("[0:v][1:v]xfade=duration=0.2[out]").unwrap();
        let mut inputs = HashMap::new();
        inputs.insert("0:v".to_string(), clip(32, 24, 10, [255, 0, 0]));
        inputs.insert("1:v".to_string(), clip(32, 24, 10, [0, 0, 255]));
        let out = execute_video_graph(&graph, inputs).unwrap();
        assert_eq!(out["out"].frames.len(), 18);
        let tone = wav::synthesize_tone(440.0, 1.0, 44100, "sine", 0.5).unwrap();
        let quiet = apply_audio_chain(tone.clone(), "volume=-6dB,aresample=22050").unwrap();
        assert_eq!(quiet.sample_rate, 22050);
        assert!(native_audio::rms_dbfs(&quiet) < native_audio::rms_dbfs(&tone) - 4.0);
        let tone_rms = native_audio::rms_dbfs(&tone);
        let normed = apply_audio_chain(tone, "loudnorm=I=-16:TP=-1.5").unwrap();
        // 0.5-amplitude tone is louder than -16 LUFS: native
        // loudnorm must pull it down, not refuse (wave20).
        assert!(native_audio::rms_dbfs(&normed) < tone_rms - 2.0,
            "{} vs {tone_rms}", native_audio::rms_dbfs(&normed));
        assert_eq!(eval_expr("iw/2+10", 100.0, 50.0).unwrap(), 60.0);
    }
}

#[cfg(test)]
mod wave18_tests {
    use super::*;

    fn clip(w: u32, h: u32, n: usize, color: [u8; 3]) -> VideoClip {
        VideoClip::new(
            10.0,
            (0..n)
                .map(|i| Frame { image: Image::new(w, h, color).unwrap(), pts_s: i as f64 / 10.0 })
                .collect(),
        )
        .unwrap()
    }

    #[test]
    fn wave18_registry_native_split() {
        let reg = filter_registry();
        let native = reg.iter().filter(|f| f.native).count();
        // Wave 17: 52 native / 12 engine. Wave 18 converts 10
        // (62/64); wave 20 converts the last two (vidstabdetect +
        // loudnorm native equivalents) -> 64/64, none engine-only.
        assert_eq!(reg.len(), 64);
        assert_eq!(native, 64);
        let engine: Vec<&str> = reg.iter().filter(|f| !f.native).map(|f| f.name.as_str()).collect();
        assert!(engine.is_empty(), "{engine:?}");
        for name in ["curves", "chromakey", "lut3d", "hqdn3d", "nlmeans", "deshake", "zscale"] {
            assert!(parse_filter_graph(&format!("{name}=x")).unwrap().all_native(), "{name}");
        }
    }

    #[test]
    fn wave18_video_filters_execute() {
        // curves preset darkens mid-grey; points form works too.
        let out = apply_video_chain(clip(16, 16, 2, [128, 128, 128]), "curves=preset=darker").unwrap();
        assert!(out.frames[0].image.pixels[0][0] < 110);
        let out = apply_video_chain(clip(16, 16, 1, [128, 64, 32]), "curves=m='0/0 0.5/0.75 1/1'").unwrap();
        assert!(out.frames[0].image.pixels[0][0] > 160);
        // chromakey: green keyed to black background, red kept.
        let mut img = Image::new(16, 16, [0, 255, 0]).unwrap();
        img.pixels[0] = [255, 0, 0];
        let keyed = VideoClip::new(10.0, vec![Frame { image: img, pts_s: 0.0 }]).unwrap();
        let out = apply_video_chain(keyed, "chromakey=green:0.2:0.1").unwrap();
        assert_eq!(out.frames[0].image.pixels[1], [0, 0, 0]);
        assert_eq!(out.frames[0].image.pixels[0][0], 255);
        // hqdn3d reduces flat-area noise variance.
        let mut noisy = Image::new(32, 32, [128, 128, 128]).unwrap();
        for (i, p) in noisy.pixels.iter_mut().enumerate() {
            let d = ((i * 37) % 41) as i32 - 20;
            *p = [(128 + d) as u8, (128 - d) as u8, 128];
        }
        let noisy_clip = VideoClip::new(10.0, vec![
            Frame { image: noisy.clone(), pts_s: 0.0 },
            Frame { image: noisy, pts_s: 0.1 },
        ]).unwrap();
        let var = |img: &Image| {
            let mean = img.pixels.iter().map(|p| p[0] as f64).sum::<f64>() / img.pixels.len() as f64;
            img.pixels.iter().map(|p| (p[0] as f64 - mean).powi(2)).sum::<f64>() / img.pixels.len() as f64
        };
        let denoised = apply_video_chain(noisy_clip.clone(), "hqdn3d=8").unwrap();
        assert!(var(&denoised.frames[1].image) < var(&noisy_clip.frames[1].image));
        let nl = apply_video_chain(noisy_clip, "nlmeans=s=2").unwrap();
        assert!(var(&nl.frames[0].image) < 400.0);
        // zscale tonemap + resize.
        let out = apply_video_chain(clip(32, 24, 1, [200, 200, 200]), "zscale=16:12").unwrap();
        assert_eq!((out.width, out.height), (16, 12));
        // deshake crops margin and keeps frame count.
        let out = apply_video_chain(clip(64, 48, 3, [90, 90, 90]), "deshake=margin=4").unwrap();
        assert_eq!((out.width, out.height, out.frames.len()), (56, 40, 3));
    }

    #[test]
    fn wave18_lut3d_cube_roundtrip() {
        // Identity 2x2x2 cube.
        let mut text = String::from("LUT_3D_SIZE 2\n");
        for b in [0.0, 1.0] {
            for g in [0.0, 1.0] {
                for r in [0.0, 1.0] {
                    text.push_str(&format!("{r} {g} {b}\n"));
                }
            }
        }
        let lut = native_frames::parse_cube_lut(&text).unwrap();
        let img = Image::new(4, 4, [10, 128, 250]).unwrap();
        let out = native_frames::apply_lut3d(&img, &lut);
        assert_eq!(out.pixels[0], [10, 128, 250]);
        assert!(native_frames::parse_cube_lut("LUT_3D_SIZE 2\n0 0 0\n").is_err());
    }

    #[test]
    fn wave18_audio_filters_execute() {
        // dynaudnorm lifts a quiet half toward the loud half.
        let quiet = wav::synthesize_tone(440.0, 1.0, 44100, "sine", 0.05).unwrap();
        let loud = wav::synthesize_tone(440.0, 1.0, 44100, "sine", 0.8).unwrap();
        let mut samples = quiet.samples.clone();
        samples.extend_from_slice(&loud.samples);
        let both = Wav { sample_rate: 44100, channels: 1, samples };
        let out = apply_audio_chain(both, "dynaudnorm=f=250").unwrap();
        let first_half = Wav { sample_rate: 44100, channels: 1, samples: out.samples[..44100].to_vec() };
        assert!(native_audio::rms_dbfs(&first_half) > native_audio::rms_dbfs(&quiet) + 6.0);
        // afftdn reduces hiss-only level.
        let mut hiss = wav::synthesize_tone(440.0, 0.5, 44100, "sine", 0.5).unwrap();
        for (i, s) in hiss.samples.iter_mut().enumerate() {
            *s += (((i * 1103515245 + 12345) >> 16) % 100) as f32 / 100.0 * 0.06 - 0.03;
        }
        let cleaned = apply_audio_chain(hiss.clone(), "afftdn=nf=-20:nr=18").unwrap();
        assert_eq!(cleaned.samples.len(), hiss.samples.len());
        assert!(cleaned.samples.iter().all(|s| s.is_finite()));
        // rubberband tempo + pitch keeps duration sane.
        let tone = wav::synthesize_tone(440.0, 1.0, 44100, "sine", 0.5).unwrap();
        let slow = apply_audio_chain(tone.clone(), "rubberband=tempo=0.5").unwrap();
        assert!((slow.duration_s() - 2.0).abs() < 0.2, "{}", slow.duration_s());
        let pitched = native_audio::rubberband(&tone, 1.0, 12.0).unwrap();
        assert!((pitched.duration_s() - 1.0).abs() < 0.25, "{}", pitched.duration_s());
    }
}
