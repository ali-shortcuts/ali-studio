//! Expanded `doctor` (release-readiness round): ffmpeg/ffprobe,
//! filters, encoders, fonts, disk, GPU probe, writable dirs — every
//! check carries a status and, when not OK, a concrete fix hint.
//! Pure parsers are unit-tested; live probes shell out to ffmpeg.

use std::path::PathBuf;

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

/// A candidate is only usable when it is a regular file the OS
/// would actually execute; a non-executable file named `ffmpeg`
/// is not a working ffmpeg.
fn is_executable_file(path: &std::path::Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else { return false };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Locate `prog` on PATH (with .exe/.bat/.cmd/.com on Windows).
/// Pure given env. `prog` must be a bare program name: a name with
/// path separators would escape the PATH directories entirely.
/// Empty PATH entries (meaning "current directory") are skipped on
/// purpose so a stray `./ffmpeg` is never picked up silently.
pub fn find_on_path(prog: &str, path_var: &str) -> Option<PathBuf> {
    if prog.is_empty()
        || prog == "."
        || prog == ".."
        || prog.contains(['/', '\\'])
        || prog.chars().any(|c| c.is_control())
    {
        return None;
    }
    let sep = if cfg!(windows) { ';' } else { ':' };
    for dir in path_var.split(sep).filter(|d| !d.is_empty()) {
        // Windows PATH entries are often quoted.
        let dir = dir.trim().trim_matches('"');
        if dir.is_empty() {
            continue;
        }
        let cand = PathBuf::from(dir).join(prog);
        if is_executable_file(&cand) {
            return Some(cand);
        }
        if cfg!(windows) && !prog.contains('.') {
            for ext in ["exe", "bat", "cmd", "com"] {
                let with_ext = PathBuf::from(dir).join(format!("{prog}.{ext}"));
                if is_executable_file(&with_ext) {
                    return Some(with_ext);
                }
            }
        }
    }
    None
}

/// Run a probe with a hard timeout and require exit 0: a broken
/// or hanging `ffmpeg` on PATH must not read as healthy, and the
/// doctor must never hang forever on a stuck binary.
fn run_capture(prog: &str, args: &[&str]) -> Option<String> {
    let owned: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    let (code, out, err) =
        crate::driver_common::run_with_timeout(prog, &owned, None, 15, None).ok()?;
    if code != 0 {
        return None;
    }
    let mut s = out;
    s.push_str(&err);
    Some(s)
}

/// A filter/encoder name token (never the `=` of a legend line).
fn valid_tool_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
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
                // Legend lines (" T.. = Timeline support") carry
                // "=" as the name token; they are not filters.
                parts.next().filter(|n| valid_tool_name(n)).map(|s| s.to_string())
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
            // Real rows start V/A/S; legend rows (" V..... = Video",
            // " .F.... = Frame-level...") must not yield "=" names.
            if flags.len() == 6
                && matches!(flags.chars().next(), Some('V' | 'A' | 'S'))
                && flags.chars().all(|c| c.is_ascii_alphabetic() || c == '.')
            {
                parts.next().filter(|n| valid_tool_name(n)).map(|s| s.to_string())
            } else {
                None
            }
        })
        .collect()
}

/// Parse `df -k <path>` output: available KiB from the data row.
pub fn parse_df_available_kib(text: &str) -> Option<u64> {
    // Filesystem 1024-blocks Used Available Capacity Mounted-on.
    // A long filesystem name wraps onto its own line, pushing the
    // numbers to the next line; join continuation tokens until
    // the Available column exists.
    let mut tokens: Vec<&str> = Vec::new();
    for line in text.lines().skip(1) {
        tokens.extend(line.split_whitespace());
        if tokens.len() >= 4 {
            break;
        }
    }
    tokens.get(3)?.parse().ok()
}

fn disk_check() -> DoctorCheck {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    if let Some(out) = run_capture("df", &["-kP", "--", &cwd.to_string_lossy()]) {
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
    // Unique create_new probe: a predictable name in a shared temp
    // dir could be a planted symlink, and writing through it would
    // truncate its target (and concurrent doctors would collide).
    use std::io::Write;
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let probe = std::env::temp_dir().join(format!(
        "ali-studio-doctor-probe-{}-{nanos}-{}.tmp",
        std::process::id(),
        COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let result = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
        .and_then(|mut f| f.write_all(b"ok"));
    match result {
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
        let p = p.trim().to_string();
        return if p.is_empty() {
            DoctorCheck::warn("font", "ALI_STUDIO_FONT is set but empty".into(),
                "point ALI_STUDIO_FONT at a real .ttf (e.g. a fa/ps font file) or unset it")
        } else if PathBuf::from(&p).is_file() {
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
            (Some(p), Some(v)) if !first_line(&v).is_empty() => checks.push(DoctorCheck::ok(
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
    // Absent/unusable/fallback lines are warnings, not OK.
    for line in crate::hwaccel::doctor_lines() {
        if line.contains("absent")
            || line.contains("NOT usable")
            || line.contains("fallback")
            || line.contains("unknown encoder preference")
        {
            checks.push(DoctorCheck::warn("gpu/encoder", line,
                "software libx264 is used; install a working GPU driver/ffmpeg build for hardware encoding"));
        } else {
            checks.push(DoctorCheck::ok("gpu/encoder", line));
        }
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
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&probe, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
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
