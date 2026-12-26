//! Crash/panic hook (release-readiness round): appends a local log
//! entry instead of dying silently. Path: `$ALI_STUDIO_CRASH_LOG`
//! or `ali-studio-crash.log` in the current directory. No network,
//! no telemetry — the file stays on the user's machine.

use std::io::Write;
use std::path::PathBuf;

pub fn crash_log_path() -> PathBuf {
    // An empty/whitespace value means "unset", not a path that
    // can never be opened.
    match std::env::var_os("ALI_STUDIO_CRASH_LOG") {
        Some(v) if !v.to_string_lossy().trim().is_empty() => PathBuf::from(v),
        _ => PathBuf::from("ali-studio-crash.log"),
    }
}

/// One-line, length-capped field: panic text is attacker/caller
/// influenced and must not forge extra log entries.
fn one_line(s: &str, cap: usize) -> String {
    let mut out: String = s
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(cap)
        .collect();
    if s.chars().count() > cap {
        out.push_str("...[truncated]");
    }
    out
}

/// Pure formatter (unit-tested); `unix_secs` injected for determinism.
pub fn format_crash_entry(
    app: &str,
    unix_secs: u64,
    thread: &str,
    payload: &str,
    location: &str,
) -> String {
    // Payload keeps its lines but every continuation line is
    // indented, so a crafted panic message cannot forge a new
    // "=== ... crash ===" entry; the whole entry is capped.
    let payload_capped: String = payload.chars().take(8000).collect();
    let payload_indented = payload_capped
        .replace('\r', " ")
        .replace('\n', "\n  ");
    format!(
        "=== {app} {version} crash ===\nunix_time: {unix_secs}\nthread: {thread}\nlocation: {location}\nmessage: {payload}\n\
         hint: run `ali-studio doctor`; attach this log when reporting the problem.\n\n",
        app = one_line(app, 100),
        version = crate::VERSION,
        thread = one_line(thread, 200),
        location = one_line(location, 500),
        payload = payload_indented,
    )
}

/// Rotate past this size (one `.1` generation kept) so a crash
/// loop cannot fill the disk with an ever-growing log.
pub const CRASH_LOG_MAX_BYTES: u64 = 1_000_000;

pub fn append_crash_log(path: &PathBuf, entry: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    if let Ok(meta) = std::fs::metadata(path) {
        if meta.is_file() && meta.len() > CRASH_LOG_MAX_BYTES {
            let mut rotated = path.clone().into_os_string();
            rotated.push(".1");
            // Best effort: if rotation fails we still append, the
            // entry matters more than the cap.
            let _ = std::fs::rename(path, PathBuf::from(rotated));
        }
    }
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
    f.write_all(entry.as_bytes())
}

/// Install once at process start (CLI + GUI). Chains the previous
/// hook so the normal panic message still prints.
pub fn install_panic_hook(app: &'static str) {
    // Installing twice would chain our own hook and log every
    // crash twice; the first install wins.
    static INSTALLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if INSTALLED.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
            s.to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "non-string panic payload".to_string()
        };
        let location = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "unknown".into());
        let thread = std::thread::current()
            .name()
            .unwrap_or("<unnamed>")
            .to_string();
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let path = crash_log_path();
        let entry = format_crash_entry(app, secs, &thread, &payload, &location);
        match append_crash_log(&path, &entry) {
            Ok(()) => eprintln!("crash logged to {}", path.display()),
            Err(e) => eprintln!("crash log write failed ({e}); entry was:\n{entry}"),
        }
        previous(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_and_append() {
        let entry = format_crash_entry("ali-studio", 1_700_000_000, "main", "boom", "src/x.rs:1:2");
        assert!(entry.contains("boom"));
        assert!(entry.contains(crate::VERSION));
        assert!(entry.contains("doctor"));
        let path = std::env::temp_dir().join("ali-studio-crash-test.log");
        let _ = std::fs::remove_file(&path);
        append_crash_log(&path, &entry).unwrap();
        append_crash_log(&path, &entry).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.matches("boom").count(), 2);
        let _ = std::fs::remove_file(&path);
    }
}
