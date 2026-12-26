//! Regression tests for the 2026-12-26 unified bug-hunt cycle.
//! Each test drives the real binary in an isolated temp home so no
//! user state is touched. Usage errors must exit 2 and must never
//! silently ignore, overwrite, or swallow arguments.

use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

static SEQ: AtomicUsize = AtomicUsize::new(0);

struct Out {
    code: i32,
    stdout: String,
    stderr: String,
}

fn run(args: &[&str]) -> Out {
    run_stdin(args, b"")
}

fn run_stdin(args: &[&str], stdin: &[u8]) -> Out {
    let n = SEQ.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "unified-bughunt-{}-{n}",
        std::process::id()
    ));
    std::fs::create_dir_all(dir.join("data")).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_unified"))
        .args(args)
        .current_dir(&dir)
        .env("HOME", &dir)
        .env("UNIFIED_HOME", dir.join("data"))
        .env("UNIFIED_BUG_FILE", dir.join("bugs.jsonl"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(stdin).unwrap();
    let out = child.wait_with_output().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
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
    // Both inline and file actions: the file silently won.
    assert_usage(&[
        "browser-use",
        "plan",
        "--actions=[{\"type\":\"screenshot\"}]",
        "--actions-file=/nonexistent/actions.json",
        "objective",
    ]);
    // Oversize actions file was read and parsed without any cap.
    let dir = std::env::temp_dir().join(format!(
        "unified-bughunt-big-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("actions.json");
    let mut body = String::from("[{\"type\":\"screenshot\"}]");
    body.push_str(&" ".repeat(4 * 1024 * 1024));
    std::fs::write(&file, body).unwrap();
    let arg = format!("--actions-file={}", file.display());
    let out = run(&["browser-use", "plan", &arg, "objective"]);
    let _ = std::fs::remove_dir_all(&dir);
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
    assert!(out.stdout.contains("\"chars\": 4"), "{}", out.stdout);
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
    let mut input = vec![b'x'; 4 * 1024 * 1024 + 1];
    input.push(b'\n');
    let out = run_stdin(&["verify", "--criteria=contains:x"], &input);
    assert_eq!(out.code, 2, "stdout={} stderr={}", out.stdout, out.stderr);
    assert!(out.stderr.contains("exceeds"), "{}", out.stderr);
}
