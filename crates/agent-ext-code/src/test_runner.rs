//! Test runner + output parsing (SWE-agent/OpenHands loop pattern:
//! edit -> run tests -> feed structured failures back to the model).
//! Parsers: cargo test, pytest, go test, jest/vitest summary lines.
//! Unknown output still yields exit-code based pass/fail.

use crate::error::{CodeError, Result};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Framework {
    Cargo,
    Pytest,
    GoTest,
    Jest,
    Unknown,
}

#[derive(Debug, Clone)]
pub struct TestCommand {
    pub framework: Framework,
    pub program: String,
    pub args: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestFailure {
    pub name: String,
    pub detail: String,
}

#[derive(Debug, Clone, Default)]
pub struct TestReport {
    pub framework: Option<Framework>,
    pub passed: usize,
    pub failed: usize,
    pub ignored: usize,
    pub failures: Vec<TestFailure>,
    pub exit_code: Option<i32>,
    pub duration_ms: u128,
    /// Tail of combined output for the model (bounded).
    pub output_tail: String,
}

impl TestReport {
    pub fn success(&self) -> bool {
        self.failed == 0 && self.exit_code == Some(0)
    }
    pub fn summary(&self) -> String {
        format!(
            "{} passed, {} failed, {} ignored (exit {:?})",
            self.passed, self.failed, self.ignored, self.exit_code
        )
    }
    pub fn to_json(&self) -> String {
        let mut out = format!(
            "{{\"passed\":{},\"failed\":{},\"ignored\":{},\"exit_code\":{},\"success\":{},\"failures\":[",
            self.passed, self.failed, self.ignored,
            self.exit_code.map(|c| c.to_string()).unwrap_or_else(|| "null".into()),
            self.success());
        for (i, f) in self.failures.iter().enumerate() {
            if i > 0 { out.push(','); }
            out.push_str(&format!(
                "{{\"name\":\"{}\",\"detail\":\"{}\"}}",
                crate::json_escape(&f.name),
                crate::json_escape(&f.detail.chars().take(2000).collect::<String>())));
        }
        out.push_str("]}");
        out
    }
}

/// Detect the test command from marker files in `root`.
pub fn detect_test_command(root: &Path) -> Option<TestCommand> {
    // Marker must be a file: a directory named Cargo.toml used to
    // select cargo for a JS project.
    let has = |n: &str| root.join(n).is_file();
    if has("Cargo.toml") {
        return Some(TestCommand { framework: Framework::Cargo, program: "cargo".into(), args: vec!["test".into()] });
    }
    if has("go.mod") {
        return Some(TestCommand { framework: Framework::GoTest, program: "go".into(), args: vec!["test".into(), "./...".into()] });
    }
    if has("pytest.ini") || has("pyproject.toml") || has("setup.py")
        || root.join("tests").is_dir() && has("requirements.txt") {
        // Windows has no real `python3`: the name resolves to the
        // Microsoft Store app-execution-alias stub, which prints an
        // install prompt and exits non-zero instead of running
        // pytest. The interpreter there is `python` (cargo/go/npm
        // need no such split: std resolves `.exe`/`.cmd` via PATHEXT).
        let python = if cfg!(windows) { "python" } else { "python3" };
        return Some(TestCommand { framework: Framework::Pytest, program: python.into(), args: vec!["-m".into(), "pytest".into(), "-q".into()] });
    }
    if has("package.json") {
        return Some(TestCommand { framework: Framework::Jest, program: "npm".into(), args: vec!["test".into(), "--silent".into()] });
    }
    None
}

fn nums_before(line: &str, word: &str) -> Option<usize> {
    // "... 3 passed ..." / "3 passed" -> 3
    let idx = line.find(word)?;
    line[..idx].split_whitespace().last()?.parse().ok()
}

pub fn parse_test_output(
    framework: Framework,
    stdout: &str,
    stderr: &str,
    exit_code: Option<i32>,
) -> TestReport {
    let combined = format!("{stdout}\n{stderr}");
    let mut r = TestReport {
        framework: Some(framework),
        exit_code,
        output_tail: combined.chars().rev().take(8000).collect::<String>()
            .chars().rev().collect(),
        ..Default::default()
    };
    match framework {
        Framework::Cargo => {
            for line in combined.lines() {
                let l = line.trim();
                if l.starts_with("test result:") {
                    // test result: ok. 12 passed; 1 failed; 2 ignored; ...
                    r.passed += nums_before(l, " passed").unwrap_or(0);
                    r.failed += nums_before(l, " failed").unwrap_or(0);
                    r.ignored += nums_before(l, " ignored").unwrap_or(0);
                } else if l.starts_with("test ") && l.ends_with("FAILED") {
                    let name = l.trim_start_matches("test ").trim_end_matches("... FAILED")
                        .trim_end_matches("FAILED").trim().to_string();
                    r.failures.push(TestFailure { name, detail: String::new() });
                }
            }
            // Attach each failure's own `---- name stdout ----`
            // block; attaching the first panic to the first failure
            // left every other failure detail-less (or wrong).
            let mut block: Option<(String, Vec<String>)> = None;
            let flush = |block: &mut Option<(String, Vec<String>)>,
                             failures: &mut Vec<TestFailure>| {
                if let Some((name, lines)) = block.take() {
                    if let Some(f) = failures.iter_mut().find(|f| f.name == name) {
                        if f.detail.is_empty() {
                            f.detail = lines.join("\n");
                        }
                    }
                }
            };
            for line in combined.lines() {
                let l = line.trim();
                if l.starts_with("---- ") && l.ends_with(" stdout ----") {
                    flush(&mut block, &mut r.failures);
                    let name = l.trim_start_matches("---- ")
                        .trim_end_matches(" stdout ----").trim().to_string();
                    block = Some((name, Vec::new()));
                } else if let Some((_, lines)) = block.as_mut() {
                    if l.is_empty() || l.starts_with("test result:") || l == "failures:" {
                        flush(&mut block, &mut r.failures);
                    } else if lines.len() < 12 {
                        lines.push(line.to_string());
                    }
                }
            }
            flush(&mut block, &mut r.failures);
            if r.failures.iter().all(|f| f.detail.is_empty()) {
                if let Some(idx) = combined.find("panicked at") {
                    let detail: String = combined[idx..].lines().take(6)
                        .collect::<Vec<_>>().join("\n");
                    if let Some(f) = r.failures.first_mut() {
                        f.detail = detail;
                    }
                }
            }
            if r.failed > 0 && r.failures.is_empty() {
                r.failures.push(TestFailure { name: "(compile or harness failure)".into(),
                    detail: r.output_tail.clone() });
            }
        }
        Framework::Pytest => {
            for line in combined.lines() {
                let l = line.trim();
                // Only the summary line counts: captured output
                // mentioning "10 passed" inflated the totals. The
                // summary starts with a count (or `=` banner) and
                // ends with the duration; collection errors count
                // as failures, not as a clean run.
                let is_summary = (l.chars().next().map(|c| c.is_ascii_digit() || c == '=')
                        .unwrap_or(false))
                    && (l.contains(" passed") || l.contains(" failed")
                        || l.contains(" error") || l.contains(" skipped")
                        || l.contains("no tests ran"));
                if is_summary {
                    if let Some(n) = nums_before(l, " passed") { r.passed = r.passed.max(n); }
                    let failed = nums_before(l, " failed").unwrap_or(0)
                        + nums_before(l, " error").unwrap_or(0);
                    r.failed = r.failed.max(failed);
                    if let Some(n) = nums_before(l, " skipped") { r.ignored = r.ignored.max(n); }
                }
                if let Some(rest) = l.strip_prefix("FAILED ") {
                    let (name, detail) = match rest.split_once(" - ") {
                        Some((n, d)) => (n.trim().to_string(), d.trim().to_string()),
                        None => (rest.trim().to_string(), String::new()),
                    };
                    r.failures.push(TestFailure { name, detail });
                }
            }
            if r.failed == 0 {
                r.failed = r.failures.len();
            }
        }
        Framework::GoTest => {
            for line in combined.lines() {
                let l = line.trim();
                // Subtests (TestA/sub) print alongside their parent;
                // counting both double-counted every subtest.
                let top = |rest: &str| !rest.split_whitespace().next()
                    .unwrap_or(rest).contains('/');
                if let Some(rest) = l.strip_prefix("--- PASS: ") {
                    if top(rest) { r.passed += 1; }
                } else if let Some(rest) = l.strip_prefix("--- FAIL: ") {
                    if top(rest) {
                        r.failed += 1;
                        let name = rest.split_whitespace().next().unwrap_or(rest).to_string();
                        r.failures.push(TestFailure { name, detail: String::new() });
                    }
                } else if let Some(rest) = l.strip_prefix("--- SKIP: ") {
                    if top(rest) { r.ignored += 1; }
                }
            }
            // go test without -v: ok/FAIL package lines
            if r.passed == 0 && r.failed == 0 {
                for line in combined.lines() {
                    if line.starts_with("ok ") || line.starts_with("ok\t") {
                        r.passed += 1;
                    } else if line.starts_with("FAIL") {
                        r.failed += 1;
                    }
                }
            }
        }
        Framework::Jest => {
            for line in combined.lines() {
                let l = line.trim();
                // Jest: "Tests: 2 failed, 10 passed, 12 total"
                // Vitest: "Tests  2 failed | 10 passed (12)"
                if l.starts_with("Tests:") || l.starts_with("Tests ") {
                    // Multi-project runs print one Tests: line per
                    // project; assigning kept only the last project's
                    // counts (and could erase an earlier failure).
                    if let Some(n) = nums_before(l, " passed") { r.passed += n; }
                    if let Some(n) = nums_before(l, " failed") { r.failed += n; }
                    if let Some(n) = nums_before(l, " skipped") { r.ignored += n; }
                }
                if let Some(rest) = l.strip_prefix("FAIL ") {
                    r.failures.push(TestFailure {
                        name: rest.split_whitespace().next().unwrap_or(rest).to_string(),
                        detail: String::new(),
                    });
                }
            }
        }
        Framework::Unknown => {
            if exit_code == Some(0) {
                r.passed = 1;
            } else {
                r.failed = 1;
                r.failures.push(TestFailure { name: "(command failed)".into(), detail: r.output_tail.clone() });
            }
        }
    }
    r
}

/// Run a test command in `root` with a hard timeout (kill on expiry).
/// NOTE for integrator: run inside your sandbox/approval layer —
/// this executes the project's own test command by design.
pub fn run_tests(root: &Path, cmd: &TestCommand, timeout_secs: u64) -> Result<TestReport> {
    let start = Instant::now();
    let mut child = Command::new(&cmd.program)
        .args(&cmd.args)
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| crate::error::io(root, e))?;
    // Drain both pipes from spawn: waiting first deadlocks once the
    // child fills the OS pipe buffer (~64KiB) — it blocks on write,
    // we block on exit, and a fast chatty test reports a false
    // timeout. Keep a bounded tail per stream (parse only needs the
    // summary, which frameworks print last).
    fn drain<R: std::io::Read + Send + 'static>(mut r: R) -> std::thread::JoinHandle<Vec<u8>> {
        std::thread::spawn(move || {
            const CAP: usize = 1 << 20;
            let mut buf = Vec::new();
            let mut chunk = [0u8; 8192];
            loop {
                match r.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        buf.extend_from_slice(&chunk[..n]);
                        if buf.len() > CAP {
                            let cut = buf.len() - CAP;
                            buf.drain(..cut);
                        }
                    }
                }
            }
            buf
        })
    }
    let out_thread = child.stdout.take().map(drain);
    let err_thread = child.stderr.take().map(drain);
    // Clamp: Instant + Duration::from_secs(u64::MAX) panics, and a
    // 0 timeout silently became 1s while the error reported 0.
    let timeout_secs = timeout_secs.clamp(1, 86_400);
    let deadline = start + Duration::from_secs(timeout_secs);
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) => {
                if Instant::now() > deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(CodeError::Timeout { secs: timeout_secs });
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => return Err(crate::error::io(root, e)),
        }
    };
    let stdout = out_thread.and_then(|t| t.join().ok()).unwrap_or_default();
    let stderr = err_thread.and_then(|t| t.join().ok()).unwrap_or_default();
    let mut report = parse_test_output(
        cmd.framework,
        &String::from_utf8_lossy(&stdout),
        &String::from_utf8_lossy(&stderr),
        status.code(),
    );
    report.duration_ms = start.elapsed().as_millis();
    Ok(report)
}


#[cfg(test)]
mod pipe_tests {
    use super::*;

    /// Marks the temp dir the re-exec'd child runs in (see below).
    const CHATTY_SENTINEL: &str = ".agent-ext-code-chatty-child";

    #[test]
    fn chatty_child_does_not_deadlock_into_false_timeout() {
        // >64KiB on both streams: previously the child blocked on a
        // full pipe nobody drained and reported a false timeout.
        //
        // The child is this test binary re-exec'd, not `python3 -c`:
        // on Windows `python3` is the Microsoft Store stub (exits
        // non-zero with an install prompt) and a real interpreter
        // may not be on PATH at all, so the old test failed there
        // before exercising the pipes. Re-exec needs no external
        // program on any platform. Child mode is selected by the
        // sentinel file in the child's working directory — the
        // parent test process runs elsewhere and never sees it.
        if std::path::Path::new(CHATTY_SENTINEL).is_file() {
            use std::io::Write;
            let xs = [b'x'; 8192];
            let ys = [b'y'; 8192];
            let mut stdout = std::io::stdout().lock();
            let mut stderr = std::io::stderr().lock();
            // Interleaved, so both pipe buffers fill at once:
            // 25 * 8KiB = 200KiB per stream, far past the ~64KiB
            // OS pipe buffer on Linux and Windows alike.
            for _ in 0..25 {
                stdout.write_all(&xs).unwrap();
                stderr.write_all(&ys).unwrap();
            }
            stdout.flush().unwrap();
            stderr.flush().unwrap();
            return;
        }
        let root = std::env::temp_dir()
            .join(format!("agent-ext-code-chatty-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join(CHATTY_SENTINEL), b"child").unwrap();
        let cmd = TestCommand {
            program: std::env::current_exe().unwrap()
                .to_string_lossy().into_owned(),
            args: vec![
                "--exact".into(),
                "test_runner::pipe_tests::chatty_child_does_not_deadlock_into_false_timeout".into(),
                "--nocapture".into(),
            ],
            framework: Framework::Unknown,
        };
        // 30s, not 10: spawning a fresh test binary on a loaded
        // Windows CI runner (AV scan included) can take seconds;
        // a real pipe deadlock still trips the timeout and fails.
        let result = run_tests(&root, &cmd, 30);
        let _ = std::fs::remove_dir_all(&root);
        let r = result.unwrap();
        assert_eq!(r.exit_code, Some(0), "output tail: {}", r.output_tail);
        // The tail is the end of stderr: proves the child actually
        // ran in chatty mode and its output was drained, rather
        // than the filter matching nothing and exiting cleanly.
        assert!(r.output_tail.contains("yyyy"),
            "chatty child output missing from tail: {:?}", r.output_tail);
    }
}
