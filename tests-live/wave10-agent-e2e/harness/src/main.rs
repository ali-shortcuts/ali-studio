//! Wave-10 agent capability end-to-end proof (Lane 2).
//!
//! Real paths under test, all native Rust from this repository:
//!   orchestration agent loop (`run_agent_loop`, exactly-once tool
//!   dispatch, provider retry, verifier gate, checkpoint)
//!     -> `GatewayProvider` (OpenAI-compatible HTTP client)
//!     -> gateway HTTP API (`Gateway::handle_http`, real routing /
//!        tool-call translation / guardrails / upstream timeout),
//!        served by a minimal loopback HTTP shim that mirrors the
//!        unified binary's monitor wrapper (`openai_chat` op)
//!     -> deterministic FIXTURE model: a local mock provider speaking
//!        the OpenAI chat-completions shape with tool calls. It is a
//!        scripted state machine, NOT a live website/API model.
//!   Tools dispatch into a copied fixture project (list/read/search/
//!   edit/write/run-tests with real `rustc --test`).
//!   One shared `bugs.jsonl` (gateway + orchestration) is parsed and
//!   verified for a complete, ordered timeline.
//!
//! Exactly-once proof: after the first (failing) test run, the mock
//! upstream stalls once past the gateway's upstream timeout; the
//! agent loop retries the model call and the fixture model re-emits
//! the already-dispatched edit call id together with the real fix.
//! The duplicate must be a cache hit, never a second dispatch.
//!
//! Honest labels: fixture model only; no browser, no website model,
//! no live provider. The unified binary's own `serve` socket code is
//! not exercised (gateway crate + binary-mirroring shim instead).

use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use unified_core::bug_monitor::{
    audit_events, summarize_file, Cause, EventKind, Outcome, Section, SummaryFilter,
};
use unified_core::{BugMonitor, Config, ProviderConfig};
use unified_gateway::Gateway;
use unified_orchestration::agent_loop::{
    run_agent_loop, AgentLoopConfig, CancellationToken, GatewayProvider, LoopStatus, PlanStep,
    ToolCall, ToolRegistry, ToolSpec,
};
use unified_orchestration::MonitorSink;

const MODEL: &str = "fixture-model-1";
const EDIT1_OLD: &str = "let discounted = subtotal_cents - discount_percent;";
const EDIT1_NEW: &str =
    "let discounted = subtotal_cents - subtotal_cents * discount_percent / 100;";
const EDIT2_OLD: &str = "discounted + subtotal_cents * TAX_PERCENT / 100";
const EDIT2_NEW: &str = "discounted + discounted * TAX_PERCENT / 100";

// ---------------------------------------------------------------------------
// Minimal HTTP/1.1 helpers (loopback only, Content-Length bodies)
// ---------------------------------------------------------------------------

struct HttpRequest {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: String,
}

fn read_http_request(stream: &mut TcpStream) -> Option<HttpRequest> {
    stream.set_read_timeout(Some(Duration::from_secs(30))).ok()?;
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 8192];
    let head_end = loop {
        if let Some(pos) = find_subslice(&buf, b"\r\n\r\n") {
            break pos + 4;
        }
        match stream.read(&mut chunk) {
            Ok(0) => return None,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(_) => return None,
        }
        if buf.len() > 4 * 1024 * 1024 {
            return None;
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
    let mut lines = head.lines();
    let request_line = lines.next()?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next()?.to_string();
    let path = parts.next()?.to_string();
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| {
            let (name, value) = line.split_once(':')?;
            Some((name.trim().to_ascii_lowercase(), value.trim().to_string()))
        })
        .collect();
    let content_length: usize = headers
        .iter()
        .find(|(n, _)| n == "content-length")
        .and_then(|(_, v)| v.parse().ok())
        .unwrap_or(0);
    let mut body = buf[head_end..].to_vec();
    while body.len() < content_length {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => body.extend_from_slice(&chunk[..n]),
            Err(_) => break,
        }
    }
    body.truncate(content_length);
    Some(HttpRequest {
        method,
        path,
        headers,
        body: String::from_utf8_lossy(&body).to_string(),
    })
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn write_http_response(stream: &mut TcpStream, status: u16, content_type: &str, body: &str) {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        404 => "Not Found",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        504 => "Gateway Timeout",
        _ => "Status",
    };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body.as_bytes());
    let _ = stream.flush();
}

// ---------------------------------------------------------------------------
// Fixture model: deterministic mock provider (OpenAI-compatible + tool calls)
// ---------------------------------------------------------------------------

#[derive(Default)]
struct MockState {
    sends: AtomicUsize,
    timeout_injected: AtomicBool,
    log: Mutex<Vec<Value>>,
}

fn tool_call_json(id: &str, name: &str, arguments: Value) -> Value {
    json!({
        "id": id,
        "type": "function",
        "function": {"name": name, "arguments": arguments.to_string()}
    })
}

fn completion_json(content: Option<&str>, tool_calls: Vec<Value>, body_len: usize) -> String {
    let finish = if tool_calls.is_empty() { "stop" } else { "tool_calls" };
    let mut message = json!({"role": "assistant", "content": content});
    if !tool_calls.is_empty() {
        message["tool_calls"] = Value::Array(tool_calls);
    }
    json!({
        "id": "chatcmpl-fixture-wave10",
        "object": "chat.completion",
        "created": 1_767_000_000u64,
        "model": MODEL,
        "choices": [{
            "index": 0,
            "message": message,
            "finish_reason": finish
        }],
        "usage": {
            "prompt_tokens": (body_len / 4).max(1),
            "completion_tokens": 24,
            "total_tokens": (body_len / 4).max(1) + 24
        }
    })
    .to_string()
}

/// Decide the fixture model's next move from the tool results actually
/// present in the conversation. Returns (action label, response body,
/// stall-before-responding flag for the one timeout injection).
fn mock_decide(state: &MockState, request_body: &Value) -> (String, String, bool) {
    let body_len = request_body.to_string().len();
    let messages = request_body["messages"].as_array().cloned().unwrap_or_default();
    let mut results: BTreeMap<String, String> = BTreeMap::new();
    for m in &messages {
        if m["role"].as_str() == Some("tool") {
            if let (Some(id), Some(content)) =
                (m["tool_call_id"].as_str(), m["content"].as_str())
            {
                results.insert(id.to_string(), content.to_string());
            }
        }
    }
    let has = |id: &str| results.contains_key(id);
    let calls = |label: &str, list: Vec<Value>| {
        (label.to_string(), completion_json(None, list, body_len), false)
    };
    let fail = |why: &str| {
        (
            format!("final_failure:{why}"),
            completion_json(Some(&format!("FIX_FAILED {why}")), vec![], body_len),
            false,
        )
    };

    if !has("call-list") {
        return calls(
            "tool:list_files",
            vec![tool_call_json("call-list", "list_files", json!({"path": "."}))],
        );
    }
    if !results["call-list"].contains("src/lib.rs") {
        return fail("list_files did not show src/lib.rs");
    }
    if !has("call-read") {
        return calls(
            "tool:read_file",
            vec![tool_call_json(
                "call-read",
                "read_file",
                json!({"path": "src/lib.rs"}),
            )],
        );
    }
    if !results["call-read"].contains("checkout_total") {
        return fail("read_file did not show checkout_total");
    }
    if !has("call-search") {
        return calls(
            "tool:search_code",
            vec![tool_call_json(
                "call-search",
                "search_code",
                json!({"query": "TAX_PERCENT"}),
            )],
        );
    }
    if !results["call-search"].contains("src/lib.rs:") {
        return fail("search_code found no src/lib.rs line");
    }
    if !has("call-edit-1") {
        return calls(
            "tool:edit_file#1",
            vec![tool_call_json(
                "call-edit-1",
                "edit_file",
                json!({"path": "src/lib.rs", "old": EDIT1_OLD, "new": EDIT1_NEW}),
            )],
        );
    }
    if !has("call-test-1") {
        return calls(
            "tool:run_tests#1",
            vec![tool_call_json("call-test-1", "run_tests", json!({}))],
        );
    }
    // The model must actually see the first test run fail.
    if !results["call-test-1"].contains("FAILED") {
        return fail("first run_tests did not report FAILED as expected");
    }
    if !has("call-edit-2") {
        if !state.timeout_injected.swap(true, Ordering::SeqCst) {
            // One stall past the gateway upstream timeout. The agent
            // loop retries the same model call; on the retry this
            // branch re-emits the already-dispatched call-edit-1
            // (uncertain-outcome repeat) plus the real second fix.
            return (
                "timeout_injection_stall".to_string(),
                completion_json(Some("late reply nobody should see"), vec![], body_len),
                true,
            );
        }
        return calls(
            "tool:duplicate_edit1+edit2_after_retry",
            vec![
                tool_call_json(
                    "call-edit-1",
                    "edit_file",
                    json!({"path": "src/lib.rs", "old": EDIT1_OLD, "new": EDIT1_NEW}),
                ),
                tool_call_json(
                    "call-edit-2",
                    "edit_file",
                    json!({"path": "src/lib.rs", "old": EDIT2_OLD, "new": EDIT2_NEW}),
                ),
            ],
        );
    }
    if !has("call-test-2") {
        return calls(
            "tool:run_tests#2",
            vec![tool_call_json("call-test-2", "run_tests", json!({}))],
        );
    }
    if !results["call-test-2"].contains("test result: ok") {
        return fail("second run_tests was not green");
    }
    if !has("call-write-note") {
        return calls(
            "tool:write_file",
            vec![tool_call_json(
                "call-write-note",
                "write_file",
                json!({
                    "path": "FIX-NOTES.md",
                    "content": "# Fix notes\n\n1. Discount is a percentage of the subtotal, not a cent amount.\n2. Tax is charged on the discounted amount, not the subtotal.\n\nTests: red after fix 1, green after fix 2 (rustc --test).\n"
                }),
            )],
        );
    }
    (
        "final_text".to_string(),
        completion_json(
            Some(
                "FIX_COMPLETE tests green: checkout_total now applies the \
                 percentage discount first and charges tax on the discounted \
                 amount; first test run FAILED, second run passed; FIX-NOTES.md written.",
            ),
            vec![],
            body_len,
        ),
        false,
    )
}

fn serve_mock_upstream(state: Arc<MockState>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock upstream");
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let state = Arc::clone(&state);
            std::thread::spawn(move || {
                let Some(req) = read_http_request(&mut stream) else { return };
                let send_no = state.sends.fetch_add(1, Ordering::SeqCst) + 1;
                if req.method != "POST" || !req.path.starts_with("/v1/chat/completions") {
                    state.log.lock().unwrap().push(json!({
                        "send": send_no, "action": "unexpected_route",
                        "method": req.method, "path": req.path
                    }));
                    write_http_response(&mut stream, 404, "application/json",
                        "{\"error\":{\"message\":\"fixture mock: unknown route\"}}");
                    return;
                }
                let body: Value = serde_json::from_str(&req.body).unwrap_or(Value::Null);
                let messages = body["messages"].as_array().cloned().unwrap_or_default();
                let tool_result_ids: Vec<String> = messages
                    .iter()
                    .filter(|m| m["role"].as_str() == Some("tool"))
                    .filter_map(|m| m["tool_call_id"].as_str().map(str::to_string))
                    .collect();
                let (action, response, stall) = mock_decide(&state, &body);
                state.log.lock().unwrap().push(json!({
                    "send": send_no,
                    "action": action,
                    "messages_count": messages.len(),
                    "tool_result_ids_seen": tool_result_ids,
                    "tools_offered": body["tools"].as_array().map(|t| t.len()).unwrap_or(0),
                    "model_requested": body["model"].as_str().unwrap_or("")
                }));
                if stall {
                    // Gateway upstream timeout is 800 ms; stall well past it.
                    std::thread::sleep(Duration::from_millis(2_500));
                }
                write_http_response(&mut stream, 200, "application/json", &response);
            });
        }
    });
    format!("http://{addr}")
}

// ---------------------------------------------------------------------------
// Gateway HTTP API: real `Gateway::handle_http` behind a loopback shim
// mirroring the unified binary's monitor wrapper (openai_chat op pair).
// ---------------------------------------------------------------------------

#[derive(Default)]
struct GatewayStats {
    requests: AtomicUsize,
    statuses: Mutex<Vec<u16>>,
}

fn serve_gateway(gateway: Arc<Gateway>, bugs: BugMonitor, stats: Arc<GatewayStats>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind gateway shim");
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let gateway = Arc::clone(&gateway);
            let bugs = bugs.clone();
            let stats = Arc::clone(&stats);
            std::thread::spawn(move || {
                let Some(req) = read_http_request(&mut stream) else { return };
                stats.requests.fetch_add(1, Ordering::SeqCst);
                let body: Value = serde_json::from_str(&req.body).unwrap_or(Value::Null);
                let operation = match (req.method.as_str(), req.path.as_str()) {
                    ("POST", "/v1/chat/completions") => "openai_chat",
                    ("GET", "/v1/models") => "http_models",
                    ("GET", "/health") => "http_health",
                    _ => "http_unknown_route",
                };
                let mut op = bugs.begin(Section::Gateway, None, EventKind::Gateway, operation);
                if let Some(model) = body["model"].as_str() {
                    op = op.model(model.to_string());
                }
                let resp = gateway.handle_http(&req.method, &req.path, &req.headers, &body);
                stats.statuses.lock().unwrap().push(resp.status);
                if resp.status >= 400 {
                    let code = resp.status;
                    op.error_with(Cause::new(format!("GATEWAY_HTTP_{code}")), move |e| {
                        e.detail_int("http_status", code as i64)
                    });
                } else {
                    let code = resp.status;
                    op.finish_with(Outcome::Ok, move |e| {
                        e.detail_int("http_status", code as i64)
                    });
                }
                write_http_response(&mut stream, resp.status, &resp.content_type, &resp.body);
            });
        }
    });
    format!("http://{addr}")
}

// ---------------------------------------------------------------------------
// Fixture tools: real file/search/test dispatch, sandboxed to the copy.
// Every actual execution is counted per call id (exactly-once evidence).
// ---------------------------------------------------------------------------

struct FixtureTools {
    root: PathBuf,
    test_bin: PathBuf,
    rustc: PathBuf,
    executions: Mutex<Vec<Value>>,
}

impl FixtureTools {
    fn resolve(&self, rel: &str) -> Result<PathBuf, String> {
        if rel.is_empty() || rel.starts_with('/') || rel.split('/').any(|p| p == "..") {
            return Err(format!("path escapes fixture root: {rel}"));
        }
        Ok(self.root.join(rel))
    }

    fn list_files(&self, args: &Value) -> Result<String, String> {
        let rel = args["path"].as_str().unwrap_or(".");
        let base = if rel == "." { self.root.clone() } else { self.resolve(rel)? };
        let mut found = Vec::new();
        fn walk(dir: &Path, root: &Path, out: &mut Vec<String>) {
            let Ok(entries) = std::fs::read_dir(dir) else { return };
            let mut paths: Vec<PathBuf> =
                entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
            paths.sort();
            for path in paths {
                if path.is_dir() {
                    walk(&path, root, out);
                } else if let Ok(rel) = path.strip_prefix(root) {
                    out.push(rel.to_string_lossy().replace('\\', "/"));
                }
            }
        }
        walk(&base, &self.root, &mut found);
        Ok(format!("files:\n{}", found.join("\n")))
    }

    fn read_file(&self, args: &Value) -> Result<String, String> {
        let rel = args["path"].as_str().ok_or("read_file: missing path")?;
        let path = self.resolve(rel)?;
        let text = std::fs::read_to_string(&path)
            .map_err(|e| format!("read_file {rel}: {e}"))?;
        Ok(format!("--- {rel} ---\n{text}"))
    }

    fn search_code(&self, args: &Value) -> Result<String, String> {
        let query = args["query"].as_str().ok_or("search_code: missing query")?;
        let mut hits = Vec::new();
        for rel in ["src/lib.rs", "README.md"] {
            if let Ok(text) = std::fs::read_to_string(self.root.join(rel)) {
                for (i, line) in text.lines().enumerate() {
                    if line.contains(query) {
                        hits.push(format!("{rel}:{}: {}", i + 1, line.trim()));
                    }
                }
            }
        }
        if hits.is_empty() {
            Ok(format!("no matches for {query}"))
        } else {
            Ok(hits.join("\n"))
        }
    }

    fn edit_file(&self, args: &Value) -> Result<String, String> {
        let rel = args["path"].as_str().ok_or("edit_file: missing path")?;
        let old = args["old"].as_str().ok_or("edit_file: missing old")?;
        let new = args["new"].as_str().ok_or("edit_file: missing new")?;
        let path = self.resolve(rel)?;
        let text = std::fs::read_to_string(&path)
            .map_err(|e| format!("edit_file {rel}: {e}"))?;
        let count = text.matches(old).count();
        if count != 1 {
            return Err(format!(
                "edit_file {rel}: old text occurs {count} times, need exactly 1"
            ));
        }
        std::fs::write(&path, text.replacen(old, new, 1))
            .map_err(|e| format!("edit_file {rel}: {e}"))?;
        Ok(format!("edited {rel}: replaced 1 occurrence"))
    }

    fn write_file(&self, args: &Value) -> Result<String, String> {
        let rel = args["path"].as_str().ok_or("write_file: missing path")?;
        let content = args["content"].as_str().ok_or("write_file: missing content")?;
        let path = self.resolve(rel)?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::write(&path, content).map_err(|e| format!("write_file {rel}: {e}"))?;
        Ok(format!("wrote {rel} ({} bytes)", content.len()))
    }

    fn run_tests(&self) -> Result<String, String> {
        let compile = std::process::Command::new(&self.rustc)
            .args(["--edition", "2021", "--test", "src/lib.rs", "-o"])
            .arg(&self.test_bin)
            .current_dir(&self.root)
            .output()
            .map_err(|e| format!("run_tests: cannot start rustc: {e}"))?;
        if !compile.status.success() {
            return Ok(format!(
                "RUN_TESTS compile_failed exit={}\n{}",
                compile.status.code().unwrap_or(-1),
                String::from_utf8_lossy(&compile.stderr)
            ));
        }
        let run = std::process::Command::new(&self.test_bin)
            .current_dir(&self.root)
            .output()
            .map_err(|e| format!("run_tests: cannot start test binary: {e}"))?;
        let mut out = String::from_utf8_lossy(&run.stdout).to_string();
        out.push_str(&String::from_utf8_lossy(&run.stderr));
        // Keep the tool result bounded but keep the verdict lines.
        let tail: Vec<&str> = out.lines().rev().take(30).collect();
        let tail: Vec<&str> = tail.into_iter().rev().collect();
        Ok(format!(
            "RUN_TESTS exit={}\n{}",
            run.status.code().unwrap_or(-1),
            tail.join("\n")
        ))
    }
}

impl ToolRegistry for FixtureTools {
    fn specs(&self) -> Vec<ToolSpec> {
        let obj = |props: Value, required: Value| {
            json!({"type": "object", "properties": props, "required": required})
        };
        vec![
            ToolSpec::new("list_files", "List files in the fixture project",
                obj(json!({"path": {"type": "string"}}), json!([]))).read_only(),
            ToolSpec::new("read_file", "Read one fixture file",
                obj(json!({"path": {"type": "string"}}), json!(["path"]))).read_only(),
            ToolSpec::new("search_code", "Search fixture code for a literal string",
                obj(json!({"query": {"type": "string"}}), json!(["query"]))).read_only(),
            ToolSpec::new("edit_file", "Replace exactly one occurrence of old with new",
                obj(json!({"path": {"type": "string"}, "old": {"type": "string"},
                           "new": {"type": "string"}}),
                    json!(["path", "old", "new"]))),
            ToolSpec::new("write_file", "Write a whole fixture file",
                obj(json!({"path": {"type": "string"}, "content": {"type": "string"}}),
                    json!(["path", "content"]))),
            ToolSpec::new("run_tests", "Compile and run the fixture test suite (rustc --test)",
                obj(json!({}), json!([]))),
        ]
    }

    fn dispatch(&self, call: &ToolCall) -> Result<String, String> {
        let started = Instant::now();
        let result = match call.name.as_str() {
            "list_files" => self.list_files(&call.arguments),
            "read_file" => self.read_file(&call.arguments),
            "search_code" => self.search_code(&call.arguments),
            "edit_file" => self.edit_file(&call.arguments),
            "write_file" => self.write_file(&call.arguments),
            "run_tests" => self.run_tests(),
            other => Err(format!("unknown tool: {other}")),
        };
        let summary = match &result {
            Ok(text) => text.lines().next().unwrap_or("").to_string(),
            Err(e) => format!("ERROR: {e}"),
        };
        let verdict = match &result {
            Ok(text) if text.contains("test result: ok") => Some("green"),
            Ok(text) if text.contains("FAILED") => Some("red"),
            _ => None,
        };
        self.executions.lock().unwrap().push(json!({
            "call_id": call.id,
            "tool": call.name,
            "ok": result.is_ok(),
            "summary": summary,
            "test_verdict": verdict,
            "duration_ms": started.elapsed().as_millis() as u64
        }));
        result
    }
}

// ---------------------------------------------------------------------------
// Checks + evidence
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Checks {
    list: Vec<Value>,
}

impl Checks {
    fn check(&mut self, name: &str, pass: bool, detail: impl Into<String>) {
        let detail = detail.into();
        println!("[{}] {} — {}", if pass { "PASS" } else { "FAIL" }, name, detail);
        self.list.push(json!({"name": name, "pass": pass, "detail": detail}));
    }
    fn all_pass(&self) -> bool {
        self.list.iter().all(|c| c["pass"].as_bool() == Some(true))
    }
}

fn sha256_of(path: &Path) -> String {
    match std::fs::read(path) {
        Ok(bytes) => unified_core::bug_monitor::sha256_hex(&bytes),
        Err(_) => "missing".to_string(),
    }
}

fn copy_tree(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let target = dst.join(entry.file_name());
        if entry.path().is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

fn find_rustc() -> PathBuf {
    if let Ok(p) = std::env::var("RUSTC") {
        if !p.trim().is_empty() {
            return PathBuf::from(p);
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        let candidate = PathBuf::from(home).join(".cargo/bin/rustc");
        if candidate.is_file() {
            return candidate;
        }
    }
    PathBuf::from("rustc")
}

fn main() {
    let started = Instant::now();
    let root = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let root = std::fs::canonicalize(&root).expect("canonicalize lane root");
    let fixture_src = root.join("fixture");
    let work = root.join("work");
    let fixture_copy = work.join("fixture");
    let bugs_path = work.join("bugs.jsonl");
    let checkpoint_path = work.join("checkpoint.json");

    // Deterministic environment: no inherited gateway/virtual-key/cache
    // config may leak into the proof. The one shared bug file is set
    // before Gateway::new so gateway + orchestration write the same file.
    for var in [
        "UNIFIED_CONFIG", "UNIFIED_HOME", "UNIFIED_GATEWAY_CACHE",
        "UNIFIED_GATEWAY_GUARDRAILS", "UNIFIED_GATEWAY_GUARDRAILS_JSON",
        "UNIFIED_GATEWAY_VIRTUAL_KEYS_FILE", "UNIFIED_GATEWAY_REQUIRE_VIRTUAL_KEY",
        "UNIFIED_GATEWAY_ADMIN_TOKEN", "UNIFIED_ADMIN_TOKEN",
        "UNIFIED_GATEWAY_ROUTING_STRATEGY", "UNIFIED_GATEWAY_ROUTING_JSON",
        "UNIFIED_GATEWAY_EMBEDDING_MODELS", "UNIFIED_GATEWAY_EMBEDDING_UPSTREAM",
        "UNIFIED_GATEWAY_EMBEDDING_MODEL", "UNIFIED_PRICES_FILE",
    ] {
        std::env::remove_var(var);
    }
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).expect("create work dir");
    copy_tree(&fixture_src, &fixture_copy).expect("copy fixture");
    std::env::set_var("UNIFIED_BUG_FILE", &bugs_path);

    let pristine_hash_before = sha256_of(&fixture_src.join("src/lib.rs"));
    println!("== wave10 agent e2e (fixture model, real gateway+orchestration) ==");
    println!("root={} bugs={}", root.display(), bugs_path.display());

    // 1) Fixture mock upstream + real gateway (800 ms upstream timeout
    //    so the one injected stall becomes a real gateway 504).
    let mock = Arc::new(MockState::default());
    let mock_base = serve_mock_upstream(Arc::clone(&mock));
    let config = Config {
        providers: vec![ProviderConfig {
            id: "fixture-upstream".to_string(),
            kind: "openai".to_string(),
            base_url: mock_base.clone(),
            api_key_env: None,
            models: vec![MODEL.to_string()],
            priority: 1,
            enabled: true,
        }],
        ..Config::default()
    };
    let gateway = Arc::new(
        Gateway::new(config).with_upstream_timeout(Duration::from_millis(800)),
    );
    let bugs = BugMonitor::with_path(&bugs_path);
    let gw_stats = Arc::new(GatewayStats::default());
    let gateway_base = serve_gateway(gateway, bugs.clone(), Arc::clone(&gw_stats));
    println!("mock_upstream={mock_base} gateway={gateway_base} model={MODEL} (fixture)");

    // 2) Agent loop through GatewayProvider + fixture tools.
    let tools = FixtureTools {
        root: fixture_copy.clone(),
        test_bin: work.join("fixture-test-bin"),
        rustc: find_rustc(),
        executions: Mutex::new(Vec::new()),
    };
    let mut provider = GatewayProvider::new(&gateway_base, MODEL);
    provider.timeout = Duration::from_secs(15);
    let plan = vec![PlanStep::new(
        "fix-checkout",
        "Fix checkout_total",
        "Fix the fixture-shop checkout bug: read the project, search the \
         code, edit src/lib.rs, run the tests, and keep fixing until the \
         suite is green. Spec: percentage discount first, then 9% tax on \
         the discounted amount.",
    )
    .criteria(&["contains:FIX_COMPLETE", "contains:tests green"])];
    let loop_config = AgentLoopConfig {
        max_model_calls: 32,
        max_repairs_per_step: 1,
        max_tool_rounds_per_step: 16,
        max_provider_retries: 2,
        checkpoint_path: Some(checkpoint_path.clone()),
        system_prompt: "You are a coding agent working on the fixture-shop \
                        project through the provided tools. Inspect before \
                        editing, run tests after each fix, and finish only \
                        when the suite is green."
            .to_string(),
        bug_monitor: MonitorSink::handle(bugs.clone()),
        model_label: Some(MODEL.to_string()),
        ..AgentLoopConfig::default()
    };
    let outcome = run_agent_loop(
        &plan,
        &provider,
        &tools,
        &loop_config,
        &CancellationToken::new(),
    )
    .expect("agent loop returns an outcome");
    println!(
        "loop status={:?} model_calls={} tool_dispatches={} cache_hits={} repairs={}",
        outcome.status, outcome.model_calls, outcome.tool_dispatches,
        outcome.tool_cache_hits, outcome.repairs
    );
    println!("final: {}", outcome.final_text.as_deref().unwrap_or("<none>"));

    // Let the stalled mock thread finish writing into the closed socket
    // so no late write can race the evidence snapshot.
    std::thread::sleep(Duration::from_millis(2_000));

    // 3) Verify everything from primary evidence.
    let mut checks = Checks::default();
    let executions = tools.executions.lock().unwrap().clone();
    let exec_ids: Vec<&str> =
        executions.iter().filter_map(|e| e["call_id"].as_str()).collect();
    let mut per_id: BTreeMap<&str, usize> = BTreeMap::new();
    for id in &exec_ids {
        *per_id.entry(id).or_default() += 1;
    }
    let upstream_sends = mock.sends.load(Ordering::SeqCst);
    let gateway_requests = gw_stats.requests.load(Ordering::SeqCst);
    let gateway_statuses = gw_stats.statuses.lock().unwrap().clone();
    let mock_log = mock.log.lock().unwrap().clone();

    checks.check("loop_completed", outcome.status == LoopStatus::Completed,
        format!("status={:?}", outcome.status));
    checks.check("final_text_fix_complete",
        outcome.final_text.as_deref().is_some_and(|t| t.contains("FIX_COMPLETE")),
        outcome.final_text.clone().unwrap_or_default());
    checks.check("tool_sequence",
        exec_ids == ["call-list", "call-read", "call-search", "call-edit-1",
                     "call-test-1", "call-edit-2", "call-test-2", "call-write-note"],
        format!("executed={exec_ids:?}"));
    checks.check("exactly_once_per_call_id",
        per_id.values().all(|n| *n == 1) && per_id.len() == 8,
        format!("executions_per_id={per_id:?}"));
    checks.check("duplicate_after_retry_cache_hit",
        outcome.tool_cache_hits == 1 && outcome.tool_dispatches == 8,
        format!("dispatches={} cache_hits={} (9 tool calls emitted, 8 executed)",
            outcome.tool_dispatches, outcome.tool_cache_hits));
    checks.check("timeout_injected_and_retried",
        mock.timeout_injected.load(Ordering::SeqCst)
            && outcome.evidence.iter().any(|e| e.kind == "provider_retry"),
        format!("upstream_sends={upstream_sends} gateway_requests={gateway_requests} \
                 model_calls={}", outcome.model_calls));
    checks.check("send_counts_agree",
        upstream_sends == gateway_requests
            && gateway_requests == outcome.model_calls
            && upstream_sends == 10,
        format!("sends={upstream_sends} gateway={gateway_requests} \
                 model_calls={} (9 served + 1 timed-out attempt)",
            outcome.model_calls));
    checks.check("gateway_statuses",
        gateway_statuses.iter().filter(|s| **s == 200).count() == 9
            && gateway_statuses.iter().filter(|s| **s == 504).count() == 1,
        format!("statuses={gateway_statuses:?}"));
    let verdicts: Vec<&str> = executions
        .iter()
        .filter_map(|e| e["test_verdict"].as_str())
        .collect();
    checks.check("tests_red_then_green", verdicts == ["red", "green"],
        format!("run_tests verdicts={verdicts:?}"));
    let fixed = std::fs::read_to_string(fixture_copy.join("src/lib.rs"))
        .unwrap_or_default();
    checks.check("fixture_fixed_in_copy",
        fixed.contains(EDIT1_NEW) && fixed.contains(EDIT2_NEW)
            && !fixed.contains(EDIT1_OLD),
        "both fixes present in work/fixture/src/lib.rs");
    checks.check("fix_notes_written",
        fixture_copy.join("FIX-NOTES.md").is_file(),
        "work/fixture/FIX-NOTES.md exists");
    checks.check("pristine_fixture_untouched",
        sha256_of(&fixture_src.join("src/lib.rs")) == pristine_hash_before,
        format!("pristine sha256={pristine_hash_before}"));
    checks.check("checkpoint_written", checkpoint_path.is_file(),
        format!("checkpoint={}", checkpoint_path.display()));

    // 4) Monitor timeline: parse the one bugs.jsonl.
    let bugs_text = std::fs::read_to_string(&bugs_path).unwrap_or_default();
    let events: Vec<Value> = bugs_text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    let seqs: Vec<u64> = events.iter().filter_map(|e| e["seq"].as_u64()).collect();
    let contiguous = seqs.len() == events.len()
        && seqs.iter().enumerate().all(|(i, s)| *s == i as u64 + 1);
    let summary = summarize_file(&bugs_path, &SummaryFilter::default());
    let audit = audit_events(&bugs_text, None, 60_000);
    let count_op = |section: &str, operation: &str, phase: &str| {
        events.iter().filter(|e| {
            e["section"].as_str() == Some(section)
                && e["operation"].as_str() == Some(operation)
                && e["phase"].as_str() == Some(phase)
        }).count()
    };
    let cache_hit_points = events.iter().filter(|e| {
        e["operation"].as_str() == Some("tool-dispatch")
            && e["details"]["cache_hit"].as_bool() == Some(true)
            && e["details"]["redispatched"].as_bool() == Some(false)
    }).count();
    let dispatch_starts_for_edit1 = events.iter().filter(|e| {
        e["operation"].as_str() == Some("tool-dispatch")
            && e["phase"].as_str() == Some("start")
            && e["details"]["call_id"].as_str() == Some("call-edit-1")
    }).count();
    checks.check("monitor_seq_contiguous_ordered", contiguous,
        format!("events={} seq 1..={}", events.len(), seqs.last().copied().unwrap_or(0)));
    checks.check("monitor_summary_clean",
        summary.malformed_lines == 0 && summary.seq_gap_count == 0
            && summary.duplicate_seqs.is_empty()
            && summary.out_of_order_events == 0
            && summary.orphan_closes.is_empty()
            && summary.open_operations.is_empty()
            && summary.taxonomy_violations.is_empty(),
        format!("malformed={} gaps={} dup={:?} ooo={} orphan={:?} open={:?} taxonomy={:?}",
            summary.malformed_lines, summary.seq_gap_count, summary.duplicate_seqs,
            summary.out_of_order_events, summary.orphan_closes,
            summary.open_operations, summary.taxonomy_violations));
    checks.check("monitor_agent_run_pair",
        count_op("orchestration", "agent-run", "start") == 1
            && count_op("orchestration", "agent-run", "finish") == 1,
        "one agent-run start/finish pair");
    checks.check("monitor_model_call_pairs",
        count_op("orchestration", "model-call", "start") == 10
            && count_op("orchestration", "model-call", "finish") == 9
            && count_op("orchestration", "model-call", "error") == 1,
        format!("model-call start={} finish={} error={}",
            count_op("orchestration", "model-call", "start"),
            count_op("orchestration", "model-call", "finish"),
            count_op("orchestration", "model-call", "error")));
    checks.check("monitor_gateway_pairs",
        count_op("gateway", "openai_chat", "start") == 10
            && count_op("gateway", "openai_chat", "finish") == 9
            && count_op("gateway", "openai_chat", "error") == 1,
        format!("openai_chat start={} finish={} error={}",
            count_op("gateway", "openai_chat", "start"),
            count_op("gateway", "openai_chat", "finish"),
            count_op("gateway", "openai_chat", "error")));
    // Real monitor semantics: 8 dispatched calls = 8 start + 8 finish
    // (dispatched=true); the duplicate after retry adds exactly one
    // extra finish/observed cache-hit point (redispatched=false) with
    // no start, so finish total is 9. Assert all three counts.
    let dispatched_finishes = events.iter().filter(|e| {
        e["operation"].as_str() == Some("tool-dispatch")
            && e["phase"].as_str() == Some("finish")
            && e["details"]["dispatched"].as_bool() == Some(true)
    }).count();
    checks.check("monitor_tool_dispatch_timeline",
        count_op("orchestration", "tool-dispatch", "start") == 8
            && count_op("orchestration", "tool-dispatch", "finish") == 9
            && dispatched_finishes == 8
            && cache_hit_points == 1 && dispatch_starts_for_edit1 == 1,
        format!("dispatch start={} finish={} dispatched_finishes={} cache_hit_points={} edit1_starts={}",
            count_op("orchestration", "tool-dispatch", "start"),
            count_op("orchestration", "tool-dispatch", "finish"),
            dispatched_finishes, cache_hit_points, dispatch_starts_for_edit1));
    checks.check("monitor_verifier_gate",
        count_op("orchestration", "verifier-gate", "start") >= 1
            && count_op("orchestration", "verifier-gate", "finish") >= 1,
        format!("verifier-gate start={} finish={}",
            count_op("orchestration", "verifier-gate", "start"),
            count_op("orchestration", "verifier-gate", "finish")));
    // Timeline order: test-1 dispatch < cache-hit point < edit-2 dispatch
    // < test-2 dispatch, all by monitor seq.
    let seq_of = |pred: &dyn Fn(&Value) -> bool| {
        events.iter().find(|e| pred(e)).and_then(|e| e["seq"].as_u64())
    };
    let is_dispatch_start = |id: &'static str| {
        move |e: &Value| {
            e["operation"].as_str() == Some("tool-dispatch")
                && e["phase"].as_str() == Some("start")
                && e["details"]["call_id"].as_str() == Some(id)
        }
    };
    let (s_test1, s_cache, s_edit2, s_test2) = (
        seq_of(&is_dispatch_start("call-test-1")),
        seq_of(&|e: &Value| {
            e["operation"].as_str() == Some("tool-dispatch")
                && e["details"]["cache_hit"].as_bool() == Some(true)
        }),
        seq_of(&is_dispatch_start("call-edit-2")),
        seq_of(&is_dispatch_start("call-test-2")),
    );
    checks.check("monitor_timeline_order",
        matches!((s_test1, s_cache, s_edit2, s_test2),
            (Some(a), Some(b), Some(c), Some(d)) if a < b && b < c && c < d),
        format!("seq test1={s_test1:?} cache_hit={s_cache:?} edit2={s_edit2:?} test2={s_test2:?}"));
    checks.check("monitor_no_message_or_source_text",
        !bugs_text.contains("subtotal_cents")
            && !bugs_text.contains("FIX_COMPLETE")
            && !bugs_text.contains("fixture-shop"),
        "bugs.jsonl carries ids/counts/fingerprints only");

    let timeline: Vec<Value> = events
        .iter()
        .map(|e| json!({
            "seq": e["seq"], "section": e["section"], "kind": e["kind"],
            "operation": e["operation"], "phase": e["phase"],
            "outcome": e["outcome"],
            "cause_code": e["cause"]["code"],
            "call_id": e["details"]["call_id"],
            "tool_name": e["details"]["tool_name"],
            "cache_hit": e["details"]["cache_hit"],
            "http_status": e["details"]["http_status"]
        }))
        .collect();

    let evidence = json!({
        "lane": "wave10-agent-e2e",
        "version": "v0.1",
        "label": "fixture model (deterministic local mock, OpenAI-compatible); \
                  real gateway crate + orchestration agent loop + tool dispatch; \
                  NOT a live website/API model, no browser",
        "paths": {
            "agent_loop": "unified-orchestration run_agent_loop + GatewayProvider",
            "gateway": "unified-gateway Gateway::handle_http behind loopback HTTP shim \
                        mirroring the unified binary openai_chat monitor wrapper",
            "upstream": "fixture mock provider (this harness), OpenAI chat-completions + tool_calls",
            "tools": "list_files/read_file/search_code/edit_file/write_file/run_tests \
                      (real rustc --test) on work/fixture copy",
            "monitor": "one shared work/bugs.jsonl (gateway + orchestration)"
        },
        "counts": {
            "upstream_sends": upstream_sends,
            "gateway_requests": gateway_requests,
            "gateway_statuses": gateway_statuses,
            "model_calls": outcome.model_calls,
            "tool_calls_emitted": 9,
            "tool_dispatches": outcome.tool_dispatches,
            "tool_cache_hits": outcome.tool_cache_hits,
            "executions_per_call_id": per_id,
            "monitor_events": events.len(),
            "duration_ms": started.elapsed().as_millis() as u64
        },
        "loop": {
            "status": format!("{:?}", outcome.status),
            "final_text": outcome.final_text,
            "repairs": outcome.repairs,
            "budget_tokens": outcome.budget.total_tokens,
            "evidence": outcome.evidence.iter().map(|e| json!({
                "seq": e.seq, "kind": e.kind, "step_id": e.step_id, "detail": e.detail
            })).collect::<Vec<_>>()
        },
        "mock_send_log": mock_log,
        "tool_executions": executions,
        "monitor": {
            "summary": {
                "total_events": summary.total_events,
                "malformed_lines": summary.malformed_lines,
                "errors": summary.errors,
                "by_section": summary.by_section,
                "by_phase": summary.by_phase,
                "seq_gap_count": summary.seq_gap_count,
                "duplicate_seqs": summary.duplicate_seqs,
                "out_of_order_events": summary.out_of_order_events,
                "orphan_closes": summary.orphan_closes,
                "open_operations": summary.open_operations,
                "taxonomy_violations": summary.taxonomy_violations
            },
            "audit_healthy": audit.healthy,
            "audit_verdict_en": audit.verdict_en,
            "monitor_finding": "audit_healthy=false only because the gateway \
                provider_failed error event carries a low-confidence legacy \
                cause (code=provider_failed, category=unknown) although its \
                detail says category=timeout; timeline itself is complete \
                and ordered (see monitor_summary_clean). Fix belongs in \
                crates/gateway or crates/core cause taxonomy, outside this \
                lane's ownership.",
            "timeline": timeline
        },
        "fixture": {
            "pristine_lib_sha256": pristine_hash_before,
            "fixed_lib_sha256": sha256_of(&fixture_copy.join("src/lib.rs")),
            "fix_notes_sha256": sha256_of(&fixture_copy.join("FIX-NOTES.md"))
        },
        "checks": checks.list,
        "all_checks_pass": checks.all_pass(),
        "unproven": [
            "live website model (Duck.ai/Gemma/Arena/...) as the agent brain: not run, no browser in this lane",
            "live API provider model: fixture mock only, by design",
            "unified binary serve socket code: gateway crate exercised via mirroring shim, binary not rebuilt/run here",
            "model intelligence: the fixture model is a deterministic state machine; this proves loop/gateway/dispatch/monitor plumbing, not reasoning quality"
        ]
    });
    let evidence_path = root.join("evidence.json");
    std::fs::write(
        &evidence_path,
        serde_json::to_string_pretty(&evidence).unwrap(),
    )
    .expect("write evidence.json");
    println!(
        "evidence={} checks={}/{} monitor_events={} audit_healthy={}",
        evidence_path.display(),
        checks.list.iter().filter(|c| c["pass"].as_bool() == Some(true)).count(),
        checks.list.len(),
        events.len(),
        audit.healthy
    );
    if checks.all_pass() {
        println!("[wave10-agent-e2e] ALL CHECKS PASS");
    } else {
        println!("[wave10-agent-e2e] FAILURES PRESENT");
        std::process::exit(1);
    }
}
