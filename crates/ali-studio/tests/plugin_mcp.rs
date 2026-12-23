//! Plugin/MCP round: MCP over HTTP with a real HTTP client
//! (std TcpStream), plugin discovery + consent + argv-only run of
//! the example ffprobe plugin, and review comments end-to-end
//! through a saved .aliproject + HTML export. Synthetic media.

use ali_studio::plugins::*;
use ali_studio::project_file::AliProject;
use ali_studio::{FfmpegEngine, Project, Timeline};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "ali-studio-plugin-mcp-{tag}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn post(addr: std::net::SocketAddr, token: &str, session: Option<&str>, body: &str) -> String {
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(15))).unwrap();
    let mut req = format!(
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nAuthorization: Bearer {token}\r\n",
        body.len()
    );
    if let Some(id) = session {
        req.push_str(&format!("Mcp-Session-Id: {id}\r\n"));
    }
    req.push_str("\r\n");
    req.push_str(body);
    s.write_all(req.as_bytes()).unwrap();
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    out
}

// Bare CI runners have no ffmpeg/ffprobe: these are real-render
// integration tests, so skip gracefully there instead of failing
// on a missing external engine. Set UNIFIED_REQUIRE_FFMPEG=1 to
// force-run (and fail honestly) where the engines must exist.
fn ffmpeg_tools_available() -> bool {
    if std::env::var("UNIFIED_REQUIRE_FFMPEG").is_ok_and(|v| v == "1") {
        return true;
    }
    ["ffmpeg", "ffprobe"].iter().all(|tool| {
        std::process::Command::new(tool)
            .arg("-version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    })
}

#[test]
fn http_client_plugins_and_review_end_to_end() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("e2e");
    // Synthetic 2 s clip for the example plugin.
    let clip = d.join("clip.mp4");
    let st = Command::new("ffmpeg")
        .args([
            "-y", "-v", "error", "-f", "lavfi",
            "-i", "testsrc2=size=320x240:rate=30:duration=2",
            "-f", "lavfi", "-i", "sine=frequency=440:duration=2",
            "-shortest", "-c:v", "libx264", "-c:a", "aac",
        ])
        .arg(&clip)
        .status()
        .unwrap();
    assert!(st.success());

    // Example plugin in a temp plugins dir.
    let plugins = d.join("plugins");
    write_example(&plugins).unwrap();
    let found = discover_plugins(&plugins);
    assert_eq!(found.plugins.len(), 1);
    let manifest = &found.plugins[0];
    let mut values = BTreeMap::new();
    values.insert("input".to_string(), clip.display().to_string());
    assert!(run_plugin(manifest, &values, false).is_err(), "consent gate");
    let run = run_plugin(manifest, &values, true).unwrap();
    assert_eq!(run.exit_code, Some(0), "stderr: {}", run.stderr);
    assert!(run.stdout.contains("\"format\""), "{}", run.stdout);

    // Project with review comments, saved + reloaded + HTML.
    let mut project = AliProject::new(Project {
        name: "Review Demo".into(),
        timeline: Timeline { fps: 30, tracks: Vec::new(), markers: Vec::new() },
        ..Default::default()
    });
    let id = ali_studio::review::add_comment(
        &mut project, 45, None, "Ali", "Logo pops in late", "2026-12-15",
    )
    .unwrap();
    ali_studio::review::add_reply(&mut project, &id, "Editor", "Fixed", "").unwrap();
    let project_path = d.join("demo.aliproject");
    project.save(&project_path).unwrap();
    let loaded = AliProject::load(&project_path).unwrap();
    assert_eq!(loaded.comments.len(), 1);
    let html = ali_studio::review::review_sheet_html(&loaded);
    assert!(html.contains("00:00:01:15"), "{html}");
    assert!(html.contains("Logo pops in late"));

    // MCP over HTTP with a real client: initialize -> tools/list
    // (116) -> plugins list + review list calls -> refusal.
    let token = ali_studio::mcp_http::generate_token();
    let (addr, _handle) =
        ali_studio::mcp_http::start_http_server(FfmpegEngine, 0, token.clone()).unwrap();
    let r = post(addr, &token, None,
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"it","version":"0"}}}"#);
    let session = r
        .lines()
        .find_map(|l| l.strip_prefix("Mcp-Session-Id: "))
        .expect("session header")
        .trim()
        .to_string();
    let r = post(addr, &token, Some(&session),
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#);
    let body = r.split("\r\n\r\n").nth(1).unwrap();
    let v: serde_json::Value = serde_json::from_str(body).unwrap();
    assert_eq!(v["result"]["tools"].as_array().unwrap().len(), 179);

    let call = format!(
        r#"{{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{{"name":"ali-studio/plugins","arguments":{{"action":"list","plugins_dir":{}}}}}}}"#,
        serde_json::json!(plugins.display().to_string())
    );
    let r = post(addr, &token, Some(&session), &call);
    assert!(r.contains("probe-json"), "{r}");
    assert!(r.contains("\"isError\":false"), "{r}");

    let call = format!(
        r#"{{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{{"name":"ali-studio/review","arguments":{{"action":"list","project_file":{}}}}}}}"#,
        serde_json::json!(project_path.display().to_string())
    );
    let r = post(addr, &token, Some(&session), &call);
    assert!(r.contains("Logo pops in late"), "{r}");

    // Plugin run without consent over HTTP -> isError input.
    let call = format!(
        r#"{{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{{"name":"ali-studio/plugins","arguments":{{"action":"run","name":"probe-json","plugins_dir":{},"args":{{"input":{}}}}}}}}}"#,
        serde_json::json!(plugins.display().to_string()),
        serde_json::json!(clip.display().to_string())
    );
    let r = post(addr, &token, Some(&session), &call);
    assert!(r.contains("\"isError\":true"), "{r}");
    assert!(r.contains("consent"), "{r}");

    let _ = std::fs::remove_dir_all(&d);
}
