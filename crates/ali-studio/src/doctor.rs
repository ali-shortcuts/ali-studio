//! Expanded `doctor` (release-readiness round): ffmpeg/ffprobe,
//! filters, encoders, fonts, disk, GPU probe, writable dirs — every
//! check carries a status and, when not OK, a concrete fix hint.
//! Pure parsers are unit-tested; live probes shell out to ffmpeg.

use std::path::PathBuf;
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DoctorStatus {
    Ok,
    Warn,
    Fail,
}

impl DoctorStatus {
    pub fn label(self) -> &'static str {
        match self {
            DoctorStatus::Ok => "OK",
            DoctorStatus::Warn => "WARN",
            DoctorStatus::Fail => "FAIL",
        }
    }
}

#[derive(Debug, Clone)]
pub struct DoctorCheck {
    pub name: String,
    pub status: DoctorStatus,
    pub detail: String,
    pub fix: Option<String>,
}

impl DoctorCheck {
    fn ok(name: &str, detail: String) -> Self {
        Self { name: name.into(), status: DoctorStatus::Ok, detail, fix: None }
    }
    fn warn(name: &str, detail: String, fix: &str) -> Self {
        Self { name: name.into(), status: DoctorStatus::Warn, detail, fix: Some(fix.into()) }
    }
    fn fail(name: &str, detail: String, fix: &str) -> Self {
        Self { name: name.into(), status: DoctorStatus::Fail, detail, fix: Some(fix.into()) }
    }
    pub fn line(&self) -> String {
        match &self.fix {
            Some(fix) => format!("[{}] {}: {} — fix: {}", self.status.label(), self.name, self.detail, fix),
            None => format!("[{}] {}: {}", self.status.label(), self.name, self.detail),
        }
    }
}

const FFMPEG_FIX: &str = "install ffmpeg+ffprobe and put them on PATH (Windows: winget install Gyan.FFmpeg, then reopen the terminal; or copy ffmpeg.exe/ffprobe.exe next to ali-studio.exe)";

/// Locate `prog` on PATH (with .exe on Windows). Pure given env.
pub fn find_on_path(prog: &str, path_var: &str) -> Option<PathBuf> {
    let sep = if cfg!(windows) { ';' } else { ':' };
    for dir in path_var.split(sep).filter(|d| !d.is_empty()) {
        let cand = PathBuf::from(dir).join(prog);
        if cand.is_file() {
            return Some(cand);
        }
        if cfg!(windows) {
            let exe = PathBuf::from(dir).join(format!("{prog}.exe"));
            if exe.is_file() {
                return Some(exe);
            }
        }
    }
    None
}

fn run_capture(prog: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(prog).args(args).output().ok()?;
    let mut s = String::from_utf8_lossy(&out.stdout).into_owned();
    s.push_str(&String::from_utf8_lossy(&out.stderr));
    Some(s)
}

fn first_line(s: &str) -> String {
    s.lines().next().unwrap_or("").trim().to_string()
}

/// Filters Ali Studio relies on, with what breaks without each.
pub const REQUIRED_FILTERS: &[(&str, &str)] = &[
    ("drawtext", "titles/captions/overlay text"),
    ("subtitles", "ASS subtitle burn (libass); drawtext fallback is used"),
    ("lut3d", "LUT colour grading"),
    ("xfade", "clip transitions"),
    ("loudnorm", "loudness normalisation"),
    ("sidechaincompress", "music ducking"),
    ("chromakey", "green-screen keying"),
    ("zoompan", "animated zoom"),
    ("afftdn", "audio denoise"),
    ("vidstabdetect", "stabilization (deshake fallback is used)"),
    ("zscale", "HDR tonemap / SDR-to-HDR-ish colour conversion (libzimg)"),
    ("tonemap", "HDR-to-SDR tonemapping operator"),
    ("minterpolate", "slow-motion / frame-rate interpolation"),
    ("tmix", "frame blending"),
    ("gblur", "blurred aspect-fill bars / virtual backgrounds"),
];

/// Parse `ffmpeg -filters` output into the set of filter names.
pub fn parse_filter_names(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| {
            let mut parts = l.split_whitespace();
            let flags = parts.next()?;
            // Lines look like " TSC drawtext  V->V  description".
            if flags.len() >= 2 && flags.chars().all(|c| "TSC.|".contains(c)) {
                parts.next().map(|s| s.to_string())
            } else {
                None
            }
        })
        .collect()
}

/// Parse `ffmpeg -encoders` output into encoder names.
pub fn parse_encoder_names(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| {
            let mut parts = l.split_whitespace();
            let flags = parts.next()?;
            if flags.len() == 6 && flags.chars().all(|c| c.is_ascii_alphabetic() || c == '.') {
                parts.next().map(|s| s.to_string())
            } else {
                None
            }
        })
        .collect()
}

/// Parse `df -k <path>` output: available KiB from the data row.
pub fn parse_df_available_kib(text: &str) -> Option<u64> {
    let row = text.lines().nth(1)?;
    // Filesystem 1024-blocks Used Available Capacity Mounted-on
    row.split_whitespace().nth(3)?.parse().ok()
}

fn disk_check() -> DoctorCheck {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    if let Some(out) = run_capture("df", &["-k", &cwd.to_string_lossy()]) {
        if let Some(kib) = parse_df_available_kib(&out) {
            let gib = kib as f64 / 1_048_576.0;
            return if gib < 2.0 {
                DoctorCheck::warn("disk", format!("{gib:.1} GiB free at {}", cwd.display()),
                    "free up space — renders/proxies need several GiB")
            } else {
                DoctorCheck::ok("disk", format!("{gib:.1} GiB free at {}", cwd.display()))
            };
        }
    }
    DoctorCheck::warn("disk", "free space not measured on this platform".into(),
        "check free space manually; renders need several GiB")
}

fn writable_check() -> DoctorCheck {
    let probe = std::env::temp_dir().join("ali-studio-doctor-probe.tmp");
    match std::fs::write(&probe, b"ok") {
        Ok(()) => {
            let _ = std::fs::remove_file(&probe);
            DoctorCheck::ok("temp dir", format!("writable: {}", std::env::temp_dir().display()))
        }
        Err(e) => DoctorCheck::fail("temp dir", format!("not writable: {e}"),
            "set TMP/TEMP to a writable folder"),
    }
}

fn font_check() -> DoctorCheck {
    if let Ok(p) = std::env::var("ALI_STUDIO_FONT") {
        return if PathBuf::from(&p).is_file() {
            DoctorCheck::ok("font", format!("ALI_STUDIO_FONT={p}"))
        } else {
            DoctorCheck::warn("font", format!("ALI_STUDIO_FONT={p} does not exist"),
                "point ALI_STUDIO_FONT at a real .ttf (e.g. a fa/ps font file) or unset it")
        };
    }
    // Bundled Liberation Sans ships in the UI binary; drawtext needs a file.
    let candidates = [
        "/usr/share/fonts", "C:\\Windows\\Fonts",
    ];
    for dir in candidates {
        if PathBuf::from(dir).is_dir() {
            return DoctorCheck::ok("font", format!("system fonts at {dir}; GUI bundles Liberation Sans (OFL)"));
        }
    }
    DoctorCheck::warn("font", "no system font dir found; GUI still bundles Liberation Sans".into(),
        "set ALI_STUDIO_FONT to a .ttf for drawtext titles")
}

/// Full doctor report. `ffmpeg_ok` in the returned tuple drives the
/// CLI exit code (0 only when ffmpeg+ffprobe are present).
pub fn doctor_report() -> (Vec<DoctorCheck>, bool) {
    let mut checks = Vec::new();
    checks.push(DoctorCheck::ok(
        "version",
        format!("{} {} ({} shapes)", crate::PRODUCT_NAME, crate::VERSION,
            crate::rust_form::catalog::SHAPE_CATALOG.len()),
    ));
    let path_var = std::env::var("PATH").unwrap_or_default();
    let mut ffmpeg_ok = true;
    for prog in ["ffmpeg", "ffprobe"] {
        match (find_on_path(prog, &path_var), run_capture(prog, &["-version"])) {
            (Some(p), Some(v)) => checks.push(DoctorCheck::ok(
                prog, format!("{} ({})", first_line(&v), p.display()))),
            _ => {
                ffmpeg_ok = false;
                checks.push(DoctorCheck::fail(prog, "NOT FOUND on PATH".into(), FFMPEG_FIX));
            }
        }
    }
    if ffmpeg_ok {
        let filters = run_capture("ffmpeg", &["-hide_banner", "-filters"])
            .map(|t| parse_filter_names(&t)).unwrap_or_default();
        for (name, what) in REQUIRED_FILTERS {
            if filters.iter().any(|f| f == name) {
                checks.push(DoctorCheck::ok(&format!("filter {name}"), what.to_string()));
            } else {
                checks.push(DoctorCheck::warn(&format!("filter {name}"),
                    format!("missing — {what} unavailable"),
                    "install a full ffmpeg build (gyan.dev full / BtbN) with libass+libvidstab"));
            }
        }
        let encoders = run_capture("ffmpeg", &["-hide_banner", "-encoders"])
            .map(|t| parse_encoder_names(&t)).unwrap_or_default();
        for enc in ["libx264", "aac", "libmp3lame"] {
            if encoders.iter().any(|e| e == enc) {
                checks.push(DoctorCheck::ok(&format!("encoder {enc}"), "present".into()));
            } else {
                checks.push(DoctorCheck::warn(&format!("encoder {enc}"), "missing".into(),
                    "install a full ffmpeg build (gyan.dev full / BtbN)"));
            }
        }
    }
    // GPU / hardware encoders: probe-verified only (hwaccel module).
    for line in crate::hwaccel::doctor_lines() {
        checks.push(DoctorCheck::ok("gpu/encoder", line));
    }
    checks.push(font_check());
    checks.push(disk_check());
    checks.push(writable_check());
    checks.push(DoctorCheck::warn(
        "transcription",
        "NOT INSTALLED — no Whisper/TTS weights downloaded (owner decision); transcribe/TTS refuse honestly".into(),
        "approve a weights download to enable speech-to-text"));
    (checks, ffmpeg_ok)
}

pub fn doctor_lines() -> Vec<String> {
    doctor_report().0.iter().map(|c| c.line()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_filters_and_encoders() {
        let f = "Filters:\n TSC drawtext          V->V       Draw text\n ... loudnorm          A->A       Loudness\n";
        assert_eq!(parse_filter_names(f), vec!["drawtext", "loudnorm"]);
        let e = "Encoders:\n V....D libx264  libx264 H.264\n A..... aac      AAC\n";
        assert_eq!(parse_encoder_names(e), vec!["libx264", "aac"]);
    }

    #[test]
    fn parse_df() {
        let t = "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/sda 100 40 60 40% /\n";
        assert_eq!(parse_df_available_kib(t), Some(60));
        assert_eq!(parse_df_available_kib("garbage"), None);
    }

    #[test]
    fn find_on_path_pure() {
        let dir = std::env::temp_dir();
        let probe = dir.join("ali-studio-doctor-findme");
        std::fs::write(&probe, b"x").unwrap();
        let sep = if cfg!(windows) { ";" } else { ":" };
        let found = find_on_path("ali-studio-doctor-findme",
            &format!("/nonexistent{sep}{}", dir.display()));
        assert_eq!(found, Some(probe.clone()));
        assert!(find_on_path("ali-studio-nope-xyz", "/nonexistent").is_none());
        let _ = std::fs::remove_file(probe);
    }

    #[test]
    fn check_line_carries_fix() {
        let c = DoctorCheck::fail("ffmpeg", "NOT FOUND".into(), "install it");
        assert!(c.line().contains("[FAIL] ffmpeg"));
        assert!(c.line().contains("fix: install it"));
    }
}
