//! `ali-studio/overlay` — text overlay via **direct ffmpeg `drawtext`**.
//!
//! The ffmpeg-skill equivalent is `overlay.py --text "..."`, which also uses
//! drawtext internally. This driver calls ffmpeg directly so the filter graph
//! is explicit and testable here; the mapping to overlay.py flags is in
//! `DRIVERS.md` (position / font / size / start / end / fade / opacity).
//!
//! Font check (before any encode): the font file must exist. Resolution:
//! explicit `--font-file` first, else `fc-list` lookup of the named family
//! (when fontconfig exists), else the bundled Liberation Sans
//! (`assets/LiberationSans-Regular.ttf`, materialised to a temp file),
//! else system fonts per platform. The bundled font makes the default
//! resolve on Windows/macOS too, where /usr/share/fonts does not exist.
//!
//! Positions (named, margin 24 px, same names as overlay.py):
//! top-left / top / top-right / left / center / right /
//! bottom-left / bottom / bottom-right, plus explicit `"X,Y"`.
//! Opacity is applied with `drawtext` alpha via `fontcolor=...@opacity`
//! (0.0–1.0, validated). Fade in/out uses `alpha='if(lt(t,start),0,
//! if(lt(t,start+fade), (t-start)/fade, if(lt(t,end-fade),1,
//! if(lt(t,end),(end-t)/fade,0))))'` — only when start/end are given.
//!
//! JSON output contract: same shape as caption (tool/status/output/verified/
//! probe.duration_s), plus `text` (verbatim) and `position`.
//! `verified` is true only when ffprobe measures the output duration within
//! 0.15 s of the input — overlay never changes duration — and the output
//! file is non-empty. Placement itself cannot be measured by a tool
//! (mcp-tools.json: "requires visual verification (look)").

use crate::driver_common::{
    check_input_output, ffprobe_duration, json_string, run_with_timeout, DriverError,
};
use std::path::{Path, PathBuf};

pub const DEFAULT_FONT: &str = "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf";

/// Bundled Liberation Sans (same asset frameio/scene3d embed), so
/// the default font resolves on every platform — Windows has no
/// /usr/share/fonts and no fc-list (CI wave-17 root cause).
const BUNDLED_FONT: &[u8] = include_bytes!("../../assets/LiberationSans-Regular.ttf");

/// Materialise the bundled font under the temp dir (drawtext needs
/// a real file path). Written once; size-checked on reuse.
fn bundled_font_path() -> Result<PathBuf, DriverError> {
    let dir = std::env::temp_dir().join("ali-studio-fonts");
    std::fs::create_dir_all(&dir).map_err(|e| {
        DriverError::MissingTool(format!("cannot create font cache {}: {e}", dir.display()))
    })?;
    let path = dir.join("LiberationSans-Regular.ttf");
    let fresh = std::fs::metadata(&path)
        .map(|m| m.len() == BUNDLED_FONT.len() as u64)
        .unwrap_or(false);
    if !fresh {
        // Write beside then rename so a parallel process never
        // reads a half-written font.
        let tmp = dir.join(format!(".LiberationSans-{}.tmp", std::process::id()));
        std::fs::write(&tmp, BUNDLED_FONT).map_err(|e| {
            DriverError::MissingTool(format!("cannot write bundled font {}: {e}", tmp.display()))
        })?;
        if std::fs::rename(&tmp, &path).is_err() && !path.is_file() {
            let _ = std::fs::remove_file(&tmp);
            return Err(DriverError::MissingTool(format!(
                "cannot install bundled font at {}",
                path.display()
            )));
        }
        let _ = std::fs::remove_file(&tmp);
    }
    Ok(path)
}

/// System font candidates after the bundled font, per platform.
const SYSTEM_FONT_CANDIDATES: &[&str] = &[
    DEFAULT_FONT,
    "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
    "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
    "C:\\Windows\\Fonts\\arial.ttf",
    "C:\\Windows\\Fonts\\segoeui.ttf",
    "/System/Library/Fonts/Supplemental/Arial.ttf",
    "/Library/Fonts/Arial.ttf",
];

/// Resolve a font: explicit file > fc-list family lookup (when
/// fontconfig exists) > bundled Liberation Sans > system fonts.
/// The bundled font makes the default resolve everywhere.
pub fn resolve_font(font_file: Option<&Path>, font_family: Option<&str>) -> Result<PathBuf, DriverError> {
    if let Some(f) = font_file {
        if f.is_file() {
            return Ok(f.to_path_buf());
        }
        return Err(DriverError::Input(format!(
            "font file not found: {}",
            f.display()
        )));
    }
    if let Some(family) = font_family {
        // fc-list is absent on Windows/macOS runners; a failed
        // spawn or empty lookup degrades to the bundled font
        // instead of failing the overlay.
        if let Ok((code, stdout, _)) = run_with_timeout(
            "fc-list",
            &[format!(":family={family}"), "file".into()],
            None,
            10,
            None,
        ) {
            if code == 0 {
                if let Some(first) = stdout.lines().next() {
                    let p = first.split(':').next().unwrap_or("").trim();
                    if !p.is_empty() && Path::new(p).is_file() {
                        return Ok(PathBuf::from(p));
                    }
                }
            }
        }
    }
    if let Ok(path) = bundled_font_path() {
        return Ok(path);
    }
    for candidate in SYSTEM_FONT_CANDIDATES {
        let path = PathBuf::from(candidate);
        if path.is_file() {
            return Ok(path);
        }
    }
    Err(DriverError::MissingTool(
        "no font found: bundled font could not be materialised and no system font exists".into(),
    ))
}

/// Named position -> drawtext x/y expressions (margin in px).
pub fn position_xy(position: &str, margin: i64) -> Result<(String, String), DriverError> {
    let m = margin.to_string();
    let (x, y) = match position {
        "top-left" => (m.clone(), m.clone()),
        "top" => ("(w-text_w)/2".into(), m.clone()),
        "top-right" => (format!("w-text_w-{m}"), m.clone()),
        "left" => (m.clone(), "(h-text_h)/2".into()),
        "center" => ("(w-text_w)/2".into(), "(h-text_h)/2".into()),
        "right" => (format!("w-text_w-{m}"), "(h-text_h)/2".into()),
        "bottom-left" => (m.clone(), format!("h-text_h-{m}")),
        "bottom" => ("(w-text_w)/2".into(), format!("h-text_h-{m}")),
        "bottom-right" => (format!("w-text_w-{m}"), format!("h-text_h-{m}")),
        other => {
            // Explicit "X,Y" pixels (negative counts from the far edge, per overlay.py).
            let (a, b) = other.split_once(',').ok_or_else(|| {
                DriverError::Input(format!(
                    "position must be a named position or \"X,Y\", got {other:?}"
                ))
            })?;
            let x: i64 = a.trim().parse().map_err(|_| {
                DriverError::Input(format!("bad overlay X in position {other:?}"))
            })?;
            let y: i64 = b.trim().parse().map_err(|_| {
                DriverError::Input(format!("bad overlay Y in position {other:?}"))
            })?;
            let xs = if x < 0 { format!("w-text_w{}", x) } else { x.to_string() };
            let ys = if y < 0 { format!("h-text_h{}", y) } else { y.to_string() };
            (xs, ys)
        }
    };
    Ok((x, y))
}

/// Escape text for the drawtext filter argument (colon, backslash, quote, %).
/// Hardening: also neutralise filter-graph metacharacters
/// (`,` `;` `[` `]`) so overlay text can never inject filters.
pub fn escape_drawtext(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace(':', "\\:")
        .replace('\'', "\\'")
        .replace('%', "\\%")
        .replace(',', "\\,")
        .replace(';', "\\;")
        .replace('[', "\\[")
        .replace(']', "\\]")
        .replace('\n', " ")
        .replace('\r', " ")
}

/// Font colour must be a plain colour name or hex — anything else
/// (e.g. `white:fontsize=200`) would inject filter options.
pub fn validate_font_color(color: &str) -> Result<String, DriverError> {
    let c = color.trim();
    let hex = c
        .strip_prefix("0x")
        .or_else(|| c.strip_prefix('#'))
        .unwrap_or(c);
    let is_hex = (hex.len() == 6 || hex.len() == 8)
        && hex.chars().all(|ch| ch.is_ascii_hexdigit())
        && (c.starts_with("0x") || c.starts_with('#'));
    let is_name = !c.is_empty()
        && c.len() <= 32
        && c.chars().all(|ch| ch.is_ascii_alphabetic());
    if is_hex || is_name {
        Ok(c.to_string())
    } else {
        Err(DriverError::Input(format!(
            "font_color {color:?} refused: use a colour name (white) or hex (0xRRGGBB)"
        )))
    }
}

#[derive(Debug, Clone)]
pub struct OverlayRequest {
    pub input: PathBuf,
    pub text: String,
    pub output: PathBuf,
    pub position: String,
    pub margin: i64,
    pub font_file: Option<PathBuf>,
    pub font_family: Option<String>,
    pub font_size: u32,
    pub font_color: String, // e.g. "white"
    pub opacity: f64,       // 0.0–1.0
    pub start_s: Option<f64>,
    pub end_s: Option<f64>,
    pub fade_s: f64,
    pub timeout_secs: u64,
}

#[derive(Debug)]
pub struct OverlayResult {
    pub output: PathBuf,
    pub output_duration_s: f64,
    pub verified: bool,
}

impl OverlayResult {
    pub fn to_json(&self, text: &str, position: &str) -> String {
        format!(
            "{{\"tool\":\"ali-studio/overlay\",\"status\":\"ok\",\"output\":{},\"verified\":{},\"probe\":{{\"duration_s\":{:.3}}},\"text\":{},\"position\":{},\"note\":\"placement requires visual verification (look)\"}}",
            json_string(&self.output.to_string_lossy()),
            self.verified,
            self.output_duration_s,
            json_string(text),
            json_string(position)
        )
    }
}

pub fn run_overlay(req: &OverlayRequest) -> Result<OverlayResult, DriverError> {
    if req.text.trim().is_empty() {
        return Err(DriverError::Input("overlay text must not be empty".into()));
    }
    if !(0.0..=1.0).contains(&req.opacity) {
        return Err(DriverError::Input(format!(
            "opacity must be 0.0–1.0, got {}",
            req.opacity
        )));
    }
    if req.font_size == 0 {
        return Err(DriverError::Input("font_size must be > 0".into()));
    }
    if req.fade_s < 0.0 {
        return Err(DriverError::Input("fade_s must be >= 0".into()));
    }
    check_input_output(&req.input, &req.output)?;
    let in_dur = ffprobe_duration(&req.input, 30)?;
    if let (Some(s), Some(e)) = (req.start_s, req.end_s) {
        if e <= s {
            return Err(DriverError::Input(format!(
                "overlay end ({e}) is not after start ({s})"
            )));
        }
        if s < 0.0 || e > in_dur + 0.01 {
            return Err(DriverError::Input(format!(
                "overlay range {s}–{e}s is outside input duration {in_dur}s"
            )));
        }
    }
    let font = resolve_font(req.font_file.as_deref(), req.font_family.as_deref())?;
    let font_color = validate_font_color(&req.font_color)?;
    let (x, y) = position_xy(&req.position, req.margin)?;
    let mut filter = format!(
        "drawtext=fontfile='{}':text='{}':fontsize={}:fontcolor={}@{}:x={}:y={}",
        crate::rust_form::real_render::esc_filter_path(&font),
        escape_drawtext(&req.text),
        req.font_size,
        font_color,
        req.opacity,
        x,
        y
    );
    if let (Some(s), Some(e)) = (req.start_s, req.end_s) {
        let fade = req.fade_s;
        filter.push_str(&format!(
            ":alpha='if(lt(t,{s}),0,if(lt(t,{sf}), (t-{s})/{fade}, if(lt(t,{ef}),1, if(lt(t,{e}),({e}-t)/{fade},0))))'",
            s = s,
            sf = s + fade,
            ef = e - fade,
            e = e,
            fade = if fade == 0.0 { 0.001 } else { fade }
        ));
    }
    let (code, _, stderr) = run_with_timeout(
        "ffmpeg",
        &[
            "-y".into(),
            "-i".into(),
            req.input.to_string_lossy().into_owned(),
            "-vf".into(),
            filter,
            "-c:a".into(),
            "copy".into(),
            req.output.to_string_lossy().into_owned(),
        ],
        None,
        req.timeout_secs,
        None,
    )?;
    if code != 0 {
        return Err(DriverError::FfmpegError(format!(
            "ffmpeg drawtext exited {code}: {}",
            stderr.trim()
        )));
    }
    let out_dur = ffprobe_duration(&req.output, 30)?;
    let verified = (out_dur - in_dur).abs() <= 0.15
        && req.output.metadata().map(|m| m.len() > 0).unwrap_or(false);
    if !verified {
        return Err(DriverError::NotMeasured(format!(
            "overlay output duration {out_dur}s differs from input {in_dur}s by more than 0.15s"
        )));
    }
    Ok(OverlayResult { output: req.output.clone(), output_duration_s: out_dur, verified })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_map() {
        assert_eq!(position_xy("top-left", 24).unwrap(), ("24".into(), "24".into()));
        assert_eq!(
            position_xy("bottom-right", 24).unwrap(),
            ("w-text_w-24".into(), "h-text_h-24".into())
        );
        assert_eq!(position_xy("0,0", 24).unwrap(), ("0".into(), "0".into()));
        assert!(position_xy("nowhere", 24).is_err());
    }

    #[test]
    fn default_font_resolves() {
        assert!(resolve_font(None, None).is_ok());
    }

    #[test]
    fn missing_font_file_is_input_error() {
        assert!(resolve_font(Some(Path::new("/no-such-font.ttf")), None).is_err());
    }

    #[test]
    fn empty_text_is_input_error() {
        let req = OverlayRequest {
            input: PathBuf::from("nope.mp4"),
            text: "   ".into(),
            output: PathBuf::from("out.mp4"),
            position: "bottom".into(),
            margin: 24,
            font_file: None,
            font_family: None,
            font_size: 48,
            font_color: "white".into(),
            opacity: 0.9,
            start_s: None,
            end_s: None,
            fade_s: 0.0,
            timeout_secs: 30,
        };
        assert_eq!(run_overlay(&req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn bad_opacity_is_input_error() {
        let mut req = OverlayRequest {
            input: PathBuf::from("nope.mp4"),
            text: "Hi".into(),
            output: PathBuf::from("out.mp4"),
            position: "bottom".into(),
            margin: 24,
            font_file: None,
            font_family: None,
            font_size: 48,
            font_color: "white".into(),
            opacity: 1.5,
            start_s: None,
            end_s: None,
            fade_s: 0.0,
            timeout_secs: 30,
        };
        assert_eq!(run_overlay(&req).unwrap_err().mcp_kind(), "input");
        req.opacity = 0.9;
        req.end_s = Some(1.0);
        req.start_s = Some(2.0);
        assert_eq!(run_overlay(&req).unwrap_err().mcp_kind(), "input");
    }
}
