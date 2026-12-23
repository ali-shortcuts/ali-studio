//! Safe subprocess runner: the single boundary through which every
//! engine invocation passes.
//!
//! Safety properties, by construction:
//! * **No shell, ever.** The program is exec'd directly with an argv
//!   array. Arguments containing `;`, `$(...)`, backticks, spaces or
//!   quotes are inert data, not syntax — shell injection is
//!   impossible through this API.
//! * The program must be a bare name (`[A-Za-z0-9._-]+`, resolved via
//!   PATH by the OS) or an existing file path. Anything else is
//!   rejected before spawn.
//! * stdin is the null device; the environment is cleared and rebuilt
//!   from a small allowlist (PATH, HOME, LANG, TMPDIR, SystemRoot /
//!   TEMP on Windows) so secrets in the parent environment do not
//!   leak into engine processes.
//! * Every run has a timeout; on expiry the child is killed and
//!   reaped. No orphan engine processes.
//! * stdout/stderr are drained on threads (no pipe deadlock) into
//!   bounded buffers that keep the tail (where errors and loudnorm
//!   JSON live) and report truncation honestly.
//! * Progress is parsed from stderr as it streams: ffmpeg
//!   `frame=... time=... speed=...` lines and Blender `Fra:` /
//!   `Saved:` lines become structured [`ProgressEvent`]s.

use crate::{EResult, EngineError};
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(600);
pub const DEFAULT_MAX_OUTPUT: usize = 1024 * 1024; // 1 MiB per stream, tail-kept

/// One engine invocation. Serializable so a plan can be shown to the
/// user / written to evidence exactly as it will run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommandSpec {
    pub program: PathBuf,
    pub args: Vec<String>,
    #[serde(with = "duration_secs")]
    pub timeout: Duration,
    pub max_output_bytes: usize,
    pub cwd: Option<PathBuf>,
}

mod duration_secs {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::time::Duration;
    pub fn serialize<S: Serializer>(d: &Duration, s: S) -> Result<S::Ok, S::Error> {
        d.as_secs_f64().serialize(s)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Duration, D::Error> {
        Ok(Duration::from_secs_f64(f64::deserialize(d)?))
    }
}

impl CommandSpec {
    pub fn new(program: impl Into<PathBuf>, args: Vec<String>) -> Self {
        CommandSpec {
            program: program.into(),
            args,
            timeout: DEFAULT_TIMEOUT,
            max_output_bytes: DEFAULT_MAX_OUTPUT,
            cwd: None,
        }
    }
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }
    /// Human-readable rendering for logs/evidence. Display only —
    /// this string is never executed.
    pub fn display(&self) -> String {
        let mut parts = vec![self.program.to_string_lossy().into_owned()];
        for a in &self.args {
            if a.chars().any(|c| c.is_whitespace() || c == '\'' || c == '"') {
                parts.push(format!("'{}'", a.replace('\'', "'\\''")));
            } else {
                parts.push(a.clone());
            }
        }
        parts.join(" ")
    }
}

/// Structured progress parsed from engine stderr.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProgressEvent {
    /// "ffmpeg" or "blender".
    pub engine: String,
    pub frame: Option<u64>,
    /// Media time processed so far (ffmpeg `time=`), seconds.
    pub time_secs: Option<f64>,
    /// Processing speed multiplier (ffmpeg `speed=1.23x`).
    pub speed: Option<f64>,
    /// 0..=100 when a total is known to the parser caller; the
    /// runner itself does not invent percentages.
    pub percent: Option<f64>,
    /// Blender `Saved: 'path'` line, when seen.
    pub saved_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunOutcome {
    pub success: bool,
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub stdout: String,
    pub stderr: String,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
    pub progress: Vec<ProgressEvent>,
    pub duration_ms: u128,
}

impl RunOutcome {
    pub fn stderr_tail(&self, lines: usize) -> String {
        let all: Vec<&str> = self.stderr.lines().collect();
        let start = all.len().saturating_sub(lines);
        all[start..].join("\n")
    }
    pub fn last_progress(&self) -> Option<&ProgressEvent> {
        self.progress.last()
    }
}

/// Validate the program field: bare name or existing file. This is
/// what makes "program = `ffmpeg; rm -rf ~`" a refusal, not a run.
pub fn validate_program(program: &std::path::Path) -> EResult<()> {
    let s = program.to_string_lossy();
    if s.trim().is_empty() || s.contains('\0') {
        return Err(EngineError::input("program must not be empty"));
    }
    let has_sep = s.contains('/') || s.contains('\\');
    if has_sep {
        if !program.is_file() {
            return Err(EngineError::missing_tool(&s));
        }
        Ok(())
    } else if s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+')) {
        Ok(())
    } else {
        Err(EngineError::input(format!(
            "program name {s:?} is not a bare executable name; shell syntax is never accepted"
        )))
    }
}

/// Bounded tail-keeping buffer.
struct Bounded {
    buf: Vec<u8>,
    cap: usize,
    truncated: bool,
}
impl Bounded {
    fn new(cap: usize) -> Self {
        Bounded { buf: Vec::new(), cap: cap.max(1024), truncated: false }
    }
    fn push(&mut self, chunk: &[u8]) {
        self.buf.extend_from_slice(chunk);
        if self.buf.len() > self.cap {
            let excess = self.buf.len() - self.cap;
            self.buf.drain(..excess);
            self.truncated = true;
        }
    }
    fn into_string(self) -> (String, bool) {
        (String::from_utf8_lossy(&self.buf).into_owned(), self.truncated)
    }
}

/// Run one command spec. `on_progress` is called as progress lines
/// stream in; all events are also collected in the outcome.
pub fn run(
    spec: &CommandSpec,
    mut on_progress: Option<&mut (dyn FnMut(&ProgressEvent) + '_)>,
) -> EResult<RunOutcome> {
    validate_program(&spec.program)?;
    if spec.timeout.is_zero() {
        return Err(EngineError::input("timeout must be greater than zero"));
    }
    let started = Instant::now();
    let mut cmd = Command::new(&spec.program);
    cmd.args(&spec.args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_clear();
    for key in [
        "PATH", "HOME", "LANG", "LC_ALL", "TMPDIR", "SystemRoot", "TEMP", "TMP",
        // Windows engine processes (ffmpeg/blender) routinely need
        // these to locate DLLs, fonts and per-user config; none of
        // them is a secret.
        "PATHEXT", "USERPROFILE", "APPDATA", "LOCALAPPDATA", "WINDIR",
    ] {
        if let Some(v) = std::env::var_os(key) {
            cmd.env(key, v);
        }
    }
    if let Some(cwd) = &spec.cwd {
        cmd.current_dir(cwd);
    }
    let mut child: Child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            EngineError::missing_tool(&spec.program.to_string_lossy())
        } else {
            EngineError::new("io", format!("cannot run {}: {e}", spec.program.display()))
        }
    })?;

    // stdout: collect bounded on a thread.
    let cap = spec.max_output_bytes;
    let stdout_thread = child.stdout.take().map(|mut pipe| {
        std::thread::spawn(move || {
            let mut bounded = Bounded::new(cap);
            let mut chunk = [0u8; 8192];
            loop {
                match pipe.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => bounded.push(&chunk[..n]),
                }
            }
            bounded.into_string()
        })
    });
    // stderr: stream chunks to the main thread for progress parsing.
    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    let stderr_thread = child.stderr.take().map(|mut pipe| {
        std::thread::spawn(move || {
            let mut chunk = [0u8; 4096];
            loop {
                match pipe.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if tx.send(chunk[..n].to_vec()).is_err() {
                            break;
                        }
                    }
                }
            }
        })
    });

    let mut stderr = Bounded::new(cap);
    let mut pending = String::new();
    let mut progress: Vec<ProgressEvent> = Vec::new();
    let deadline = started + spec.timeout;
    let mut timed_out = false;
    let status;
    loop {
        // Drain available stderr without blocking long.
        match rx.recv_timeout(Duration::from_millis(25)) {
            Ok(chunk) => {
                stderr.push(&chunk);
                pending.push_str(&String::from_utf8_lossy(&chunk));
                // ffmpeg progress lines end with \r; normal lines \n.
                while let Some(idx) = pending.find(['\n', '\r']) {
                    let line: String = pending.drain(..=idx).collect();
                    if let Some(ev) = parse_progress_line(line.trim()) {
                        if let Some(cb) = on_progress.as_deref_mut() {
                            cb(&ev);
                        }
                        progress.push(ev);
                    }
                }
                if pending.len() > 64 * 1024 {
                    // A single endless line: keep only its tail.
                    let tail = pending.split_off(pending.len() - 4096);
                    pending = tail;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {}
        }
        match child.try_wait() {
            Ok(Some(s)) => {
                status = Some(s);
                break;
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    timed_out = true;
                    let _ = child.kill();
                    status = child.wait().ok();
                    break;
                }
            }
            Err(e) => return Err(EngineError::new("io", e.to_string())),
        }
    }
    // Final drain after exit so tail output (errors, JSON) is kept.
    while let Ok(chunk) = rx.try_recv() {
        stderr.push(&chunk);
        pending.push_str(&String::from_utf8_lossy(&chunk));
    }
    if let Some(t) = stderr_thread {
        let _ = t.join();
    }
    while let Ok(chunk) = rx.try_recv() {
        stderr.push(&chunk);
        pending.push_str(&String::from_utf8_lossy(&chunk));
    }
    if let Some(ev) = parse_progress_line(pending.trim()) {
        progress.push(ev);
    }
    let (stdout, stdout_truncated) = stdout_thread
        .map(|t| t.join().unwrap_or_default())
        .unwrap_or_default();
    let (stderr_text, stderr_truncated) = stderr.into_string();
    let exit_code = status.and_then(|s| s.code());
    Ok(RunOutcome {
        success: !timed_out && status.map(|s| s.success()).unwrap_or(false),
        exit_code,
        timed_out,
        stdout,
        stderr: stderr_text,
        stdout_truncated,
        stderr_truncated,
        progress,
        duration_ms: started.elapsed().as_millis(),
    })
}

/// Parse one stderr line from ffmpeg or Blender into progress.
/// Returns `None` for ordinary log lines.
pub fn parse_progress_line(line: &str) -> Option<ProgressEvent> {
    if line.is_empty() {
        return None;
    }
    // Blender: "Fra:12 Mem:..." / "Saved: '/path/frame.png'"
    if let Some(rest) = line.strip_prefix("Fra:") {
        let frame: u64 = rest
            .split_whitespace()
            .next()
            .and_then(|t| t.parse().ok())?;
        return Some(ProgressEvent {
            engine: "blender".into(),
            frame: Some(frame),
            time_secs: None,
            speed: None,
            percent: None,
            saved_path: None,
        });
    }
    if let Some(rest) = line.strip_prefix("Saved:") {
        let path = rest.trim().trim_matches('\'').trim_matches('"').to_string();
        return Some(ProgressEvent {
            engine: "blender".into(),
            frame: None,
            time_secs: None,
            speed: None,
            percent: None,
            saved_path: Some(path),
        });
    }
    // ffmpeg status line: frame=  123 fps= 30 q=28.0 size=... time=00:00:04.10 ... speed=1.23x
    if line.contains("frame=") && line.contains("time=") {
        let mut ev = ProgressEvent {
            engine: "ffmpeg".into(),
            frame: None,
            time_secs: None,
            speed: None,
            percent: None,
            saved_path: None,
        };
        for token in line.split_whitespace() {
            if let Some(v) = token.strip_prefix("frame=") {
                ev.frame = v.parse().ok();
            } else if let Some(v) = token.strip_prefix("time=") {
                ev.time_secs = parse_hms(v);
            } else if let Some(v) = token.strip_prefix("speed=") {
                ev.speed = v.trim_end_matches('x').parse().ok();
            }
        }
        // frame= may be separated from its value by spaces in some builds.
        if ev.frame.is_none() {
            let mut it = line.split_whitespace();
            while let Some(t) = it.next() {
                if t == "frame=" {
                    ev.frame = it.next().and_then(|v| v.parse().ok());
                }
            }
        }
        if ev.time_secs.is_some() || ev.frame.is_some() {
            return Some(ev);
        }
    }
    None
}

/// "HH:MM:SS.xx" (ffmpeg) -> seconds. Negative times rejected.
pub fn parse_hms(s: &str) -> Option<f64> {
    if s.starts_with('-') {
        return None;
    }
    let mut parts = s.split(':');
    let h: f64 = parts.next()?.parse().ok()?;
    let m: f64 = parts.next()?.parse().ok()?;
    let sec: f64 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || h < 0.0 || m < 0.0 || sec < 0.0 {
        return None;
    }
    Some(h * 3600.0 + m * 60.0 + sec)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;
    use std::path::Path;

    /// Cross-platform child process for the runner tests: the test
    /// binary re-executes itself with a marker argument instead of
    /// depending on Unix-only utilities (/bin/echo, /bin/sleep,
    /// /bin/sh), which do not exist on Windows. Without the marker
    /// (the normal test-suite run) this is a no-op.
    #[test]
    fn child_process_helper() {
        let args: Vec<String> = std::env::args().collect();
        let Some(pos) = args.iter().position(|a| a == "--engines-child") else {
            return;
        };
        match args.get(pos + 1).map(String::as_str) {
            Some("echo") => {
                println!("{}", args.get(pos + 2).cloned().unwrap_or_default());
            }
            Some("sleep") => std::thread::sleep(Duration::from_secs(30)),
            Some("spew") => {
                let stdout = std::io::stdout();
                let mut lock = stdout.lock();
                let chunk = [b'a'; 8192];
                let mut remaining = 2_000_000usize;
                while remaining > 0 {
                    let n = remaining.min(chunk.len());
                    lock.write_all(&chunk[..n]).unwrap();
                    remaining -= n;
                }
                lock.flush().unwrap();
            }
            _ => {}
        }
    }

    fn child_spec(mode: &str, extra: &[&str]) -> CommandSpec {
        let exe = std::env::current_exe().expect("test binary path");
        let mut args = vec![
            "--exact".to_string(),
            "runner::tests::child_process_helper".to_string(),
            "--nocapture".to_string(),
            "--".to_string(),
            "--engines-child".to_string(),
            mode.to_string(),
        ];
        args.extend(extra.iter().map(|a| a.to_string()));
        CommandSpec::new(exe, args)
    }

    #[test]
    fn program_validation_rejects_shell_syntax() {
        assert!(validate_program(Path::new("ffmpeg")).is_ok());
        assert!(validate_program(Path::new("blender.exe")).is_ok());
        for bad in ["ffmpeg; rm -rf ~", "ffmpeg $(id)", "ffmpeg|cat", "a b", "", "`id`"] {
            assert!(validate_program(Path::new(bad)).is_err(), "accepted {bad:?}");
        }
        let missing = std::env::temp_dir().join("definitely-not-an-engine-xyz").join("ffmpeg");
        assert!(validate_program(&missing).is_err());
        // An existing file path is accepted on every platform (the
        // test binary itself; /bin/true does not exist on Windows).
        let exe = std::env::current_exe().expect("test binary path");
        assert!(validate_program(&exe).is_ok());
    }

    #[test]
    fn arguments_are_inert_data_not_shell() {
        // If a shell were involved, this would create the file.
        let marker = std::env::temp_dir().join("engines-shell-injection-marker");
        let _ = std::fs::remove_file(&marker);
        let payload = format!("x; touch {} ; echo $(touch {})", marker.display(), marker.display());
        let spec = child_spec("echo", &[&payload]);
        let out = run(&spec, None).unwrap();
        assert!(out.success);
        assert!(out.stdout.contains(&payload));
        assert!(!marker.exists(), "shell injection happened!");
    }

    #[test]
    fn timeout_kills_and_reports() {
        let spec = child_spec("sleep", &[]).with_timeout(Duration::from_millis(300));
        let started = Instant::now();
        let out = run(&spec, None).unwrap();
        assert!(out.timed_out && !out.success);
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn output_is_bounded_and_truncation_is_reported() {
        // ~2 MiB of output through a 16 KiB cap.
        let mut spec = child_spec("spew", &[]);
        spec.timeout = Duration::from_secs(20);
        spec.max_output_bytes = 16 * 1024;
        let out = run(&spec, None).unwrap();
        assert!(out.success);
        assert!(out.stdout.len() <= 16 * 1024);
        assert!(out.stdout_truncated);
    }

    #[test]
    fn missing_program_is_missing_tool() {
        let spec = CommandSpec::new("definitely-not-a-real-engine-xyz", vec![]);
        assert_eq!(run(&spec, None).unwrap_err().kind, "missing_tool");
    }

    #[test]
    fn progress_parsing_ffmpeg_and_blender() {
        let ev = parse_progress_line(
            "frame=  250 fps= 30 q=28.0 size=    1024KiB time=00:00:08.33 bitrate=1007.2kbits/s speed=1.67x",
        )
        .unwrap();
        assert_eq!(ev.engine, "ffmpeg");
        assert_eq!(ev.frame, Some(250));
        assert!((ev.time_secs.unwrap() - 8.33).abs() < 0.01);
        assert!((ev.speed.unwrap() - 1.67).abs() < 0.001);
        let bl = parse_progress_line("Fra:12 Mem:45.10M (Peak 60.00M) | Time:00:01.20").unwrap();
        assert_eq!(bl.frame, Some(12));
        let saved = parse_progress_line("Saved: '/tmp/out/frame_0001.png'").unwrap();
        assert_eq!(saved.saved_path.as_deref(), Some("/tmp/out/frame_0001.png"));
        assert!(parse_progress_line("Input #0, mov,mp4, from 'x.mp4':").is_none());
        assert!(parse_progress_line("").is_none());
        assert_eq!(parse_hms("01:02:03.50"), Some(3723.5));
        assert_eq!(parse_hms("-00:00:01.00"), None);
    }
}
