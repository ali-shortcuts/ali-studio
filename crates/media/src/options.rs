//! Wave 19 section options: media (studio / render / audio / captions /
//! templates / QC).
//!
//! A typed registry of the media section's user-facing options: every
//! entry has an id (`group.name`), label, description, kind
//! (bool/int/float/choice/text), default, numeric range or choice list,
//! unit, and advanced/sensitive flags. Presets bundle values;
//! [`validate_options`] checks types, ranges, choices, duplicates,
//! unknown ids and cross-field rules, collecting every error.
//!
//! Grounding: defaults and choices mirror the existing surfaces where
//! they exist — render presets and template ids from `studio_render`,
//! caption styles/positions and ranges from `studio_subtitle`,
//! music beds and ducking defaults/ranges from `studio_native`,
//! `RenderOptions` toggles. Honesty boundary: this registry defines,
//! validates and bundles options; it does not by itself wire each one
//! into the renderer/UI. Counts in [`options_summary`] are registry
//! entries, not a claim of finished wiring.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// Value of one option. Serialises untagged (plain JSON scalar).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum OptValue {
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
}
impl OptValue {
    pub fn as_bool(&self) -> Option<bool> { if let OptValue::Bool(v) = self { Some(*v) } else { None } }
    pub fn as_i64(&self) -> Option<i64> { match self { OptValue::Int(v) => Some(*v), OptValue::Float(v) => Some(*v as i64), _ => None } }
    pub fn as_f64(&self) -> Option<f64> { match self { OptValue::Int(v) => Some(*v as f64), OptValue::Float(v) => Some(*v), _ => None } }
    pub fn as_text(&self) -> Option<&str> { if let OptValue::Text(v) = self { Some(v) } else { None } }
    pub fn kind_name(&self) -> &'static str {
        match self { OptValue::Bool(_) => "bool", OptValue::Int(_) => "int",
                     OptValue::Float(_) => "float", OptValue::Text(_) => "text" }
    }
}
impl From<bool> for OptValue { fn from(v: bool) -> Self { OptValue::Bool(v) } }
impl From<i64> for OptValue { fn from(v: i64) -> Self { OptValue::Int(v) } }
impl From<f64> for OptValue { fn from(v: f64) -> Self { OptValue::Float(v) } }
impl From<&str> for OptValue { fn from(v: &str) -> Self { OptValue::Text(v.into()) } }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OptKind { Bool, Int, Float, Choice, Text }
impl OptKind {
    pub fn name(&self) -> &'static str {
        match self { OptKind::Bool => "bool", OptKind::Int => "int", OptKind::Float => "float",
                     OptKind::Choice => "choice", OptKind::Text => "text" }
    }
}

/// One registered option. `group` is the id prefix before the first dot.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OptionDef {
    pub id: &'static str,
    pub group: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub kind: OptKind,
    pub default: OptValue,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub choices: &'static [&'static str],
    pub unit: &'static str,
    /// Hide behind an "advanced" toggle in a settings UI.
    pub advanced: bool,
    /// Never echo the value in diffs/summaries (may carry a token).
    pub sensitive: bool,
}

fn group_of(id: &'static str) -> &'static str {
    id.split('.').next().unwrap_or(id)
}
#[allow(clippy::too_many_arguments)]
fn def(id: &'static str, label: &'static str, kind: OptKind, default: OptValue,
       min: Option<f64>, max: Option<f64>, choices: &'static [&'static str],
       unit: &'static str, description: &'static str, advanced: bool, sensitive: bool) -> OptionDef {
    OptionDef { id, group: group_of(id), label, description, kind, default,
                min, max, choices, unit, advanced, sensitive }
}
fn b(id: &'static str, l: &'static str, d: bool, desc: &'static str, a: bool, s: bool) -> OptionDef {
    def(id, l, OptKind::Bool, OptValue::Bool(d), None, None, &[], "", desc, a, s)
}
#[allow(clippy::too_many_arguments)]
fn i(id: &'static str, l: &'static str, d: i64, lo: i64, hi: i64, u: &'static str,
     desc: &'static str, a: bool, s: bool) -> OptionDef {
    def(id, l, OptKind::Int, OptValue::Int(d), Some(lo as f64), Some(hi as f64), &[], u, desc, a, s)
}
#[allow(clippy::too_many_arguments)]
fn f(id: &'static str, l: &'static str, d: f64, lo: f64, hi: f64, u: &'static str,
     desc: &'static str, a: bool, s: bool) -> OptionDef {
    def(id, l, OptKind::Float, OptValue::Float(d), Some(lo), Some(hi), &[], u, desc, a, s)
}
fn c(id: &'static str, l: &'static str, d: &'static str, ch: &'static [&'static str],
     desc: &'static str, a: bool, s: bool) -> OptionDef {
    def(id, l, OptKind::Choice, OptValue::Text(d.into()), None, None, ch, "", desc, a, s)
}
fn t(id: &'static str, l: &'static str, d: &'static str, desc: &'static str, a: bool, s: bool) -> OptionDef {
    def(id, l, OptKind::Text, OptValue::Text(d.into()), None, None, &[], "", desc, a, s)
}

/// A named bundle of option values layered over the defaults.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OptionPreset {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub values: Vec<(String, OptValue)>,
}
fn preset(id: &'static str, name: &'static str, description: &'static str,
          values: Vec<(&str, OptValue)>) -> OptionPreset {
    OptionPreset { id, name, description,
                   values: values.into_iter().map(|(k, v)| (k.to_string(), v)).collect() }
}

pub type OptionMap = BTreeMap<String, OptValue>;

pub fn find_option(id: &str) -> Option<OptionDef> {
    all_options().into_iter().find(|o| o.id == id)
}
pub fn options_in_group(group: &str) -> Vec<OptionDef> {
    all_options().into_iter().filter(|o| o.group == group).collect()
}
pub fn groups() -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for o in all_options() { if !out.contains(&o.group) { out.push(o.group); } }
    out
}
pub fn count_by_group() -> BTreeMap<&'static str, usize> {
    let mut out = BTreeMap::new();
    for o in all_options() { *out.entry(o.group).or_insert(0) += 1; }
    out
}
pub fn defaults() -> OptionMap {
    all_options().into_iter().map(|o| (o.id.to_string(), o.default)).collect()
}
/// Case-insensitive search over id, label and description.
pub fn search_options(query: &str) -> Vec<OptionDef> {
    let q = query.trim().to_lowercase();
    if q.is_empty() { return all_options(); }
    all_options().into_iter().filter(|o| {
        o.id.contains(&q) || o.label.to_lowercase().contains(&q)
            || o.description.to_lowercase().contains(&q)
    }).collect()
}

fn validate_value(def: &OptionDef, value: &OptValue, errors: &mut Vec<String>) -> Option<OptValue> {
    let id = def.id;
    match def.kind {
        OptKind::Bool => match value {
            OptValue::Bool(_) => Some(value.clone()),
            _ => { errors.push(format!("{id}: expected bool, got {}", value.kind_name())); None }
        },
        OptKind::Int => match value {
            OptValue::Int(v) => {
                if let (Some(lo), Some(hi)) = (def.min, def.max) {
                    if (*v as f64) < lo || (*v as f64) > hi {
                        errors.push(format!("{id}: {v} out of range {lo}..={hi}"));
                        return None;
                    }
                }
                Some(value.clone())
            }
            _ => { errors.push(format!("{id}: expected int, got {}", value.kind_name())); None }
        },
        OptKind::Float => match value.as_f64() {
            // An int literal is accepted for a float option and coerced.
            Some(v) if matches!(value, OptValue::Int(_) | OptValue::Float(_)) => {
                if !v.is_finite() {
                    errors.push(format!("{id}: value must be finite"));
                    return None;
                }
                if let (Some(lo), Some(hi)) = (def.min, def.max) {
                    if v < lo || v > hi {
                        errors.push(format!("{id}: {v} out of range {lo}..={hi}"));
                        return None;
                    }
                }
                Some(OptValue::Float(v))
            }
            _ => { errors.push(format!("{id}: expected float, got {}", value.kind_name())); None }
        },
        OptKind::Choice => match value.as_text() {
            Some(v) if def.choices.contains(&v) => Some(value.clone()),
            Some(v) => { errors.push(format!("{id}: '{v}' is not one of {}", def.choices.join(", "))); None }
            None => { errors.push(format!("{id}: expected choice text, got {}", value.kind_name())); None }
        },
        OptKind::Text => match value.as_text() {
            Some(v) => {
                if v.chars().count() > 512 {
                    errors.push(format!("{id}: text longer than 512 characters"));
                    return None;
                }
                if v.chars().any(|ch| ch.is_control()) {
                    errors.push(format!("{id}: text contains control characters"));
                    return None;
                }
                if id.ends_with("_color") && !v.is_empty() {
                    let hex = v.strip_prefix('#').unwrap_or("");
                    if hex.len() != 6 || !hex.chars().all(|ch| ch.is_ascii_hexdigit()) {
                        errors.push(format!("{id}: colour must be #rrggbb"));
                        return None;
                    }
                }
                if id.ends_with("_url") && !v.is_empty()
                    && !v.starts_with("https://") && !v.starts_with("http://") {
                    errors.push(format!("{id}: URL must start with http:// or https://"));
                    return None;
                }
                Some(value.clone())
            }
            None => { errors.push(format!("{id}: expected text, got {}", value.kind_name())); None }
        },
    }
}

/// Validate `pairs` over the defaults. Unknown ids, duplicates, wrong
/// types, out-of-range numbers, unknown choices and cross-field rule
/// violations are all collected (not just the first). On success the
/// full merged map is returned.
pub fn validate_options(pairs: &[(String, OptValue)]) -> Result<OptionMap, Vec<String>> {
    let mut errors: Vec<String> = Vec::new();
    let mut map = defaults();
    let mut seen: Vec<&str> = Vec::new();
    for (id, value) in pairs {
        if seen.contains(&id.as_str()) {
            errors.push(format!("{id}: given more than once"));
            continue;
        }
        seen.push(id.as_str());
        match find_option(id) {
            None => errors.push(format!("{id}: unknown option")),
            Some(def) => {
                if let Some(v) = validate_value(&def, value, &mut errors) {
                    map.insert(id.clone(), v);
                }
            }
        }
    }
    if errors.is_empty() { cross_validate(&map, &mut errors); }
    if errors.is_empty() { Ok(map) } else { Err(errors) }
}

/// Validate a JSON object of option values (settings-file shape).
pub fn validate_options_json(value: &Value) -> Result<OptionMap, Vec<String>> {
    let Some(obj) = value.as_object() else {
        return Err(vec!["options must be a JSON object".to_string()]);
    };
    let mut pairs: Vec<(String, OptValue)> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    for (k, v) in obj {
        match serde_json::from_value::<OptValue>(v.clone()) {
            Ok(parsed) => pairs.push((k.clone(), parsed)),
            Err(_) => errors.push(format!("{k}: value must be a bool, number or string")),
        }
    }
    if !errors.is_empty() { return Err(errors); }
    validate_options(&pairs)
}

/// Apply a preset, then caller overrides, with full validation.
pub fn apply_preset(preset_id: &str, overrides: &[(String, OptValue)])
    -> Result<OptionMap, Vec<String>>
{
    let Some(p) = presets().into_iter().find(|p| p.id == preset_id) else {
        return Err(vec![format!("unknown preset '{preset_id}'")]);
    };
    // Overrides win over preset values without counting as duplicates.
    let mut pairs: Vec<(String, OptValue)> = p.values.into_iter()
        .filter(|(k, _)| !overrides.iter().any(|(ok, _)| ok == k)).collect();
    pairs.extend(overrides.iter().cloned());
    validate_options(&pairs)
}

/// Entries that differ from the defaults; sensitive values are redacted.
pub fn diff_from_defaults(map: &OptionMap) -> Vec<(String, OptValue)> {
    let base = defaults();
    map.iter().filter(|(k, v)| base.get(*k) != Some(*v)).map(|(k, v)| {
        let redacted = find_option(k).map(|d| d.sensitive).unwrap_or(false);
        (k.clone(), if redacted { OptValue::Text("<redacted>".into()) } else { v.clone() })
    }).collect()
}

/// JSON schema-ish inventory for a settings UI / agent tool.
pub fn schema_json() -> Value {
    json!({
        "groups": groups(),
        "option_count": all_options().len(),
        "options": all_options().iter().map(|o| json!({
            "id": o.id, "group": o.group, "label": o.label,
            "description": o.description, "kind": o.kind.name(),
            "default": o.default, "min": o.min, "max": o.max,
            "choices": o.choices, "unit": o.unit,
            "advanced": o.advanced, "sensitive": o.sensitive,
        })).collect::<Vec<_>>(),
        "presets": presets().iter().map(|p| json!({
            "id": p.id, "name": p.name, "description": p.description,
            "sets": p.values.len(),
        })).collect::<Vec<_>>(),
    })
}

/// Honest counts: registry entries and presets defined here. This does
/// not claim every option is already consumed by a UI or engine path.
pub fn options_summary() -> Value {
    let all = all_options();
    json!({
        "option_count": all.len(),
        "by_group": count_by_group(),
        "advanced": all.iter().filter(|o| o.advanced).count(),
        "sensitive": all.iter().filter(|o| o.sensitive).count(),
        "presets": presets().iter().map(|p| p.id).collect::<Vec<_>>(),
        "note": "typed registry + presets + validation; wiring each option into its UI/engine consumer is separate work",
    })
}

fn get_bool(map: &OptionMap, id: &str) -> bool {
    map.get(id).and_then(OptValue::as_bool).unwrap_or(false)
}
fn get_text<'a>(map: &'a OptionMap, id: &str) -> &'a str {
    map.get(id).and_then(OptValue::as_text).unwrap_or("")
}
fn get_f64(map: &OptionMap, id: &str) -> f64 {
    map.get(id).and_then(OptValue::as_f64).unwrap_or(0.0)
}
fn get_i64(map: &OptionMap, id: &str) -> i64 {
    map.get(id).and_then(OptValue::as_i64).unwrap_or(0)
}

/// Every registered option, grouped in declaration order.
pub fn all_options() -> Vec<OptionDef> {
    vec![
    t("studio.default_project_name", "Default project name", "Untitled project", "Name given to a new studio project", false, false),
    b("studio.autosave", "Autosave", true, "Save the project automatically at the autosave interval", false, false),
    i("studio.autosave_interval_s", "Autosave interval", 60, 5, 3600, "s", "Seconds between autosaves when autosave is on", false, false),
    i("studio.recent_projects_limit", "Recent projects shown", 12, 0, 100, "", "How many recent projects the studio lists", false, false),
    i("studio.undo_depth", "Undo depth", 100, 0, 1000, "steps", "Maximum undo steps kept per project", false, false),
    b("studio.confirm_delete", "Confirm before delete", true, "Ask before deleting scenes or assets", false, false),
    b("studio.open_last_project", "Reopen last project", false, "Open the most recent project on studio start", false, false),
    c("studio.preview_quality", "Preview quality", "balanced", &["draft", "balanced", "full"], "Quality of the in-studio preview render", false, false),
    f("studio.preview_scale", "Preview scale", 0.5, 0.1, 1.0, "x", "Preview resolution as a fraction of output size", false, false),
    i("studio.thumbnail_size_px", "Thumbnail size", 320, 64, 1920, "px", "Width of generated project thumbnails", false, false),
    b("studio.waveform_enabled", "Show audio waveform", true, "Draw the audio waveform on the timeline", false, false),
    i("studio.waveform_height_px", "Waveform height", 64, 16, 256, "px", "Timeline waveform height", false, false),
    f("studio.timeline_zoom", "Timeline zoom", 1.0, 0.1, 20.0, "x", "Initial timeline zoom factor", false, false),
    b("studio.snap_enabled", "Snap to edges", true, "Snap dragged clips to neighbouring edges", false, false),
    i("studio.snap_threshold_ms", "Snap threshold", 120, 0, 2000, "ms", "Distance within which snapping engages", false, false),
    b("studio.ripple_edit", "Ripple edit", false, "Shift later scenes when a scene duration changes", false, false),
    b("studio.linked_selection", "Linked selection", true, "Select a scene's audio and captions together", false, false),
    b("studio.show_safe_margins", "Show safe margins", true, "Overlay title-safe and caption-safe guides", false, false),
    b("studio.show_grid", "Show grid", false, "Overlay a composition grid on the preview", false, false),
    i("studio.grid_size_px", "Grid size", 64, 8, 512, "px", "Composition grid cell size", false, false),
    c("studio.content_language", "Content language", "en", &["en", "fa", "ps", "ar", "ur"], "Default language for captions and voiceover text", false, false),
    c("studio.theme", "Studio theme", "dark", &["dark", "light", "system"], "Studio colour theme", false, false),
    t("studio.accent_color", "Accent color", "#3b82f6", "Studio accent colour as #rrggbb", false, false),
    b("studio.reduce_motion", "Reduce motion", false, "Disable non-essential studio animations", false, false),
    c("render.preset_id", "Render preset", "youtube-1080", &["youtube-1080", "youtube-720", "shorts-1080", "reels-1080", "square-1080", "portrait-4x5", "shorts-540", "story-720", "square-540", "wide-854", "cinema-2560", "portrait-3x4", "draft-wide-640"], "Named size/fps/bitrate preset from studio_render", false, false),
    i("render.width", "Width", 1920, 16, 7680, "px", "Output width; most codecs need an even value", false, false),
    i("render.height", "Height", 1080, 16, 4320, "px", "Output height; most codecs need an even value", false, false),
    i("render.fps", "Frame rate", 30, 1, 120, "fps", "Output frames per second", false, false),
    i("render.video_bitrate_kbps", "Video bitrate", 8000, 100, 200000, "kbps", "Target video bitrate", false, false),
    i("render.audio_bitrate_kbps", "Audio bitrate", 160, 32, 512, "kbps", "Target audio bitrate", false, false),
    c("render.video_codec", "Video codec", "h264", &["h264", "h265", "vp9", "av1"], "Output video codec (engine-encoded)", false, false),
    c("render.container", "Container", "mp4", &["mp4", "mov", "webm", "mkv"], "Output container format", false, false),
    i("render.crf", "Quality (CRF)", 20, 0, 51, "", "Constant-quality factor; lower is better quality", true, false),
    i("render.keyframe_interval_s", "Keyframe interval", 2, 1, 30, "s", "Seconds between keyframes", true, false),
    i("render.b_frames", "B-frames", 2, 0, 16, "", "Consecutive B-frames allowed by the encoder", true, false),
    c("render.pixel_format", "Pixel format", "yuv420p", &["yuv420p", "yuv422p", "yuv444p", "nv12"], "Encoded pixel format", true, false),
    c("render.color_space", "Colour space", "bt709", &["bt709", "bt601", "bt2020", "srgb"], "Output colour space tag", true, false),
    b("render.hdr", "HDR output", false, "Request HDR encoding where the engine supports it", true, false),
    b("render.two_pass", "Two-pass encode", false, "Analyse first, then encode (slower, steadier bitrate)", true, false),
    c("render.hardware_accel", "Hardware acceleration", "auto", &["auto", "off", "nvenc", "qsv", "videotoolbox", "vaapi"], "Encoder acceleration; auto falls back to software", false, false),
    i("render.encoder_threads", "Encoder threads", 0, 0, 64, "", "Encoder threads; 0 lets the engine decide", true, false),
    i("render.queue_parallel_jobs", "Parallel render jobs", 1, 1, 8, "jobs", "Renders allowed to run at the same time", false, false),
    c("render.overwrite_policy", "Overwrite policy", "ask", &["ask", "overwrite", "skip", "rename"], "What to do when the output file exists", false, false),
    t("render.filename_pattern", "Filename pattern", "{project}-{preset}", "Output filename pattern with {project} and {preset}", false, false),
    b("render.burn_captions", "Burn captions in", true, "Rasterise captions into the frames (libass engine)", false, false),
    b("render.keep_soft_subtitles", "Keep soft subtitles", true, "Also mux a selectable subtitle track", false, false),
    b("render.title_cards", "Title cards", true, "Draw scene title-card text", false, false),
    b("render.faststart", "Faststart (moov first)", true, "Move the MP4 index to the front for web playback", false, false),
    i("audio.sample_rate_hz", "Sample rate", 48000, 8000, 192000, "Hz", "Output audio sample rate", false, false),
    c("audio.channels", "Channels", "stereo", &["mono", "stereo"], "Output channel layout", false, false),
    f("audio.loudness_target_lufs", "Loudness target", -14.0, -40.0, -5.0, "LUFS", "Integrated loudness target for normalization", false, false),
    f("audio.true_peak_ceiling_dbtp", "True-peak ceiling", -1.0, -12.0, 0.0, "dBTP", "Maximum true peak after limiting", false, false),
    b("audio.normalize_loudness", "Normalize loudness", true, "Bring the mix to the loudness target", false, false),
    b("audio.limiter_enabled", "Limiter", true, "Limit peaks to the true-peak ceiling", false, false),
    c("audio.music_bed", "Music bed", "none", &["none", "calm-pad", "bright-pad", "deep-pad"], "Native synthesized music bed, or none", false, false),
    f("audio.music_gain_db", "Music gain", -14.0, -40.0, 0.0, "dB", "Music level with no voice present", false, false),
    b("audio.duck_enabled", "Duck music under voice", true, "Lower music automatically while voice speaks", false, false),
    f("audio.duck_db", "Duck amount", 9.0, 0.0, 24.0, "dB", "Extra music attenuation while voice is present", false, false),
    f("audio.duck_threshold_dbfs", "Duck threshold", -38.0, -70.0, -10.0, "dBFS", "Voice level that counts as speaking", true, false),
    f("audio.duck_attack_s", "Duck attack", 0.03, 0.0, 5.0, "s", "How fast music dips when voice starts", true, false),
    f("audio.duck_release_s", "Duck release", 0.35, 0.0, 5.0, "s", "How slowly music returns after voice", true, false),
    f("audio.fade_in_s", "Fade in", 0.4, 0.0, 10.0, "s", "Audio fade-in at the start", false, false),
    f("audio.fade_out_s", "Fade out", 0.8, 0.0, 10.0, "s", "Audio fade-out at the end", false, false),
    f("audio.voice_gain_db", "Voice gain", 0.0, -24.0, 24.0, "dB", "Voice track gain before mixing", false, false),
    b("audio.de_ess_enabled", "De-ess", false, "Reduce harsh sibilance in the voice", false, false),
    c("audio.eq_preset", "EQ preset", "flat", &["flat", "voice-clarity", "warm", "bright", "podcast"], "Voice equalisation preset", false, false),
    b("audio.noise_reduction", "Noise reduction", false, "Reduce steady background noise in recordings", false, false),
    b("audio.silence_trim", "Trim silence", true, "Trim long silent gaps from voice audio", false, false),
    f("audio.silence_threshold_dbfs", "Silence threshold", -45.0, -80.0, -20.0, "dBFS", "Level below which audio counts as silence", true, false),
    c("audio.tts_provider", "Voice provider", "auto", &["auto", "piper", "espeak", "flite", "none"], "Local text-to-speech engine preference", false, false),
    f("audio.tts_rate", "Voice rate", 1.0, 0.5, 2.0, "x", "Speech speed multiplier", false, false),
    f("audio.tts_pitch", "Voice pitch", 1.0, 0.5, 2.0, "x", "Speech pitch multiplier", false, false),
    b("captions.enabled", "Captions enabled", true, "Produce captions for the project", false, false),
    c("captions.style_id", "Caption style", "classic", &["classic", "bold-yellow", "boxed-news", "minimal", "large-accessible", "top-banner", "center-quote", "corner-tag", "karaoke-pop", "neon-glow", "serif-elegant", "highlighter", "documentary-lower", "kids-bubble"], "Named caption style from studio_subtitle", false, false),
    c("captions.position", "Caption position", "bottom-center", &["bottom-left", "bottom-center", "bottom-right", "middle-left", "middle-center", "middle-right", "top-left", "top-center", "top-right"], "Where captions sit in the frame", false, false),
    t("captions.font_name", "Caption font", "DejaVu Sans", "Caption font family name", false, false),
    f("captions.font_size_scale", "Font size scale", 1.0, 0.5, 2.5, "x", "Multiplier on the preset-derived caption size", false, false),
    t("captions.primary_color", "Text color", "#ffffff", "Caption text colour as #rrggbb", false, false),
    t("captions.outline_color", "Outline color", "#000000", "Caption outline colour as #rrggbb", false, false),
    t("captions.back_color", "Box color", "#000000", "Caption box/shadow colour as #rrggbb", false, false),
    i("captions.back_alpha", "Box transparency", 100, 0, 255, "", "Box alpha: 0 opaque, 255 transparent (ASS convention)", false, false),
    b("captions.bold", "Bold", true, "Bold caption text", false, false),
    b("captions.italic", "Italic", false, "Italic caption text", false, false),
    b("captions.uppercase", "Uppercase", false, "Force caption text to uppercase", false, false),
    i("captions.outline_width", "Outline width", 2, 0, 12, "px", "Caption outline thickness", false, false),
    i("captions.shadow", "Shadow", 1, 0, 8, "px", "Caption shadow offset", false, false),
    b("captions.boxed", "Boxed background", false, "Draw a filled box behind captions", false, false),
    b("captions.karaoke", "Karaoke word timing", false, "Highlight each word as it is spoken (needs burn-in)", false, false),
    f("captions.margin_v_fraction", "Vertical margin", 0.0625, 0.0, 0.45, "x", "Vertical margin as a fraction of frame height", false, false),
    i("captions.margin_h_px", "Horizontal margin", 24, 0, 400, "px", "Horizontal caption margin", false, false),
    i("captions.max_chars_per_line", "Max characters per line", 42, 10, 120, "chars", "Longest caption line before wrapping", false, false),
    i("captions.max_lines", "Max lines", 2, 1, 4, "lines", "Most lines shown in one cue", false, false),
    f("captions.max_cps", "Max reading speed", 20.0, 5.0, 60.0, "chars/s", "Fastest caption reading speed allowed", false, false),
    i("captions.min_cue_ms", "Minimum cue time", 800, 100, 10000, "ms", "Shortest time a cue stays on screen", false, false),
    i("captions.max_cue_ms", "Maximum cue time", 7000, 500, 30000, "ms", "Longest time a cue stays on screen", false, false),
    c("captions.language", "Caption language", "en", &["en", "fa", "ps", "ar", "ur"], "Language of the caption text", false, false),
    c("templates.template_id", "Template", "news", &["news", "tutorial", "promo", "explainer", "product-demo", "social-short", "quote", "listicle", "announcement", "interview", "documentary", "sports-highlight", "cooking-recipe", "travel-guide", "business-pitch", "lyric-video", "real-estate", "fitness-workout", "kids-lesson", "weather-update", "review-testimonial", "event-countdown", "podcast-clip", "language-lesson", "charity-appeal", "health-tips", "history-story", "tech-review"], "Studio template from studio_render (28 kinds)", false, false),
    b("templates.auto_apply", "Auto-apply template", false, "Apply the template's preset and caption style on select", false, false),
    b("templates.aspect_lock", "Lock aspect ratio", true, "Keep the template aspect when resizing scenes", false, false),
    i("templates.scene_count_target", "Target scene count", 6, 1, 100, "scenes", "Scenes the template plan aims for", false, false),
    f("templates.scene_duration_s", "Default scene duration", 5.0, 0.5, 120.0, "s", "Default seconds per scene", false, false),
    c("templates.transition", "Scene transition", "fade", &["none", "cut", "fade", "slide", "zoom"], "Transition between scenes", false, false),
    i("templates.transition_ms", "Transition length", 400, 0, 5000, "ms", "Transition duration", false, false),
    f("templates.title_size_scale", "Title size scale", 1.0, 0.5, 3.0, "x", "Multiplier on template title size", false, false),
    b("templates.poster_enabled", "Generate poster", true, "Generate a poster/thumbnail image", false, false),
    c("templates.poster_variant", "Poster variant", "title-top", &["title-top", "title-bottom", "title-center", "no-title"], "Poster layout variant", false, false),
    c("templates.gallery_sort", "Gallery sort", "name", &["name", "category", "recent"], "Template gallery ordering", false, false),
    c("templates.gallery_filter", "Gallery filter", "all", &["all", "news", "education", "social", "business"], "Template gallery category filter", false, false),
    b("templates.show_preview", "Show template preview", true, "Show a preview before applying a template", false, false),
    b("templates.preview_autoplay", "Autoplay previews", false, "Play template previews automatically", false, false),
    b("templates.intro_enabled", "Intro card", true, "Include the template intro title card", false, false),
    b("templates.outro_enabled", "Outro card", true, "Include the template outro title card", false, false),
    b("templates.logo_enabled", "Logo overlay", false, "Overlay a logo on rendered frames", false, false),
    c("templates.logo_position", "Logo position", "top-right", &["top-left", "top-right", "bottom-left", "bottom-right"], "Corner for the logo overlay", false, false),
    f("templates.logo_opacity", "Logo opacity", 0.9, 0.0, 1.0, "x", "Logo overlay opacity", false, false),
    t("templates.watermark_text", "Watermark text", "", "Optional watermark text; empty means none", false, false),
    t("templates.brand_color", "Brand color", "#0b1e3a", "Template brand colour as #rrggbb", false, false),
    b("templates.lower_third", "Lower-third names", false, "Show name/title lower thirds", false, false),
    b("templates.chapter_markers", "Chapter markers", false, "Emit chapter markers per scene", false, false),
    b("templates.thumbnail_text", "Text on thumbnail", true, "Draw the title text on the poster/thumbnail", false, false),
    b("qc.enabled", "QC enabled", true, "Run quality checks on rendered output", false, false),
    b("qc.strict", "Strict mode", false, "Treat warnings as failures", false, false),
    b("qc.block_publish_on_fail", "Block publish on QC fail", true, "Refuse to mark output ready when QC fails", false, false),
    b("qc.check_container", "Check container", true, "Verify dimensions, aspect, codecs and bitrate", false, false),
    b("qc.check_captions", "Check captions", true, "Verify caption coverage and reading speed", false, false),
    b("qc.check_audio", "Check audio", true, "Verify audio presence, levels and silence", false, false),
    b("qc.check_frames", "Check frames", true, "Verify frames for black/frozen sections", false, false),
    b("qc.check_loudness", "Check loudness", true, "Verify loudness against the target", false, false),
    b("qc.check_black_frames", "Check black frames", true, "Flag long black sections", false, false),
    b("qc.check_silence", "Check silence", true, "Flag long silent sections", false, false),
    b("qc.check_freeze", "Check frozen frames", true, "Flag frozen picture sections", false, false),
    f("qc.max_black_s", "Max black section", 2.0, 0.0, 60.0, "s", "Longest allowed black section", false, false),
    f("qc.max_silence_s", "Max silence", 3.0, 0.0, 60.0, "s", "Longest allowed silent section", false, false),
    f("qc.max_freeze_s", "Max frozen section", 4.0, 0.0, 60.0, "s", "Longest allowed frozen section", false, false),
    f("qc.loudness_tolerance_lu", "Loudness tolerance", 1.0, 0.0, 10.0, "LU", "Allowed distance from the loudness target", false, false),
    f("qc.max_true_peak_dbtp", "Max true peak", -1.0, -12.0, 0.0, "dBTP", "Highest true peak QC accepts", false, false),
    f("qc.min_caption_coverage", "Min caption coverage", 0.8, 0.0, 1.0, "x", "Fraction of speech time captions must cover", false, false),
    f("qc.max_cps", "Max caption speed", 25.0, 5.0, 60.0, "chars/s", "Fastest caption speed QC accepts", false, false),
    i("qc.sample_frames", "Frames sampled", 24, 1, 1000, "frames", "Frames sampled for picture checks", false, false),
    c("qc.report_format", "Report format", "json", &["json", "text", "both"], "QC report output format", false, false),
    b("qc.save_report", "Save QC report", true, "Write the QC report beside the output", false, false),
    b("qc.poster_required", "Poster required", false, "Fail QC when no poster was generated", false, false),
    b("qc.metadata_required", "Metadata required", false, "Fail QC when title/description metadata is missing", false, false),
    i("qc.duration_drift_ms", "Max duration drift", 500, 0, 10000, "ms", "Allowed difference between planned and rendered duration", false, false),
    ]
}

/// Bundled media presets. Every preset is validated by the tests.
pub fn presets() -> Vec<OptionPreset> {
    vec![
        preset("youtube-news", "YouTube news", "16:9 news report with boxed captions and strict QC", vec![
            ("templates.template_id", "news".into()),
            ("render.preset_id", "youtube-1080".into()),
            ("captions.style_id", "boxed-news".into()),
            ("audio.music_bed", "calm-pad".into()),
            ("qc.strict", true.into()),
        ]),
        preset("vertical-short", "Vertical short", "9:16 short with large uppercase karaoke captions", vec![
            ("templates.template_id", "social-short".into()),
            ("render.preset_id", "shorts-1080".into()),
            ("render.width", 1080i64.into()), ("render.height", 1920i64.into()),
            ("captions.style_id", "karaoke-pop".into()),
            ("captions.karaoke", true.into()), ("captions.uppercase", true.into()),
            ("captions.margin_v_fraction", 0.14.into()),
            ("audio.music_bed", "bright-pad".into()),
        ]),
        preset("accessible", "Accessible", "Large high-contrast captions, slower reading speed, strict caption QC", vec![
            ("captions.style_id", "large-accessible".into()),
            ("captions.font_size_scale", 1.6.into()),
            ("captions.max_cps", 15.0.into()),
            ("qc.min_caption_coverage", 0.95.into()),
            ("qc.max_cps", 17.0.into()),
            ("studio.reduce_motion", true.into()),
        ]),
        preset("draft-fast", "Draft (fast)", "Small fast preview render, QC advisory only", vec![
            ("render.preset_id", "shorts-540".into()),
            ("render.width", 540i64.into()), ("render.height", 960i64.into()),
            ("render.fps", 24i64.into()),
            ("render.video_bitrate_kbps", 1400i64.into()),
            ("qc.block_publish_on_fail", false.into()),
            ("studio.preview_quality", "draft".into()),
        ]),
        preset("podcast-clip", "Podcast clip", "Square clip, voice-first audio, minimal captions", vec![
            ("templates.template_id", "podcast-clip".into()),
            ("render.preset_id", "square-1080".into()),
            ("render.width", 1080i64.into()), ("render.height", 1080i64.into()),
            ("captions.style_id", "minimal".into()),
            ("audio.eq_preset", "podcast".into()),
            ("audio.de_ess_enabled", true.into()),
            ("audio.loudness_target_lufs", (-16.0).into()),
        ]),
        preset("documentary", "Documentary", "Serif captions, deep music bed, gentle ducking, chapter markers", vec![
            ("templates.template_id", "documentary".into()),
            ("captions.style_id", "serif-elegant".into()),
            ("audio.music_bed", "deep-pad".into()),
            ("audio.duck_db", 6.0.into()),
            ("templates.chapter_markers", true.into()),
            ("render.two_pass", true.into()),
        ]),
        preset("low-bandwidth", "Low bandwidth", "480p small file for slow connections", vec![
            ("render.preset_id", "wide-854".into()),
            ("render.width", 854i64.into()), ("render.height", 480i64.into()),
            ("render.video_bitrate_kbps", 2000i64.into()),
            ("render.audio_bitrate_kbps", 96i64.into()),
            ("render.crf", 26i64.into()),
        ]),
        preset("silent-autoplay", "Silent autoplay", "Boxed burned captions carry the message with sound off", vec![
            ("captions.style_id", "boxed-news".into()),
            ("captions.boxed", true.into()),
            ("render.burn_captions", true.into()),
            ("audio.music_bed", "none".into()),
            ("templates.thumbnail_text", true.into()),
        ]),
    ]
}

fn cross_validate(map: &OptionMap, errors: &mut Vec<String>) {
    // Codec-friendly dimensions.
    for id in ["render.width", "render.height"] {
        if get_i64(map, id) % 2 != 0
            && matches!(get_text(map, "render.video_codec"), "h264" | "h265") {
            errors.push(format!("{id}: must be even for {} encoding",
                                get_text(map, "render.video_codec")));
        }
    }
    if get_bool(map, "captions.karaoke") && !get_bool(map, "render.burn_captions") {
        errors.push("captions.karaoke: word timing needs render.burn_captions".into());
    }
    if get_bool(map, "captions.enabled")
        && !get_bool(map, "render.burn_captions")
        && !get_bool(map, "render.keep_soft_subtitles") {
        errors.push("captions.enabled: captions would go nowhere; enable burn-in or soft subtitles".into());
    }
    if get_text(map, "audio.music_bed") != "none" && !get_bool(map, "audio.duck_enabled") {
        errors.push("audio.music_bed: a music bed needs audio.duck_enabled so voice stays clear".into());
    }
    if get_f64(map, "audio.loudness_target_lufs") > -5.0
        && get_f64(map, "audio.true_peak_ceiling_dbtp") > -1.0 {
        errors.push("audio.loudness_target_lufs: very loud target needs a true-peak ceiling of -1 dBTP or lower".into());
    }
    if get_i64(map, "captions.min_cue_ms") > get_i64(map, "captions.max_cue_ms") {
        errors.push("captions.min_cue_ms: must not exceed captions.max_cue_ms".into());
    }
    if get_bool(map, "qc.strict") && !get_bool(map, "qc.enabled") {
        errors.push("qc.strict: strict mode needs qc.enabled".into());
    }
    if get_bool(map, "qc.block_publish_on_fail") && !get_bool(map, "qc.enabled") {
        errors.push("qc.block_publish_on_fail: blocking needs qc.enabled".into());
    }
    if get_bool(map, "templates.logo_enabled") && get_f64(map, "templates.logo_opacity") <= 0.0 {
        errors.push("templates.logo_opacity: an enabled logo needs opacity above 0".into());
    }
    if get_text(map, "render.container") == "webm"
        && !matches!(get_text(map, "render.video_codec"), "vp9" | "av1") {
        errors.push("render.video_codec: webm container needs vp9 or av1".into());
    }
    if get_bool(map, "render.hdr")
        && !matches!(get_text(map, "render.video_codec"), "h265" | "av1") {
        errors.push("render.hdr: HDR needs h265 or av1".into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(v: Vec<(&str, OptValue)>) -> Vec<(String, OptValue)> {
        v.into_iter().map(|(k, x)| (k.to_string(), x)).collect()
    }

    #[test]
    fn registry_shape_is_exact() {
        let all = all_options();
        assert_eq!(all.len(), 144);
        for (group, count) in count_by_group() {
            assert_eq!(count, 24, "group {group}");
        }
        assert_eq!(groups().len(), 6);
        // Unique ids, group matches prefix, defaults inside their own rules.
        let mut ids: Vec<&str> = all.iter().map(|o| o.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), all.len(), "duplicate option ids");
        for o in &all {
            assert_eq!(o.group, o.id.split('.').next().unwrap(), "{}", o.id);
            assert!(!o.label.is_empty() && !o.description.is_empty(), "{}", o.id);
            let mut errors = Vec::new();
            assert!(validate_value(o, &o.default, &mut errors).is_some(),
                    "{} default invalid: {errors:?}", o.id);
        }
        // The full default map passes cross-field validation.
        assert!(validate_options(&[]).is_ok());
        assert_eq!(defaults().len(), 144);
    }

    #[test]
    fn validation_collects_every_error() {
        let errors = validate_options(&pairs(vec![
            ("nope.missing", true.into()),
            ("studio.autosave", OptValue::Text("wrong type".into())),
        ])).unwrap_err();
        assert_eq!(errors.len(), 2, "{errors:?}");
        // Duplicate ids are refused.
        let dup = validate_options(&pairs(vec![
            ("studio.autosave", true.into()), ("studio.autosave", false.into()),
        ])).unwrap_err();
        assert!(dup.iter().any(|e| e.contains("more than once")), "{dup:?}");
    }

    #[test]
    fn presets_all_validate_and_apply() {
        assert_eq!(presets().len(), 8);
        for p in presets() {
            let map = apply_preset(p.id, &[])
                .unwrap_or_else(|e| panic!("preset {} invalid: {e:?}", p.id));
            assert_eq!(map.len(), 144);
            for (k, v) in &p.values {
                // Float presets may be stored coerced; compare loosely there.
                let got = &map[k];
                assert!(got == v || got.as_f64() == v.as_f64(),
                        "preset {} key {k}: {got:?} != {v:?}", p.id);
            }
        }
        assert!(apply_preset("no-such-preset", &[]).is_err());
    }

    #[test]
    fn json_search_schema_and_summary() {
        let map = validate_options_json(&serde_json::json!({ "studio.autosave": false }))
            .expect("json options");
        assert_eq!(map["studio.autosave"].as_bool(), Some(false));
        assert!(validate_options_json(&serde_json::json!([1, 2])).is_err());
        assert!(validate_options_json(&serde_json::json!({ "studio.autosave": [1] })).is_err());
        assert!(!search_options("studio").is_empty());
        assert_eq!(search_options("").len(), 144);
        let schema = schema_json();
        assert_eq!(schema["option_count"], 144);
        assert_eq!(schema["options"].as_array().unwrap().len(), 144);
        let summary = options_summary();
        assert_eq!(summary["option_count"], 144);
        assert_eq!(summary["presets"].as_array().unwrap().len(), 8);
    }

    #[test]
    fn diff_reports_only_changes() {
        assert!(diff_from_defaults(&defaults()).is_empty());
        let map = validate_options(&pairs(vec![("studio.autosave", false.into())])).unwrap();
        let diff = diff_from_defaults(&map);
        assert_eq!(diff.len(), 1);
        assert_eq!(diff[0].0, "studio.autosave");
    }

    #[test]
    fn media_specific_validation() {
        // Out of range, bad choice, bad colour, odd width for h264,
        // karaoke without burn-in, webm with h264.
        for (id, value, needle) in [
            ("render.fps", OptValue::Int(0), "out of range"),
            ("render.preset_id", OptValue::Text("nope".into()), "is not one of"),
            ("captions.primary_color", OptValue::Text("red".into()), "#rrggbb"),
            ("render.width", OptValue::Int(1919), "must be even"),
        ] {
            let errors = validate_options(&pairs(vec![(id, value)])).unwrap_err();
            assert!(errors.iter().any(|e| e.contains(needle)), "{id}: {errors:?}");
        }
        let errors = validate_options(&pairs(vec![
            ("captions.karaoke", true.into()),
            ("render.burn_captions", false.into()),
        ])).unwrap_err();
        assert!(errors.iter().any(|e| e.contains("burn_captions")), "{errors:?}");
        let errors = validate_options(&pairs(vec![
            ("render.container", "webm".into()),
        ])).unwrap_err();
        assert!(errors.iter().any(|e| e.contains("vp9")), "{errors:?}");
        // Int literal coerces for a float option.
        let map = validate_options(&pairs(vec![
            ("audio.duck_db", OptValue::Int(12)),
        ])).unwrap();
        assert_eq!(map["audio.duck_db"], OptValue::Float(12.0));
        // Preset override wins over the preset value.
        let map = apply_preset("vertical-short",
            &pairs(vec![("captions.uppercase", false.into())])).unwrap();
        assert_eq!(map["captions.uppercase"].as_bool(), Some(false));
        assert_eq!(map["render.width"].as_i64(), Some(1080));
    }

}
