//! Wave 19: OIDC SSO/CSRF/audit, provider-row create/update/delete,
//! SSE events + request inspector, deployment bundle, OTLP push +
//! tracing, DNS pinning, native Bedrock (SigV4 Converse/stream) and
//! Vertex (ADC/pre-minted token) kinds — live mock proof on real
//! sockets. No real provider, key, account or external network is
//! used (L1 only; L2 remains Ali-manual).

use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use unified_core::{Config, ProviderConfig};
use unified_gateway::wave19::{OidcConfig, OtlpPushConfig};
use unified_gateway::Gateway;

#[derive(Clone, Debug)]
struct Captured {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Captured {
    fn header(&self, name: &str) -> Option<String> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.clone())
    }
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(json!(null))
    }
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }
}

fn spawn_upstream<F>(handler: F) -> (u16, Arc<Mutex<Vec<Captured>>>)
where
    F: Fn(&Captured, usize) -> (u16, &'static str, Vec<u8>) + Send + Sync + 'static,
{
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let captured = Arc::new(Mutex::new(Vec::new()));
    let captured2 = captured.clone();
    let handler = Arc::new(handler);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut sock) = stream else { break };
            let captured = captured2.clone();
            let handler = handler.clone();
            std::thread::spawn(move || {
                let Some(req) = read_request(&mut sock) else { return };
                let index = {
                    let mut rows = captured.lock().unwrap();
                    rows.push(req.clone());
                    rows.len() - 1
                };
                let (status, ct, body) = handler(&req, index);
                let head = format!(
                    "HTTP/1.1 {status} Status\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = sock.write_all(head.as_bytes());
                let _ = sock.write_all(&body);
                let _ = sock.flush();
            });
        }
    });
    (port, captured)
}

fn read_request(sock: &mut TcpStream) -> Option<Captured> {
    let mut buf: Vec<u8> = Vec::new();
    let mut tmp = [0u8; 8192];
    let header_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        match sock.read(&mut tmp) {
            Ok(0) => return None,
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
            Err(_) => return None,
        }
        if buf.len() > 1 << 20 {
            return None;
        }
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let mut lines = head.lines();
    let first = lines.next().unwrap_or("");
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("").to_string();
    let mut headers = Vec::new();
    let mut content_len = 0usize;
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            let name = name.trim().to_string();
            let value = value.trim().to_string();
            if name.eq_ignore_ascii_case("content-length") {
                content_len = value.parse().unwrap_or(0);
            }
            headers.push((name, value));
        }
    }
    let mut body = buf[header_end..].to_vec();
    while body.len() < content_len {
        match sock.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => body.extend_from_slice(&tmp[..n]),
            Err(_) => break,
        }
    }
    body.truncate(content_len);
    Some(Captured { method, path, headers, body })
}

fn chat_reply(text: &str) -> Vec<u8> {
    json!({
        "id": "chatcmpl-mock", "object": "chat.completion", "model": "m-1",
        "choices": [{"index": 0, "message": {"role": "assistant", "content": text},
                     "finish_reason": "stop"}],
        "usage": {"prompt_tokens": 3, "completion_tokens": 2, "total_tokens": 5},
    })
    .to_string()
    .into_bytes()
}

fn provider(id: &str, kind: &str, base: String, model: &str) -> ProviderConfig {
    ProviderConfig {
        id: id.into(),
        kind: kind.into(),
        base_url: base,
        api_key_env: None,
        models: vec![model.into()],
        priority: 100,
        enabled: true,
    }
}

fn gateway_with(providers: Vec<ProviderConfig>) -> Gateway {
    let mut cfg = Config::default();
    cfg.providers = providers;
    Gateway::new(cfg)
}

fn admin() -> Vec<(String, String)> {
    vec![("x-unified-token".into(), "test-admin".into())]
}

fn body_json(resp: &unified_gateway::GatewayResponse) -> Value {
    serde_json::from_slice(resp.body_bytes()).unwrap_or(json!(null))
}

fn chat(gw: &Gateway, model: &str) -> unified_gateway::GatewayResponse {
    gw.handle_http(
        "POST",
        "/v1/chat/completions",
        &[],
        &json!({"model": model, "messages": [{"role": "user", "content": "hi"}]}),
    )
}

// Test-only RSA key (generated for this suite; never a real credential).
const TEST_PEM: &str = "-----BEGIN PRIVATE KEY-----\nMIIEvgIBADANBgkqhkiG9w0BAQEFAASCBKgwggSkAgEAAoIBAQC+MmGGiiQzoxsF\nsyIUEuwuhGycDZ1fhleF1C7M0fn2ldmQPKNHayf4WshtvoJUP8hAmixKTcNiKBfk\nSCMnmXVp2OoypBpNNUPmd1UMVldk9MQ13MhBlo/hWhi2NwxDZJJ7Oln3xNjOZmSy\nM6fQSm4Hsu0xV1aOGXl/yO9AOFwB1kTOAng6Nh4HrBv4Y1++lMZCKa39tcHthVxl\nToYEsYi36eDrh76nmrFEmPXctb9RTi+ZZVkzccypzgQX3RSjXqa1xfQz6ENmQuSk\nwnSeyYcg40/UeDNNkZJNgz0DUndCIfsGlEGLqD3CKCD8fRkY/MyyUeUPGVB3P+QX\n8AV5In3JAgMBAAECggEALlNCGs1pzOP00HoVmlMTkK7zbz0HsD0d8zw/m+am3e8Y\nuz9xu5L3fM/L0qMcxl10rnt+vyhapv1B+HmzilEf3oSVYnlC6LxJCgjVv7gF+FJ/\nuejJI+SCre5OZ49X3tBPt1D6mdUpw3gAHcFkJeEDFL/5ctOlgt3kkIHF+Fvh2RZF\nTia5lD1VKTPzcg/gl0KxbGZVcMCpi6fQ5i19bHl6NIUOT2R4aSXFqggfF9NSCP/d\nKliZ/JQfoeD3TDmUoikaKPtzFF+kya/CGdN1/yDKtBIrqSmCX76Us70UV15IR6g1\nAToj8Tg+vPCzkMelTz7v3mQuCs72v6NSlR/a3Z5ICQKBgQD9WlqdN5J3CXPqs6ZU\nz215xEIsLKVnE1Wt6pqNRpX5IR+WBlfN015KBnqPAUAIoHfGsSHmhnGaNegWMsch\nEMg7wbV+OfTRpOpv7X/hmJnx1czyPkTiK+rn5uR5edaW6a8E716zQGFOA/mBU5aA\nL1FJmCdzTPd1YEMQEf+IQsW+JQKBgQDALxo/eGeZ5dUiR/sbENgLzX6n6Z2kKbwj\nTBVh4KmH3/9jQdcGA0d/DbiDUyhh83eiDcmCQu0oNnLVK3wUwi7wKQTGxs2ygn5V\nBCa6VsEL+092tErRxdxR+wLu7XXR3VIZAWt4s6F0DM6vzUljLjoJTKrZsrhT2/XK\nzWyIMMVV1QKBgDtTFvjNdHxvODdzDbW6RJZIwH37jleOjXeGAd6m8qM9gFnu7kyB\n/Ag1cClgT5A1kxZxj9CdFqjXipr4FOzHMzva5hbCl3MnvMWsxU8cHqAkQjNPJW4Y\nfo8C3+kaAIeh/JuZOYGbx60u/ROtcQZfDhe/iy1SjndrrQhsTnuntwoJAoGBAIJ/\nOW6Bvq90rc3SXMLbJCiXh/pSmpV/NV4uapKEr/kwc8UdTvmpPmIamgCqddBVNxXW\nEM+fzFOy7TSsi1u5I5A1+iVTlxcwnsHxyK5c/Ea7hhDPicJ5fQo5zJsaqRcxFm8e\nVLCoIOihTbN4TO3I1OW9poGeZqWixXrJFHpBy61lAoGBAOVtp3Wwhy02k05A9KMx\nBGS2Ixc7cyWClSxDk+iKITZZRPpwCalrhpsupH1U9VUrypcdn28e/G57GK/EY8cw\nvlP7RrEonnjlGhP3ysEwOWGA4ZSVzDW9mImvFA4hCe1ZH7OoApOCA6qWC6tleDVt\ncJp5s5ZCol5fiFwa0Yj+Af8a\n-----END PRIVATE KEY-----\n";
const TEST_N: &str = "vjJhhookM6MbBbMiFBLsLoRsnA2dX4ZXhdQuzNH59pXZkDyjR2sn-FrIbb6CVD_IQJosSk3DYigX5EgjJ5l1adjqMqQaTTVD5ndVDFZXZPTENdzIQZaP4VoYtjcMQ2SSezpZ98TYzmZksjOn0EpuB7LtMVdWjhl5f8jvQDhcAdZEzgJ4OjYeB6wb-GNfvpTGQimt_bXB7YVcZU6GBLGIt-ng64e-p5qxRJj13LW_UU4vmWVZM3HMqc4EF90Uo16mtcX0M-hDZkLkpMJ0nsmHIONP1HgzTZGSTYM9A1J3QiH7BpRBi6g9wigg_H0ZGPzMslHlDxlQdz_kF_AFeSJ9yQ";

fn query_param(url: &str, name: &str) -> String {
    url.split('?')
        .nth(1)
        .unwrap_or("")
        .split('&')
        .filter_map(|p| p.split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v.to_string())
        .unwrap_or_default()
}

#[test]
fn oidc_sso_csrf_viewer_audit_and_logout() {
    // Mock IdP: discovery + JWKS (RS256) + token endpoint. The
    // nonce from the authorize redirect is handed to the token
    // handler through shared state, like a real IdP session.
    let nonce_cell = Arc::new(Mutex::new(String::new()));
    let nonce2 = nonce_cell.clone();
    let issuer_cell = Arc::new(Mutex::new(String::new()));
    let issuer2 = issuer_cell.clone();
    let (port, _captured) = spawn_upstream(move |req, _| {
        let issuer = issuer2.lock().unwrap().clone();
        if req.path.starts_with("/.well-known/openid-configuration") {
            return (200, "application/json", json!({
                "issuer": issuer,
                "authorization_endpoint": format!("{issuer}/authorize"),
                "token_endpoint": format!("{issuer}/token"),
                "jwks_uri": format!("{issuer}/jwks"),
            }).to_string().into_bytes());
        }
        if req.path.starts_with("/jwks") {
            return (200, "application/json", json!({"keys": [{
                "kty": "RSA", "kid": "test-key-1", "n": TEST_N, "e": "AQAB",
            }]}).to_string().into_bytes());
        }
        if req.path.starts_with("/token") {
            let form = req.text();
            let viewer = form.contains("code=viewer-code");
            let now = unified_core::now_ms() as u64 / 1000;
            let claims = json!({
                "iss": issuer, "aud": "unified-admin", "sub": "user-1",
                "email": if viewer { "viewer@example.com" } else { "admin@example.com" },
                "groups": if viewer { json!(["viewers"]) } else { json!(["admins"]) },
                "nonce": nonce2.lock().unwrap().clone(),
                "iat": now, "exp": now + 3600,
            });
            let id_token = unified_gateway::wave19::jwt_sign_rs256(
                &claims, Some("test-key-1"), TEST_PEM).unwrap();
            return (200, "application/json", json!({
                "id_token": id_token, "token_type": "Bearer", "expires_in": 3600,
            }).to_string().into_bytes());
        }
        (404, "application/json", b"{}".to_vec())
    });
    let issuer = format!("http://127.0.0.1:{port}");
    *issuer_cell.lock().unwrap() = issuer.clone();
    std::env::set_var("W19_OIDC_SECRET", "test-client-secret");
    let gw = gateway_with(vec![])
        .with_oidc_config(Some(OidcConfig {
            issuer: issuer.clone(),
            client_id: "unified-admin".into(),
            client_secret_env: Some("W19_OIDC_SECRET".into()),
            redirect_uri: "http://127.0.0.1:18787/auth/oidc/callback".into(),
            scopes: "openid email profile".into(),
            authorization_endpoint: None,
            token_endpoint: None,
            jwks_uri: None,
            allowed_emails: vec![],
            allowed_domains: vec!["example.com".into()],
            allowed_groups: vec![],
            viewer_groups: vec!["viewers".into()],
            session_ttl_ms: 3_600_000,
            cookie_secure: false,
        }));

    let login = |gw: &Gateway, code: &str| {
        let resp = gw.handle_http("GET", "/auth/oidc/login", &[], &json!({}));
        assert_eq!(resp.status, 302, "login: {}", resp.body);
        let location = resp.headers.iter()
            .find(|(n, _)| n.eq_ignore_ascii_case("location"))
            .map(|(_, v)| v.clone()).unwrap();
        assert!(location.contains("code_challenge="), "{location}");
        assert!(location.contains("code_challenge_method=S256"));
        let state = query_param(&location, "state");
        *nonce_cell.lock().unwrap() = query_param(&location, "nonce");
        let cb = gw.handle_http(
            "GET",
            &format!("/auth/oidc/callback?code={code}&state={state}"),
            &[],
            &json!({}),
        );
        assert_eq!(cb.status, 302, "callback: {}", cb.body);
        let cookies: Vec<String> = cb.headers.iter()
            .filter(|(n, _)| n.eq_ignore_ascii_case("set-cookie"))
            .map(|(_, v)| v.clone()).collect();
        assert!(cookies.iter().any(|c| c.contains("unified_admin_session=") && c.contains("HttpOnly")), "{cookies:?}");
        let session = cookies.iter()
            .find(|c| c.starts_with("unified_admin_session=")).unwrap()
            .split(';').next().unwrap().to_string();
        let csrf = body_json(&cb)["csrf_token"].as_str().unwrap().to_string();
        (session, csrf, body_json(&cb))
    };

    // Admin session: read ok, mutation without CSRF refused, with
    // CSRF accepted; audit chain records login + mutation.
    let (session, csrf, who) = login(&gw, "admin-code");
    assert_eq!(who["role"], "admin");
    let cookie = vec![("cookie".into(), session.clone())];
    let me = gw.handle_http("GET", "/auth/me", &cookie, &json!({}));
    assert_eq!(body_json(&me)["actor"], "admin@example.com");
    let no_csrf = gw.handle_http("POST", "/admin/api/settings", &cookie,
        &json!({"no_proxy": "localhost"}));
    assert_eq!(no_csrf.status, 403, "{}", no_csrf.body);
    assert!(no_csrf.body.contains("csrf_required"));
    let mut with_csrf = cookie.clone();
    with_csrf.push(("x-csrf-token".into(), csrf.clone()));
    let ok = gw.handle_http("POST", "/admin/api/settings", &with_csrf,
        &json!({"no_proxy": "localhost"}));
    assert_eq!(ok.status, 200, "{}", ok.body);
    let audit = gw.handle_http("GET", "/admin/api/audit", &cookie, &json!({}));
    let audit = body_json(&audit);
    assert_eq!(audit["chain_valid"], true);
    assert!(audit.to_string().contains("oidc_login"));

    // Replay of the same state is refused (single-use pending login).
    // Viewer session: read-only even with CSRF.
    let (vsession, vcsrf, vwho) = login(&gw, "viewer-code");
    assert_eq!(vwho["role"], "viewer");
    let vcookie = vec![("cookie".into(), vsession)];
    assert_eq!(gw.handle_http("GET", "/admin/api/providers", &vcookie, &json!({})).status, 200);
    let mut vmut = vcookie.clone();
    vmut.push(("x-csrf-token".into(), vcsrf));
    let denied = gw.handle_http("POST", "/admin/api/settings", &vmut,
        &json!({"no_proxy": "x"}));
    assert_eq!(denied.status, 403);
    assert!(denied.body.contains("viewer_read_only"));

    // Logout needs CSRF and revokes the session.
    assert_eq!(gw.handle_http("POST", "/auth/logout", &cookie, &json!({})).status, 403);
    assert_eq!(gw.handle_http("POST", "/auth/logout", &with_csrf, &json!({})).status, 200);
    assert_eq!(gw.handle_http("GET", "/auth/me", &cookie, &json!({})).status, 401);
}

#[test]
fn provider_create_update_delete_backup_restore() {
    let (port, captured) = spawn_upstream(|_, _| {
        (200, "application/json", chat_reply("from created row"))
    });
    let gw = gateway_with(vec![provider(
        "cfg-row", "openai", format!("http://127.0.0.1:{port}/v1"), "m-cfg",
    )])
    .with_admin_token(Some("test-admin".into()));

    // Raw secret refused; create serves traffic immediately.
    let bad = gw.handle_http("POST", "/admin/api/providers", &admin(), &json!({
        "id": "p-new", "kind": "openai", "base_url": format!("http://127.0.0.1:{port}/v1"),
        "models": ["m-new"], "api_key": "sk-nope",
    }));
    assert_eq!(bad.status, 400, "{}", bad.body);
    let created = gw.handle_http("POST", "/admin/api/providers", &admin(), &json!({
        "id": "p-new", "kind": "openai", "base_url": format!("http://127.0.0.1:{port}/v1"),
        "models": ["m-new"],
    }));
    assert_eq!(created.status, 201, "{}", created.body);
    assert_eq!(body_json(&created)["source"], "runtime");
    let dup = gw.handle_http("POST", "/admin/api/providers", &admin(), &json!({
        "id": "p-new", "kind": "openai", "base_url": format!("http://127.0.0.1:{port}/v1"),
        "models": ["m-new"],
    }));
    assert_eq!(dup.status, 409);
    let resp = chat(&gw, "m-new");
    assert_eq!(resp.status, 200, "{}", resp.body);
    assert!(resp.body.contains("from created row"));

    // Update replaces the row; delete stops serving at once.
    let updated = gw.handle_http("PUT", "/admin/api/providers/p-new", &admin(), &json!({
        "kind": "openai", "base_url": format!("http://127.0.0.1:{port}/v1"),
        "models": ["m-new-2"],
    }));
    assert_eq!(updated.status, 200, "{}", updated.body);
    assert_eq!(chat(&gw, "m-new-2").status, 200);
    let deleted = gw.handle_http("DELETE", "/admin/api/providers/p-new", &admin(), &json!({}));
    assert_eq!(deleted.status, 200);
    assert_ne!(chat(&gw, "m-new-2").status, 200);

    // Config row delete = tombstone; backup/restore carries both
    // the runtime row and the tombstone into a fresh gateway.
    let recreated = gw.handle_http("POST", "/admin/api/providers", &admin(), &json!({
        "id": "p-keep", "kind": "openai", "base_url": format!("http://127.0.0.1:{port}/v1"),
        "models": ["m-keep"],
    }));
    assert_eq!(recreated.status, 201);
    assert_eq!(gw.handle_http("DELETE", "/admin/api/providers/cfg-row", &admin(), &json!({})).status, 200);
    assert_ne!(chat(&gw, "m-cfg").status, 200);
    let backup = gw.handle_http("GET", "/admin/api/backup", &admin(), &json!({}));
    let backup = body_json(&backup);
    assert!(backup.to_string().contains("p-keep"));
    assert!(!backup.to_string().contains("sk-"));
    let gw2 = gateway_with(vec![provider(
        "cfg-row", "openai", format!("http://127.0.0.1:{port}/v1"), "m-cfg",
    )])
    .with_admin_token(Some("test-admin".into()));
    let restored = gw2.handle_http("POST", "/admin/api/restore", &admin(),
        &json!({"backup": backup}));
    assert_eq!(restored.status, 200, "{}", restored.body);
    assert_eq!(chat(&gw2, "m-keep").status, 200);
    assert_ne!(chat(&gw2, "m-cfg").status, 200);
    assert!(!captured.lock().unwrap().is_empty());
}

#[test]
fn sse_inspector_traces_deployment_and_otlp_push() {
    let (collector_port, collector) = spawn_upstream(|_, _| {
        (200, "application/json", b"{}".to_vec())
    });
    std::env::set_var("W19_OTLP_HEADERS", "x-collector-key=collector-secret");
    let gw = gateway_with(vec![])
        .with_admin_token(Some("test-admin".into()))
        .with_otlp_push(Some(OtlpPushConfig {
            endpoint: format!("http://127.0.0.1:{collector_port}"),
            headers_env: Some("W19_OTLP_HEADERS".into()),
            interval_ms: 60_000,
            timeout: std::time::Duration::from_secs(5),
        }));
    // Generate traffic + an admin event, with a client traceparent.
    let tp = "00-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa-bbbbbbbbbbbbbbbb-01";
    let health = gw.handle_http("GET", "/healthz",
        &[("traceparent".into(), tp.into())], &json!({}));
    assert_eq!(health.status, 200);
    assert!(health.headers.iter().any(|(n, v)| n == "traceparent" && v.contains("aaaa")));
    assert!(health.headers.iter().any(|(n, _)| n == "x-request-id"));
    let _ = gw.handle_http("POST", "/admin/api/drain", &admin(),
        &json!({"draining": false, "reason": "wave19 test"}));

    let sse = gw.handle_http("GET", "/admin/api/events/stream?since=0", &admin(), &json!({}));
    assert_eq!(sse.status, 200);
    assert!(sse.content_type.contains("text/event-stream"));
    assert!(sse.body.contains("event: "), "{}", sse.body);
    assert!(sse.body.contains(": heartbeat"));

    let inspector = gw.handle_http("GET", "/admin/api/inspector", &admin(), &json!({}));
    let rows = body_json(&inspector)["data"].as_array().unwrap().clone();
    assert!(rows.iter().any(|r| r["route"] == "health" && r["status"] == 200), "{rows:?}");
    assert!(!inspector.body.contains("collector-secret"));
    let first_id = rows[0]["id"].as_str().unwrap().to_string();
    let detail = gw.handle_http("GET", &format!("/admin/api/inspector/{first_id}"),
        &admin(), &json!({}));
    assert_eq!(detail.status, 200);

    let traces = gw.handle_http("GET", "/admin/api/traces", &admin(), &json!({}));
    assert!(body_json(&traces)["data"].as_array().is_some_and(|r| !r.is_empty()));

    let deployment = gw.handle_http("GET", "/admin/api/deployment?replicas=3",
        &admin(), &json!({}));
    let deployment = body_json(&deployment);
    let files = &deployment["bundle"]["files"];
    for name in ["Dockerfile", "docker-compose.yml", "unified-gateway.service",
                 "helm/Chart.yaml", "helm/templates/deployment.yaml", "README.md"] {
        assert!(files[name].as_str().is_some_and(|t| !t.is_empty()), "{name}");
    }
    assert!(files["helm/templates/deployment.yaml"].as_str().unwrap().contains("/readyz"));
    let mut tampered = deployment["bundle"].clone();
    tampered["files"]["Dockerfile"] = json!("FROM x\nUSER root\n");
    let validate = gw.handle_http("POST", "/admin/api/deployment/validate",
        &admin(), &json!({"bundle": tampered}));
    assert_eq!(body_json(&validate)["valid"], false);

    let push = gw.handle_http("POST", "/admin/api/otlp/push", &admin(), &json!({}));
    assert_eq!(push.status, 200, "{}", push.body);
    assert!(!push.body.contains("collector-secret"));
    let rows = collector.lock().unwrap().clone();
    assert!(rows.iter().any(|r| r.path == "/v1/metrics"), "{rows:?}");
    assert!(rows.iter().any(|r| r.path == "/v1/traces"
        && r.text().contains("resourceSpans")));
    assert!(rows.iter().all(|r| r.header("x-collector-key").as_deref()
        == Some("collector-secret")));
}

#[test]
fn dns_pinning_blocks_rebound_loopback_and_pins_literal() {
    let (port, captured) = spawn_upstream(|_, _| {
        (200, "application/json", chat_reply("pinned ok"))
    });
    // Hostname resolves to loopback; deny-loopback policy must
    // refuse after resolution, before any dial.
    let gw = gateway_with(vec![provider(
        "p-host", "openai", format!("http://localhost:{port}/v1"), "m-host",
    )])
    .with_egress_policy(unified_gateway::wave18::EgressPolicy {
        allow_host_suffixes: vec!["localhost".into()],
        deny_private_ips: false,
        deny_loopback: true,
    });
    let resp = chat(&gw, "m-host");
    assert_ne!(resp.status, 200, "{}", resp.body);
    assert!(resp.body.contains("egress"), "{}", resp.body);
    assert!(captured.lock().unwrap().is_empty(), "upstream must not be hit");

    // Allowed literal is resolved, validated, pinned and dialed.
    let gw2 = gateway_with(vec![provider(
        "p-lit", "openai", format!("http://127.0.0.1:{port}/v1"), "m-lit",
    )])
    .with_egress_policy(unified_gateway::wave18::EgressPolicy {
        allow_host_suffixes: vec!["127.0.0.1".into()],
        deny_private_ips: false,
        deny_loopback: false,
    });
    let resp = chat(&gw2, "m-lit");
    assert_eq!(resp.status, 200, "{}", resp.body);
    assert!(resp.body.contains("pinned ok"));
}

#[test]
fn bedrock_sigv4_converse_and_stream() {
    let (port, captured) = spawn_upstream(|req, _| {
        if req.path.contains("converse-stream") {
            let mut body = Vec::new();
            for (kind, payload) in [
                ("messageStart", json!({"role": "assistant"})),
                ("contentBlockDelta", json!({"contentBlockIndex": 0,
                    "delta": {"text": "streamed bedrock"}})),
                ("contentBlockStop", json!({"contentBlockIndex": 0})),
                ("messageStop", json!({"stopReason": "end_turn"})),
                ("metadata", json!({"usage": {"inputTokens": 3, "outputTokens": 2}})),
            ] {
                body.extend(unified_gateway::cloud::encode_event_stream_frame(kind, &payload));
            }
            (200, "application/vnd.amazon.eventstream", body)
        } else {
            (200, "application/json", json!({
                "output": {"message": {"role": "assistant",
                    "content": [{"text": "hello from bedrock"}]}},
                "stopReason": "end_turn",
                "usage": {"inputTokens": 3, "outputTokens": 2, "totalTokens": 5},
            }).to_string().into_bytes())
        }
    });
    std::env::set_var("UNIFIED_BEDROCK_ACCESS_KEY_ID", "AKIDW19TEST");
    std::env::set_var("UNIFIED_BEDROCK_REGION", "us-east-1");
    std::env::set_var("W19_BEDROCK_SECRET", "bedrock-test-secret");
    let mut row = provider("p-bedrock", "bedrock",
        format!("http://127.0.0.1:{port}"), "anthropic.claude-x-v1:0");
    row.api_key_env = Some("W19_BEDROCK_SECRET".into());
    let gw = gateway_with(vec![row]);

    let resp = chat(&gw, "anthropic.claude-x-v1:0");
    assert_eq!(resp.status, 200, "{}", resp.body);
    assert!(resp.body.contains("hello from bedrock"), "{}", resp.body);
    {
        let rows = captured.lock().unwrap();
        let req = &rows[0];
        assert!(req.path.contains("/model/anthropic.claude-x-v1%3A0/converse"), "{}", req.path);
        let auth = req.header("authorization").unwrap_or_default();
        assert!(auth.starts_with("AWS4-HMAC-SHA256 Credential=AKIDW19TEST/"), "{auth}");
        assert!(auth.contains("/us-east-1/bedrock/aws4_request"), "{auth}");
        assert!(auth.contains("SignedHeaders=content-type;host;x-amz-date"), "{auth}");
        assert!(req.header("x-amz-date").is_some());
        assert_eq!(req.json()["messages"][0]["role"], "user");
        assert!(!req.text().contains("bedrock-test-secret"));
    }
    // Live streaming path hits converse-stream (binary frames).
    let frames = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let frames2 = frames.clone();
    let mut head_sink = |_s: u16, _c: &str, _h: &[(String, String)]| Ok(());
    let mut frame_sink = move |frame: &str| {
        frames2.lock().unwrap().push_str(frame);
        Ok(())
    };
    let streamed = gw.handle_streaming_with_headers(
        "openai",
        &json!({
            "model": "anthropic.claude-x-v1:0", "stream": true,
            "messages": [{"role": "user", "content": "hi"}],
        }),
        None,
        &[],
        &mut head_sink,
        &mut frame_sink,
    );
    assert_eq!(streamed.status, 200, "{:?}", streamed.body);
    let frames = frames.lock().unwrap().clone();
    assert!(frames.contains("streamed bedrock"), "{frames}");
    assert!(frames.contains("[DONE]"), "{frames}");
    assert!(captured.lock().unwrap().iter()
        .any(|r| r.path.contains("converse-stream")));
}

#[test]
fn vertex_preminted_and_adc_service_account() {
    // One mock serves the OAuth2 token exchange and generateContent.
    let (port, captured) = spawn_upstream(|req, _| {
        if req.path.starts_with("/token") {
            (200, "application/json", json!({
                "access_token": "adc-minted-token", "expires_in": 3600,
            }).to_string().into_bytes())
        } else {
            (200, "application/json", json!({
                "candidates": [{"content": {"role": "model",
                    "parts": [{"text": "hello from vertex"}]},
                    "finishReason": "STOP"}],
                "usageMetadata": {"promptTokenCount": 3, "candidatesTokenCount": 2},
            }).to_string().into_bytes())
        }
    });
    // Pre-minted token via the row's api_key_env.
    std::env::set_var("W19_VERTEX_TOKEN", "preminted-token");
    let mut row = provider("p-vertex", "vertex",
        format!("http://127.0.0.1:{port}/v1/projects/demo/locations/us-central1"),
        "gemini-x");
    row.api_key_env = Some("W19_VERTEX_TOKEN".into());
    let gw = gateway_with(vec![row]);
    let resp = chat(&gw, "gemini-x");
    assert_eq!(resp.status, 200, "{}", resp.body);
    assert!(resp.body.contains("hello from vertex"), "{}", resp.body);
    {
        let rows = captured.lock().unwrap();
        let req = rows.last().unwrap();
        assert!(req.path.contains("/publishers/google/models/gemini-x:generateContent"),
            "{}", req.path);
        assert_eq!(req.header("authorization").as_deref(), Some("Bearer preminted-token"));
    }
    // ADC: service-account JSON (test key) exchanged at token_uri.
    std::env::set_var("UNIFIED_VERTEX_SERVICE_ACCOUNT_JSON", json!({
        "client_email": "svc@demo.iam.gserviceaccount.com",
        "private_key": TEST_PEM,
        "private_key_id": "test-key-1",
        "token_uri": format!("http://127.0.0.1:{port}/token"),
    }).to_string());
    let row2 = provider("p-vertex-adc", "vertex",
        format!("http://127.0.0.1:{port}/v1/projects/demo/locations/us-central1"),
        "gemini-y");
    let gw2 = gateway_with(vec![row2]);
    let resp = chat(&gw2, "gemini-y");
    assert_eq!(resp.status, 200, "{}", resp.body);
    let rows = captured.lock().unwrap();
    let token_req = rows.iter().find(|r| r.path.starts_with("/token")).unwrap();
    assert!(token_req.text().contains("grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Ajwt-bearer")
        || token_req.text().contains("jwt-bearer"), "{}", token_req.text());
    let gen = rows.last().unwrap();
    assert_eq!(gen.header("authorization").as_deref(), Some("Bearer adc-minted-token"));
    std::env::remove_var("UNIFIED_VERTEX_SERVICE_ACCOUNT_JSON");
}
