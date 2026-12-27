//! Regression tests for the 2026-12-26 unified bug-hunt cycle.
//! Each test drives the real binary in an isolated temp home so no
//! user state is touched. Usage errors must exit 2 and must never
//! silently ignore, overwrite, or swallow arguments.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

static SEQ: AtomicUsize = AtomicUsize::new(0);

struct Out {
    code: i32,
    stdout: String,
    stderr: String,
}

/// A uniquely named directory that this call genuinely created.
///
/// The old harness used `unified-bughunt-{pid}-{n}` with
/// `create_dir_all`: on Windows a previous run's directory can
/// survive `remove_dir_all` (antivirus/indexer briefly holding the
/// just-exited child's files) and PIDs are reused aggressively, so
/// a later run could silently inherit stale state
/// (`agent-surfaces.json`, `memory.jsonl`, a leftover
/// `unified.json`) and parallel tests could collide. `create_dir`
/// fails if the name exists, so retrying with a fresh suffix
/// guarantees an empty directory on every platform.
fn fresh_temp_dir(tag: &str) -> PathBuf {
    for _ in 0..100 {
        let n = SEQ.fetch_add(1, Ordering::SeqCst);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "unified-bughunt-{tag}-{}-{n}-{nanos}",
            std::process::id()
        ));
        match std::fs::create_dir(&dir) {
            Ok(()) => return dir,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => panic!("create temp dir {}: {e}", dir.display()),
        }
    }
    panic!("could not create a fresh temp dir");
}

/// Best-effort cleanup. On Windows the just-exited child's files
/// can stay briefly locked by antivirus/indexer, so a single
/// `remove_dir_all` fails transiently where Unix unlink succeeds;
/// retry briefly. A leftover uniquely named directory is harmless
/// (the next run never reuses the name), so give up quietly after
/// the retries instead of failing the test on cleanup.
fn remove_dir_best_effort(dir: &Path) {
    for attempt in 0..10 {
        match std::fs::remove_dir_all(dir) {
            Ok(()) => return,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Err(_) if attempt + 1 < 10 => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => return,
        }
    }
}

fn run(args: &[&str]) -> Out {
    run_stdin(args, b"")
}

fn run_stdin(args: &[&str], stdin: &[u8]) -> Out {
    let dir = fresh_temp_dir("run");
    for sub in ["data", "tmp"] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
    }
    std::fs::create_dir_all(dir.join("AppData").join("Roaming")).unwrap();
    std::fs::create_dir_all(dir.join("AppData").join("Local")).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_unified"));
    cmd.args(args)
        .current_dir(&dir)
        .env("HOME", &dir)
        // HOME alone isolates nothing on Windows: profile/app-data
        // resolution there reads USERPROFILE/APPDATA/LOCALAPPDATA,
        // and temp-file resolution reads TEMP/TMP (TMPDIR on Unix).
        // Point all of them inside the isolated directory so no
        // test can read or write the runner's real profile, where
        // parallel tests would share state.
        .env("USERPROFILE", &dir)
        .env("APPDATA", dir.join("AppData").join("Roaming"))
        .env("LOCALAPPDATA", dir.join("AppData").join("Local"))
        .env("TEMP", dir.join("tmp"))
        .env("TMP", dir.join("tmp"))
        .env("TMPDIR", dir.join("tmp"))
        .env("UNIFIED_HOME", dir.join("data"))
        .env("UNIFIED_BUG_FILE", dir.join("bugs.jsonl"));
    // Inherited environment must not redirect config/data/usage or
    // change behaviour: $UNIFIED_CONFIG outranks cwd discovery and
    // a discovered config's data_dir outranks $UNIFIED_HOME, which
    // would silently break isolation and share state between
    // parallel tests. PATH/SystemRoot etc. stay inherited (the
    // child needs them on Windows).
    for key in [
        "UNIFIED_CONFIG",
        "UNIFIED_USAGE_FILE",
        "UNIFIED_PRICES_FILE",
        "UNIFIED_ENGINES_DIR",
        "UNIFIED_BROWSER_EXECUTABLE",
        "UNIFIED_GATEWAY_URL",
        "UNIFIED_LANG",
        "UNIFIED_BRAIN_TIMEOUT_MS",
        "UNIFIED_ADMIN_TOKEN",
        "UNIFIED_GATEWAY_ADMIN_TOKEN",
        "UNIFIED_TELEGRAM_BOT_TOKEN",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_CACHE_HOME",
        "HOMEDRIVE",
        "HOMEPATH",
    ] {
        cmd.env_remove(key);
    }
    // HOMEDRIVE+HOMEPATH are the other Windows home spelling; keep
    // them consistent with USERPROFILE instead of the runner's.
    #[cfg(windows)]
    {
        let text = dir.display().to_string();
        let bytes = text.as_bytes();
        if bytes.len() > 2 && bytes[1] == b':' {
            cmd.env("HOMEDRIVE", &text[..2]);
            cmd.env("HOMEPATH", &text[2..]);
        }
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // Write stdin on its own thread while wait_with_output drains
    // stdout/stderr. Writing synchronously first can deadlock
    // against a child filling its stdout pipe, and for the
    // stdin-cap test the child legitimately exits after reading
    // cap+1 bytes without consuming the rest: the remaining write
    // then fails with BrokenPipe. That race is rare on Unix (the
    // last bytes usually fit the pipe buffer) but common on
    // Windows, and unwrap() turned it into a test failure even
    // though the child behaved exactly as specified.
    let mut child_stdin = child.stdin.take().unwrap();
    let input = stdin.to_vec();
    let writer = std::thread::spawn(move || {
        let result = child_stdin.write_all(&input);
        drop(child_stdin);
        result
    });
    let out = child.wait_with_output().unwrap();
    match writer.join() {
        Ok(Ok(())) => {}
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::BrokenPipe => {}
        Ok(Err(e)) => panic!("writing child stdin: {e}"),
        Err(_) => panic!("stdin writer thread panicked"),
    }
    remove_dir_best_effort(&dir);
    Out {
        code: out.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

fn assert_usage(args: &[&str]) {
    let out = run(args);
    assert_eq!(
        out.code, 2,
        "{args:?} must be a usage error, got {} stdout={} stderr={}",
        out.code, out.stdout, out.stderr
    );
}

#[test]
fn duplicate_and_swallowed_value_flags_are_usage_errors() {
    // wave10 parse_opts: a second --model silently overwrote the first.
    assert_usage(&["chat", "--model=a", "--model=b", "hi"]);
    // --model swallowed the known --json flag as its value.
    assert_usage(&["chat", "--model", "--json", "hi"]);
    // wave11 parse_cli_args: duplicate value flags overwrote silently.
    assert_usage(&["behavior", "set", "--mode=guide", "--mode=do"]);
    // A value flag swallowed the known --json switch.
    assert_usage(&["goal", "plan", "--workspace", "--json", "do", "it"]);
    // Duplicate pagination flags: first silently won.
    assert_usage(&["skills", "search", "rust", "--limit=1", "--limit=2"]);
    assert_usage(&["behavior", "timeline", "--limit=1", "--limit=2"]);
    // Duplicate probe ports: first silently won.
    assert_usage(&["browser-use", "probe", "--port=9222", "--port=9223"]);
}

#[test]
fn positional_text_with_equals_is_not_a_flag() {
    // parse_cli_args treated any `x=1` positional as an unknown flag.
    let out = run(&["goal", "plan", "--json", "set", "x=1", "now"]);
    assert_eq!(out.code, 0, "stdout={} stderr={}", out.stdout, out.stderr);
    assert!(out.stdout.contains("x=1"), "{}", out.stdout);
    // A switch given a value must say so, not "unknown flag --json".
    let out = run(&["behavior", "set", "--json=true", "--mode=guide"]);
    assert_eq!(out.code, 2, "{}", out.stderr);
    assert!(
        out.stderr.contains("does not take a value"),
        "{}",
        out.stderr
    );
}

#[test]
fn json_input_ambiguity_and_size_cap() {
    // Both inline and file actions: the file silently won. The
    // ambiguity must be reported before any file access, so the
    // path deliberately does not exist. It is built portably:
    // `/nonexistent/...` is a Unix absolute path that on Windows
    // resolves against the current drive's root, where it could
    // exist or fail differently.
    let missing = std::env::temp_dir()
        .join(format!(
            "unified-bughunt-missing-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::SeqCst)
        ))
        .join("actions.json");
    let missing_arg = format!("--actions-file={}", missing.display());
    assert_usage(&[
        "browser-use",
        "plan",
        "--actions=[{\"type\":\"screenshot\"}]",
        &missing_arg,
        "objective",
    ]);
    // Oversize actions file was read and parsed without any cap.
    // Fresh unique dir: the old fixed per-pid name could survive a
    // Windows cleanup failure and the next run's fs::write would
    // then truncate a file antivirus still held open.
    let dir = fresh_temp_dir("big");
    let file = dir.join("actions.json");
    let mut body = String::from("[{\"type\":\"screenshot\"}]");
    body.push_str(&" ".repeat(4 * 1024 * 1024));
    std::fs::write(&file, body).unwrap();
    let arg = format!("--actions-file={}", file.display());
    let out = run(&["browser-use", "plan", &arg, "objective"]);
    remove_dir_best_effort(&dir);
    assert_eq!(out.code, 2, "stdout={} stderr={}", out.stdout, out.stderr);
    assert!(out.stderr.contains("exceeds"), "{}", out.stderr);
}

#[test]
fn ignored_extra_arguments_are_usage_errors() {
    assert_usage(&["--version", "junk"]);
    assert_usage(&["version", "junk"]);
    assert_usage(&["media-call", "ali-studio/probe", "{}", "extra"]);
    assert_usage(&["scan", "127.0.0.1", "80", "extra"]);
    assert_usage(&["news-fetch", "https://example.com/feed", "extra"]);
    assert_usage(&["dag-demo", "extra"]);
    assert_usage(&["engines", "probe", "--bogus"]);
    assert_usage(&["engines", "ffmpeg-native", "extra"]);
    assert_usage(&["agent", "summary", "extra"]);
    assert_usage(&["agent", "tools", "extra"]);
    assert_usage(&["agent", "prompt", "--bogus", "hello"]);
    // Added after the fix: before it, `brain eval extra` started a
    // full training run and `brain predict --bogus` trained too.
    assert_usage(&["brain", "eval", "extra"]);
    assert_usage(&["brain", "predict", "--bogus", "hello"]);
    // Stopping everything must not happen on a mistyped extra word.
    assert_usage(&["goal", "stop", "typo"]);
    assert_usage(&["behavior", "stop", "typo"]);
    assert_usage(&["behavior", "status", "extra"]);
    assert_usage(&["goal", "run", "some-id", "extra"]);
    assert_usage(&["goal", "schedule", "some-id", "extra"]);
    // Dead pagination flags on skills count.
    assert_usage(&["skills", "count", "--limit=5"]);
    // Behavior set with nothing to set was a silent no-op success.
    assert_usage(&["behavior", "set"]);
    assert_usage(&["behavior", "set", "--json"]);
}

#[test]
fn surface_plan_dead_flags_and_bad_dimensions() {
    // --width=abc was silently dropped and the plan succeeded.
    assert_usage(&[
        "computer-use",
        "plan",
        "--actions=[{\"type\":\"screenshot\"}]",
        "--width=abc",
        "objective",
    ]);
    assert_usage(&[
        "computer-use",
        "plan",
        "--actions=[{\"type\":\"screenshot\"}]",
        "--width=0",
        "objective",
    ]);
    // Flags that do nothing on this surface/subcommand.
    assert_usage(&[
        "browser-use",
        "plan",
        "--actions=[{\"type\":\"screenshot\"}]",
        "--port=9222",
        "objective",
    ]);
    assert_usage(&[
        "browser-use",
        "plan",
        "--actions=[{\"type\":\"screenshot\"}]",
        "--width=800",
        "objective",
    ]);
    assert_usage(&[
        "computer-use",
        "plan",
        "--actions=[{\"type\":\"screenshot\"}]",
        "--approve",
        "objective",
    ]);
    // --port and --debug-port together: one silently won.
    assert_usage(&[
        "browser-use",
        "actions",
        "--actions=[{\"type\":\"screenshot\"}]",
        "--port=9222",
        "--debug-port=9223",
        "objective",
    ]);
}

#[test]
fn memory_and_templates_dead_arguments() {
    assert_usage(&["memory", "list", "somequery"]);
    assert_usage(&["memory", "remember", "--limit=5", "hello"]);
    assert_usage(&["memory", "recall", "--category=note", "hello"]);
    assert_usage(&["templates", "list", "extra"]);
    // show with a second id silently ignored it.
    let list = run(&["templates", "list", "--json"]);
    assert_eq!(list.code, 0, "{}", list.stderr);
    assert_usage(&["templates", "show", "no-such-id", "extra"]);
}

#[test]
fn memory_chars_counts_characters_not_bytes() {
    // Four Arabic-script characters are eight UTF-8 bytes.
    let out = run(&["memory", "remember", "--json", "\u{633}\u{644}\u{627}\u{645}"]);
    assert_eq!(out.code, 0, "{}", out.stderr);
    // Parse the JSON instead of substring-matching pretty-print
    // spacing; the argument reaches the child as UTF-16 on Windows
    // and must still count as four characters, not eight bytes.
    let v: serde_json::Value = serde_json::from_str(&out.stdout)
        .unwrap_or_else(|e| panic!("--json output is not JSON ({e}): {}", out.stdout));
    assert_eq!(v["remembered"].as_bool(), Some(true), "{v}");
    assert_eq!(v["chars"].as_u64(), Some(4), "{v}");
}

#[test]
fn chat_and_embed_flag_conflicts() {
    // Gateway-only knobs with a website site were silently ignored.
    // (Unknown site keeps this offline; the conflict must be named
    // before any site dispatch is attempted.)
    let out = run(&["chat", "--site=no-such-site", "--temperature=1", "hi"]);
    assert_eq!(out.code, 2, "{}", out.stderr);
    assert!(out.stderr.contains("temperature"), "{}", out.stderr);
    let out = run(&["chat", "--model=x", "--site=no-such-site", "hi"]);
    assert_eq!(out.code, 2, "{}", out.stderr);
    assert!(out.stderr.contains("--model"), "{}", out.stderr);
    // --debug-port without a site did nothing.
    assert_usage(&["chat", "--debug-port=9222", "hi"]);
    // Empty model names fell through to a gateway error (exit 1).
    assert_usage(&["chat", "--model=", "hi"]);
    assert_usage(&["embed", "--model=", "hi"]);
}

#[test]
fn media_tools_json_flag_actually_emits_json() {
    let out = run(&["media-tools", "--json"]);
    assert_eq!(out.code, 0, "{}", out.stderr);
    let v: serde_json::Value = serde_json::from_str(&out.stdout)
        .unwrap_or_else(|e| panic!("--json output is not JSON ({e}): {}", out.stdout));
    assert!(v["tools"].is_array(), "{v}");
    assert_eq!(v["count"].as_u64().unwrap() as usize, v["tools"].as_array().unwrap().len());
}

#[test]
fn stdin_text_is_capped() {
    // Unbounded stdin read: a >4MiB prompt was accepted whole.
    // The child reads cap+1 bytes, refuses, and exits without
    // draining the rest; the harness writer thread absorbs the
    // resulting BrokenPipe (the usual outcome on Windows) instead
    // of panicking on it.
    let mut input = vec![b'x'; 4 * 1024 * 1024 + 1];
    input.push(b'\n');
    let out = run_stdin(&["verify", "--criteria=contains:x"], &input);
    assert_eq!(out.code, 2, "stdout={} stderr={}", out.stdout, out.stderr);
    assert!(out.stderr.contains("exceeds"), "{}", out.stderr);
}
