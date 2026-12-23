//! Wave 15: hedged execution on the streaming chat path, live
//! fault injection against scripted local mock upstreams.
//!
//! Covers: slow primary / fast secondary SSE (loser socket
//! cancelled before any client byte, exactly one stream),
//! pre-commit failure failover, mid-stream failure after commit
//! (no second stream), return-immediately cancelling a concurrent
//! attempt, tool requests never hedged, disabled-by-default,
//! client disconnect cancelling the winner, JSON-answer winner,
//! both-fail pre-commit, the streaming transport cancel token
//! directly, and monitor events matching that reality.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use unified_core::{BugMonitor, Config, ProviderConfig};
use unified_gateway::routing::HedgePolicy;
use unified_gateway::Gateway;

struct Mock {
    base: String,
    hits: Arc<AtomicUsize>,
    requests: Arc<Mutex<Vec<String>>>,
}

/// Scripted HTTP upstream: reads one request per connection,
/// records it, then runs `handler`.
fn mock<F>(handler: F) -> Mock
where
    F: Fn(&mut TcpStream) + Send + Sync + 'static,
{
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let hits = Arc::new(AtomicUsize::new(0));
    let requests = Arc::new(Mutex::new(Vec::new()));
    let handler = Arc::new(handler);
    let hits_thread = Arc::clone(&hits);
    let requests_thread = Arc::clone(&requests);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut sock) = stream else { break };
            let handler = Arc::clone(&handler);
            let hits = Arc::clone(&hits_thread);
            let requests = Arc::clone(&requests_thread);
            std::thread::spawn(move || {
                let _ = sock.set_read_timeout(Some(Duration::from_secs(10)));
                let mut raw = Vec::new();
                let mut buf = [0u8; 8192];
                loop {
                    match sock.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            raw.extend_from_slice(&buf[..n]);
                            let text = String::from_utf8_lossy(&raw);
                            if let Some(split) = text.find("\r\n\r\n") {
                                let want: usize = text[..split]
                                    .lines()
                                    .find_map(|l| {
                                        l.to_ascii_lowercase()
                                            .strip_prefix("content-length:")
                                            .and_then(|v| v.trim().parse().ok())
                                    })
                                    .unwrap_or(0);
                                if text.len() - (split + 4) >= want {
                                    break;
                                }
                            }
                        }
                        Err(_) => break,
                    }
                }
                hits.fetch_add(1, Ordering::SeqCst);
                requests
                    .lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&raw).to_string());
                handler(&mut sock);
            });
        }
    });
    Mock { base: format!("http://127.0.0.1:{port}"), hits, requests }
}

fn reply_json(sock: &mut TcpStream, status: u16, body: &str) {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "Status",
    };
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = sock.write_all(resp.as_bytes());
    let _ = sock.flush();
}

/// One OpenAI SSE chunk frame carrying `text`.
fn chunk(text: &str) -> String {
    format!(
        "data: {}\n\n",
        json!({
            "id": "chatcmpl-mock", "object": "chat.completion.chunk",
            "created": 1, "model": "m1",
            "choices": [{"index": 0, "delta": {"content": text},
                         "finish_reason": null}]
        })
    )
}

fn finish_chunk() -> String {
    format!(
        "data: {}\n\ndata: [DONE]\n\n",
        json!({
            "id": "chatcmpl-mock", "object": "chat.completion.chunk",
            "created": 1, "model": "m1",
            "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}],
            "usage": {"prompt_tokens": 5, "completion_tokens": 3}
        })
    )
}

/// SSE head + frames, flushed piece by piece.
fn reply_sse(sock: &mut TcpStream, frames: &[String]) {
    let _ = sock.write_all(
        b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\
          Connection: close\r\n\r\n",
    );
    let _ = sock.flush();
    for frame in frames {
        let _ = sock.write_all(frame.as_bytes());
        let _ = sock.flush();
    }
}

fn ok_body(text: &str) -> String {
    json!({
        "choices": [{
            "message": {"role": "assistant", "content": text},
            "finish_reason": "stop"
        }],
        "usage": {"prompt_tokens": 5, "completion_tokens": 3}
    })
    .to_string()
}

fn err_body(message: &str) -> String {
    json!({"error": {"message": message}}).to_string()
}

fn provider(id: &str, base: &str, priority: i32) -> ProviderConfig {
    ProviderConfig {
        id: id.into(),
        kind: "openai".into(),
        base_url: base.into(),
        api_key_env: None,
        models: vec!["m1".into()],
        priority,
        enabled: true,
    }
}

fn gateway(primary: &Mock, secondary: &Mock, policy: HedgePolicy) -> Gateway {
    let mut cfg = Config::default();
    cfg.providers = vec![
        provider("primary", &primary.base, 1),
        provider("secondary", &secondary.base, 2),
    ];
    Gateway::new(cfg)
        .with_hedge_policy(policy)
        .with_upstream_timeout(Duration::from_secs(10))
}

fn stream_body() -> Value {
    json!({
        "model": "m1", "stream": true,
        "messages": [{"role": "user", "content": "salam"}]
    })
}

struct Collected {
    resp: unified_gateway::StreamingGatewayResponse,
    head_headers: Vec<(String, String)>,
    frames: Vec<String>,
    elapsed: Duration,
}

fn run_stream(gw: &Gateway, body: &Value) -> Collected {
    let mut head_headers: Vec<(String, String)> = Vec::new();
    let mut frames: Vec<String> = Vec::new();
    let started = Instant::now();
    let resp = gw.handle_streaming(
        "openai",
        body,
        None,
        &mut |_, _, headers| {
            head_headers = headers.to_vec();
            Ok(())
        },
        &mut |frame| {
            frames.push(frame.to_string());
            Ok(())
        },
    );
    Collected { resp, head_headers, frames, elapsed: started.elapsed() }
}

fn header(headers: &[(String, String)], name: &str) -> Option<String> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.clone())
}

fn snapshot_row(gw: &Gateway, provider: &str) -> Value {
    gw.routing_snapshot()["providers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["provider"] == provider)
        .cloned()
        .unwrap()
}

/// Wait (bounded) until the mock handler observed its socket die.
fn wait_disconnect(slot: &Arc<Mutex<Option<Instant>>>, started: Instant) -> Duration {
    for _ in 0..200 {
        if let Some(at) = *slot.lock().unwrap() {
            return at.duration_since(started);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("upstream never observed a disconnect");
}

#[test]
fn slow_primary_fast_secondary_stream_wins_once_loser_cancelled() {
    // Primary never replies: it waits to observe the disconnect
    // hedge cancellation must cause. If cancellation did not reach
    // the streaming socket, the gateway would wait out the
    // upstream timeout instead of committing the secondary.
    let disconnect_at: Arc<Mutex<Option<Instant>>> = Arc::new(Mutex::new(None));
    let disconnect = Arc::clone(&disconnect_at);
    let primary = mock(move |sock| {
        let _ = sock.set_read_timeout(Some(Duration::from_secs(10)));
        let mut buf = [0u8; 1024];
        let _ = sock.read(&mut buf); // EOF/error when cancelled
        *disconnect.lock().unwrap() = Some(Instant::now());
    });
    let secondary = mock(|sock| {
        reply_sse(sock, &[chunk("from-secondary"), finish_chunk()])
    });
    let monitor_path = std::env::temp_dir().join(format!(
        "unified-gateway-wave15-{}.jsonl",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&monitor_path);
    let mut gw = gateway(&primary, &secondary, HedgePolicy::enabled(50, 2));
    gw.bugs = BugMonitor::with_path(monitor_path.clone());

    let started = Instant::now();
    let out = run_stream(&gw, &stream_body());
    eprintln!(
        "wave15 slow-primary/fast-secondary stream: elapsed_ms={}",
        out.elapsed.as_millis()
    );

    assert_eq!(out.resp.status, 200);
    assert!(out.resp.streamed);
    assert_eq!(out.resp.provider.as_deref(), Some("secondary"));
    let joined = out.frames.concat();
    assert!(joined.contains("from-secondary"), "{joined}");
    assert!(!joined.contains("from-primary"), "{joined}");
    assert_eq!(joined.matches("[DONE]").count(), 1, "{joined}");
    assert_eq!(
        header(&out.head_headers, "x-provider").as_deref(),
        Some("secondary")
    );
    assert_eq!(header(&out.head_headers, "x-hedged").as_deref(), Some("true"));
    assert_eq!(
        header(&out.head_headers, "x-hedge-attempts").as_deref(),
        Some("2")
    );
    assert_eq!(
        header(&out.resp.headers, "x-hedged").as_deref(),
        Some("true")
    );
    assert!(
        out.elapsed < Duration::from_millis(1500),
        "hedged stream took {:?}; loser cancellation did not abort promptly",
        out.elapsed
    );
    assert_eq!(primary.hits.load(Ordering::SeqCst), 1);
    assert_eq!(secondary.hits.load(Ordering::SeqCst), 1);
    // Both upstream calls were true streaming requests.
    for m in [&primary, &secondary] {
        assert!(
            m.requests.lock().unwrap()[0].contains("\"stream\":true"),
            "{:?}",
            m.requests.lock().unwrap()
        );
    }
    let disconnect_after = wait_disconnect(&disconnect_at, started);
    eprintln!(
        "wave15 loser socket disconnect observed after_ms={}",
        disconnect_after.as_millis()
    );
    assert!(disconnect_after < Duration::from_millis(1500));
    // Exactly-once accounting: winner only.
    let winner = snapshot_row(&gw, "secondary");
    assert_eq!(winner["usage"]["requests"], 1, "{winner}");
    assert_eq!(winner["health"]["successes"], 1, "{winner}");
    let loser = snapshot_row(&gw, "primary");
    assert!(
        loser["usage"].is_null() || loser["usage"]["requests"] == 0,
        "loser recorded usage: {loser}"
    );
    assert!(
        loser["health"].is_null() || loser["health"]["requests"] == 0,
        "loser recorded health: {loser}"
    );
    // Monitor matches reality: two attempts started, one commit
    // (secondary), one discarded loser (primary, cancelled,
    // request fully sent), one hedge_won completed, and exactly
    // one stream lifecycle (the winner's).
    let _ = gw.bugs.flush();
    let raw = std::fs::read_to_string(&monitor_path).unwrap_or_default();
    let events: Vec<Value> = raw
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    let with_code = |code: &str| -> Vec<&Value> {
        events
            .iter()
            .filter(|e| e.to_string().contains(&format!("\"{code}\"")))
            .collect()
    };
    assert_eq!(with_code("hedge_attempt_started").len(), 2, "{raw}");
    let committed = with_code("hedge_committed");
    assert_eq!(committed.len(), 1, "{raw}");
    assert!(
        committed[0].to_string().contains("secondary"),
        "{}",
        committed[0]
    );
    let discarded = with_code("hedge_loser_discarded");
    assert_eq!(discarded.len(), 1, "{raw}");
    let discarded_text = discarded[0].to_string();
    assert!(discarded_text.contains("primary"), "{discarded_text}");
    assert!(discarded_text.contains("cancelled"), "{discarded_text}");
    assert!(
        discarded_text.contains("request_fully_sent")
            && discarded_text.contains("true"),
        "{discarded_text}"
    );
    let won = with_code("hedge_won");
    assert_eq!(won.len(), 1, "{raw}");
    assert!(won[0].to_string().contains("completed"), "{}", won[0]);
    assert_eq!(with_code("stream-open").len(), 1, "{raw}");
    assert_eq!(with_code("stream-end").len(), 1, "{raw}");
    let _ = std::fs::remove_file(&monitor_path);
}

#[test]
fn pre_commit_failure_fails_over_immediately_streaming() {
    let primary = mock(|sock| reply_json(sock, 500, &err_body("primary exploded")));
    let secondary = mock(|sock| {
        reply_sse(sock, &[chunk("from-secondary"), finish_chunk()])
    });
    // Delay far beyond the test: only failure-driven failover can
    // reach the secondary in time.
    let gw = gateway(&primary, &secondary, HedgePolicy::enabled(10_000, 2));
    let out = run_stream(&gw, &stream_body());
    assert_eq!(out.resp.status, 200);
    assert!(out.frames.concat().contains("from-secondary"));
    assert!(out.elapsed < Duration::from_millis(1500), "{:?}", out.elapsed);
    assert_eq!(
        header(&out.head_headers, "x-hedge-attempts").as_deref(),
        Some("2")
    );
    // Failover after a failure is not overlap: not "hedged".
    assert_eq!(header(&out.head_headers, "x-hedged"), None);
    assert_eq!(snapshot_row(&gw, "primary")["health"]["failures"], 1);
    assert_eq!(snapshot_row(&gw, "secondary")["usage"]["requests"], 1);
}

#[test]
fn mid_stream_failure_after_commit_never_starts_second_stream() {
    // Primary is slow to its first byte (so the hedge starts the
    // secondary), then wins the commit race, sends one chunk, and
    // dies mid-stream. The client must get exactly that partial
    // stream plus one terminal error event: no secondary frames,
    // exactly one terminal [DONE], usage/health recorded once.
    let primary = mock(|sock| {
        std::thread::sleep(Duration::from_millis(250));
        reply_sse(sock, &[chunk("partial-primary")]);
        // Socket drops here: truncated stream, no [DONE].
    });
    let secondary = mock(|sock| {
        std::thread::sleep(Duration::from_millis(400));
        reply_sse(sock, &[chunk("from-secondary"), finish_chunk()])
    });
    let gw = gateway(&primary, &secondary, HedgePolicy::enabled(50, 2));
    let out = run_stream(&gw, &stream_body());
    eprintln!(
        "wave15 mid-stream failure: elapsed_ms={} frames={}",
        out.elapsed.as_millis(),
        out.frames.len()
    );
    assert_eq!(out.resp.status, 200);
    assert!(out.resp.streamed);
    assert_eq!(out.resp.provider.as_deref(), Some("primary"));
    let joined = out.frames.concat();
    assert!(joined.contains("partial-primary"), "{joined}");
    assert!(!joined.contains("from-secondary"), "{joined}");
    assert_eq!(joined.matches("[DONE]").count(), 1, "{joined}");
    assert!(
        joined.contains("error"),
        "terminal error event missing: {joined}"
    );
    assert_eq!(
        out.resp.stream_terminal,
        Some(unified_gateway::streaming::StreamTerminal::UpstreamError)
    );
    // Secondary was started by the hedge delay, then cancelled as
    // the loser when the primary committed; it never served.
    assert_eq!(secondary.hits.load(Ordering::SeqCst), 1);
    let secondary_row = snapshot_row(&gw, "secondary");
    assert!(
        secondary_row["usage"].is_null()
            || secondary_row["usage"]["requests"] == 0,
        "loser recorded usage: {secondary_row}"
    );
    assert_eq!(snapshot_row(&gw, "primary")["usage"]["requests"], 1);
    assert_eq!(snapshot_row(&gw, "primary")["health"]["failures"], 1);
    // The winner's failure must not wait for the loser's 400 ms
    // reply: loser cancellation aborts it at commit.
    assert!(out.elapsed < Duration::from_millis(1500), "{:?}", out.elapsed);
}

#[test]
fn return_immediately_400_cancels_concurrent_stream_attempt() {
    // Primary answers 400 after the hedge delay already started
    // the (slow) secondary: the 400 returns at once, the
    // secondary is cancelled, and nothing reaches the client.
    let disconnect_at: Arc<Mutex<Option<Instant>>> = Arc::new(Mutex::new(None));
    let disconnect = Arc::clone(&disconnect_at);
    let primary = mock(|sock| {
        std::thread::sleep(Duration::from_millis(250));
        reply_json(sock, 400, &err_body("bad request shape"));
    });
    let secondary = mock(move |sock| {
        let _ = sock.set_read_timeout(Some(Duration::from_secs(10)));
        let mut buf = [0u8; 1024];
        let _ = sock.read(&mut buf);
        *disconnect.lock().unwrap() = Some(Instant::now());
    });
    let gw = gateway(&primary, &secondary, HedgePolicy::enabled(50, 2));
    let started = Instant::now();
    let out = run_stream(&gw, &stream_body());
    assert_eq!(out.resp.status, 400, "{:?}", out.resp.body);
    assert!(!out.resp.streamed);
    assert!(out.frames.is_empty(), "{:?}", out.frames);
    assert_eq!(primary.hits.load(Ordering::SeqCst), 1);
    assert_eq!(secondary.hits.load(Ordering::SeqCst), 1);
    assert!(wait_disconnect(&disconnect_at, started) < Duration::from_millis(1500));
    assert!(out.elapsed < Duration::from_millis(1500), "{:?}", out.elapsed);
}

#[test]
fn tool_stream_is_never_hedged_exactly_once() {
    let primary = mock(|sock| {
        std::thread::sleep(Duration::from_millis(400));
        reply_sse(sock, &[chunk("from-primary"), finish_chunk()])
    });
    let secondary = mock(|sock| {
        reply_sse(sock, &[chunk("from-secondary"), finish_chunk()])
    });
    let gw = gateway(&primary, &secondary, HedgePolicy::enabled(50, 2));
    let body = json!({
        "model": "m1", "stream": true,
        "tools": [{
            "type": "function",
            "function": {"name": "get_weather", "parameters": {"type": "object"}}
        }],
        "messages": [{"role": "user", "content": "weather?"}]
    });
    let out = run_stream(&gw, &body);
    assert_eq!(out.resp.status, 200);
    assert!(out.frames.concat().contains("from-primary"));
    assert!(out.elapsed >= Duration::from_millis(350), "{:?}", out.elapsed);
    assert_eq!(primary.hits.load(Ordering::SeqCst), 1);
    assert_eq!(
        secondary.hits.load(Ordering::SeqCst),
        0,
        "tool stream was duplicated to the secondary"
    );
    assert_eq!(header(&out.head_headers, "x-hedge-attempts"), None);
    assert!(
        primary.requests.lock().unwrap()[0].contains("get_weather"),
        "{:?}",
        primary.requests.lock().unwrap()
    );
}

#[test]
fn disabled_streaming_waits_for_slow_primary() {
    let primary = mock(|sock| {
        std::thread::sleep(Duration::from_millis(400));
        reply_sse(sock, &[chunk("from-primary"), finish_chunk()])
    });
    let secondary = mock(|sock| {
        reply_sse(sock, &[chunk("from-secondary"), finish_chunk()])
    });
    // Default policy: hedging off.
    let gw = gateway(&primary, &secondary, HedgePolicy::default());
    let out = run_stream(&gw, &stream_body());
    assert_eq!(out.resp.status, 200);
    assert!(out.frames.concat().contains("from-primary"));
    assert!(out.elapsed >= Duration::from_millis(350), "{:?}", out.elapsed);
    assert_eq!(secondary.hits.load(Ordering::SeqCst), 0);
    assert_eq!(header(&out.head_headers, "x-hedge-attempts"), None);
}

#[test]
fn client_disconnect_cancels_winner_upstream_once() {
    // Primary stalls before its first byte, secondary wins and
    // streams slowly; the client disconnects after the first
    // frame. The winner's upstream socket must be cancelled
    // promptly and partial usage recorded exactly once.
    let disconnect_at: Arc<Mutex<Option<Instant>>> = Arc::new(Mutex::new(None));
    let disconnect = Arc::clone(&disconnect_at);
    let primary = mock(|sock| {
        std::thread::sleep(Duration::from_millis(600));
        reply_sse(sock, &[chunk("from-primary"), finish_chunk()])
    });
    let secondary = mock(move |sock| {
        reply_sse(sock, &[chunk("first-frame")]);
        // Then stall until the gateway cancels this socket.
        let _ = sock.set_read_timeout(Some(Duration::from_secs(10)));
        let mut buf = [0u8; 1024];
        let _ = sock.read(&mut buf);
        *disconnect.lock().unwrap() = Some(Instant::now());
    });
    let gw = gateway(&primary, &secondary, HedgePolicy::enabled(50, 2));
    let mut frames: Vec<String> = Vec::new();
    let started = Instant::now();
    let resp = gw.handle_streaming(
        "openai",
        &stream_body(),
        None,
        &mut |_, _, _| Ok(()),
        &mut |frame| {
            frames.push(frame.to_string());
            if frames.concat().contains("first-frame") {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::BrokenPipe,
                    "client gone",
                ));
            }
            Ok(())
        },
    );
    let elapsed = started.elapsed();
    eprintln!(
        "wave15 client disconnect: elapsed_ms={}",
        elapsed.as_millis()
    );
    assert_eq!(resp.status, 200);
    assert!(resp.streamed);
    assert_eq!(resp.provider.as_deref(), Some("secondary"));
    assert_eq!(
        resp.stream_terminal,
        Some(unified_gateway::streaming::StreamTerminal::ClientDisconnected)
    );
    assert!(elapsed < Duration::from_millis(1500), "{elapsed:?}");
    assert!(wait_disconnect(&disconnect_at, started) < Duration::from_millis(1500));
    assert_eq!(snapshot_row(&gw, "secondary")["usage"]["requests"], 1);
    // Disconnect is not a provider failure.
    let winner = snapshot_row(&gw, "secondary");
    assert!(
        winner["health"].is_null() || winner["health"]["failures"] == 0,
        "{winner}"
    );
}

#[test]
fn json_answer_secondary_wins_over_slow_primary_stream() {
    // Secondary answers JSON despite stream:true; the buffered
    // reply is rendered as SSE exactly once after winning.
    let primary = mock(|sock| {
        std::thread::sleep(Duration::from_millis(600));
        reply_sse(sock, &[chunk("from-primary"), finish_chunk()])
    });
    let secondary = mock(|sock| reply_json(sock, 200, &ok_body("json-secondary")));
    let gw = gateway(&primary, &secondary, HedgePolicy::enabled(50, 2));
    let out = run_stream(&gw, &stream_body());
    assert_eq!(out.resp.status, 200);
    assert_eq!(out.resp.provider.as_deref(), Some("secondary"));
    let joined = out.frames.concat();
    assert!(joined.contains("json-secondary"), "{joined}");
    assert!(!joined.contains("from-primary"), "{joined}");
    assert_eq!(joined.matches("[DONE]").count(), 1, "{joined}");
    assert!(out.elapsed < Duration::from_millis(1500), "{:?}", out.elapsed);
    assert_eq!(snapshot_row(&gw, "secondary")["usage"]["requests"], 1);
}

#[test]
fn both_fail_pre_commit_stream_returns_error_writes_nothing() {
    let primary = mock(|sock| {
        std::thread::sleep(Duration::from_millis(300));
        reply_json(sock, 500, &err_body("primary exploded late"));
    });
    let secondary = mock(|sock| reply_json(sock, 503, &err_body("secondary overloaded")));
    let gw = gateway(&primary, &secondary, HedgePolicy::enabled(50, 2));
    let out = run_stream(&gw, &stream_body());
    assert!(out.resp.status >= 500, "{} {:?}", out.resp.status, out.resp.body);
    assert!(!out.resp.streamed);
    assert!(out.frames.is_empty(), "{:?}", out.frames);
    assert!(
        out.resp.body.as_deref().unwrap_or("").contains("primary exploded late"),
        "{:?}",
        out.resp.body
    );
    assert_eq!(primary.hits.load(Ordering::SeqCst), 1);
    assert_eq!(secondary.hits.load(Ordering::SeqCst), 1);
    assert_eq!(snapshot_row(&gw, "primary")["health"]["failures"], 1);
    assert_eq!(snapshot_row(&gw, "secondary")["health"]["failures"], 1);
}

#[test]
fn streaming_transport_cancel_aborts_slow_upstream() {
    let upstream = mock(|sock| {
        let _ = sock.set_read_timeout(Some(Duration::from_secs(10)));
        let mut buf = [0u8; 1024];
        let _ = sock.read(&mut buf); // EOF when the client cancels
    });
    let cancel = unified_gateway::tls::RequestCancel::new();
    let cancel_thread = cancel.clone();
    let url = format!("{}/v1/chat/completions", upstream.base);
    let started = Instant::now();
    let worker = std::thread::spawn(move || {
        unified_gateway::streaming::open_upstream_stream_cancellable(
            "POST",
            &url,
            &[("Content-Type".to_string(), "application/json".to_string())],
            Some("{}"),
            Duration::from_secs(10),
            None,
            Some(&cancel_thread),
        )
        .map(|_| ())
    });
    std::thread::sleep(Duration::from_millis(150));
    cancel.cancel();
    let result = worker.join().unwrap();
    let elapsed = started.elapsed();
    eprintln!(
        "wave15 transport cancel: elapsed_ms={}",
        elapsed.as_millis()
    );
    assert!(elapsed < Duration::from_millis(1500), "took {elapsed:?}");
    let err = result.expect_err("cancelled stream open must not succeed");
    assert!(err.contains("cancelled"), "{err}");
    assert!(
        cancel.request_fully_sent(),
        "request was written before cancel; monitor must say so"
    );
    assert_eq!(upstream.hits.load(Ordering::SeqCst), 1);
}
