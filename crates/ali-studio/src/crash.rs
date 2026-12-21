//! Crash/panic hook (release-readiness round): appends a local log
//! entry instead of dying silently. Path: `$ALI_STUDIO_CRASH_LOG`
//! or `ali-studio-crash.log` in the current directory. No network,
//! no telemetry — the file stays on the user's machine.

use std::io::Write;
use std::path::PathBuf;

pub fn crash_log_path() -> PathBuf {
    std::env::var_os("ALI_STUDIO_CRASH_LOG")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("ali-studio-crash.log"))
}

/// Pure formatter (unit-tested); `unix_secs` injected for determinism.
pub fn format_crash_entry(
    app: &str,
    unix_secs: u64,
    thread: &str,
    payload: &str,
    location: &str,
) -> String {
    format!(
        "=== {app} {version} crash ===\nunix_time: {unix_secs}\nthread: {thread}\nlocation: {location}\nmessage: {payload}\n\
         hint: run `ali-studio doctor`; attach this log when reporting the problem.\n\n",
        version = crate::VERSION,
    )
}

pub fn append_crash_log(path: &PathBuf, entry: &str) -> std::io::Result<()> {
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
    f.write_all(entry.as_bytes())
}

/// Install once at process start (CLI + GUI). Chains the previous
/// hook so the normal panic message still prints.
pub fn install_panic_hook(app: &'static str) {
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
