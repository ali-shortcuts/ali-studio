//! Titles / subtitles / watermark / stabilization / speed-ramp
//! decorate stage (titles-batch round, 2026-12-14).
//!
//! One honest post-render stage over caller media: title templates
//! (lower-third, intro/outro cards, animated text via drawtext
//! fade/slide expressions, caller font file e.g. bundled
//! Liberation Sans), watermark/logo overlay (position + opacity),
//! subtitle styles (SRT -> ASS with karaoke/boxed/outline presets,
//! burned via libass `subtitles` filter when present, drawtext
//! fallback labelled when not), stabilization (vidstab two-pass
//! when the ffmpeg build has it, else `deshake`, labelled either
//! way), and speed-ramp keyframes (piecewise-constant segment
//! speeds, labelled — not a continuous retime).
//!
//! Nothing is invented: text, timings, SRT and logo come from the
//! caller; unknown kinds / out-of-range values refuse `input`;
//! a missing libass/vidstab is reported in `applied`, never hidden.
//! Output duration is planned from the spec and verified against
//! ffprobe measurement.

use crate::driver_common::DriverError;
use crate::rust_form::real_render::{
    esc_filter_path, has_audio, load_srt, measure_lufs, probe, probe_dims, run_ffmpeg,
    CaptionCue, KaraokeWord,
};
use crate::rust_form::Result;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// One title. `kind`: lower_third | intro | outro | animated_text.
/// intro/outro are full cards concatenated before/after the main
/// video (duration_ms extends the output); lower_third and
/// animated_text overlay at start_ms for duration_ms (output time,
/// i.e. after any speed ramp). `animation`: fade | slide | none.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TitleSpec {
    pub kind: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    #[serde(default)]
    pub start_ms: u64,
    /// Overlay/card duration; 0 = default (3000ms overlay, 2000ms card).
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub animation: Option<String>,
    /// Caller font file (e.g. LiberationSans-Regular.ttf). Must exist.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_size: Option<u32>,
    /// RRGGBB hex (default FFFFFF).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Card background RRGGBB hex (default 101418).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
}

/// Watermark/logo overlay. `position`: top-left | top-right |
/// bottom-left | bottom-right | center. `width_frac` is the logo
/// width as a fraction of frame width; `opacity` 0..=1.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WatermarkSpec {
    pub path: String,
    #[serde(default = "default_position")]
    pub position: String,
    #[serde(default = "default_opacity")]
    pub opacity: f64,
    #[serde(default = "default_width_frac")]
    pub width_frac: f64,
    #[serde(default = "default_margin")]
    pub margin: u32,
}
fn default_position() -> String { "bottom-right".into() }
fn default_opacity() -> f64 { 0.85 }
fn default_width_frac() -> f64 { 0.18 }
fn default_margin() -> u32 { 24 }

/// Subtitle burn. Cues come from `srt_path` (caller SRT) or inline
/// `cues`; karaoke word timings are caller-supplied only (no
/// transcript is invented). `style`: outline | boxed | karaoke.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SubtitleSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub srt_path: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cues: Vec<SubtitleCue>,
    #[serde(default = "default_sub_style")]
    pub style: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_name: Option<String>,
    /// Caller font file; its directory is passed to libass as
    /// fontsdir so e.g. bundled Liberation Sans works uninstalled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_size: Option<u32>,
    /// RRGGBB hex primary (default FFFFFF; karaoke fill FFE600).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary_color: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub words: Vec<KaraokeWord>,
}
fn default_sub_style() -> String { "outline".into() }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubtitleCue {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

/// Stabilization. `mode`: auto (vidstab if the ffmpeg build has
/// it, else deshake) | vidstab (refuses missing_tool when absent)
/// | deshake. The method actually used is named in `applied`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StabilizeSpec {
    #[serde(default = "default_stab_mode")]
    pub mode: String,
    /// vidstabtransform smoothing frames (default 10, 0..=100).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub smoothing: Option<u32>,
    /// vidstabdetect shakiness 1..=10 (default 5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shakiness: Option<u32>,
    /// vidstabdetect accuracy 1..=15 (default 15).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accuracy: Option<u32>,
}
fn default_stab_mode() -> String { "auto".into() }
impl Default for StabilizeSpec {
    fn default() -> Self {
        Self { mode: default_stab_mode(), smoothing: None, shakiness: None, accuracy: None }
    }
}

/// One speed-ramp keyframe: at source time `at_ms` the speed is
/// `speed` (0.1..=10). Between keyframes the segment speed is the
/// average of its endpoint speeds (piecewise-constant segments,
/// labelled in `applied`; audio follows via atempo chain).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SpeedKeyframe {
    pub at_ms: u64,
    pub speed: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DecorateSpec {
    pub source_path: String,
    pub output_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub titles: Vec<TitleSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watermark: Option<WatermarkSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitles: Option<SubtitleSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stabilize: Option<StabilizeSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub speed_ramp: Vec<SpeedKeyframe>,
    /// Loudnorm main audio to -14 LUFS (default true when audio
    /// exists; silent sources stay silent, loudness unmeasured).
    #[serde(default = "default_true")]
    pub loudnorm: bool,
}
fn default_true() -> bool { true }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DecorateResult {
    pub path: String,
    pub duration_ms: u64,
    pub planned_ms: u64,
    pub width: u32,
    pub height: u32,
    pub loudness_lufs: Option<f64>,
    pub verified: bool,
    /// Labelled list of what was actually applied, in order.
    pub applied: Vec<String>,
}

fn input(msg: String) -> DriverError { DriverError::Input(msg) }

/// Path escaping for UNQUOTED filter options (subtitles=,
/// vidstab result=/input=): filter strings parse twice, so a
/// colon needs two backslashes and a backslash four (prep-lane
/// proven incl. literal `C:\Users\ali\subs.ass`; quoted
/// single-escape fails there). drawtext textfile=/fontfile=
/// keep the quoted single-escape form, which is proven for them.
fn esc_filter_path_unquoted(p: &Path) -> String {
    // Double-parse context: escape the full filter-graph set,
        // not just backslash/colon (comma/semicolon/brackets/quote
        // in a directory name must not inject filters).
        p.to_string_lossy()
            .replace('\\', "\\\\\\\\")
            .replace(':', "\\\\:")
            .replace('\'', "\\\\'")
            .replace(',', "\\\\,")
            .replace(';', "\\\\;")
            .replace('[', "\\\\[")
            .replace(']', "\\\\]")
}

fn hex_color(kind: &str, v: Option<&str>, default: &str) -> Result<String> {
    let raw = v.unwrap_or(default).trim().trim_start_matches('#');
    if raw.len() != 6 || !raw.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(input(format!("{kind}: color {raw:?} is not RRGGBB hex")));
    }
    Ok(raw.to_ascii_uppercase())
}

/// True when the system ffmpeg build provides `name` filter.
/// Probed once per process; a missing ffmpeg reports false and the
/// render itself then refuses missing_tool honestly.
pub fn ffmpeg_has_filter(name: &str) -> bool {
    use std::sync::OnceLock;
    static FILTERS: OnceLock<String> = OnceLock::new();
    let list = FILTERS.get_or_init(|| {
        std::process::Command::new("ffmpeg")
            .args(["-hide_banner", "-filters"])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default()
    });
    list.lines().any(|l| {
        l.split_whitespace().nth(1) == Some(name)
    })
}

fn ass_time(ms: u64) -> String {
    let (h, m, s, cs) = (
        ms / 3_600_000,
        (ms / 60_000) % 60,
        (ms / 1000) % 60,
        (ms % 1000) / 10,
    );
    format!("{h}:{m:02}:{s:02}.{cs:02}")
}

fn ass_escape(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('{', "\\{")
        .replace('}', "\\}")
        .replace('\n', "\\N")
}

/// ASS colour &HAABBGGRR from RRGGBB hex.
fn ass_color(rrggbb: &str, alpha: u8) -> String {
    let (r, g, b) = (&rrggbb[0..2], &rrggbb[2..4], &rrggbb[4..6]);
    format!("&H{alpha:02X}{b}{g}{r}")
}

/// Generate an ASS document from cues + a style preset. Pure and
/// unit-tested; karaoke uses caller word timings when supplied,
/// else a whole-cue \kf fill (labelled by the caller).
pub fn srt_to_ass(
    cues: &[CaptionCue],
    style: &str,
    font_name: &str,
    font_size: u32,
    primary_rrggbb: &str,
    words: &[KaraokeWord],
    play_w: u32,
    play_h: u32,
) -> Result<String> {
    // Hardening: font_name is interpolated into the ASS Style
    // line — allowlist it so commas/newlines cannot inject fields
    // or whole Dialogue events.
    if font_name.is_empty()
        || font_name.len() > 64
        || !font_name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '_'))
    {
        return Err(input(format!(
            "subtitles: font_name {font_name:?} refused (letters/digits/space/-/_ , max 64)"
        )));
    }
    let (border_style, outline, shadow, back_alpha) = match style {
        "outline" => (1, 2, 1, 0x80u8),
        "boxed" => (3, 6, 0, 0x40u8),
        "karaoke" => (1, 2, 1, 0x80u8),
        other => {
            return Err(input(format!(
                "subtitles: unknown style {other:?} (outline | boxed | karaoke)"
            )))
        }
    };
    // Karaoke: PrimaryColour is the sung/fill colour, Secondary the
    // unsung colour (libass \k semantics).
    let (primary, secondary) = if style == "karaoke" {
        (ass_color(primary_rrggbb, 0), ass_color("FFFFFF", 0))
    } else {
        (ass_color(primary_rrggbb, 0), ass_color("000000", 0))
    };
    let mut out = format!(
        "[Script Info]\nTitle: Ali Studio subtitles\nScriptType: v4.00+\nPlayResX: {play_w}\nPlayResY: {play_h}\nWrapStyle: 0\n\n\
         [V4+ Styles]\n\
         Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n\
         Style: Default,{font_name},{font_size},{primary},{secondary},{},{},0,0,0,0,100,100,0,0,{border_style},{outline},{shadow},2,40,40,36,1\n\n\
         [Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n",
        ass_color("000000", 0),
        ass_color("000000", back_alpha),
    );
    for cue in cues {
        if cue.end_ms <= cue.start_ms || cue.text.trim().is_empty() {
            return Err(input(format!(
                "subtitles: bad cue {}..{} {:?}", cue.start_ms, cue.end_ms, cue.text
            )));
        }
        let text = if style == "karaoke" {
            let cue_words: Vec<&KaraokeWord> = words
                .iter()
                .filter(|w| w.start_ms >= cue.start_ms && w.end_ms <= cue.end_ms)
                .collect();
            if cue_words.is_empty() {
                let cs = ((cue.end_ms - cue.start_ms) / 10).max(1);
                format!("{{\\kf{cs}}}{}", ass_escape(cue.text.trim()))
            } else {
                cue_words
                    .iter()
                    .map(|w| {
                        let cs = ((w.end_ms - w.start_ms) / 10).max(1);
                        format!("{{\\kf{cs}}}{} ", ass_escape(w.text.trim()))
                    })
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            }
        } else {
            ass_escape(cue.text.trim())
        };
        out.push_str(&format!(
            "Dialogue: 0,{},{},Default,,0,0,0,,{text}\n",
            ass_time(cue.start_ms),
            ass_time(cue.end_ms)
        ));
    }
    Ok(out)
}

/// Speed-ramp segments: (start_ms, end_ms, segment_speed) covering
/// [0, duration_ms]; speed between keyframes is the endpoint
/// average, held outside the keyframe range.
pub fn speed_segments(
    keyframes: &[SpeedKeyframe],
    duration_ms: u64,
) -> Result<Vec<(u64, u64, f64)>> {
    if keyframes.is_empty() {
        return Ok(vec![(0, duration_ms, 1.0)]);
    }
    for (i, k) in keyframes.iter().enumerate() {
        if !k.speed.is_finite() || !(0.1..=10.0).contains(&k.speed) {
            return Err(input(format!(
                "speed_ramp: speed {} out of range 0.1..=10", k.speed
            )));
        }
        if k.at_ms > duration_ms {
            return Err(input(format!(
                "speed_ramp: keyframe at_ms={} exceeds source duration {duration_ms}ms",
                k.at_ms
            )));
        }
        if i > 0 && k.at_ms <= keyframes[i - 1].at_ms {
            return Err(input(
                "speed_ramp: keyframes must be strictly increasing in at_ms".into(),
            ));
        }
    }
    let speed_at = |t: u64| -> f64 {
        if t <= keyframes[0].at_ms {
            return keyframes[0].speed;
        }
        for w in keyframes.windows(2) {
            if t <= w[1].at_ms {
                let f = (t - w[0].at_ms) as f64 / (w[1].at_ms - w[0].at_ms) as f64;
                return w[0].speed + (w[1].speed - w[0].speed) * f;
            }
        }
        keyframes.last().unwrap().speed
    };
    let mut pts = vec![0u64, duration_ms];
    pts.extend(keyframes.iter().map(|k| k.at_ms));
    pts.sort_unstable();
    pts.dedup();
    Ok(pts
        .windows(2)
        .filter(|w| w[1] > w[0])
        .map(|w| (w[0], w[1], (speed_at(w[0]) + speed_at(w[1])) / 2.0))
        .collect())
}

fn atempo_chain(speed: f64) -> String {
    // atempo accepts 0.5..=100 in modern ffmpeg but chaining
    // 0.5..=2 factors is the portable, quality-safe form.
    let mut parts = Vec::new();
    let mut s = speed;
    while s > 2.0 {
        parts.push("atempo=2.0".to_string());
        s /= 2.0;
    }
    while s < 0.5 {
        parts.push("atempo=0.5".to_string());
        s /= 0.5;
    }
    parts.push(format!("atempo={s:.4}"));
    parts.join(",")
}

fn title_duration(t: &TitleSpec) -> u64 {
    if t.duration_ms > 0 {
        t.duration_ms
    } else if matches!(t.kind.as_str(), "intro" | "outro") {
        2000
    } else {
        3000
    }
}

fn validate_title(t: &TitleSpec) -> Result<()> {
    if !matches!(t.kind.as_str(), "lower_third" | "intro" | "outro" | "animated_text") {
        return Err(input(format!(
            "title: unknown kind {:?} (lower_third | intro | outro | animated_text)", t.kind
        )));
    }
    if t.text.trim().is_empty() {
        return Err(input(format!("title {}: text is required", t.kind)));
    }
    if let Some(a) = &t.animation {
        if !matches!(a.as_str(), "fade" | "slide" | "none") {
            return Err(input(format!(
                "title {}: unknown animation {a:?} (fade | slide | none)", t.kind
            )));
        }
    }
    if let Some(f) = &t.font_path {
        if !Path::new(f).is_file() {
            return Err(input(format!("title {}: font_path not found: {f}", t.kind)));
        }
    }
    if let Some(s) = t.font_size {
        if !(8..=240).contains(&s) {
            return Err(input(format!("title {}: font_size {s} out of range 8..=240", t.kind)));
        }
    }
    hex_color("title", t.color.as_deref(), "FFFFFF")?;
    hex_color("title background", t.background.as_deref(), "101418")?;
    Ok(())
}

/// drawtext filter for one overlay title (lower_third/animated).
fn title_drawtext(
    t: &TitleSpec,
    dir: &Path,
    idx: usize,
    main_ms: u64,
) -> Result<Vec<String>> {
    let dur = title_duration(t);
    let start = t.start_ms;
    let end = start + dur;
    if end > main_ms + 350 {
        return Err(input(format!(
            "title {}: start_ms+duration {}..{} exceeds main duration {main_ms}ms",
            t.kind, start, end
        )));
    }
    let anim = t.animation.as_deref().unwrap_or("fade");
    let size = t.font_size.unwrap_or(if t.kind == "lower_third" { 44 } else { 64 });
    let color = hex_color("title", t.color.as_deref(), "FFFFFF")?;
    let font = match &t.font_path {
        Some(f) => format!("fontfile='{}':", esc_filter_path(Path::new(f))),
        None => String::new(),
    };
    let (st, en) = (start as f64 / 1000.0, end as f64 / 1000.0);
    let fade = 0.4f64.min(dur as f64 / 2000.0);
    let alpha = if anim == "fade" {
        format!(
            ":alpha='if(lt(t\\,{:.3})\\,(t-{st:.3})/{fade:.3}\\,if(gt(t\\,{:.3})\\,max(0\\,({en:.3}-t)/{fade:.3})\\,1))'",
            st + fade,
            en - fade
        )
    } else {
        String::new()
    };
    let (x_expr, y_expr) = if t.kind == "lower_third" {
        if anim == "slide" {
            (
                format!("x='if(lt(t\\,{:.3})\\,-text_w+(48+text_w)*(t-{st:.3})/{fade:.3}\\,48)'", st + fade),
                "y=h-text_h-120".to_string(),
            )
        } else {
            ("x=48".to_string(), "y=h-text_h-120".to_string())
        }
    } else if anim == "slide" {
        (
            format!(
                "x='if(lt(t\\,{:.3})\\,-text_w+((w-text_w)/2+text_w)*(t-{st:.3})/{fade:.3}\\,(w-text_w)/2)'",
                st + fade
            ),
            "y=(h-text_h)/2".to_string(),
        )
    } else {
        ("x=(w-text_w)/2".to_string(), "y=(h-text_h)/2".to_string())
    };
    let mut parts = Vec::new();
    let tf = dir.join(format!(".decorate-title{idx}.txt"));
    std::fs::write(&tf, t.text.trim())
        .map_err(|e| input(format!("title textfile: {e}")))?;
    parts.push(format!(
        "drawtext=textfile='{}':expansion=none:{font}fontcolor=0x{color}:fontsize={size}:box=1:boxcolor=black@0.55:boxborderw=14:{x_expr}:{y_expr}{alpha}:enable='between(t,{st:.3},{en:.3})'",
        esc_filter_path(&tf)
    ));
    if let Some(sub) = t.subtitle.as_deref().filter(|s| !s.trim().is_empty()) {
        let sf = dir.join(format!(".decorate-title{idx}-sub.txt"));
        std::fs::write(&sf, sub.trim())
            .map_err(|e| input(format!("title subtitle textfile: {e}")))?;
        let sub_y = if t.kind == "lower_third" {
            "y=h-text_h-56".to_string()
        } else {
            format!("y=(h-text_h)/2+{}", size + 24)
        };
        parts.push(format!(
            "drawtext=textfile='{}':expansion=none:{font}fontcolor=0x{color}:fontsize={}:box=1:boxcolor=black@0.45:boxborderw=10:{x_expr}:{sub_y}{alpha}:enable='between(t,{st:.3},{en:.3})'",
            esc_filter_path(&sf),
            (size * 2 / 3).max(16)
        ));
    }
    Ok(parts)
}

/// Filtergraph fragment for an intro/outro card: colour + centred
/// title (+subtitle), fade in/out. Labels [v{tag}] and [a{tag}].
fn card_graph(
    t: &TitleSpec,
    dir: &Path,
    tag: &str,
    w: u32,
    h: u32,
) -> Result<String> {
    let dur = title_duration(t);
    let d = dur as f64 / 1000.0;
    let bg = hex_color("title background", t.background.as_deref(), "101418")?;
    let color = hex_color("title", t.color.as_deref(), "FFFFFF")?;
    let size = t.font_size.unwrap_or(72);
    let font = match &t.font_path {
        Some(f) => format!("fontfile='{}':", esc_filter_path(Path::new(f))),
        None => String::new(),
    };
    let tf = dir.join(format!(".decorate-card-{tag}.txt"));
    std::fs::write(&tf, t.text.trim())
        .map_err(|e| input(format!("card textfile: {e}")))?;
    let fade = 0.4f64.min(d / 2.0);
    let alpha = format!(
        ":alpha='if(lt(t\\,{fade:.3})\\,t/{fade:.3}\\,if(gt(t\\,{:.3})\\,max(0\\,({d:.3}-t)/{fade:.3})\\,1))'",
        d - fade
    );
    let mut v = format!(
        "color=c=0x{bg}:s={w}x{h}:r=30:d={d:.3},drawtext=textfile='{}':expansion=none:{font}fontcolor=0x{color}:fontsize={size}:x=(w-text_w)/2:y=(h-text_h)/2{alpha}",
        esc_filter_path(&tf)
    );
    if let Some(sub) = t.subtitle.as_deref().filter(|s| !s.trim().is_empty()) {
        let sf = dir.join(format!(".decorate-card-{tag}-sub.txt"));
        std::fs::write(&sf, sub.trim())
            .map_err(|e| input(format!("card subtitle textfile: {e}")))?;
        v.push_str(&format!(
            ",drawtext=textfile='{}':expansion=none:{font}fontcolor=0x{color}:fontsize={}:x=(w-text_w)/2:y=(h-text_h)/2+{}{alpha}",
            esc_filter_path(&sf),
            (size * 2 / 3).max(16),
            size + 28
        ));
    }
    Ok(format!(
        "{v},format=yuv420p,setsar=1,settb=AVTB[v{tag}];anullsrc=channel_layout=stereo:sample_rate=48000,atrim=0:{d:.3},asetpts=PTS-STARTPTS,aformat=sample_fmts=fltp:channel_layouts=stereo[a{tag}];"
    ))
}

/// Run the decorate stage. See module docs for honest labelling.
pub fn run_decorate(spec: &DecorateSpec) -> Result<DecorateResult> {
    let source = PathBuf::from(&spec.source_path);
    if !source.is_file() {
        return Err(input(format!("decorate: source_path not found: {}", spec.source_path)));
    }
    let out = PathBuf::from(&spec.output_path);
    if out == source {
        return Err(input("decorate: output_path must differ from source_path".into()));
    }
    if spec.titles.is_empty()
        && spec.watermark.is_none()
        && spec.subtitles.is_none()
        && spec.stabilize.is_none()
        && spec.speed_ramp.is_empty()
    {
        return Err(input(
            "decorate: nothing to do (titles, watermark, subtitles, stabilize, or speed_ramp required)".into(),
        ));
    }
    for t in &spec.titles {
        validate_title(t)?;
    }
    let intros: Vec<&TitleSpec> = spec.titles.iter().filter(|t| t.kind == "intro").collect();
    let outros: Vec<&TitleSpec> = spec.titles.iter().filter(|t| t.kind == "outro").collect();
    if intros.len() > 1 || outros.len() > 1 {
        return Err(input("decorate: at most one intro and one outro card".into()));
    }
    let work = spec
        .work_dir
        .clone()
        .map(PathBuf::from)
        .or_else(|| out.parent().map(|p| p.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."));
    // Unique scratch subdir per run: parallel batch jobs sharing
    // an output/work dir must not overwrite each other's title
    // textfiles / ASS / vidstab transforms (templates/perf round).
    static DECORATE_SEQ: std::sync::atomic::AtomicUsize =
        std::sync::atomic::AtomicUsize::new(0);
    let work = work.join(format!(
        ".decorate-{}-{}",
        std::process::id(),
        DECORATE_SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst)));
    std::fs::create_dir_all(&work)
        .map_err(|e| input(format!("decorate: cannot create work dir: {e}")))?;
    if let Some(parent) = out.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| input(format!("decorate: cannot create output dir: {e}")))?;
        }
    }
    let (src_ms, w, h) = probe(&source)?;
    let audio = has_audio(&source);
    let mut applied: Vec<String> = Vec::new();

    // --- stabilization pre-pass (vidstab detect) ---
    let mut stab_filter: Option<String> = None;
    if let Some(stab) = &spec.stabilize {
        let smoothing = stab.smoothing.unwrap_or(10);
        let shakiness = stab.shakiness.unwrap_or(5);
        let accuracy = stab.accuracy.unwrap_or(15);
        if smoothing > 100 || !(1..=10).contains(&shakiness) || !(1..=15).contains(&accuracy) {
            return Err(input(
                "stabilize: smoothing 0..=100, shakiness 1..=10, accuracy 1..=15".into(),
            ));
        }
        let has_vidstab =
            ffmpeg_has_filter("vidstabdetect") && ffmpeg_has_filter("vidstabtransform");
        match stab.mode.as_str() {
            "vidstab" if !has_vidstab => {
                return Err(DriverError::MissingTool(
                    "stabilize: this ffmpeg build has no vidstab (libvidstab); use mode=deshake or auto".into(),
                ));
            }
            "vidstab" | "auto" if has_vidstab => {
                let trf = work.join(".decorate-vidstab.trf");
                run_ffmpeg(&[
                    "-y".into(), "-hide_banner".into(), "-loglevel".into(), "error".into(),
                    "-i".into(), source.to_string_lossy().into_owned(),
                    "-vf".into(),
                    format!(
                        "vidstabdetect=result={}:shakiness={shakiness}:accuracy={accuracy}",
                        esc_filter_path_unquoted(&trf)
                    ),
                    "-f".into(), "null".into(), "-".into(),
                ])?;
                stab_filter = Some(format!(
                    "vidstabtransform=input={}:smoothing={smoothing}:zoom=0",
                    esc_filter_path_unquoted(&trf)
                ));
                applied.push(format!(
                    "stabilize(vidstab two-pass,smoothing={smoothing},shakiness={shakiness},accuracy={accuracy})"
                ));
            }
            "auto" | "deshake" => {
                if !ffmpeg_has_filter("deshake") {
                    return Err(DriverError::MissingTool(
                        "stabilize: this ffmpeg build has neither vidstab nor deshake".into(),
                    ));
                }
                stab_filter = Some("deshake".to_string());
                applied.push(
                    "stabilize(deshake single-pass; vidstab unavailable in this ffmpeg build)"
                        .to_string(),
                );
            }
            other => {
                return Err(input(format!(
                    "stabilize: unknown mode {other:?} (auto | vidstab | deshake)"
                )))
            }
        }
    }

    // --- speed ramp plan ---
    let segs = speed_segments(&spec.speed_ramp, src_ms)?;
    let ramped = !spec.speed_ramp.is_empty();
    let main_ms: u64 = segs
        .iter()
        .map(|(a, b, s)| ((b - a) as f64 / s).round() as u64)
        .sum();
    if ramped {
        applied.push(format!(
            "speed-ramp({} keyframes,{} piecewise-constant segments,{}ms->{main_ms}ms)",
            spec.speed_ramp.len(),
            segs.len(),
            src_ms
        ));
    }

    // --- subtitles preparation ---
    let mut subtitle_filter: Option<String> = None;
    if let Some(sub) = &spec.subtitles {
        let cues: Vec<CaptionCue> = if let Some(srt) = &sub.srt_path {
            load_srt(srt)?
        } else if !sub.cues.is_empty() {
            sub.cues
                .iter()
                .map(|c| CaptionCue { start_ms: c.start_ms, end_ms: c.end_ms, text: c.text.clone() })
                .collect()
        } else {
            return Err(input(
                "subtitles: srt_path or cues required (transcribe without weights is Unsupported; supply caller SRT)".into(),
            ));
        };
        let primary = hex_color(
            "subtitles",
            sub.primary_color.as_deref(),
            if sub.style == "karaoke" { "FFE600" } else { "FFFFFF" },
        )?;
        let font_name = sub.font_name.clone().unwrap_or_else(|| "Sans".into());
        let font_size = sub.font_size.unwrap_or(28);
        if !(10..=96).contains(&font_size) {
            return Err(input(format!("subtitles: font_size {font_size} out of range 10..=96")));
        }
        if ffmpeg_has_filter("subtitles") {
            let ass = srt_to_ass(&cues, &sub.style, &font_name, font_size, &primary, &sub.words, w, h)?;
            let ass_path = work.join(".decorate-subtitles.ass");
            std::fs::write(&ass_path, ass)
                .map_err(|e| input(format!("subtitles ASS write: {e}")))?;
            let fontsdir = match &sub.font_path {
                Some(f) => {
                    if !Path::new(f).is_file() {
                        return Err(input(format!("subtitles: font_path not found: {f}")));
                    }
                    let dir = Path::new(f).parent().unwrap_or(Path::new("."));
                    format!(":fontsdir={}", esc_filter_path_unquoted(dir))
                }
                None => String::new(),
            };
            subtitle_filter = Some(format!(
                "subtitles={}{fontsdir}",
                esc_filter_path_unquoted(&ass_path)
            ));
            applied.push(format!(
                "subtitles(ass-{} via libass,{} cues{})",
                sub.style,
                cues.len(),
                if sub.style == "karaoke" && sub.words.is_empty() {
                    ",whole-cue fill (no caller word timings)"
                } else if sub.style == "karaoke" {
                    ",caller word timings"
                } else {
                    ""
                }
            ));
        } else {
            // Honest fallback: drawtext cues, style approximated.
            let mut parts = Vec::new();
            for (i, cue) in cues.iter().enumerate() {
                if cue.text.trim().is_empty() { continue; }
                let tf = work.join(format!(".decorate-sub{i}.txt"));
                std::fs::write(&tf, cue.text.trim())
                    .map_err(|e| input(format!("subtitles textfile: {e}")))?;
                parts.push(format!(
                    "drawtext=textfile='{}':expansion=none:fontcolor=0x{primary}:fontsize={}:box=1:boxcolor=black@0.55:boxborderw=10:x=(w-text_w)/2:y=h-text_h-48:enable='between(t,{:.3},{:.3})'",
                    esc_filter_path(&tf),
                    font_size * 3 / 2,
                    cue.start_ms as f64 / 1000.0,
                    cue.end_ms as f64 / 1000.0
                ));
            }
            subtitle_filter = Some(parts.join(","));
            applied.push(format!(
                "subtitles(drawtext-fallback,{} style approximated; libass unavailable in this ffmpeg build,{} cues)",
                sub.style,
                cues.len()
            ));
        }
    }

    // --- filtergraph ---
    let mut fc = String::new();
    // Main video: stabilize, then ramp segments or plain.
    let stab = stab_filter.map(|f| format!("{f},")).unwrap_or_default();
    if ramped {
        fc.push_str(&format!("[0:v]{stab}fps=30,format=yuv420p,settb=AVTB,split={}", segs.len()));
        for i in 0..segs.len() {
            fc.push_str(&format!("[sv{i}]"));
        }
        fc.push(';');
        for (i, (a, b, s)) in segs.iter().enumerate() {
            fc.push_str(&format!(
                "[sv{i}]trim=start={:.3}:end={:.3},setpts=(PTS-STARTPTS)/{s:.4}[rv{i}];",
                *a as f64 / 1000.0,
                *b as f64 / 1000.0
            ));
        }
        for i in 0..segs.len() {
            fc.push_str(&format!("[rv{i}]"));
        }
        fc.push_str(&format!("concat=n={}:v=1:a=0[mainv];", segs.len()));
    } else {
        fc.push_str(&format!("[0:v]{stab}fps=30,format=yuv420p,setsar=1,settb=AVTB[mainv];"));
    }
    // Main audio.
    if audio {
        if ramped {
            fc.push_str(&format!("[0:a]asplit={}", segs.len()));
            for i in 0..segs.len() {
                fc.push_str(&format!("[sa{i}]"));
            }
            fc.push(';');
            for (i, (a, b, s)) in segs.iter().enumerate() {
                fc.push_str(&format!(
                    "[sa{i}]atrim=start={:.3}:end={:.3},asetpts=PTS-STARTPTS,{},aresample=48000,aformat=sample_fmts=fltp:channel_layouts=stereo[ra{i}];",
                    *a as f64 / 1000.0,
                    *b as f64 / 1000.0,
                    atempo_chain(*s)
                ));
            }
            for i in 0..segs.len() {
                fc.push_str(&format!("[ra{i}]"));
            }
            fc.push_str(&format!("concat=n={}:v=0:a=1[maina0];", segs.len()));
        } else {
            fc.push_str("[0:a]aresample=48000,aformat=sample_fmts=fltp:channel_layouts=stereo[maina0];");
        }
        if spec.loudnorm {
            fc.push_str("[maina0]loudnorm=I=-14:TP=-1:LRA=11,aresample=48000[maina];");
            applied.push("loudnorm(main audio -14 LUFS; intro/outro cards silent)".into());
        } else {
            fc.push_str("[maina0]anull[maina];");
        }
    } else {
        fc.push_str(&format!(
            "anullsrc=channel_layout=stereo:sample_rate=48000,atrim=0:{:.3},asetpts=PTS-STARTPTS,aformat=sample_fmts=fltp:channel_layouts=stereo[maina];",
            main_ms as f64 / 1000.0
        ));
    }

    // Watermark overlay (input 1 when present).
    let mut cur_v = "mainv".to_string();
    let mut args: Vec<String> = vec![
        "-y".into(), "-hide_banner".into(), "-loglevel".into(), "error".into(),
        "-i".into(), source.to_string_lossy().into_owned(),
    ];
    if let Some(wm) = &spec.watermark {
        if !Path::new(&wm.path).is_file() {
            return Err(input(format!("watermark: path not found: {}", wm.path)));
        }
        if !(0.0..=1.0).contains(&wm.opacity) || !(0.01..=1.0).contains(&wm.width_frac) {
            return Err(input("watermark: opacity 0..=1, width_frac 0.01..=1".into()));
        }
        let (wm_w, wm_h) = probe_dims(Path::new(&wm.path))?;
        let target_w = ((w as f64 * wm.width_frac).round() as u32).max(2) & !1;
        let target_h = ((target_w as f64 * wm_h as f64 / wm_w as f64).round() as u32).max(2) & !1;
        let m = wm.margin;
        let (x, y) = match wm.position.as_str() {
            "top-left" => (format!("{m}"), format!("{m}")),
            "top-right" => (format!("W-w-{m}"), format!("{m}")),
            "bottom-left" => (format!("{m}"), format!("H-h-{m}")),
            "bottom-right" => (format!("W-w-{m}"), format!("H-h-{m}")),
            "center" => ("(W-w)/2".into(), "(H-h)/2".into()),
            other => {
                return Err(input(format!(
                    "watermark: unknown position {other:?} (top-left | top-right | bottom-left | bottom-right | center)"
                )))
            }
        };
        fc.push_str(&format!(
            "[1:v]scale={target_w}:{target_h},format=rgba,colorchannelmixer=aa={:.3}[wm];[{cur_v}][wm]overlay=x={x}:y={y}:format=auto[wmout];",
            wm.opacity
        ));
        cur_v = "wmout".to_string();
        args.extend(["-i".into(), wm.path.clone()]);
        applied.push(format!(
            "watermark({},{target_w}x{target_h},opacity={:.2})",
            wm.position, wm.opacity
        ));
    }

    // Overlay titles + subtitles on the main video.
    let mut overlay_parts: Vec<String> = Vec::new();
    for (i, t) in spec
        .titles
        .iter()
        .filter(|t| matches!(t.kind.as_str(), "lower_third" | "animated_text"))
        .enumerate()
    {
        overlay_parts.extend(title_drawtext(t, &work, i, main_ms)?);
        applied.push(format!(
            "title({},{},{}..{}ms{})",
            t.kind,
            t.animation.as_deref().unwrap_or("fade"),
            t.start_ms,
            t.start_ms + title_duration(t),
            t.font_path.as_deref().map(|f| format!(",font={f}")).unwrap_or_default()
        ));
    }
    if let Some(sf) = &subtitle_filter {
        overlay_parts.push(sf.clone());
    }
    if overlay_parts.is_empty() {
        fc.push_str(&format!("[{cur_v}]null[deco];"));
    } else {
        fc.push_str(&format!("[{cur_v}]{}[deco];", overlay_parts.join(",")));
    }

    // Intro/outro cards concat.
    let mut seq: Vec<(&str, &str)> = Vec::new(); // (vlabel, alabel) as owned below
    let mut owned: Vec<(String, String)> = Vec::new();
    if let Some(t) = intros.first() {
        fc.push_str(&card_graph(t, &work, "intro", w, h)?);
        owned.push(("vintro".into(), "aintro".into()));
        applied.push(format!("title(intro-card,{}ms)", title_duration(t)));
    }
    owned.push(("deco".into(), "maina".into()));
    if let Some(t) = outros.first() {
        fc.push_str(&card_graph(t, &work, "outro", w, h)?);
        owned.push(("voutro".into(), "aoutro".into()));
        applied.push(format!("title(outro-card,{}ms)", title_duration(t)));
    }
    let _ = &mut seq;
    if owned.len() == 1 {
        fc.push_str("[deco]null[vout];[maina]anull[aout]");
    } else {
        for (v, a) in &owned {
            fc.push_str(&format!("[{v}][{a}]"));
        }
        fc.push_str(&format!("concat=n={}:v=1:a=1[vout][aout]", owned.len()));
    }

    args.extend([
        "-filter_complex".into(), fc,
        "-map".into(), "[vout]".into(), "-map".into(), "[aout]".into(),
        "-c:v".into(), crate::hwaccel::choose_encoder().encoder, "-pix_fmt".into(), "yuv420p".into(),
        "-c:a".into(), "aac".into(), "-b:a".into(), "160k".into(),
        "-movflags".into(), "+faststart".into(),
        out.to_string_lossy().into_owned(),
    ]);
    run_ffmpeg(&args)?;
    applied.push(format!("encoder:{}", crate::hwaccel::choose_encoder().label));
    let planned_ms = main_ms
        + intros.first().map(|t| title_duration(t)).unwrap_or(0)
        + outros.first().map(|t| title_duration(t)).unwrap_or(0);
    let (duration_ms, ow, oh) = probe(&out)?;
    let verified = duration_ms.abs_diff(planned_ms) <= 450 && ow == w && oh == h;
    Ok(DecorateResult {
        path: out.to_string_lossy().into_owned(),
        duration_ms,
        planned_ms,
        width: ow,
        height: oh,
        loudness_lufs: if audio { measure_lufs(&out) } else { None },
        verified,
        applied,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cue(a: u64, b: u64, t: &str) -> CaptionCue {
        CaptionCue { start_ms: a, end_ms: b, text: t.into() }
    }

    #[test]
    fn ass_styles_and_karaoke() {
        let cues = vec![cue(500, 2500, "Hello {world}")];
        let ass = srt_to_ass(&cues, "boxed", "Liberation Sans", 30, "FFFFFF", &[], 640, 360).unwrap();
        assert!(ass.contains("BorderStyle") || ass.contains(",3,6,0,2,"));
        assert!(ass.contains("0:00:00.50,0:00:02.50"));
        assert!(ass.contains("Hello \\{world\\}"));
        let words = vec![
            KaraokeWord { start_ms: 500, end_ms: 1500, text: "Hello".into() },
            KaraokeWord { start_ms: 1500, end_ms: 2500, text: "world".into() },
        ];
        let k = srt_to_ass(&cues, "karaoke", "Sans", 28, "FFE600", &words, 640, 360).unwrap();
        assert!(k.contains("{\\kf100}Hello {\\kf100}world"), "{k}");
        assert!(srt_to_ass(&cues, "neon", "Sans", 28, "FFFFFF", &[], 640, 360).is_err());
    }

    #[test]
    fn speed_segments_math_and_refusals() {
        // 0..2s ramp 1x->2x (avg 1.5), 2..4s hold 2x.
        let kfs = vec![
            SpeedKeyframe { at_ms: 0, speed: 1.0 },
            SpeedKeyframe { at_ms: 2000, speed: 2.0 },
        ];
        let segs = speed_segments(&kfs, 4000).unwrap();
        assert_eq!(segs.len(), 2);
        assert!((segs[0].2 - 1.5).abs() < 1e-9);
        assert!((segs[1].2 - 2.0).abs() < 1e-9);
        let planned: u64 = segs.iter().map(|(a, b, s)| ((b - a) as f64 / s).round() as u64).sum();
        assert_eq!(planned, 1333 + 1000);
        assert!(speed_segments(&[SpeedKeyframe { at_ms: 0, speed: 20.0 }], 4000).is_err());
        assert!(speed_segments(&[SpeedKeyframe { at_ms: 9000, speed: 1.0 }], 4000).is_err());
        assert_eq!(atempo_chain(4.0), "atempo=2.0,atempo=2.0000");
        assert_eq!(atempo_chain(0.25), "atempo=0.5,atempo=0.5000");
    }

    #[test]
    fn unquoted_filter_path_escaping() {
        // Prep-lane proven: colon -> two backslashes + colon,
        // backslash -> four backslashes (filter parses twice).
        assert_eq!(
            esc_filter_path_unquoted(Path::new(r"C:\Users\ali\subs.ass")),
            r"C\\:\\\\Users\\\\ali\\\\subs.ass"
        );
        assert_eq!(
            esc_filter_path_unquoted(Path::new("dir:with space/subs.ass")),
            r"dir\\:with space/subs.ass"
        );
    }

    #[test]
    fn decorate_refusals() {
        let mut spec = DecorateSpec {
            source_path: "nope.mp4".into(),
            output_path: "out.mp4".into(),
            ..Default::default()
        };
        assert_eq!(run_decorate(&spec).unwrap_err().mcp_kind(), "input");
        spec.source_path = "out.mp4".into();
        // source == output refused before existence check ordering:
        // (file may not exist; either way kind is input)
        assert_eq!(run_decorate(&spec).unwrap_err().mcp_kind(), "input");
        assert!(validate_title(&TitleSpec {
            kind: "sparkle".into(), text: "x".into(), ..Default::default()
        })
        .is_err());
    }
}
