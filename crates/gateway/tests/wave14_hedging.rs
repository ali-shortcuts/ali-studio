//! Wave 14: hedged execution wired into the real gateway request
//! path (`Gateway::handle` / `handle_streaming`) against scripted
//! local mock upstreams. Covers slow-primary/fast-secondary with
//! loser cancellation, immediate failover on error, both-fail
//! (sequential and concurrent), exactly-once for tool requests,
//! disabled-by-default, return-immediately
//! semantics, the one-credential-per-provider hedge cap, and the
//! transport cancel token directly.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use unified_core::{Config, ProviderConfig};
use unified_gateway::routing::HedgePolicy;
use unified_gateway::{CredentialSpec, Gateway};

struct Mock {
    base: String,
    hits: Arc<AtomicUsize>,
    requests: Arc<Mutex<Vec<String>>>,
}

/// Scripted HTTP upstream: reads one request per connection,
/// records it, then runs `handler` (which writes the reply, or
/// waits to observe a client disconnect).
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

fn reply(sock: &mut TcpStream, status: u16, body: &str) {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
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

fn chat_body() -> Value {
    json!({"model": "m1", "messages": [{"role": "user", "content": "salam"}]})
}

fn header(resp: &unified_gateway::GatewayResponse, name: &str) -> Option<String> {
    resp.headers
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

#[test]
fn slow_primary_fast_secondary_wins_once_and_loser_is_cancelled() {
    // Primary never replies on its own: it waits to observe the
    // client disconnect that hedge cancellation must cause. If
    // cancellation did not reach the socket, this handler would
    // block until its read timeout and the gateway would wait
    // for the upstream timeout instead of answering fast.
    let disconnect_at: Arc<Mutex<Option<Instant>>> = Arc::new(Mutex::new(None));
    let disconnect = Arc::clone(&disconnect_at);
    let primary = mock(move |sock| {
        let _ = sock.set_read_timeout(Some(Duration::from_secs(10)));
        let mut buf = [0u8; 1024];
        let _ = sock.read(&mut buf); // EOF/error when cancelled
        *disconnect.lock().unwrap() = Some(Instant::now());
    });
    let secondary = mock(|sock| reply(sock, 200, &ok_body("from-secondary")));
    let gw = gateway(&primary, &secondary, HedgePolicy::enabled(50, 2));

    let started = Instant::now();
    let resp = gw.handle("openai", &chat_body(), None);
    let elapsed = started.elapsed();

    assert_eq!(resp.status, 200, "{}", resp.body);
    assert!(resp.body.contains("from-secondary"), "{}", resp.body);
    assert_eq!(header(&resp, "x-provider").as_deref(), Some("secondary"));
    assert_eq!(header(&resp, "x-hedged").as_deref(), Some("true"));
    assert_eq!(header(&resp, "x-hedge-attempts").as_deref(), Some("2"));
    assert!(
        elapsed < Duration::from_millis(1500),
        "hedged reply took {elapsed:?}; loser cancellation did not abort promptly"
    );
    assert_eq!(primary.hits.load(Ordering::SeqCst), 1);
    assert_eq!(secondary.hits.load(Ordering::SeqCst), 1);
    // The primary upstream saw its socket shut down, promptly.
    let disconnect = disconnect_at
        .lock()
        .unwrap()
        .expect("primary upstream never saw a disconnect");
    assert!(
        disconnect.duration_since(started) < Duration::from_millis(1500),
        "disconnect observed after {:?}",
        disconnect.duration_since(started)
    );
    // Exactly-once accounting: only the winner records usage and
    // health success; the discarded loser records neither.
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
}

#[test]
fn error_primary_fails_over_immediately_without_waiting_for_delay() {
    let primary = mock(|sock| reply(sock, 500, &err_body("primary exploded")));
    let secondary = mock(|sock| reply(sock, 200, &ok_body("from-secondary")));
    // Delay far beyond the test: only failure-driven failover can
    // reach the secondary in time.
    let gw = gateway(&primary, &secondary, HedgePolicy::enabled(10_000, 2));

    let started = Instant::now();
    let resp = gw.handle("openai", &chat_body(), None);
    let elapsed = started.elapsed();

    assert_eq!(resp.status, 200, "{}", resp.body);
    assert!(resp.body.contains("from-secondary"), "{}", resp.body);
    assert!(elapsed < Duration::from_millis(1500), "took {elapsed:?}");
    assert_eq!(header(&resp, "x-hedge-attempts").as_deref(), Some("2"));
    // Failover after a failure is not overlap: not "hedged".
    assert_eq!(header(&resp, "x-hedged"), None);
    assert_eq!(primary.hits.load(Ordering::SeqCst), 1);
    assert_eq!(secondary.hits.load(Ordering::SeqCst), 1);
    let loser = snapshot_row(&gw, "primary");
    assert_eq!(loser["health"]["failures"], 1, "{loser}");
    assert_eq!(snapshot_row(&gw, "secondary")["usage"]["requests"], 1);
}

#[test]
fn both_fail_sequential_failover_returns_last_error() {
    let primary = mock(|sock| reply(sock, 500, &err_body("primary exploded")));
    let secondary = mock(|sock| reply(sock, 503, &err_body("secondary overloaded")));
    let gw = gateway(&primary, &secondary, HedgePolicy::enabled(10_000, 2));

    let resp = gw.handle("openai", &chat_body(), None);
    assert!(resp.status >= 500, "{} {}", resp.status, resp.body);
    assert!(resp.body.contains("secondary overloaded"), "{}", resp.body);
    assert_eq!(primary.hits.load(Ordering::SeqCst), 1);
    assert_eq!(secondary.hits.load(Ordering::SeqCst), 1);
}

#[test]
fn both_fail_concurrent_hedge_returns_last_completed_error() {
    // Primary fails slowly, secondary fails fast after the hedge
    // delay starts it: both attempts run, both failures are
    // recorded, and the last completed error (primary) wins
    // precedence.
    let primary = mock(|sock| {
        std::thread::sleep(Duration::from_millis(400));
        reply(sock, 500, &err_body("primary exploded late"));
    });
    let secondary = mock(|sock| reply(sock, 503, &err_body("secondary overloaded")));
    let gw = gateway(&primary, &secondary, HedgePolicy::enabled(50, 2));

    let started = Instant::now();
    let resp = gw.handle("openai", &chat_body(), None);
    let elapsed = started.elapsed();
    assert!(resp.status >= 500, "{} {}", resp.status, resp.body);
    assert!(resp.body.contains("primary exploded late"), "{}", resp.body);
    assert!(elapsed >= Duration::from_millis(350), "took {elapsed:?}");
    assert!(elapsed < Duration::from_millis(2000), "took {elapsed:?}");
    assert_eq!(primary.hits.load(Ordering::SeqCst), 1);
    assert_eq!(secondary.hits.load(Ordering::SeqCst), 1);
    assert_eq!(snapshot_row(&gw, "primary")["health"]["failures"], 1);
    assert_eq!(snapshot_row(&gw, "secondary")["health"]["failures"], 1);
}

#[test]
fn tool_request_is_never_hedged_exactly_once() {
    let primary = mock(|sock| {
        std::thread::sleep(Duration::from_millis(400));
        reply(sock, 200, &ok_body("from-primary"));
    });
    let secondary = mock(|sock| reply(sock, 200, &ok_body("from-secondary")));
    let gw = gateway(&primary, &secondary, HedgePolicy::enabled(50, 2));

    let body = json!({
        "model": "m1",
        "tools": [{
            "type": "function",
            "function": {"name": "get_weather", "parameters": {"type": "object"}}
        }],
        "messages": [{"role": "user", "content": "weather?"}]
    });
    let started = Instant::now();
    let resp = gw.handle("openai", &body, None);
    let elapsed = started.elapsed();
    assert_eq!(resp.status, 200, "{}", resp.body);
    assert!(resp.body.contains("from-primary"), "{}", resp.body);
    assert!(elapsed >= Duration::from_millis(350), "took {elapsed:?}");
    assert_eq!(primary.hits.load(Ordering::SeqCst), 1);
    assert_eq!(
        secondary.hits.load(Ordering::SeqCst),
        0,
        "tool request was duplicated to the secondary"
    );
    assert_eq!(header(&resp, "x-hedge-attempts"), None);
    // The one upstream call carried the tool definition.
    assert!(
        primary.requests.lock().unwrap()[0].contains("get_weather"),
        "{:?}",
        primary.requests.lock().unwrap()
    );
}

#[test]
fn disabled_and_fast_primary_start_no_extra_attempt() {
    // Disabled: slow primary is waited out, secondary untouched.
    let primary = mock(|sock| {
        std::thread::sleep(Duration::from_millis(400));
        reply(sock, 200, &ok_body("from-primary"));
    });
    let secondary = mock(|sock| reply(sock, 200, &ok_body("from-secondary")));
    let gw = gateway(&primary, &secondary, HedgePolicy::default());
    let started = Instant::now();
    let resp = gw.handle("openai", &chat_body(), None);
    assert_eq!(resp.status, 200, "{}", resp.body);
    assert!(resp.body.contains("from-primary"), "{}", resp.body);
    assert!(started.elapsed() >= Duration::from_millis(350));
    assert_eq!(secondary.hits.load(Ordering::SeqCst), 0);
    assert_eq!(header(&resp, "x-hedge-attempts"), None);

    // Enabled but primary answers before the delay: one attempt.
    let primary = mock(|sock| reply(sock, 200, &ok_body("from-primary")));
    let secondary = mock(|sock| reply(sock, 200, &ok_body("from-secondary")));
    let gw = gateway(&primary, &secondary, HedgePolicy::enabled(10_000, 2));
    let resp = gw.handle("openai", &chat_body(), None);
    assert_eq!(resp.status, 200, "{}", resp.body);
    assert!(resp.body.contains("from-primary"), "{}", resp.body);
    assert_eq!(primary.hits.load(Ordering::SeqCst), 1);
    assert_eq!(secondary.hits.load(Ordering::SeqCst), 0);
    assert_eq!(header(&resp, "x-hedge-attempts").as_deref(), Some("1"));
    assert_eq!(header(&resp, "x-hedged"), None);
}

#[test]
fn streaming_request_hedges_to_commit_point() {
    // Wave 15 supersedes the wave-14 "streams never hedge" cap:
    // attempts race to the commit point and only the winner's
    // stream reaches the client (full fault injection lives in
    // wave15_streaming_hedging.rs).
    let primary = mock(|sock| {
        std::thread::sleep(Duration::from_millis(400));
        reply(sock, 200, &ok_body("from-primary"));
    });
    let secondary = mock(|sock| reply(sock, 200, &ok_body("from-secondary")));
    let gw = gateway(&primary, &secondary, HedgePolicy::enabled(50, 2));

    let body = json!({
        "model": "m1", "stream": true,
        "messages": [{"role": "user", "content": "salam"}]
    });
    let mut frames: Vec<String> = Vec::new();
    let started = Instant::now();
    let resp = gw.handle_streaming(
        "openai",
        &body,
        None,
        &mut |_, _, _| Ok(()),
        &mut |frame| {
            frames.push(frame.to_string());
            Ok(())
        },
    );
    let elapsed = started.elapsed();
    assert_eq!(resp.status, 200);
    assert!(resp.streamed);
    assert!(frames.concat().contains("from-secondary"), "{frames:?}");
    assert!(!frames.concat().contains("from-primary"), "{frames:?}");
    assert!(elapsed < Duration::from_millis(1500), "took {elapsed:?}");
    assert_eq!(primary.hits.load(Ordering::SeqCst), 1);
    assert_eq!(secondary.hits.load(Ordering::SeqCst), 1);
}

#[test]
fn malformed_400_returns_immediately_without_hedging_onward() {
    let primary = mock(|sock| reply(sock, 400, &err_body("bad request shape")));
    let secondary = mock(|sock| reply(sock, 200, &ok_body("from-secondary")));
    let gw = gateway(&primary, &secondary, HedgePolicy::enabled(50, 2));

    let resp = gw.handle("openai", &chat_body(), None);
    assert_eq!(resp.status, 400, "{} {}", resp.status, resp.body);
    assert_eq!(primary.hits.load(Ordering::SeqCst), 1);
    assert_eq!(
        secondary.hits.load(Ordering::SeqCst),
        0,
        "return-immediately error was hedged onward"
    );
}

#[test]
fn hedged_attempt_uses_one_credential_and_fails_over() {
    // Documented cap: no credential rotation inside a hedge. The
    // primary's first key 401s; hedging cools it and fails over to
    // the secondary instead of trying the primary's second key.
    std::env::set_var("WAVE14_HEDGE_KEY_1", "key-one");
    std::env::set_var("WAVE14_HEDGE_KEY_2", "key-two");
    let primary = mock(|sock| reply(sock, 401, &err_body("bad key")));
    let secondary = mock(|sock| reply(sock, 200, &ok_body("from-secondary")));
    let gw = gateway(&primary, &secondary, HedgePolicy::enabled(10_000, 2))
        .with_credential_pool(
            "primary",
            vec![
                CredentialSpec::new("k1", "WAVE14_HEDGE_KEY_1"),
                CredentialSpec::new("k2", "WAVE14_HEDGE_KEY_2"),
            ],
        );

    let resp = gw.handle("openai", &chat_body(), None);
    assert_eq!(resp.status, 200, "{}", resp.body);
    assert!(resp.body.contains("from-secondary"), "{}", resp.body);
    assert_eq!(
        primary.hits.load(Ordering::SeqCst),
        1,
        "hedged attempt rotated credentials on the primary"
    );
    assert_eq!(secondary.hits.load(Ordering::SeqCst), 1);
}

#[test]
fn transport_cancel_aborts_slow_http_request() {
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
        unified_gateway::tls::http_or_https_request_negotiated_cancellable(
            "POST",
            &url,
            &[("Content-Type".to_string(), "application/json".to_string())],
            Some("{}"),
            Duration::from_secs(10),
            None,
            Some(&cancel_thread),
        )
    });
    std::thread::sleep(Duration::from_millis(150));
    cancel.cancel();
    let result = worker.join().unwrap();
    let elapsed = started.elapsed();
    assert!(elapsed < Duration::from_millis(1500), "took {elapsed:?}");
    let err = result.expect_err("cancelled request must not succeed");
    assert!(err.contains("cancelled"), "{err}");
    assert!(
        cancel.request_fully_sent(),
        "request was written before cancel; monitor must say so"
    );
    assert_eq!(upstream.hits.load(Ordering::SeqCst), 1);
}
